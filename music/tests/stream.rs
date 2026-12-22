use anyhow::Result;
use philoop_music::{project, render, Effect, Playback, Processor, Registry, Voice};
use serde_json::{json, Value};
use std::{
    fs,
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

#[derive(Default)]
struct Gate(Mutex<bool>, Condvar);
impl Voice for Gate {
    fn sample(&self, age: u64) -> [f32; 2] {
        if age == 32 {
            let _guard = self
                .1
                .wait_timeout_while(self.0.lock().unwrap(), Duration::from_secs(5), |open| {
                    !*open
                })
                .unwrap();
        }
        [age as f32 / 1024.; 2]
    }
}
struct Synth(Arc<Gate>);
impl Processor for Synth {
    fn voice(
        &self,
        _: &Value,
        _: &str,
        _: &Value,
        _: [u64; 2],
        _: u32,
        _: u64,
    ) -> Result<(Arc<dyn Voice>, u64)> {
        Ok((self.0.clone(), 0))
    }
    fn effect(&self, _: &Value, _: u32, _: u64) -> Result<Option<Box<dyn Effect>>> {
        Ok(None)
    }
}

#[test]
fn startup_and_misses_do_not_consume_the_rest_of_the_song() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("song.phlp");
    let source = d.path().join("synth.txt");
    fs::write(&source, "test kernel")?;
    let digest = philoop_engine::batch::sha(&source)?;
    let gate = Arc::new(Gate::default());
    let mut registry = Registry::default();
    registry.register(&digest, Arc::new(Synth(gate.clone())));
    let v = project(
        &path,
        json!({"op":"create","files":{"synth.txt":digest},
        "score":{"tracks":{"part":{"instruments":["key"]}},"instruments":{"key":{"op":"native","source":"synth.txt"}},
        "notes":{"n":{"instrument":"key","span":[0,1024],"velocity":96,"pitch":60}}}}),
    )?;
    let mut player = Playback::open_bounded(
        &path,
        v["token"].as_str().unwrap(),
        [0, 10_000_000],
        8,
        0,
        registry,
        32,
    )?;
    player.play(false);
    let got = player.try_read(100);
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    assert_eq!(got.len(), 32);
    assert_eq!(player.status()["misses"], 1);
    assert_eq!(player.status()["output"], 32);
    assert_eq!(player.events().last().unwrap()["kind"], "miss");
    let rest = player.read(96);
    for (age, sample) in got.into_iter().chain(rest).enumerate() {
        assert_eq!(sample, [age as f32 / 1024.; 2]);
    }
    assert_eq!(player.status()["output"], 128);
    player.stop();
    assert!(player.try_read(10).is_empty());
    Ok(())
}

#[test]
fn a_bounded_stream_keeps_the_echoes_that_ring_into_its_range() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.phlp");
    let take = d.path().join("take.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&take, spec)?;
    for i in 0..880 {
        w.write_sample((i + 1) as f32 / 880.)?;
    }
    w.finalize()?;
    // The clip ends at 880. Its echo on the insert, 1200 frames later, is
    // all that plays in the loop and after the seek.
    let v = project(
        &db,
        json!({"op":"create","files":{"take.wav":philoop_engine::batch::sha(&take)?},
        "score":{"tracks":{"part":{"effects":["echo"]}},
        "effects":{"echo":{"op":"patch","graph":{"nodes":{
            "dry":{"op":"input","channel":0},
            "later":{"op":"delay","input":"dry","frames":1200},
            "half":{"op":"control","value":0.5},
            "wet":{"op":"mul","a":"later","b":"half"},
            "echo":{"op":"add","a":"dry","b":"wet"}
        },"outputs":["echo","echo"]}}},
        "takes":{"t":"take.wav"},
        "clips":{"n":{"take":"t","track":"part","span":[0,880]}}}}),
    )?;
    let token = v["token"].as_str().unwrap();
    let full = render(&db, token, 0, 48000, Registry::default())?;
    assert!(full[1210..1600].iter().all(|x| x[0] > 0. && x[0] == x[1]));
    let mut p = Playback::open_bounded(&db, token, [1210, 1600], 16, 8, Registry::default(), 61)?;
    p.play(true);
    assert_eq!(p.read(780), full[1210..1600].repeat(2));
    p.seek(1523)?;
    assert_eq!(p.read(84), [&full[1523..1600], &full[1210..1217]].concat());
    Ok(())
}
