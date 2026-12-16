use super::*;

mod assets;
mod checkpoints;
mod iteration;
mod samples;
mod validation;

/// Each dispatch gets a fresh worker directory but shares the project's store.
struct Fixture {
    root: tempfile::TempDir,
    store: PathBuf,
    project: Value,
}

impl Fixture {
    fn new(project: Value) -> Result<Self> {
        let root = tempfile::tempdir()?;
        let store = root.path().join("store");
        Ok(Self {
            root,
            store,
            project,
        })
    }

    fn dispatch(&self, action: &str, options: Value, host: &mut Host) -> Result<Value> {
        let work = tempfile::tempdir()?;
        let mut req = json!({
            "action":action,"project":self.project,"root":self.root.path(),"store":self.store,
            "job":work.path(),"destination":work.path(),"environment":{"mix":{"backend":"rust"}}
        });
        req.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        run(req, host)
    }

    fn native(&self, action: &str, options: Value) -> Result<Value> {
        self.dispatch(action, options, &mut |_| {
            panic!("unexpected processor callback")
        })
    }

    fn save_run(&self, manifest: &Value) -> Result<PathBuf> {
        let runs = self.store.join("runs");
        fs::create_dir_all(&runs)?;
        let path = runs.join(format!("{}.json", uuid::Uuid::new_v4()));
        fs::write(&path, serde_json::to_vec(manifest)?)?;
        verify(&path, None, None)?;
        Ok(path)
    }

    fn object(&self, manifest: &Value, name: &str) -> PathBuf {
        self.store
            .join("objects")
            .join(text(&manifest["nodes"][name], "key"))
    }
}

fn example(root: &Path, work: &Path) -> Value {
    let graph = json!({"nodes":{"v":{"op":"control","value":0.5}},"outputs":["v"]});
    let p = json!({"format":"philoop.graph/1","frames":17,"rate":8,"output":"out",
    "attachments":{"context":"context.md"},"nodes":{
        "voice":{"op":"patch","graph":graph},
        "out":{"op":"mix","inputs":{"a":"voice","b":"voice"},"params":{"a":0.25,"b":-0.5}}
    }});
    json!({"project":p,"action":"render","job":work,"root":root,"store":root.join("store"),
           "environment":{"mix":{"backend":"rust"},"runtime":"test"}})
}

fn native(request: Value) -> Result<Value> {
    run(request, &mut |_| panic!("native graph requested a kernel"))
}

#[test]
fn snapshot_detects_changes_and_never_links_a_mutable_source() -> Result<()> {
    let root = tempfile::tempdir()?;
    let work = tempfile::tempdir()?;
    let src = root.path().join("context.md");
    fs::write(&src, b"old")?;
    let request = example(root.path(), work.path());
    let job = Job::new(request.clone())?;
    drop(collection::lock(&job.store, true, false)?);
    fs::write(&src, b"new")?;
    assert!(store::snapshot(&job, &mut json!({}))
        .unwrap_err()
        .to_string()
        .contains("changed during snapshot"));
    assert_eq!(fs::read_dir(job.store.join("assets"))?.count(), 0);
    let first = native(request.clone())?;
    let frozen = job
        .store
        .join("projects")
        .join(text(&first, "snapshot"))
        .join("context.md");
    fs::write(&src, b"newer")?;
    assert_eq!(fs::read(&frozen)?, b"new");
    let other = tempfile::tempdir()?;
    let mut again = request;
    again["job"] = json!(other.path());
    let second = native(again.clone())?;
    assert_ne!(first["snapshot"], second["snapshot"]);
    assert_eq!(second["nodes"]["out"]["cached"], true);
    let blob = job
        .store
        .join("assets")
        .join(text(&second["files"], "context.md"))
        .join("data");
    fs::write(&blob, b"corrupt")?;
    again["project"]["metadata"] = json!(1);
    assert!(native(again)
        .unwrap_err()
        .to_string()
        .contains("corrupt asset"));
    Ok(())
}

#[test]
fn concurrent_writers_share_chunks_verify_winners_and_reject_damage() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("context.md"), b"notes")?;
    let jobs = (0..6)
        .map(|_| {
            let root = root.path().to_path_buf();
            std::thread::spawn(move || -> Result<Value> {
                let work = tempfile::tempdir()?;
                native(example(&root, work.path()))
            })
        })
        .collect::<Vec<_>>();
    let mut added = 0;
    let mut assets = 0;
    for job in jobs {
        let m = job.join().unwrap()?;
        added += num(&m["storage"]["audio_bytes"]);
        assets += num(&m["storage"]["added_bytes"]);
        assert_eq!(m["nodes"]["out"]["stats"]["peak"], 0.125);
    }
    assert_eq!(added, 2 * 9 * 4);
    assert_eq!(assets, 5);
    let chunks = root.path().join("store/chunks");
    assert_eq!(fs::read_dir(&chunks)?.count(), 4);
    let path = fs::read_dir(&chunks)?.next().unwrap()?.path();
    fs::write(&path, b"bad")?;
    let work = tempfile::tempdir()?;
    let error = native(example(root.path(), work.path())).unwrap_err();
    assert!(error.to_string().contains("corrupt object"));
    assert_eq!(fs::read(path)?, b"bad");
    Ok(())
}

#[test]
fn custom_dsp_is_only_entered_after_planning_and_never_on_a_cache_hit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let work = tempfile::tempdir()?;
    fs::write(root.path().join("context.md"), b"notes")?;
    fs::write(root.path().join("voice.rs"), b"never run")?;
    let mut req = example(root.path(), work.path());
    req["project"]["nodes"]["voice"] =
        json!({"op":"kernel","source":"voice.rs","capabilities":{"channels":1}});
    req["action"] = json!("plan");
    assert_eq!(native(req.clone())?["totals"]["compute_frames"], 34);
    assert!(!root.path().join("store").exists());
    req["action"] = json!("render");
    let first = run(req.clone(), &mut |task| {
        assert_eq!(task["name"], "voice");
        let temp = Path::new(text(task, "directory"));
        store::write_npy(&temp.join("output.npy"), &audio::Signal::new(1, 17)?)?;
        fs::write(temp.join("output.json"), br#"{"channels":1}"#)?;
        Ok(())
    })?;
    assert_eq!(first["nodes"]["out"]["stats"]["peak"], 0.);
    let next = tempfile::tempdir()?;
    req["job"] = json!(next.path());
    assert_eq!(native(req)?["nodes"]["voice"]["cached"], true);
    Ok(())
}

#[test]
fn sorted_windows_share_verified_chunks_only_within_a_read() -> Result<()> {
    let root = tempfile::tempdir()?;
    let work = tempfile::tempdir()?;
    fs::write(root.path().join("context.md"), b"notes")?;
    let run = native(example(root.path(), work.path()))?;
    let info = &run["nodes"]["voice"];
    let store = root.path().join("store");
    let folder = store.join("objects").join(text(info, "key"));
    let mut read = store::reader(&folder, info);
    assert_eq!(read([0, 1])?.data, [0.5]);
    let hash = info["chunks"]["hashes"][0].as_str().unwrap();
    fs::write(store.join("chunks").join(hash), b"damaged")?;
    assert_eq!(read([4, 5])?.data, [0.5]);
    assert!(store::reader(&folder, info)([4, 5]).is_err());
    assert!(read([6, 10]).is_err());
    Ok(())
}

#[test]
fn sparse_preview_skips_invalid_audio_between_windows() -> Result<()> {
    let root = tempfile::tempdir()?;
    let work = tempfile::tempdir()?;
    let mut data = audio::Signal::new(1, 100_000)?;
    data.data[50_000] = f32::NAN;
    data.data[99_999] = 0.5;
    write_wave(&root.path().join("a.wav"), 48000, &data)?;
    let mut req = example(root.path(), work.path());
    req["project"] = json!({"format":"philoop.graph/1","frames":100000,"rate":48000,"output":"out",
        "nodes":{"out":{"op":"sample","files":{"audio":"a.wav"}}}});
    req["action"] = json!("preview");
    req["destination"] = json!(work.path());
    for invalid in [json!([]), json!([[0, 1], [false, 2]]), json!([[0, 100001]])] {
        req["windows"] = invalid;
        assert!(Job::new(req.clone()).is_err());
    }
    req["windows"] = json!([[99999, 100000], [0, 2], [1, 2]]);
    let m = native(req)?;
    assert_eq!(m["plan"]["totals"]["compute_frames"], 3);
    assert_eq!(m["clips"][0]["offset"], 2);
    assert_eq!(m["clips"][0]["stats"]["out"]["peak"], 0.5);
    let packed = store::read_npy(&work.path().join("0.npy"), 1, 3, [0, 3])?;
    assert_eq!(packed.data, [0., 0., 0.5]);
    Ok(())
}

#[test]
fn only_requested_windows_are_decoded_and_negative_gain_applies_to_silence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("a.wav");
    let mut data = audio::Signal::new(1, 100_000)?;
    data.data.fill(f32::NAN);
    for i in [0, 45000, 45001, 90001] {
        data.data[i] = i as f32;
    }
    write_wave(&path, 24000, &data)?;
    let mut wave = audio::Wave::open(&path)?;
    let n = json!({"params":{"speed":45000.5,"start":1,"gain":-1}});
    let signal = wave.sample(&n, 24000, [0, 4])?;
    assert_eq!(signal.data, [-0., -0., -45000.5, -90001.]);
    assert!(signal.data[0].is_sign_negative());
    assert!(wave.sample(&json!({}), 24000, [2, 5]).is_err());
    Ok(())
}

#[test]
fn refuse_invalid_bases_before_publishing_any_output() -> Result<()> {
    fn tree(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            if path.is_dir() {
                files.extend(tree(&path)?);
                files.insert(path, vec![]);
            } else {
                files.insert(path.clone(), fs::read(&path)?);
            }
        }
        Ok(files)
    }
    for retention in ["all", "targets", "metrics"] {
        let root = tempfile::tempdir()?;
        let scratch = tempfile::tempdir()?;
        fs::write(root.path().join("context.md"), b"timing")?;
        let mut req = example(root.path(), scratch.path());
        req["retain"] = json!(retention);
        req["project"]["frames"] = json!(7);
        let store = root.path().join("store");
        let mut run = native(req.clone())?;
        run.as_object_mut().unwrap().remove("storage");
        for node in run["nodes"].as_object_mut().unwrap().values_mut() {
            node.as_object_mut().unwrap().remove("computed_frames");
        }
        let path = publish(&store, &run)?;
        verify(&path, None, None)?;
        let alternate = tempfile::tempdir()?;
        let mut other = req.clone();
        other["job"] = json!(alternate.path());
        other["fresh"] = json!(true);
        other["project"]["nodes"]["voice"]["graph"]["nodes"]["v"]["value"] = json!(0.8);
        let retired = publish(&store, &native(other)?)?;
        let retire = json!({"action":"collect","apply":true,"store":store,"retire":[retired]});
        req["retain"] = json!("all");
        req["base"] = json!(path);
        req["project"]["nodes"]["out"]["params"]["a"] = json!(0.6);
        for (parent, field) in [
            ("", "format"),
            ("", "retain"),
            ("/nodes/out", "retained"),
            ("", "environment"),
            ("/environment", "patch_sha256"),
            ("/environment", "changed patch"),
        ] {
            let mut bad = run.clone();
            if field == "changed patch" {
                bad["environment"]["patch_sha256"] = json!("0".repeat(64));
            } else {
                bad.pointer_mut(parent)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(field)
                    .unwrap();
            }
            fs::write(&path, serde_json::to_vec(&bad)?)?;
            let before = tree(root.path())?;
            assert!(verify(&path, None, None).is_err());
            assert!(collection::run(&retire).is_err(), "{field} collection");
            assert_eq!(tree(root.path())?, before);
            for output in [&store, &root.path().join("new")] {
                req["store"] = json!(output);
                for op in ["plan", "render"] {
                    req["action"] = json!(op);
                    assert!(native(req.clone()).is_err(), "{field} {op}");
                    assert!(super::iteration::locks(&req, true).is_err());
                    assert_eq!(tree(root.path())?, before);
                }
            }
        }
        fs::write(&path, serde_json::to_vec(&run)?)?;
        collection::run(&retire)?;
        assert!(!retired.exists());
        verify(&path, None, None)?;
        if retention != "metrics" {
            // A byte flip preserves file length and all the manifest fields.
            let file = store
                .join("objects")
                .join(text(&run["nodes"]["out"], "key"))
                .join("audio.npy");
            let clean = fs::read(&file)?;
            let mut corrupt = clean.clone();
            *corrupt.last_mut().unwrap() ^= 1;
            let other = root.path().join("other");
            drop(collection::lock(&other, true, false)?);
            fs::write(&file, corrupt)?;
            let before = tree(root.path())?;
            assert!(verify(&path, None, None).is_err());
            for output in [&store, &other, &root.path().join("new")] {
                req["store"] = json!(output);
                for fresh in [false, true] {
                    req["fresh"] = json!(fresh);
                    for op in ["plan", "render"] {
                        req["action"] = json!(op);
                        assert!(native(req.clone()).is_err());
                        assert!(super::iteration::locks(&req, op == "render").is_err());
                        assert_eq!(tree(root.path())?, before);
                    }
                }
            }
            req["fresh"] = json!(false);
            fs::write(&file, clean)?;
        }
        req["store"] = json!(store);
        let second = tempfile::tempdir()?;
        req["job"] = json!(second.path());
        let reused = native(req.clone())?;
        req["store"] = json!(root.path().join("fresh"));
        req.as_object_mut().unwrap().remove("base");
        let third = tempfile::tempdir()?;
        req["job"] = json!(third.path());
        let fresh = native(req)?;
        assert_eq!(
            reused["nodes"]["out"]["sha256"],
            fresh["nodes"]["out"]["sha256"]
        );
        assert_eq!(reused["nodes"]["voice"]["cached"], retention == "all");
        let fresh_dir = root.path().join("fresh");
        let mut wave = None;
        for (manifest, dir) in [(&reused, &store), (&fresh, &fresh_dir)] {
            let path = publish(dir, manifest)?;
            let destination = dir.with_extension("wav");
            verify(&path, Some(&destination), None)?;
            let bytes = fs::read(destination)?;
            if let Some(prior) = wave.replace(bytes.clone()) {
                assert_eq!(prior, bytes);
            }
        }
    }

    Ok(())
}
