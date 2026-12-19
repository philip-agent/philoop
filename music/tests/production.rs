use anyhow::Result;
use philoop_music::*;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::Arc};

/// The echo on the keys insert repeats its input once, half as loud, this
/// many frames later.
const ECHO: usize = 288;

/// The hit plays a synthetic rising ramp through the echo over the tail
/// region, from frame 1024 to 1536. Its echo rings on to frame 1824.
fn song(path: &Path) -> Result<Value> {
    let wav = path.parent().unwrap().join("ramp.wav");
    let mut w = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for i in 0..512 {
        w.write_sample((i + 1) as f32 / 512.)?;
    }
    w.finalize()?;
    project(
        path,
        json!({"op":"create","rate":8000,"files":{"ramp.wav":philoop_engine::batch::sha(&wav)?},
 "score":{"tracks":{"keys":{"effects":["echo"],"pan":0.5,"gain":0.5}},
 "effects":{"echo":{"op":"patch","graph":{"nodes":{
     "dry":{"op":"input","channel":0},
     "later":{"op":"delay","input":"dry","frames":ECHO},
     "half":{"op":"control","value":0.5},
     "wet":{"op":"mul","a":"later","b":"half"},
     "echo":{"op":"add","a":"dry","b":"wet"}
 },"outputs":["echo","echo"]}}},
 "takes":{"ramp":"ramp.wav"},
 "clips":{"hit":{"take":"ramp","track":"keys","span":[1024,1536]}},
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
    // The ramp and its echo, then the fader: half gain on the right, and
    // half again on the left for the pan.
    let dry = |t: usize| {
        if (1024..1536).contains(&t) {
            (t - 1023) as f32 / 512.
        } else {
            0.
        }
    };
    for (t, frame) in full.iter().enumerate() {
        let sound = dry(t) + t.checked_sub(ECHO).map_or(0., dry) * 0.5;
        assert_eq!(*frame, [sound * 0.25, sound * 0.5], "frame {t}");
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
        json!(["score/effect/echo"]),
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
    // The echo still rings at the loop point. It rings on over the next
    // pass until frame 1824 of the first.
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
    // A section keeps its tail: the echo rings on past it to frame 1824
    // with nothing after it, as the song plays straight.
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
        json!({"op":"edit","expected":f["token"],"actor":"human","edits":[{"path":["clips","hit","offset"],"value":56}]}),
    )?;
    assert!(project(
        &db,
        json!({"op":"mix_sync","bank":bank,"expected":n["token"]})
    )
    .is_err());
    Ok(())
}
#[test]
fn save_workspace_copies_assets_and_survives_original_removal() -> Result<()> {
    let original = tempfile::tempdir()?;
    let root = original.path();
    let db = root.join("s.sqlite");
    let v = media(&db)?;
    let destination = tempfile::tempdir()?;
    let copy = destination.path().join("saved.sqlite");
    let saved = save_workspace(&db, &copy, false, false)?;
    assert_eq!(saved["digest"], v["digest"]);
    // Refuses to clobber an occupied destination when overwrite is false.
    assert!(save_workspace(&db, &copy, false, false).is_err());
    let expected_audio = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        1024,
        Registry::default(),
    )?;
    original.close()?;
    assert_eq!(
        render(
            &copy,
            saved["token"].as_str().unwrap(),
            0,
            1024,
            Registry::default(),
        )?,
        expected_audio
    );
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
        json!({"op":"create","rate":48000,"files":{"take.wav":hash},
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
    let backup = tempfile::tempdir()?;
    let copy = backup.path().join("copy.sqlite");
    let copied = save_workspace(&db, &copy, false, false)?;
    fs::write(d.path().join("take.wav"), "changed")?;
    assert!(project(&db, json!({"op":"inspect"})).is_err());
    assert_eq!(
        project(&copy, json!({"op":"inspect"}))?["digest"],
        copied["digest"]
    );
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
    let receipt=s.command(json!({"op":"commit","version":1,"gesture":"slip","edits":[{"path":["clips","hit","offset"],"value":72}]}))?;
    drop(s);
    let slipped = project(&db, json!({"op":"inspect"}))?;
    assert_eq!(slipped["score"]["clips"]["hit"]["offset"], 72);
    let fader = project(
        &db,
        json!({"op":"edit","actor":"peer","expected":slipped["token"],"edits":[{"path":["tracks","keys","pan"],"value":-1}]}),
    )?;
    let mut s = Session::open_native(&db, "writer", Stop::default())?;
    assert_eq!(
        s.receipt(receipt["operation"].as_str().unwrap())?["token"],
        slipped["token"]
    );
    s.command(json!({"op":"undo","version":1,"target":receipt["operation"]}))?;
    drop(s);
    let undone = project(&db, json!({"op":"inspect"}))?;
    assert_eq!(undone["score"]["clips"], original["score"]["clips"]);
    assert_eq!(undone["score"]["tracks"], fader["score"]["tracks"]);
    let mut s = Session::open_native(&db, "writer", Stop::default())?;
    s.command(json!({"op":"redo","version":1}))?;
    drop(s);
    assert_eq!(
        project(&db, json!({"op":"inspect"}))?["digest"],
        fader["digest"]
    );
    Ok(())
}

/// A caller-supplied test instrument with a gain control. Each note holds
/// its velocity times that gain.
struct Bell;
struct Held(f32);
impl Voice for Held {
    fn sample(&self, _: u64) -> [f32; 2] {
        [self.0; 2]
    }
}
impl Processor for Bell {
    fn voice(
        &self,
        spec: &Value,
        _: &str,
        note: &Value,
        _: [u64; 2],
        _: u32,
        _: u64,
    ) -> Result<(Arc<dyn Voice>, u64)> {
        let gain = spec["params"]["gain"].as_f64().unwrap_or(1.);
        let velocity = note["velocity"].as_f64().unwrap_or_default();
        Ok((Arc::new(Held((gain * velocity / 127.) as f32)), 0))
    }
    fn effect(&self, _: &Value, _: u32, _: u64) -> Result<Option<Box<dyn Effect>>> {
        Ok(None)
    }
}

#[test]
fn reversible_native_control_with_peer_note() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = root.path().join("song.sqlite");
    let source = root.path().join("bell.rs");
    fs::write(&source, "caller-supplied test bell with a gain control")?;
    let digest = philoop_engine::batch::sha(&source)?;
    let mut registry = Registry::default();
    registry.register(&digest, Arc::new(Bell));
    let original = project(
        &db,
        json!({"op":"create","rate":8000,"files":{"bell.rs":digest},
 "score":{"tracks":{"keys":{"instruments":["bell"]}},
 "instruments":{"bell":{"op":"native","source":"bell.rs","params":{"gain":0.25}}},
 "notes":{"hit":{"instrument":"bell","span":[0,1024],"pitch":69,"velocity":127}}}}),
    )?;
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
    // Revert plays the reverted song, so it needs the instrument.
    let reverted = project_with_registry(
        &db,
        json!({"op":"revert","actor":"producer","expected":peer["token"],"target":change["token"],"checked":check["digest"]}),
        registry,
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
        let attempt = |offset: u64| {
            barrier.wait();
            project(
                &db,
                json!({"op":"edit","expected":initial["token"],"actor":offset.to_string(),"edits":[{"path":["clips","hit","offset"],"value":offset}]}),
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
        json!({"op":"edit","expected":head["token"],"actor":"late","edits":[{"path":["clips","hit","offset"],"value":63}]}),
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
fn reject_conflicting_destination_asset_and_existing_workspace() -> Result<()> {
    let d = tempfile::tempdir()?;
    let root = d.path();
    let db = root.join("song.sqlite");
    media(&db)?;
    let dest = tempfile::tempdir()?;
    fs::write(dest.path().join("take.wav"), b"different")?;
    let copy = dest.path().join("copy.sqlite");
    assert!(save_workspace(&db, &copy, false, false).is_err());
    assert!(!copy.exists());
    assert_eq!(fs::read(dest.path().join("take.wav"))?, b"different");
    let occupied = root.join("other.sqlite");
    fs::write(&occupied, "untouched")?;
    assert!(save_workspace(&db, &occupied, false, false).is_err());
    assert_eq!(fs::read_to_string(occupied)?, "untouched");
    Ok(())
}

#[test]
fn undeclared_controls_and_invalid_routes_fail_atomically() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("s.sqlite");
    let v = song(&db)?;
    for edit in [
        json!({"path":["clips","hit","wave"],"value":"bad"}),
        json!({"path":["tracks","other"],"value":{"effects":["echo"]}}),
        json!({"path":["tracks","keys","pan"],"value":1.5}),
        json!({"path":["tracks","keys","effects"],"value":["unknown"]}),
        json!({"path":["clips","hit","fade_in"],"value":1}),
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
