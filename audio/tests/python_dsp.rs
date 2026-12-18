//! The standard host suite is interpreter-free. These trusted compiler tests
//! require explicit opt-in.
use anyhow::{ensure, Result};
use philoop_engine::{
    helper,
    processor::*,
    session::{Edit, Effect, Output, Session},
    Wave,
};
use std::{fs, time::Instant};

fn arc() -> Spec {
    serde_json::from_str(include_str!("../../tests/fixtures/processors/arc.json")).unwrap()
}
fn glaze() -> Spec {
    serde_json::from_str(include_str!("../../tests/fixtures/processors/glaze.json")).unwrap()
}
fn e(frame: u64, index: u32, value: f32) -> Event {
    Event {
        frame,
        index,
        value,
    }
}
fn build(s: &Spec) -> Result<Program> {
    Toolchain::discover().compile(s, &s.digest())
}
fn stage(p: &Program, events: Vec<Event>) -> Result<Stage> {
    Ok(Stage {
        spec: p.spec().clone(),
        artifact: p.archive()?,
        events,
    })
}
fn patch() -> Result<Chain> {
    Ok(Chain {
        format: "philoop.chain/1".into(),
        rate: 48000,
        frames: 48000,
        chain: vec![
            stage(
                &build(&arc())?,
                vec![
                    e(13, 1, 1.),
                    e(4095, 0, 441.),
                    e(4095, 0, 440.),
                    e(47000, 1, 0.),
                ],
            )?,
            stage(&build(&glaze())?, vec![e(18003, 0, 0.875)])?,
        ],
    })
}
fn render(chain: &Chain, block: usize) -> Result<Vec<[f32; 2]>> {
    let mut s = chain.prepare(&chain.inspect()?, block, Output::Manual)?;
    s.play(0, vec![[0, chain.frames]], false)?;
    s.pull(chain.frames as usize)
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn batch_approves_each_distinct_project_before_any_render() -> Result<()> {
    use philoop_engine::batch;
    use serde_json::{json, Value};
    let dir = tempfile::tempdir()?;
    let voice = build(&arc())?;
    let mut ids = Vec::new();
    for (file, freq) in [("a.json", 220.), ("b.json", 330.)] {
        let instrument = stage(&voice, vec![e(0, 0, freq), e(0, 1, 1.)])?;
        let project = json!({"format":"philoop.graph/1","rate":48000,"frames":513,"output":"out",
            "nodes":{"out":{"op":"processor","stage":instrument}}});
        ids.push(batch::digest(&project)?);
        fs::write(dir.path().join(file), serde_json::to_vec(&project)?)?;
    }
    let run = |auth: &[&str]| {
        let mut cmd = helper(env!("CARGO_BIN_EXE_philoop-render"));
        cmd.current_dir(dir.path())
            .env("PATH", "")
            .env_remove("PHILOOP_PYTHON_COMPILER")
            .args([
                "batch", "a.json", "b.json", "--store", "runs", "--jobs", "2",
            ]);
        for id in auth {
            cmd.args(["--authorize", id]);
        }
        cmd.output()
    };
    let (a, b) = (ids[0].as_str(), ids[1].as_str());
    let wrong = "0".repeat(64);
    for missing in [
        vec![],
        vec![a],
        vec![b],
        vec![a, &wrong],
        vec![&wrong, b],
        vec![b, b],
    ] {
        let failure = run(&missing)?;
        assert!(!failure.status.success());
        assert!(
            String::from_utf8_lossy(&failure.stderr).contains("processor project not authorized")
        );
        assert!(!dir.path().join("runs").exists());
    }
    let success = run(&[b, a])?;
    ensure!(success.status.success(), "{success:?}");
    let jobs: Value = serde_json::from_slice(&success.stdout)?;
    for (i, id) in ids.iter().enumerate() {
        let path = std::path::Path::new(jobs[i]["project"].as_str().unwrap());
        assert_eq!(&batch::digest(&batch::read_json(path)?)?, id);
        batch::verify(jobs[i]["manifest"].as_str().unwrap().as_ref(), None, None)?;
    }
    assert_ne!(
        jobs[0]["nodes"]["out"]["sha256"],
        jobs[1]["nodes"]["out"]["sha256"]
    );
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn mono_take_and_stereo_stage_match_scalar_history_and_replay() -> Result<()> {
    use philoop_engine::batch::{self, Signal};
    use serde_json::{json, Value};
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let cli = |args: &[&str]| -> Result<Value> {
        let r = helper(env!("CARGO_BIN_EXE_philoop-render"))
            .current_dir(root)
            .env("PATH", "")
            .env_remove("PHILOOP_PYTHON_COMPILER")
            .args(args)
            .output()?;
        ensure!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        Ok(serde_json::from_slice(&r.stdout)?)
    };
    let frames = 1031;
    let mut dry = Signal::new(1, frames)?;
    let mut wet = Signal::new(2, frames)?;
    let mut history = 0.;
    for (i, sample) in dry.row_mut(0).iter_mut().enumerate() {
        *sample = ((i * 17 % 53) as f32 - 26.) / 64.;
        let x = f64::from(*sample);
        let drive = match i {
            0..512 => f64::from(0.4f32),
            512..1030 => 0.75,
            _ => 0.25,
        };
        history += (0.1 + 0.5 * drive) * (x - history);
        for c in 0..2 {
            wet.row_mut(c)[i] = (x + drive * (history - x)) as f32;
        }
    }
    batch::write_wave(&root.join("mono.wav"), 48000, &dry)?;
    batch::write_wave(&root.join("answer.wav"), 48000, &wet)?;
    let fx = stage(&build(&glaze())?, vec![e(512, 0, 0.75), e(1030, 0, 0.25)])?;
    for graph in [false, true] {
        let take = format!("take-{graph}.wav");
        let live = format!("live-{graph}.wav");
        let replay = format!("replay-{graph}.wav");
        let mut q = json!({"action":"session","mode":"rehearse","source":"mono.wav","take":take,
            "monitor_file":live,"slots":2,"effects":[{"op":"processor","stage":fx}]});
        if graph {
            q["graph"] = json!({"nodes":{"l":{"op":"input","channel":0},"r":{"op":"input","channel":1}},
                                "outputs":["l","r"]});
        }
        fs::write(root.join("session.json"), serde_json::to_vec(&q)?)?;
        assert!(cli(&["request", "session.json", "--authorize", "wrong"]).is_err());
        assert!(!root.join(&take).exists());
        let report = cli(&[
            "request",
            "session.json",
            "--authorize",
            &batch::digest(&q)?,
        ])?;
        assert_eq!(report["complete"], true);
        assert_eq!(report["gaps"], json!([]));
        assert_eq!(report["channels"], 1);
        assert_eq!(report["output_channels"], 2);
        assert_eq!(report["effects"]["channels"], 1);
        assert_eq!(report["effects"]["wet_channels"], 2);
        assert_eq!(report["effects"]["processed_frames"], frames);
        assert!(report["effects"]["error"].is_null());
        assert_eq!(report["monitor_underflow_frames"], 0);
        assert_eq!(report["monitor_overflow_frames"], 0);
        let build = if graph {
            json!({"action":"performance_project","source":take,"report":report})
        } else {
            json!({"action":"monitor_project","source":take,"config":report["effects"]})
        };
        fs::write(root.join("rebuild.json"), serde_json::to_vec(&build)?)?;
        let project = cli(&["request", "rebuild.json"])?;
        fs::write(root.join("replay.json"), serde_json::to_vec(&project)?)?;
        cli(&[
            "render",
            "replay.json",
            "--authorize",
            &batch::digest(&project)?,
            "--wav",
            &replay,
        ])?;
        for (reference, actual) in [
            ("mono.wav", take),
            ("answer.wav", live),
            ("answer.wav", replay),
        ] {
            let diff = batch::media::compare(&root.join(reference), &root.join(&actual))?;
            assert_eq!(diff["equal"], true, "{actual}: {diff}");
        }
    }
    Ok(())
}

#[test]
fn inspect_sources_without_tools() -> Result<()> {
    assert_eq!(
        arc().source,
        include_str!("../../tests/fixtures/processors/arc.py").replace("\r\n", "\n")
    );
    assert_eq!(
        glaze().source,
        include_str!("../../tests/fixtures/processors/glaze.py").replace("\r\n", "\n")
    );
    let mut tools = Toolchain::discover();
    tools.python_compiler = None;
    let s = arc();
    s.validate()?;
    assert!(tools
        .compile(&s, "")
        .err()
        .unwrap()
        .to_string()
        .contains("authorized"));
    assert!(tools
        .compile(&s, &s.digest())
        .err()
        .unwrap()
        .to_string()
        .contains("PHILOOP_PYTHON_COMPILER"));
    let report = helper(env!("CARGO_BIN_EXE_philoop-render"))
        .env("PATH", "")
        .env_remove("PHILOOP_PYTHON_COMPILER")
        .args(["describe", "--section", "processors"])
        .output()?;
    let info: serde_json::Value = serde_json::from_slice(&report.stdout)?;
    assert_eq!(info["python"]["compiler_found"], false);
    assert_eq!(info["archive_playback"], true);
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn python_edits_and_cold_archive() -> Result<()> {
    let chain = patch()?;
    let old = chain.inspect()?;
    let a = render(&chain, 128)?;
    assert!(a.iter().flatten().any(|v| v.abs() > 0.15));
    assert!(a[..13].iter().all(|x| *x == [0.; 2]));
    assert_eq!(a, render(&chain, 73)?);
    let mut b = chain.clone();
    b.chain[0].events.insert(1, e(500, 0, 660.));
    assert!(b.prepare(&old, 128, Output::Manual).is_err());
    let other = render(&b, 128)?;
    assert_eq!(&a[..500], &other[..500]);
    assert_ne!(a[510], other[510]);
    let mut c = chain.clone();
    c.chain[1].events[0].value = 0.125;
    let other = render(&c, 128)?;
    assert_eq!(&a[..18003], &other[..18003]);
    assert_ne!(a[18003], other[18003]);
    for (i, before, after) in [(0, "1.5 -", "1.1 -"), (1, "0.5 * drive", "0.2 * drive")] {
        let mut changed = chain.clone();
        let stage = &mut changed.chain[i];
        stage.spec.source = stage.spec.source.replace(before, after);
        assert!(Program::restore(&stage.spec, &stage.artifact).is_err());
        stage.artifact = build(&stage.spec)?.archive()?;
        assert_ne!(render(&changed, 64)?, a);
    }
    let mut invalid = arc();
    invalid.source = "import os\n".to_string() + &invalid.source;
    let err = build(&invalid).err().unwrap();
    assert!(
        err.to_string()
            .contains("processor.py:1:1: imports are unsupported"),
        "{err}"
    );
    assert_eq!(a, render(&chain, 127)?);
    let mut session = chain.prepare(&old, 32, Output::Manual)?;
    session.play(0, vec![[0, 1536]], true)?;
    let looped = session.pull(3200)?;
    assert_eq!(&looped[..1536], &a[..1536]);
    // Like FL Studio, each loop point ends the held note like a note-off.
    // It releases until the gate opens again at frame 13 and the effect
    // rings on, so the passes play like the song straight on with those
    // note-offs.
    let mut released = chain.clone();
    let events = &mut released.chain[0].events;
    for end in [1536, 3072] {
        events.extend([e(end, 1, 0.), e(end + 13, 1, 1.)]);
    }
    events.sort_by_key(|x| x.frame);
    assert_eq!(looped, render(&released, 32)?[..3200]);
    let epoch = session.stop_handle().stop();
    assert_eq!(session.pull(128)?, [[0.; 2]; 128]);
    assert!(session.play(0, vec![[0, 128]], false).is_err());
    session.play(epoch, vec![[0, 256]], false)?;
    assert_eq!(session.pull(256)?, a[..256]);

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("chain.json");
    let out = dir.path().join("play.wav");
    fs::write(&file, serde_json::to_vec(&chain)?)?;
    let done = helper(env!("CARGO_BIN_EXE_philoop-render"))
        .current_dir(dir.path())
        .env("PATH", "")
        .env_remove("PHILOOP_PYTHON_COMPILER")
        .args(["processor-render"])
        .arg(&file)
        .args(["--authorize", &old, "--wav"])
        .arg(&out)
        .output()?;
    ensure!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert_eq!(Wave::open(&out)?.read(0, a.len())?, a.as_flattened());
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn novel_source_stereo_state_and_faults() -> Result<()> {
    let mut s = glaze();
    s.source = r#"held: float = 0.25
def soften(x: float, weight: float) -> float:
    for _ in range(3):
        x = x * weight
    return x

def tick(rate: float, sample: float, drive: float) -> float:
    global held
    held = sample + soften(held, drive)
    return held
"#
    .into();
    let p = build(&s)?;
    let packet = p.archive()?;
    for key in ["waspy-1.0.0", "compiler_lock", "intermediate"] {
        assert_eq!(packet["recipe"][key].as_str().unwrap().len(), 64);
    }
    let mut guest = p.instantiate(48000)?;
    let mut block = [[1., 0.], [0., -1.]];
    guest.process(0, &mut block, &[e(0, 0, 0.5)])?;
    assert_eq!(block, [[1.03125, 0.03125], [0.12890625, -0.99609375]]);
    let state = guest.checkpoint()?;
    let mut y = [[0.; 2]; 128];
    guest.process(2, &mut y, &[])?;
    let mut resumed = Program::restore(&s, &packet)?.instantiate(48000)?;
    resumed.resume(&state)?;
    let mut z = [[0.; 2]; 128];
    resumed.process(2, &mut z, &[])?;
    assert_eq!(y, z);
    guest.reset()?;
    let mut next = [[1., 0.], [0., -1.]];
    guest.process(0, &mut next, &[e(0, 0, 0.5)])?;
    assert_eq!(next, block);

    s.source =
        "def tick(rate: float, sample: float, drive: float) -> float:\n    return sample / drive\n"
            .into();
    let mut risky = build(&s)?.instantiate(48000)?;
    let mut frame = [[1.; 2]];
    assert!(risky.process(0, &mut frame, &[e(0, 0, 0.)]).is_err());
    assert_eq!(frame, [[0.; 2]]);
    risky.reset()?;
    frame = [[1.; 2]];
    risky.process(0, &mut frame, &[e(0, 0, 0.5)])?;
    assert_eq!(frame, [[2.; 2]]);
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn voice_cost_128() -> Result<()> {
    let a = build(&arc())?;
    let b = build(&glaze())?;
    for count in [1, 4, 8] {
        let mut s = Session::new(48000, 128, Output::Manual)?;
        let mut edits = vec![
            Edit::Bus {
                id: 0,
                parent: None,
                level: [1.; 2],
            },
            Edit::Insert {
                id: 0,
                effect: Box::new(b.scheduled(48000, vec![e(400, 0, 0.8)])?),
            },
        ];
        for id in 1..=count {
            edits.push(Edit::Bus {
                id,
                parent: Some(0),
                level: [0.1; 2],
            });
            edits.push(Edit::Insert {
                id,
                effect: Box::new(
                    a.scheduled(48000, vec![e(0, 0, 110. * id as f32), e(13, 1, 1.)])?,
                ),
            });
        }
        s.submit(0, 1, edits)?;
        s.play(0, vec![[0, 300000]], false)?;
        s.pull(6400)?;
        let mut times = Vec::with_capacity(2000);
        for _ in 0..2000 {
            let begin = Instant::now();
            let samples = s.pull(128)?;
            times.push(begin.elapsed().as_micros());
            std::hint::black_box(samples);
        }
        times.sort_unstable();
        eprintln!(
            "{count} voices + stereo effect, 128 frames us p50={} p95={} p99={} max={} over={}",
            times[999],
            times[1899],
            times[1979],
            times[1999],
            times.iter().filter(|&&t| t > 2666).count()
        );
    }
    Ok(())
}

// Independent scalar recurrence. Controls and inter-stage audio are f32,
// oscillator and filter accumulators are f64.
#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn reference_440() -> Result<()> {
    let audio = render(&patch()?, 128)?;
    assert_eq!(audio.len(), 48000);
    let (mut phase, mut breath, mut tail) = (0f64, 0f64, 0f64);
    for (i, pair) in audio.iter().enumerate() {
        phase = (phase + 440. / 48000.).fract();
        let gate = if (13..47000).contains(&i) { 1. } else { 0. };
        breath += (gate - breath) / 80.;
        let x = 2. * phase - 1.;
        let dry = f64::from((x * (1.5 - 0.5 * x * x) * breath * 0.25) as f32);
        let drive = if i < 18003 { f64::from(0.4f32) } else { 0.875 };
        tail += (dry - tail) * (0.1 + drive / 2.);
        let reference = (dry + drive * (tail - dry)) as f32;
        assert_eq!(*pair, [reference; 2], "frame {i}");
    }
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn selection_after_release_and_new_revision() -> Result<()> {
    let mut chain = patch()?;
    chain.chain[0].events = vec![e(100, 1, 1.), e(14999, 1, 0.)];
    let auth = chain.inspect()?;
    let all = render(&chain, 128)?;
    let tail = &all[15472..16720];
    assert!(tail.iter().flatten().any(|x| x.abs() > 0.00001));
    let visits = vec![[15472, 16720], [5520, 16128]];
    let mut s = chain.prepare(&auth, 128, Output::Manual)?;
    s.play(0, visits.clone(), false)?;
    assert_eq!(s.pull(tail.len())?, vec![[0.; 2]; tail.len()]);
    s.play_context_from(0, visits.clone(), true, 0, 15472)?;
    // The jump to the second visit restores the song there. The loop point
    // keeps the voice and effect running, so each later pass of the release
    // carries on as the song does after frame 16128.
    let mut release = tail;
    for _ in 0..3 {
        assert_eq!(s.pull(tail.len())?, release);
        assert_eq!(s.pull(16128 - 5520)?, all[5520..16128]);
        release = &all[16128..][..tail.len()];
    }
    let mut paced = chain.prepare(&auth, 128, Output::Paced)?;
    paced.play_context_from(0, vec![visits[0]], false, 0, 15472)?;
    let limit = Instant::now() + std::time::Duration::from_secs(3);
    while paced.status().position != 16720 && Instant::now() < limit {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let state = paced.status();
    assert_eq!(state.position, 16720);
    assert!(!state.failed && state.capture_dropped == 0);
    assert_eq!(
        &paced.capture()[state.started_at as usize..][..tail.len()],
        tail
    );
    drop(paced);

    let program = build(&arc())?;
    let mut session = Session::new(48000, 128, Output::Manual)?;
    let mut lanes = chain.chain[0].events.clone();
    session.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Insert {
                id: 1,
                effect: Box::new(program.scheduled(48000, lanes.clone())?),
            },
        ],
    )?;
    let route = vec![[5520, 6000]];
    session.play_context_from(0, route.clone(), true, 0, 5520)?;
    let before = session.pull(128)?;
    lanes.insert(1, e(5648, 0, 330.));
    session.submit(
        1,
        2,
        vec![Edit::Schedule {
            id: 1,
            events: lanes.clone(),
        }],
    )?;
    chain.chain.truncate(1);
    chain.chain[0].events = lanes.clone();
    let changed = render(&chain, 64)?;
    assert_eq!(before, changed[5520..5648]);
    assert_eq!(session.pull(352)?, changed[5648..6000]);
    // The revised note still sounds where the loop starts over, so it
    // strikes again on a fresh voice, as after a cold start.
    let mut cold = chain.prepare(&chain.inspect()?, 128, Output::Manual)?;
    cold.play(0, route.clone(), false)?;
    assert_eq!(session.pull(480)?, cold.pull(480)?);
    lanes.insert(0, e(0, 0, 110.));
    session.submit(
        2,
        3,
        vec![Edit::Schedule {
            id: 1,
            events: lanes.clone(),
        }],
    )?;
    // A new request must prime from the changed prefix.
    session.play_context_from(0, route, false, 0, 5520)?;
    chain.chain[0].events = lanes;
    let fresh = render(&chain, 128)?;
    assert_ne!(before, fresh[5520..5648]);
    assert_eq!(session.pull(480)?, fresh[5520..6000]);
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn late_selection_cost() -> Result<()> {
    let a = build(&arc())?;
    let b = build(&glaze())?;
    // Four voices on buses into bus 0, each starting its note at `gate`.
    let voices = |gate: u64| -> Result<Vec<Edit>> {
        let mut edits = vec![Edit::Bus {
            id: 0,
            parent: None,
            level: [1.; 2],
        }];
        for id in 1..=4 {
            edits.push(Edit::Bus {
                id,
                parent: Some(0),
                level: [0.1; 2],
            });
            edits.push(Edit::Insert {
                id,
                effect: Box::new(
                    a.scheduled(48000, vec![e(0, 0, 110. * id as f32), e(gate, 1, 1.)])?,
                ),
            });
        }
        Ok(edits)
    };
    let mut s = Session::new(48000, 128, Output::Manual)?;
    let mut edits = voices(13)?;
    edits.insert(
        1,
        Edit::Insert {
            id: 0,
            effect: Box::new(b.scheduled(48000, vec![])?),
        },
    );
    s.submit(0, 1, edits)?;
    let at = 30 * 48000;
    let mut expected = None;
    let mut looped = vec![];
    for _ in 0..2 {
        let start = Instant::now();
        s.play_context_from(0, vec![[at, at + 128]], true, 0, at)?;
        let prime = start.elapsed();
        let out = s.pull(128)?;
        eprintln!(
            "4 voices + stereo effect, 30s selection, prime={prime:?} through first block={:?}",
            start.elapsed()
        );
        if let Some(reference) = &expected {
            assert_eq!(reference, &out);
        }
        assert!(out.iter().flatten().any(|x| x.abs() > 0.001));
        looped.push(s.pull(128)?);
        expected = Some(out);
    }
    // The notes still sound where the loop starts over, so each strikes
    // again on a fresh voice while the effect rings on. Feed the dry voices
    // up to the loop point and then fresh ones through a new effect.
    let dry = |gate: u64, frames: u64| -> Result<Vec<[f32; 2]>> {
        let mut d = Session::new(48000, 128, Output::Manual)?;
        d.submit(0, 1, voices(gate)?)?;
        d.play(0, vec![[0, frames]], false)?;
        d.pull(frames as usize)
    };
    let mut effect = b.scheduled(48000, vec![])?;
    let wet: Vec<_> = dry(13, at + 128)?
        .iter()
        .chain(&dry(0, 128)?)
        .enumerate()
        .map(|(i, x)| effect.tick(i as u64, *x))
        .collect();
    let (first, again) = wet[at as usize..].split_at(128);
    assert_eq!(expected.unwrap(), first);
    for next in looped {
        assert_eq!(next, again);
    }
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn fault_in_prefix_rejects_only_the_new_start() -> Result<()> {
    let mut chain = patch()?;
    let mut risky = glaze();
    risky.source =
        "def tick(rate: float, sample: float, drive: float) -> float:\n    return sample / drive\n"
            .into();
    chain.chain[1] = stage(&build(&risky)?, vec![e(1024, 0, 0.), e(1025, 0, 0.5)])?;
    let mut s = chain.prepare(&chain.inspect()?, 128, Output::Manual)?;
    s.play(0, vec![[0, 512]], true)?;
    let saved = s.pull(512)?;
    let err = s
        .play_context_from(0, vec![[2048, 4096]], false, 0, 2048)
        .unwrap_err();
    assert!(
        err.to_string().contains("1024") && err.to_string().contains("ProcessorTrap"),
        "{err}"
    );
    // The loop plays on as it would have. Its next pass ends the held note
    // at the loop point like a note-off until the gate opens again at 13,
    // as the song plays straight on with that note-off.
    let mut released = chain.clone();
    let events = &mut released.chain[0].events;
    events.extend([e(512, 1, 0.), e(525, 1, 1.)]);
    events.sort_by_key(|x| x.frame);
    let mut straight = released.prepare(&released.inspect()?, 128, Output::Manual)?;
    straight.play(0, vec![[0, 1024]], false)?;
    let passes = straight.pull(1024)?;
    assert_eq!(saved, passes[..512]);
    assert_eq!(s.pull(512)?, passes[512..]);
    assert!(!s.status().failed);
    Ok(())
}

#[test]
#[ignore = "trusted intentional typed processor faults"]
fn cli_reports_fault_and_frame_without_publishing() -> Result<()> {
    for (body, reason, at) in [
        ("for _ in range(16):\n        for _ in range(16):\n            level = (level * level + 0.125) / (level + 1.125)\n    return level", "ProcessorFuel", 0),
        ("return 0.5 / level", "ProcessorTrap", 1),
    ] {
        let mut spec = arc();
        spec.source = format!(
            "def tick(rate: float, freq: float, gate: float, level: float) -> float:\n    {body}\n"
        );
        let p = build(&spec)?;
        let chain = Chain {
            format:"philoop.chain/1".into(),
            rate: 48000,
            frames: 3,
            chain: vec![stage(&p, vec![e(1, 2, 0.)])?],
        };
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("chain.json"), serde_json::to_vec(&chain)?)?;
        let out = helper(env!("CARGO_BIN_EXE_philoop-render"))
            .current_dir(dir.path())
            .env("PATH", "")
            .env_remove("PHILOOP_PYTHON_COMPILER")
            .args(["processor-render", "chain.json", "--authorize", &chain.inspect()?, "--wav", "out.wav"])
            .output()?;
        assert!(!out.status.success() && !dir.path().join("out.wav").exists());
        let err: serde_json::Value = serde_json::from_slice(&out.stderr)?;
        assert!(err["message"].as_str().unwrap().contains(&format!("{reason} at project frame {at} (output frame {at})")), "{err}");
    }
    Ok(())
}

fn scalar(source: String) -> Spec {
    let mut s = arc();
    s.controls.truncate(1);
    let x = &mut s.controls[0];
    x.name = "x".into();
    x.default = 0.;
    x.min = -1.;
    x.max = 1.;
    s.source = source;
    s
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn python_identifier_equivalence_preserves_source_and_bindings() -> Result<()> {
    for (a, b) in [
        ("\u{b5}", "\u{3bc}"),  // micro sign and Greek mu
        ("K", "\u{212a}"),      // Kelvin sign
        ("amp", "\u{1d44e}mp"), // italic a
        ("x", "\u{1d465}"),     // italic x, also an argument
    ] {
        let spec = scalar(format!(
            "def tick(rate: float, x: float) -> float:\r\n    {a} = 0.125\r\n    {b} = 0.25\r\n    return {a} + {b}\r\n"
        ));
        let p = build(&spec)?;
        assert_eq!(p.spec().source.as_bytes(), spec.source.as_bytes());
        let mut canonical = spec.clone();
        canonical.source = canonical.source.replace(b, a);
        assert_ne!(spec.digest(), canonical.digest());
        assert!(Program::restore(&canonical, &p.archive()?).is_err());
        let mut frames = [[0.; 2]; 4];
        Program::restore(&spec, &p.archive()?)?
            .instantiate(48000)?
            .process(0, &mut frames, &[])?;
        assert_eq!(frames, [[0.5; 2]; 4]);
    }
    let spec = scalar(
        "\u{b5}: float = 0.25\ndef \u{212a}(v: float) -> float:\n    global \u{3bc}\n    \u{b5} = \u{3bc} + v\n    return \u{3bc}\ndef tick(rate: float, \u{1d465}: float) -> float:\n    return K(x)\n".into()
    );
    let mut block = [[0.; 2]; 2];
    build(&spec)?
        .instantiate(48000)?
        .process(0, &mut block, &[e(0, 0, 0.125)])?;
    assert_eq!(block, [[0.375; 2], [0.5; 2]]);
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn render_all_numeric_comparisons() -> Result<()> {
    for (op, truth) in [
        ("==", [false, true, false]),
        ("!=", [true, false, true]),
        ("<", [true, false, false]),
        (">", [false, false, true]),
        ("<=", [true, true, false]),
        (">=", [false, true, true]),
    ] {
        let spec = scalar(format!(
            "def tick(rate: float, x: float) -> float:\n    if x {op} 0.0:\n        return 0.25\n    return 0.125\n"
        ));
        let chain = Chain {
            format: "philoop.chain/1".into(),
            rate: 44100,
            frames: 3,
            chain: vec![stage(
                &build(&spec)?,
                vec![e(0, 0, -0.25), e(1, 0, 0.), e(2, 0, 0.25)],
            )?],
        };
        let expected = truth.map(|b| if b { [0.25; 2] } else { [0.125; 2] });
        assert_eq!(render(&chain, 2)?, expected, "{op}");
    }
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn builtin_shadowing_resolves_to_the_authored_helpers() -> Result<()> {
    let spec = scalar(
        "def bool(v: float) -> float:\n    return v + 0.125\ndef py_bool(v: float) -> float:\n    return v - 0.25\ndef abs(v: float) -> float:\n    return v * 0.5\ndef tick(rate: float, x: float) -> float:\n    return abs(py_bool(bool(x)))\n".into()
    );
    let mut frames = [[0.; 2]; 2];
    build(&spec)?
        .instantiate(48000)?
        .process(0, &mut frames, &[e(1, 0, -0.25)])?;
    assert_eq!(frames, [[-0.0625; 2], [-0.1875; 2]]);
    Ok(())
}

#[test]
#[ignore = "trusted typed Python builds, no interpreter needed"]
fn approved_batch_and_monitor_match_session() -> Result<()> {
    use philoop_engine::batch;
    use serde_json::{json, Value};
    let dir = tempfile::tempdir()?;
    let chain = patch()?;
    let reference = render(&chain, 96)?;
    let project = json!({"format":"philoop.graph/1","rate":48000,"frames":48000,"output":"wet","nodes":{
        "dry":{"op":"processor","stage":chain.chain[0]},
        "wet":{"op":"processor","stage":chain.chain[1],"inputs":{"audio":"dry"}}
    }});
    fs::write(dir.path().join("song.json"), serde_json::to_vec(&project)?)?;
    let cli = |args: &[&str]| -> Result<Value> {
        let r = helper(env!("CARGO_BIN_EXE_philoop-render"))
            .current_dir(dir.path())
            .env("PATH", "")
            .env_remove("PHILOOP_PYTHON_COMPILER")
            .args(args)
            .output()?;
        ensure!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        Ok(serde_json::from_slice(&r.stdout)?)
    };
    let auth = cli(&["inspect", "song.json"])?["project_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(cli(&["render", "song.json", "--authorize", "wrong"]).is_err());
    let run = cli(&[
        "render",
        "song.json",
        "--authorize",
        &auth,
        "--timeout",
        "60",
    ])?;
    let m = std::path::Path::new(run["manifest"].as_str().unwrap());
    let samples = batch::local::audio(m, "wet", [0, 48000])?;
    assert_eq!(
        samples.row(0),
        reference.iter().map(|p| p[0]).collect::<Vec<_>>()
    );
    assert_eq!(
        cli(&["render", "song.json", "--authorize", &auth])?["nodes"]["wet"]["cached"],
        true
    );
    cli(&[
        "preview",
        "song.json",
        "--start",
        "503",
        "--stop",
        "1507",
        "--fresh",
        "--authorize",
        &auth,
        "--wav",
        "clip.wav",
    ])?;
    let clip = hound::WavReader::open(dir.path().join("clip.wav"))?
        .into_samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        clip,
        reference[503..1507]
            .iter()
            .flatten()
            .copied()
            .collect::<Vec<_>>()
    );
    batch::export(m, &dir.path().join("dry.wav"), Some("dry"), false, false)?;
    batch::export(m, &dir.path().join("wet.wav"), Some("wet"), false, false)?;
    let q = json!({"action":"session","mode":"rehearse","source":"dry.wav","take":"take.wav","monitor_file":"monitor.wav",
        "effects":[{"op":"processor","stage":chain.chain[1]}]});
    fs::write(dir.path().join("session.json"), serde_json::to_vec(&q)?)?;
    assert!(cli(&["request", "session.json"]).is_err());
    let report = cli(&[
        "request",
        "session.json",
        "--authorize",
        &batch::digest(&q)?,
    ])?;
    assert_eq!(report["effects"]["processed_frames"], 48000);
    for (a, b) in [("dry", "take"), ("wet", "monitor")] {
        let result = batch::media::compare(
            &dir.path().join(format!("{a}.wav")),
            &dir.path().join(format!("{b}.wav")),
        )?;
        assert_eq!(result["equal"], true, "{result}");
    }
    Ok(())
}
