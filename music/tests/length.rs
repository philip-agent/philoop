use anyhow::Result;
use philoop_music::{length, project, render, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::path::Path;

const RATE: u32 = 48000;
const BEAT: u64 = 24000;
const BAR: u64 = 4 * BEAT;
const ECHO: u64 = RATE as u64 * 3 / 2;

fn song(extra: Value) -> Value {
    let mut score = json!({
        "tempo":[[0,120]],
        "tracks":{"lead":{}},
        "takes":{"tone":"tone.wav"},
        "clips":{}
    });
    for (k, v) in extra.as_object().unwrap() {
        score[k] = v.clone();
    }
    score
}
fn clip(start: f64, stop: f64) -> Value {
    json!({"take":"tone","track":"lead","span":[{"beat":start},{"beat":stop}]})
}
fn notes(notes: Value) -> Value {
    song(json!({"instruments":{"bell":{"op":"native","source":"bell.rs"}},"notes":notes}))
}
fn note(start: f64, stop: f64) -> Value {
    json!({"instrument":"bell","pitch":60,"velocity":90,"span":[{"beat":start},{"beat":stop}]})
}
fn echoing(mut score: Value) -> Value {
    score["tracks"]["lead"]["effects"] = json!(["echo"]);
    score["effects"] = json!({"echo":{"op":"patch","graph":{"nodes":{
        "dry":{"op":"input","channel":0},
        "later":{"op":"delay","input":"dry","frames":ECHO},
        "half":{"op":"control","value":0.5},
        "wet":{"op":"mul","a":"later","b":"half"},
        "echo":{"op":"add","a":"dry","b":"wet"}
    },"outputs":["echo","echo"]}}});
    score
}
fn tone(dir: &Path) -> Result<Value> {
    let path = dir.join("tone.wav");
    if !path.exists() {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(&path, spec)?;
        for _ in 0..BAR {
            w.write_sample(0.25f32)?;
        }
        w.finalize()?;
    }
    Ok(json!({"tone.wav":philoop_engine::batch::sha(&path)?}))
}
fn end(score: &Value) -> Result<u64> {
    length::end(score, RATE, 1)
}

#[test]
fn the_song_ends_on_the_bar_line_after_its_last_note() -> Result<()> {
    assert_eq!(end(&song(json!({})))?, BAR);
    assert_eq!(end(&notes(json!({"n":note(4., 5.)})))?, 2 * BAR);
    assert_eq!(end(&notes(json!({"n":note(4., 8.)})))?, 2 * BAR);
    let audio =
        |end: u64| song(json!({"clips":{"c":{"take":"tone","track":"lead","span":[0,end]}}}));
    assert_eq!(end(&audio(2 * BAR))?, 2 * BAR);
    assert_eq!(end(&audio(2 * BAR + 1))?, 3 * BAR);
    assert_eq!(
        end(&song(
            json!({"regions":{"Outro":[{"beat":16},{"beat":20}]}})
        ))?,
        5 * BAR
    );
    let mut automated = song(json!({"effects":{"warm":{"op":"patch","graph":{"nodes":{
        "Brightness":{"op":"control","value":1,"events":[{"frame":7 * BAR - 1,"value":2,"ramp":1}]}}}}}}));
    assert_eq!(end(&automated)?, 7 * BAR);
    automated["effects"]["warm"]["graph"]["nodes"]["Brightness"]["events"][0]["ramp"] = json!(2);
    assert_eq!(end(&automated)?, 8 * BAR);
    let mut slow = notes(json!({"n":note(8., 9.)}));
    slow["tempo"] = json!([[0, 120], [8, 60]]);
    assert_eq!(end(&slow)?, 4 * BAR);
    assert_eq!(length::end(&song(json!({})), RATE, 5 * BAR + 1)?, 6 * BAR);
    let mut far = notes(json!({"n":note(0., 1.)}));
    far["notes"]["n"]["span"][1] = json!({"beat": 24 * 60 * 60 * 2 + 1});
    assert!(end(&far).is_err());
    far["notes"]["n"]["span"][1] = json!({"beat": 24 * 60 * 60 * 2});
    assert_eq!(end(&far)?, u64::from(RATE) * length::MAX_SECONDS);
    Ok(())
}

fn event(tick: u64, duration: u64) -> Value {
    json!({"tick":tick,"duration":duration,"pitch":60,"velocity":90})
}
fn playlist(patterns: Value, placements: Value, markers: Value) -> Value {
    song(json!({
        "tracks":{
            "lead":{"kind":"audio","name":"Lead","position":0},
            "bell":{"kind":"instrument","name":"Bell","position":1},
            "kick":{"kind":"instrument","name":"Kick","position":2},
            "quiet":{"kind":"instrument","name":"Quiet","position":3,"mute":true}
        },
        "playlist":{
            "samplers":{"bell":{},"kick":{},"quiet":{}},
            "patterns":patterns,
            "placements":placements,
            "markers":markers
        }
    }))
}

#[test]
fn clips_and_markers_extend_a_playlist() -> Result<()> {
    let patterns = json!({
        "keys":{"name":"Keys","events":{"a":event(0, 240)}},
        "held":{"name":"Held","events":{"a":event(3600, 480)}},
        "beat":{"name":"Beat","events":{"k":event(2880, 240)}},
        "empty":{"name":"Empty","events":{}}
    });
    let list = |placements: Value, markers: Value| playlist(patterns.clone(), placements, markers);
    for track in ["bell", "quiet"] {
        let keys = list(
            json!({"p":{"pattern":"keys","tick":7680,"track":track}}),
            json!({}),
        );
        assert_eq!(end(&keys)?, 3 * BAR);
    }
    let empty = list(
        json!({"p":{"pattern":"empty","tick":3840,"track":"bell"}}),
        json!({}),
    );
    assert_eq!(end(&empty)?, 2 * BAR);
    let held = list(
        json!({"p":{"pattern":"held","tick":3840,"track":"bell"}}),
        json!({}),
    );
    assert_eq!(end(&held)?, 3 * BAR);
    let mut kick = list(
        json!({"p":{"pattern":"beat","tick":0,"track":"kick"}}),
        json!({}),
    );
    kick["takes"]["Kick"] = json!("kick.wav");
    kick["playlist"]["samplers"]["kick"] = json!({"take":"Kick","frames":30000});
    assert_eq!(end(&kick)?, BAR);
    let marked = list(json!({}), json!({"End": 5 * 3840 + 1}));
    assert_eq!(end(&marked)?, 6 * BAR);
    let turn = list(json!({}), json!({"Turn": 4 * 3840}));
    assert_eq!(end(&turn)?, 4 * BAR);
    Ok(())
}

#[test]
fn markers_stay_on_their_bar_when_the_tempo_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let score = playlist(
        json!({"keys":{"name":"Keys","events":{"a":event(0, 960)}}}),
        json!({"p":{"pattern":"keys","tick":0,"track":"bell"}}),
        json!({"Turn":4 * 3840}),
    );
    let v = create(&db, score)?;
    assert_eq!(v["frames"], 4 * BAR);
    let turn = |v: &Value| philoop_music::playlist::frame(&v["score"], RATE, 4 * 3840);
    assert_eq!(turn(&v)?, 4 * BAR);
    let slow = edit(
        &db,
        &v,
        json!([{"path":["tempo"],"value":[[0,120],[8,60]]}]),
    )?;
    assert_eq!(
        slow["score"]["playlist"]["markers"],
        v["score"]["playlist"]["markers"]
    );
    assert_eq!(turn(&slow)?, 2 * BAR + 2 * 2 * BAR);
    assert_eq!(slow["frames"], 6 * BAR);
    Ok(())
}

#[test]
fn a_clip_grows_and_shrinks_the_song_with_its_notes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let score = playlist(
        json!({"keys":{"name":"Keys","events":{"a":event(0, 240)}}}),
        json!({"p":{"pattern":"keys","tick":0,"track":"bell"}}),
        json!({}),
    );
    let v = create(&db, score)?;
    assert_eq!(v["frames"], BAR);
    let note = |tick| json!([{"path":["playlist","patterns","keys","events","b"],"value":event(tick, 240)}]);
    let longer = edit(&db, &v, note(4000))?;
    assert_eq!(longer["frames"], 2 * BAR);
    let placed = edit(
        &db,
        &longer,
        json!([{"path":["playlist","placements","q"],"value":{"pattern":"keys","tick":3 * 3840,"track":"quiet"}}]),
    )?;
    assert_eq!(placed["frames"], 5 * BAR);
    let shorter = edit(
        &db,
        &placed,
        json!([{"path":["playlist","patterns","keys","events","b"]}]),
    )?;
    assert_eq!(shorter["frames"], 4 * BAR);
    let gone = edit(
        &db,
        &shorter,
        json!([{"path":["playlist","placements","q"]}]),
    )?;
    assert_eq!(gone["frames"], BAR);
    assert_eq!(gone["digest"], v["digest"]);
    Ok(())
}

fn create(db: &Path, score: Value) -> Result<Value> {
    let files = tone(db.parent().unwrap())?;
    project(
        db,
        json!({"op":"create","rate":RATE,"files":files,"score":score}),
    )
}
fn edit(db: &Path, v: &Value, edits: Value) -> Result<Value> {
    project(
        db,
        json!({"op":"edit","expected":v["token"],"actor":"agent","edits":edits}),
    )
}
fn read(wav: &Path) -> Result<Vec<[f32; 2]>> {
    let mut out = hound::WavReader::open(wav)?;
    let samples = out.samples::<f32>().collect::<Result<Vec<_>, _>>()?;
    Ok(samples.chunks(2).map(|x| [x[0], x[1]]).collect())
}
fn loud(x: &[f32; 2]) -> bool {
    x.iter().any(|s| s.abs() > length::SILENCE)
}
fn wraps(looped: &[[f32; 2]], kept: &[[f32; 2]]) -> bool {
    let mut sum = kept[..looped.len()].to_vec();
    for (i, x) in kept[looped.len()..].iter().enumerate() {
        sum[i % looped.len()][0] += x[0];
        sum[i % looped.len()][1] += x[1];
    }
    looped
        .iter()
        .flatten()
        .zip(sum.iter().flatten())
        .all(|(a, b)| (a - b).abs() <= length::SILENCE)
}
fn repeated(db: &Path, range: Option<[u64; 2]>, pass: u64) -> Result<Vec<[f32; 2]>> {
    let mut s = Session::open_native(db, "listener", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    let epoch = s.stop_handle().epoch();
    let len = match range {
        Some([a, b]) => {
            s.command(json!({"op":"play","epoch":epoch,"visits":[[a,b]],"repeat":true}))?;
            b - a
        }
        None => {
            play(&mut s, 0, true)?;
            s.status()["frames"].as_u64().unwrap()
        }
    };
    s.pull(((pass - 1) * len) as usize)?;
    s.pull(len as usize)
}

#[test]
fn edits_grow_and_shrink_the_song_and_undo_restores_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let first = create(&db, song(json!({"clips":{"a":clip(0., 1.)}})))?;
    assert_eq!(first["frames"], BAR);
    let longer = edit(
        &db,
        &first,
        json!([{"path":["clips","b"],"value":clip(20., 21.)}]),
    )?;
    assert_eq!(longer["frames"], 6 * BAR);
    assert_eq!(project(&db, json!({"op":"inspect"}))?["frames"], 6 * BAR);
    let shorter = edit(&db, &longer, json!([{"path":["clips","b"]}]))?;
    assert_eq!(shorter["frames"], BAR);
    assert_eq!(shorter["digest"], first["digest"]);
    let undone = project(
        &db,
        json!({"op":"undo","expected":shorter["token"],"actor":"agent","checked":longer["digest"]}),
    )?;
    assert_eq!(undone["frames"], 6 * BAR);
    assert!(edit(
        &db,
        &undone,
        json!([{"path":["length"],"value":{"tail":4}}])
    )
    .is_err());
    Ok(())
}

#[test]
fn create_takes_no_length_and_ends_after_the_last_note() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut score = notes(json!({"a":note(0., 1.)}));
    score["tracks"]["lead"]["instruments"] = json!(["bell"]);
    let silence = json!({"format":"philoop.graph/1","rate":RATE,"frames":RATE,"output":"z",
        "nodes":{"z":{"op":"patch","graph":{"nodes":{"z":{"op":"control","value":0}},"outputs":["z","z"]}}}});
    for base in [None, Some(silence)] {
        let mut request = json!({"op":"create","frames":10 * RATE,"rate":RATE,"score":score});
        if let Some(base) = base {
            request["project"] = base;
        }
        let error = format!(
            "{:#}",
            project(&dir.path().join("long.phlp"), request).unwrap_err()
        );
        assert!(error.contains("no fixed length"), "{error}");
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
    }
    let bell = dir.path().join("bell.rs");
    std::fs::write(&bell, "caller-supplied test bell")?;
    let mut files = tone(dir.path())?;
    files["bell.rs"] = json!(philoop_engine::batch::sha(&bell)?);
    let v = project(
        &dir.path().join("song.phlp"),
        json!({"op":"create","rate":RATE,"files":files,"score":score}),
    )?;
    assert_eq!(v["frames"], BAR);
    let describe = project(Path::new("."), json!({"op":"describe"}))?;
    let create = &describe["commands"]["cold"]["create"];
    assert!(!create.to_string().contains("frames"), "{create}");
    assert!(!describe["commands"]["usage"]
        .to_string()
        .contains("requires frames"));
    Ok(())
}

fn recording(dir: &Path, frames: u64) -> Result<(Value, Value)> {
    let path = dir.join("bed.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&path, spec)?;
    for i in 0..frames {
        let x = (i % 240) as i16 * 40 - 4800;
        wav.write_sample(x)?;
        wav.write_sample(-x)?;
    }
    wav.finalize()?;
    let mut files = tone(dir)?;
    files["bed.wav"] = json!(philoop_engine::batch::sha(&path)?);
    Ok((
        json!({"format":"philoop.graph/1","rate":RATE,"frames":frames,"output":"bed",
            "nodes":{"bed":{"op":"sample","files":{"audio":"bed.wav"}}}}),
        files,
    ))
}
fn lengths(db: &Path) -> Result<[u64; 3]> {
    let v = project(db, json!({"op":"inspect"}))?;
    let reopened =
        Session::open_native(db, "listener", Stop::default())?.status()["frames"].clone();
    let wav = db.with_extension("cut.wav");
    project(
        db,
        json!({"op":"export","expected":v["token"],"out":wav,"tail":"cut"}),
    )?;
    let cut = read(&wav)?.len() as u64;
    std::fs::remove_file(&wav)?;
    Ok([
        v["frames"].as_u64().unwrap(),
        reopened.as_u64().unwrap(),
        cut,
    ])
}

#[test]
fn removing_music_shrinks_a_song_back_to_the_patch_under_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let hum = json!({"format":"philoop.graph/1","rate":RATE,"frames":5 * BAR,"output":"hum",
        "nodes":{"hum":{"op":"patch","graph":{"nodes":{"level":{"op":"control","value":0.01}},"outputs":["level","level"]}}}});
    let long = song(json!({"clips":{"n":clip(119., 120.)}}));
    let cut = json!([{"path":["clips","n"]}]);
    let files = tone(dir.path())?;
    let db = dir.path().join("song.phlp");
    let v = project(
        &db,
        json!({"op":"create","project":hum,"files":files,"score":long}),
    )?;
    assert_eq!(v["frames"], 30 * BAR);
    assert_eq!(edit(&db, &v, cut.clone())?["frames"], 5 * BAR);
    assert_eq!(lengths(&db)?, [5 * BAR; 3]);
    let live = dir.path().join("live.phlp");
    project(
        &live,
        json!({"op":"create","project":hum,"files":files,"score":long}),
    )?;
    let mut s = Session::open_native(&live, "musician", Stop::default())?;
    assert_eq!(s.status()["frames"], 30 * BAR);
    s.command(json!({"op":"commit","version":s.status()["version"],"gesture":"cut","edits":cut}))?;
    assert_eq!(s.status()["frames"], 5 * BAR);
    settle(&mut s)?;
    drop(s);
    assert_eq!(lengths(&live)?, [5 * BAR; 3]);
    let short = dir.path().join("short.phlp");
    let v = project(
        &short,
        json!({"op":"create","project":hum,"files":files,"score":song(json!({}))}),
    )?;
    assert_eq!(v["frames"], 5 * BAR);
    let longer = edit(
        &short,
        &v,
        json!([{"path":["clips","n"],"value":clip(119., 120.)}]),
    )?;
    assert_eq!(longer["frames"], 30 * BAR);
    let copy = dir.path().join("copy.phlp");
    let copied = philoop_music::save_workspace(&short, &copy, false, false)?;
    for (db, v) in [(&short, &longer), (&copy, &copied)] {
        let name = db.file_name().unwrap().to_string_lossy();
        assert_eq!(edit(db, v, cut.clone())?["frames"], 5 * BAR, "{name}");
        assert_eq!(lengths(db)?, [5 * BAR; 3], "{name}");
    }
    Ok(())
}

#[test]
fn a_saved_copy_shrinks_back_to_the_recording_under_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (bed, files) = recording(dir.path(), 4 * BAR)?;
    let score = playlist(
        json!({"keys":{"name":"Keys","events":{"a":event(0, 240)}}}),
        json!({}),
        json!({}),
    );
    let db = dir.path().join("song.phlp");
    let v = project(
        &db,
        json!({"op":"create","project":bed,"files":files,"score":score}),
    )?;
    assert_eq!(v["frames"], 4 * BAR);
    let longer = edit(
        &db,
        &v,
        json!([{"path":["playlist","placements","p"],"value":{"pattern":"keys","tick":76800,"track":"bell"}}]),
    )?;
    assert_eq!(longer["frames"], 21 * BAR);
    let copy = dir.path().join("copy.phlp");
    let copied = philoop_music::save_workspace(&db, &copy, false, false)?;
    for (db, v) in [(&db, &longer), (&copy, &copied)] {
        let name = db.file_name().unwrap().to_string_lossy();
        assert_eq!(v["frames"], 21 * BAR, "{name}");
        let shorter = edit(db, v, json!([{"path":["playlist","placements","p"]}]))?;
        assert_eq!(shorter["frames"], 4 * BAR, "{name}");
        assert_eq!(lengths(db)?, [4 * BAR; 3], "{name}");
    }
    let mut s = Session::open_native(&copy, "musician", Stop::default())?;
    s.command(
        json!({"op":"commit","version":s.status()["version"],"gesture":"tap",
        "edits":[{"path":["clips","tap"],"value":clip(0., 1.)}]}),
    )?;
    assert_eq!(s.status()["frames"], 4 * BAR);
    settle(&mut s)?;
    drop(s);
    assert_eq!(lengths(&copy)?, [4 * BAR; 3]);
    Ok(())
}

fn folder(dir: &Path) -> Result<std::collections::BTreeMap<std::ffi::OsString, Vec<u8>>> {
    std::fs::read_dir(dir)?
        .map(|entry| {
            let entry = entry?;
            Ok((entry.file_name(), std::fs::read(entry.path())?))
        })
        .collect()
}

#[test]
fn a_song_saved_without_the_length_under_it_is_rejected_untouched() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let (bed, files) = recording(dir.path(), BAR)?;
    let v = project(
        &db,
        json!({"op":"create","project":bed,"files":files,"score":song(json!({}))}),
    )?;
    let sql = rusqlite::Connection::open(&db)?;
    let raw: String = sql.query_row("SELECT base FROM workspace", [], |r| r.get(0))?;
    let mut old: Value = serde_json::from_str(&raw)?;
    let arrangement = old["metadata"]["arrangement"].as_object_mut().unwrap();
    assert!(arrangement.remove("backing_frames").is_some());
    sql.execute("UPDATE workspace SET base=?", [old.to_string()])?;
    drop(sql);
    let before = folder(dir.path())?;
    let rejected = |error: anyhow::Error| {
        let error = format!("{error:#}");
        assert!(error.contains("earlier build"), "{error}");
    };
    for request in [
        json!({"op":"inspect"}),
        json!({"op":"edit","expected":v["token"],"actor":"agent",
            "edits":[{"path":["clips","a"],"value":clip(0., 1.)}]}),
    ] {
        rejected(project(&db, request).unwrap_err());
    }
    rejected(
        philoop_music::save_workspace(&db, &dir.path().join("copy.phlp"), false, false)
            .unwrap_err(),
    );
    rejected(
        Session::open_native(&db, "musician", Stop::default())
            .err()
            .unwrap(),
    );
    assert_eq!(folder(dir.path())?, before);
    Ok(())
}

#[test]
fn export_keeps_the_tail_until_it_fades_out() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, echoing(song(json!({"clips":{"a":clip(4., 8.)}}))))?;
    assert_eq!(v["frames"], 2 * BAR);
    let wav = dir.path().join("song.wav");
    let out = project(&db, json!({"op":"export","expected":v["token"],"out":wav}))?;
    let heard = read(&wav)?;
    assert_eq!(out["frames"], heard.len() as u64);
    let tail = heard.len() as u64 - 2 * BAR;
    assert_eq!(tail, ECHO);
    assert!(loud(heard.last().unwrap()));
    let token = v["token"].as_str().unwrap();
    let fresh = render(
        &db,
        token,
        0,
        heard.len() as u64 + u64::from(RATE),
        Registry::default(),
    )?;
    assert_eq!(heard, fresh[..heard.len()]);
    assert!(!fresh[heard.len()..].iter().any(loud));
    let part = dir.path().join("part.wav");
    project(
        &db,
        json!({"op":"export","expected":v["token"],"out":part,"start":BAR,"stop":3 * BAR,"tail":"cut"}),
    )?;
    assert_eq!(read(&part)?, fresh[BAR as usize..3 * BAR as usize]);
    let end = 2 * BAR as usize;
    let cut = dir.path().join("cut.wav");
    project(
        &db,
        json!({"op":"export","expected":v["token"],"out":cut,"tail":"cut"}),
    )?;
    assert_eq!(read(&cut)?, fresh[..end]);
    let looped = dir.path().join("loop.wav");
    let out = project(
        &db,
        json!({"op":"export","expected":v["token"],"out":looped,"tail":"wrap"}),
    )?;
    assert_eq!(out["frames"], end as u64);
    let wrapped = read(&looped)?;
    assert!(wrapped[..100].iter().any(loud) && !heard[..100].iter().any(loud));
    assert!(wraps(&wrapped, &heard));
    assert_eq!(wrapped, repeated(&db, None, 9)?);
    let quiet = edit(
        &db,
        &v,
        json!([{"path":["clips","a","span"],"value":[{"beat":4},{"beat":5}]}]),
    )?;
    let wav = dir.path().join("quiet.wav");
    project(
        &db,
        json!({"op":"export","expected":quiet["token"],"out":wav}),
    )?;
    assert_eq!(read(&wav)?.len() as u64, 2 * BAR);
    Ok(())
}

#[test]
fn a_drone_stops_after_the_longest_tail_with_a_fade() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let drone = json!({"op":"patch","graph":{"nodes":{
        "hz":{"op":"control","value":220,"events":[{"frame":10,"value":110}]},
        "tone":{"op":"sine","hz":"hz"}},"outputs":["tone","tone"]}});
    let mut score = song(json!({}));
    score["tracks"]["lead"]["instruments"] = json!(["drone"]);
    score["instruments"]["drone"] = drone;
    let v = create(&db, score)?;
    assert_eq!(v["frames"], BAR);
    let wav = dir.path().join("drone.wav");
    project(&db, json!({"op":"export","expected":v["token"],"out":wav}))?;
    let heard = read(&wav)?;
    let longest = BAR + length::MAX_TAIL_SECONDS * u64::from(RATE);
    assert!(heard.len() as u64 <= longest && heard.len() as u64 > longest - 100);
    let peak =
        |range: std::ops::Range<usize>| heard[range].iter().map(|x| x[0].abs()).fold(0., f32::max);
    let fade = heard.len() - 2880;
    assert!(peak(fade - 1000..fade) > 0.99);
    assert!(peak(fade + 1440..fade + 1540) < 0.52);
    assert!(peak(heard.len() - 100..heard.len()) < 0.04);
    let looped = dir.path().join("loop.wav");
    project(
        &db,
        json!({"op":"export","expected":v["token"],"out":looped,"tail":"wrap"}),
    )?;
    assert_eq!(read(&looped)?, repeated(&db, None, 16)?);
    Ok(())
}

#[test]
fn a_selection_keeps_or_wraps_its_tail_like_the_song() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(
        &db,
        echoing(song(json!({"clips":{"a":clip(4., 8.),"b":clip(9., 10.)}}))),
    )?;
    let range = [BAR, 2 * BAR + BEAT / 2];
    let keep = dir.path().join("keep.wav");
    let out = project(
        &db,
        json!({"op":"export","expected":v["token"],"out":keep,"start":range[0],"stop":range[1]}),
    )?;
    let kept = read(&keep)?;
    assert_eq!(
        (
            out["start"].clone(),
            out["stop"].clone(),
            out["frames"].clone()
        ),
        (json!(range[0]), json!(range[1]), json!(kept.len()))
    );
    let tail = kept.len() as u64 - (range[1] - range[0]);
    assert!(tail > u64::from(RATE), "{tail}");
    let alone = edit(&db, &v, json!([{"path":["clips","b"]}]))?;
    let token = alone["token"].as_str().unwrap();
    let straight = render(
        &db,
        token,
        range[0],
        range[0] + kept.len() as u64,
        Registry::default(),
    )?;
    assert_eq!(kept, straight);
    let looped = dir.path().join("loop.wav");
    project(
        &db,
        json!({"op":"export","expected":alone["token"],"out":looped,"start":range[0],"stop":range[1],"tail":"wrap"}),
    )?;
    let wrapped = read(&looped)?;
    assert_eq!(wrapped.len() as u64, range[1] - range[0]);
    assert!(wraps(&wrapped, &kept));
    assert_eq!(wrapped, repeated(&db, Some(range), 15)?);
    Ok(())
}

fn settle(s: &mut Session) -> Result<()> {
    let start = std::time::Instant::now();
    while s.status()["pending"] != 0 {
        anyhow::ensure!(start.elapsed().as_secs() < 10, "save timed out");
        for event in s.poll() {
            anyhow::ensure!(event["kind"] != "error", "{event}");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}
fn play(s: &mut Session, frame: u64, repeat: bool) -> Result<Value> {
    s.command(json!({"op":"play","epoch":s.stop_handle().epoch(),"frame":frame,"repeat":repeat}))
}

#[test]
fn a_live_edit_moves_the_end_while_the_song_keeps_playing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    create(&db, song(json!({"clips":{"a":clip(0., 1.)}})))?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    assert_eq!(s.status()["frames"], BAR);
    play(&mut s, 0, false)?;
    let mut heard = s.pull(BEAT as usize)?;
    s.command(
        json!({"op":"commit","version":s.status()["version"],"gesture":"far",
        "edits":[{"path":["clips","b"],"value":clip(12., 13.)}]}),
    )?;
    assert_eq!(s.status()["frames"], 4 * BAR);
    assert!(s.prepared());
    heard.extend(s.pull((5 * BAR - BEAT) as usize)?);
    let status = s.status();
    assert_eq!(
        (status["playing"].clone(), status["frame"].clone()),
        (json!(true), json!(5 * BAR))
    );
    settle(&mut s)?;
    let saved = project(&db, json!({"op":"inspect"}))?;
    assert_eq!(saved["frames"], 4 * BAR);
    let token = saved["token"].as_str().unwrap();
    let fresh = render(&db, token, 0, 5 * BAR, Registry::default())?;
    assert!(heard[12 * BEAT as usize..13 * BEAT as usize]
        .iter()
        .any(|f| f[0] != 0.));
    assert_eq!(heard, fresh);
    play(&mut s, 4 * BAR - 100, true)?;
    s.pull(200)?;
    assert_eq!(s.status()["frame"], 100);
    s.command(json!({"op":"undo","version":s.status()["version"],"gesture":"back"}))?;
    assert_eq!(s.status()["frames"], BAR);
    assert!(s.prepared());
    s.pull((BAR - 100) as usize)?;
    assert_eq!(
        (s.status()["frame"].clone(), s.status()["iteration"].clone()),
        (json!(0), json!(2))
    );
    play(&mut s, 3 * BAR, true)?;
    s.pull(BAR as usize)?;
    assert_eq!(s.status()["frame"], 4 * BAR);
    let late = s.retime(&json!([{"beat":12},{"beat":13}]), [20 * BEAT, 21 * BEAT])?;
    assert_eq!(late, json!([{"beat":"20/1"},{"beat":"21/1"}]));
    Ok(())
}

#[test]
fn a_peer_edit_past_the_end_reaches_an_open_session() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, song(json!({"clips":{"a":clip(0., 1.)}})))?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    let next = edit(
        &db,
        &v,
        json!([{"path":["clips","b"],"value":clip(24., 25.)}]),
    )?;
    let start = std::time::Instant::now();
    while s.status()["token"] != next["token"] {
        anyhow::ensure!(start.elapsed().as_secs() < 10, "missing peer edit");
        s.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(s.status()["frames"], 7 * BAR);
    assert!(s.prepared());
    let reply: Value = s.object("clips", "b");
    assert_eq!(reply["span"], json!([24 * BEAT, 25 * BEAT]));
    Ok(())
}

#[test]
fn the_end_follows_the_meter_while_the_song_plays() -> Result<()> {
    let meter = |meter: Value, extra: Value| {
        let mut score = song(extra);
        score["meter"] = meter;
        score
    };
    assert_eq!(end(&meter(json!([3, 4]), json!({})))?, 3 * BEAT);
    let waltz = meter(json!([3, 4]), json!({"clips":{"n":clip(4., 5.)}}));
    assert_eq!(end(&waltz)?, 6 * BEAT);
    let seven = meter(json!([7, 8]), json!({"clips":{"n":clip(6., 7.)}}));
    assert_eq!(end(&seven)?, 7 * BEAT);
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(
        &db,
        playlist(
            json!({"keys":{"name":"Keys","events":{"a":event(0, 240)}}}),
            json!({"p":{"pattern":"keys","tick":0,"track":"bell"}}),
            json!({}),
        ),
    )?;
    assert_eq!(v["frames"], BAR);
    let exports = |v: &Value| -> Result<Vec<u64>> {
        ["cut", "wrap"]
            .into_iter()
            .map(|tail| {
                let wav = dir.path().join(format!("{tail}-{}.wav", v["frames"]));
                project(
                    &db,
                    json!({"op":"export","expected":v["token"],"out":wav,"tail":tail}),
                )?;
                Ok(read(&wav)?.len() as u64)
            })
            .collect()
    };
    assert_eq!(exports(&v)?, [BAR; 2]);
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    play(&mut s, 0, true)?;
    s.pull((BAR + BEAT) as usize)?;
    assert_eq!(s.status()["frame"], BEAT);
    let next = edit(&db, &v, json!([{"path":["meter"],"value":[3,4]}]))?;
    assert_eq!(next["frames"], 3 * BEAT);
    assert_eq!(exports(&next)?, [3 * BEAT; 2]);
    let start = std::time::Instant::now();
    while s.status()["token"] != next["token"] {
        anyhow::ensure!(start.elapsed().as_secs() < 10, "missing peer edit");
        s.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(s.status()["frames"], 3 * BEAT);
    assert!(s.prepared());
    s.pull((2 * BEAT + 100) as usize)?;
    let status = s.status();
    assert_eq!(
        (status["playing"].clone(), status["frame"].clone()),
        (json!(true), json!(100))
    );
    Ok(())
}
