//! Tracks, buses, sends and Master: what plays live sounds exactly as a
//! fresh render, and as the batch graph. Synthetic WAVs only; no device or
//! installed plugins. The optional native clock fixture uses a C compiler.
use anyhow::{ensure, Result};
use philoop_music::{
    apply_edits,
    playlist::{self, Playlist},
    project, render, Levels, Output, Registry, Session, Stop,
};
use serde_json::{json, Value};
use std::path::Path;

const RATE: u32 = 48000;
/// Two bars at 120 BPM.
const SONG: u64 = 192000;
/// A bar and a beat at 120 BPM.
const BAR: u64 = 96000;
const BEAT: u64 = 24000;

/// A mono 48 kHz WAV and its pin.
fn wav(dir: &Path, name: &str, samples: impl IntoIterator<Item = f32>) -> Result<String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let path = dir.join(name);
    let mut w = hound::WavWriter::create(&path, spec)?;
    for x in samples {
        w.write_sample(x)?;
    }
    w.finalize()?;
    philoop_engine::batch::sha(&path)
}

fn stereo_wav(dir: &Path, name: &str, frames: &[[f32; 2]]) -> Result<String> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let path = dir.join(name);
    let mut w = hound::WavWriter::create(&path, spec)?;
    for &[l, r] in frames {
        w.write_sample(l)?;
        w.write_sample(r)?;
    }
    w.finalize()?;
    philoop_engine::batch::sha(&path)
}

/// The Glass and Bass takes: a second of a fading 800 Hz square at C5, and
/// a quarter second of a fading 200 Hz square that its C3 note slows to a
/// second.
fn tones(dir: &Path) -> Result<(String, String)> {
    let glass = wav(
        dir,
        "glass.wav",
        (0..48000).map(|i| 0.3 * (1. - i as f32 / 48000.) * if i % 60 < 30 { 1. } else { -1. }),
    )?;
    let bass = wav(
        dir,
        "bass.wav",
        (0..12000).map(|i| 0.25 * (1. - i as f32 / 12000.) * if i % 240 < 120 { 1. } else { -1. }),
    )?;
    Ok((glass, bass))
}

fn track(kind: &str, name: &str, position: u64) -> Value {
    json!({"kind":kind,"name":name,"position":position})
}
fn note(tick: u64, duration: u64, pitch: u8, velocity: u8) -> Value {
    json!({"tick":tick,"duration":duration,"pitch":pitch,"velocity":velocity})
}

/// Four Sampler tracks, each straight into Master, whose effect halves the
/// whole mix: Keys plays the Glass take, Bass the Bass take, and Kick and
/// Hat their own. Kick plays a clip and a linked copy in bar 2, Hat a clip
/// and an independent copy.
fn studio(dir: &Path) -> Result<Value> {
    let kick = wav(
        dir,
        "kick.wav",
        (0..4800).map(|i| 0.8 * (1. - i as f32 / 4800.) * if i % 40 < 20 { 1. } else { -1. }),
    )?;
    let hat = wav(
        dir,
        "hat.wav",
        (0..2400).map(|i| 0.3 * (1. - i as f32 / 2400.) * if i % 6 < 3 { 1. } else { -1. }),
    )?;
    let (glass, bass) = tones(dir)?;
    let mut tracks = json!({
        "keys":track("instrument", "Keys", 0),
        "kick":track("instrument", "Kick", 1),
        "hat":track("instrument", "Hat", 2),
        "bass":track("instrument", "Bass", 3),
        "backing":{"gain":0.75,"effects":["half"]}
    });
    for (id, gain, pan) in [
        ("keys", 0.8, -0.25),
        ("kick", 0.9, 0.),
        ("hat", 0.7, 0.4),
        ("bass", 0.6, -0.5),
    ] {
        tracks[id]["gain"] = json!(gain);
        if pan != 0. {
            tracks[id]["pan"] = json!(pan);
        }
    }
    let mut h2 = note(2880, 240, 60, 90);
    h2["pan"] = json!(-30);
    let hat_notes = json!({"h1":note(960, 240, 48, 90),"h2":h2});
    Ok(json!({
        "files":{"kick.wav":kick,"hat.wav":hat,"glass.wav":glass,"bass.wav":bass},
        "score":{
            "tempo":[[0,120]],
            "tracks":tracks,
            "effects":{"half":{"op":"patch","graph":{"nodes":{
                "l":{"op":"input","channel":0},"r":{"op":"input","channel":1},
                "g":{"op":"control","value":0.5},
                "a":{"op":"mul","a":"l","b":"g"},"b":{"op":"mul","a":"r","b":"g"}
            },"outputs":["a","b"]}}},
            "takes":{"Kick":"kick.wav","Hat":"hat.wav","Glass":"glass.wav","Bass":"bass.wav"},
            "playlist":{
                "samplers":{
                    "keys":{"take":"Glass","frames":48000},
                    "kick":{"take":"Kick","frames":4800},
                    "hat":{"take":"Hat","frames":2400},
                    "bass":{"take":"Bass","frames":12000}
                },
                "patterns":{
                    // The kick on C5 and C6, the hat on C4 and C5.
                    "kick.1":{"name":"Kick","events":{
                        "k1":note(0, 240, 60, 127),"k2":note(1920, 240, 72, 100)}},
                    "hat.1":{"name":"Hat","events":hat_notes},
                    "hat.2":{"name":"Hat","events":hat_notes},
                    "keys.1":{"name":"Keys","events":{
                        "c":note(0, 1920, 60, 100),"e":note(0, 1920, 64, 90)}},
                    "bass.1":{"name":"Bass","events":{"b":note(0, 960, 36, 110)}}
                },
                "placements":{
                    "kick.1":{"pattern":"kick.1","tick":0,"track":"kick"},
                    "kick.2":{"pattern":"kick.1","tick":3840,"track":"kick"},
                    "hat.1":{"pattern":"hat.1","tick":0,"track":"hat"},
                    "hat.2":{"pattern":"hat.2","tick":3840,"track":"hat"},
                    "keys.1":{"pattern":"keys.1","tick":0,"track":"keys"},
                    "bass.1":{"pattern":"bass.1","tick":0,"track":"bass"}
                },
                "markers":{"Opening":0}
            }
        }
    }))
}

/// A patch that scales both sides by `gain`.
fn gain_patch(gain: f64) -> Value {
    json!({"op":"patch","graph":{"nodes":{
        "l":{"op":"input","channel":0},"r":{"op":"input","channel":1},
        "g":{"op":"control","value":gain},
        "a":{"op":"mul","a":"l","b":"g"},"b":{"op":"mul","a":"r","b":"g"}
    },"outputs":["a","b"]}})
}

/// The same song with every note at full velocity and centred, for the
/// batch graph: playback rounds a Sampler hit's gain to `f32` where the
/// batch graph's gain automation keeps `f64`, which this check is not about.
fn full_velocity(mut song: Value) -> Value {
    let score = &mut song["score"];
    for (_, pattern) in score["playlist"]["patterns"].as_object_mut().unwrap() {
        for (_, note) in pattern["events"].as_object_mut().unwrap() {
            note["velocity"] = json!(127);
            note.as_object_mut().unwrap().remove("pan");
        }
    }
    song
}

/// The studio through buses. Kick and Hat output to Drums, Keys and Drums
/// to Group, Group and Bass to Master. Drums sends to Verb before its fader,
/// Bass after its fader. Verb echoes and outputs to Master. Bass plays a
/// linked copy in bar 2.
fn routed(dir: &Path) -> Result<Value> {
    let mut song = studio(dir)?;
    song["score"]["playlist"]["placements"]["bass.2"] =
        json!({"pattern":"bass.1","tick":3840,"track":"bass"});
    let t = &mut song["score"]["tracks"];
    t["keys"]["output"] = json!("group");
    t["kick"]["output"] = json!("drums");
    t["hat"]["output"] = json!("drums");
    t["bass"]["sends"] = json!({"verb":0.25});
    t["drums"] = json!({"kind":"bus","name":"Drums","position":4,"gain":0.8,"pan":0.2,
        "output":"group","sends":{"verb":0.5},"pre_sends":["verb"]});
    t["group"] = json!({"kind":"bus","name":"Group","position":5,"gain":0.9});
    t["verb"] = json!({"kind":"bus","name":"Verb","position":6,"gain":0.7,"effects":["echo"]});
    song["score"]["effects"]["echo"] = json!({"op":"patch","graph":{"nodes":{
        "l":{"op":"input","channel":0},"r":{"op":"input","channel":1},
        "dl":{"op":"delay","input":"l","frames":3000,"feedback":0.3},
        "dr":{"op":"delay","input":"r","frames":4500,"feedback":0.3}
    },"outputs":["dl","dr"]}});
    Ok(song)
}

fn create(db: &Path, song: &Value) -> Result<Value> {
    let mut request = song.clone();
    request["op"] = json!("create");
    request["rate"] = json!(RATE);
    project(db, request)
}
fn edit(db: &Path, v: &Value, edits: Value) -> Result<Value> {
    project(
        db,
        json!({"op":"edit","expected":v["token"],"actor":"agent","edits":edits}),
    )
}
fn hear(db: &Path, v: &Value) -> Result<Vec<[f32; 2]>> {
    render(
        db,
        v["token"].as_str().unwrap(),
        0,
        SONG,
        Registry::default(),
    )
}
/// A fresh render of the song with these edits, from its own workspace.
fn variant(dir: &Path, song: &Value, name: &str, edits: Value) -> Result<Vec<[f32; 2]>> {
    let mut changed = song.clone();
    changed["score"] = apply_edits(&song["score"], edits.as_array().unwrap())?;
    let db = dir.join(format!("{name}.phlp"));
    let v = create(&db, &changed)?;
    hear(&db, &v)
}
/// Mute each of these tracks.
fn mute(ids: &[&str]) -> Value {
    json!(ids
        .iter()
        .map(|id| json!({"path":["tracks",id,"mute"],"value":true}))
        .collect::<Vec<_>>())
}
fn loud(audio: &[[f32; 2]]) -> bool {
    audio.iter().flatten().any(|x| x.abs() > 1e-3)
}
fn settle(s: &mut Session) -> Result<()> {
    let start = std::time::Instant::now();
    while s.status()["pending"] != 0 {
        ensure!(start.elapsed().as_secs() < 10, "save timed out");
        for event in s.poll() {
            ensure!(event["kind"] != "error", "{event}");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}
/// Wait until an open session holds the saved song `v`.
fn follow(s: &mut Session, v: &Value) -> Result<()> {
    let start = std::time::Instant::now();
    while s.status()["token"] != v["token"] {
        ensure!(start.elapsed().as_secs() < 10, "missing peer edit");
        for event in s.poll() {
            ensure!(event["kind"] != "error", "{event}");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}
fn commit(s: &mut Session, gesture: &str, edits: Value) -> Result<Value> {
    s.command(
        json!({"op":"commit","version":s.status()["version"],"gesture":gesture,"edits":edits}),
    )
}
fn render_batch(dir: &Path, v: &Value, frames: usize) -> Result<Vec<[f32; 2]>> {
    let work = tempfile::tempdir()?;
    let mut proj = v["project"].clone();
    proj["format"] = json!("philoop.graph/1");
    let res = philoop_engine::batch::run(
        json!({
            "action": "preview",
            "hashes": v["files"],
            "pinned": {},
            "environment": {},
            "job": work.path(),
            "destination": work.path(),
            "root": dir,
            "start": 0,
            "stop": frames,
            "project": proj
        }),
        &mut |_| anyhow::bail!("unexpected foreign processor"),
    )?;
    let out = proj["output"].as_str().unwrap();
    let ch = res["plan"]["nodes"][out]["channels"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("missing channels in {res}"))? as usize;
    let data =
        philoop_engine::batch::read_npy(&work.path().join("0.npy"), ch, frames, [0, frames])?;
    Ok((0..frames)
        .map(|i| [data.data[i], data.data[if ch > 1 { frames + i } else { i }]])
        .collect())
}
/// One stage of a fresh render of the saved song over `span`, exactly as
/// the exported WAV holds it: the mix, or a track with everything feeding
/// it after its fader (`score/track/ID`) or before it (`score/stem/ID`).
fn stage(db: &Path, token: &Value, target: &str, [start, stop]: [u64; 2]) -> Result<Vec<[f32; 2]>> {
    let dir = tempfile::tempdir_in(db.parent().unwrap())?;
    let out = dir.path().join("stage.wav");
    project(
        db,
        json!({"op":"render","expected":token,"targets":[target],"out":out,
            "start":start,"stop":stop,"tail":"cut"}),
    )?;
    let samples = hound::WavReader::open(&out)?
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    Ok(samples.as_chunks::<2>().0.to_vec())
}

#[test]
fn tracks_and_master_play_live_as_rendered() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = studio(dir.path())?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    assert_eq!(v["frames"], SONG);
    let fresh = hear(&db, &v)?;
    assert!(loud(&fresh));
    // Played live, the song is the render, sample for sample, and the
    // batch graph is too.
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(SONG as usize)?, fresh);
    // Master has no solo or separator, live or saved.
    for field in ["solo", "separator"] {
        let master = json!([{"path":["tracks","backing",field],"value":true}]);
        assert!(commit(&mut s, field, master).is_err(), "{field}");
    }
    assert_eq!(s.status()["token"], v["token"]);
    drop(s);
    let full = dir.path().join("full.phlp");
    let s = create(&full, &full_velocity(song.clone()))?;
    assert_eq!(
        render_batch(dir.path(), &s, SONG as usize)?,
        hear(&full, &s)?
    );
    let dir = dir.path();
    // Master wraps the tracks: its effect and fader act on the whole mix.
    let dry = variant(
        dir,
        &song,
        "dry",
        json!([{"path":["tracks","backing","effects"],"value":[]}]),
    )?;
    assert_ne!(dry, fresh);
    for (a, b) in fresh.iter().zip(&dry) {
        assert_eq!(*a, b.map(|x| x * 0.5));
    }
    let quiet = variant(
        dir,
        &song,
        "quiet",
        json!([{"path":["tracks","backing","effects"],"value":[]},
            {"path":["tracks","backing","gain"],"value":0.375}]),
    )?;
    assert_eq!(quiet, fresh);
    // A muted track sounds like one with no clips.
    let muted = variant(dir, &song, "muted", mute(&["hat"]))?;
    let hatless = variant(
        dir,
        &song,
        "hatless",
        json!([{"path":["playlist","placements","hat.1"]},
            {"path":["playlist","placements","hat.2"]}]),
    )?;
    assert_ne!(muted, fresh);
    assert_eq!(muted, hatless);
    // A soloed track silences the others, never Master.
    let solo = variant(
        dir,
        &song,
        "solo",
        json!([{"path":["tracks","kick","solo"],"value":true}]),
    )?;
    let alone = variant(dir, &song, "alone", mute(&["keys", "hat", "bass"]))?;
    assert_eq!(solo, alone);
    assert!(loud(&solo));
    // A muted Master is silent.
    let master = variant(
        dir,
        &song,
        "master",
        json!([{"path":["tracks","backing","mute"],"value":true}]),
    )?;
    assert!(!loud(&master));
    Ok(())
}

#[test]
fn the_graph_mirrors_each_tracks_instrument_fader_and_master() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    // Keys is an instrument that plays notes here, a caller's native
    // processor. Building the graph runs no processor.
    let mut song = studio(dir.path())?;
    let source = dir.path().join("keys.rs");
    std::fs::write(&source, "caller-supplied test instrument")?;
    song["files"]["keys.rs"] = json!(philoop_engine::batch::sha(&source)?);
    let score = &mut song["score"];
    score["playlist"]["samplers"]
        .as_object_mut()
        .unwrap()
        .remove("keys");
    score["instruments"] = json!({"keys":{"op":"native","source":"keys.rs"}});
    let v = create(&db, &song)?;
    let nodes = &v["project"]["nodes"];
    // A voice sums its notes in stereo, straight into its track.
    assert_eq!(
        nodes["score/voices/keys"]["inputs"],
        json!({"instrument":"score/instrument/keys","silence":"score/silence"})
    );
    let source = |id: &str| nodes[format!("score/source/{id}")]["inputs"].clone();
    assert_eq!(
        source("keys"),
        json!({"score/voices/keys":"score/voices/keys"})
    );
    // A Sampler's hits sum on its stage. The linked copy plays the same.
    let kick = nodes["score/voices/kick"]["inputs"].as_object().unwrap();
    assert!(kick.contains_key("score/clip/@pattern/kick.1/k1"));
    assert!(kick.contains_key("score/clip/@pattern/kick.2/k2"));
    assert_eq!(
        nodes["score/clip/@pattern/kick.1/k2"]["params"]["speed"].as_f64(),
        Some(2.)
    );
    // No channel stage: the fader is the track's gain and pan.
    assert!(nodes
        .as_object()
        .unwrap()
        .keys()
        .all(|k| !k.starts_with("score/channel/")));
    let gain = |node: &Value, side: &str| {
        node["graph"]["nodes"][format!("gain_{side}")]["value"]
            .as_f64()
            .unwrap()
    };
    let [l, r] = philoop_music::mixer::PanLaw::Circular.balance(-0.25);
    let keys = &nodes["score/track/keys"];
    assert_eq!(
        (gain(keys, "left"), gain(keys, "right")),
        (0.8 * l, 0.8 * r)
    );
    // Every track plays into Master's pairwise sum, before its effect.
    let master = source("backing");
    assert_eq!(master["tracks"], "score/sum/2");
    assert_eq!(
        nodes["score/sum/0"]["inputs"],
        json!({"left":"score/track/bass","right":"score/track/hat"})
    );
    assert_eq!(
        nodes["score/effect/half"]["inputs"]["input"],
        "score/source/backing"
    );
    assert_eq!(
        nodes["score/mix"]["inputs"],
        json!({"backing":"score/track/backing"})
    );
    // A fader is a control value in that stage, up to +5.6 dB.
    let louder = edit(
        &db,
        &v,
        json!([{"path":["tracks","keys","gain"],"value":1.25}]),
    )?;
    let keys = &louder["project"]["nodes"]["score/track/keys"];
    assert_eq!(gain(keys, "right"), 1.25 * r);
    assert!(edit(
        &db,
        &louder,
        json!([{"path":["tracks","keys","gain"],"value":2.0}])
    )
    .is_err());
    Ok(())
}

#[test]
fn a_sampler_track_repitches_c4_c5_and_c6_like_fl_resample() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // A rising ramp, so each speed reads a different part of it.
    let take: Vec<f32> = (0..1024).map(|i| (i + 1) as f32 / 1024.).collect();
    let pin = wav(dir.path(), "ramp.wav", take.clone())?;
    let song = json!({
        "files":{"ramp.wav":pin},
        "score":{
            "tempo":[[0,120]],
            "tracks":{"ramp":track("instrument", "Ramp", 0)},
            "takes":{"Ramp":"ramp.wav"},
            "playlist":{
                "samplers":{"ramp":{"take":"Ramp","frames":1024}},
                "patterns":{"ramp.1":{"name":"Steps","events":{
                    "c5":note(0, 240, 60, 127),"c6":note(960, 240, 72, 127),
                    "c4":note(1920, 240, 48, 127)}}},
                "placements":{"ramp.1":{"pattern":"ramp.1","tick":0,"track":"ramp"}}
            }
        }
    });
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let fresh = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        96000,
        Registry::default(),
    )?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(96000)?, fresh);
    assert_eq!(render_batch(dir.path(), &v, 96000)?, fresh);
    // A centred track at 0 dB plays the take as it is, on both sides.
    let close = |at: usize, expected: f32| {
        let x = fresh[at];
        assert!(
            (x[0] - expected).abs() < 1e-6 && x[0] == x[1],
            "frame {at}: {x:?}, expected {expected}"
        );
    };
    // C5 plays the sample as it is, 1024 frames.
    for (k, &x) in take.iter().enumerate() {
        close(k, x);
    }
    close(1024, 0.);
    // C6 plays it twice as fast, an octave up, in 512 frames.
    for k in 0..512 {
        close(24000 + k, take[2 * k]);
    }
    close(24512, 0.);
    // C4 plays it at half speed, an octave down, in 2048 frames.
    for k in 0..2046 {
        let a = take[k / 2];
        let expected = if k % 2 == 0 {
            a
        } else {
            (a + take[k / 2 + 1]) / 2.
        };
        close(48000 + k, expected);
    }
    close(48000 + 2048, 0.);
    Ok(())
}

#[test]
fn routed_tracks_play_live_as_rendered_and_as_the_batch_graph() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = routed(dir.path())?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let fresh = hear(&db, &v)?;
    assert!(loud(&fresh));
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(SONG as usize)?, fresh);
    drop(s);
    // The batch graph routes the same as playback, echo, buses and sends
    // included.
    let full = dir.path().join("full.phlp");
    let sv = create(&full, &full_velocity(song.clone()))?;
    let played = hear(&full, &sv)?;
    assert!(loud(&played));
    let batch = render_batch(dir.path(), &sv, SONG as usize)?;
    for (i, (a, b)) in played.iter().zip(&batch).enumerate() {
        assert_eq!(a, b, "batch mismatch at frame {i}");
    }
    // Each target sums what is routed into it: outputs at unity, post-fader
    // sends from the fader and pre-fader sends from the stem.
    let nodes = &v["project"]["nodes"];
    let source = |id: &str| nodes[format!("score/source/{id}")]["inputs"].clone();
    let ports = |id: &str| -> Vec<String> {
        source(id)
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    };
    let mut drums = ports("drums");
    drums.sort();
    assert_eq!(drums, ["score/track/hat", "score/track/kick"]);
    let mut verb = ports("verb");
    verb.sort();
    assert_eq!(verb, ["score/pre/drums/verb", "score/send/bass/verb"]);
    assert_eq!(
        nodes["score/pre/drums/verb"]["inputs"]["input"],
        "score/stem/drums"
    );
    assert_eq!(
        nodes["score/send/bass/verb"]["inputs"]["input"],
        "score/track/bass"
    );
    let mut master = ports("backing");
    master.sort();
    assert_eq!(master.len(), 4);
    assert!(master.contains(&"score/track/group".to_owned()));
    assert!(master.contains(&"score/track/verb".to_owned()));
    assert!(master.contains(&"score/track/bass".to_owned()));
    Ok(())
}

#[test]
fn outputs_sends_and_solo_follow_each_tracks_path() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = routed(dir.path())?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let fresh = hear(&db, &v)?;
    let dir = dir.path();
    // A bus's fader scales everything routed into it: Group at half is
    // Keys and Drums at half. Drums' pre-fader send to Verb stays.
    let half_group = variant(
        dir,
        &song,
        "half-group",
        json!([{"path":["tracks","group","gain"],"value":0.45}]),
    )?;
    let half_sources = variant(
        dir,
        &song,
        "half-sources",
        json!([{"path":["tracks","keys","gain"],"value":0.4},
            {"path":["tracks","drums","gain"],"value":0.4}]),
    )?;
    assert_ne!(half_group, fresh);
    assert_eq!(half_group, half_sources);
    // A pre-fader send ignores the fader. Verb hears Drums with its fader
    // down as with it up, until the send taps after the fader.
    let token = |v: &Value| v["token"].clone();
    let verb = |v: &Value| stage(&db, &token(v), "score/track/verb", [0, SONG]);
    let before = verb(&v)?;
    assert!(loud(&before));
    let down = edit(
        &db,
        &v,
        json!([{"path":["tracks","drums","gain"],"value":0.0}]),
    )?;
    assert_eq!(verb(&down)?, before);
    let post = edit(&db, &down, json!([{"path":["tracks","drums","pre_sends"]}]))?;
    assert_ne!(verb(&post)?, before);
    // A post-fader send follows it: Bass at zero sends nothing, like Bass
    // muted.
    let silent_bass = variant(
        dir,
        &song,
        "silent-bass",
        json!([{"path":["tracks","bass","gain"],"value":0.0}]),
    )?;
    let muted_bass = variant(dir, &song, "muted-bass", mute(&["bass"]))?;
    assert_eq!(silent_bass, muted_bass);
    // Mute silences a track completely, pre-fader sends included: muted
    // Drums sounds like Kick and Hat muted.
    let muted_drums = variant(dir, &song, "muted-drums", mute(&["drums"]))?;
    let no_drums = variant(dir, &song, "no-drums", mute(&["kick", "hat"]))?;
    assert_ne!(muted_drums, fresh);
    assert_eq!(muted_drums, no_drums);
    // Solo keeps a track's path: Keys keeps Group and Master, and every
    // other track goes, as if muted.
    for (soloed, silenced) in [
        (vec!["keys"], vec!["kick", "hat", "drums", "bass", "verb"]),
        // Drums keeps what feeds it, its output chain and its send target.
        (vec!["drums"], vec!["keys", "bass"]),
        // A soloed bus keeps its sources, sends included.
        (vec!["verb"], vec!["keys", "group"]),
        (vec!["group"], vec!["bass", "verb"]),
        // Two soloed tracks keep both paths.
        (vec!["keys", "bass"], vec!["kick", "hat", "drums"]),
    ] {
        let name = soloed.join("-");
        let solo = variant(
            dir,
            &song,
            &format!("solo-{name}"),
            json!(soloed
                .iter()
                .map(|id| json!({"path":["tracks",id,"solo"],"value":true}))
                .collect::<Vec<_>>()),
        )?;
        let muted = variant(dir, &song, &format!("mute-{name}"), mute(&silenced))?;
        assert_eq!(solo, muted, "solo {name}");
        assert!(loud(&solo), "solo {name}");
    }
    Ok(())
}

#[test]
fn a_feedback_loop_is_refused_untouched() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = routed(dir.path())?;
    // Group sends back into Drums, which outputs to Group: a loop, even at
    // zero gain.
    let mut looped = song.clone();
    looped["score"]["tracks"]["group"]["sends"] = json!({"drums":0.0});
    let error = format!(
        "{:#}",
        create(&dir.path().join("loop.phlp"), &looped).unwrap_err()
    );
    assert!(error.contains("feedback loop"), "{error}");
    assert!(!dir.path().join("loop.phlp").exists());
    // An edit making one is refused and the song stays as it was.
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    assert!(edit(
        &db,
        &v,
        json!([{"path":["tracks","verb","output"],"value":"drums"}])
    )
    .is_err());
    assert_eq!(project(&db, json!({"op":"inspect"}))?["token"], v["token"]);
    // The shared editor refuses it with a plain message.
    let error = playlist::send_edits(&v["score"], "group", "drums", None, None, false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("feedback loop"), "{error}");
    Ok(())
}

#[test]
fn sends_mutes_and_solos_change_live_as_fresh_renders() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    // A stateless Verb, so each change sounds at once as a fresh render.
    let mut song = routed(dir.path())?;
    let effects = song["score"]["effects"].as_object_mut().unwrap();
    effects.remove("echo");
    effects.insert("dim".into(), gain_patch(0.7));
    song["score"]["tracks"]["verb"]["effects"] = json!(["dim"]);
    let v = create(&db, &song)?;
    let before = hear(&db, &v)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    let mut heard = s.pull(12000)?;
    let saved = || -> Result<Value> { Ok(project(&db, json!({"op":"inspect"}))?["score"].clone()) };
    let peer = |s: &mut Session, edits: Vec<Value>| -> Result<()> {
        let saved = project(&db, json!({"op":"inspect"}))?;
        let next = edit(&db, &saved, json!(edits))?;
        follow(s, &next)?;
        ensure!(
            s.prepared() && s.status()["playing"] == true,
            "playback stopped"
        );
        Ok(())
    };
    // Muting Drums silences its fader and its pre-fader send to Verb, as
    // the hat plays at frame 24000.
    commit(&mut s, "mute", mute(&["drums"]))?;
    settle(&mut s)?;
    heard.extend(s.pull(28000)?);
    // Unmuted, the kick plays at frame 48000.
    commit(
        &mut s,
        "unmute",
        json!([{"path":["tracks","drums","mute"],"value":false}]),
    )?;
    settle(&mut s)?;
    heard.extend(s.pull(30000)?);
    // A peer moves Drums' send after its fader, then turns Bass's send up
    // while Bass plays in bar 2. Both play on without a rebuild.
    let drums = playlist::send_edits(&saved()?, "drums", "verb", None, Some(false), false)?;
    peer(&mut s, drums)?;
    heard.extend(s.pull(30000)?);
    let bass = playlist::send_edits(&saved()?, "bass", "verb", Some(0.8), None, false)?;
    peer(&mut s, bass)?;
    heard.extend(s.pull(40000)?);
    // Solo Verb: it keeps what feeds it, and Keys and Group go.
    commit(
        &mut s,
        "solo",
        json!([{"path":["tracks","verb","solo"],"value":true}]),
    )?;
    settle(&mut s)?;
    heard.extend(s.pull(52000)?);
    assert!(s.prepared() && s.status()["frame"] == SONG);
    drop(s);
    assert_eq!(heard[..12000], before[..12000]);
    // After its 64-frame ramp, each change sounds as a fresh render of the
    // song saved so far, and unlike the song before it.
    let changes = project(&db, json!({"op":"changes","since":v["token"]}))?;
    let changes = changes["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 5);
    let windows = [
        12000..40000,
        40000..70000,
        70000..100000,
        100000..140000,
        140000..192000,
    ];
    let mut song = json!({"files":v["files"],"score":v["score"]});
    let mut previous = before;
    for (i, (change, window)) in changes.iter().zip(windows).enumerate() {
        song["score"] = apply_edits(&song["score"], change["edits"].as_array().unwrap())?;
        let fresh = variant(dir.path(), &song, &format!("saved{i}"), json!([]))?;
        let after = window.start + 64..window.end;
        assert_eq!(heard[after.clone()], fresh[after.clone()], "change {i}");
        assert_ne!(
            fresh[after.clone()],
            previous[after],
            "change {i} is inaudible"
        );
        previous = fresh;
    }
    Ok(())
}

/// Like FL Studio, a routing change plays on. A new output or send target
/// builds the mix again in place, with no Stop, and from there the song
/// sounds as a fresh render of the edited song, sample for sample.
#[test]
fn a_routing_change_plays_on_as_a_fresh_render() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    // A stateless Verb, so the new mix sounds at once as a fresh render.
    let mut song = routed(dir.path())?;
    let effects = song["score"]["effects"].as_object_mut().unwrap();
    effects.remove("echo");
    effects.insert("dim".into(), gain_patch(0.7));
    song["score"]["tracks"]["verb"]["effects"] = json!(["dim"]);
    let v = create(&db, &song)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    let at: u64 = 12800;
    let mut heard = s.pull(at as usize)?;
    // While Keys rings, a peer sends it straight to Master instead of
    // Group, and to Verb before its fader.
    let next = edit(
        &db,
        &v,
        json!([
            {"path":["tracks","keys","output"]},
            {"path":["tracks","keys","sends"],"value":{"verb":0.6}},
            {"path":["tracks","keys","pre_sends"],"value":["verb"]}
        ]),
    )?;
    follow(&mut s, &next)?;
    let status = s.status();
    assert_eq!(
        (&status["playing"], &status["frame"]),
        (&json!(true), &json!(at))
    );
    heard.extend(s.pull((SONG - at) as usize)?);
    let at = at as usize;
    let before = variant(dir.path(), &song, "before", json!([]))?;
    let after = hear(&db, &next)?;
    assert_eq!(heard[..at], before[..at]);
    assert_eq!(heard[at..], after[at..]);
    assert_ne!(after[at..], before[at..]);
    Ok(())
}

#[test]
fn a_muted_audio_track_or_clip_is_silent_and_follows_while_playing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut song = studio(dir.path())?;
    // An audio clip on its own audio track, and one muted.
    song["score"]["tracks"]["loop"] = track("audio", "Loop", 4);
    song["score"]["clips"] = json!({
        "loop":{"take":"Kick","track":"loop","span":[48000,52800]},
        "quiet":{"take":"Hat","track":"loop","span":[60000,62400],"mute":true}
    });
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let playing = hear(&db, &v)?;
    assert!(loud(&playing[48000..52800]));
    // A muted clip stays in the song, silent.
    let unmuted = variant(
        dir.path(),
        &song,
        "unmuted",
        json!([{"path":["clips","quiet","mute"]}]),
    )?;
    assert_ne!(unmuted, playing);
    let gone = variant(
        dir.path(),
        &song,
        "gone",
        json!([{"path":["clips","quiet"]}]),
    )?;
    assert_eq!(gone, playing);
    // Muting the track while the song plays reaches playback without
    // stopping it.
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(12000)?;
    let next = edit(&db, &v, mute(&["loop"]))?;
    follow(&mut s, &next)?;
    assert!(s.prepared() && s.status()["playing"] == true);
    let frame = s.status()["frame"].as_u64().unwrap() as usize;
    let heard = s.pull(SONG as usize - frame)?;
    let expected = hear(&db, &next)?;
    assert_eq!(heard, expected[frame..]);
    // It sounds like the song without its clips.
    let clipless = variant(
        dir.path(),
        &song,
        "clipless",
        json!([{"path":["clips","loop"]},{"path":["clips","quiet"]}]),
    )?;
    assert_eq!(expected, clipless);
    assert_ne!(playing[48000..52800], expected[48000..52800]);
    // Its clips stay in the song and keep its length.
    assert_eq!(next["frames"], SONG);
    assert_eq!(next["score"]["clips"], v["score"]["clips"]);
    Ok(())
}

#[test]
fn a_fader_turned_during_playback_is_heard_without_a_rebuild() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &studio(dir.path())?)?;
    let before = hear(&db, &v)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    let mut heard = s.pull(12000)?;
    let fader =
        |id: &str, field: &str, value: Value| json!({"path":["tracks",id,field],"value":value});
    // Keys down to half while it plays. The level ramps over 64 frames.
    commit(&mut s, "gain", json!([fader("keys", "gain", json!(0.4))]))?;
    assert!(s.prepared() && s.status()["playing"] == true);
    heard.extend(s.pull(28000)?);
    // Solo the kick: the rest of Keys and the Bass stop.
    commit(&mut s, "solo", json!([fader("kick", "solo", json!(true))]))?;
    heard.extend(s.pull(30000)?);
    // Holding the kick's pan is heard before it is saved, on the kick at
    // frame 96000.
    s.ride("hold", &[fader("kick", "pan", json!(-0.5))])?;
    heard.extend(s.pull(40000)?);
    commit(&mut s, "pan", json!([fader("kick", "pan", json!(-0.5))]))?;
    // Unsolo the kick, so the hat at frame 120000 plays, then mute the hat
    // before it plays again at frame 168000.
    commit(
        &mut s,
        "unsolo",
        json!([fader("kick", "solo", json!(false))]),
    )?;
    heard.extend(s.pull(40000)?);
    commit(&mut s, "mute", json!([fader("hat", "mute", json!(true))]))?;
    heard.extend(s.pull(42000)?);
    assert!(s.prepared() && s.status()["frame"] == SONG);
    settle(&mut s)?;
    drop(s);
    assert_eq!(heard[..12000], before[..12000]);
    let changes = project(&db, json!({"op":"changes","since":v["token"]}))?;
    let changes = changes["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 5);
    let windows = [
        12000..40000,
        40000..70000,
        70000..110000,
        110000..150000,
        150000..192000,
    ];
    let mut song = json!({"files":v["files"],"score":v["score"]});
    let mut previous = before;
    for (i, (change, window)) in changes.iter().zip(windows).enumerate() {
        song["score"] = apply_edits(&song["score"], change["edits"].as_array().unwrap())?;
        let fresh = variant(dir.path(), &song, &format!("saved{i}"), json!([]))?;
        let after = window.start + 64..window.end;
        assert_eq!(heard[after.clone()], fresh[after.clone()], "change {i}");
        assert_ne!(
            fresh[after.clone()],
            previous[after],
            "change {i} is inaudible"
        );
        previous = fresh;
    }
    Ok(())
}

#[test]
fn a_samplers_polarity_flips_while_the_song_plays() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &studio(dir.path())?)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(12000)?;
    // A peer inverts the Kick's polarity. The kick at frame 48000 plays
    // inverted, as a fresh render of the saved song, without a rebuild.
    let list = Playlist::read(&v["score"])?;
    let mut kick = list.samplers["kick"].clone();
    kick.invert_phase = true;
    let next = edit(&db, &v, json!(list.sampler_edits("kick", &kick)?))?;
    follow(&mut s, &next)?;
    assert!(s.prepared() && s.status()["playing"] == true);
    let heard = s.pull(SONG as usize - 12000)?;
    let fresh = hear(&db, &next)?;
    assert_eq!(heard[64..], fresh[12000 + 64..]);
    assert_ne!(fresh, hear_variant(dir.path(), &v)?);
    Ok(())
}

#[test]
fn a_sampler_trim_reaches_a_hit_ringing_past_the_end() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pin = wav(
        dir.path(),
        "long.wav",
        (0..12000).map(|i| 0.5 - i as f32 / 48000.),
    )?;
    // A 12000-frame sample on the last beat of a one-bar song rings 6000
    // frames past the end, where its hit's span stops.
    let song = json!({
        "files":{"long.wav":pin},
        "score":{
            "tempo":[[0,120]],
            "tracks":{"kick":track("instrument", "Kick", 0)},
            "takes":{"Long":"long.wav"},
            "playlist":{
                "samplers":{"kick":{"take":"Long","frames":12000}},
                "patterns":{"kick.1":{"name":"Kick","events":{"k":note(3600, 240, 60, 127)}}},
                "placements":{"kick.1":{"pattern":"kick.1","tick":0,"track":"kick"}}
            }
        }
    });
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    assert_eq!(v["frames"], BAR);
    let end = 104000;
    let before = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        end,
        Registry::default(),
    )?;
    assert!(loud(&before[99000..102000]));
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0,"frame":91000}))?;
    s.pull(1000)?;
    // A peer trims the sample while it rings. The ring-out after the end
    // follows at once, without a rebuild.
    let list = Playlist::read(&v["score"])?;
    let mut kick = list.samplers["kick"].clone();
    kick.length = Some(9000);
    let next = edit(&db, &v, json!(list.sampler_edits("kick", &kick)?))?;
    follow(&mut s, &next)?;
    assert!(s.prepared() && s.status()["playing"] == true);
    let heard = s.pull((end - 92000) as usize)?;
    let fresh = render(
        &db,
        next["token"].as_str().unwrap(),
        0,
        end,
        Registry::default(),
    )?;
    assert_eq!(heard, fresh[92000..]);
    assert!(!loud(&fresh[99000..102000]));
    Ok(())
}

/// A fresh render of the saved song `v` from a workspace of its own.
fn hear_variant(dir: &Path, v: &Value) -> Result<Vec<[f32; 2]>> {
    variant(
        dir,
        &json!({"files":v["files"],"score":v["score"]}),
        "original",
        json!([]),
    )
}

#[test]
fn linked_copies_share_notes_and_independent_copies_do_not() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = studio(dir.path())?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let fresh = hear(&db, &v)?;
    let list = Playlist::read(&v["score"])?;
    assert!(list.linked("kick.2") && !list.linked("hat.2"));
    // A new kick in bar 1 plays in bar 2 too, on its linked copy.
    let k3 = serde_json::from_value(note(960, 240, 60, 127))?;
    let kicks = list.note_edits(
        "kick.1",
        &std::collections::BTreeMap::from([("k3".into(), k3)]),
        &[],
    )?;
    let linked = hear(&db, &edit(&db, &v, json!(kicks))?)?;
    let frames = 24000..28800;
    assert_ne!(linked[frames.clone()], fresh[frames.clone()]);
    let bar2 = 96000 + 24000..96000 + 28800;
    assert_ne!(linked[bar2.clone()], fresh[bar2.clone()]);
    // A hat taken out of bar 1 stays in bar 2, on its independent copy.
    let v = project(&db, json!({"op":"inspect"}))?;
    let list = Playlist::read(&v["score"])?;
    let hats = list.note_edits("hat.1", &Default::default(), &["h1".into()])?;
    let independent = hear(&db, &edit(&db, &v, json!(hats))?)?;
    let hat1 = 24000..26400;
    let hat2 = 96000 + 24000..96000 + 26400;
    assert_ne!(independent[hat1.clone()], linked[hat1]);
    assert_eq!(independent[hat2.clone()], linked[hat2]);
    Ok(())
}

#[test]
fn undoing_unlink_waits_for_later_edits_to_the_shared_notes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &studio(dir.path())?)?;
    let revert = |v: &Value, target: &Value| -> Result<Value> {
        let proposal = project(
            &db,
            json!({"op":"preview_revert","expected":v["token"],"target":target}),
        )?;
        project(
            &db,
            json!({"op":"revert","expected":v["token"],"actor":"agent","target":target,
                "checked":proposal["digest"]}),
        )
    };
    // Kick's copy in bar 2 gets notes of its own.
    let list = Playlist::read(&v["score"])?;
    let (own, edits) = list.unlink_clip_edits("kick.2", None)?;
    assert_eq!(own, "kick.2");
    let unlinked = edit(&db, &v, json!(edits))?;
    assert!(!Playlist::read(&unlinked["score"])?.linked("kick.1"));
    // Then bar 1's kick changes. Linking bar 2 to it again would bring it
    // notes it never played, so that Unlink waits.
    let list = Playlist::read(&unlinked["score"])?;
    let k3 = serde_json::from_value(note(960, 240, 60, 127))?;
    let noted = edit(
        &db,
        &unlinked,
        json!(list.note_edits(
            "kick.1",
            &std::collections::BTreeMap::from([("k3".into(), k3)]),
            &[]
        )?),
    )?;
    let error = format!("{:#}", revert(&noted, &unlinked["token"]).unwrap_err());
    assert!(
        error.contains("linking this clip to those notes again"),
        "{error}"
    );
    // With the note edit undone first, Unlink undoes and the copy is
    // linked again, as the song was.
    let back = revert(&noted, &noted["token"])?;
    let relinked = revert(&back, &unlinked["token"])?;
    assert_eq!(relinked["score"], v["score"]);
    assert!(Playlist::read(&relinked["score"])?.linked("kick.2"));
    // Deleting a linked copy keeps the notes; undoing it brings the copy
    // back linked.
    let list = Playlist::read(&relinked["score"])?;
    let deleted = edit(&db, &relinked, json!(list.delete_clip_edits("kick.2")?))?;
    assert!(Playlist::read(&deleted["score"])?
        .patterns
        .contains_key("kick.1"));
    let undone = project(
        &db,
        json!({"op":"undo","expected":deleted["token"],"actor":"agent",
            "checked":relinked["digest"]}),
    )?;
    assert_eq!(undone["score"], v["score"]);
    Ok(())
}

#[test]
fn cut_groups_choke_across_tracks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let open: Vec<f32> = (0..9000).map(|i| 0.4 * (i as f32 * 0.37).sin()).collect();
    let pin = wav(dir.path(), "open.wav", open)?;
    let kick = wav(
        dir.path(),
        "kick.wav",
        (0..2000).map(|i| 0.5 - i as f32 / 4000.),
    )?;
    // The open hat rings 9000 frames. A kick 3000 frames in cuts it.
    let song = |cut: bool, length: Option<u64>| {
        let mut hat = json!({"take":"Open","frames":9000});
        if let Some(n) = length {
            hat["length"] = json!(n);
        }
        let mut score = json!({
            "tempo":[[0,120]],
            "tracks":{"hat":track("instrument", "Hat", 0),"kick":track("instrument", "Kick", 1)},
            "takes":{"Open":"open.wav","Kick":"kick.wav"},
            "playlist":{
                "samplers":{"hat":hat,"kick":{"take":"Kick","frames":2000}},
                "patterns":{
                    "hat.1":{"name":"Hat","events":{"o":note(0, 240, 60, 127)}},
                    "kick.1":{"name":"Kick","events":{"k":note(120, 240, 60, 127)}}
                },
                "placements":{
                    "hat.1":{"pattern":"hat.1","tick":0,"track":"hat"},
                    "kick.1":{"pattern":"kick.1","tick":0,"track":"kick"}
                }
            }
        });
        if cut {
            score["tracks"]["kick"]["cut_self"] = json!(2);
            score["tracks"]["hat"]["cut_by"] = json!(2);
        }
        json!({"files":{"open.wav":pin,"kick.wav":kick},"score":score})
    };
    let db = dir.path().join("cut.phlp");
    let v = create(&db, &song(true, None))?;
    let cut = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        20000,
        Registry::default(),
    )?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(20000)?, cut);
    drop(s);
    assert_eq!(render_batch(dir.path(), &v, 20000)?, cut);
    // The cut hat sounds like one trimmed to the kick's start.
    let trimmed = dir.path().join("trimmed.phlp");
    let t = create(&trimmed, &song(false, Some(3000)))?;
    assert_eq!(
        render(
            &trimmed,
            t["token"].as_str().unwrap(),
            0,
            20000,
            Registry::default()
        )?,
        cut
    );
    // Without the groups the hat rings on under the kick.
    let open = dir.path().join("open.phlp");
    let o = create(&open, &song(false, None))?;
    let ringing = render(
        &open,
        o["token"].as_str().unwrap(),
        0,
        20000,
        Registry::default(),
    )?;
    assert_ne!(ringing[3000..9000], cut[3000..9000]);
    Ok(())
}

/// The Keys, Kick and Bass Samplers, Keys on the Glass take, with the Kick
/// into the Drums bus and the others into Master, and no effects. All
/// three play in the first beat of each of five bars.
fn trio(dir: &Path) -> Result<Value> {
    let kick = wav(
        dir,
        "kick.wav",
        (0..4800).map(|i| 0.8 * (1. - i as f32 / 4800.) * if i % 40 < 20 { 1. } else { -1. }),
    )?;
    let (glass, bass) = tones(dir)?;
    let mut placements = serde_json::Map::new();
    let mut patterns = serde_json::Map::new();
    for bar in 0..5u64 {
        for (id, events) in [
            (
                "kick",
                json!({"k1":note(0, 240, 60, 127),"k2":note(1920, 240, 72, 100)}),
            ),
            (
                "keys",
                json!({"c":note(0, 1920, 60, 100),"e":note(0, 1920, 64, 90)}),
            ),
            ("bass", json!({"b":note(0, 960, 36, 110)})),
        ] {
            let clip = format!("{id}.{}", bar + 1);
            patterns.insert(clip.clone(), json!({"name":id,"events":events}));
            placements.insert(
                clip.clone(),
                json!({"pattern":clip,"tick":bar * 3840,"track":id}),
            );
        }
    }
    Ok(json!({
        "files":{"kick.wav":kick,"glass.wav":glass,"bass.wav":bass},
        "score":{
            "tempo":[[0,120]],
            "tracks":{
                "keys":{"kind":"instrument","name":"Keys","position":0,"gain":0.8,"pan":-0.25},
                "kick":{"kind":"instrument","name":"Kick","position":1,"gain":1.1,"output":"drums"},
                "drums":{"kind":"bus","name":"Drums","position":2,"gain":0.9,"pan":0.5},
                "bass":{"kind":"instrument","name":"Bass","position":3,"gain":0.6,"pan":0.1},
                "backing":{"gain":0.75}
            },
            "takes":{"Kick":"kick.wav","Glass":"glass.wav","Bass":"bass.wav"},
            "playlist":{
                "samplers":{
                    "keys":{"take":"Glass","frames":48000},
                    "kick":{"take":"Kick","frames":4800},
                    "bass":{"take":"Bass","frames":12000}
                },
                "patterns":patterns,
                "placements":placements,
                "markers":{"Opening":0}
            }
        }
    }))
}

/// The loudest sample on each side.
fn loudest(audio: &[[f32; 2]]) -> [f32; 2] {
    audio
        .iter()
        .fold([0.; 2], |p, x| [p[0].max(x[0].abs()), p[1].max(x[1].abs())])
}

/// What the meters should read over `span`: the peak of each track after
/// its fader in a fresh render, with everything feeding it. Master is the mix.
fn rendered(db: &Path, token: &Value, span: [u64; 2], tracks: &[&str]) -> Result<Levels> {
    let peak =
        |target: String| -> Result<[f32; 2]> { Ok(loudest(&stage(db, token, &target, span)?)) };
    let mut levels = Levels::default();
    levels
        .tracks
        .insert("backing".into(), peak("score/mix".into())?);
    for id in tracks {
        levels
            .tracks
            .insert(id.to_string(), peak(format!("score/track/{id}"))?);
    }
    Ok(levels)
}

/// Every track reading silence.
fn silent(tracks: &[&str]) -> Levels {
    Levels {
        tracks: tracks.iter().map(|id| (id.to_string(), [0.; 2])).collect(),
    }
}

#[test]
fn the_meters_read_each_track_as_a_fresh_render() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &trio(dir.path())?)?;
    assert_eq!(v["frames"], 5 * BAR);
    let all = ["backing", "bass", "drums", "keys", "kick"];
    let tracks = ["bass", "drums", "keys", "kick"];
    let quiet = silent(&all);
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    assert_eq!(s.levels(), quiet);
    s.prepare(128, Output::Manual, Registry::default())?;
    assert_eq!(s.levels(), quiet);
    s.command(json!({"op":"play","epoch":0}))?;
    // The first beat of each bar, where all three play.
    let beat = |bar: u64| [bar * BAR, bar * BAR + BEAT];
    s.pull(BEAT as usize)?;
    let first = s.levels();
    assert_eq!(first, rendered(&db, &v["token"], beat(0), &tracks)?);
    for peak in first.tracks.values() {
        assert!(peak[0] > 0. && peak[1] > 0., "{first:?}");
    }
    // Reading starts the meters over. A change made while the song plays
    // reads as a fresh render of the saved song in the next bar.
    assert_eq!(s.levels(), quiet);
    let mut bar = 0;
    let mut change = |s: &mut Session, gesture: &str, edits: Value| -> Result<Levels> {
        commit(s, gesture, edits)?;
        settle(s)?;
        bar += 1;
        let frame = s.status()["frame"].as_u64().unwrap();
        s.pull((bar * BAR - frame) as usize)?;
        s.levels();
        s.pull(BEAT as usize)?;
        let heard = s.levels();
        let token = s.status()["token"].clone();
        let fresh = rendered(&db, &token, beat(bar), &tracks)?;
        assert_eq!(heard, fresh, "{gesture}");
        Ok(heard)
    };
    // A muted track reads silence.
    let muted = change(&mut s, "mute", mute(&["keys"]))?;
    assert_eq!(muted.tracks["keys"], [0.; 2]);
    assert_eq!(muted.tracks["kick"], first.tracks["kick"]);
    // A soloed Kick keeps Drums and Master and silences the others.
    let solo = change(
        &mut s,
        "solo",
        json!([{"path":["tracks","kick","solo"],"value":true}]),
    )?;
    assert_eq!(solo.tracks["bass"], [0.; 2]);
    assert_eq!(solo.tracks["drums"], first.tracks["drums"]);
    // Half the Bass's gain halves its meter.
    let softer = change(
        &mut s,
        "gain",
        json!([{"path":["tracks","kick","solo"],"value":false},
            {"path":["tracks","bass","gain"],"value":0.3}]),
    )?;
    assert_eq!(softer.tracks["bass"], first.tracks["bass"].map(|x| x / 2.));
    // Master's fader moves Master's meter alone.
    let master = change(
        &mut s,
        "fader",
        json!([{"path":["tracks","backing","gain"],"value":0.5}]),
    )?;
    assert_eq!(master.tracks["drums"], softer.tracks["drums"]);
    assert!(master.tracks["backing"][0] < softer.tracks["backing"][0]);
    // Stopped, every meter reads silence at once, even before the next block.
    s.pull(4800)?;
    s.command(json!({"op":"stop"}))?;
    assert_eq!(s.levels(), quiet);
    s.pull(128)?;
    assert_eq!(s.levels(), quiet);
    Ok(())
}

#[test]
fn meters_follow_tracks_as_they_come_and_go() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &trio(dir.path())?)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(4800)?;
    assert!(s.levels().tracks["bass"][0] > 0.);
    // A peer deletes the Bass and adds a bus. That needs new buses. Like FL
    // Studio, the song plays on through the new mix, and the meters follow
    // its tracks at once.
    let list = Playlist::read(&v["score"])?;
    let mut edits = list.delete_track_edits(&v["score"], "bass")?;
    let gone = apply_edits(&v["score"], &edits)?;
    let (_, add) = Playlist::read(&gone)?.add_track_edits(
        &gone,
        Some("verb"),
        "Verb",
        playlist::NewTrack::Bus,
        None,
        None,
    )?;
    edits.extend(add);
    let next = edit(&db, &v, json!(edits))?;
    let start = std::time::Instant::now();
    while s.status()["token"] != next["token"] {
        ensure!(start.elapsed().as_secs() < 10, "missing peer edit");
        s.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(s.prepared());
    assert_eq!(s.status()["playing"], true);
    let keys = silent(&["backing", "drums", "keys", "kick", "verb"]);
    assert_eq!(s.levels(), keys);
    // Played on through the second kick, the new bus reads silence and the
    // rest as rendered.
    s.pull(2 * BEAT as usize)?;
    let heard = s.levels();
    assert_eq!(
        heard,
        rendered(
            &db,
            &next["token"],
            [4800, 4800 + 2 * BEAT],
            &["drums", "keys", "kick", "verb"]
        )?
    );
    assert_eq!(heard.tracks["verb"], [0.; 2]);
    assert!(heard.tracks["kick"][0] > 0.);
    // Soloing Kick and looping a song range meters Kick's path: Kick, Drums, Master.
    s.command(json!({"op":"stop"}))?;
    s.release();
    assert_eq!(s.levels(), keys);
    let soloed = edit(
        &db,
        &next,
        json!([{"path":["tracks","kick","solo"],"value":true}]),
    )?;
    follow(&mut s, &soloed)?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":s.status()["epoch"],"visits":[[0,4800]],"repeat":true}))?;
    s.pull(4800)?;
    let looped = s.levels();
    assert_eq!(
        looped.tracks.keys().collect::<Vec<_>>(),
        ["backing", "drums", "keys", "kick", "verb"]
    );
    assert_eq!(looped.tracks["keys"], [0.; 2]);
    let first = rendered(
        &db,
        &soloed["token"],
        [0, 4800],
        &["drums", "keys", "kick", "verb"],
    )?;
    assert_eq!(looped, first);
    assert!(looped.tracks["kick"][0] > 0. && looped.tracks["drums"][0] > 0.);
    Ok(())
}

#[test]
fn session_reads_the_meters() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &trio(dir.path())?)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    assert_eq!(s.status()["token"], v["token"]);
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(4800)?;
    let heard = s.levels();
    assert!(heard.tracks["kick"][0] > 0.);
    s.command(json!({"op":"stop"}))?;
    assert_eq!(
        s.levels(),
        silent(&["backing", "bass", "drums", "keys", "kick"])
    );
    let help = project(&db, json!({"op":"describe"}))?;
    assert!(help["commands"]["session"]["levels"].is_object());
    Ok(())
}

#[test]
fn songs_with_an_earlier_playlist_are_refused_untouched() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("old.phlp");
    // FL Studio's Channel rack with mixer inserts.
    let error = create(
        &db,
        &json!({"score":{"tracks":{"1":{"instruments":["piano"]}},
            "instruments":{"piano":{"op":"native","source":"piano.rs"}},
            "playlist":{"channels":{"piano":{"name":"Piano","position":0,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
                "patterns":{"riff":{"name":"Riff","events":{
                    "a":{"channel":"piano","tick":0,"duration":240,"pitch":60,"velocity":90}}}},
                "placements":{"one":{"pattern":"riff","tick":0,"track":1}},"samplers":{},"markers":{}}}}),
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").contains(
            "This song comes from an earlier Playlist. Open it in an earlier build or start a new one."
        ),
        "{error:#}"
    );
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn mixer_dsp_mix_and_sends_match_between_live_render_and_batch() -> Result<()> {
    use philoop_music::mixer::{EqBand, Routes};
    let dir = tempfile::tempdir()?;
    let tone: Vec<[f32; 2]> = (0..4096)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let l = 0.4 * (t * std::f32::consts::TAU * 220.0).sin()
                + 0.2 * (t * std::f32::consts::TAU * 4400.0).sin();
            let r = -0.25 * (t * std::f32::consts::TAU * 330.0).sin();
            [l, r]
        })
        .collect();
    let pin = stereo_wav(dir.path(), "tone.wav", &tone)?;
    let mut eq = EqBand::defaults();
    eq[0].db = 6.0;
    eq[1].db = -4.5;
    eq[2].db = 5.0;
    let song = json!({
        "files": {"tone.wav": pin},
        "score": {
            "tempo": [[0, 120]],
            "tracks": {
                "tone": {
                    "kind": "instrument", "name": "Tone", "position": 0, "gain": 0.75,
                    "effects": ["half"],
                    "eq": eq,
                    "stereo_sep": -0.6,
                    "swap_stereo": true,
                    "invert_phase": true,
                    "delay_samples": 13,
                    "sends": {"aux": 0.5, "side": 0.0, "pre": 0.3},
                    "pre_sends": ["pre"]
                },
                "aux": {"kind": "bus", "name": "Aux", "position": 1, "stereo_sep": 1.0, "gain": 0.4},
                "side": {"kind": "bus", "name": "Side", "position": 2},
                "pre": {"kind": "bus", "name": "Pre", "position": 3, "output": "aux", "pan": -0.7},
                "backing": {"gain": 0.9}
            },
            "effects": {
                "half": {"op": "patch", "graph": {"nodes": {
                    "l": {"op": "input", "channel": 0},
                    "r": {"op": "input", "channel": 1},
                    "g": {"op": "control", "value": 0.2},
                    "a": {"op": "mul", "a": "l", "b": "g"},
                    "b": {"op": "mul", "a": "r", "b": "g"}
                }, "outputs": ["a", "b"]}}
            },
            "takes": {"Tone": "tone.wav"},
            "playlist": {
                "fx": {"half": {"slot": 4, "mix": 0.5}},
                "samplers": {"tone": {"take": "Tone", "frames": 4096}},
                "patterns": {"tone.1": {"name": "Tone", "events": {"a": note(0, 240, 60, 127)}}},
                "placements": {"tone.1": {"pattern": "tone.1", "tick": 0, "track": "tone"}}
            }
        }
    });
    let routes = Routes::read(&song["score"]);
    assert!(routes.would_loop("aux", "pre"));
    assert!(routes.would_loop("side", "tone"));
    assert!(!routes.would_loop("side", "aux"));
    let db = dir.path().join("dsp.phlp");
    let v = create(&db, &song)?;
    let n = 4096usize;
    let fresh = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        n as u64,
        Registry::default(),
    )?;
    assert!(loud(&fresh));
    // Delay of 13 samples leaves the first 13 samples silent.
    assert!(fresh[..13].iter().flatten().all(|&x| x == 0.0));
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op": "play", "epoch": 0}))?;
    let live = s.pull(n)?;
    assert_eq!(live, fresh);
    let batch = render_batch(dir.path(), &v, n)?;
    for (i, (a, b)) in fresh.iter().zip(&batch).enumerate() {
        assert_eq!(a, b, "batch mismatch at frame {i}");
    }
    // Live rides on stereo_sep, eq, send gains and FX mix succeed.
    s.ride(
        "hold",
        &[
            json!({"path": ["tracks", "tone", "stereo_sep"], "value": 0.25}),
            json!({"path": ["tracks", "tone", "eq", "0", "db"], "value": 3.0}),
            json!({"path": ["tracks", "tone", "sends", "aux"], "value": 0.8}),
            json!({"path": ["tracks", "tone", "sends", "pre"], "value": 0.1}),
            json!({"path": ["playlist", "fx", "half", "mix"], "value": 0.2}),
        ],
    )?;
    s.ride("cancel", &[])?;
    // A track that doesn't exist can't be ridden.
    assert!(s
        .ride(
            "hold",
            &[json!({"path": ["tracks", "42", "gain"], "value": 0.5})]
        )
        .is_err());
    drop(s);
    // Turning fx_enabled off bypasses all effects on the track identically.
    let mut bypass_song = song.clone();
    bypass_song["score"]["tracks"]["tone"]["fx_enabled"] = json!(false);
    let db2 = dir.path().join("byp.phlp");
    let v2 = create(&db2, &bypass_song)?;
    let f2 = render(
        &db2,
        v2["token"].as_str().unwrap(),
        0,
        n as u64,
        Registry::default(),
    )?;
    let b2 = render_batch(dir.path(), &v2, n)?;
    assert_ne!(f2, fresh);
    assert_eq!(f2, b2);
    // Riding a bypassed slot's wet/dry mix changes nothing heard.
    let mut s = Session::open_native(&db2, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op": "play", "epoch": 0}))?;
    let mut live = s.pull(1024)?;
    s.ride(
        "hold",
        &[json!({"path": ["playlist", "fx", "half", "mix"], "value": 0.2})],
    )?;
    live.extend(s.pull(n - 1024)?);
    assert_eq!(live, f2);
    s.ride("cancel", &[])?;
    drop(s);
    // The triangular pan law keeps a centred fader at unity too.
    let mut tri = song.clone();
    tri["score"]["playlist"]["pan_law"] = json!("triangular");
    let v3 = create(&dir.path().join("tri.phlp"), &tri)?;
    let g_node = &v3["project"]["nodes"]["score/track/tone"]["graph"]["nodes"];
    assert_eq!(g_node["gain_left"]["value"].as_f64(), Some(0.75));
    Ok(())
}

#[test]
fn trim_slice_mute_swing_and_a_reversed_sampler() -> Result<()> {
    use philoop_music::playlist::swing_tick;
    let dir = tempfile::tempdir()?;
    // 50% swing delays odd 16ths by +80 ticks (exact 2:1 triplet shuffle).
    assert_eq!(swing_tick(0, 0.5, 1.0), 0);
    assert_eq!(swing_tick(240, 0.5, 1.0), 320);
    assert_eq!(swing_tick(240, 0.5, 0.5), 280);
    assert_eq!(swing_tick(480, 0.5, 1.0), 480);
    let frames: Vec<[f32; 2]> = (0..1000)
        .map(|i| [(i + 1) as f32 / 1000.0, -0.5 * (i + 1) as f32 / 1000.0])
        .collect();
    let pin = stereo_wav(dir.path(), "s.wav", &frames)?;
    let mut muted = note(240, 240, 60, 127);
    muted["mute"] = json!(true);
    let song = json!({
        "files": {"s.wav": pin},
        "score": {
            "tempo": [[0, 120]],
            "tracks": {"s": {"kind":"instrument","name":"S","position":0,"cut_self":1,"cut_by":1}},
            "takes": {"S": "s.wav"},
            "playlist": {
                "pan_law": "triangular",
                "swing": 0.5,
                "samplers": {"s": {
                    "take": "S",
                    "frames": 1000,
                    "start": 100,
                    "length": 400,
                    "reverse": true,
                    "normalize": true,
                    "normalize_gain": 2.0,
                    "swap_stereo": true,
                    "invert_phase": true
                }},
                "patterns": {"s.1": {"name": "P", "events": {
                    "a": note(0, 240, 60, 127),
                    "b": note(4, 240, 60, 127),
                    "m": muted
                }}},
                "placements": {"s.1": {"pattern": "s.1", "tick": 0, "track": "s", "length": 960}}
            }
        }
    });
    let db = dir.path().join("rev.phlp");
    let v = create(&db, &song)?;
    let fresh = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        2000,
        Registry::default(),
    )?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op": "play", "epoch": 0}))?;
    assert_eq!(s.pull(2000)?, fresh);
    drop(s);
    assert_eq!(render_batch(dir.path(), &v, 2000)?, fresh);
    // Frame 0 reads source index 499 (reversed), swapped L/R, normalized *2, inverted *-1.
    let src = frames[499];
    assert!((fresh[0][0] - (-src[1] * 2.0)).abs() < 1e-6);
    assert!((fresh[0][1] - (-src[0] * 2.0)).abs() < 1e-6);
    // Cut-itself choked note `a` at note `b`'s frame (4 ticks at 120 BPM = 100 frames),
    // so after 100 + 400 = 500 frames output is silent (not still playing note `a`).
    assert!(fresh[500..600].iter().flatten().all(|&x| x == 0.0));
    // Slice, mute and merge.
    let list = Playlist::read(&song["score"])?;
    let (right, edits) = list.slice_clip_edits("s.1", 3840, 480, None)?;
    let sliced = apply_edits(&song["score"], &edits)?;
    let l2 = Playlist::read(&sliced)?;
    assert_eq!(l2.placements["s.1"].length, Some(480));
    assert_eq!(l2.placements[&right].tick, 480);
    assert_eq!(l2.placements[&right].offset, 480);
    let muted = apply_edits(&sliced, &l2.mute_clip_edits(&right, true)?)?;
    assert!(Playlist::read(&muted)?.placements[&right].mute);
    let (merged, edits) = l2.merge_clips_edits(&["s.1".into(), right], 3840, None)?;
    let joined = Playlist::read(&apply_edits(&sliced, &edits)?)?;
    assert!(joined.patterns.contains_key(&merged) && joined.placements.contains_key(&merged));
    Ok(())
}

#[test]
fn adding_or_swapping_a_send_on_an_already_routed_target_rebuilds_live_playback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let song = routed(dir.path())?;
    let v = create(&db, &song)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op": "play", "epoch": 0}))?;
    s.pull(4800)?;
    // Case 1: Kick already outputs to Drums. Adding a send from Kick to Drums
    // adds a new tap bus, so playback builds its mix again in place instead
    // of silently dropping the send, and plays on.
    let add_send = playlist::send_edits(&v["score"], "kick", "drums", Some(0.5), None, false)?;
    let v2 = edit(&db, &v, json!(add_send))?;
    let start = std::time::Instant::now();
    while s.status()["token"] != v2["token"] {
        ensure!(start.elapsed().as_secs() < 10, "missing peer edit");
        s.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        s.prepared() && s.status()["playing"] == true,
        "adding a send to a track's own output bus must rebuild playback in place"
    );
    // Played from the start, the rebuilt mix matches the fresh render
    // (including the extra send).
    s.command(json!({"op": "play", "epoch": s.status()["epoch"]}))?;
    assert_eq!(s.pull(SONG as usize)?, hear(&db, &v2)?);
    // Case 2: Keys outputs to Group and sends to Verb. Swapping them so Keys
    // outputs to Verb and sends to Group keeps Routes::read identical, yet
    // requires a tap bus for Group, so playback rebuilds in place.
    let mut song2 = song.clone();
    song2["score"]["tracks"]["keys"]["sends"] = json!({"verb": 0.5});
    // Keys outputs to Group and sends to Verb; swap to output Verb, send Group.
    let db2 = dir.path().join("swap.phlp");
    let sv = create(&db2, &song2)?;
    let mut s2 = Session::open_native(&db2, "musician", Stop::default())?;
    s2.prepare(128, Output::Manual, Registry::default())?;
    s2.command(json!({"op": "play", "epoch": 0}))?;
    s2.pull(4800)?;
    let swapped = edit(
        &db2,
        &sv,
        json!([
            {"path": ["tracks", "keys", "output"], "value": "verb"},
            {"path": ["tracks", "keys", "sends"], "value": {"group": 0.5}}
        ]),
    )?;
    let start = std::time::Instant::now();
    while s2.status()["token"] != swapped["token"] {
        ensure!(start.elapsed().as_secs() < 10, "missing peer swap");
        s2.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        s2.prepared() && s2.status()["playing"] == true,
        "swapping output and send targets must rebuild playback in place"
    );
    s2.command(json!({"op": "play", "epoch": s2.status()["epoch"]}))?;
    assert_eq!(s2.pull(SONG as usize)?, hear(&db2, &swapped)?);
    Ok(())
}

#[test]
fn master_stereo_separation_updates_live_when_backing_row_is_created_or_removed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let frames: Vec<[f32; 2]> = (0..24000)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            [
                0.4 * (t * std::f32::consts::TAU * 220.0).sin(),
                -0.25 * (t * std::f32::consts::TAU * 330.0).sin(),
            ]
        })
        .collect();
    let pin = stereo_wav(dir.path(), "stereo.wav", &frames)?;
    // No tracks.backing row initially (as in a new song).
    let song = json!({
        "files": {"stereo.wav": pin},
        "score": {
            "tempo": [[0, 120]],
            "tracks": {"lead": track("instrument", "Lead", 0)},
            "takes": {"Stereo": "stereo.wav"},
            "playlist": {
                "samplers": {"lead": {"take": "Stereo", "frames": 24000}},
                "patterns": {"lead.1": {"name": "Lead", "events": {"a": note(0, 960, 60, 127)}}},
                "placements": {"lead.1": {"pattern": "lead.1", "tick": 0, "track": "lead"}}
            }
        }
    });
    let db = dir.path().join("master-sep.phlp");
    let v = create(&db, &song)?;
    let stereo_ref = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        24000,
        Registry::default(),
    )?;
    assert!(stereo_ref.iter().any(|[l, r]| (l - r).abs() > 0.1));

    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op": "play", "epoch": 0}))?;
    s.pull(2000)?;
    // Live-commit Master stereo_sep = 1.0 (merged/mono), creating tracks.backing.
    commit(
        &mut s,
        "mono-master",
        json!([{"path": ["tracks", "backing", "stereo_sep"], "value": 1.0}]),
    )?;
    settle(&mut s)?;
    let mono_live = s.pull(4000)?;
    let mono_token = s.status()["token"].as_str().unwrap().to_owned();
    let mono_ref = render(&db, &mono_token, 0, 24000, Registry::default())?;
    assert!(
        mono_ref[2064..6000]
            .iter()
            .all(|[l, r]| (l - r).abs() < 1e-6),
        "fresh render of mono Master must have L == R"
    );
    assert_eq!(
        mono_live[64..],
        mono_ref[2064..6000],
        "live Master stereo_sep must match fresh render after creating tracks.backing"
    );
    // Now live-undo removing tracks.backing; Master must return to stereo.
    s.command(json!({"op": "undo", "version": s.status()["version"], "gesture": "undo-mono"}))?;
    settle(&mut s)?;
    let restored_live = s.pull(4000)?;
    assert_eq!(
        restored_live[64..],
        stereo_ref[6064..10000],
        "live undo removing tracks.backing must restore stereo Master"
    );
    Ok(())
}

#[test]
fn rendering_score_track_backing_matches_score_mix_and_batch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (name, song) in [
        ("unrouted", full_velocity(studio(dir.path())?)),
        ("routed", full_velocity(routed(dir.path())?)),
    ] {
        let db = dir.path().join(format!("{name}.phlp"));
        let v = create(&db, &song)?;
        let mix = stage(&db, &v["token"], "score/mix", [0, 4800])?;
        let track_backing = stage(&db, &v["token"], "score/track/backing", [0, 4800])?;
        assert!(loud(&mix), "{name} mix should be audible");
        assert_eq!(
            track_backing, mix,
            "{name}: native score/track/backing must match score/mix"
        );
    }
    Ok(())
}

#[test]
fn prepare_mix_and_mix_sync_follow_playlist_pan_law() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut song = studio(dir.path())?;
    // Remove Master's effect so prepare_mix is allowed, and pan Keys to +0.5.
    song["score"]["tracks"]["backing"] = json!({"gain": 1.0});
    song["score"]["tracks"]["keys"]["gain"] = json!(1.0);
    song["score"]["tracks"]["keys"]["pan"] = json!(0.5);
    let db = dir.path().join("bank-pan.phlp");
    let v = create(&db, &song)?;
    let out = dir.path().join("bank.wav");
    let bank = project(
        &db,
        json!({"op": "prepare_mix", "expected": v["token"], "out": out, "start": 0, "stop": 1024}),
    )?;
    // Find Keys' left gain node in the bank mix graph.
    let keys_idx = bank["controls"]
        .as_object()
        .unwrap()
        .keys()
        .position(|k| k == "keys")
        .unwrap();
    let left_gain = bank["graph"]["nodes"][format!("g{}", 2 * keys_idx)]["value"]
        .as_f64()
        .unwrap();
    let expected_circular = philoop_music::mixer::PanLaw::Circular.balance(0.5)[0];
    assert!(
        (left_gain - expected_circular).abs() < 1e-6,
        "prepare_mix used {left_gain}, expected Circular pan law {expected_circular}"
    );
    let synced = project(
        &db,
        json!({"op": "mix_sync", "expected": v["token"], "bank": bank}),
    )?;
    let synced_gain = synced["graph"]["nodes"][format!("g{}", 2 * keys_idx)]["value"]
        .as_f64()
        .unwrap();
    assert!(
        (synced_gain - expected_circular).abs() < 1e-6,
        "mix_sync used {synced_gain}, expected Circular pan law {expected_circular}"
    );
    Ok(())
}

#[test]
fn mono_clips_on_stereo_tracks_play_dual_mono_in_live_render_and_batch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mono_samples: Vec<f32> = (0..4800).map(|i| 0.4 - i as f32 / 24000.0).collect();
    let stereo_frames: Vec<[f32; 2]> = (0..4800)
        .map(|i| [0.5 - i as f32 / 24000.0, -0.2 + i as f32 / 48000.0])
        .collect();
    let mono_pin = wav(dir.path(), "mono.wav", mono_samples.iter().copied())?;
    let stereo_pin = stereo_wav(dir.path(), "stereo.wav", &stereo_frames)?;
    let stereo_gain = |g: f64| {
        json!({
            "op": "patch",
            "graph": {
                "nodes": {
                    "l": {"op": "input", "channel": 0},
                    "r": {"op": "input", "channel": 1},
                    "Gain": {"op": "control", "value": g},
                    "gain_left": {"op": "mul", "a": "l", "b": "Gain"},
                    "gain_right": {"op": "mul", "a": "r", "b": "Gain"}
                },
                "outputs": ["gain_left", "gain_right"]
            }
        })
    };
    let check_all = |db: &Path, v: &Value, n: usize| -> Result<Vec<[f32; 2]>> {
        let fresh = render(
            db,
            v["token"].as_str().unwrap(),
            0,
            n as u64,
            Registry::default(),
        )?;
        let mut s = Session::open_native(db, "musician", Stop::default())?;
        s.prepare(128, Output::Manual, Registry::default())?;
        s.command(json!({"op": "play", "epoch": 0}))?;
        let live = s.pull(n)?;
        drop(s);
        let batch = render_batch(dir.path(), v, n)?;
        assert_eq!(live, fresh, "live must match fresh render");
        assert_eq!(batch, fresh, "batch must match fresh render");
        Ok(fresh)
    };
    let undo = |db: &Path, current: &Value, target: &Value| -> Result<Value> {
        let proposal = project(
            db,
            json!({
                "op": "preview_revert",
                "expected": current["token"],
                "target": target["token"]
            }),
        )?;
        project(
            db,
            json!({
                "op": "revert",
                "expected": current["token"],
                "target": target["token"],
                "actor": "agent",
                "checked": proposal["digest"]
            }),
        )
    };

    // Baseline check: mono-only audio track with pan stays sample-identical to dual-mono * pan.
    let db_mono = dir.path().join("mono_only.phlp");
    let v_mono = create(
        &db_mono,
        &json!({
            "files": {"mono.wav": mono_pin},
            "score": {
                "tempo": [[0, 120]],
                "tracks": {"vox": {"kind": "audio", "name": "Vox", "position": 0, "pan": 0.5}},
                "takes": {"Mono": "mono.wav"},
                "clips": {"c1": {"take": "Mono", "span": [0, 4800], "track": "vox"}},
                "playlist": {"samplers": {}, "patterns": {}, "placements": {}, "markers": {}}
            }
        }),
    )?;
    let mono_out = check_all(&db_mono, &v_mono, 4800)?;
    let [p_l, p_r] = philoop_music::mixer::PanLaw::Circular.balance(0.5);
    for (i, (&m, &out)) in mono_samples.iter().zip(&mono_out).enumerate() {
        assert!((out[0] - (m as f64 * p_l) as f32).abs() <= 1e-6, "L {i}");
        assert!((out[1] - (m as f64 * p_r) as f32).abs() <= 1e-6, "R {i}");
    }

    // Case 1 & 2: Empty audio track with stereo built-in gain effect (0.5) and pan -0.5 ->
    // add mono clip -> dual mono centered then panned; add stereo clip alongside it -> both
    // sum cleanly; undo each step cleanly.
    let db = dir.path().join("dual_mono.phlp");
    let v0 = create(
        &db,
        &json!({
            "files": {"mono.wav": mono_pin, "stereo.wav": stereo_pin},
            "score": {
                "tempo": [[0, 120]],
                "tracks": {
                    "vox": {"kind": "audio", "name": "Vox", "position": 0, "pan": -0.5, "effects": ["fx"]},
                    "samp": {"kind": "instrument", "name": "Samp", "position": 1, "pan": 0.5, "effects": ["sfx"]}
                },
                "takes": {"Mono": "mono.wav", "Stereo": "stereo.wav"},
                "effects": {"fx": stereo_gain(0.5), "sfx": stereo_gain(0.5)},
                "playlist": {
                    "samplers": {"samp": {}},
                    "patterns": {"samp.1": {"name": "S", "events": {
                        "n1": {"tick": 0, "duration": 240, "pitch": 60, "velocity": 127}
                    }}},
                    "placements": {"samp.1": {"pattern": "samp.1", "tick": 0, "track": "samp"}},
                    "markers": {}
                }
            }
        }),
    )?;
    let v1 = edit(
        &db,
        &v0,
        json!([{"path": ["clips", "m1"], "value": {"take": "Mono", "span": [0, 4800], "track": "vox"}}]),
    )?;
    let out1 = check_all(&db, &v1, 4800)?;
    let [vl, vr] = philoop_music::mixer::PanLaw::Circular.balance(-0.5);
    assert!((out1[0][0] - (mono_samples[0] as f64 * 0.5 * vl) as f32).abs() <= 1e-6);
    assert!((out1[0][1] - (mono_samples[0] as f64 * 0.5 * vr) as f32).abs() <= 1e-6);

    // Add stereo clip onto the same track holding the mono clip + stereo effect.
    let v2 = edit(
        &db,
        &v1,
        json!([{"path": ["clips", "s1"], "value": {"take": "Stereo", "span": [0, 4800], "track": "vox"}}]),
    )?;
    let out2 = check_all(&db, &v2, 4800)?;
    let exp_l = ((mono_samples[0] + stereo_frames[0][0]) as f64 * 0.5 * vl) as f32;
    let exp_r = ((mono_samples[0] + stereo_frames[0][1]) as f64 * 0.5 * vr) as f32;
    assert!((out2[0][0] - exp_l).abs() <= 1e-5);
    assert!((out2[0][1] - exp_r).abs() <= 1e-5);
    // Undo stereo clip -> returns to mono-only output; undo mono clip -> silence.
    let u1 = undo(&db, &v2, &v2)?;
    assert_eq!(check_all(&db, &u1, 4800)?, out1);
    let u0 = undo(&db, &u1, &v1)?;
    assert!(check_all(&db, &u0, 4800)?
        .iter()
        .flatten()
        .all(|&x| x == 0.0));

    // Case 3: Audio track holding a stereo clip + stereo effect, then add mono clip, then undo.
    let vs1 = edit(
        &db,
        &u0,
        json!([{"path": ["clips", "s1"], "value": {"take": "Stereo", "span": [0, 4800], "track": "vox"}}]),
    )?;
    let out_s1 = check_all(&db, &vs1, 4800)?;
    let vs2 = edit(
        &db,
        &vs1,
        json!([{"path": ["clips", "m1"], "value": {"take": "Mono", "span": [0, 4800], "track": "vox"}}]),
    )?;
    assert_eq!(check_all(&db, &vs2, 4800)?, out2);
    let us1 = undo(&db, &vs2, &vs2)?;
    assert_eq!(check_all(&db, &us1, 4800)?, out_s1);
    let u_clean = undo(&db, &us1, &vs1)?;

    // Case 4: Mono sample loaded into Sampler track with stereo effect, then undo.
    let vsamp = edit(
        &db,
        &u_clean,
        json!([{"path": ["playlist", "samplers", "samp"], "value": {"take": "Mono", "frames": 4800}}]),
    )?;
    let out_samp = check_all(&db, &vsamp, 4800)?;
    assert!((out_samp[0][0] - (mono_samples[0] as f64 * 0.5 * p_l) as f32).abs() <= 1e-6);
    assert!((out_samp[0][1] - (mono_samples[0] as f64 * 0.5 * p_r) as f32).abs() <= 1e-6);
    let u_samp = undo(&db, &vsamp, &vsamp)?;
    assert!(check_all(&db, &u_samp, 4800)?
        .iter()
        .flatten()
        .all(|&x| x == 0.0));
    Ok(())
}

/// Master is always there. A field edit on a song without Master's row
/// makes the row, for every field Master holds, as for its fader, and Undo
/// takes the row away again.
#[test]
fn every_master_field_writes_on_a_new_song_and_undo_takes_the_row_away() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tone = wav(dir.path(), "tone.wav", vec![0.25; 4800])?;
    let song = json!({
        "files":{"tone.wav":tone},
        "score":{
            "tempo":[[0,120]],
            "tracks":{"lead":track("audio", "Lead", 0)},
            "effects":{"half":gain_patch(0.5)},
            "takes":{"Tone":"tone.wav"},
            "clips":{"a":{"take":"Tone","track":"lead","span":[0,4800]}},
            "playlist":{"patterns":{},"placements":{}}
        }
    });
    let mut eq = philoop_music::mixer::EqBand::defaults();
    eq[0].db = 6.0;
    for (field, value) in [
        ("effects", json!(["half"])),
        ("fx_enabled", json!(false)),
        ("eq", json!(eq)),
        ("delay_samples", json!(13)),
        ("swap_stereo", json!(true)),
        ("invert_phase", json!(true)),
        ("stereo_sep", json!(0.5)),
        ("gain", json!(0.5)),
        ("pan", json!(0.25)),
        ("mute", json!(true)),
        ("color", json!("#336699")),
    ] {
        let db = dir.path().join(format!("{field}.phlp"));
        let v = create(&db, &song)?;
        assert!(v["score"]["tracks"].get("backing").is_none(), "{field}");
        let dry = hear(&db, &v)?;
        let next = edit(
            &db,
            &v,
            json!([{"path":["tracks","backing",field],"value":value}]),
        )?;
        let mut row = json!({});
        row[field] = value.clone();
        assert_eq!(next["score"]["tracks"]["backing"], row, "{field}");
        if field == "effects" {
            // The effect acts on the whole mix.
            assert!(loud(&dry));
            let wet = hear(&db, &next)?;
            for (a, b) in wet.iter().zip(&dry) {
                assert_eq!(*a, b.map(|x| x * 0.5));
            }
        }
        let undone = project(
            &db,
            json!({"op":"undo","expected":next["token"],"actor":"agent","checked":v["digest"]}),
        )?;
        assert_eq!(undone["score"], v["score"], "{field}");
    }
    Ok(())
}

/// A PACT effect whose gain is the tempo over 240 BPM.
const TEMPO_GAIN: &str = r#"
plugin "Tempo Gain" {
    id: "org.philoop.test.tempo-gain",
    kind: effect,
}

fn process(l: f32, r: f32) -> (f32, f32) {
    let g = tempo / 240.0;
    (l * g, r * g)
}
"#;

/// A PACT instrument whose notes hold the tempo over 1000 BPM.
const TEMPO_TONE: &str = r#"
plugin "Tempo Tone" {
    id: "org.philoop.test.tempo-tone",
    kind: instrument,
    voices: 2,
}

voice {
    fn render(note: Note) -> (f32, f32) {
        let y = note.gate * tempo / 1000.0;
        (y, y)
    }
}
"#;

/// A PACT bundle compiled from `source` under Plugins/ in `dir`, with its
/// path and pin.
fn pact(dir: &Path, name: &str, source: &str) -> Result<(String, String)> {
    let out = philoop_engine::pact::lang::compile(source).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    std::fs::create_dir_all(dir.join("Plugins"))?;
    let file = format!("Plugins/{name}.pact");
    let path = dir.join(&file);
    std::fs::write(&path, serde_json::to_vec(&out.bundle)?)?;
    let pin = philoop_engine::batch::sha(&path)?;
    Ok((file, pin))
}

/// PACT plugins hear the song's tempo where they play. At 80 BPM, 150 BPM
/// from beat 1 and 100 BPM from beat 3, an effect and an instrument that
/// sound their tempo change on the very frame the tempo does, inside a
/// clip and inside a note, live as rendered and as the batch graph, and a
/// clicked note hears the tempo where it sits.
#[test]
fn pact_plugins_follow_the_songs_tempo_map() -> Result<()> {
    use philoop_music::playlist::Note;
    let dir = tempfile::tempdir()?;
    let (gain, gain_pin) = pact(dir.path(), "tempo-gain", TEMPO_GAIN)?;
    let (tone, tone_pin) = pact(dir.path(), "tempo-tone", TEMPO_TONE)?;
    let mut files = json!({"level.wav":wav(dir.path(), "level.wav", vec![0.25; 55200])?});
    files[gain.as_str()] = json!(gain_pin);
    files[tone.as_str()] = json!(tone_pin);
    // A beat lasts 36000 frames at 80 BPM, 19200 at 150 and 28800 at 100,
    // so the changes land between blocks, at frames 36000 and 74400.
    let beat = |b: f64| -> usize {
        let frames = if b <= 1. {
            b * 36000.
        } else if b <= 3. {
            36000. + (b - 1.) * 19200.
        } else {
            74400. + (b - 3.) * 28800.
        };
        frames as usize
    };
    let song = json!({
        "files":files,
        "score":{
            "tempo":[[0,80],[1,150],[3,100]],
            "tracks":{
                "lead":{"kind":"audio","name":"Lead","position":0,"effects":["tempo"]},
                "keys":track("instrument", "Keys", 1)
            },
            "effects":{"tempo":{"op":"pact","files":{"bundle":gain}}},
            "instruments":{"keys":{"op":"pact","files":{"bundle":tone}}},
            "takes":{"Level":"level.wav"},
            // The level through the tempo gain over beats 0 to 2, then a
            // note held from beat 2.5 to 3.5.
            "clips":{"a":{"take":"Level","track":"lead","span":[{"beat":0},{"beat":2}]}},
            "playlist":{
                "patterns":{"keys.1":{"name":"Keys","events":{"x":note(2400, 960, 60, 100)}}},
                "placements":{"keys.1":{"pattern":"keys.1","tick":0,"track":"keys"}}
            }
        }
    });
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let frames = v["frames"].as_u64().unwrap();
    assert_eq!(frames as usize, beat(4.));
    let fresh = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        frames,
        Registry::default(),
    )?;
    let faded = |bpm: f32| [0.25 * (bpm / 240.); 2];
    let held = |bpm: f32| [bpm / 1000.; 2];
    assert_eq!(fresh[beat(0.5)], faded(80.));
    assert_eq!(fresh[beat(1.) - 1], faded(80.));
    assert_eq!(fresh[beat(1.)], faded(150.));
    assert_eq!(fresh[beat(1.5)], faded(150.));
    assert_eq!(fresh[beat(2.75)], held(150.));
    assert_eq!(fresh[beat(3.) - 1], held(150.));
    assert_eq!(fresh[beat(3.)], held(100.));
    assert_eq!(fresh[beat(3.25)], held(100.));
    // Played live, the song is the render, and the batch graph is too.
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(frames as usize)?, fresh);
    drop(s);
    assert_eq!(render_batch(dir.path(), &v, frames as usize)?, fresh);
    // A clicked note hears the tempo change in it, as it plays in the song.
    let mut s = Session::open_native(&db, "editor", Stop::default())?;
    s.prepare_audition(128, Output::Manual)?;
    let x = Note {
        tick: 2400,
        duration: 960,
        pitch: 60,
        velocity: 100,
        ..Default::default()
    };
    assert!(s.audition_note(0, "keys", &x, &Registry::default())?);
    let played = &fresh[beat(2.5)..beat(3.5)];
    let heard = s.pull(played.len())?;
    for (i, (a, b)) in heard.iter().zip(played).enumerate() {
        let error = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
        assert!(error <= 2e-6, "frame {i}: {a:?} expected {b:?}");
    }
    Ok(())
}

/// A Playlist song with one audio track playing these PACT effects, no
/// clips, and an `End` marker at this beat to set its length.
fn plugin_song(dir: &Path, plugins: &[(&str, &str)], end_beat: u64, extra: Value) -> Result<Value> {
    let mut files = json!({});
    let mut effects = json!({});
    for (name, source) in plugins {
        let (bundle, pin) = pact(dir, name, source)?;
        files[bundle.as_str()] = json!(pin);
        effects[*name] = json!({"op":"pact","files":{"bundle":bundle}});
    }
    let names: Vec<&str> = plugins.iter().map(|(name, _)| *name).collect();
    let mut score = json!({
        "tempo":[[0,120]],
        "tracks":{"lead":{"kind":"audio","name":"Lead","position":0,"effects":names}},
        "effects":effects,
        "playlist":{"patterns":{},"placements":{},"markers":{"End":end_beat * 960}}
    });
    for (key, value) in extra.as_object().unwrap() {
        score[key] = value.clone();
    }
    Ok(json!({"files":files,"score":score}))
}

/// Read a float WAV back as stereo frames.
fn read_wav(path: &Path) -> Result<Vec<[f32; 2]>> {
    let samples = hound::WavReader::open(path)?
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    Ok(samples.as_chunks::<2>().0.to_vec())
}

/// Bars, meter and beats as a PACT effect hears them.
const BAR_METER: &str = r#"
plugin "Bar Meter" {
    id: "org.philoop.test.bar-meter",
    kind: effect,
}

fn process(l: f32, r: f32) -> (f32, f32) {
    (bar * 0.01 + time_sig_num * 0.001 + bar_start * 0.0001, beat_phase(1.0))
}
"#;

/// A PACT effect hears the bar, the bar's start and the meter of every
/// frame, and its beat, from the song's tempo map and meter: in 3/4 at
/// 120 BPM, then 60 BPM from beat 4 inside the second bar. Live playback,
/// a fresh render and the batch graph agree sample for sample.
#[test]
fn a_pact_plugin_hears_the_bar_meter_and_beat_of_every_frame() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = plugin_song(
        dir.path(),
        &[("bars", BAR_METER)],
        9,
        json!({"tempo":[[0,120],[4,60]],"meter":[3,4]}),
    )?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    // Beats 0 to 4 last 24000 frames each, later ones 48000. Bars of three
    // beats start on beats 0, 3, 6 and 9.
    let frames = 96000 + 5 * 48000;
    assert_eq!(v["frames"], frames);
    let beat = |f: u64| {
        if f < 96000 {
            f as f64 / 24000.
        } else {
            4. + (f - 96000) as f64 / 48000.
        }
    };
    let fresh = hear_range(&db, &v, frames)?;
    for f in [30000u64, 80000, 96000, 150000, 250000, 335999] {
        let b = beat(f);
        let bar = (b / 3.).floor() as f32;
        let left = bar * 0.01 + 3.0 * 0.001 + (bar * 3.) * 0.0001;
        let x = fresh[f as usize];
        assert_eq!(x[0], left, "frame {f}");
        assert!(
            (x[1] - (b - b.floor()) as f32).abs() < 1e-5,
            "frame {f}: {x:?}"
        );
    }
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(frames as usize)?, fresh);
    drop(s);
    assert_eq!(render_batch(dir.path(), &v, frames as usize)?, fresh);
    Ok(())
}

/// A new meter reaches a PACT plugin in playback that is already loaded,
/// as when the desktop's Project settings change it, and then while the
/// song plays. Each time it hears the bars a fresh render does.
#[test]
fn a_new_meter_reaches_a_pact_plugin_in_loaded_playback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = plugin_song(dir.path(), &[("bars", BAR_METER)], 12, json!({}))?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    // At 120 BPM a beat is 24000 frames. In 3/4 the second bar starts at
    // 72000, where 4/4 is still in its first.
    let waltz = edit(&db, &v, json!([{"path":["meter"],"value":[3,4]}]))?;
    follow(&mut s, &waltz)?;
    s.command(json!({"op":"play","epoch":s.status()["epoch"]}))?;
    let at = 120_000;
    let end = (at + 48_000) as u64;
    let in_waltz = hear_range(&db, &waltz, end)?;
    assert_eq!(s.pull(at)?[..], in_waltz[..at]);
    // While it plays: 6/8, whose bars last three quarter notes too but
    // count six eighths.
    let jig = edit(&db, &waltz, json!([{"path":["meter"],"value":[6,8]}]))?;
    follow(&mut s, &jig)?;
    let in_jig = hear_range(&db, &jig, end)?;
    assert_eq!(s.pull(48_000)?[..], in_jig[at..]);
    assert_ne!(in_jig[at..], in_waltz[at..]);
    Ok(())
}

/// A fresh render of the whole of a song `frames` long.
fn hear_range(db: &Path, v: &Value, frames: u64) -> Result<Vec<[f32; 2]>> {
    render(
        db,
        v["token"].as_str().unwrap(),
        0,
        frames,
        Registry::default(),
    )
}

/// The loop as a PACT effect hears it.
const LOOP_METER: &str = r#"
plugin "Loop Meter" {
    id: "org.philoop.test.loop-meter",
    kind: effect,
}

fn process(l: f32, r: f32) -> (f32, f32) {
    (looping * 0.5, (loop_end - loop_start) * 0.01)
}
"#;

/// A PACT effect hears the loop Repeat plays: the range it repeats, or the
/// song from its start to its end without one, and no loop with Repeat off.
/// Turning Repeat on while the song plays reaches it at once.
#[test]
fn a_pact_plugin_hears_the_loop_repeat_plays() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = plugin_song(dir.path(), &[("loops", LOOP_METER)], 8, json!({}))?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    assert_eq!(v["frames"], SONG);
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    // Repeat over beats 2 to 6.
    let epoch = s.status()["epoch"].clone();
    s.command(json!({"op":"play","epoch":epoch,"visits":[[2 * BEAT, 6 * BEAT]],"repeat":true}))?;
    assert_eq!(s.pull(128)?, vec![[0.5, 0.04]; 128]);
    // Repeat over the whole song, eight beats.
    s.command(json!({"op":"play","epoch":epoch,"repeat":true}))?;
    assert_eq!(s.pull(128)?, vec![[0.5, 0.08]; 128]);
    // No Repeat, no loop.
    s.command(json!({"op":"play","epoch":epoch,"repeat":false}))?;
    assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
    // Repeat turned on while it plays.
    s.command(json!({"op":"repeat","epoch":epoch,"repeat":true}))?;
    assert_eq!(s.pull(128)?, vec![[0.5, 0.08]; 128]);
    Ok(())
}

/// Realtime or offline, and the transport, as a PACT effect hears them.
const RENDER_MODE: &str = r#"
plugin "Render Mode" {
    id: "org.philoop.test.render-mode",
    kind: effect,
}

fn process(l: f32, r: f32) -> (f32, f32) {
    (offline * 0.25 + 0.125, playing * 0.5)
}
"#;

/// An export renders offline, and a PACT effect knows it. Playback, a fresh
/// render used to check it and the batch graph play in real time. Every one
/// of them plays the song.
#[test]
fn an_export_renders_offline_and_playback_in_real_time() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = plugin_song(dir.path(), &[("mode", RENDER_MODE)], 4, json!({}))?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let wav = dir.path().join("export.wav");
    project(
        &db,
        json!({"op":"export","expected":v["token"],"out":wav,"tail":"cut"}),
    )?;
    let exported = read_wav(&wav)?;
    assert_eq!(exported.len() as u64, BAR);
    assert!(exported.iter().all(|x| *x == [0.375, 0.5]));
    let realtime = vec![[0.125, 0.5]; BAR as usize];
    assert_eq!(hear_range(&db, &v, BAR)?, realtime);
    assert_eq!(render_batch(dir.path(), &v, BAR as usize)?, realtime);
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(BAR as usize)?, realtime);
    Ok(())
}

/// The track as a PACT effect hears it. `track_changed` counts the times
/// the host told it.
const TRACK_METER: &str = r#"
plugin "Track Meter" {
    id: "org.philoop.test.track-meter",
    kind: effect,
}

state {
    let told: f32 = 0.0;
}

fn track_changed() {
    told = told + 1.0;
}

fn process(l: f32, r: f32) -> (f32, f32) {
    let kind = on_audio * 0.0625 + on_instrument * 0.03125 + on_bus * 0.25 + on_return * 0.5 + on_master * 0.125;
    (track_red + told * 0.001, kind + has_track_color * 0.002 + track_channels * 0.0001)
}
"#;

/// A PACT effect hears the name, colour and kind of its track when it opens:
/// an audio track, a bus fed by an output, a bus fed only by sends (a
/// return) and Master. Rendered, the batch graph agrees.
#[test]
fn a_pact_plugin_hears_its_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (bundle, pin) = pact(dir.path(), "track-meter", TRACK_METER)?;
    let mut files = json!({});
    files[bundle.as_str()] = json!(pin);
    let fx = |id: &str| json!([id]);
    let mut effects = json!({});
    for id in ["lead.fx", "group.fx", "verb.fx", "master.fx"] {
        effects[id] = json!({"op":"pact","files":{"bundle":bundle}});
    }
    let song = json!({"files":files,"score":{
        "tempo":[[0,120]],
        "tracks":{
            "lead":{"kind":"audio","name":"Lead","position":0,"color":"#336699",
                "output":"group","sends":{"verb":0.5},"effects":fx("lead.fx")},
            "group":{"kind":"bus","name":"Group","position":1,"color":"#FF8000","effects":fx("group.fx")},
            "verb":{"kind":"bus","name":"Verb","position":2,"effects":fx("verb.fx")},
            "backing":{"effects":fx("master.fx")}
        },
        "effects":effects,
        "playlist":{"patterns":{},"placements":{},"markers":{"End":3840}}
    }});
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let token = v["token"].clone();
    let first = |target: &str| -> Result<[f32; 2]> { Ok(stage(&db, &token, target, [0, 128])?[0]) };
    // Each was told once, on open, and holds its track's red and kind. Every
    // track is stereo. Master has no colour.
    let told = 0.001;
    let colour = 0.002;
    let stereo = 2.0 * 0.0001;
    assert_eq!(
        first("score/track/lead")?,
        [0.2 + told, 0.0625 + colour + stereo]
    );
    assert_eq!(
        first("score/track/group")?,
        [1.0 + told, 0.25 + colour + stereo]
    );
    assert_eq!(first("score/track/verb")?, [told, 0.5 + stereo]);
    assert_eq!(first("score/mix")?, [told, 0.125 + stereo]);
    assert_eq!(
        render_batch(dir.path(), &v, BAR as usize)?,
        hear_range(&db, &v, BAR)?
    );
    Ok(())
}

/// A rename or a new colour reaches a PACT effect that is already playing,
/// without rebuilding playback: it hears the new colour, and
/// `track_changed` runs each time.
#[test]
fn a_track_rename_or_colour_reaches_a_playing_plugin() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut song = plugin_song(dir.path(), &[("track", TRACK_METER)], 8, json!({}))?;
    song["score"]["tracks"]["lead"]["color"] = json!("#336699");
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    let kind = 0.0625 + 0.002 + 2.0 * 0.0001;
    assert_eq!(s.pull(128)?[0], [0.2 + 0.001, kind]);
    // A new colour, then a new name, while it plays.
    let red = edit(
        &db,
        &v,
        json!([{"path":["tracks","lead","color"],"value":"#FF0000"}]),
    )?;
    follow(&mut s, &red)?;
    assert!(s.prepared() && s.status()["playing"] == true);
    assert_eq!(s.pull(128)?[0], [1.0 + 0.002, kind]);
    let named = edit(
        &db,
        &red,
        json!([{"path":["tracks","lead","name"],"value":"Melody"}]),
    )?;
    follow(&mut s, &named)?;
    assert_eq!(s.pull(128)?[0], [1.0 + 0.003, kind]);
    Ok(())
}

#[test]
fn steps_on_instruments_and_effects_reach_every_render_path() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("steps.phlp");
    let param = "param gain: pct = 0.5 (0.0..1.0)\n";
    let (tone, pin) = pact(
        dir.path(),
        "tone",
        &TEMPO_TONE
            .replace("voice {", &format!("{param}voice {{"))
            .replace("tempo / 1000.0", "gain"),
    )?;
    let (fx, fxpin) = pact(
        dir.path(),
        "g",
        &TEMPO_GAIN
            .replace("fn process", &format!("{param}fn process"))
            .replace("tempo / 240.0", "gain"),
    )?;
    let song = json!({"files":{tone.clone():pin,fx.clone():fxpin},"score":{
        "tempo":[[0,120]],"tracks":{"keys":{"kind":"instrument","position":0,"name":"keys","effects":["amp"]}},
        "instruments":{"keys":{"op":"pact","files":{"bundle":tone},"automation":{"gain":{"mode":"step","points":[[0,0.25],[129,0.75]]}}}},
        "effects":{"amp":{"op":"pact","files":{"bundle":fx},"automation":{"gain":{"mode":"step","points":[[23,0.5],[256,0.25]]}}}},
        "playlist":{"patterns":{"part":{"name":"Part","events":{"x":note(0,960,69,100)}}},"placements":{"part":{"pattern":"part","tick":0,"track":"keys"}}}
    }});
    let v = create(&db, &song)?;
    let token = v["token"].as_str().unwrap();
    let fresh = render(&db, token, 0, 512, Registry::default())?;
    let batch = render_batch(dir.path(), &v, 512)?;
    for i in 0..512 {
        let expected = if i < 129 {
            0.125
        } else if i < 256 {
            0.375
        } else {
            0.1875
        };
        assert_eq!(batch[i], [expected; 2], "batch {i}");
        assert_eq!(fresh[i], batch[i], "render {i}");
    }
    assert_eq!(
        render(&db, token, 160, 380, Registry::default())?,
        fresh[160..380]
    );
    for block in [32, 128] {
        let mut s = Session::open_native(&db, "musician", Stop::default())?;
        s.prepare(block, Output::Manual, Registry::default())?;
        s.command(json!({"op":"play","epoch":0,"repeat":true,"visits":[[90,420]]}))?;
        assert_eq!(s.pull(660)?, fresh[90..420].repeat(2));
        for frame in [300, 115, 200] {
            s.command(json!({"op":"seek","frame":frame,"epoch":0,"jump":true}))?;
            assert_eq!(s.pull(100)?, fresh[frame..frame + 100]);
        }
    }
    Ok(())
}

#[test]
fn arranged_native_insert_has_the_song_clock() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut song = plugin_song(
        dir.path(),
        &[],
        6,
        json!({"tempo":[[0,150],[1,90]],"meter":[3,4]}),
    )?;
    song["score"]["tracks"]["lead"]["effects"] = json!(["clock"]);
    let file = dir.path().join("clock.clap");
    let cc = ["gcc", "clang"].into_iter().find(|cc| {
        philoop_engine::helper(cc)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    if let Some(cc) = cc {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/gain.clap.c");
        let mut build = philoop_engine::helper(cc);
        if !cfg!(windows) {
            build.arg("-fPIC");
        }
        assert!(build
            .current_dir(dir.path())
            .args(["-std=c11", "-shared", "-DTEST_SONG_CLOCK"])
            .arg(fixture)
            .arg("-o")
            .arg(&file)
            .status()?
            .success());
    } else {
        eprintln!("skipping CLAP transport capture without gcc or clang, checking graph");
        std::fs::write(&file, b"clock fixture (graph only)")?;
    }
    song["score"]["effects"]["clock"] =
        json!({"op":"plugin","binary_sha256":philoop_engine::batch::sha(&file)?,"path":file});
    let v = create(&dir.path().join("clock.phlp"), &song)?;
    let node = v["project"]["nodes"]
        .as_object()
        .unwrap()
        .values()
        .find(|n| n["op"] == "plugin")
        .unwrap();
    assert_eq!(node["meter"], json!([3, 4]));
    assert_eq!(node["tempo"], json!([[0, 150., 0.], [19200, 90., 1.]]));
    if cc.is_some() {
        let target = v["project"]["nodes"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, n)| n["op"] == "plugin")
            .unwrap()
            .0;
        let mut graph = v["project"].clone();
        graph["format"] = json!("philoop.graph/1");
        let (manifest, _) = philoop_engine::batch::local::run(
            &json!({"action":"render","project":graph,"root":dir.path(),"store":dir.path().join("store"),"targets":[target]}),
            |_| anyhow::bail!("unexpected processor"),
        )?;
        let signal = philoop_engine::batch::local::audio(
            Path::new(manifest["manifest"].as_str().unwrap()),
            target,
            [0, 20000],
        )?;
        for i in [0, 511, 512, 19199, 19200, 19201, 19999] {
            assert_eq!(
                signal.row(0)[i],
                if i < 19200 { 150. / 256. } else { 90. / 256. }
            );
            assert_eq!(signal.row(1)[i], 0.75);
        }
    }
    Ok(())
}
