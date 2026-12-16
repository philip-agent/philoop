use super::*;

fn chain() -> Result<Fixture> {
    let f = Fixture::new(
        json!({"format":"philoop.graph/1","rate":48000,"frames":128,"output":"out","nodes":{
            "voice":{"op":"sample","files":{"audio":"tone.wav"}},
            "fir":{"op":"mix","inputs":{"bus":"voice"},"params":{"bus":0.25}},
            "twice":{"op":"mix","inputs":{"bus":"fir"},"params":{"bus":0.25}},
            "out":{"op":"mix","inputs":{"wet":"twice","dry":"voice","aux":"fir"}}
        }}),
    )?;
    let mut signal = audio::Signal::new(1, 128)?;
    signal.data[0] = 0.75;
    write_wave(&f.root.path().join("tone.wav"), 48000, &signal)?;
    Ok(f)
}

#[test]
fn plan_accepts_project_paths_without_writing_and_validates_before_work() -> Result<()> {
    let f = chain()?;
    let path = f.root.path().join("score.json");
    fs::write(&path, serde_json::to_vec(&f.project)?)?;
    let args = json!({"project":null,"path":path,"root":null,"start":5,"stop":20});
    let plan = f.native("host_plan", args.clone())?;
    assert_eq!(plan["retain"], "targets");
    assert_eq!(plan["targets"], json!(["out"]));
    assert_eq!(plan["span"], json!([5, 20]));
    for (field, value) in [
        ("start", json!(5.0)),
        ("stop", json!(false)),
        ("stop", json!(129)),
        ("stop", Value::Null),
        ("targets", json!([])),
        ("retain", json!("all")),
    ] {
        let mut invalid = args.clone();
        invalid[field] = value;
        assert!(f.native("host_plan", invalid.clone()).is_err());
        assert!(f.native("host_preview", invalid).is_err());
    }
    assert!(!f.store.exists());
    Ok(())
}

#[test]
fn invalid_windows_are_rejected_before_worker_selection() -> Result<()> {
    let f = chain()?;
    for windows in [
        json!([]),
        json!([1, 2]),
        json!([[1]]),
        json!([[0, 1, 2]]),
        json!([[0, 1], [1, 129]]),
        json!([[-1, 2]]),
        json!([[1, 1]]),
        json!([[1.0, 2]]),
        json!([[false, 3]]),
    ] {
        for action in ["host_plan", "host_preview", "host_audition"] {
            let req = json!({"action":action,"project":f.project,"windows":windows});
            assert!(
                crate::batch::iteration::project_request(&req).is_err(),
                "{req}"
            );
        }
    }
    let mixed = json!({"start":0,"stop":2,"windows":[[0,1]]});
    assert!(f.native("host_plan", mixed).is_err());
    assert!(!f.store.exists());
    Ok(())
}

#[test]
fn sandbox_preview_rejects_unpinned_images_before_resolving_project_files() -> Result<()> {
    let f = chain()?;
    let missing = f.root.path().join("missing.json");
    let err = f
        .native(
            "host_sandbox",
            json!({
                "image":"development:latest", "standalone":true,
                "project":missing,"path":missing, "start":0,"stop":1
            }),
        )
        .unwrap_err();
    assert!(err.to_string().contains("image"), "{err:#}");
    assert!(!f.store.exists());
    Ok(())
}

#[test]
fn audition_keeps_store_locked_while_the_host_reads_ephemeral_clips() -> Result<()> {
    let f = chain()?;
    let manifest = f.native("render", json!({}))?;
    let base = f.save_run(&manifest)?;
    drop(collection::lock(&f.store, true, false)?);
    let mut args = f.native("host_audition", json!({"manifest":manifest,"base":base}))?;
    args["start"] = json!(0);
    args["stop"] = json!(2);
    args["targets"] = json!(["fir", "voice"]);
    let mut files = Vec::new();
    let clips = f.dispatch("host_audition", args.clone(), &mut |clip| {
        let expected = if files.is_empty() {
            ("fir", 0.1875)
        } else {
            ("voice", 0.75)
        };
        assert_eq!(clip["index"], files.len());
        assert_eq!(clip["name"], expected.0);
        assert_eq!(clip["rate"], 48000);
        assert_eq!(clip["frames"], 2);
        assert_eq!(clip["channels"], 1);
        assert!(collection::lock(&f.store, false, true).is_err());
        let path = PathBuf::from(text(clip, "path"));
        assert_eq!(
            store::read_npy(&path, 1, 2, [0, 2])?.data,
            [expected.1, 0.0]
        );
        files.push(path);
        Ok(())
    })?;
    assert_eq!(clips["manifest"]["execution"], "pinned");
    assert!(clips["manifest"]["wall_seconds"].as_f64().unwrap() > 0.0);
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|p| !p.exists()));
    args["retain"] = json!("metrics");
    let metrics = f.native("host_audition", args.clone())?;
    assert_eq!(metrics["manifest"]["stats"], clips["manifest"]["stats"]);
    args["retain"] = json!("targets");
    let mut failed = PathBuf::new();
    let err = f
        .dispatch("host_audition", args.clone(), &mut |clip| {
            failed = PathBuf::from(text(clip, "path"));
            bail!("incomplete transfer")
        })
        .unwrap_err();
    assert!(err.to_string().contains("incomplete transfer"));
    assert!(!failed.exists());
    let _guard = collection::lock(&f.store, false, true)?;
    let err = f.native("host_audition", args).unwrap_err();
    assert!(err.to_string().contains("store busy"));
    Ok(())
}

#[test]
fn audition_transfers_the_union_once_per_target() -> Result<()> {
    let f = chain()?;
    let manifest = f.native("render", json!({}))?;
    let base = f.save_run(&manifest)?;
    let mut args = f.native("host_audition", json!({"manifest":manifest,"base":base}))?;
    args["windows"] = json!([[91, 93], [0, 3], [1, 3]]);
    args["targets"] = json!(["fir", "voice"]);
    let mut count = 0;
    let clips = f.dispatch("host_audition", args.clone(), &mut |clip| {
        assert_eq!(clip["index"], count);
        assert_eq!(clip["frames"], 5);
        assert_eq!(clip["channels"], 1);
        assert_eq!(clip["ranges"], json!([[3, 5], [0, 3], [1, 3]]));
        let path = Path::new(text(clip, "path"));
        let peak = [0.1875, 0.75][count];
        assert_eq!(
            store::read_npy(path, 1, 5, [0, 5])?.data,
            [peak, 0., 0., 0., 0.]
        );
        count += 1;
        Ok(())
    })?;
    assert_eq!(count, 2);
    let manifest = &clips["manifest"];
    assert_eq!(manifest["execution"], "pinned");
    assert_eq!(manifest["plan"]["totals"]["read_frames"], 10);
    assert_eq!(manifest["plan"]["totals"]["compute_frames"], 0);
    assert_eq!(manifest["clips"][0]["offset"], 3);
    assert_eq!(manifest["clips"][1]["offset"], 0);
    assert_eq!(manifest["clips"][2]["offset"], 1);
    args["retain"] = json!("metrics");
    let metrics = f.native("host_audition", args)?;
    assert_eq!(metrics["manifest"]["clips"], manifest["clips"]);
    Ok(())
}

#[test]
fn nested_ranges_propagate_history_lookahead_and_fanout() -> Result<()> {
    let mut f = chain()?;
    fs::write(f.root.path().join("fir.rs"), b"not executable")?;
    for (name, src) in [("fir", "voice"), ("twice", "fir")] {
        f.project["nodes"][name] = json!({"op":"kernel","source":"fir.rs","inputs":{"in":src},
            "capabilities":{"range":true,"history":3,"lookahead":2,"channels":1}});
    }
    let options = json!({"start":61,"stop":70,"targets":["out","voice","twice","fir"]});
    let plan = f.native("plan", options.clone())?;
    assert_eq!(plan["nodes"]["voice"]["span"], json!([55, 74]));
    assert_eq!(plan["nodes"]["twice"]["span"], json!([58, 72]));
    assert_eq!(plan["totals"]["compute_frames"], 61);
    assert_eq!(plan["totals"]["known_new_audio_bytes"], 0);
    let windows = json!([
        [64, 65],
        [0, 1],
        [60, 64],
        [68, 71],
        [61, 65],
        [127, 128],
        [64, 65]
    ]);
    let sparse = json!({"windows":windows, "targets":options["targets"]});
    let merged = f.native("host_plan", sparse.clone())?;
    assert_eq!(merged["windows"], windows);
    assert_eq!(
        merged["nodes"]["out"]["requested"],
        json!([[0, 1], [60, 65], [68, 71], [127, 128]])
    );
    assert_eq!(
        merged["nodes"]["twice"]["spans"],
        json!([[0, 3], [57, 73], [124, 128]])
    );
    assert_eq!(
        merged["nodes"]["voice"]["spans"],
        json!([[0, 5], [54, 75], [121, 128]])
    );
    assert_eq!(merged["totals"]["compute_frames"], 10 + 23 + 33 + 33);
    assert_eq!(merged["totals"]["known_audio_bytes"], 99 * 4);
    f.project["nodes"]["fir"]["capabilities"] = json!({});
    let fallback = f.native("plan", sparse)?;
    assert_eq!(fallback["totals"]["full_fallbacks"], json!(["fir"]));
    assert_eq!(fallback["nodes"]["fir"]["spans"], json!([[0, 128]]));
    assert_eq!(fallback["nodes"]["voice"]["spans"], json!([[0, 128]]));
    let full = f.native("plan", options)?;
    assert_eq!(full["totals"]["full_fallbacks"], json!(["fir"]));
    assert_eq!(full["nodes"]["voice"]["span"], json!([0, 128]));
    assert!(!f.store.exists());
    Ok(())
}

#[test]
fn plans_predict_keys_costs_and_work_after_a_gain_edit() -> Result<()> {
    let mut f = chain()?;
    let cold = f.native("plan", json!({}))?;
    assert_eq!(cold["totals"]["known_new_audio_bytes"], 4 * 128 * 4);
    assert_eq!(cold["totals"]["estimated_process_seconds"], Value::Null);
    assert_eq!(
        cold["levels"],
        json!([["voice"], ["fir"], ["twice"], ["out"]])
    );
    let run = f.native("render", json!({}))?;
    let base = f.save_run(&run)?;
    assert_eq!(cold["snapshot"], run["snapshot"]);
    for (name, row) in fields(&cold["nodes"]) {
        assert_eq!(row["key"], run["nodes"][name]["key"]);
    }
    let warm = f.native("plan", json!({"start":61,"stop":70}))?;
    assert_eq!(warm["nodes"]["out"]["action"], "read");
    assert_eq!(warm["nodes"]["fir"]["action"], "skip");
    assert_eq!(warm["totals"]["compute_frames"], 0);
    f.project["nodes"]["out"]["params"] = json!({"dry":-0.25});
    let change = f.native("plan", json!({"start":61,"stop":70,"base":base}))?;
    assert_eq!(change["nodes"]["out"]["reasons"], json!(["params"]));
    assert_eq!(
        change["levels"],
        json!([["voice", "fir", "twice"], ["out"]])
    );
    let measured = run["nodes"]["out"]["timing"]["process"].as_f64().unwrap();
    let estimate = change["totals"]["estimated_process_seconds"]
        .as_f64()
        .unwrap();
    assert!((estimate - measured * 9.0 / 128.0).abs() < 1e-10);
    assert_eq!(change["totals"]["read_frames"], 27);
    Ok(())
}

#[test]
fn changed_and_uncached_inputs_are_independent() -> Result<()> {
    let mut f = chain()?;
    let baseline = f.native("render", json!({"retain":"metrics"}))?;
    let base = f.save_run(&baseline)?;
    let before = f.native("plan", json!({"base":base}))?;
    let fir = &before["nodes"]["fir"];
    assert_eq!(fir["uncached_inputs"], json!(["voice"]));
    assert_eq!(fir["changed_inputs"], json!([]));
    assert_eq!(fir["reasons"], json!(["cache_miss"]));
    f.project["nodes"]["voice"]["params"] = json!({"gain":0.5});
    f.native("render", json!({"targets":["voice"]}))?;
    let after = f.native("plan", json!({"base":base}))?;
    let fir = &after["nodes"]["fir"];
    assert_eq!(fir["uncached_inputs"], json!([]));
    assert_eq!(fir["changed_inputs"], json!(["voice"]));
    assert_eq!(fir["reasons"], json!(["upstream"]));
    Ok(())
}

#[test]
fn input_changes_invalidate_descendants_but_attachments_do_not() -> Result<()> {
    let mut f = chain()?;
    f.project["attachments"] = json!({"evidence":"notes.txt"});
    let notes = f.root.path().join("notes.txt");
    assert!(f.native("plan", json!({})).is_err());
    fs::write(&notes, b"first")?;
    let first = f.native("render", json!({}))?;
    let base = f.save_run(&first)?;
    fs::write(&notes, b"second")?;
    let second = f.native("render", json!({"base":base}))?;
    assert_ne!(first["snapshot"], second["snapshot"]);
    for (name, row) in fields(&second["nodes"]) {
        assert_eq!(row["key"], first["nodes"][name]["key"]);
        assert_eq!(row["cached"], true);
    }
    let wav = f.root.path().join("tone.wav");
    let mut bytes = fs::read(&wav)?;
    *bytes.last_mut().unwrap() = 0x3f;
    fs::write(wav, bytes)?;
    let plan = f.native("plan", json!({"base":base}))?;
    assert_eq!(plan["nodes"]["voice"]["reasons"], json!(["file_content"]));
    assert_eq!(plan["nodes"]["out"]["reasons"], json!(["upstream"]));
    let third = f.native("render", json!({}))?;
    for (name, row) in fields(&third["nodes"]) {
        assert_eq!(row["cached"], false);
        assert_ne!(row["sha256"], first["nodes"][name]["sha256"]);
    }
    verify(&base, None, None)
}

#[test]
fn volatile_nodes_break_reuse_downstream_and_fresh_bypasses_every_hit() -> Result<()> {
    let mut f = chain()?;
    f.project["nodes"]["fir"]["cache"] = json!(false);
    let first = f.native("render", json!({}))?;
    let plan = f.native("plan", json!({}))?;
    assert_eq!(plan["nodes"]["voice"]["action"], "read");
    assert_eq!(plan["nodes"]["fir"]["reasons"], json!(["volatile"]));
    assert_eq!(plan["nodes"]["out"]["key"], Value::Null);
    let second = f.native("render", json!({}))?;
    assert_eq!(first["snapshot"], second["snapshot"]);
    let fresh_plan = f.native("plan", json!({"fresh":true}))?;
    let fresh = f.native("render", json!({"fresh":true}))?;
    for (name, before) in fields(&first["nodes"]) {
        let after = &second["nodes"][name];
        assert_eq!(after["cached"], name == "voice");
        assert_eq!(before["sha256"], after["sha256"]);
        assert_eq!(before["key"] == after["key"], name == "voice");
        assert_eq!(fresh_plan["nodes"][name]["key"], Value::Null);
        assert_eq!(fresh["nodes"][name]["cached"], false);
    }
    Ok(())
}

#[test]
fn retention_changes_storage_without_changing_signals() -> Result<()> {
    let f = chain()?;
    let mut reference = None;
    for (mode, count, scratch) in [
        ("metrics", 0, 3),
        ("targets", 2, 2),
        ("all", 4, 0),
        ("metrics", 0, 0),
    ] {
        let run = f.native("render", json!({"targets":["out","voice"],"retain":mode}))?;
        let nodes = fields(&run["nodes"]);
        assert_eq!(
            nodes.values().filter(|n| n["retained"] == true).count(),
            count
        );
        assert_eq!(run["storage"]["scratch_bytes"], scratch * 128 * 4);
        let hashes: Vec<_> = nodes.values().map(|n| n["sha256"].clone()).collect();
        assert_eq!(reference.get_or_insert_with(|| hashes.clone()), &hashes);
        let path = f.save_run(&run)?;
        if mode == "metrics" {
            assert_eq!(run["storage"]["audio_bytes"], 0);
            assert!(nodes.values().all(|n| n["cached"] == (scratch == 0)));
            let mut bad = run.clone();
            bad["nodes"]["voice"]["retained"] = json!(true);
            fs::write(&path, serde_json::to_vec(&bad)?)?;
            assert!(verify(&path, None, None)
                .unwrap_err()
                .to_string()
                .contains("retention"));
        }
        assert_eq!(
            fs::read_dir(f.store.join("objects"))?.count(),
            if scratch == 0 { 4 } else { count }
        );
    }
    Ok(())
}

#[test]
fn scratch_is_released_after_the_last_consumer() -> Result<()> {
    let mut f = chain()?;
    f.project["nodes"] = json!({"voice":f.project["nodes"]["voice"]});
    let mut prev = "voice".to_string();
    for i in 0..18 {
        let name = i.to_string();
        f.project["nodes"][&name] =
            json!({"op":"mix","inputs":{"a":prev,"b":prev},"params":{"a":0.5,"b":0.5}});
        prev = name;
    }
    f.project["output"] = json!(prev);
    let run = f.native("render", json!({"retain":"metrics"}))?;
    assert_eq!(run["storage"]["scratch_bytes"], 18 * 128 * 4);
    assert_eq!(run["storage"]["peak_scratch_bytes"], 2 * 128 * 4);
    assert_eq!(
        run["nodes"][&prev]["sha256"],
        run["nodes"]["voice"]["sha256"]
    );
    Ok(())
}

#[test]
fn corrupt_cache_is_rejected_but_fresh_replay_is_independent() -> Result<()> {
    let f = chain()?;
    let first = f.native("render", json!({}))?;
    let path = f.object(&first, "voice").join("audio.npy");
    let mut data = fs::read(&path)?;
    *data.last_mut().unwrap() ^= 1;
    fs::write(path, data)?;
    let err = f.native("render", json!({})).unwrap_err();
    assert!(format!("{err:#}").contains("corrupt object"), "{err:#}");
    let snapshot = f.store.join("projects").join(text(&first, "snapshot"));
    let fresh = f.native("render", json!({"root":snapshot,"fresh":true}))?;
    assert_eq!(
        first["nodes"]["out"]["sha256"],
        fresh["nodes"]["out"]["sha256"]
    );
    Ok(())
}

#[test]
fn cold_patch_replays_from_zero_and_rejects_unstable_feedback() -> Result<()> {
    let mut f = chain()?;
    f.project["nodes"]["echo"] = json!({"op":"patch","inputs":{"input":"voice","backing":"voice"},
        "graph":{"nodes":{"in":{"op":"input","channel":0},"ref":{"op":"backing","channel":0},
        "tap":{"op":"delay","input":"in","frames":7,"feedback":0.5}},"outputs":["tap","ref"]}});
    f.project["nodes"]["out"] = json!({"op":"mix","inputs":{"bus":"echo"}});
    let dest = tempfile::tempdir()?;
    let options = json!({"start":38,"stop":54,"destination":dest.path()});
    let plan = f.native("plan", options.clone())?;
    assert_eq!(plan["totals"]["full_fallbacks"], json!(["echo"]));
    assert_eq!(plan["nodes"]["echo"]["channels"], 2);
    for name in ["voice", "echo"] {
        assert_eq!(plan["nodes"][name]["span"], json!([0, 128]));
    }
    assert_eq!(plan["nodes"]["out"]["span"], json!([38, 54]));
    f.native("preview", options)?;
    assert!(!f.store.exists());
    let clip = store::read_npy(&dest.path().join("0.npy"), 2, 16, [0, 16])?;
    assert_eq!(clip.row(0)[4], 0.75 / 32.0);
    let run = f.native("render", json!({}))?;
    let full = store::signal(&f.object(&run, "out"), &run["nodes"]["out"], [38, 54])?;
    assert_eq!(clip.data, full.data);
    for (name, row) in fields(&run["nodes"]) {
        assert_eq!(row["key"], plan["nodes"][name]["key"]);
    }
    let warm = f.native("render", json!({}))?;
    assert!(fields(&warm["nodes"]).values().all(|n| n["cached"] == true));
    f.project["nodes"]["echo"]["graph"]["nodes"]["tap"]["feedback"] = json!(1);
    let err = f.native("render", json!({})).unwrap_err();
    assert!(format!("{err:#}").contains("feedback"), "{err:#}");
    f.project["nodes"]["echo"]["graph"]["nodes"]["tap"]["feedback"] = json!(0);
    f.save_run(&f.native("render", json!({}))?)?;
    Ok(())
}
