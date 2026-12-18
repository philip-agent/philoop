//! Native workspace and exact playback/export proof. No device or Python.
use anyhow::{ensure, Result};
use philoop_music::{project, render, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::{io::Write, path::Path, process::Stdio, time::Instant};

const REED: &str = include_str!("../../audio/src/processor/reed.json");
const FOLD: &str = include_str!("../../tests/fixtures/processors/fold.json");

fn cli(path: &Path, request: Value) -> Result<Value> {
    let mut child = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-score"))
        .arg(path)
        .env("PATH", "")
        .env("PHILOOP_CLANG", "missing")
        .env("PHILOOP_FAUST", "missing")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())?;
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success(),
        "CLI {}",
        String::from_utf8_lossy(&out.stdout)
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}
#[test]
fn two_writers_and_revision_checkout() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.sqlite");
    let v = cli(&db, json!({"op":"create","frames":8193}))?;
    let mut human = Session::open_native(&db, "human", Stop::default())?;
    let req = json!({"op":"edit","expected":v["token"],"actor":"producer","edits":[{"path":["tracks","left"],"value":{"gain":0.5,"pan":-0.5}},{"path":["regions","a"],"value":[0,1024]}]});
    let next = cli(&db, req.clone())?;
    assert!(project(&db, req).is_err());
    let start = Instant::now();
    while human.status()["token"] != next["token"] {
        ensure!(start.elapsed().as_secs() < 4, "missing follower update");
        std::thread::sleep(std::time::Duration::from_millis(10));
        human.poll();
    }
    assert_eq!(human.span(&json!("a"))?, [0, 1024]);
    let path = d.path().join("branch.json");
    let rev = project(
        &db,
        json!({"op":"publish","expected":next["token"],"out":path}),
    )?;
    let copy = d.path().join("copy.sqlite");
    assert_eq!(
        cli(
            &path,
            json!({"op":"checkout","expected":rev["id"],"out":copy})
        )?["digest"],
        next["digest"]
    );
    assert_eq!(
        project(
            &db,
            json!({"op":"inspect","offset":-1,"expected":next["token"]})
        )?["digest"],
        v["digest"]
    );
    assert!(project(&db, json!({"op":"inspect","offset":-1})).is_err());
    for req in [
        json!({"op":"undo","expected":next["token"],"actor":"producer","global":false}),
        json!({"op":"undo","expected":next["token"],"actor":"producer","target":next["token"]}),
        json!({"op":"undo","expected":next["token"],"actor":"producer","global":true,"target":null}),
    ] {
        assert!(project(&db, req).is_err());
    }
    let undo = project(
        &db,
        json!({"op":"undo","expected":next["token"],"actor":"human","checked":v["digest"]}),
    )?;
    assert_eq!(undo["digest"], v["digest"]);
    for req in [
        json!({"op":"redo","expected":undo["token"],"actor":"producer"}),
        json!({"op":"redo","expected":undo["token"],"actor":"human","global":false}),
        json!({"op":"redo","expected":undo["token"],"actor":"human","target":v["token"]}),
        json!({"op":"redo","expected":undo["token"],"actor":"human","global":1}),
    ] {
        assert!(project(&db, req).is_err());
    }
    let redo = project(
        &db,
        json!({"op":"redo","expected":undo["token"],"actor":"producer","checked":next["digest"]}),
    )?;
    assert_eq!(redo["digest"], next["digest"]);
    let mut data: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    data["frames"] = json!(12345);
    std::fs::write(&path, data.to_string())?;
    assert!(project(&copy, json!({"op":"inspect"})).is_err());
    Ok(())
}
#[test]
fn implicit_backing_and_net_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("live.db");
    let initial = project(&db, json!({"op":"create","frames":96000}))?;
    let mut musician = Session::open_native(&db, "artist", Stop::default())?;
    musician.prepare(128, Output::Manual, Registry::default())?;
    musician.command(json!({"op":"play","epoch":0}))?;
    musician.pull(256)?;
    let path = json!(["tracks", "backing", "gain"]);
    let edit = |v: &Value, edits: Value| {
        project(
            &db,
            json!({"op":"edit","expected":v["token"],"actor":"producer","edits":edits}),
        )
    };
    let saved = edit(&initial, json!([{"path":path,"value":0.8}]))?;
    let start = Instant::now();
    while musician.status()["token"] != saved["token"] {
        ensure!(start.elapsed().as_secs() < 4, "follower did not converge");
        std::thread::sleep(std::time::Duration::from_millis(10));
        for event in musician.poll() {
            assert_eq!(event["kind"], "external");
        }
    }
    musician.pull(128)?;
    assert_eq!(musician.status()["frame"], 384);
    let changes = project(&db, json!({"op":"changes","since":initial["token"]}))?;
    assert_eq!(
        changes["changes"][0]["edits"],
        json!([{"path":["tracks","backing"],"value":{"gain":0.8}}])
    );
    musician.command(json!({"op":"commit","version":musician.status()["version"],"gesture":"gain","edits":[{"path":path,"value":0.51}]}))?;
    drain(&mut musician)?;
    let current = project(&db, json!({"op":"inspect"}))?;
    let formatted: Value = serde_json::from_str("0.5100")?;
    let noop=musician.command(json!({"op":"commit","version":musician.status()["version"],"gesture":"formatted","edits":[{"path":path,"value":formatted}]}))?;
    assert!(noop["operation"].is_null());
    assert_eq!(
        edit(&current, json!([{"path":path,"value":formatted}]))?["token"],
        current["token"]
    );
    musician.command(json!({"op":"undo","version":musician.status()["version"]}))?;
    drain(&mut musician)?;
    assert_eq!(
        project(&db, json!({"op":"inspect"}))?["score"]["tracks"]["backing"]["gain"],
        0.8
    );
    drop(musician);
    let current = project(&db, json!({"op":"inspect"}))?;
    let other = edit(&current, json!([{"path":path,"value":0.25}]))?;
    let undone = project(
        &db,
        json!({"op":"undo","actor":"producer","expected":other["token"]}),
    )?;
    let neutral = edit(
        &undone,
        serde_json::from_str(
            r#"[{"path":["tracks","backing","gain"],"value":0.6},{"path":["tracks","backing","gain"],"value":8e-01}]"#,
        )?,
    )?;
    assert_eq!(neutral["token"], undone["token"]);
    assert_eq!(neutral["can_redo"], true);
    let redo = project(
        &db,
        json!({"op":"redo","actor":"producer","expected":neutral["token"]}),
    )?;
    assert_eq!(redo["digest"], other["digest"]);
    let mixed = edit(
        &redo,
        serde_json::from_str(
            r#"[{"path":["tracks","backing","gain"],"value":0.2500},{"path":["regions","intro"],"value":[12,48]}]"#,
        )?,
    )?;
    let changes = project(&db, json!({"op":"changes","since":redo["token"]}))?;
    assert_eq!(
        changes["changes"][0]["edits"],
        json!([{"path":["regions","intro"],"value":[12,48]}])
    );
    let float = edit(&mixed, json!([{"path":path,"value":1.0}]))?;
    let int = edit(&float, json!([{"path":path,"value":1}]))?;
    assert_ne!(int["digest"], float["digest"]);
    assert_ne!(int["token"], float["token"]);
    Ok(())
}

fn drain(session: &mut Session) -> Result<()> {
    let start = Instant::now();
    while session.status()["pending"] != 0 {
        ensure!(start.elapsed().as_secs() < 4, "pending write");
        std::thread::sleep(std::time::Duration::from_millis(5));
        session.poll();
    }
    Ok(())
}

#[test]
fn neutral_number_edits_preserve_exact_timing_for_every_writer() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("beats.db");
    let wav = d.path().join("tap.wav");
    let mut f = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..1024 {
        f.write_sample(if i == 0 { 16384i16 } else { 0 })?;
    }
    f.finalize()?;
    // Two decimal spellings of one JS Number straddle the rounding boundary.
    let exact: Value = serde_json::from_str("0.0088124999999999992")?;
    let js = json!(0.0088125);
    assert_eq!(exact.as_f64(), js.as_f64());
    let initial = cli(
        &db,
        json!({"op":"create","frames":1024,"files":{"tap.wav":philoop_engine::batch::sha(&wav)?},
        "score":{"tracks":{"clicks":{}},"takes":{"dry":"tap.wav"},
            "clips":{"tap":{"track":"clicks","take":"dry","span":[{"beat":exact},500]}}}}),
    )?;
    let open = || -> Result<Session> {
        let mut s = Session::open_native(&db, "player", Stop::default())?;
        s.prepare(128, Output::Manual, Registry::default())?;
        Ok(s)
    };
    let check = |s: &mut Session, beat: &Value, frame: usize| -> Result<()> {
        drain(s)?;
        let v = cli(&db, json!({"op":"inspect"}))?;
        assert_eq!(v["token"], s.status()["token"]);
        assert_eq!(
            s.object("clips", "tap")["value"],
            v["score"]["clips"]["tap"]
        );
        assert_eq!(&v["score"]["clips"]["tap"]["span"][0]["beat"], beat);
        assert_eq!(
            v["project"]["nodes"]["score/clip/tap"]["params"]["start"],
            frame
        );
        s.command(json!({"op":"play","epoch":s.status()["epoch"]}))?;
        let heard = s.pull(1024)?;
        assert_eq!(heard.iter().position(|x| x[0] != 0.), Some(frame));
        assert!(
            heard
                == render(
                    &db,
                    v["token"].as_str().unwrap(),
                    0,
                    1024,
                    Registry::default()
                )?
        );
        Ok(())
    };
    let mut s = open()?;
    check(&mut s, &exact, 211)?;
    let span = |beat: &Value, stop: u64| json!({"path":["clips","tap","span"],"value":[{"beat":beat},stop]});
    let peer = |edits: Value| {
        cli(
            &db,
            json!({"op":"edit","actor":"peer","expected":initial["token"],"edits":edits}),
        )
    };
    assert_eq!(peer(json!([span(&js, 500)]))?["token"], initial["token"]);
    let gain = json!({"path":["tracks","clicks","gain"],"value":0.5});
    let saved = peer(json!([span(&js, 500), gain]))?;
    let start = Instant::now();
    while s.status()["token"] != saved["token"] {
        ensure!(start.elapsed().as_secs() < 4, "peer edit not delivered");
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.poll();
    }
    let log = project(&db, json!({"op":"changes","since":initial["token"]}))?;
    assert_eq!(log["changes"][0]["edits"], json!([gain]));
    check(&mut s, &exact, 211)?;
    let commit = |s: &mut Session, id: &str, e: Value| {
        s.command(json!({"op":"commit","version":s.status()["version"],"gesture":id,"edits":[e]}))
    };
    assert!(commit(&mut s, "noop", span(&js, 500))?["operation"].is_null());
    commit(
        &mut s,
        "gain",
        json!({"path":["tracks","clicks","gain"],"value":0.25}),
    )?;
    check(&mut s, &exact, 211)?;
    // The unchanged endpoint of a genuinely different span is still exact.
    commit(&mut s, "shorten", span(&js, 212))?;
    check(&mut s, &exact, 211)?;
    let boundary = json!("141/16000");
    commit(&mut s, "exact", span(&boundary, 500))?;
    check(&mut s, &boundary, 212)?;
    for (op, beat, frame) in [("undo", &exact, 211), ("redo", &boundary, 212)] {
        s.command(json!({"op":op,"version":s.status()["version"]}))?;
        check(&mut s, beat, frame)?;
    }
    drop(s);
    let mut s = open()?;
    check(&mut s, &boundary, 212)?;
    let above: Value = serde_json::from_str("0.008812500000000002")?;
    commit(&mut s, "above", span(&above, 500))?;
    check(&mut s, &above, 212)?;
    Ok(())
}

#[test]
fn plain_score_projection_agrees_with_preflight() -> Result<()> {
    let d = tempfile::tempdir()?;
    let draft = d.path().join("plain.json");
    let db = d.path().join("plain.db");
    let graph = json!({"format":"philoop.graph/1","frames":512,"rate":48000,"output":"quiet","nodes":{"quiet":{"op":"patch","graph":{"nodes":{"zero":{"op":"control","value":0}},"outputs":["zero","zero"]}}}});
    std::fs::write(&draft, graph.to_string())?;
    let expected = project(&draft, json!({"op":"inspect_json"}))?;
    let plain = project(
        &draft,
        json!({"op":"checkout","expected":expected["digest"],"out":db}),
    )?;
    let one = project(
        &db,
        json!({"op":"edit","expected":plain["token"],"actor":"a","edits":[{"path":["tracks"],"value":{}}]}),
    )?;
    let mut remove = json!({"op":"edit","expected":one["token"],"actor":"a","playable":true,"edits":[{"path":["tracks"]}]});
    assert!(project(&db, remove.clone()).is_err());
    assert_eq!(
        project(&db, json!({"op":"inspect"}))?["token"],
        one["token"]
    );
    remove["playable"] = json!(false);
    let two = project(&db, remove)?;
    assert_eq!(two["project"]["output"], "quiet");
    assert_eq!(
        two["digest"],
        project(&db, json!({"op":"inspect"}))?["digest"]
    );
    Ok(())
}

#[test]
fn media_is_pinned_across_undo_and_external_changes() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("w.sqlite");
    let first = project(&db, json!({"op":"create","frames":512}))?;
    let wav = d.path().join("dry.wav");
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for _ in 0..512 {
        writer.write_sample(4096i16)?;
    }
    writer.finalize()?;
    let mut edit = json!({"op":"edit","actor":"a","expected":first["token"],"edits":[{"path":["takes","one"],"value":"dry.wav"},{"path":["clips","line"],"value":{"take":"one","span":[0,512],"fade_out":2}}]});
    assert!(project(&db, edit.clone()).is_err());
    edit["files"] = json!({"dry.wav":philoop_engine::batch::sha(&wav)?});
    let next = project(&db, edit.clone())?;
    let audio = render(
        &db,
        next["token"].as_str().unwrap(),
        3,
        512,
        Registry::default(),
    )?;
    assert_eq!(audio[0], [0.125; 2]);
    assert_eq!(audio[508], [0.; 2]);
    let bundle = d.path().join("with-media");
    let result = project(
        &db,
        json!({"op":"bundle","expected":next["token"],"out":bundle}),
    )?;
    project(
        &bundle.join("play.json"),
        json!({"op":"verify","expected":result["play"]}),
    )?;
    let prior = project(
        &db,
        json!({"op":"undo","actor":"a","expected":next["token"]}),
    )?;
    // Simulate missing archived media after an Undo.
    // Only a fresh explicit reactivation may retain the returned bytes.
    rusqlite::Connection::open(&db)?.execute("DELETE FROM evidence", [])?;
    let prior = project(
        &db,
        json!({"op":"edit","actor":"a","expected":prior["token"],"edits":[{"path":["tracks","backing","gain"],"value":0.8}]}),
    )?;
    assert!(project(&db,json!({"op":"recover","name":"dry.wav","out":d.path().join("missing.wav"),"expected":prior["token"]})).is_err());
    edit["expected"] = prior["token"].clone();
    let again = project(&db, edit.clone())?;
    let prior = project(
        &db,
        json!({"op":"undo","actor":"a","expected":again["token"]}),
    )?;
    std::fs::write(&wav, "different")?;
    let recovered = d.path().join("restored.wav");
    let receipt = project(
        &db,
        json!({"op":"recover","name":"dry.wav","out":recovered,"expected":prior["token"]}),
    )?;
    assert_eq!(receipt["sha256"], next["files"]["dry.wav"]);
    edit["expected"] = prior["token"].clone();
    edit["files"] = json!({"dry.wav":philoop_engine::batch::sha(&wav)?});
    assert!(project(&db, edit).is_err());
    assert!(project(
        &db,
        json!({"op":"redo","actor":"a","expected":prior["token"]})
    )
    .is_err());
    Ok(())
}
fn build(db: &Path, token: &Value, id: &str, spec: &Value) -> Result<Value> {
    let hash = project(db, json!({"op":"digest","spec":spec}))?;
    let voice = spec["kind"] == "instrument";
    let result = project(
        db,
        json!({"op":"build","expected":token,"spec":spec,"authorized_digest":hash["digest"],"id":id,
        "voices":if voice {2}else{1},"release":if voice{1000}else{0}}),
    )?;
    Ok(result["candidate"].clone())
}
#[test]
#[ignore = "explicitly compile reviewed reed variants"]
fn net_gesture_matches_cold_writer_and_preserves_selective_history() -> Result<()> {
    let d = tempfile::tempdir()?;
    let mut spec: Value = serde_json::from_str(REED)?;
    let seed = d.path().join("seed.db");
    let v = project(&seed, json!({"op":"create","frames":2000}))?;
    let original = build(&seed, &v["token"], "reed", &spec)?;
    let start = project(
        &seed,
        json!({"op":"adopt_direct","expected":v["token"],"actor":"writer","candidate":original,"authorized":[original["node"]["identity"]],"edits":[
            {"path":["tracks","lead"],"value":{"instruments":["reed"]}},
            {"path":["notes","a"],"value":{"instrument":"reed","pitch":60,"velocity":72,"span":[0,1600]}}
        ]}),
    )?;
    spec["source"] = json!(spec["source"].as_str().unwrap().replace("1.3f", "0.95f"));
    for live in [false, true] {
        let db = d.path().join(format!("{live}.db"));
        let copy = project(
            &db,
            json!({"op":"create","score":start["score"],"frames":2000}),
        )?;
        let changed = build(&db, &copy["token"], "reed", &spec)?;
        let saved = project(
            &db,
            json!({"op":"adopt_direct","expected":copy["token"],"actor":"writer","candidate":changed,"authorized":[changed["node"]["identity"]],"edits":[
                {"path":["notes","a","pitch"],"value":72}
            ]}),
        )?;
        let pitch = json!(["notes", "a", "pitch"]);
        let velocity = json!(["notes", "a", "velocity"]);
        let edits = json!([{"path":pitch,"value":73},{"path":velocity,"value":90},{"path":pitch,"value":72}]);
        if live {
            let mut s = Session::open_native(&db, "other", Stop::default())?;
            s.command(json!({"op":"commit","version":s.status()["version"],"gesture":"drag","edits":edits}))?;
            drain(&mut s)?;
            for op in ["undo", "redo"] {
                s.command(json!({"op":op,"version":s.status()["version"]}))?;
                drain(&mut s)?;
            }
        } else {
            project(
                &db,
                json!({"op":"edit","expected":saved["token"],"actor":"other","edits":edits}),
            )?;
        }
        let log = cli(&db, json!({"op":"changes","since":saved["token"]}))?;
        assert_eq!(
            log["changes"].as_array().unwrap().len(),
            if live { 3 } else { 1 }
        );
        for (i, row) in log["changes"].as_array().unwrap().iter().enumerate() {
            assert_eq!(
                row["edits"],
                json!([{"path":velocity,"value":if i==1 {72}else{90}}])
            );
        }
        let head = cli(&db, json!({"op":"inspect"}))?;
        let undone = reverse(&db, &head, &saved)?;
        assert_eq!(undone["score"]["notes"]["a"]["pitch"], 60);
        assert_eq!(undone["score"]["notes"]["a"]["velocity"], 90);
        let redone = reverse(&db, &undone, &undone)?;
        assert_eq!(redone["digest"], head["digest"]);
        let mut v = redone.clone();
        for n in [73, 72] {
            v = project(
                &db,
                json!({"op":"edit","expected":v["token"],"actor":"other","edits":[{"path":pitch,"value":n}]}),
            )?;
        }
        assert!(project(
            &db,
            json!({"op":"preview_revert","target":redone["token"],"expected":v["token"]})
        )
        .is_err());
    }
    Ok(())
}

#[test]
#[ignore = "explicitly build the reviewed C reed fixture"]
fn schedule_dependencies_survive_neutral_controls_and_json_transport() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("lanes.sqlite");
    let v = project(&db, json!({"op":"create","frames":8192}))?;
    let mut spec: Value = serde_json::from_str(REED)?;
    spec["controls"][1]["default"] = json!(1);
    let mut reed = build(&db, &v["token"], "reed", &spec)?;
    reed["node"]["params"] = json!({"level":0.5});
    // JSON.stringify emits 440, 1 and 0 for integral floating-point numbers.
    for c in reed["node"]["spec"]["controls"].as_array_mut().unwrap() {
        for field in ["min", "max", "default"] {
            let n = c[field].as_f64().unwrap();
            if n.fract() == 0. {
                c[field] = json!(n as i64);
            }
        }
    }
    let mut second = reed.clone();
    second["id"] = json!("second");
    second["node"]["params"]["level"] = json!(0.25);
    let mut req = json!({"op":"check","actor":"artist","expected":v["token"],"candidates":[reed,second],"authorized":[reed["node"]["identity"]],"edits":[
        {"path":["tracks","lead"],"value":{"instruments":["reed","second"]}},
        {"path":["notes","a"],"value":{"instrument":"reed","pitch":60,"velocity":86,"span":[2048,4096]}}
    ]});
    let mut bad = req.clone();
    bad["candidates"][0]["node"]["spec"]["controls"][0]["default"] = json!(440.00000001);
    assert!(project(&db, bad).is_err());
    req["checked"] = project(&db, req.clone())?["digest"].clone();
    req["op"] = json!("adopt");
    let accepted = project(&db, req)?;
    let unchanged = project(
        &db,
        json!({"op":"edit","actor":"writer","expected":accepted["token"],
        "edits":[{"path":["instruments","reed"],"value":reed["node"]}]}),
    )?;
    assert_eq!(unchanged["token"], accepted["token"]);
    let mut js = accepted["project"].clone();
    js["metadata"]["arrangement"]["score"]["instruments"]["reed"] = reed["node"].clone();
    let row = &mut js["nodes"]["score/instrument/reed"];
    row["spec"] = reed["node"]["spec"].clone();
    for lane in row["schedules"].as_array_mut().unwrap() {
        for e in lane.as_array_mut().unwrap() {
            let n = e["value"].as_f64().unwrap();
            if n.fract() == 0. {
                e["value"] = json!(n as i64);
            }
        }
    }
    let score = js["metadata"]["arrangement"]["score"].clone();
    let clone = d.path().join("from-json.db");
    assert_eq!(
        project(&clone, json!({"op":"create","frames":8192,"score":score}))?["digest"],
        accepted["digest"]
    );
    assert_eq!(
        project(&db, json!({"op":"arrange","project":js,"score":score}))?,
        accepted["project"]
    );
    js["nodes"]["score/instrument/reed"]["schedules"][0][0]["value"] = json!(1);
    assert!(project(&db, json!({"op":"arrange","project":js,"score":score})).is_err());
    let mut reg = Registry::default();
    reg.authorize(reed["node"]["identity"].as_str().unwrap());
    let mut player = Session::open_native(&db, "artist", Stop::default())?;
    player.prepare(128, Output::Manual, reg.clone())?;
    player.command(json!({"op":"play","epoch":0}))?;
    let mut prior = player.pull(8192)?;
    assert!(prior[..2048].iter().flatten().all(|&v| v == 0.));
    assert!(prior[2048..4096].iter().flatten().any(|v| v.abs() > 0.01));
    assert!(prior[7600..].iter().flatten().all(|v| v.abs() < 1e-6));
    for (i, edit) in [
        json!({"path":["notes","a","pitch"],"value":72}),
        json!({"path":["notes","a","instrument"],"value":"second"}),
        json!({"path":["notes","a"]}),
    ]
    .into_iter()
    .enumerate()
    {
        player.command(json!({"op":"commit","version":player.status()["version"],"gesture":format!("step{i}"),"edits":[edit,
            {"path":["instruments","reed","params","level"],"value":0.5},
            {"path":["instruments","second","params","level"],"value":0.25}
        ]}))?;
        drain(&mut player)?;
        let current = cli(&db, json!({"op":"inspect"}))?;
        player.command(json!({"op":"play","epoch":0}))?;
        let heard = player.pull(8192)?;
        assert_ne!(prior, heard);
        assert_eq!(
            heard,
            render(
                &db,
                current["token"].as_str().unwrap(),
                0,
                8192,
                reg.clone()
            )?
        );
        prior = heard;
    }
    assert!(prior.iter().flatten().all(|&v| v == 0.));
    Ok(())
}

#[test]
#[ignore = "explicitly build reviewed C and Faust fixtures with local compilers"]
fn native_proof() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.sqlite");
    let v = cli(&db, json!({"op":"create","frames":12003}))?;
    let t = &v["token"];
    let mut synth: Value = serde_json::from_str(REED)?;
    let fx: Value = serde_json::from_str(FOLD)?;
    let start = Instant::now();
    let a = build(&db, t, "reed", &synth)?;
    let b = build(&db, t, "fold", &fx)?;
    eprintln!("both builds {:?}", start.elapsed());
    let ids = json!([a["node"]["identity"], b["node"]["identity"]]);
    let mut req = json!({"op":"check","expected":t,"actor":"producer","candidates":[a,b],"edits":[
        {"path":["tracks","melody"],"value":{"instruments":["reed"],"effects":["fold"]}},
        {"path":["notes","one"],"value":{"instrument":"reed","pitch":60,"velocity":64,"span":[31,6000]}},
        {"path":["notes","two"],"value":{"instrument":"reed","pitch":67,"velocity":40,"span":[4000,9000]}}
    ]});
    assert!(project(&db, req.clone()).is_err());
    req["authorized"] = ids.clone();
    let mut invalid = req.clone();
    invalid["edits"][1]["value"]["pitch"] = json!(200);
    assert!(project(&db, invalid).is_err());
    invalid = req.clone();
    invalid["candidates"][1]["node"]["artifact"]["wasm"] = json!("AA==");
    assert!(project(&db, invalid).is_err());
    let mut check = req.clone();
    check["op"] = json!("check");
    let preview = project(&db, check)?;
    assert_eq!(project(&db, json!({"op":"inspect"}))?["token"], *t);
    req["op"] = json!("adopt");
    assert!(project(&db, req.clone()).is_err());
    req["checked"] = preview["digest"].clone();
    invalid = req.clone();
    invalid["edits"][1]["value"]["pitch"] = json!(50);
    assert!(project(&db, invalid).is_err());
    let next = project(&db, req.clone())?;
    assert_eq!(preview["digest"], next["digest"]);
    assert!(project(&db, req).is_err());
    let t = &next["token"];
    let mut registry = Registry::default();
    for id in ids.as_array().unwrap() {
        registry.authorize(id.as_str().unwrap());
    }
    let start = Instant::now();
    let mut human = Session::open_native(&db, "human", Stop::default())?;
    eprintln!("cold open {:?}", start.elapsed());
    human.prepare(128, Output::Manual, registry.clone())?;
    human.command(json!({"op":"play","epoch":0}))?;
    let heard = human.pull(12003)?;
    let peak = heard.iter().flatten().map(|x| x.abs()).fold(0., f32::max);
    eprintln!("peak {peak}, status {}", human.status());
    assert!(peak > 0.1 && heard[9000..9500].iter().any(|x| x[0] != 0.));
    let wav = d.path().join("mix.wav");
    cli(
        &db,
        json!({"op":"export","expected":t,"out":wav,"authorized":ids}),
    )?;
    let samples = hound::WavReader::open(&wav)?
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    assert!(heard.iter().flatten().copied().eq(samples));
    let bundle = d.path().join("handoff");
    let result = cli(
        &db,
        json!({"op":"bundle","expected":t,"out":bundle,"authorized":ids}),
    )?;
    let rev = bundle.join("edit/revision.json");
    let copy = bundle.join("edit/local.sqlite");
    let fresh = cli(
        &rev,
        json!({"op":"checkout","out":copy,"expected":result["revision"]}),
    )?;
    assert_eq!(
        render(
            &copy,
            fresh["token"].as_str().unwrap(),
            0,
            12003,
            registry.clone()
        )?,
        heard
    );
    let frozen = cli(
        &bundle.join("play.json"),
        json!({"op":"verify","expected":result["play"]}),
    )?;
    philoop_engine::batch::project::validate(&frozen["project"], &["master".into()])?;
    assert!(human.command(json!({"op":"commit","version":1,"gesture":"third","edits":[{"path":["notes","third"],"value":{"instrument":"reed","pitch":72,"velocity":80,"span":[6010,7000]}}]})).is_err());
    assert!(human.command(json!({"op":"commit","version":1,"gesture":"bad-param","edits":[{"path":["effects","fold","params","drive"],"value":3.0}]})).is_err());
    human.command(json!({"op":"audition","version":1,"gesture":"temporary","edits":[{"path":["effects","fold","params"],"value":{"drive":0.0}}]}))?;
    human.command(json!({"op":"play","epoch":0}))?;
    assert_ne!(human.pull(12003)?, heard);
    human.command(json!({"op":"cancel","version":2}))?;
    human.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(human.pull(12003)?, heard);
    let mut trap = synth.clone();
    trap["source"] =
        json!("void tick(float hz,const float *c,float *l,float *r){__builtin_trap();}");
    let bad = build(&db, t, "reed", &trap)?;
    assert!(project(&db,json!({"op":"adopt_direct","expected":t,"actor":"agent","candidate":bad,"authorized":[bad["node"]["identity"],ids[1]]})).is_err());
    let mut replacement = synth.clone();
    replacement["source"] = json!(synth["source"].as_str().unwrap().replace("1.3f", "0.8f"));
    let alternate = build(&db, t, "reed", &replacement)?;
    let stale = json!({"op":"adopt_direct","expected":t,"actor":"agent","candidate":alternate,"authorized":[alternate["node"]["identity"],ids[1]]});
    synth["source"] = json!("syntax error");
    assert!(build(&db, t, "reed", &synth).is_err());
    assert_eq!(
        render(&db, t.as_str().unwrap(), 4000, 10000, registry.clone())?,
        heard[4000..10000]
    );
    let edits = json!([{"path":["notes","one","pitch"],"value":65},{"path":["effects","fold","params","drive"],"value":0.8}]);
    human.command(json!({"op":"commit","version":human.status()["version"],"gesture":"transpose","edits":edits}))?;
    let start = Instant::now();
    while human.status()["pending"] != 0 {
        ensure!(start.elapsed().as_secs() < 4, "pending write");
        std::thread::sleep(std::time::Duration::from_millis(5));
        human.poll();
    }
    let current = cli(&db, json!({"op":"inspect"}))?;
    assert_eq!(current["score"]["notes"]["one"]["pitch"], 65);
    assert_eq!(current["authorizations"], next["authorizations"]);
    let edited = render(
        &db,
        current["token"].as_str().unwrap(),
        0,
        12003,
        registry.clone(),
    )?;
    assert!(project(&db, stale).is_err());
    assert_ne!(edited, heard);
    human.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(human.pull(12003)?, edited);
    let undo = cli(
        &db,
        json!({"op":"undo","global":true,"actor":"editor","expected":current["token"]}),
    )?;
    assert_eq!(
        render(
            &db,
            undo["token"].as_str().unwrap(),
            0,
            12003,
            registry.clone()
        )?,
        heard
    );
    let mut unit = replacement.clone();
    unit["source"] = json!(replacement["source"]
        .as_str()
        .unwrap()
        .replace("0.8f", "color()"));
    let deps = json!({"color":"static float color(void){return 0.8f;}"});
    let hash = project(&db, json!({"op":"digest","spec":unit,"dependencies":deps}))?;
    let candidate=project(&db,json!({"op":"build","spec":unit,"dependencies":deps,"id":"reed","voices":2,"release":1000,"authorized_digest":hash["digest"],"expected":undo["token"]}))?["candidate"].clone();
    assert_eq!(candidate["node"]["dependencies"], deps);
    let revised = cli(
        &db,
        json!({"op":"adopt_direct","expected":undo["token"],"actor":"agent","candidate":candidate,"authorized":[candidate["node"]["identity"],ids[1]]}),
    )?;
    assert_eq!(revised["reversible"], true);
    assert_eq!(
        revised["score"]["instruments"]["reed"]["spec"]["source"],
        unit["source"]
    );
    assert!(render(
        &db,
        revised["token"].as_str().unwrap(),
        0,
        12003,
        registry.clone()
    )
    .is_err());
    registry.authorize(candidate["node"]["identity"].as_str().unwrap());
    assert_ne!(
        render(
            &db,
            revised["token"].as_str().unwrap(),
            0,
            12003,
            registry.clone()
        )?,
        heard
    );
    let original = cli(
        &db,
        json!({"op":"undo","global":true,"actor":"human","expected":revised["token"]}),
    )?;
    assert_eq!(
        render(&db, original["token"].as_str().unwrap(), 0, 12003, registry)?,
        heard
    );
    let fresh=project(&db,json!({"op":"build","spec":unit,"dependencies":deps,"id":"reed","voices":2,"release":1000,"authorized_digest":hash["digest"],"expected":original["token"]}))?["candidate"].clone();
    let sound = cli(
        &db,
        json!({"op":"adopt_direct","expected":original["token"],"actor":"agent","candidate":fresh,"authorized":[fresh["node"]["identity"],ids[1]]}),
    )?;
    let pitch = cli(
        &db,
        json!({"op":"edit","expected":sound["token"],"actor":"human","edits":[{"path":["notes","one","pitch"],"value":71}]}),
    )?;
    assert!(project(
        &db,
        json!({"op":"undo","expected":pitch["token"],"actor":"agent"})
    )
    .is_err());
    let preview = cli(
        &db,
        json!({"op":"preview_revert","expected":pitch["token"],"target":sound["token"]}),
    )?;
    assert_eq!(preview["score"]["notes"]["one"]["pitch"], 71);
    assert_eq!(preview["score"]["instruments"]["reed"]["identity"], ids[0]);
    let mut revert = json!({"op":"revert","actor":"agent","expected":pitch["token"],"target":sound["token"],"checked":preview["digest"]});
    assert!(project(&db, revert.clone()).is_err());
    revert["authorized"] = ids.clone();
    let mut bad = revert.clone();
    bad["edits"] = json!([{"path":["notes","one","pitch"],"value":68}]);
    assert!(project(&db, bad).is_err());
    let back = cli(&db, revert.clone())?;
    assert!(project(&db, revert).is_err());
    let redo = reverse(&db, &back, &back)?;
    assert_eq!(redo["digest"], pitch["digest"]);
    let knob = cli(
        &db,
        json!({"op":"edit","expected":redo["token"],"actor":"agent","edits":[{"path":["instruments","reed","params","level"],"value":0.35}]}),
    )?;
    let peer: Value = serde_json::from_str("0.3500")?;
    let neutral = cli(
        &db,
        json!({"op":"edit","expected":knob["token"],"actor":"human","edits":[
            {"path":["instruments","reed","params","level"],"value":peer}
        ]}),
    )?;
    assert_eq!(neutral["token"], knob["token"]);
    assert!(neutral.get("reversible").is_none());
    let later = cli(
        &db,
        json!({"op":"edit","expected":knob["token"],"actor":"human","edits":[
            {"path":["instruments","reed","params","level"],"value":peer},
            {"path":["notes","two","pitch"],"value":76}]}),
    )?;
    let reset = reverse(&db, &later, &knob)?;
    assert_eq!(reset["score"]["notes"]["two"]["pitch"], 76);
    assert_eq!(reset["score"]["instruments"]["reed"]["params"], json!({}));
    assert!(project(
        &db,
        json!({"op":"preview_revert","expected":reset["token"],"target":redo["token"]})
    )
    .unwrap_err()
    .to_string()
    .contains("conflict"));
    let reapplied = reverse(&db, &reset, &reset)?;
    assert_eq!(reapplied["digest"], later["digest"]);
    Ok(())
}

fn reverse(db: &Path, head: &Value, target: &Value) -> Result<Value> {
    assert_eq!(target["reversible"], true);
    let p = cli(
        db,
        json!({"op":"preview_revert","expected":head["token"],"target":target["token"]}),
    )?;
    let result = cli(
        db,
        json!({"op":"revert","actor":"agent","expected":head["token"],"target":target["token"],"checked":p["digest"],"authorized":p["authorizations"]}),
    )?;
    assert_eq!(result["digest"], p["digest"]);
    Ok(result)
}

#[test]
fn session_cli_and_editable_drafts() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.sqlite");
    let v = cli(&db, json!({"op":"create","frames":1024}))?;
    let draft = d.path().join("proposal.json");
    std::fs::write(&draft, v["project"].to_string())?;
    let info = cli(&draft, json!({"op":"inspect_json"}))?;
    let copy = d.path().join("copy.sqlite");
    let checkout = cli(
        &draft,
        json!({"op":"checkout","expected":info["digest"],"out":copy}),
    )?;
    assert_eq!(checkout["digest"], v["digest"]);
    let mut child = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-score"))
        .arg(&db)
        .arg("--session")
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut pipe = child.stdin.take().unwrap();
    for cmd in [
        json!({"op":"open","expected":v["token"],"actor":"pianist"}),
        json!({"op":"prepare"}),
        json!({"op":"play","epoch":0,"visits":[[40,1024]]}),
        json!({"op":"pull","frames":128}),
        json!({"op":"stop"}),
        json!({"op":"play","epoch":0}),
    ] {
        writeln!(pipe, "{cmd}")?;
    }
    drop(pipe);
    let out = child.wait_with_output()?;
    let replies = String::from_utf8(out.stdout)?
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(replies[3]["status"]["frame"], 168);
    assert_eq!(replies[3]["audio"].as_array().unwrap().len(), 128);
    assert!(replies[5]["error"].as_str().unwrap().contains("stale"));
    Ok(())
}

#[test]
fn timing_controls_and_source_authorization() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("music.sqlite");
    let mut bad = json!({"op":"create","frames":100,"score":{"tempo":[[1,120]]}});
    assert!(project(&path, bad.clone()).is_err());
    bad["score"] = json!({"tempo":[[0,120],[0,130]]});
    assert!(project(&path, bad).is_err());
    let visits = project(
        &path,
        json!({"op":"route","frames":48000,"rate":48000,"score":{"tempo":[[0,120],[1,60]],"regions":{"end":[{"beat":"1/3"},{"beat":"3/2"}]}},"visits":["end","end"]}),
    )?;
    assert_eq!(visits, json!([[8000, 48000], [8000, 48000]]));
    let v = project(&path, json!({"op":"create","frames":1024}))?;
    let spec: Value = serde_json::from_str(REED)?;
    let source = json!({"op":"digest","spec":spec,"dependencies":{"filter":"float filter(float x){return x;}"}});
    let digest = project(&path, source)?;
    let changed = json!({"op":"build","id":"reed","expected":v["token"],"authorized_digest":digest["digest"],"spec":spec,"dependencies":{"filter":"float filter(float x){return x*x;}"}});
    assert!(project(&path, changed)
        .unwrap_err()
        .to_string()
        .contains("source digest mismatch"));
    assert!(project(
        &path,
        json!({"op":"digest","spec":spec,"dependencies":{"../../host":"bad"}})
    )
    .is_err());
    Ok(())
}

#[test]
fn empty_philoop_graph_identity() -> Result<()> {
    let d = tempfile::tempdir()?;
    let v = project(
        &d.path().join("w.sqlite"),
        json!({"op":"create","frames":100}),
    )?;
    // An empty song is one bar long, whatever length it was created with.
    assert_eq!(v["frames"], 96000);
    assert_eq!(
        v["project_sha256"],
        "c545e0b59aa8e50a9a223c4c8e2fa741d873230c5332ef9d8c96cb735a1f3ad6"
    );
    Ok(())
}

// Compare exactly the frames chosen by the musician with the same agent
// window and a full-song render. No PCM is submitted to the transport.
#[test]
fn contextual_patch_repeats_and_direct_jumps() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("patch.db");
    let graph = json!({"format":"philoop.graph/1","rate":48000,"frames":22000,"output":"tone","nodes":{"tone":{"op":"patch","graph":{
        "nodes":{"hz":{"op":"control","value":431},"osc":{"op":"sine","hz":"hz"},
            "echo":{"op":"delay","input":"osc","frames":121,"feedback":0.2}},
        "outputs":["osc","echo"]
    }}}});
    let v = project(&db, json!({"op":"create","project":graph}))?;
    let expected = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        22000,
        Registry::default(),
    )?;
    let mut s = Session::open_native(&db, "listener", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    let visits = json!([[15472, 16720], [5520, 16128], [15472, 16720]]);
    let mut play = json!({"op":"play","epoch":0,"visits":visits});
    s.command(play.clone())?;
    assert!(s.pull(1248)? != expected[15472..16720]);
    play["context"] = json!(true);
    assert!(s.command(play.clone()).is_err());
    play["version"] = json!(2);
    assert!(s.command(play.clone()).is_err());
    play["version"] = json!(1);
    play["expected"] = json!("old");
    assert!(s.command(play.clone()).is_err());
    play["expected"] = v["token"].clone();
    play["repeat"] = json!(true);
    s.command(play.clone())?;
    assert!(s.pull(1248)? == expected[15472..16720]);
    for _ in 0..2 {
        assert!(s.pull(10608)? == expected[5520..16128]);
        assert!(s.pull(1248)? == expected[15472..16720]);
        // Repeat keeps the tone and its echo running, so the next pass
        // sounds as if the song had played on.
        assert!(s.pull(1248)? == expected[16720..17968]);
    }
    s.command(json!({"op":"seek","context":true,"epoch":0,"version":1,"visit":1,"frame":8000}))?;
    assert!(s.pull(8128)? == expected[8000..16128]);
    s.command(json!({"op":"stop"}))?;
    assert!(s.command(play).is_err());
    assert!(s.pull(128)?.iter().flatten().all(|&x| x == 0.));
    Ok(())
}

// Each pass after a loop point continues the voices of the pass before,
// as FL Studio does. Every check compares against a song played straight.
#[test]
#[ignore = "explicitly compile the reviewed reed instrument"]
fn a_loop_ends_held_notes_and_lets_releases_ring() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("loop.db");
    let head = project(&db, json!({"op":"create","frames":32000}))?;
    let reed: Value = serde_json::from_str(REED)?;
    let a = build(&db, &head["token"], "reed", &reed)?;
    let mut registry = Registry::default();
    registry.authorize(a["node"]["identity"].as_str().unwrap());
    let note = |pitch: u64, span: [u64; 2]| json!({"instrument":"reed","pitch":pitch,"velocity":100,"span":span});
    let v = project(
        &db,
        json!({"op":"adopt_direct","actor":"author","expected":head["token"],"candidates":[a],"authorized":[a["node"]["identity"]],"edits":[
            {"path":["tracks","lead"],"value":{"instruments":["reed"]}}
        ]}),
    )?;
    let mut token = v["token"].clone();
    let mut song = |low: [u64; 2], high: [u64; 2]| -> Result<Value> {
        let edits = json!([
            {"path":["notes","low"],"value":note(48, low)},
            {"path":["notes","high"],"value":note(72, high)}
        ]);
        token = project(
            &db,
            json!({"op":"edit","actor":"author","expected":token,"edits":edits}),
        )?["token"]
            .clone();
        Ok(token.clone())
    };
    let straight = |token: &Value| render(&db, token.as_str().unwrap(), 0, 16000, registry.clone());
    // Two passes of bars [2000, 8000), warm like the desktop, or cold.
    let looped = |token: &Value, warm: bool| -> Result<Vec<[f32; 2]>> {
        let mut s = Session::open_native(&db, "listener", Stop::default())?;
        s.prepare(128, Output::Manual, registry.clone())?;
        let status = s.status();
        ensure!(status["token"] == *token, "stale session");
        s.command(json!({"op":"play","context":warm,"epoch":status["epoch"],"version":status["version"],"expected":token,"visits":[[2000,8000]],"repeat":true}))?;
        s.pull(12000)
    };
    let audible = |x: &[[f32; 2]]| x.iter().flatten().any(|s| s.abs() > 1e-3);

    // Both notes share a voice. The high note still releases at the loop
    // point and keeps its pitch, though the low note set the voice there.
    let t = song([500, 1500], [6000, 7500])?;
    let full = straight(&t)?;
    let heard = looped(&t, true)?;
    assert!(heard[..6000] == full[2000..8000]);
    assert!(audible(&full[8000..8500]) && heard[6000..10000] == full[8000..12000]);

    // A note held over the loop point ends there, like a note-off.
    let t = song([500, 1500], [6000, 9000])?;
    let heard = looped(&t, true)?;
    assert!(heard[..6000] == straight(&t)?[2000..8000]);
    let ended = straight(&song([500, 1500], [6000, 8000])?)?;
    assert!(audible(&ended[8000..8500]) && heard[6000..10000] == ended[8000..12000]);

    // The voice is still holding when the low note starts the loop, so the
    // low note strikes again on a fresh voice, as after a cold start.
    let t = song([2000, 3000], [6000, 9000])?;
    let heard = looped(&t, true)?;
    assert!(heard[..6000] == straight(&t)?[2000..8000]);
    assert!(heard[6000..10000] == looped(&t, false)?[..4000]);

    // A voice that is only releasing plays the low note over its release,
    // as if the low note followed straight after.
    let t = song([2000, 3000], [6000, 7000])?;
    let heard = looped(&t, true)?;
    assert!(heard[..6000] == straight(&t)?[2000..8000]);
    let edits = json!([{"path":["notes","again"],"value":note(48, [8000, 9000])}]);
    let next = project(
        &db,
        json!({"op":"edit","actor":"author","expected":t,"edits":edits}),
    )?;
    let after = straight(&next["token"])?;
    assert!(heard[6000..10000] == after[8000..12000]);

    // A selection exported with its tail ends the held note at its end,
    // like a note-off, and starts nothing after it.
    let edits = json!([
        {"path":["notes","high","span"],"value":[6000, 9000]},
        {"path":["notes","again"]},
        {"path":["notes","later"],"value":note(60, [8500, 9500])}
    ]);
    let t = project(
        &db,
        json!({"op":"edit","actor":"author","expected":next["token"],"edits":edits}),
    )?["token"]
        .clone();
    let wav = d.path().join("kept.wav");
    let out = philoop_music::project_with_registry(
        &db,
        json!({"op":"export","expected":t,"out":wav,"start":2000,"stop":8000}),
        registry.clone(),
    )?;
    let kept: Vec<f32> = hound::WavReader::open(&wav)?
        .samples::<f32>()
        .collect::<Result<_, _>>()?;
    assert!(out["frames"].as_u64().unwrap() > 6000 + 500);
    let edits = json!([
        {"path":["notes","high","span"],"value":[6000, 8000]},
        {"path":["notes","later"]}
    ]);
    let ended = project(
        &db,
        json!({"op":"edit","actor":"author","expected":t,"edits":edits}),
    )?;
    let frames = kept.len() as u64 / 2;
    let ended = render(
        &db,
        ended["token"].as_str().unwrap(),
        2000,
        2000 + frames,
        registry.clone(),
    )?;
    assert!(kept == ended.into_iter().flatten().collect::<Vec<_>>());
    Ok(())
}

#[test]
#[ignore = "explicitly compile reviewed reed and fold for native selection history"]
fn contextual_release_and_edit_invalidation() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("phrase.db");
    let head = project(&db, json!({"op":"create","frames":32000}))?;
    let reed: Value = serde_json::from_str(REED)?;
    let fold: Value = serde_json::from_str(FOLD)?;
    let a = build(&db, &head["token"], "reed", &reed)?;
    let b = build(&db, &head["token"], "fold", &fold)?;
    let mut registry = Registry::default();
    for c in [&a, &b] {
        registry.authorize(c["node"]["identity"].as_str().unwrap());
    }
    let v = project(
        &db,
        json!({"op":"adopt_direct","actor":"author","expected":head["token"],"candidates":[a,b],"authorized":[a["node"]["identity"],b["node"]["identity"]],"edits":[
            {"path":["tracks","lead"],"value":{"instruments":["reed"],"effects":["fold"],"gain":0.9}},
            {"path":["notes","a"],"value":{"instrument":"reed","pitch":60,"velocity":85,"span":[300,9900]}},
            {"path":["notes","b"],"value":{"instrument":"reed","pitch":67,"velocity":52,"span":[4900,15472]}},
            {"path":["notes","future"],"value":{"instrument":"reed","pitch":69,"velocity":71,"span":[17777,21500]}}
        ]}),
    )?;
    let mut s = Session::open_native(&db, "human", Stop::default())?;
    s.prepare(128, Output::Manual, registry.clone())?;
    let t = v["token"].as_str().unwrap();
    let full = render(&db, t, 0, 32000, registry.clone())?;
    let tail = render(&db, t, 15472, 16720, registry.clone())?;
    assert!(tail == full[15472..16720]);
    let peak = tail.iter().flatten().map(|x| x.abs()).fold(0., f32::max);
    assert!(peak > 0.01);
    s.command(json!({"op":"play","epoch":0,"visits":[[15472,16720]]}))?;
    assert!(s.pull(1248)?.iter().flatten().all(|&x| x == 0.));
    let play = |s: &mut Session| {
        let status = s.status();
        s.command(json!({"op":"play","context":true,"epoch":status["epoch"],"version":status["version"],"expected":status["token"],"visits":[[15472,16720],[5520,16128]],"repeat":true}))
    };
    play(&mut s)?;
    // After the loop point both voices keep releasing, as if the song had
    // played on. A jump to the second visit restores the song's history.
    let carried = &full[16128..17376];
    for first in [&tail[..], carried] {
        assert!(s.pull(1248)? == first);
        assert!(s.pull(10608)? == full[5520..16128]);
    }
    eprintln!("selection peak {peak}, both windows and repeats exact");
    s.command(json!({"op":"commit","version":s.status()["version"],"gesture":"later","edits":[{"path":["notes","future","pitch"],"value":70}]}))?;
    drain(&mut s)?;
    assert_eq!(s.status()["epoch"], 0);
    assert!(s.pull(1248)? == carried);
    let mut change = json!({"op":"audition","version":s.status()["version"],"gesture":"earlier","edits":[{"path":["notes","b","pitch"],"value":75}]});
    s.command(change.clone())?;
    s.command(json!({"op":"cancel","version":s.status()["version"]}))?;
    assert_eq!(s.status()["epoch"], 0);
    change["version"] = s.status()["version"].clone();
    s.command(change.clone())?;
    change["op"] = json!("commit");
    change["version"] = s.status()["version"].clone();
    s.command(change)?;
    drain(&mut s)?;
    s.pull(10608)?;
    assert_eq!(s.status()["epoch"], 0);
    // The edit arrived inside the second visit and the loop carries that
    // pass on. The next jump to the second visit restores the new history.
    let revised = render(
        &db,
        s.status()["token"].as_str().unwrap(),
        5520,
        16128,
        registry.clone(),
    )?;
    s.pull(1248)?;
    assert!(revised != full[5520..16128] && revised == s.pull(10608)?);
    // A contextual restart is independent of how often the device pulled
    // between fader and note gestures. The 64-frame live ramp from 0.9
    // must not leak into the first sample of the next selection.
    s.command(json!({"op":"seek","context":true,"epoch":s.status()["epoch"],"version":s.status()["version"],"visits":[[15472,16720],[5520,16128]],"visit":1,"frame":6012,"repeat":true}))?;
    s.pull(512)?;
    for (id, edit) in [
        ("trim", json!({"path":["tracks","lead","gain"],"value":0.5})),
        (
            "future",
            json!({"path":["notes","future","pitch"],"value":72}),
        ),
        ("prefix", json!({"path":["notes","b","pitch"],"value":68})),
    ] {
        s.command(
            json!({"op":"commit","version":s.status()["version"],"gesture":id,"edits":[edit]}),
        )?;
        drain(&mut s)?;
        assert_eq!(s.status()["epoch"], 0);
    }
    s.pull(16128 - 6012 - 512)?;
    let expected = render(
        &db,
        s.status()["token"].as_str().unwrap(),
        15472,
        16720,
        registry.clone(),
    )?;
    s.command(json!({"op":"seek","context":true,"epoch":s.status()["epoch"],"version":s.status()["version"],"visits":[[15472,16720],[5520,16128]],"visit":0,"frame":15472,"repeat":true}))?;
    let fresh = s.pull(1248)?;
    eprintln!(
        "queued fader restart first sample {:?}, expected {:?}",
        fresh[0], expected[0]
    );
    assert!(expected[0][0].abs() > 1e-6);
    assert!(fresh == expected);
    let peer = project(
        &db,
        json!({"op":"edit","actor":"agent","expected":s.status()["token"],"edits":[{"path":["notes","a","span"],"value":[23000,24500]}]}),
    )?;
    let start = Instant::now();
    while s.status()["token"] != peer["token"] {
        ensure!(start.elapsed().as_secs() < 4, "peer not observed");
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.poll();
    }
    assert_eq!(s.status()["epoch"], 0);
    // Playback was already in the second visit. After one more pass the
    // jump to it restores the peer's history.
    s.pull(10608 + 1248)?;
    assert!(
        s.pull(10608)?
            == render(
                &db,
                peer["token"].as_str().unwrap(),
                5520,
                16128,
                registry.clone()
            )?
    );

    let long = d.path().join("late.db");
    let mut score = v["score"].clone();
    score["notes"]["future"]["span"] = json!([1392000, 1445000]);
    let late = project(&long, json!({"op":"create","frames":1500000,"score":score}))?;
    let mut late_session = Session::open_native(&long, "listener", Stop::default())?;
    late_session.prepare(128, Output::Manual, registry.clone())?;
    let stop = late_session.stop_handle();
    let request = |epoch| json!({"op":"play","context":true,"epoch":epoch,"version":1,"expected":late["token"],"visits":[[1440000,1440512]]});
    let started = Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(12));
            stop.stop();
        });
        assert!(late_session.command(request(0)).is_err());
    });
    eprintln!(
        "cancelled late request after {:?}, includes 12ms delay",
        started.elapsed()
    );
    assert!(late_session.pull(128)?.iter().flatten().all(|&x| x == 0.));
    let mut seen = vec![];
    for label in ["cold", "cached"] {
        let start = Instant::now();
        late_session.command(request(stop.epoch()))?;
        let heard = late_session.pull(512)?;
        eprintln!(
            "30s selection {label} through first 512 frames {:?}",
            start.elapsed()
        );
        seen.push(heard);
    }
    assert!(
        seen[0] == seen[1]
            && seen[0]
                == render(
                    &long,
                    late["token"].as_str().unwrap(),
                    1440000,
                    1440512,
                    registry.clone()
                )?
    );
    drop(late_session);
    // The pending owner cannot poll while priming. The independent follower
    // must cancel an in-flight request when a peer publishes a new score.
    let mut waiting = Session::open_native(&long, "listener", Stop::default())?;
    waiting.prepare(128, Output::Manual, registry)?;
    let peer = std::thread::scope(|scope| {
        let change=scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(15));
            project(&long,json!({"op":"edit","actor":"peer","expected":late["token"],"edits":[{"path":["notes","future","pitch"],"value":61}]}))
        });
        assert!(waiting.command(request(0)).is_err());
        change.join().unwrap()
    })?;
    let start = Instant::now();
    while waiting.status()["token"] != peer["token"] {
        ensure!(start.elapsed().as_secs() < 4, "peer not observed");
        std::thread::sleep(std::time::Duration::from_millis(5));
        waiting.poll();
    }
    assert!(waiting.pull(128)?.iter().flatten().all(|&x| x == 0.));
    assert!(waiting
        .command(request(waiting.stop_handle().epoch()))
        .is_err());
    Ok(())
}

#[test]
fn sealed_origin_and_every_checkpoint_must_agree_before_access() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.sqlite");
    let first = project(&path, json!({"op":"create","frames":8192}))?;
    let later = project(
        &path,
        json!({"op":"edit","actor":"player","expected":first["token"],"edits":[{"path":["tracks","new"],"value":{"gain":0.9}}]}),
    )?;
    let out = dir.path().join("branch.sqlite");
    for sql in [
        "DROP TABLE graph_drafts",
        "DROP TABLE take_roles",
        "UPDATE workspace SET revision=lower(hex(randomblob(32)))",
        "UPDATE history SET score='{}' WHERE position=0",
        "UPDATE history SET score=json_set(score,'$.tracks.backing.gain',0.1) WHERE position=0",
        "UPDATE history SET score=json_set(score,'$.tracks.new.gain',0.1) WHERE position=1",
        "PRAGMA user_version=777",
        "PRAGMA application_id=0",
        "PRAGMA journal_mode=WAL",
    ] {
        let copy = dir.path().join("broken.sqlite");
        std::fs::copy(&path, &copy)?;
        rusqlite::Connection::open(&copy)?.execute_batch(sql)?;
        let snapshot = || -> Result<std::collections::BTreeMap<_, _>> {
            let mut files = std::collections::BTreeMap::new();
            for item in std::fs::read_dir(dir.path())? {
                let p = item?.path();
                files.insert(p.clone(), std::fs::read(&p)?);
            }
            Ok(files)
        };
        let before = snapshot()?;
        for op in [
            "inspect",
            "token",
            "changes",
            "historical",
            "fork",
            "edit",
            "recover",
        ] {
            assert!(project(&copy,json!({"op":op,"out":out,"actor":"player","expected":later["token"],"since":first["token"],"name":"missing","edits":[{"path":["tracks","new","pan"],"value":0.8}]})).is_err(),"{sql} {op}");
            assert_eq!(snapshot()?, before);
        }
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        if suffix != "-journal" {
            let extra = dir.path().join(format!("song.sqlite{suffix}"));
            let original = std::fs::read(&path)?;
            std::fs::write(&extra, b"unexpected")?;
            assert!(project(&path, json!({"op":"token"})).is_err());
            assert_eq!(std::fs::read(&path)?, original);
            assert_eq!(std::fs::read(&extra)?, b"unexpected");
            std::fs::remove_file(extra)?;
        }
        let file = dir.path().join(format!("branch.sqlite{suffix}"));
        std::fs::write(&file, b"occupied")?;
        let count = std::fs::read_dir(dir.path())?.count();
        assert!(project(
            &path,
            json!({"op":"fork","expected":later["token"],"out":out})
        )
        .is_err());
        assert_eq!(std::fs::read(&file)?, b"occupied");
        assert_eq!(std::fs::read_dir(dir.path())?.count(), count);
        std::fs::remove_file(file)?;
    }
    Ok(())
}

#[test]
fn recover_only_a_verified_hot_delete_journal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.sqlite");
    let v = project(&path, json!({"op":"create","frames":8192}))?;
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("INSERT INTO evidence VALUES('synthetic',0,zeroblob(360000))")?;
    let expected = std::fs::read(&path)?;
    db.execute_batch("PRAGMA synchronous=FULL; PRAGMA journal_mode=DELETE; BEGIN IMMEDIATE; UPDATE workspace SET cursor=888; UPDATE evidence SET data=randomblob(length(data))")?;
    // A small page cache only encourages a spill. Flush dirty pages while
    // the transaction is still open so the copied pair needs real rollback.
    db.cache_flush()?;
    let hot = dir.path().join("hot.sqlite");
    let log = dir.path().join("hot.sqlite-journal");
    std::fs::copy(&path, &hot)?;
    std::fs::copy(dir.path().join("song.sqlite-journal"), &log)?;
    db.execute_batch("ROLLBACK")?;
    assert_eq!(std::fs::read(&path)?, expected);
    let journal = std::fs::read(&log)?;
    assert_eq!(
        &journal[..8],
        &[0xd9, 0xd5, 5, 0xf9, 0x20, 0xa1, 0x63, 0xd7]
    );
    let dirty = std::fs::read(&hot)?;
    assert_ne!(dirty, expected);
    let mut foreign = dirty.clone();
    foreign[60..64].copy_from_slice(&777u32.to_be_bytes());
    std::fs::write(&hot, &foreign)?;
    assert!(project(&hot, json!({"op":"token"})).is_err());
    assert_eq!(std::fs::read(&hot)?, foreign);
    assert_eq!(std::fs::read(&log)?, journal);
    std::fs::write(&hot, &dirty)?;
    assert_eq!(project(&hot, json!({"op":"inspect"}))?["token"], v["token"]);
    assert!(!log.exists());
    assert_eq!(std::fs::read(&hot)?, expected);
    Ok(())
}
