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

/// A caller-supplied test instrument for an instrument track. Each note
/// holds its velocity as a level and rings on for a twentieth of a second
/// after it.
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

/// A Piano roll plays the key or note you click through its clip's track.
/// Before any effects, it matches the note in a render.
#[test]
fn a_clicked_note_sounds_as_its_track_plays_it() -> Result<()> {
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
    // At 120 BPM a bar lasts 96000 frames. The riff's note lasts a quarter
    // second through Keys and the Group bus, and the kick lands an octave
    // up on the second bar.
    let view = philoop_music::project(
        &path,
        json!({"op":"create","files":{"kick.wav":kick,"piano.rs":piano},"score":{
            "tempo":[[0,120]],
            "tracks":{
                "keys":{"kind":"instrument","name":"Keys","position":0,"gain":0.5,"pan":0.25,"output":"group"},
                "kick":{"kind":"instrument","name":"Kick","position":1,"gain":0.8},
                "empty":{"kind":"instrument","name":"Sampler","position":2},
                "group":{"kind":"bus","name":"Group","position":3,"gain":0.9,"pan":-0.2},
                "loop":{"kind":"audio","name":"Loop","position":4},
                "backing":{"gain":0.9}
            },
            "instruments":{"keys":{"op":"native","source":"piano.rs"}},
            "takes":{"Kick":"kick.wav"},
            "playlist":{
                "samplers":{"kick":{"take":"Kick","frames":4800},"empty":{}},
                "patterns":{
                    "keys.1":{"name":"Riff","events":{
                        "a":{"tick":0,"duration":480,"pitch":64,"velocity":90,"pan":-40}}},
                    "kick.1":{"name":"Beat","events":{
                        "k":{"tick":0,"duration":240,"pitch":72,"velocity":100}}}
                },
                "placements":{
                    "keys.1":{"pattern":"keys.1","tick":0,"track":"keys"},
                    "kick.1":{"pattern":"kick.1","tick":3840,"track":"kick"}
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
        tick: 0,
        duration: 480,
        pitch: 64,
        velocity: 90,
        pan: -40,
        ..Default::default()
    };
    assert!(s.audition_note(0, "keys", &riff, &registry).is_err());
    // A sink is enough. Only the note's instrument or sample loads.
    s.prepare_audition(128, Output::Manual)?;
    // The piano: a quarter second and its release, at the faders of Keys,
    // the Group bus it outputs to and Master.
    assert!(s.audition_note(0, "keys", &riff, &registry)?);
    assert!(!s.prepared());
    same(&s.pull(14400)?, &song[..14400]);
    assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
    // The Sampler plays its sample an octave up, in half the time, as loud
    // as the note's velocity.
    let kick = Note {
        tick: 3840,
        duration: 240,
        pitch: 72,
        velocity: 100,
        ..Default::default()
    };
    assert!(s.audition_note(0, "kick", &kick, &registry)?);
    same(&s.pull(2400)?, &song[96000..98400]);
    assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
    // A Sampler without a sample stays silent, like FL's empty Sampler.
    assert!(!s.audition_note(0, "empty", &kick, &registry)?);
    // Only instrument tracks play notes.
    for track in ["gone", "loop", "group", "backing"] {
        assert!(
            s.audition_note(0, track, &kick, &registry).is_err(),
            "{track}"
        );
    }
    // A song prepared for playback plays the same note.
    s.prepare(128, Output::Manual, registry.clone())?;
    assert!(s.audition_note(0, "keys", &riff, &registry)?);
    same(&s.pull(14400)?, &song[..14400]);
    // A fresh Session hears the same Sampler note via prepare_audition alone.
    let mut fresh = Session::open_native(&path, "program", Stop::default())?;
    assert_eq!(fresh.status()["token"], token);
    fresh.prepare_audition(128, Output::Manual)?;
    assert!(fresh.audition_note(0, "kick", &kick, &Registry::default())?);
    let heard = fresh.pull(2400)?;
    same(&heard, &song[96000..98400]);
    // After Stop, an old click no longer sounds.
    s.stop_handle().stop();
    assert!(s.audition_note(0, "keys", &riff, &registry).is_err());
    assert_eq!(s.pull(64)?, vec![[0.; 2]; 64]);
    Ok(())
}

/// Like FL Studio, a song plays on through any change. One the running
/// graph cannot take, such as a new track, builds the graph again in place:
/// no Stop, and the song keeps its place and plays the change.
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
            "tracks":{"tone":{"kind":"audio","name":"Tone","position":0}},
            "takes":{"Tone":"tone.wav"},
            "clips":{"long":{"take":"Tone","track":"tone","span":[0,192000]}},
            "playlist":{"samplers":{},"patterns":{},"placements":{}}
        }}),
    )?;
    let mut s = Session::open_native(&path, "editor", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    s.pull(4800)?;
    // A peer moves the tone to a new track at half gain.
    let edited = philoop_music::project(
        &path,
        json!({"op":"edit","actor":"peer","expected":song["token"],"edits":[
            {"path":["tracks","half"],"value":{"kind":"audio","name":"Half","position":1,"gain":0.5}},
            {"path":["clips","long","track"],"value":"half"}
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
    // It plays on from frame 4800 through the new track, as a fresh render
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

/// A one-bar song with a hit in the Hit track's clip.
fn beat(dir: &std::path::Path) -> Result<std::path::PathBuf> {
    let files = json!({"hit.wav":wav(dir, "hit.wav", vec![0.5; 4800])?});
    let path = dir.join("song.phlp");
    philoop_music::project(
        &path,
        json!({"op":"create","files":files,"score":{
            "tempo":[[0,120]],
            "tracks":{"hit":{"kind":"instrument","name":"Hit","position":0}},
            "takes":{"Hit":"hit.wav"},
            "playlist":{
                "samplers":{"hit":{"take":"Hit","frames":4800}},
                "patterns":{"hit.1":{"name":"Beat","events":{
                    "a":{"tick":0,"duration":240,"pitch":60,"velocity":100}}}},
                "placements":{"hit.1":{"pattern":"hit.1","tick":0,"track":"hit"}}
            }
        }}),
    )?;
    Ok(path)
}

/// Like a DAW, playback keeps its output open: from a preview to the song,
/// and after the song stops, when its mix stays loaded, Play starts on the
/// same output. Its clock never starts over.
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
    // Stopped, the song stays loaded on the open output.
    s.command(json!({"op":"stop"}))?;
    assert!(s.prepared());
    assert_eq!(s.pull(128)?, vec![[0.; 2]; 128]);
    // Played again, it starts at once.
    let epoch = s.status()["epoch"].clone();
    s.command(json!({"op":"play","epoch":epoch}))?;
    assert_eq!(s.pull(4800)?, song);
    assert_eq!(clock(&s), 256 + 2 * 4800 + 128);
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

#[test]
fn audition_note_swaps_stereo_channels_on_a_sampler_like_playback() -> Result<()> {
    use philoop_music::playlist::Note;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let stereo_path = root.join("stereo.wav");
    {
        let mut w = hound::WavWriter::create(
            &stereo_path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for i in 0..4800 {
            w.write_sample(0.6 - i as f32 / 16000.0)?;
            w.write_sample(-0.25 + i as f32 / 24000.0)?;
        }
        w.finalize()?;
    }
    let stereo_pin = philoop_engine::batch::sha(&stereo_path)?;
    let mono_pin = wav(root, "mono.wav", (0..4800).map(|i| 0.5 - i as f32 / 9600.0))?;
    let path = root.join("swap.phlp");
    let view = philoop_music::project(
        &path,
        json!({"op":"create","files":{"stereo.wav":stereo_pin,"mono.wav":mono_pin},"score":{
            "tempo":[[0,120]],
            "tracks":{
                "stereo":{"kind":"instrument","name":"Stereo","position":0,"gain":0.8,"pan":0.25,"output":"bus"},
                "mono":{"kind":"instrument","name":"Mono","position":1,"gain":0.9,"pan":-0.2},
                "bus":{"kind":"bus","name":"Bus","position":2,"gain":0.7,"pan":-0.3},
                "backing":{"gain":0.95}
            },
            "takes":{"Stereo":"stereo.wav","Mono":"mono.wav"},
            "playlist":{
                "samplers":{
                    "stereo":{"take":"Stereo","frames":4800,"swap_stereo":true,"invert_phase":true},
                    "mono":{"take":"Mono","frames":4800,"swap_stereo":true}
                },
                "patterns":{
                    "s.1":{"name":"S","events":{
                        "a":{"tick":0,"duration":480,"pitch":67,"velocity":100,"pan":-40}}},
                    "m.1":{"name":"M","events":{
                        "b":{"tick":0,"duration":480,"pitch":60,"velocity":110,"pan":50}}}
                },
                "placements":{
                    "s.1":{"pattern":"s.1","tick":0,"track":"stereo"},
                    "m.1":{"pattern":"m.1","tick":3840,"track":"mono"}
                }
            }
        }}),
    )?;
    let token = view["token"].as_str().unwrap();
    let song = philoop_music::render(&path, token, 0, 192000, Registry::default())?;
    let same = |heard: &[[f32; 2]], played: &[[f32; 2]], label: &str| {
        assert_eq!(heard.len(), played.len(), "{label}");
        for (i, (a, b)) in heard.iter().zip(played).enumerate() {
            let error = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
            assert!(error <= 2e-6, "{label} frame {i}: {a:?} expected {b:?}");
        }
        assert!(played.iter().any(|x| x[0].abs() > 0.01), "{label} silent");
    };
    let s_note = Note {
        tick: 0,
        duration: 480,
        pitch: 67,
        velocity: 100,
        pan: -40,
        ..Default::default()
    };
    let m_note = Note {
        tick: 3840,
        duration: 480,
        pitch: 60,
        velocity: 110,
        pan: 50,
        ..Default::default()
    };
    let mut s = Session::open_native(&path, "editor", Stop::default())?;
    s.prepare_audition(128, Output::Manual)?;
    assert!(s.audition_note(0, "stereo", &s_note, &Registry::default())?);
    same(&s.pull(3200)?, &song[..3200], "stereo audition_only");
    assert!(s.audition_note(0, "mono", &m_note, &Registry::default())?);
    same(&s.pull(4800)?, &song[96000..100800], "mono audition_only");
    // Also matches when prepared for full playback.
    s.prepare(128, Output::Manual, Registry::default())?;
    assert!(s.audition_note(0, "stereo", &s_note, &Registry::default())?);
    same(&s.pull(3200)?, &song[..3200], "stereo prepared");
    assert!(s.audition_note(0, "mono", &m_note, &Registry::default())?);
    same(&s.pull(4800)?, &song[96000..100800], "mono prepared");
    Ok(())
}
