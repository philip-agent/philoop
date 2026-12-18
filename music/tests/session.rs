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

fn fixture(root: &Path, n: usize) -> Result<()> {
    std::fs::write(root.join("tone.txt"), PROCESSOR)?;
    let mut notes = json!({});
    for i in 0..n {
        notes[i.to_string()] = json!({"instrument":"tone","pitch":50,"channel":7,"release":9,"velocity":64,"span":[512*i,512*i+128]});
    }
    philoop_music::project(
        &root.join("w.sqlite"),
        json!({"op":"create","frames":512*(n+2),"files":{"tone.txt":format!("{:x}",Sha256::digest(PROCESSOR))},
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
    let mut s = Session::open_native(&root.join("w.sqlite"), "test", stop)?;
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
        &root.join("w.sqlite"),
        json!({"op":"create","frames":1024,
        "files":{"dual.txt":format!("{:x}",Sha256::digest(DUAL)),"quarter.txt":format!("{:x}",Sha256::digest(QUARTER))},
        "score":{"tracks":{"lead":{"instruments":["tone"],"effects":["half","quarter"]}},
        "instruments":{"tone":spec},"effects":{"half":spec,"quarter":{"op":"native","source":"quarter.txt"}}}}),
    )?;
    std::fs::write(root.join("ref"), 0.03125f32.to_le_bytes().repeat(2048))?;
    let mut registry = Registry::default();
    registry.register(&format!("{:x}", Sha256::digest(DUAL)), Arc::new(Dual));
    registry.register(&format!("{:x}", Sha256::digest(QUARTER)), Arc::new(Quarter));
    let mut s = Session::open_native(&root.join("w.sqlite"), "test", Stop::default())?;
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

#[test]
fn dry_reference_and_note_edits_do_not_require_song_admission() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fixture(dir.path(), 2)?;
    let mut s = Session::open_native(&dir.path().join("w.sqlite"), "editor", Stop::default())?;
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
    let s = Session::open_native(&dir.path().join("w.sqlite"), "editor", Stop::default())?;
    assert_eq!(s.object("notes", "2")["value"]["pitch"], 61);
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
    let mut s = Session::open_native(&dir.path().join("w.sqlite"), "held", Stop::default())?;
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
