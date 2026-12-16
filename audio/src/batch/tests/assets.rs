use super::*;

#[test]
fn clip_sets_are_checked_and_encoded_before_overwriting_any_window() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let source = root.join("mix.npy");
    let samples = [0.25, -0.75, 0.125, -0.5];
    store::write_npy(
        &source,
        &Signal {
            channels: 1,
            frames: 4,
            data: samples.to_vec(),
        },
    )?;
    let info = json!({"path":source,"channels":1,"rate":48000,"frames":4,"ranges":[[2,4],[0,2]]});
    let x = root.join("x.wav");
    let y = root.join("y.wav");
    let z = root.join("z.wav");
    let child = y.join("child.wav");
    let new = root.join("new/sub/window.wav");
    fs::write(&x, b"original")?;
    fs::write(&z, b"keep")?;
    for paths in [
        [x.clone(), z.join("child.wav")],
        [y.clone(), child.clone()],
        [child, y.clone()],
        [x.clone(), x.clone()],
        [x.clone(), root.to_owned()],
    ] {
        assert!(export_clips(&info, &paths, true).is_err());
        assert_eq!(fs::read(&x)?, b"original");
        assert_eq!(fs::read(&z)?, b"keep");
        assert_eq!(fs::read_dir(root)?.count(), 3);
    }
    let paths = [x.clone(), new.clone()];
    let mut bad = info.clone();
    bad["ranges"][1] = json!([2, 5]);
    assert!(export_clips(&bad, &paths, true).is_err());
    assert!(export_clips(&info, &paths, false).is_err());
    assert!(export_clips(&info, &[y, x.clone()], false).is_err());
    assert_eq!(fs::read(&x)?, b"original");
    assert_eq!(fs::read_dir(root)?.count(), 3);
    export_clips(&info, &paths, true)?;
    for (path, expected) in [(&x, &samples[2..]), (&new, &samples[..2])] {
        let wave = hound::WavReader::open(path)?;
        assert_eq!(wave.spec().sample_rate, 48000);
        assert_eq!(
            wave.into_samples::<f32>().collect::<Result<Vec<_>, _>>()?,
            expected
        );
    }
    Ok(())
}

fn assets() -> Result<Fixture> {
    let f = Fixture::new(
        json!({"format":"philoop.graph/1","rate":48000,"frames":11,"output":"voice",
        "nodes":{"voice":{"op":"kernel","source":"code.rs","files":{"audio":"asset.dat"}}}}),
    )?;
    fs::write(f.root.path().join("code.rs"), b"unexecuted")?;
    fs::write(
        f.root.path().join("asset.dat"),
        (0..=255u8).collect::<Vec<_>>().repeat(256),
    )?;
    Ok(f)
}

fn freeze(f: &Fixture, label: usize) -> Result<(PathBuf, Value)> {
    let mut p = f.project.clone();
    p["metadata"] = json!({"label":label});
    let s = f.native("snapshot", json!({"project":p}))?;
    assert_eq!(s["snapshot"], identity::digest(&json!([p, s["files"]]))?);
    Ok((
        f.store.join("projects").join(text(&s, "snapshot")),
        s["metrics"].clone(),
    ))
}

#[test]
fn a_hundred_revisions_share_assets_but_leave_the_source_independent() -> Result<()> {
    let f = assets()?;
    let (first, info) = freeze(&f, 0)?;
    let size = 65536 + b"unexecuted".len();
    assert_eq!(info["added_bytes"], size);
    assert_eq!(info["reused_bytes"], 0);
    let mut paths = vec![first];
    for label in 1..=100 {
        let (path, metrics) = freeze(&f, label)?;
        assert_eq!(metrics["added_bytes"], 0);
        assert_eq!(metrics["reused_bytes"], size);
        if info["fallback_bytes"] == 0 {
            assert_eq!(metrics["fallback_bytes"], 0);
        }
        paths.push(path);
    }
    assert_eq!(fs::read_dir(f.store.join("projects"))?.count(), 101);
    let mut bytes = 0;
    for file in fs::read_dir(f.store.join("assets"))? {
        bytes += file?.path().join("data").metadata()?.len();
    }
    assert_eq!(bytes, size as u64);
    // Mutate a disposable snapshot to observe hard links on every platform.
    fs::write(paths[0].join("asset.dat"), b"test")?;
    assert_eq!(f.root.path().join("asset.dat").metadata()?.len(), 65536);
    if info["fallback_bytes"] == 0 {
        for path in &paths[1..] {
            assert_eq!(fs::read(path.join("asset.dat"))?, b"test");
        }
    }
    Ok(())
}

#[test]
fn concurrent_snapshot_publication_counts_only_the_winner_and_rejects_corruption() -> Result<()> {
    let f = assets()?;
    let gate = std::sync::Barrier::new(6);
    let results = std::thread::scope(|scope| {
        let (gate, f) = (&gate, &f);
        let threads = [0, 0, 1, 2, 1, 0].map(|label| {
            scope.spawn(move || {
                gate.wait();
                freeze(f, label)
            })
        });
        threads.map(|t| t.join().unwrap())
    });
    let mut added = 0;
    let mut roots = BTreeSet::new();
    for result in results {
        let (path, metrics) = result?;
        roots.insert(path);
        added += num(&metrics["added_bytes"]);
    }
    assert_eq!(roots.len(), 3);
    assert_eq!(added, 65536 + b"unexecuted".len());
    let assets = f.store.join("assets");
    assert_eq!(fs::read_dir(&assets)?.count(), 2);
    let blob = assets
        .join(sha(&f.root.path().join("asset.dat"))?)
        .join("data");
    fs::write(&blob, b"corrupted")?;
    assert!(freeze(&f, 3)
        .unwrap_err()
        .to_string()
        .contains("corrupt asset"));
    assert_eq!(fs::read(blob)?, b"corrupted");
    assert_eq!(fs::read_dir(f.store.join("projects"))?.count(), 3);
    Ok(())
}

#[test]
fn inspection_pins_plugins_without_publishing_and_rejects_directories() -> Result<()> {
    let mut f = assets()?;
    let plugin = f.root.path().join("test.clap");
    fs::write(&plugin, b"file hash only")?;
    f.project["nodes"]["fx"] = json!({"op":"plugin","path":plugin,"inputs":{"audio":"voice"}});
    let inspected = f.native("inspect", json!({}))?;
    assert!(!f.store.exists());
    assert_eq!(
        inspected["files"],
        json!({"code.rs":sha(&f.root.path().join("code.rs"))?,
        "asset.dat":sha(&f.root.path().join("asset.dat"))?})
    );
    f.project = inspected["project"].clone();
    assert_eq!(f.project["nodes"]["fx"]["binary_sha256"], sha(&plugin)?);
    fs::write(&plugin, b"changed")?;
    assert!(f
        .native("inspect", json!({}))
        .unwrap_err()
        .to_string()
        .contains("plugin binary changed"));
    fs::create_dir(f.root.path().join("folder"))?;
    f.project["attachments"] = json!({"bad":"folder"});
    assert!(f
        .native("plan", json!({}))
        .unwrap_err()
        .to_string()
        .contains("regular file"));
    Ok(())
}

#[test]
fn incomplete_snapshot_cannot_be_reused() -> Result<()> {
    let f = assets()?;
    let mut p = f.project.clone();
    p["metadata"] = json!({"label":1});
    let hashes = store::inspect(&mut p, f.root.path())?;
    let key = identity::digest(&json!([p, hashes]))?;
    let old = f.store.join("projects").join(key);
    fs::create_dir_all(&old)?;
    for name in fields(&hashes).keys() {
        fs::copy(f.root.path().join(name), old.join(name))?;
    }
    fs::write(old.join("project.json"), serde_json::to_vec(&p)?)?;
    assert!(freeze(&f, 1).is_err());
    assert_eq!(read_json(&old.join("project.json"))?, p);
    Ok(())
}

#[test]
fn project_identity_distinguishes_one_from_true() -> Result<()> {
    let f = assets()?;
    let path = freeze(&f, 1)?.0.join("project.json");
    let mut p = read_json(&path)?;
    p["metadata"]["label"] = json!(true);
    fs::write(path, serde_json::to_vec(&p)?)?;
    assert!(freeze(&f, 1)
        .unwrap_err()
        .to_string()
        .contains("modified snapshot"));
    Ok(())
}

fn samples() -> Result<(Fixture, audio::Signal)> {
    let f = Fixture::new(
        json!({"format":"philoop.graph/1","rate":7,"frames":19,"output":"x",
        "nodes":{"x":{"op":"sample","files":{"audio":"input.wav"}}}}),
    )?;
    let mut data = audio::Signal::new(3, 19)?;
    for (i, x) in data.data.iter_mut().enumerate() {
        *x = i as f32;
    }
    data.row_mut(1)[2] = -0.0;
    Ok((f, data))
}

fn render_samples(f: &Fixture, data: &audio::Signal) -> Result<Value> {
    let input = f.root.path().join("input.wav");
    if input.exists() {
        fs::remove_file(&input)?;
    }
    write_wave(&input, 7, data)?;
    let mut p = f.project.clone();
    p["frames"] = json!(data.frames);
    f.native("render", json!({"project":p,"fresh":true}))
}

#[test]
fn only_new_chunks_take_space_across_edits_and_loops() -> Result<()> {
    let (f, mut data) = samples()?;
    let first = render_samples(&f, &data)?;
    assert_eq!(first["storage"]["audio_bytes"], 3 * 19 * 4);
    assert_eq!(first["storage"]["reused_audio_bytes"], 0);
    data.row_mut(2)[18] += 1.0;
    let edit = render_samples(&f, &data)?;
    assert_eq!(edit["storage"]["audio_bytes"], 3 * 5 * 4);
    assert_eq!(edit["storage"]["reused_audio_bytes"], 3 * 14 * 4);
    let before = list(&first["nodes"]["x"]["chunks"]["hashes"]);
    let after = list(&edit["nodes"]["x"]["chunks"]["hashes"]);
    assert_eq!(before[..2], after[..2]);
    assert_ne!(before[2], after[2]);
    f.save_run(&first)?;
    f.save_run(&edit)?;
    let mut repeated = audio::Signal::new(3, 70)?;
    for c in 0..3 {
        repeated
            .row_mut(c)
            .copy_from_slice(&data.row(c)[..7].repeat(10));
    }
    let looped = render_samples(&f, &repeated)?;
    assert_eq!(looped["storage"]["reused_audio_bytes"], 3 * 70 * 4);
    assert_eq!(looped["storage"]["audio_bytes"], 0);
    let mut bytes = 0;
    for chunk in fs::read_dir(f.store.join("chunks"))? {
        bytes += chunk?.metadata()?.len();
    }
    assert_eq!(bytes, 3 * (19 + 5) * 4);
    Ok(())
}

#[test]
fn concurrent_fresh_renders_install_each_chunk_once() -> Result<()> {
    let (f, data) = samples()?;
    write_wave(&f.root.path().join("input.wav"), 7, &data)?;
    let gate = std::sync::Barrier::new(6);
    let runs = std::thread::scope(|scope| {
        let threads = [(); 6].map(|_| {
            scope.spawn(|| {
                gate.wait();
                f.native("render", json!({"fresh":true}))
            })
        });
        threads.map(|thread| thread.join().unwrap())
    });
    let mut added = 0;
    let mut reused = 0;
    for run in runs {
        let run = run?;
        f.save_run(&run)?;
        added += num(&run["storage"]["audio_bytes"]);
        reused += num(&run["storage"]["reused_audio_bytes"]);
    }
    assert_eq!(added, data.data.len() * 4);
    assert_eq!(reused, added * 5);
    assert_eq!(fs::read_dir(f.store.join("chunks"))?.count(), 3);
    Ok(())
}

#[test]
fn bounded_reads_check_only_the_needed_chunks_but_full_reads_check_order() -> Result<()> {
    let (f, data) = samples()?;
    let run = render_samples(&f, &data)?;
    let folder = f.object(&run, "x");
    let meta = store::meta(&folder)?;
    let mut swapped = meta.clone();
    swapped["chunks"]["hashes"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    assert!(store::signal(&folder, &swapped, [0, 19])
        .err()
        .unwrap()
        .to_string()
        .contains("aggregate audio hash"));
    assert!(store::verify(&folder, &swapped, true).is_err());
    let hash = meta["chunks"]["hashes"][1].as_str().unwrap();
    fs::remove_file(f.store.join("chunks").join(hash))?;
    assert_eq!(
        store::signal(&folder, &meta, [1, 7])?.data,
        data.slice([1, 7])?.data
    );
    assert!(store::signal(&folder, &meta, [6, 8]).is_err());
    assert!(store::verify(&folder, &meta, true).is_err());
    Ok(())
}

#[test]
fn chunk_publication_never_replaces_bad_data() -> Result<()> {
    let (f, data) = samples()?;
    let run = render_samples(&f, &data)?;
    let hash = &run["nodes"]["x"]["chunks"]["hashes"][2];
    let path = f.store.join("chunks").join(hash.as_str().unwrap());
    let original = fs::read(&path)?;
    for damaged in [
        &original[..original.len() - 1],
        &[original.as_slice(), b"extra"].concat(),
        &vec![0; original.len()],
    ] {
        fs::write(&path, damaged)?;
        let err = render_samples(&f, &data).unwrap_err();
        assert!(format!("{err:#}").contains("corrupt object"), "{err:#}");
        assert_eq!(fs::read(&path)?, damaged);
    }
    Ok(())
}

#[test]
fn malformed_indexes_and_dimensions_are_rejected_before_reading_samples() -> Result<()> {
    let (f, data) = samples()?;
    let run = render_samples(&f, &data)?;
    let folder = f.object(&run, "x");
    let meta = store::meta(&folder)?;
    let keys = list(&meta["chunks"]["hashes"]);
    let path = folder.join("meta.json");
    for invalid in [
        json!(&keys[..2]),
        json!(["../missing", keys[1], keys[2]]),
        json!([9, keys[1], keys[2]]),
        Value::Null,
    ] {
        let mut bad = meta.clone();
        bad["chunks"]["hashes"] = invalid;
        fs::write(&path, serde_json::to_vec(&bad)?)?;
        assert!(store::meta(&folder).is_err(), "{bad}");
    }
    for (field, value) in [
        ("frames", json!(true)),
        ("channels", json!(0)),
        ("rate", json!(8)),
    ] {
        let mut bad = meta.clone();
        bad["stats"][field] = value;
        fs::write(&path, serde_json::to_vec(&bad)?)?;
        assert!(store::meta(&folder).is_err(), "{bad}");
    }
    Ok(())
}
