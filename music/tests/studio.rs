//! FL Studio's Channel rack, Playlist and Mixer: what plays live sounds
//! exactly as a fresh render. Synthetic WAVs only; no device or compiler.
use anyhow::{ensure, Result};
use philoop_music::{
    apply_edits, playlist::Playlist, project, render, Levels, Output, Registry, Session, Stop,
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

fn channel(name: &str, position: u64, volume: f64, pan: f64) -> Value {
    json!({"name":name,"position":position,"volume":volume,"pan":pan,"mute":false,"solo":false})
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

/// The Glass Sampler on insert 1 and the Kick Sampler on insert 2. The Hat
/// and Bass Samplers play straight into Master, whose effect halves the
/// whole mix. Pocket plays twice on Playlist track 1, Glass once on track 2.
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
    Ok(json!({
        "files":{"kick.wav":kick,"hat.wav":hat,"glass.wav":glass,"bass.wav":bass},
        "score":{
            "tempo":[[0,120]],
            "tracks":{
                "1":{"name":"Glass","gain":0.8,"pan":-0.25},
                "2":{"name":"Drums","gain":0.9},
                "backing":{"gain":0.75,"effects":["half"]}
            },
            "effects":{"half":{"op":"patch","graph":{"nodes":{
                "l":{"op":"input","channel":0},"r":{"op":"input","channel":1},
                "g":{"op":"control","value":0.5},
                "a":{"op":"mul","a":"l","b":"g"},"b":{"op":"mul","a":"r","b":"g"}
            },"outputs":["a","b"]}}},
            "takes":{"Kick":"kick.wav","Hat":"hat.wav","Glass":"glass.wav","Bass":"bass.wav"},
            "playlist":{
                "channels":{
                    "kick":channel("Kick", 0, 1.1, 0.),
                    "hat":channel("Hat", 1, 0.7, 0.4),
                    "glass":channel("Glass", 2, 0.9, 0.3),
                    "bass":channel("Bass", 3, 0.6, -0.5)
                },
                "samplers":{
                    "kick":{"track":"2","take":"Kick","frames":4800},
                    "hat":{"track":"backing","take":"Hat","frames":2400},
                    "glass":{"track":"1","take":"Glass","frames":48000},
                    "bass":{"track":"backing","take":"Bass","frames":12000}
                },
                "patterns":{
                    // The kick on C5 and C6, the hat on C4 and C5.
                    "pocket":{"name":"Pocket","events":{
                        "k1":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":127},
                        "k2":{"channel":"kick","tick":1920,"duration":240,"pitch":72,"velocity":100},
                        "h1":{"channel":"hat","tick":960,"duration":240,"pitch":48,"velocity":90},
                        "h2":{"channel":"hat","tick":2880,"duration":240,"pitch":60,"velocity":90,"pan":-30}}},
                    "glass":{"name":"Glass","events":{
                        "c":{"channel":"glass","tick":0,"duration":1920,"pitch":60,"velocity":100},
                        "e":{"channel":"glass","tick":0,"duration":1920,"pitch":64,"velocity":90},
                        "b":{"channel":"bass","tick":0,"duration":960,"pitch":36,"velocity":110}}}
                },
                "placements":{
                    "p1":{"pattern":"pocket","tick":0,"track":1},
                    "p2":{"pattern":"pocket","tick":3840,"track":1},
                    "g1":{"pattern":"glass","tick":0,"track":2}
                },
                "markers":{"Opening":0}
            }
        }
    }))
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

#[test]
fn channels_inserts_and_master_play_live_as_rendered() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = studio(dir.path())?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    assert_eq!(v["frames"], SONG);
    let fresh = hear(&db, &v)?;
    assert!(loud(&fresh));
    // Played live, the song is the render, sample for sample.
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(SONG as usize)?, fresh);
    drop(s);
    let dir = dir.path();
    // Master wraps the inserts: its effect and fader act on the whole mix.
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
    // A muted channel sounds like one with no notes.
    let muted = variant(
        dir,
        &song,
        "muted",
        json!([{"path":["playlist","channels","hat","mute"],"value":true}]),
    )?;
    let hatless = variant(
        dir,
        &song,
        "hatless",
        json!([{"path":["playlist","patterns","pocket","events","h1"]},
            {"path":["playlist","patterns","pocket","events","h2"]}]),
    )?;
    assert_ne!(muted, fresh);
    assert_eq!(muted, hatless);
    // A soloed channel silences the others, like FL's channel light.
    let solo = variant(
        dir,
        &song,
        "solo",
        json!([{"path":["playlist","channels","kick","solo"],"value":true}]),
    )?;
    let alone = variant(
        dir,
        &song,
        "alone",
        json!(["hat", "glass", "bass"]
            .iter()
            .map(|c| json!({"path":["playlist","channels",c,"mute"],"value":true}))
            .collect::<Vec<_>>()),
    )?;
    assert_eq!(solo, alone);
    // A soloed insert silences the other inserts but never Master, which
    // still plays the Hat and Bass sent straight to it.
    let drums = variant(
        dir,
        &song,
        "drums",
        json!([{"path":["tracks","2","solo"],"value":true}]),
    )?;
    let glassless = variant(
        dir,
        &song,
        "glassless",
        json!([{"path":["tracks","1","mute"],"value":true}]),
    )?;
    assert_eq!(drums, glassless);
    let master = variant(
        dir,
        &song,
        "master",
        json!([{"path":["tracks","1","mute"],"value":true},
            {"path":["tracks","2","mute"],"value":true}]),
    )?;
    assert!(loud(&master));
    Ok(())
}

#[test]
fn the_graph_mirrors_the_channel_stage_and_master() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    // Glass is an instrument that plays notes here, a caller's native
    // processor. Building the graph runs no processor.
    let mut song = studio(dir.path())?;
    let source = dir.path().join("glass.rs");
    std::fs::write(&source, "caller-supplied test instrument")?;
    song["files"]["glass.rs"] = json!(philoop_engine::batch::sha(&source)?);
    let score = &mut song["score"];
    score["playlist"]["samplers"]
        .as_object_mut()
        .unwrap()
        .remove("glass");
    score["instruments"] = json!({"glass":{"op":"native","source":"glass.rs"}});
    score["tracks"]["1"]["instruments"] = json!(["glass"]);
    let v = create(&db, &song)?;
    let nodes = &v["project"]["nodes"];
    // Each channel sums its sound in stereo, then applies volume and pan.
    let glass = &nodes["score/channel/glass"];
    assert_eq!(glass["inputs"]["input"], "score/voices/glass");
    assert_eq!(
        nodes["score/voices/glass"]["inputs"]["instrument"],
        "score/instrument/glass"
    );
    let gain = |node: &Value, side: &str| {
        node["graph"]["nodes"][format!("gain_{side}")]["value"]
            .as_f64()
            .unwrap()
    };
    let [cl, cr] = philoop_music::mixer::PanLaw::Circular.channel(0.3);
    assert_eq!(gain(glass, "left"), 0.9 * cl);
    assert_eq!(gain(glass, "right"), 0.9 * cr);
    // A Sampler's notes sum on its channel.
    let kick = nodes["score/voices/kick"]["inputs"].as_object().unwrap();
    assert!(kick.contains_key("score/clip/@pattern/p1/k1"));
    assert!(kick.contains_key("score/clip/@pattern/p2/k2"));
    assert_eq!(
        nodes["score/clip/@pattern/p1/k2"]["params"]["speed"].as_f64(),
        Some(2.)
    );
    // The inserts each take their channels, and Master sums them with its
    // own channels before its effect and fader.
    let source = |id: &str| nodes[format!("score/source/{id}")]["inputs"].clone();
    assert_eq!(
        source("1"),
        json!({"score/channel/glass":"score/channel/glass"})
    );
    assert_eq!(
        source("2"),
        json!({"score/channel/kick":"score/channel/kick"})
    );
    assert_eq!(
        source("backing"),
        json!({"backing":nodes["score/source/backing"]["inputs"]["backing"],
            "inserts":"score/sum/0","score/channel/bass":"score/channel/bass",
            "score/channel/hat":"score/channel/hat"})
    );
    assert_eq!(
        nodes["score/sum/0"]["inputs"],
        json!({"left":"score/track/1","right":"score/track/2"})
    );
    assert_eq!(
        nodes["score/effect/half"]["inputs"]["input"],
        "score/source/backing"
    );
    assert_eq!(
        nodes["score/mix"]["inputs"],
        json!({"backing":"score/track/backing"})
    );
    // A channel knob is a control value in that stage.
    let louder = edit(
        &db,
        &v,
        json!([{"path":["playlist","channels","glass","volume"],"value":1.25}]),
    )?;
    let glass = &louder["project"]["nodes"]["score/channel/glass"];
    assert_eq!(gain(glass, "right"), 1.25 * cr);
    assert!(edit(
        &db,
        &louder,
        json!([{"path":["playlist","channels","glass","volume"],"value":2.0}])
    )
    .is_err());
    Ok(())
}

#[test]
fn a_sampler_repitches_c4_c5_and_c6_like_fl_resample() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // A rising ramp, so each speed reads a different part of it.
    let take: Vec<f32> = (0..1024).map(|i| (i + 1) as f32 / 1024.).collect();
    let pin = wav(dir.path(), "ramp.wav", take.clone())?;
    let note = |tick: u64, pitch: u8| json!({"channel":"ramp","tick":tick,"duration":240,"pitch":pitch,"velocity":127});
    let song = json!({
        "files":{"ramp.wav":pin},
        "score":{
            "tempo":[[0,120]],
            "tracks":{"1":{}},
            "takes":{"Ramp":"ramp.wav"},
            "playlist":{
                "channels":{"ramp":channel("Ramp", 0, 1., 0.)},
                "samplers":{"ramp":{"track":"1","take":"Ramp","frames":1024}},
                "patterns":{"steps":{"name":"Steps","events":{
                    "c5":note(0, 60),"c6":note(960, 72),"c4":note(1920, 48)}}},
                "placements":{"one":{"pattern":"steps","tick":0,"track":1}}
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
    let center = std::f64::consts::FRAC_1_SQRT_2 as f32;
    let close = |at: usize, expected: f32| {
        let x = fresh[at];
        let want = expected * center;
        assert!(
            (x[0] - want).abs() < 1e-6 && x[0] == x[1],
            "frame {at}: {x:?}, expected {want}"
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
fn a_muted_playlist_track_is_silent_and_follows_while_playing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut song = studio(dir.path())?;
    // An audio clip shows on Playlist track 3 and plays through insert 2.
    song["score"]["clips"] =
        json!({"loop":{"take":"Kick","track":"2","lane":3,"span":[48000,52800]}});
    let db = dir.path().join("song.phlp");
    let v = create(&db, &song)?;
    let playing = hear(&db, &v)?;
    let mute = |tracks: Value| json!([{"path":["playlist","tracks"],"value":tracks}]);
    let muted = edit(&db, &v, mute(json!({"2":{"mute":true},"3":{"mute":true}})))?;
    // It sounds like the same song without Glass's clip and the audio clip.
    let silent = hear(&db, &muted)?;
    let removed = variant(
        dir.path(),
        &song,
        "removed",
        json!([{"path":["playlist","placements","g1"]},{"path":["clips","loop"]}]),
    )?;
    assert_eq!(silent, removed);
    assert_ne!(silent, playing);
    // A muted track's clips stay in the song and keep its length.
    assert_eq!(muted["frames"], SONG);
    assert_eq!(muted["score"]["clips"], v["score"]["clips"]);
    // Muting while the song plays reaches playback without stopping it.
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(12000)?;
    let next = edit(&db, &muted, mute(json!({"2":{"mute":true}})))?;
    let start = std::time::Instant::now();
    while s.status()["token"] != next["token"] {
        ensure!(start.elapsed().as_secs() < 10, "missing peer edit");
        for event in s.poll() {
            ensure!(event["kind"] != "error", "{event}");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(s.prepared() && s.status()["playing"] == true);
    let frame = s.status()["frame"].as_u64().unwrap() as usize;
    let heard = s.pull(SONG as usize - frame)?;
    // Only track 2 is muted now, so the audio clip on track 3 plays again.
    let expected = hear(&db, &next)?;
    assert_eq!(heard, expected[frame..]);
    assert!(loud(&heard[48000 - frame..52800 - frame]));
    Ok(())
}

#[test]
fn a_channel_knob_turned_during_playback_is_heard_without_a_rebuild() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &studio(dir.path())?)?;
    let before = hear(&db, &v)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    let mut heard = s.pull(12000)?;
    let commit = |s: &mut Session, gesture: &str, edits: Value| {
        s.command(
            json!({"op":"commit","version":s.status()["version"],"gesture":gesture,"edits":edits}),
        )
    };
    let knob = |id: &str, field: &str, value: Value| json!({"path":["playlist","channels",id,field],"value":value});
    // Glass down to half while it plays. The level ramps over 64 frames,
    // like a fader.
    commit(
        &mut s,
        "volume",
        json!([knob("glass", "volume", json!(0.45))]),
    )?;
    assert!(s.prepared() && s.status()["playing"] == true);
    heard.extend(s.pull(28000)?);
    // Solo the kick: the rest of Glass and the Bass stop.
    commit(&mut s, "solo", json!([knob("kick", "solo", json!(true))]))?;
    heard.extend(s.pull(30000)?);
    // Holding the kick's pan knob is heard before it is saved, on the
    // kick at frame 96000.
    s.ride("hold", &[knob("kick", "pan", json!(-0.5))])?;
    heard.extend(s.pull(40000)?);
    commit(&mut s, "pan", json!([knob("kick", "pan", json!(-0.5))]))?;
    // Unsolo the kick, so the hat at frame 120000 plays, then mute the hat
    // before it plays again at frame 168000.
    commit(
        &mut s,
        "unsolo",
        json!([knob("kick", "solo", json!(false))]),
    )?;
    heard.extend(s.pull(40000)?);
    commit(&mut s, "mute", json!([knob("hat", "mute", json!(true))]))?;
    heard.extend(s.pull(42000)?);
    assert!(s.prepared() && s.status()["frame"] == SONG);
    settle(&mut s)?;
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

/// The Glass Sampler on insert 1, the Kick Sampler on insert 2 and the Bass
/// Sampler straight into Master, with no effects. Each channel plays alone
/// through its insert, so the insert's stem before its fader is the
/// channel. All three play in the first beat of each of five bars.
fn trio(dir: &Path) -> Result<Value> {
    let kick = wav(
        dir,
        "kick.wav",
        (0..4800).map(|i| 0.8 * (1. - i as f32 / 4800.) * if i % 40 < 20 { 1. } else { -1. }),
    )?;
    let (glass, bass) = tones(dir)?;
    let bars = |pattern: &'static str, track: u64| {
        (0..5u64).map(move |bar| {
            (
                format!("{pattern}{bar}"),
                json!({"pattern":pattern,"tick":bar * 3840,"track":track}),
            )
        })
    };
    let placements: serde_json::Map<String, Value> =
        bars("pocket", 1).chain(bars("glass", 2)).collect();
    Ok(json!({
        "files":{"kick.wav":kick,"glass.wav":glass,"bass.wav":bass},
        "score":{
            "tempo":[[0,120]],
            "tracks":{
                "1":{"name":"Glass","gain":0.8,"pan":-0.25},
                "2":{"name":"Drums","gain":0.9,"pan":0.5},
                "backing":{"gain":0.75,"pan":0.1}
            },
            "takes":{"Kick":"kick.wav","Glass":"glass.wav","Bass":"bass.wav"},
            "playlist":{
                "channels":{
                    "kick":channel("Kick", 0, 1.1, 0.),
                    "glass":channel("Glass", 1, 0.9, 0.3),
                    "bass":channel("Bass", 2, 0.6, -0.5)
                },
                "samplers":{
                    "kick":{"track":"2","take":"Kick","frames":4800},
                    "glass":{"track":"1","take":"Glass","frames":48000},
                    "bass":{"track":"backing","take":"Bass","frames":12000}
                },
                "patterns":{
                    "pocket":{"name":"Pocket","events":{
                        "k1":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":127},
                        "k2":{"channel":"kick","tick":1920,"duration":240,"pitch":72,"velocity":100}}},
                    "glass":{"name":"Glass","events":{
                        "c":{"channel":"glass","tick":0,"duration":1920,"pitch":60,"velocity":100},
                        "e":{"channel":"glass","tick":0,"duration":1920,"pitch":64,"velocity":90},
                        "b":{"channel":"bass","tick":0,"duration":960,"pitch":36,"velocity":110}}}
                },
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

/// One stage of a fresh render of the saved song over `span`, exactly as
/// the exported WAV holds it: the mix, or an insert alone after its fader
/// (`score/track/ID`) or before it (`score/stem/ID`).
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

/// What the meters should read over `span`: the peak of each stage in a
/// fresh render. Master is the mix. Each channel plays alone through its
/// insert, given in `channels`, so that insert's stem before its fader is
/// the channel. Master's own stem leaves out the inserts.
fn rendered(
    db: &Path,
    token: &Value,
    span: [u64; 2],
    inserts: &[&str],
    channels: &[(&str, &str)],
) -> Result<Levels> {
    let peak =
        |target: String| -> Result<[f32; 2]> { Ok(loudest(&stage(db, token, &target, span)?)) };
    let mut levels = Levels::default();
    levels
        .inserts
        .insert("backing".into(), peak("score/mix".into())?);
    for id in inserts {
        levels
            .inserts
            .insert(id.to_string(), peak(format!("score/track/{id}"))?);
    }
    for (id, insert) in channels {
        levels
            .channels
            .insert(id.to_string(), peak(format!("score/stem/{insert}"))?);
    }
    Ok(levels)
}

/// Every insert and channel reading silence.
fn silent(inserts: &[&str], channels: &[&str]) -> Levels {
    let zero = |ids: &[&str]| ids.iter().map(|id| (id.to_string(), [0.; 2])).collect();
    Levels {
        inserts: zero(inserts),
        channels: zero(channels),
    }
}

fn commit(s: &mut Session, gesture: &str, edits: Value) -> Result<Value> {
    s.command(
        json!({"op":"commit","version":s.status()["version"],"gesture":gesture,"edits":edits}),
    )
}
fn knob(id: &str, field: &str, value: Value) -> Value {
    json!({"path":["playlist","channels",id,field],"value":value})
}

#[test]
fn the_meters_read_each_insert_and_channel_as_a_fresh_render() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &trio(dir.path())?)?;
    assert_eq!(v["frames"], 5 * BAR);
    let quiet = silent(&["1", "2", "backing"], &["bass", "glass", "kick"]);
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    assert_eq!(s.levels(), quiet);
    s.prepare(128, Output::Manual, Registry::default())?;
    assert_eq!(s.levels(), quiet);
    s.command(json!({"op":"play","epoch":0}))?;
    let channels = [("glass", "1"), ("kick", "2"), ("bass", "backing")];
    // The first beat of each bar, where all three channels play.
    let beat = |bar: u64| [bar * BAR, bar * BAR + BEAT];
    s.pull(BEAT as usize)?;
    let first = s.levels();
    assert_eq!(
        first,
        rendered(&db, &v["token"], beat(0), &["1", "2"], &channels)?
    );
    for peak in first.inserts.values().chain(first.channels.values()) {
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
        let fresh = rendered(&db, &token, beat(bar), &["1", "2"], &channels)?;
        assert_eq!(heard, fresh, "{gesture}");
        Ok(heard)
    };
    // A muted insert reads silence. Glass still plays into it, as FL's
    // channel light still shows.
    let muted = change(
        &mut s,
        "mute",
        json!([{"path":["tracks","1","mute"],"value":true}]),
    )?;
    assert_eq!(muted.inserts["1"], [0.; 2]);
    assert_eq!(muted.channels, first.channels);
    // A soloed channel silences the others, and what they sent on.
    let solo = change(&mut s, "solo", json!([knob("kick", "solo", json!(true))]))?;
    assert_eq!(solo.channels["glass"], [0.; 2]);
    assert_eq!(solo.channels["bass"], [0.; 2]);
    assert_eq!(solo.channels["kick"], first.channels["kick"]);
    assert_eq!(solo.inserts["2"], first.inserts["2"]);
    // Half the Bass's volume halves its channel.
    let softer = change(
        &mut s,
        "volume",
        json!([
            knob("kick", "solo", json!(false)),
            knob("bass", "volume", json!(0.3))
        ]),
    )?;
    assert_eq!(
        softer.channels["bass"],
        first.channels["bass"].map(|x| x / 2.)
    );
    assert_eq!(softer.channels["glass"], first.channels["glass"]);
    // Master's fader moves Master's meter alone.
    let master = change(
        &mut s,
        "fader",
        json!([{"path":["tracks","backing","gain"],"value":0.5}]),
    )?;
    assert_eq!(master.channels, softer.channels);
    assert_eq!(master.inserts["2"], softer.inserts["2"]);
    assert!(master.inserts["backing"][0] < softer.inserts["backing"][0]);
    // Stopped, every meter reads silence at once, even before the next block.
    s.pull(4800)?;
    s.command(json!({"op":"stop"}))?;
    assert_eq!(s.levels(), quiet);
    s.pull(128)?;
    assert_eq!(s.levels(), quiet);
    Ok(())
}

#[test]
fn meters_follow_inserts_and_channels_as_they_come_and_go() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &trio(dir.path())?)?;
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(4800)?;
    assert!(s.levels().channels["bass"][0] > 0.);
    // A peer sends the Kick to a new insert 3 and deletes the Bass. That
    // needs new buses, so playback stops.
    let list = Playlist::read(&v["score"])?;
    let mut edits = list.route_edits(&v["score"], "kick", "3")?;
    edits.extend(list.delete_channel_edits(&v["score"], "bass")?);
    let next = edit(&db, &v, json!(edits))?;
    let start = std::time::Instant::now();
    while s.status()["token"] != next["token"] {
        ensure!(start.elapsed().as_secs() < 10, "missing peer edit");
        s.poll();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!s.prepared());
    let keys = silent(&["1", "2", "3", "backing"], &["glass", "kick"]);
    assert_eq!(s.levels(), keys);
    // Played again, the Kick reads on insert 3 and insert 2 is silent.
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":s.status()["epoch"]}))?;
    s.pull(BEAT as usize)?;
    let heard = s.levels();
    assert_eq!(
        heard,
        rendered(
            &db,
            &next["token"],
            [0, BEAT],
            &["1", "2", "3"],
            &[("glass", "1"), ("kick", "3")]
        )?
    );
    assert_eq!(heard.inserts["2"], [0.; 2]);
    assert!(heard.inserts["3"][0] > 0. && heard.channels["kick"][0] > 0.);
    // Pattern mode meters the looping pattern through the same mixer.
    s.command(json!({"op":"stop"}))?;
    s.release();
    assert_eq!(s.levels(), keys);
    s.prepare_pattern("pocket", 128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":s.status()["epoch"]}))?;
    s.pull(4800)?;
    let looped = s.levels();
    assert_eq!(
        looped.inserts.keys().collect::<Vec<_>>(),
        ["1", "2", "3", "backing"]
    );
    assert_eq!(looped.channels["glass"], [0.; 2]);
    assert_eq!(looped.channels["kick"], heard.channels["kick"]);
    Ok(())
}

#[test]
fn the_session_protocol_reads_the_meters() -> Result<()> {
    use std::{io::Write, process::Stdio};
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("song.phlp");
    let v = create(&db, &trio(dir.path())?)?;
    let steps = [
        json!({"op":"prepare"}),
        json!({"op":"play","epoch":0}),
        json!({"op":"pull","frames":4800}),
        json!({"op":"levels"}),
        json!({"op":"stop"}),
        json!({"op":"levels"}),
    ];
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_philoop-score"))
        .arg(&db)
        .arg("--session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"op":"open","expected":v["token"],"actor":"agent"})
    )?;
    for step in &steps {
        writeln!(input, "{step}")?;
    }
    drop(input);
    let out = child.wait_with_output()?;
    let replies = std::str::from_utf8(&out.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, _>>()?;
    // The same steps on a Session in this process read the same.
    let mut s = Session::open_native(&db, "musician", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(4800)?;
    let heard = s.levels();
    assert!(heard.channels["kick"][0] > 0.);
    assert_eq!(replies[4], json!(heard));
    s.command(json!({"op":"stop"}))?;
    assert_eq!(
        replies[6],
        json!(silent(&["1", "2", "backing"], &["bass", "glass", "kick"]))
    );
    assert_eq!(replies[6], json!(s.levels()));
    let help = project(&db, json!({"op":"describe"}))?;
    assert!(help["commands"]["--session"]["levels"].is_object());
    Ok(())
}

#[test]
fn songs_with_an_earlier_playlist_are_refused_untouched() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("old.phlp");
    let error = create(
        &db,
        &json!({"score":{"tracks":{"keys":{"instruments":["piano"]}},
            "instruments":{"piano":{"op":"native","source":"piano.rs"}},
            "playlist":{"patterns":{"riff":{"name":"Riff","track":"keys","length":3840,"events":{}}},
                "placements":{"one":{"pattern":"riff","tick":0}},"samplers":{},"markers":{},"renders":{}}}}),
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

#[test]
fn mixer_dsp_mix_and_dag_sends_match_between_live_render_and_batch() -> Result<()> {
    use philoop_music::mixer::{insert_topo_order, would_cycle, EqBand};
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
                "1": {
                    "effects": ["half"],
                    "eq": eq,
                    "stereo_sep": -0.6,
                    "swap_stereo": true,
                    "invert_phase": true,
                    "delay_samples": 13,
                    "sends": {"2": 0.5, "3": 0.0, "backing": 0.75}
                },
                "2": {
                    "stereo_sep": 1.0,
                    "sends": {"backing": 0.4}
                },
                "3": {
                    "sends": {"backing": 1.0}
                },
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
                "channels": {"tone": channel("Tone", 0, 1.0, 0.0)},
                "samplers": {"tone": {"track": "1", "take": "Tone", "frames": 4096}},
                "patterns": {"p": {"name": "P", "events": {
                    "a": {"channel": "tone", "tick": 0, "duration": 240, "pitch": 60, "velocity": 127}
                }}},
                "placements": {"c": {"pattern": "p", "tick": 0, "track": 1}}
            }
        }
    });
    assert!(would_cycle(&song["score"], "2", "1"));
    assert!(would_cycle(&song["score"], "3", "1"));
    assert!(!would_cycle(&song["score"], "2", "3"));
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
    // Live rides on stereo_sep, eq, send gain, and FX mix succeed (including on unused insert 42).
    s.ride(
        "hold",
        &[
            json!({"path": ["tracks", "1", "stereo_sep"], "value": 0.25}),
            json!({"path": ["tracks", "1", "eq", "0", "db"], "value": 3.0}),
            json!({"path": ["tracks", "1", "sends", "2"], "value": 0.8}),
            json!({"path": ["playlist", "fx", "half", "mix"], "value": 0.2}),
            json!({"path": ["tracks", "42", "gain"], "value": 0.5}),
        ],
    )?;
    s.ride("cancel", &[])?;
    drop(s);
    // Turning fx_enabled off bypasses all effects on track 1 identically.
    let mut bypass_song = song.clone();
    bypass_song["score"]["tracks"]["1"]["fx_enabled"] = json!(false);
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
    // Routing cycle is rejected.
    let mut cyc = song["score"].clone();
    cyc["tracks"]["2"]["sends"] = json!({"1": 1.0});
    assert!(insert_topo_order(&cyc).is_err());
    assert!(create(
        &dir.path().join("cyc.phlp"),
        &json!({"files": song["files"], "score": cyc})
    )
    .is_err());
    // PanLaw::Triangular gives unity center on Sampler.
    let mut tri = song.clone();
    tri["score"]["playlist"]["pan_law"] = json!("triangular");
    let v3 = create(&dir.path().join("tri.phlp"), &tri)?;
    let g_node = &v3["project"]["nodes"]["score/channel/tone"]["graph"]["nodes"];
    assert_eq!(g_node["gain_left"]["value"].as_f64(), Some(1.0));
    Ok(())
}

#[test]
fn playlist_trim_slice_mute_swing_cut_groups_and_reverse_sampler() -> Result<()> {
    use philoop_music::playlist::channel_swing_tick;
    let dir = tempfile::tempdir()?;
    // 50% swing delays odd 16ths by +80 ticks (exact 2:1 triplet shuffle).
    assert_eq!(channel_swing_tick(0, 0.5, 1.0), 0);
    assert_eq!(channel_swing_tick(240, 0.5, 1.0), 320);
    assert_eq!(channel_swing_tick(240, 0.5, 0.5), 280);
    assert_eq!(channel_swing_tick(480, 0.5, 1.0), 480);

    let frames: Vec<[f32; 2]> = (0..1000)
        .map(|i| [(i + 1) as f32 / 1000.0, -0.5 * (i + 1) as f32 / 1000.0])
        .collect();
    let pin = stereo_wav(dir.path(), "s.wav", &frames)?;
    let mut ch = channel("S", 0, 1.0, 0.0);
    ch["cut_self"] = json!(1);
    ch["cut_by"] = json!(1);
    let song = json!({
        "files": {"s.wav": pin},
        "score": {
            "tempo": [[0, 120]],
            "tracks": {"1": {}},
            "takes": {"S": "s.wav"},
            "playlist": {
                "pan_law": "triangular",
                "swing": 0.5,
                "channels": {"s": ch},
                "samplers": {"s": {
                    "track": "1",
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
                "patterns": {"p": {"name": "P", "events": {
                    "a": {"channel": "s", "tick": 0, "duration": 240, "pitch": 60, "velocity": 127},
                    "b": {"channel": "s", "tick": 4, "duration": 240, "pitch": 60, "velocity": 127},
                    "m": {"channel": "s", "tick": 240, "duration": 240, "pitch": 60, "velocity": 127, "mute": true}
                }}},
                "placements": {"c": {"pattern": "p", "tick": 0, "track": 1, "offset": 0, "length": 960}}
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
    // Frame 0 reads source index 499 (reversed), swapped L/R, normalized *2, inverted *-1.
    let src = frames[499];
    assert!((fresh[0][0] - (-src[1] * 2.0)).abs() < 1e-6);
    assert!((fresh[0][1] - (-src[0] * 2.0)).abs() < 1e-6);
    // Cut-itself choked note `a` at note `b`'s frame (4 ticks at 120 BPM = 100 frames),
    // so after 100 + 400 = 500 frames output is silent (not still playing note `a`).
    assert!(fresh[500..600].iter().flatten().all(|&x| x == 0.0));
    // Slice, mute, slip, merge, split helpers.
    let list = Playlist::read(&song["score"])?;
    let sliced = apply_edits(
        &song["score"],
        &list.slice_clip_edits("c", 3840, 480, "c2")?,
    )?;
    let l2 = Playlist::read(&sliced)?;
    assert_eq!(l2.placements["c"].length, Some(480));
    assert_eq!(l2.placements["c2"].tick, 480);
    assert_eq!(l2.placements["c2"].offset, 480);
    let muted = apply_edits(&sliced, &l2.mute_clip_edits("c2", true)?)?;
    assert!(Playlist::read(&muted)?.placements["c2"].mute);
    let merged = apply_edits(
        &sliced,
        &l2.merge_patterns_edits(&["c".into(), "c2".into()], 3840, "pm", "cm")?,
    )?;
    let lm = Playlist::read(&merged)?;
    assert!(lm.patterns.contains_key("pm") && lm.placements.contains_key("cm"));
    Ok(())
}

#[test]
fn solo_by_muting_slots_inserts_and_clone_channel() -> Result<()> {
    use philoop_music::mixer::{
        delete_mixer_tracks_edits, insert_mixer_tracks_edits, reorder_inserts_edits, resolve_slots,
        solo_insert_edits, trim_unused_inserts_edits,
    };
    use philoop_music::playlist::default_channel_volume;
    use std::collections::BTreeSet;
    let mut score = json!({
        "tracks": {
            "1": {"instruments": ["lead"], "sends": {"2": 1.0}},
            "2": {"sends": {"backing": 1.0}},
            "3": {"mute": true},
            "4": {"locked": true, "mute": false},
            "backing": {}
        },
        "instruments": {"lead": {"op": "native", "source": "lead.rs"}},
        "playlist": {
            "channels": {
                "lead": json!(philoop_music::playlist::Channel::new("Lead", 0)),
                "kick": json!(philoop_music::playlist::Channel::new("Kick", 1)),
                "hat": json!(philoop_music::playlist::Channel::new("Hat", 2))
            },
            "samplers": {
                "kick": {"track": "2"},
                "hat": {"track": "3"}
            },
            "patterns": {"p1": {"name": "Pattern 1", "events": {
                "a": {"channel": "lead", "tick": 0, "duration": 240, "pitch": 60, "velocity": 100},
                "b": {"channel": "kick", "tick": 0, "duration": 240, "pitch": 60, "velocity": 100}
            }}},
            "placements": {"c1": {"pattern": "p1", "tick": 0, "track": 1}}
        }
    });
    assert!(
        (score["playlist"]["channels"]["lead"]["volume"]
            .as_f64()
            .unwrap()
            - default_channel_volume())
        .abs()
            < 1e-12
    );
    // Mixer solo-by-muting: solo insert 2 keeps 2 + downstream Master + locked 4; mutes 1 and 3.
    let list = Playlist::read(&score)?;
    let e = solo_insert_edits(
        &score,
        &list.solo_inserts,
        &list.solo_insert_owners,
        &BTreeSet::from(["2".into()]),
        false,
    )?;
    score = apply_edits(&score, &e)?;
    assert_eq!(score["tracks"]["1"]["mute"], true);
    assert_ne!(score["tracks"]["2"]["mute"], true);
    assert_ne!(score["tracks"]["4"]["mute"], true);
    assert_ne!(score["tracks"]["backing"]["mute"], true);
    // Re-solo restores saved mask (1 unmuted, 3 muted).
    let list = Playlist::read(&score)?;
    let e = solo_insert_edits(
        &score,
        &list.solo_inserts,
        &list.solo_insert_owners,
        &BTreeSet::from(["2".into()]),
        false,
    )?;
    score = apply_edits(&score, &e)?;
    assert_ne!(score["tracks"]["1"]["mute"], true);
    assert_eq!(score["tracks"]["3"]["mute"], true);
    // Alt-solo on insert 2 keeps upstream insert 1 unmuted.
    let list = Playlist::read(&score)?;
    let e = solo_insert_edits(
        &score,
        &list.solo_inserts,
        &list.solo_insert_owners,
        &BTreeSet::from(["2".into()]),
        true,
    )?;
    let alt = apply_edits(&score, &e)?;
    assert_ne!(alt["tracks"]["1"]["mute"], true);
    // Channel solo-by-muting saves and restores mask.
    let e = list.solo_channel_edits(&BTreeSet::from(["kick".into()]))?;
    let cs = apply_edits(&score, &e)?;
    let cl = Playlist::read(&cs)?;
    assert!(cl.channels["lead"].mute && !cl.channels["kick"].mute && cl.channels["hat"].mute);
    let restored = Playlist::read(&apply_edits(
        &cs,
        &cl.solo_channel_edits(&BTreeSet::from(["kick".into()]))?,
    )?)?;
    assert!(!restored.channels["lead"].mute);
    // Fixed 25 FX slots with gaps, replace, move, remove.
    let fx_spec = json!({"op": "patch", "graph": {"nodes": {"z": {"op": "control", "value": 0}}, "outputs": ["z", "z"]}});
    let (slot, e) = list.place_effect_edits(&score, "1", "fx1", fx_spec.clone(), Some(4))?;
    assert_eq!(slot, 4);
    let sfx = apply_edits(&score, &e)?;
    let lfx = Playlist::read(&sfx)?;
    let slots = resolve_slots(&sfx, &lfx.bypassed, &lfx.fx, "1");
    assert!(slots[0].is_none() && slots[4].as_ref().unwrap().0 == "fx1");
    let sfx2 = apply_edits(
        &sfx,
        &lfx.replace_effect_edits(&sfx, "1", 4, "fx2", fx_spec)?,
    )?;
    assert!(sfx2["effects"].get("fx1").is_none() && sfx2["effects"].get("fx2").is_some());
    let lfx2 = Playlist::read(&sfx2)?;
    let sfx3 = apply_edits(&sfx2, &lfx2.move_effect_slot_edits(&sfx2, "1", 4, 24)?)?;
    let lfx3 = Playlist::read(&sfx3)?;
    assert_eq!(lfx3.fx["fx2"].slot, 24);
    let sfx4 = apply_edits(&sfx3, &lfx3.remove_effect_slot_edits(&sfx3, "1", 24)?)?;
    assert!(sfx4["effects"].get("fx2").is_none());
    // Insert/reorder/delete/trim mixer inserts up to 500.
    let big = apply_edits(&score, &insert_mixer_tracks_edits(&score, 16, 2, 10)?)?;
    assert_eq!(big["playlist"]["inserts"], 26);
    assert_eq!(big["playlist"]["samplers"]["kick"]["track"], "12");
    assert!(insert_mixer_tracks_edits(&big, 26, 1, 475).is_err());
    let reord = apply_edits(&big, &reorder_inserts_edits(&big, 26, &[12], -1)?)?;
    assert_eq!(reord["playlist"]["samplers"]["kick"]["track"], "11");
    let del = apply_edits(&reord, &delete_mixer_tracks_edits(&reord, 26, &[11])?)?;
    assert_eq!(del["playlist"]["samplers"]["kick"]["track"], "backing");
    let trimmed = apply_edits(&del, &trim_unused_inserts_edits(&del, 25)?)?;
    assert_eq!(trimmed["playlist"]["inserts"], 13);
    // Clone instrument channel and split pattern by channel.
    let cloned = apply_edits(&score, &list.clone_channel_edits(&score, "lead", "lead2")?)?;
    let lc = Playlist::read(&cloned)?;
    assert_eq!(lc.channels["lead2"].name, "Lead #2");
    assert_eq!(lc.channels["lead2"].position, 1);
    let mut seq = 0usize;
    let (pids, se) = lc.split_pattern_edits(&cloned, "p1", |prefix| {
        seq += 1;
        format!("{prefix}_{seq}")
    })?;
    assert_eq!(pids.len(), 2);
    let split = Playlist::read(&apply_edits(&cloned, &se)?)?;
    assert!(!split.patterns.contains_key("p1"));
    assert_eq!(split.placements.len(), 2);
    Ok(())
}
