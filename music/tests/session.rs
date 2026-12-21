use anyhow::{ensure, Result};
use philoop_music::{Delay, Effect, Output, Processor, Registry, Session, Stop, Voice};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc, time::Instant};

const PROCESSOR: &str = "Rust kernel: tone with delay";
struct Kernel;
struct Tone(f32);
impl Voice for Tone {
    fn sample(&self, _: u64) -> [f32; 2] {
        [self.0; 2]
    }
}
impl Processor for Kernel {
    fn voice(
        &self,
        _: &Value,
        _: &str,
        n: &Value,
        _: [u64; 2],
        _: u32,
        _: u64,
    ) -> Result<(Arc<dyn Voice>, u64)> {
        ensure!(n["channel"] == 7 && n["release"] == 9, "lost MIDI data");
        Ok((
            Arc::new(Tone(n["velocity"].as_u64().unwrap() as f32 / 128.)),
            0,
        ))
    }
    fn effect(&self, _: &Value, _: u32, frames: u64) -> Result<Option<Box<dyn Effect>>> {
        Ok(Some(Box::new(Delay::new(
            vec![(200, [0., 0.5])],
            frames,
            0,
        )?)))
    }
}

/// A caller-supplied test instrument for a channel. Each note holds its
/// velocity as a level and rings on for a twentieth of a second after it.
struct Synth;
impl Processor for Synth {
    fn voice(
        &self,
        _: &Value,
        _: &str,
        n: &Value,
        _: [u64; 2],
        rate: u32,
        _: u64,
    ) -> Result<(Arc<dyn Voice>, u64)> {
        let velocity = n["velocity"].as_f64().unwrap_or_default();
        Ok((Arc::new(Tone(velocity as f32 / 127.)), u64::from(rate / 20)))
    }
    fn effect(&self, _: &Value, _: u32, _: u64) -> Result<Option<Box<dyn Effect>>> {
        Ok(None)
    }
}

/// A mono 48 kHz WAV and its pin.
fn wav(dir: &Path, name: &str, samples: impl IntoIterator<Item = f32>) -> Result<String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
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

fn fixture(root: &Path, n: usize) -> Result<()> {
    std::fs::write(root.join("tone.txt"), PROCESSOR)?;
    let mut notes = json!({});
    for i in 0..n {
        notes[i.to_string()] = json!({"instrument":"tone","pitch":50,"channel":7,"release":9,"velocity":64,"span":[512*i,512*i+128]});
    }
    philoop_music::project(
        &root.join("w.phlp"),
        json!({"op":"create","files":{"tone.txt":format!("{:x}",Sha256::digest(PROCESSOR))},
        "score":{"tracks":{"tone":{"instruments":["tone"]},"other":{"gain":1}},"instruments":{"tone":{"op":"native","source":"tone.txt"}},"notes":notes}}),
    )?;
    if n == 4 {
        let mut reference = vec![];
        for i in 0..1024 {
            let v = if i % 512 < 128 { 0.5f32 } else { 0. };
            reference.extend(v.to_le_bytes());
            reference.extend(
                (v + if (200..328).contains(&(i % 512)) {
                    0.25
                } else {
                    0.
                })
                .to_le_bytes(),
            );
        }
        std::fs::write(root.join("ref"), reference)?;
    }
    if n == 2 {
        let mut w = hound::WavWriter::create(
            root.join("pitch.wav"),
            hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for _ in 0..128 {
            w.write_sample(0.25f32)?;
        }
        w.finalize()?;
    }
    Ok(())
}
fn open(root: &Path, output: Output) -> Result<Session> {
    let mut registry = Registry::default();
    registry.register(
        &format!("{:x}", Sha256::digest(PROCESSOR)),
        Arc::new(Kernel),
    );
    let stop = Stop::default();
    let mut s = Session::open_native(&root.join("w.phlp"), "test", stop)?;
    s.prepare(128, output, registry)?;
    Ok(s)
}
fn compare_render(s: &mut Session, root: &Path) -> Result<()> {
    s.command(json!({"op":"play","epoch":0}))?;
    let actual: Vec<u8> = s
        .pull(1024)?
        .into_iter()
        .flatten()
        .flat_map(f32::to_le_bytes)
        .collect();
    assert_eq!(actual, std::fs::read(root.join("ref"))?);
    Ok(())
}

#[test]
fn identical_declarations_dispatch_by_role_and_chain_an_insert() -> Result<()> {
    const DUAL: &str = "Rust kernel: dual";
    const QUARTER: &str = "Rust kernel: quarter";
    struct Scale(f32);
    impl Effect for Scale {
        fn tick(&mut self, _: u64, input: [f32; 2]) -> [f32; 2] {
            input.map(|x| x * self.0)
        }
        fn reset(&mut self) {}
    }
    struct Dual;
    impl Effect for Dual {
        fn tick(&mut self, _: u64, _: [f32; 2]) -> [f32; 2] {
            [0.25; 2]
        }
        fn reset(&mut self) {}
    }
    impl Processor for Dual {
        fn effect(&self, spec: &Value, _: u32, _: u64) -> Result<Option<Box<dyn Effect>>> {
            assert_eq!(spec, &json!({"op":"native","source":"dual.txt"}));
            Ok(Some(Box::new(Dual)))
        }
        fn insert(&self, spec: &Value, _: u32, _: u64) -> Result<Option<Box<dyn Effect>>> {
            assert_eq!(spec, &json!({"op":"native","source":"dual.txt"}));
            Ok(Some(Box::new(Scale(0.5))))
        }
    }
    struct Quarter;
    impl Processor for Quarter {
        fn insert(&self, _: &Value, rate: u32, frames: u64) -> Result<Option<Box<dyn Effect>>> {
            // Playback can run past the end of the song, up to the horizon.
            assert_eq!(
                (rate, frames),
                (48000, philoop_music::length::horizon(48000))
            );
            Ok(Some(Box::new(Scale(0.25))))
        }
    }

    let dir = tempfile::tempdir()?;
    let root = dir.path();
    std::fs::write(root.join("dual.txt"), DUAL)?;
    std::fs::write(root.join("quarter.txt"), QUARTER)?;
    let spec = json!({"op":"native","source":"dual.txt"});
    philoop_music::project(
        &root.join("w.phlp"),
        json!({"op":"create",
        "files":{"dual.txt":format!("{:x}",Sha256::digest(DUAL)),"quarter.txt":format!("{:x}",Sha256::digest(QUARTER))},
        "score":{"tracks":{"lead":{"instruments":["tone"],"effects":["half","quarter"]}},
        "instruments":{"tone":spec},"effects":{"half":spec,"quarter":{"op":"native","source":"quarter.txt"}}}}),
    )?;
    std::fs::write(root.join("ref"), 0.03125f32.to_le_bytes().repeat(2048))?;
    let mut registry = Registry::default();
    registry.register(&format!("{:x}", Sha256::digest(DUAL)), Arc::new(Dual));
    registry.register(&format!("{:x}", Sha256::digest(QUARTER)), Arc::new(Quarter));
    let mut s = Session::open_native(&root.join("w.phlp"), "test", Stop::default())?;
    s.prepare(128, Output::Manual, registry)?;
    compare_render(&mut s, root)
}

#[test]
fn verified_voice_and_insert_follow_event_deltas() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fixture(dir.path(), 4)?;
    let mut s = open(dir.path(), Output::Manual)?;
    compare_render(&mut s, dir.path())?;
    s.command(json!({"op":"seek","visit":0,"frame":0,"epoch":0}))?;
    s.pull(128)?;
    s.command(json!({"op":"audition","gesture":"move","version":1,
        "edits":[{"path":["notes","1","span"],"value":[700,850]}]}))?;
    let next = s.pull(800)?;
    assert_eq!(next[200 - 128], [0., 0.25]); // first hit's delay still advances
    assert_eq!(next[512 - 128], [0., 0.]);
    assert_eq!(next[700 - 128], [0.5, 0.5]);
    s.command(json!({"op":"cancel","version":2}))?;
    s.command(json!({"op":"seek","frame":512,"epoch":0}))?;
    assert_eq!(s.pull(1)?[0], [0.5, 0.5]);
    Ok(())
}

/// While the song plays, a seek with `jump` moves it at once with nothing
/// to prepare, and the mix rings on as at the loop point. Stopped, a jump
/// starts cold.
#[test]
fn a_jump_moves_the_playing_song_at_once_and_its_echoes_ring_on() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fixture(dir.path(), 4)?;
    let mut s = open(dir.path(), Output::Manual)?;
    // A note every 512 frames for 128, its echo on the right 200 later.
    s.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(s.pull(128)?, vec![[0.5; 2]; 128]);
    // Moved between the notes at 1024 and 1536, it plays the first note's
    // echo, not the third's as a fresh render would there.
    s.command(json!({"op":"seek","frame":1300,"epoch":0,"jump":true}))?;
    let moved = s.pull(300)?;
    assert_eq!(moved[..72], [[0.; 2]; 72]);
    assert_eq!(moved[72..200], [[0., 0.25]; 128]);
    assert_eq!(moved[200..236], [[0.; 2]; 36]);
    assert_eq!(moved[236..], [[0.5; 2]; 64]);
    assert_eq!(s.status()["frame"], 1600);
    // Stopped, the effects start fresh.
    s.command(json!({"op":"stop"}))?;
    let epoch = s.status()["epoch"].clone();
    s.command(json!({"op":"seek","frame":1300,"epoch":epoch,"jump":true}))?;
    let cold = s.pull(300)?;
    assert_eq!(cold[..236], [[0.; 2]; 236]);
    assert_eq!(cold[236..], [[0.5; 2]; 64]);
    Ok(())
}

#[test]
fn dry_reference_and_note_edits_do_not_require_song_admission() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fixture(dir.path(), 2)?;
    let mut s = Session::open_native(&dir.path().join("w.phlp"), "editor", Stop::default())?;
    assert!(s.prepare(128, Output::Manual, Registry::default()).is_err());
    s.prepare_audition(128, Output::Manual)?;
    assert!(!s.prepared());
    s.audition_wav(0, &dir.path().join("pitch.wav"))?;
    assert_eq!(s.pull(64)?, vec![[0.25; 2]; 64]);
    s.audition_voice(0, Arc::new(Tone(0.125)), 128)?;
    assert_eq!(s.pull(64)?, vec![[0.125; 2]; 64]);
    let stop = s.stop_handle();
    stop.stop();
    assert!(s.audition_voice(0, Arc::new(Tone(0.25)), 128).is_err());
    assert_eq!(s.pull(64)?, vec![[0.; 2]; 64]);
    let cmd = json!({"op":"commit","version":1,"gesture":"draw","edits":[
      {"path":["notes","2"],"value":{"instrument":"tone","span":[1024,1152],"pitch":61,"velocity":64}}
    ]});
    assert_eq!(s.status()["schema"], "philoop.workspace/1");
    let release = s.command(cmd)?;
    assert!(release["operation"].is_string());
    drop(s);
    let s = Session::open_native(&dir.path().join("w.phlp"), "editor", Stop::default())?;
    assert_eq!(s.object("notes", "2")["value"]["pitch"], 61);
    Ok(())
}

/// A Piano Roll plays the key or note you click through its channel.
/// Before any effects, it matches the note in a render.
#[test]
fn a_clicked_note_sounds_as_its_channel_plays_it() -> Result<()> {
    use philoop_music::playlist::Note;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(root.join("kick.wav"), spec)?;
    for i in 0..4800 {
        w.write_sample(0.5 - i as f32 / 9600.)?;
    }
    w.finalize()?;
    let kick = format!(
        "{:x}",
        Sha256::digest(std::fs::read(root.join("kick.wav"))?)
    );
    // The piano is a caller-supplied instrument, as a host registers one.
    std::fs::write(root.join("piano.rs"), "caller-supplied test piano")?;
    let piano = philoop_engine::batch::sha(&root.join("piano.rs"))?;
    let mut registry = Registry::default();
    registry.register(&piano, Arc::new(Synth));
    let path = root.join("w.phlp");
    let channel = |name: &str, position: u64, volume: f64, pan: f64| json!({"name":name,"position":position,"volume":volume,"pan":pan,"mute":false,"solo":false});
    // At 120 BPM a bar lasts 96000 frames. The riff's note lasts a quarter
    // second, and the kick lands an octave up on the second bar.
    let view = philoop_music::project(
        &path,
        json!({"op":"create","files":{"kick.wav":kick,"piano.rs":piano},"score":{
            "tempo":[[0,120]],
            "tracks":{
                "1":{"name":"Keys","instruments":["piano"],"gain":0.5,"pan":0.25},
                "2":{"name":"Drums","gain":0.8},
                "backing":{"gain":0.9}
            },
            "instruments":{"piano":{"op":"native","source":"piano.rs"}},
            "takes":{"Kick":"kick.wav"},
            "playlist":{
                "channels":{
                    "piano":channel("Piano", 0, 0.8, -0.2),
                    "kick":channel("Kick", 1, 1.0, 0.0),
                    "empty":channel("Sampler", 2, 1.0, 0.0)
                },
                "samplers":{
                    "kick":{"track":"2","take":"Kick","frames":4800},
                    "empty":{"track":"backing"}
                },
                "patterns":{
                    "riff":{"name":"Riff","events":{
                        "a":{"channel":"piano","tick":0,"duration":480,"pitch":64,"velocity":90,"pan":-40}}},
                    "beat":{"name":"Beat","events":{
                        "k":{"channel":"kick","tick":0,"duration":240,"pitch":72,"velocity":100}}}
                },
                "placements":{
                    "one":{"pattern":"riff","tick":0,"track":1},
                    "two":{"pattern":"beat","tick":3840,"track":2}
                }
            }
        }}),
    )?;
    let token = view["token"].as_str().unwrap();
    let song = philoop_music::render(&path, token, 0, 192000, registry.clone())?;
    let same = |heard: &[[f32; 2]], played: &[[f32; 2]]| {
        assert_eq!(heard.len(), played.len());
        for (i, (a, b)) in heard.iter().zip(played).enumerate() {
            let error = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
            assert!(error <= 2e-6, "frame {i}: {a:?} expected {b:?}");
        }
        assert!(played.iter().any(|x| x[0].abs() > 0.01));
    };
    let mut s = Session::open_native(&path, "editor", Stop::default())?;
    let riff = Note {
        channel: "piano".into(),
        tick: 0,
        duration: 480,
        pitch: 64,
        velocity: 90,
        pan: -40,
        ..Default::default()
    };
    assert!(s.audition_note(0, &riff, &registry).is_err());
    // A sink is enough. Only the note's instrument or sample loads.
    s.prepare_audition(128, Output::Manual)?;
    // The instrument: a quarter second and its release, at the channel's
    // level and the faders of its insert and Master.
    assert!(s.audition_note(0, &riff, &registry)?);
    assert!(!s.prepared());
    same(&s.pull(14400)?, &song[..14400]);
    assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
    // The Sampler plays its sample an octave up, in half the time, as loud
    // as the note's velocity.
    let kick = Note {
        channel: "kick".into(),
        tick: 3840,
        duration: 240,
        pitch: 72,
        velocity: 100,
        pan: 0,
        ..Default::default()
    };
    assert!(s.audition_note(0, &kick, &registry)?);
    same(&s.pull(2400)?, &song[96000..98400]);
    assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
    // A Sampler without a sample stays silent, like FL's empty Sampler.
    let empty = Note {
        channel: "empty".into(),
        ..kick.clone()
    };
    assert!(!s.audition_note(0, &empty, &registry)?);
    let stray = Note {
        channel: "gone".into(),
        ..kick.clone()
    };
    assert!(s.audition_note(0, &stray, &registry).is_err());
    // A song prepared for playback plays the same note.
    s.prepare(128, Output::Manual, registry.clone())?;
    assert!(s.audition_note(0, &riff, &registry)?);
    same(&s.pull(14400)?, &song[..14400]);
    // A fresh Session hears the same Sampler note via prepare_audition alone.
    let mut fresh = Session::open_native(&path, "program", Stop::default())?;
    assert_eq!(fresh.status()["token"], token);
    fresh.prepare_audition(128, Output::Manual)?;
    assert!(fresh.audition_note(0, &kick, &Registry::default())?);
    let heard = fresh.pull(2400)?;
    same(&heard, &song[96000..98400]);
    // After Stop, an old click no longer sounds.
    s.stop_handle().stop();
    assert!(s.audition_note(0, &riff, &registry).is_err());
    assert_eq!(s.pull(64)?, vec![[0.; 2]; 64]);
    Ok(())
}

/// FL Studio's pattern mode (PAT): one pattern loops on its own through
/// the normal mixer. Each pass matches a render of a song holding only
/// that pattern. A muted insert stays muted, a muted Playlist track does
/// not matter, and an edit made while it loops is heard on the next pass.
#[test]
fn a_pattern_loops_through_the_normal_mixer_in_pattern_mode() -> Result<()> {
    use std::time::Duration;
    let dir = tempfile::tempdir()?;
    // Synthetic takes: a falling ramp for the Piano, a square burst for Low.
    let files = json!({
        "piano.wav":wav(dir.path(), "piano.wav", (0..2400).map(|i| 0.5 - i as f32 / 4800.))?,
        "low.wav":wav(dir.path(), "low.wav", (0..4800).map(|i| if i % 100 < 50 { 0.3 } else { -0.3 }))?
    });
    let score = |placements: Value, pitch: u8, volume: f64, lanes: Value| {
        let channel = |name: &str, position: u64, volume: f64| json!({"name":name,"position":position,"volume":volume,"pan":0.0,"mute":false,"solo":false});
        json!({
            "tempo":[[0,120]],
            "tracks":{
                "1":{"name":"Keys","gain":0.5},
                "2":{"name":"Bass","gain":0.4,"mute":true},
                "backing":{"gain":0.8}
            },
            "takes":{"Piano":"piano.wav","Low":"low.wav"},
            "playlist":{
                "channels":{"piano":channel("Piano", 0, volume),"low":channel("Low", 1, 1.0)},
                "samplers":{
                    "piano":{"track":"1","take":"Piano","frames":2400},
                    "low":{"track":"2","take":"Low","frames":4800}
                },
                "patterns":{
                    // A pattern holds notes for any channels.
                    "riff":{"name":"Riff","events":{
                        "a":{"channel":"piano","tick":0,"duration":240,"pitch":pitch,"velocity":90},
                        "b":{"channel":"piano","tick":1920,"duration":240,"pitch":67,"velocity":70},
                        "c":{"channel":"low","tick":0,"duration":960,"pitch":40,"velocity":100}}},
                    "line":{"name":"Line","events":{
                        "x":{"channel":"piano","tick":0,"duration":960,"pitch":52,"velocity":100}}}
                },
                "placements":placements,
                "tracks":lanes
            }
        })
    };
    let create = |name: &str, score: Value| {
        philoop_music::project(
            &dir.path().join(name),
            json!({"op":"create","files":files,"score":score}),
        )
    };
    let render = |name: &str, token: &Value| {
        philoop_music::render(
            &dir.path().join(name),
            token.as_str().unwrap(),
            0,
            96000,
            Registry::default(),
        )
    };
    // What pattern mode should play: a song with only the riff, at its
    // start, through the same mixer. The muted Bass insert stays silent.
    let alone = |name: &str, pitch, volume| -> Result<Vec<[f32; 2]>> {
        let v = create(
            name,
            score(
                json!({"x":{"pattern":"riff","tick":0,"track":1}}),
                pitch,
                volume,
                json!({}),
            ),
        )?;
        render(name, &v["token"])
    };
    let same = |heard: &[[f32; 2]], played: &[[f32; 2]]| {
        assert_eq!(heard.len(), played.len());
        for (i, (a, b)) in heard.iter().zip(played).enumerate() {
            assert_eq!(a, b, "frame {i}");
        }
        assert!(played.iter().any(|x| x[0].abs() > 0.01));
    };
    // The song has the riff on muted Playlist track 1 in bars 2 and 3,
    // and a line in bars 1 and 2.
    let song = create(
        "song.phlp",
        score(
            json!({"r1":{"pattern":"riff","tick":3840,"track":1},"r2":{"pattern":"riff","tick":7680,"track":1},
                "l1":{"pattern":"line","tick":0,"track":2},"l2":{"pattern":"line","tick":3840,"track":2}}),
            64,
            0.9,
            json!({"1":{"mute":true}}),
        ),
    )?;
    let path = dir.path().join("song.phlp");
    let mut s = Session::open_native(&path, "editor", Stop::default())?;
    assert!(s
        .prepare_pattern("nothing", 128, Output::Manual, Registry::default())
        .is_err());
    s.prepare_pattern("riff", 128, Output::Manual, Registry::default())?;
    assert_eq!(s.looping(), Some("riff"));
    s.command(json!({"op":"play","epoch":0,"repeat":true}))?;
    // Every pass is the riff alone, without the line or its other clip.
    let riff = alone("riff.phlp", 64, 0.9)?;
    same(&s.pull(96000)?, &riff);
    same(&s.pull(96000)?, &riff);
    // A peer's edit while it loops is heard on the next pass.
    let edited = philoop_music::project(
        &path,
        json!({"op":"edit","actor":"peer","expected":song["token"],
            "edits":[{"path":["playlist","patterns","riff","events","a","pitch"],"value":60}]}),
    )?;
    let start = Instant::now();
    while s.status()["token"] != edited["token"] {
        ensure!(
            start.elapsed() < Duration::from_secs(4),
            "peer edit not delivered"
        );
        std::thread::sleep(Duration::from_millis(5));
        s.poll();
    }
    assert_eq!(s.looping(), Some("riff"));
    same(&s.pull(96000)?, &alone("lower.phlp", 60, 0.9)?);
    // Turning the Piano channel down while it loops ramps like a fader.
    s.command(
        json!({"op":"commit","version":s.status()["version"],"gesture":"knob",
        "edits":[{"path":["playlist","channels","piano","volume"],"value":0.45}]}),
    )?;
    assert_eq!(s.looping(), Some("riff"));
    let quieter = s.pull(96000)?;
    same(&quieter[64..], &alone("quieter.phlp", 60, 0.45)?[64..]);
    let start = Instant::now();
    while s.status()["pending"] != 0 {
        ensure!(start.elapsed() < Duration::from_secs(4), "save timed out");
        std::thread::sleep(Duration::from_millis(5));
        s.poll();
    }
    // Prepared for the song again, everything plays.
    s.release();
    s.prepare(128, Output::Manual, Registry::default())?;
    assert_eq!(s.looping(), None);
    s.command(json!({"op":"play","epoch":0}))?;
    let token = s.status()["token"].clone();
    same(&s.pull(96000)?, &render("song.phlp", &token)?);
    Ok(())
}

/// Like FL Studio, a song plays on through any change. One the running
/// graph cannot take, such as a new insert, builds the graph again in
/// place: no Stop, and the song keeps its place and plays the change.
#[test]
fn a_change_the_running_graph_cannot_take_plays_on_where_the_song_is() -> Result<()> {
    use std::time::Duration;
    let dir = tempfile::tempdir()?;
    let files = json!({"tone.wav":wav(dir.path(), "tone.wav", (0..192000).map(|i| (i % 480) as f32 / 960.))?});
    let path = dir.path().join("song.phlp");
    let song = philoop_music::project(
        &path,
        json!({"op":"create","files":files,"score":{
            "tempo":[[0,120]],
            "tracks":{"1":{"name":"Tone"},"backing":{}},
            "takes":{"Tone":"tone.wav"},
            "clips":{"long":{"take":"Tone","track":"1","lane":1,"span":[0,192000]}},
            "playlist":{"channels":{},"samplers":{},"patterns":{},"placements":{}}
        }}),
    )?;
    let mut s = Session::open_native(&path, "editor", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(4800)?;
    // A peer moves the tone to a new insert at half gain.
    let edited = philoop_music::project(
        &path,
        json!({"op":"edit","actor":"peer","expected":song["token"],"edits":[
            {"path":["tracks","2"],"value":{"name":"Half","gain":0.5}},
            {"path":["clips","long","track"],"value":"2"}
        ]}),
    )?;
    let start = Instant::now();
    while s.status()["token"] != edited["token"] {
        ensure!(
            start.elapsed() < Duration::from_secs(4),
            "peer edit not delivered"
        );
        std::thread::sleep(Duration::from_millis(5));
        s.poll();
    }
    // It plays on from frame 4800 through the new insert, as a fresh render
    // of the edited song does there.
    let status = s.status();
    assert_eq!(
        (&status["playing"], &status["epoch"]),
        (&json!(true), &json!(0))
    );
    let heard = s.pull(4800)?;
    let fresh = philoop_music::render(
        &path,
        edited["token"].as_str().unwrap(),
        0,
        9600,
        Registry::default(),
    )?;
    assert_eq!(heard, fresh[4800..]);
    assert!(heard.iter().any(|x| x[0].abs() > 0.01));
    assert_eq!(s.status()["frame"], 9600);
    Ok(())
}

/// A one-bar song with a hit in its pattern Beat.
fn beat(dir: &std::path::Path) -> Result<std::path::PathBuf> {
    let files = json!({"hit.wav":wav(dir, "hit.wav", vec![0.5; 4800])?});
    let path = dir.join("song.phlp");
    philoop_music::project(
        &path,
        json!({"op":"create","files":files,"score":{
            "tempo":[[0,120]],
            "tracks":{"1":{"name":"Hit"},"backing":{}},
            "takes":{"Hit":"hit.wav"},
            "playlist":{
                "channels":{"hit":{"name":"Hit","position":0,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
                "samplers":{"hit":{"track":"1","take":"Hit","frames":4800}},
                "patterns":{"beat":{"name":"Beat","events":{
                    "a":{"channel":"hit","tick":0,"duration":240,"pitch":60,"velocity":100}}}},
                "placements":{"b1":{"pattern":"beat","tick":0,"track":1}}
            }
        }}),
    )?;
    Ok(path)
}

/// Like a DAW, playback keeps its output open: from a preview to the song,
/// from the song to a pattern, and after a pattern stops, when its mix
/// stays loaded, Play starts on the same output. Its clock never starts
/// over.
#[test]
fn playback_keeps_its_output_open_between_plays() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = beat(dir.path())?;
    let mut s = Session::open_native(&path, "editor", Stop::default())?;
    let clock = |s: &Session| s.status()["output"].as_u64().unwrap();
    // A preview opens the output.
    s.prepare_audition(128, Output::Manual)?;
    s.audition_voice(0, Arc::new(Tone(0.125)), 128)?;
    s.pull(256)?;
    // The song plays on it.
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    let song = s.pull(4800)?;
    assert!(song.iter().any(|x| x[0] > 0.1));
    assert_eq!(clock(&s), 256 + 4800);
    // So does the pattern.
    s.command(json!({"op":"stop"}))?;
    let epoch = s.status()["epoch"].clone();
    s.prepare_pattern("beat", 128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":epoch,"repeat":true}))?;
    assert_eq!(s.pull(4800)?, song);
    // Stopped, the pattern stays loaded on the open output.
    s.command(json!({"op":"stop"}))?;
    assert!(s.prepared());
    assert_eq!(s.looping(), Some("beat"));
    assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
    // Played again, it starts at once.
    let epoch = s.status()["epoch"].clone();
    s.command(json!({"op":"play","epoch":epoch,"repeat":true}))?;
    assert_eq!(s.pull(4800)?, song);
    assert_eq!(clock(&s), 256 + 3 * 4800 + 128);
    Ok(())
}

/// An edit the looping pattern cannot follow, such as deleting it, stops
/// the loop rather than block the edit. Like a DAW, the output stays
/// open for the next Play.
#[test]
fn an_edit_that_stops_the_loop_keeps_the_output_open() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = beat(dir.path())?;
    let mut s = Session::open_native(&path, "editor", Stop::default())?;
    s.prepare_pattern("beat", 128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0,"repeat":true}))?;
    s.pull(4800)?;
    // A peer deletes the pattern and its clip.
    let edited = philoop_music::project(
        &path,
        json!({"op":"edit","actor":"peer","expected":s.status()["token"],"edits":[
            {"path":["playlist","placements","b1"]},{"path":["playlist","patterns","beat"]}]}),
    )?;
    let start = Instant::now();
    while s.status()["token"] != edited["token"] {
        ensure!(
            start.elapsed() < std::time::Duration::from_secs(4),
            "peer edit not delivered"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.poll();
    }
    assert_eq!(s.looping(), None);
    assert!(!s.prepared());
    // Silent, its clock counting on.
    let clock = s.status()["output"].as_u64().unwrap();
    assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
    assert_eq!(s.status()["output"], clock + 128);
    Ok(())
}

#[test]
fn stop_fences_an_in_flight_prepare() -> Result<()> {
    struct Held(std::sync::mpsc::Sender<()>, std::sync::Barrier);
    impl Processor for Held {
        fn effect(&self, _: &Value, _: u32, _: u64) -> Result<Option<Box<dyn Effect>>> {
            self.0.send(())?;
            self.1.wait();
            Ok(None)
        }
        fn voice(
            &self,
            _: &Value,
            _: &str,
            _: &Value,
            _: [u64; 2],
            _: u32,
            _: u64,
        ) -> Result<(Arc<dyn Voice>, u64)> {
            Ok((Arc::new(Tone(0.5)), 0))
        }
    }
    let dir = tempfile::tempdir()?;
    fixture(dir.path(), 4)?;
    let (entered, wait) = std::sync::mpsc::channel();
    let hold = Arc::new(Held(entered, std::sync::Barrier::new(2)));
    let mut registry = Registry::default();
    registry.register(&format!("{:x}", Sha256::digest(PROCESSOR)), hold.clone());
    let mut s = Session::open_native(&dir.path().join("w.phlp"), "held", Stop::default())?;
    let stop = s.stop_handle();
    let epoch = stop.epoch();
    let owner = std::thread::spawn(move || -> Result<()> {
        s.prepare(128, Output::Manual, registry)?;
        assert!(s.command(json!({"op":"play","epoch":epoch})).is_err());
        assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
        Ok(())
    });
    wait.recv_timeout(std::time::Duration::from_secs(5))?;
    stop.stop();
    hold.1.wait();
    owner.join().unwrap()
}

fn stats(label: &str, times: &mut [f64]) {
    times.sort_by(f64::total_cmp);
    println!(
        "{label} ms p50={:.4} p95={:.4} p99={:.4} max={:.4}",
        times[49], times[94], times[98], times[99]
    );
}
#[test]
#[ignore = "release measurement with up to 50k notes"]
fn scale() -> Result<()> {
    for n in [1000, 10000, 50000] {
        let dir = tempfile::tempdir()?;
        fixture(dir.path(), n)?;
        let start = Instant::now();
        let mut s = open(dir.path(), Output::Manual)?;
        println!(
            "{n} notes cold open + prepare {:.3}s",
            start.elapsed().as_secs_f64()
        );
        let mut times = vec![];
        let mut gains = vec![];
        let mut note_calls = vec![];
        let mut gain_calls = vec![];
        for i in 0..100 {
            s.command(json!({"op":"play","epoch":0}))?;
            s.pull(128)?;
            let mut version = s.status()["version"].as_u64().unwrap();
            for (edit, log, control) in [
                (
                    json!({"path":["notes","1","span"],"value":[600+i,800+i]}),
                    &mut times,
                    &mut note_calls,
                ),
                (
                    json!({"path":["tracks","tone","gain"],"value":0.5}),
                    &mut gains,
                    &mut gain_calls,
                ),
            ] {
                let t = Instant::now();
                s.command(
                    json!({"op":"audition","gesture":"scale","version":version,"edits":[edit]}),
                )?;
                control.push(t.elapsed().as_secs_f64() * 1000.);
                s.pull(128)?;
                log.push(t.elapsed().as_secs_f64() * 1000.);
                version += 1;
                s.command(json!({"op":"cancel","version":version}))?;
                version += 1;
            }
        }
        stats("note command", &mut note_calls);
        stats("gain command", &mut gain_calls);
        stats("note + manual block", &mut times);
        stats("gain + manual block", &mut gains);
    }
    Ok(())
}
