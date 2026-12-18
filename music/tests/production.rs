use anyhow::Result;
use philoop_music::*;
use serde_json::{json, Value};
use std::{fs, path::Path};

fn song(path: &Path) -> Result<Value> {
    project(
        path,
        json!({"op":"create","frames":4096,"rate":8000,
 "score":{"tracks":{"keys":{"instruments":["bell"],"pan":0.5,"gain":0.5}},
 "instruments":{"bell":{"op":"stock","params":{"wave":"sine","attack":0,"release":0.1,"gain":0.25}}},
 "notes":{"hit":{"instrument":"bell","span":[0,1024],"pitch":69,"velocity":127}},
 "regions":{"tail":[1024,1536]}}}),
    )
}
#[test]
fn selection_tail_stems_and_faders() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("s.sqlite");
    let v = song(&db)?;
    let full = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        4096,
        Registry::default(),
    )?;
    assert_eq!(full[1824], [0.; 2]);
    for i in [1usize, 500, 1024, 1320, 1823] {
        let envelope = 1. - i.saturating_sub(1024) as f64 / 800.;
        let level =
            ((i as f64 * std::f64::consts::TAU * 440. / 8000.).sin() * 0.125 * envelope) as f32;
        assert!((full[i][1] - level).abs() < 1e-6);
        assert_eq!(full[i][0], full[i][1] * 0.5);
    }
    let p = project(
        &db,
        json!({"op":"preview","expected":v["token"],"region":"tail","targets":["score/mix","score/stem/keys","score/track/keys"]}),
    )?;
    assert_eq!(p["targets"]["score/mix"], json!(full[1024..1536]));
    assert_eq!(p["targets"]["score/track/keys"], p["targets"]["score/mix"]);
    let stem: Vec<[f32; 2]> = serde_json::from_value(p["targets"]["score/stem/keys"].clone())?;
    let out = d.path().join("stem.wav");
    project(
        &db,
        json!({"op":"render","expected":v["token"],"region":"tail","targets":["score/stem/keys"],"out":out,"tail":"cut"}),
    )?;
    let actual = hound::WavReader::open(out)?
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    assert!(
        actual.iter().eq(stem.iter().flatten()),
        "requested stem got a different signal"
    );
    let bad = d.path().join("bad.wav");
    for targets in [
        json!([]),
        json!(["score/mix", "score/stem/keys"]),
        json!(["score/instrument/bell"]),
    ] {
        assert!(project(
            &db,
            json!({"op":"render","expected":v["token"],"targets":targets,"out":bad})
        )
        .is_err());
        assert!(!bad.exists());
    }
    for (y, x) in stem.iter().zip(&full[1024..]) {
        assert_eq!(*y, [x[1] * 2.; 2]);
    }
    let mut s = Session::open_native(&db, "player", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(
        json!({"op":"play","visits":["tail"],"epoch":0,"version":1,"context":true,"repeat":true}),
    )?;
    assert_eq!(s.pull(512)?, full[1024..1536]);
    // The bell is still releasing at the loop point. Its release rings on
    // over the next pass until frame 1824 of the first.
    let second = s.pull(512)?;
    for (k, y) in second.iter().enumerate() {
        let carried = full.get(1536 + k).filter(|_| 1536 + k < 1824);
        for c in 0..2 {
            let x = full[1024 + k][c] + carried.map_or(0., |x| x[c]);
            assert!((y[c] - x).abs() < 1e-6, "frame {k}: {y:?}");
        }
    }
    assert!(second[287] != full[1311] && second[288] == full[1312]);
    s.stop_handle().stop();
    assert_eq!(s.pull(8)?, vec![[0.; 2]; 8]);
    // A section keeps its tail: the bell releases on past it to frame
    // 1824 with nothing after it, as the song plays straight.
    let kept = d.path().join("kept.wav");
    project(
        &db,
        json!({"op":"export","expected":v["token"],"region":"tail","out":kept}),
    )?;
    let kept = hound::WavReader::open(kept)?
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    assert!(kept.len() > 2 * 512 && kept.len() <= 2 * (1824 - 1024));
    assert_eq!(
        kept,
        full[1024..1024 + kept.len() / 2]
            .iter()
            .flatten()
            .copied()
            .collect::<Vec<_>>()
    );
    // Cut exports it exactly.
    let selection = d.path().join("tail.wav");
    project(
        &db,
        json!({"op":"export","expected":v["token"],"region":"tail","out":selection,"tail":"cut"}),
    )?;
    assert_eq!(
        hound::WavReader::open(selection)?
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()?,
        full[1024..1536]
            .iter()
            .flatten()
            .copied()
            .collect::<Vec<_>>()
    );
    let bank = project(
        &db,
        json!({"op":"prepare_mix","out":d.path().join("bank.wav"),"expected":v["token"],"region":"tail"}),
    )?;
    assert_eq!(
        project(
            &db,
            json!({"op":"mix_route","bank":bank,"expected":v["token"],"visits":["tail",[1100,1200]]})
        )?,
        json!([[0, 512], [76, 176]])
    );
    let mut w = hound::WavReader::open(d.path().join("bank.wav"))?;
    assert_eq!(w.spec().channels, 4);
    let frames = w.samples::<f32>().collect::<Result<Vec<_>, _>>()?;
    for (row, raw) in frames.as_chunks::<4>().0.iter().copied().zip(stem) {
        assert_eq!(row, [0., 0., raw[0], raw[1]]);
    }
    let f = project(
        &db,
        json!({"op":"edit","expected":v["token"],"actor":"human","edits":[{"path":["tracks","keys","mute"],"value":true}]}),
    )?;
    let m = project(
        &db,
        json!({"op":"mix_sync","bank":bank,"expected":f["token"]}),
    )?;
    assert_ne!(m["graph"], bank["graph"]);
    let n = project(
        &db,
        json!({"op":"edit","expected":f["token"],"actor":"human","edits":[{"path":["notes","hit","pitch"],"value":56}]}),
    )?;
    assert!(project(
        &db,
        json!({"op":"mix_sync","bank":bank,"expected":n["token"]})
    )
    .is_err());
    Ok(())
}
#[test]
fn revision_handoff_after_original_removed() -> Result<()> {
    let original = tempfile::tempdir()?;
    let root = original.path();
    let db = root.join("s.sqlite");
    let v = song(&db)?;
    let first = root.join("one.json");
    let second = root.join("two.json");
    let a = project(
        &db,
        json!({"op":"publish","out":first,"expected":v["token"],"decision":{"pick":"first"}}),
    )?;
    let mut score = v["score"].clone();
    score["notes"]["hit"]["pitch"] = json!(57);
    let b = project(
        &first,
        json!({"op":"branch","out":second,"expected":a["id"],"score":score,"decision":{"pick":"second"}}),
    )?;
    assert_eq!(b["parent"], a["id"]);
    let delta = diff(&a, &b);
    assert_eq!(delta["notes"], json!(["hit"]));
    assert_eq!(delta["decision"], json!(["pick"]));
    let destination = tempfile::tempdir()?;
    let out = destination.path().join("versions");
    let items = [
        json!({"path":first,"id":a["id"]}),
        json!({"path":second,"id":b["id"]}),
    ];
    let mut index = export_session(&items, &out)?;
    assert!(export_session(&items, &out).is_err());
    original.close()?;
    let views = open_session(&out)?;
    assert_eq!(views[0]["id"], a["id"]);
    let mut clips = vec![];
    for (i, name) in ["one.json", "two.json"].iter().enumerate() {
        let mut clip = project(
            &out.join(name),
            json!({"op":"preview","expected":views[i]["id"],"region":[0,512]}),
        )?;
        clip["name"] = json!(name);
        clips.push(clip);
    }
    let compare = compare_phrases(&clips, None, true)?;
    assert_eq!(
        compare["report"]["versions"]["two.json"]["difference"]["equal"],
        false
    );
    index["revisions"][0]["project"] = json!("../one.json");
    fs::write(out.join("session.json"), index.to_string())?;
    assert!(open_session(&out).is_err());
    Ok(())
}
fn media(path: &Path) -> Result<Value> {
    let wav = path.parent().unwrap().join("take.wav");
    let mut w = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 24000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for i in 0..1024 {
        w.write_sample(i as f32 / 1024.)?;
    }
    w.finalize()?;
    let hash = philoop_engine::batch::sha(&wav)?;
    project(
        path,
        json!({"op":"create","rate":48000,"frames":1024,"files":{"take.wav":hash},
 "score":{"tracks":{},"takes":{"t":"take.wav"},"clips":{
 "slow":{"take":"t","span":[0,128],"speed":0.5},
 "hold":{"take":"t","span":[128,256],"offset":12,"speed":0},
 "reverse":{"take":"t","span":[256,512],"offset":512,"speed":-1},
 "faded":{"take":"t","span":[512,1024],"offset":64,"speed":2,"fade_in":4,"fade_out":4}}}}),
    )
}
#[test]
fn mixed_rate_varispeed_and_immutable_inputs() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("w.sqlite");
    let v = media(&db)?;
    let output = d.path().join("export.wav");
    let req = json!({"op":"export","expected":v["token"],"out":output,"stop":1024,"tail":"cut"});
    project(&db, req.clone())?;
    assert!(project(&db, req).is_err());
    let audio = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        1024,
        Registry::default(),
    )?;
    assert_eq!(
        hound::WavReader::open(output)?
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()?,
        audio.iter().flatten().copied().collect::<Vec<_>>()
    );
    for (i, frame) in audio.iter().enumerate() {
        let index = match i {
            0..128 => i as f32 * 0.25,
            128..256 => 12.,
            256..512 => 512. - (i - 256) as f32 * 0.5,
            _ => (i - 512 + 64) as f32,
        };
        let fade = if i >= 512 {
            (i - 512).min(1023 - i).min(3) as f32 / 3.
        } else {
            1.
        };
        assert!((frame[0] - index * fade / 1024.).abs() < 1e-6);
        assert_eq!(frame[0], frame[1]);
    }
    let rev = d.path().join("v.json");
    let saved = project(&db, json!({"op":"publish","out":rev,"expected":v["token"]}))?;
    let handoff = d.path().join("handoff");
    export_session(&[json!({"path":rev,"id":saved["id"]})], &handoff)?;
    fs::write(d.path().join("take.wav"), "changed")?;
    assert!(project(&rev, json!({"op":"verify","expected":saved["id"]})).is_err());
    assert!(project(&rev, json!({"op":"inspect_json"})).is_ok());
    assert_eq!(open_session(&handoff)?[0]["id"], saved["id"]);
    Ok(())
}

#[test]
#[ignore = "trusted PHILOOP_RENDER executable"]
fn independent_graph_preview_and_render() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.sqlite");
    let v = media(&db)?;
    let binary = std::env::var("PHILOOP_RENDER")?;
    let store = dir.path().join("store");
    let rendered = project(
        &db,
        json!({"op":"render","engine":binary,"store":store,"expected":v["token"],"fresh":true}),
    )?;
    let request = json!({"op":"preview","engine":binary,"store":store,"expected":v["token"],"start":63,"stop":500,"targets":["score/mix","score/stem/backing"]});
    let mut cached = request.clone();
    cached["base"] = rendered["manifest"].clone();
    let independent = project(&db, request)?;
    assert_eq!(independent["targets"], project(&db, cached)?["targets"]);
    let raw: Vec<[f32; 2]> = serde_json::from_value(independent["targets"]["score/mix"].clone())?;
    assert_eq!(
        raw,
        render(
            &db,
            v["token"].as_str().unwrap(),
            63,
            500,
            Registry::default()
        )?
    );
    Ok(())
}

#[test]
fn actor_undo_reconnect_and_historical_branch() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = root.path().join("song.sqlite");
    let original = song(&db)?;
    let mut s = Session::open_native(&db, "writer", Stop::default())?;
    let receipt=s.command(json!({"op":"commit","version":1,"gesture":"pitch","edits":[{"path":["notes","hit","pitch"],"value":72}]}))?;
    drop(s);
    let pitched = project(&db, json!({"op":"inspect"}))?;
    assert_eq!(pitched["score"]["notes"]["hit"]["pitch"], 72);
    let fader = project(
        &db,
        json!({"op":"edit","actor":"peer","expected":pitched["token"],"edits":[{"path":["tracks","keys","pan"],"value":-1}]}),
    )?;
    let mut s = Session::open_native(&db, "writer", Stop::default())?;
    assert_eq!(
        s.receipt(receipt["operation"].as_str().unwrap())?["token"],
        pitched["token"]
    );
    s.command(json!({"op":"undo","version":1,"target":receipt["operation"]}))?;
    drop(s);
    let undone = project(&db, json!({"op":"inspect"}))?;
    assert_eq!(undone["score"]["notes"], original["score"]["notes"]);
    assert_eq!(undone["score"]["tracks"], fader["score"]["tracks"]);
    let mut s = Session::open_native(&db, "writer", Stop::default())?;
    s.command(json!({"op":"redo","version":1}))?;
    drop(s);
    assert_eq!(
        project(&db, json!({"op":"inspect"}))?["digest"],
        fader["digest"]
    );
    for v in [original, pitched, fader, undone] {
        assert_eq!(
            project(&db, json!({"op":"historical","expected":v["token"]}))?["digest"],
            v["digest"]
        );
    }
    Ok(())
}

#[test]
fn reversible_stock_tone_with_peer_note() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = root.path().join("song.sqlite");
    let original = song(&db)?;
    let change = project(
        &db,
        json!({"op":"edit","expected":original["token"],"actor":"producer","edits":[{"path":["instruments","bell","params","gain"],"value":0.1}]}),
    )?;
    assert_eq!(change["reversible"], true);
    let peer = project(
        &db,
        json!({"op":"edit","expected":change["token"],"actor":"artist","edits":[{"path":["notes","hit","pitch"],"value":60}]}),
    )?;
    let check = project(
        &db,
        json!({"op":"preview_revert","expected":peer["token"],"target":change["token"]}),
    )?;
    let reverted = project(
        &db,
        json!({"op":"revert","actor":"producer","expected":peer["token"],"target":change["token"],"checked":check["digest"]}),
    )?;
    assert_eq!(reverted["score"]["notes"], peer["score"]["notes"]);
    assert_eq!(
        reverted["score"]["instruments"],
        original["score"]["instruments"]
    );
    Ok(())
}
#[test]
fn continuous_tempo_change_keeps_last_good_audio() -> Result<()> {
    continuous(false)?;
    continuous(true)
}

fn continuous(bounded: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = root.path().join("song.sqlite");
    let original = media(&db)?;
    let expected = original["token"].as_str().unwrap();
    let reference = render(&db, expected, 0, 1024, Registry::default())?;
    let mut p = if bounded {
        Playback::open_bounded(&db, expected, [0, 1024], 128, 8, Registry::default(), 17)?
    } else {
        Playback::open(&db, expected, [0, 1024], 128, 8, Registry::default())?
    };
    p.play(true);
    assert_eq!(p.read(45), reference[..45]);
    let changed = project(
        &db,
        json!({"op":"edit","actor":"peer","expected":expected,"edits":[{"path":["tempo"],"value":[[0,100]]},{"path":["tracks","backing"],"value":{"mute":true}}]}),
    )?;
    let start = std::time::Instant::now();
    while p.status()["prepared"] != changed["token"] {
        assert!(start.elapsed().as_secs() < 5, "{:?}", p.status());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let block = p.read(128);
    assert_eq!(block[..84], reference[45..129]);
    assert_eq!(block[90..], [[0., 0.]; 38]);
    assert_eq!(p.events().last().unwrap()["output"], 128);
    p.seek(1000)?;
    assert_eq!(p.read(40), [[0.; 2]; 40]);
    assert_eq!(p.status()["frame"], 16);
    let file = root.path().join("take.wav");
    let data = fs::read(&file)?;
    fs::write(&file, "changed")?;
    p.retry()?;
    let start = std::time::Instant::now();
    while p.status()["error"].is_null() {
        assert!(start.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(p.read(36), [[0.; 2]; 36]);
    p.stop();
    assert!(p.read(1).is_empty());
    fs::write(file, data)?;
    p.retry()?;
    let start = std::time::Instant::now();
    while !p.status()["error"].is_null() {
        assert!(start.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(())
}

#[test]
fn raw_cli_matches_playback_without_runtime() -> Result<()> {
    raw_cli(json!({"range":[57,1703]}))?;
    raw_cli(json!({"range":[57,1703],"bounded":31}))
}

fn raw_cli(mut plan: Value) -> Result<()> {
    use std::io::Write;
    let d = tempfile::tempdir()?;
    let db = d.path().join("s.sqlite");
    let v = song(&db)?;
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_philoop-score"))
        .arg(&db)
        .arg("--pcm")
        .env("PATH", "")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    plan["expected"] = v["token"].clone();
    writeln!(child.stdin.take().unwrap(), "{plan}")?;
    let result = child.wait_with_output()?;
    assert!(result.status.success());
    let raw = render(
        &db,
        v["token"].as_str().unwrap(),
        57,
        1703,
        Registry::default(),
    )?;
    assert_eq!(
        result.stdout,
        raw.into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn race_and_interrupted_checkpoint_preserve_origin() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("race.sqlite");
    let initial = song(&db)?;
    let barrier = std::sync::Barrier::new(2);
    let attempts = std::thread::scope(|scope| {
        let attempt = |pitch: u64| {
            barrier.wait();
            project(
                &db,
                json!({"op":"edit","expected":initial["token"],"actor":pitch.to_string(),"edits":[{"path":["notes","hit","pitch"],"value":pitch}]}),
            )
        };
        let left = scope.spawn(move || attempt(61));
        let right = scope.spawn(move || attempt(62));
        [left.join().unwrap(), right.join().unwrap()]
    });
    assert_eq!(attempts.iter().filter(|a| a.is_ok()).count(), 1);
    let head = project(&db, json!({"op":"inspect"}))?;
    let db_conn = rusqlite::Connection::open(&db)?;
    db_conn.execute_batch("CREATE TRIGGER interrupt BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'interrupted'); END;")?;
    drop(db_conn);
    let failed = project(
        &db,
        json!({"op":"edit","expected":head["token"],"actor":"late","edits":[{"path":["notes","hit","pitch"],"value":63}]}),
    );
    assert!(failed.is_err());
    assert_eq!(project(&db, json!({"op":"inspect"}))?, head);
    let changes = project(&db, json!({"op":"changes","since":initial["token"]}))?;
    assert_eq!(changes["changes"].as_array().unwrap().len(), 1);
    assert_eq!(
        apply_edits(
            &initial["score"],
            changes["changes"][0]["edits"].as_array().unwrap()
        )?,
        head["score"]
    );
    Ok(())
}

#[test]
fn reject_conflicting_portable_takes_and_existing_workspace() -> Result<()> {
    let d = tempfile::tempdir()?;
    let root = d.path();
    let mut entries = vec![];
    for name in ["left", "right"] {
        let dir = root.join(name);
        fs::create_dir(&dir)?;
        let evidence = dir.join("take.txt");
        fs::write(&evidence, name)?;
        let path = dir.join(format!("{name}.json"));
        let empty = project(
            &dir.join("song.sqlite"),
            json!({"op":"create","frames":256,"shared":true}),
        )?;
        let mut p = empty["project"].clone();
        p["attachments"] = json!({"evidence":"take.txt"});
        let v = project(
            &path,
            json!({"op":"save_revision","project":p,"files":{"take.txt":philoop_engine::batch::sha(&evidence)?}}),
        )?;
        entries.push(json!({"path":path,"id":v["id"]}));
        let occupied = dir.join("other.sqlite");
        fs::write(&occupied, "untouched")?;
        assert!(project(
            &path,
            json!({"op":"checkout","expected":v["id"],"out":occupied})
        )
        .is_err());
        assert_eq!(fs::read_to_string(occupied)?, "untouched");
    }
    let out = root.join("handoff");
    assert!(export_session(&entries, &out).is_err());
    assert!(!out.exists());
    Ok(())
}

#[test]
fn undeclared_controls_and_invalid_routes_fail_atomically() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("s.sqlite");
    let v = song(&db)?;
    for edit in [
        json!({"path":["instruments","bell","params","wave"],"value":"bad"}),
        json!({"path":["tracks","other"],"value":{"instruments":["bell"]}}),
        json!({"path":["tracks","keys","pan"],"value":1.5}),
        json!({"path":["tracks","keys","effects"],"value":["unknown"]}),
        json!({"path":["notes","hit","velocity"],"value":0}),
    ] {
        let request = json!({"op":"edit","expected":v["token"],"actor":"writer","edits":[{"path":["tracks","keys","gain"],"value":0.1},edit]});
        assert!(project(&db, request).is_err());
        assert_eq!(
            project(&db, json!({"op":"inspect"}))?["digest"],
            v["digest"]
        );
    }
    Ok(())
}
