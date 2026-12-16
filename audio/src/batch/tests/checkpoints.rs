//! Drive the offline kernel contract in Rust. A step source feeds an
//! accumulator with two frames of lookahead, so a wrong resume point is audible.
use super::*;

fn session() -> Result<Fixture> {
    let f = Fixture::new(
        json!({"format":"philoop.graph/1","frames":83,"rate":48000,"seed":4,"output":"out","nodes":{
            "voice":{"op":"kernel","source":"dsp.rs","capabilities":{"range":true,"event_causal":true},
                "events":[{"frame":3,"level":0.125},{"frame":53,"level":0.25}]},
            "send":{"op":"mix","inputs":{"bus":"voice"},"params":{"bus":0.75}},
            "fx":{"op":"kernel","source":"dsp.rs","inputs":{"dry":"send"},
                "capabilities":{"block":8,"lookahead":2,"checkpoint_every":2},
                "events":[{"frame":8,"reset":-0.25},{"frame":8,"reset":0.125}],
                "automation":{"gain":{"mode":"linear","points":[[1,0.5],[70,0.125]]}}},
            "out":{"op":"mix","inputs":{"wet":"fx","parallel":"voice"}}
        }}),
    )?;
    fs::write(f.root.path().join("dsp.rs"), b"callback fixture")?;
    Ok(f)
}

fn edit(f: &mut Fixture, at: usize) {
    f.project["nodes"]["voice"]["events"][1] = json!({"frame":at,"level":-0.25});
}

fn processor(task: &Value) -> Result<()> {
    let dir = Path::new(text(task, "directory"));
    let start = num(&task["start"]);
    let stop = num(&task["stop"]);
    let frames = num(&task["frames"]);
    let events = list(&task["node"]["events"]);
    let mut output = audio::Signal::new(1, stop - start)?;
    match text(task, "name") {
        "voice" => {
            for (i, x) in output.data.iter_mut().enumerate() {
                *x = events
                    .iter()
                    .filter(|e| num(&e["frame"]) <= start + i)
                    .map(|e| e["level"].as_f64().unwrap() as f32)
                    .sum();
            }
        }
        "fx" => {
            let length = (stop + 2).min(frames) - start;
            let input = store::read_npy(
                Path::new(text(&task["inputs"], "send")),
                1,
                length,
                [0, length],
            )?;
            let mut state = if start == 0 {
                0.0
            } else {
                assert_eq!(task["width"], 1);
                f64::from_le_bytes(fs::read(dir.join("carry"))?.try_into().unwrap())
            };
            let mut states = Vec::new();
            for (i, x) in output.data.iter_mut().enumerate() {
                let frame = start + i;
                for event in events.iter().filter(|e| num(&e["frame"]) == frame) {
                    state = event["reset"].as_f64().unwrap();
                }
                state = state * 0.875
                    + f64::from(input.data[i])
                    + f64::from(*input.data.get(i + 2).unwrap_or(&0.0)) * 0.25;
                *x = state as f32;
                if (frame + 1).is_multiple_of(16) && frame + 1 < frames {
                    states.extend(8u64.to_le_bytes());
                    states.extend(state.to_le_bytes());
                }
            }
            if task["save"] == true {
                fs::write(dir.join("states"), states)?;
            }
        }
        other => panic!("unexpected processor {other}"),
    }
    store::write_npy(&dir.join("output.npy"), &output)?;
    fs::write(dir.join("output.json"), br#"{"channels":1}"#)?;
    Ok(())
}

fn baseline(f: &Fixture) -> Result<(Value, PathBuf)> {
    let run = f.dispatch("render", json!({}), &mut processor)?;
    let path = f.save_run(&run)?;
    Ok((run, path))
}

#[test]
fn changed_block_event_contract_invalidates_legacy_audio_and_state() -> Result<()> {
    let f = session()?;
    let (old, base) = baseline(&f)?;
    let current = f.dispatch(
        "render",
        json!({"base":base,
        "environment":{"mix":{"backend":"rust"},"block_events":"local-v1"}}),
        &mut processor,
    )?;
    for id in ["fx", "out"] {
        assert_ne!(current["nodes"][id]["key"], old["nodes"][id]["key"]);
        assert_eq!(current["nodes"][id]["cached"], false);
        assert_eq!(current["nodes"][id]["computed_frames"], 83);
        assert!(current["nodes"][id]["resume"].is_null());
    }
    verify(&base, None, None)?;
    f.save_run(&current)?;
    Ok(())
}

#[test]
fn checkpoint_boundaries_account_for_lookahead_and_exact_event_edges() -> Result<()> {
    let mut f = session()?;
    let (run, base) = baseline(&f)?;
    assert_eq!(run["storage"]["checkpoint_bytes"], 40);
    let points = list(&run["nodes"]["fx"]["checkpoints"]["points"]);
    assert_eq!(
        points.iter().map(|p| num(&p["frame"])).collect::<Vec<_>>(),
        [16, 32, 48, 64, 80]
    );
    for (at, expected) in [
        (0, 0),
        (15, 0),
        (17, 0),
        (18, 16),
        (48, 32),
        (49, 32),
        (50, 48),
    ] {
        edit(&mut f, at);
        let dest = tempfile::tempdir()?;
        let mut opts = json!({"base":base,"start":51,"stop":82,"destination":dest.path()});
        let result = f.dispatch("preview", opts.clone(), &mut processor)?;
        assert_eq!(
            result["plan"]["nodes"]["fx"]["span"][0], expected,
            "edit at {at}"
        );
        let cold = tempfile::tempdir()?;
        opts["fresh"] = json!(true);
        opts["destination"] = json!(cold.path());
        let fresh = f.dispatch("preview", opts, &mut processor)?;
        assert_eq!(fresh["plan"]["totals"]["resumed_nodes"], json!([]));
        assert_eq!(
            fs::read(dest.path().join("0.npy"))?,
            fs::read(cold.path().join("0.npy"))?
        );
    }
    Ok(())
}

#[test]
fn sparse_preview_reads_early_windows_and_resumes_once_with_lookahead() -> Result<()> {
    let mut f = session()?;
    let (_, base) = baseline(&f)?;
    edit(&mut f, 53);
    let opts = json!({"base":base,"windows":[[65,66],[1,3],[55,57]],"targets":["fx","voice"]});
    let mut calls = Vec::new();
    let clips = f.dispatch("preview", opts, &mut |task| {
        calls.push((
            text(task, "name").to_owned(),
            num(&task["start"]),
            num(&task["stop"]),
        ));
        processor(task)
    })?;
    assert_eq!(
        calls,
        [("voice".to_owned(), 48, 74), ("fx".to_owned(), 48, 72)]
    );
    let plan = &clips["plan"];
    assert_eq!(plan["nodes"]["fx"]["prefix_reads"], json!([[1, 3]]));
    assert_eq!(plan["nodes"]["fx"]["resume"]["frame"], 48);
    assert_eq!(plan["nodes"]["fx"]["spans"], json!([[48, 72]]));
    assert_eq!(plan["nodes"]["send"]["spans"], json!([[48, 74]]));
    assert_eq!(plan["totals"]["checkpoint_bytes"], 8);
    assert_eq!(plan["totals"]["read_frames"], 4);
    assert_eq!(plan["totals"]["compute_frames"], 24 + 26 + 26);
    Ok(())
}

#[test]
fn resumed_commit_preserves_state_and_matches_a_fresh_render() -> Result<()> {
    let mut f = session()?;
    let (original, base) = baseline(&f)?;
    edit(&mut f, 53);
    let plan = f.native(
        "plan",
        json!({"base":base,"start":51,"stop":66,"targets":["out","voice","fx"]}),
    )?;
    assert_eq!(plan["nodes"]["fx"]["resume"]["frame"], 48);
    assert_eq!(plan["nodes"]["fx"]["input_span"], json!([48, 74]));
    assert_eq!(plan["nodes"]["fx"]["span"], json!([48, 72]));
    assert_eq!(plan["nodes"]["send"]["span"], json!([48, 74]));
    assert_eq!(plan["totals"]["checkpoint_bytes"], 8);
    assert_eq!(plan["totals"]["resumed_nodes"], json!(["fx"]));
    let revised = f.dispatch("render", json!({"base":base}), &mut processor)?;
    let fresh = f.dispatch("render", json!({"fresh":true}), &mut processor)?;
    assert_ne!(
        revised["nodes"]["out"]["sha256"],
        original["nodes"]["out"]["sha256"]
    );
    assert_eq!(revised["nodes"]["fx"]["resume"]["frame"], 48);
    for (name, row) in fields(&revised["nodes"]) {
        assert_eq!(row["sha256"], fresh["nodes"][name]["sha256"], "{name}");
    }
    assert_eq!(
        fs::read(f.object(&revised, "fx").join("checkpoints.bin"))?,
        fs::read(f.object(&fresh, "fx").join("checkpoints.bin"))?
    );
    f.save_run(&revised)?;
    Ok(())
}

#[test]
fn unchanged_prefix_uses_the_original_store_without_calling_processors() -> Result<()> {
    let mut f = session()?;
    let (run, base) = baseline(&f)?;
    edit(&mut f, 49);
    let elsewhere = f.root.path().join("elsewhere");
    let dest = tempfile::tempdir()?;
    let clip = f.native(
        "preview",
        json!({"base":base,"start":18,"stop":40,"store":elsewhere,"destination":dest.path()}),
    )?;
    assert_eq!(
        clip["plan"]["nodes"]["out"]["reasons"],
        json!(["unchanged_prefix"])
    );
    assert_eq!(clip["plan"]["totals"]["compute_frames"], 0);
    assert_eq!(clip["copied_input_bytes"], 0);
    assert!(!elsewhere.exists());
    let expected = store::signal(&f.object(&run, "out"), &run["nodes"]["out"], [18, 40])?;
    assert_eq!(
        store::read_npy(&dest.path().join("0.npy"), 1, 22, [0, 22])?.data,
        expected.data
    );
    Ok(())
}

#[test]
fn unsafe_changes_force_a_cold_start() -> Result<()> {
    let mut f = session()?;
    let (_, base) = baseline(&f)?;
    edit(&mut f, 53);
    let check = |p: Value| -> Result<()> {
        let plan = f.native(
            "plan",
            json!({"project":p,"base":base,"start":60,"stop":69}),
        )?;
        assert_eq!(plan["nodes"]["fx"]["span"][0], 0, "{p}");
        assert_eq!(plan["totals"]["resumed_nodes"], json!([]), "{p}");
        Ok(())
    };
    for key in ["seed", "rate", "frames"] {
        let mut p = f.project.clone();
        p[key] = json!(num(&p[key]) + 1);
        check(p)?;
    }
    for (node, key, value) in [
        ("send", "params", json!({"bus":0.5})),
        ("voice", "cache", json!(false)),
        ("fx", "automation", json!({})),
        ("fx", "params", json!({"x":1})),
    ] {
        let mut p = f.project.clone();
        p["nodes"][node][key] = value;
        check(p)?;
    }
    let mut p = f.project.clone();
    p["nodes"]["fx"]["events"].as_array_mut().unwrap().reverse();
    check(p)?;
    fs::write(f.root.path().join("dsp.rs"), b"changed")?;
    check(f.project.clone())
}

#[test]
fn unknown_causality_and_volatile_inputs_prevent_state_reuse() -> Result<()> {
    let mut f = session()?;
    f.project["nodes"]["voice"]["capabilities"]
        .as_object_mut()
        .unwrap()
        .remove("event_causal");
    let (_, base) = baseline(&f)?;
    edit(&mut f, 53);
    let plan = f.native("plan", json!({"base":base,"start":70,"stop":80}))?;
    assert_eq!(plan["nodes"]["fx"]["span"][0], 0);
    f.project["nodes"]["voice"]["cache"] = json!(false);
    let (volatile, _) = baseline(&f)?;
    assert!(volatile["nodes"]["fx"].get("checkpoints").is_none());
    assert_eq!(volatile["storage"]["checkpoint_bytes"], 0);
    Ok(())
}

#[test]
fn discarded_state_cannot_resume_but_a_retained_fresh_target_can() -> Result<()> {
    let mut f = session()?;
    let run = f.dispatch("render", json!({"retain":"targets"}), &mut processor)?;
    assert_eq!(run["storage"]["checkpoint_bytes"], 0);
    assert!(!f.object(&run, "fx").join("checkpoints.bin").exists());
    let old = f.save_run(&run)?;
    let fresh = f.dispatch(
        "render",
        json!({"retain":"targets","targets":["fx"],"fresh":true}),
        &mut processor,
    )?;
    let path = f.save_run(&fresh)?;
    edit(&mut f, 53);
    let plan = f.native("plan", json!({"base":old,"start":66,"stop":80}))?;
    assert_eq!(plan["nodes"]["fx"]["span"][0], 0);
    let clip = f.dispatch(
        "preview",
        json!({"base":path,"start":66,"stop":80}),
        &mut processor,
    )?;
    assert_eq!(clip["plan"]["nodes"]["fx"]["resume"]["frame"], 48);
    Ok(())
}

#[test]
fn corrupt_state_cannot_seed_a_preview_or_be_copied_into_a_commit() -> Result<()> {
    let mut f = session()?;
    let (run, base) = baseline(&f)?;
    let path = f.object(&run, "fx").join("checkpoints.bin");
    let mut data = fs::read(&path)?;
    data[16] ^= 1;
    fs::write(&path, &data)?;
    assert!(verify(&base, None, None)
        .unwrap_err()
        .to_string()
        .contains("corrupt checkpoint"));
    edit(&mut f, 53);
    let err = f
        .dispatch(
            "preview",
            json!({"base":base,"start":53,"stop":68}),
            &mut processor,
        )
        .unwrap_err();
    assert!(format!("{err:#}").contains("corrupt checkpoint"), "{err:#}");
    data[16] ^= 1;
    data[0] ^= 1;
    fs::write(path, data)?;
    let err = f
        .dispatch("render", json!({"base":base}), &mut processor)
        .unwrap_err();
    assert!(format!("{err:#}").contains("corrupt checkpoint"), "{err:#}");
    Ok(())
}

#[test]
fn relabelled_checkpoint_cannot_be_adopted_by_a_new_render_or_preview() -> Result<()> {
    let mut f = session()?;
    let (run, base) = baseline(&f)?;
    let path = f.object(&run, "fx").join("meta.json");
    let mut meta = read_json(&path)?;
    meta["checkpoints"]["points"][0]["frame"] = json!(8);
    fs::write(path, serde_json::to_vec(&meta)?)?;
    let err = f.native("render", json!({})).unwrap_err();
    assert!(format!("{err:#}").contains("checkpoint index"), "{err:#}");
    edit(&mut f, 53);
    let err = f
        .dispatch(
            "preview",
            json!({"base":base,"start":53,"stop":68}),
            &mut processor,
        )
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("checkpoint metadata changed"),
        "{err:#}"
    );
    Ok(())
}

#[test]
fn swapped_checkpointed_object_is_rejected_even_on_a_cache_hit() -> Result<()> {
    let mut f = session()?;
    let (base, _) = baseline(&f)?;
    let original = f.project.clone();
    edit(&mut f, 53);
    let (other, _) = baseline(&f)?;
    for file in fs::read_dir(f.object(&other, "fx"))? {
        let file = file?;
        fs::copy(file.path(), f.object(&base, "fx").join(file.file_name()))?;
    }
    let err = f
        .native(
            "preview",
            json!({"project":original,"start":52,"stop":72,"targets":["fx"]}),
        )
        .unwrap_err();
    assert!(format!("{err:#}").contains("checkpoint index"), "{err:#}");
    Ok(())
}
