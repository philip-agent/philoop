//! Native workspace and exact playback/export proof. No device or Python.
use anyhow::{ensure, Result};
use philoop_music::{project, render, save_workspace, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::{io::Write, path::Path, process::Stdio, time::Instant};

fn cli(path: &Path, request: Value) -> Result<Value> {
    let mut child = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-score"))
        .arg(path)
        .env("PATH", "")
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
fn two_writers_and_saved_copy() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.phlp");
    let v = cli(&db, json!({"op":"create"}))?;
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
    let copy = d.path().join("copy.phlp");
    assert_eq!(
        save_workspace(&db, &copy, false, false)?["digest"],
        next["digest"]
    );
    assert!(project(
        &db,
        json!({"op":"inspect","offset":-1,"expected":next["token"]})
    )
    .is_err());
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
    Ok(())
}
#[test]
fn implicit_backing_and_net_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("live.db");
    let initial = project(&db, json!({"op":"create"}))?;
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
        json!({"op":"create","files":{"tap.wav":philoop_engine::batch::sha(&wav)?},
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
    let db = d.path().join("plain.db");
    let graph = json!({"format":"philoop.graph/1","frames":512,"rate":48000,"output":"quiet","nodes":{"quiet":{"op":"patch","graph":{"nodes":{"zero":{"op":"control","value":0}},"outputs":["zero","zero"]}}}});
    let plain = project(&db, json!({"op":"create","project":graph,"score":null}))?;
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
    let db = d.path().join("w.phlp");
    let first = project(&db, json!({"op":"create"}))?;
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

#[test]
fn session_cli_and_saved_copy() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.phlp");
    let v = cli(&db, json!({"op":"create"}))?;
    let copy = d.path().join("copy.phlp");
    let saved = save_workspace(&db, &copy, false, false)?;
    assert_eq!(saved["digest"], v["digest"]);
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
fn timing_controls() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("music.phlp");
    let mut bad = json!({"op":"create","score":{"tempo":[[1,120]]}});
    assert!(project(&path, bad.clone()).is_err());
    bad["score"] = json!({"tempo":[[0,120],[0,130]]});
    assert!(project(&path, bad).is_err());
    let visits = project(
        &path,
        json!({"op":"route","frames":48000,"rate":48000,"score":{"tempo":[[0,120],[1,60]],"regions":{"end":[{"beat":"1/3"},{"beat":"3/2"}]}},"visits":["end","end"]}),
    )?;
    assert_eq!(visits, json!([[8000, 48000], [8000, 48000]]));
    Ok(())
}

#[test]
fn empty_philoop_graph_identity() -> Result<()> {
    let d = tempfile::tempdir()?;
    let v = project(&d.path().join("w.phlp"), json!({"op":"create"}))?;
    // An empty song is one bar long.
    assert_eq!(v["frames"], 96000);
    assert_eq!(
        v["project_sha256"],
        "3d2a957924ad6e97ad49b063e67258c478000fb9b451810db2e0a972782e5d0c"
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

#[test]
fn base_graph_and_every_checkpoint_must_agree_before_access() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.phlp");
    let first = project(&path, json!({"op":"create"}))?;
    let later = project(
        &path,
        json!({"op":"edit","actor":"player","expected":first["token"],"edits":[{"path":["tracks","new"],"value":{"gain":0.9}}]}),
    )?;
    let out = dir.path().join("copy.phlp");
    for sql in [
        "DROP TABLE playlist_reversals",
        "UPDATE workspace SET base='{}'",
        "UPDATE workspace SET base_files='{\"missing\":\"0000000000000000000000000000000000000000000000000000000000000000\"}'",
        "UPDATE history SET score='{}' WHERE position=0",
        "UPDATE history SET score=json_set(score,'$.tracks.backing.gain',0.1) WHERE position=0",
        "UPDATE history SET score=json_set(score,'$.tracks.new.gain',0.1) WHERE position=1",
        "PRAGMA user_version=777",
        "PRAGMA application_id=0",
        "PRAGMA journal_mode=WAL",
    ] {
        let copy = dir.path().join("broken.phlp");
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
        for op in ["inspect", "token", "changes", "edit", "recover"] {
            assert!(project(&copy,json!({"op":op,"out":out,"actor":"player","expected":later["token"],"since":first["token"],"name":"missing","edits":[{"path":["tracks","new","pan"],"value":0.8}]})).is_err(),"{sql} {op}");
            assert_eq!(snapshot()?, before);
        }
        assert!(save_workspace(&copy, &out, false, false).is_err(), "{sql}");
        assert_eq!(snapshot()?, before);
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        if suffix != "-journal" {
            let extra = dir.path().join(format!("song.phlp{suffix}"));
            let original = std::fs::read(&path)?;
            std::fs::write(&extra, b"unexpected")?;
            assert!(project(&path, json!({"op":"token"})).is_err());
            assert_eq!(std::fs::read(&path)?, original);
            assert_eq!(std::fs::read(&extra)?, b"unexpected");
            std::fs::remove_file(extra)?;
        }
        let file = dir.path().join(format!("copy.phlp{suffix}"));
        std::fs::write(&file, b"occupied")?;
        let count = std::fs::read_dir(dir.path())?.count();
        assert!(save_workspace(&path, &out, false, false).is_err());
        assert_eq!(std::fs::read(&file)?, b"occupied");
        assert_eq!(std::fs::read_dir(dir.path())?.count(), count);
        std::fs::remove_file(file)?;
    }
    Ok(())
}

#[test]
fn recover_only_a_verified_hot_delete_journal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.phlp");
    let v = project(&path, json!({"op":"create"}))?;
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("INSERT INTO evidence VALUES('synthetic',0,zeroblob(360000))")?;
    let expected = std::fs::read(&path)?;
    db.execute_batch("PRAGMA synchronous=FULL; PRAGMA journal_mode=DELETE; BEGIN IMMEDIATE; UPDATE workspace SET cursor=888; UPDATE evidence SET data=randomblob(length(data))")?;
    // A small page cache only encourages a spill. Flush dirty pages while
    // the transaction is still open so the copied pair needs real rollback.
    db.cache_flush()?;
    let hot = dir.path().join("hot.phlp");
    let log = dir.path().join("hot.phlp-journal");
    std::fs::copy(&path, &hot)?;
    std::fs::copy(dir.path().join("song.phlp-journal"), &log)?;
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
