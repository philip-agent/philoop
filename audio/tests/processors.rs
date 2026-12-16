use anyhow::Result;
use philoop_engine::{helper, Wave};
use philoop_engine::{
    processor::*,
    session::{Edit, Fault, Output, Session},
};
use serde_json::Value;
use std::{
    fs,
    time::{Duration, Instant},
};

fn reed() -> Spec {
    serde_json::from_str(include_str!("../src/processor/reed.json")).unwrap()
}
fn fold() -> Spec {
    serde_json::from_str(include_str!("../../tests/fixtures/processors/fold.json")).unwrap()
}
fn build(s: &Spec) -> Result<Program> {
    Toolchain::discover().compile(s, &s.digest())
}
fn ev(frame: u64, index: u32, value: f32) -> Event {
    Event {
        frame,
        index,
        value,
    }
}

#[test]
#[ignore = "trusted source builds with clang, wasm-ld and Faust"]
fn native_proof() -> Result<()> {
    let file = "src/processor/reed.json";
    let digest = reed().digest();
    let build_stage = |auth: &str| {
        helper(env!("CARGO_BIN_EXE_philoop-render"))
            .args(["processor-build", file, "--authorize", auth])
            .output()
    };
    assert!(!build_stage("wrong")?.status.success());
    let output = build_stage(&digest)?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stage: Stage = serde_json::from_slice(&output.stdout)?;
    assert_eq!(stage.spec, reed());
    let a = Program::restore(&stage.spec, &stage.artifact)?;
    let b = build(&fold())?;
    let mut s = Session::new(48000, 128, Output::Manual)?;
    let bus = || Edit::Bus {
        id: 1,
        parent: None,
        level: [1.; 2],
    };
    let insert = |rate| -> Result<Edit> {
        Ok(Edit::Insert {
            id: 1,
            effect: Box::new(a.scheduled(rate, vec![])?),
        })
    };
    assert!(s.submit(0, 1, vec![bus(), insert(44100)?]).is_err());
    let mut many = vec![bus()];
    for _ in 0..65 {
        many.push(insert(48000)?);
    }
    assert!(s.submit(0, 1, many).is_err());
    s.submit(0, 1, vec![bus(), insert(48000)?])?;
    let mut samples = [[0.; 2]; 1024];
    a.instantiate(48000)?
        .process(0, &mut samples, &[ev(1, 1, 1.)])?;
    assert_eq!(samples[0], [0.; 2]);
    assert_ne!(samples[1], [0.; 2]);
    let dry = samples;
    let mut osc = a.instantiate(48000)?;
    osc.process(0, &mut samples[..512], &[ev(1, 1, 1.)])?;
    let state = osc.checkpoint()?;
    assert!(b.instantiate(48000)?.resume(&state).is_err());
    assert!(a.instantiate(44100)?.resume(&state).is_err());
    let mut resumed = a.instantiate(48000)?;
    resumed.resume(&state)?;
    samples[512..].fill([0.; 2]);
    resumed.process(512, &mut samples[512..], &[])?;
    assert_eq!(samples, dry);
    b.instantiate(48000)?
        .process(0, &mut samples, &[ev(0, 0, 0.), ev(32, 0, 1.)])?;
    assert_eq!(dry[..32], samples[..32]);
    assert_ne!(dry[32], samples[32]);
    Ok(())
}

#[test]
#[ignore = "trusted C++, Rust and Cmajor source builds"]
fn more_languages() -> Result<()> {
    for (text, expected) in [
        (
            include_str!("../../tests/fixtures/processors/width.json"),
            [[1.25, -0.25], [0., 0.]],
        ),
        (
            include_str!("../../tests/fixtures/processors/warm.json"),
            [[0.25, 0.], [0.1875, 0.]],
        ),
        (
            include_str!("../../tests/fixtures/processors/echo.json"),
            [[1., 0.], [0.5, 0.]],
        ),
    ] {
        let spec: Spec = serde_json::from_str(text)?;
        eprintln!("{:?}", spec.language);
        let base = build(&spec)?;
        if spec.language == Language::Cmajor {
            let mut reversed = spec.clone();
            reversed.source = reversed
                .source
                .replace("    output stream float<2> audioOut;", "")
                .replace(
                    "    input stream",
                    "    output stream float<2> audioOut;\n    input stream",
                );
            assert_ne!(reversed.source, spec.source);
            let mut stereo = [[0.25, -0.375], [0.75, 0.5], [0., 0.], [0., 0.]];
            build(&reversed)?.instantiate(44100)?.process(
                0,
                &mut stereo,
                &[ev(1, 0, 0.125), ev(2, 0, 1.)],
            )?;
            assert_eq!(
                stereo,
                [[0.25, -0.375], [0.78125, 0.453125], [0.75, 0.5], [0., 0.]]
            );
        }
        let mut p = base.instantiate(48000)?;
        let mut edit = spec.clone();
        let (before, after) = match spec.language {
            Language::Rust => ("knobs[0] *", "0.5 * knobs[0] *"),
            Language::Cpp => ("side((l-r)/2)", "side((l-r)/4)"),
            Language::Cmajor => ("previous * mix", "previous * (0.5f * mix)"),
            _ => unreachable!(),
        };
        edit.source = edit.source.replace(before, after);
        let revised = build(&edit)?;
        assert_ne!(base.digest(), revised.digest());
        let mut changed = [[1., 0.], [0., 0.]];
        revised.instantiate(48000)?.process(0, &mut changed, &[])?;
        assert_ne!(changed, expected);
        for _ in 0..2 {
            let mut frames = [[1., 0.], [0., 0.]];
            p.process(0, &mut frames, &[])?;
            assert_eq!(frames, expected);
            p.reset()?;
        }
    }
    Ok(())
}

#[test]
fn inspect_is_data_only_and_bad_requests_fail_before_spawn() -> Result<()> {
    let mut s = reed();
    let tools = Toolchain::discover();
    assert!(tools
        .compile(&s, "wrong")
        .err()
        .unwrap()
        .to_string()
        .contains("authorized"));
    for events in [
        vec![ev(0, 33, 0.)],
        vec![ev(0, 1, 2.)],
        vec![ev(1, 0, 30.), ev(0, 0, 50.)],
        vec![ev(0, 1, 0.); 65],
    ] {
        assert!(s.validate_events(&events).is_err());
    }
    let old = s.digest();
    s.latency = 3;
    assert_ne!(s.digest(), old);
    assert!(s.validate().is_err());
    s.latency = 0;
    s.controls[0].name = s.controls[1].name.clone();
    assert!(s.validate().is_err());
    let report = helper(env!("CARGO_BIN_EXE_philoop-render"))
        .args(["processor-inspect", "src/processor/reed.json"])
        .env("PATH", "")
        .output()?;
    assert!(report.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&report.stdout)?["digest"],
        old
    );
    Ok(())
}

fn note(hz: f32, off: u64) -> Vec<Event> {
    vec![ev(0, 0, hz), ev(10, 1, 1.), ev(off, 1, 0.)]
}
fn stage(program: &Program, events: Vec<Event>) -> Result<Stage> {
    Ok(Stage {
        spec: program.spec().clone(),
        artifact: program.archive()?,
        events,
    })
}
fn play(c: &Chain, block: usize) -> Result<Vec<[f32; 2]>> {
    let mut s = c.prepare(&c.inspect()?, block, Output::Manual)?;
    s.play(0, vec![[0, c.frames]], false)?;
    s.pull(c.frames as usize)
}

#[test]
#[ignore = "trusted C and Faust compiler invocations"]
fn revise_replay_and_export() -> Result<()> {
    let a = build(&reed())?;
    let b = build(&fold())?;
    let mut chain = Chain {
        format: "philoop.chain/1".into(),
        rate: 48000,
        frames: 12000,
        chain: vec![
            stage(&a, note(330., 8000))?,
            stage(&b, vec![ev(3000, 0, 0.65)])?,
        ],
    };
    let digest = chain.inspect()?;
    let expected = play(&chain, 128)?;
    assert_eq!(expected, play(&chain, 1)?);
    let mut broken = reed();
    broken.source.push_str(" invalid syntax!");
    assert!(build(&broken).is_err());
    assert_eq!(play(&chain, 64)?, expected);
    let mut other = reed();
    other.source = other.source.replace("1.3f", "0.9f");
    assert!(Program::restore(&other, &a.archive()?).is_err());
    let mut corrupt = a.archive()?;
    corrupt["wasm"] = Value::from("AAAA");
    assert!(Program::verify_archive(&reed(), &corrupt).is_err());
    chain.chain[0] = stage(&build(&other)?, note(330., 8000))?;
    assert!(chain.prepare(&digest, 128, Output::Manual).is_err());
    assert_ne!(play(&chain, 128)?, expected);
    chain.chain[0] = stage(&build(&reed())?, note(330., 8000))?;
    assert_eq!(play(&chain, 128)?, expected);
    let mut bad = fold();
    bad.source = bad.source.replace("drive\"", "x\"");
    assert!(build(&bad).is_err());
    let mut fold_edit = fold();
    fold_edit.source = fold_edit.source.replace("3 * drive", "2 * drive");
    chain.chain[1] = stage(&build(&fold_edit)?, vec![ev(3000, 0, 0.65)])?;
    assert_ne!(play(&chain, 128)?, expected);
    chain.chain[1] = stage(&b, vec![ev(3000, 0, 0.65)])?;
    let digest = chain.inspect()?;
    let mut live = chain.prepare(&digest, 64, Output::Paced)?;
    live.play(0, vec![[0, chain.frames]], false)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while live.status().position < chain.frames
        && Instant::now() < deadline
        && !live.status().failed
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = live.status();
    assert_eq!(status.position, chain.frames);
    assert_eq!(status.capture_dropped, 0);
    let start = status.started_at as usize;
    assert_eq!(&live.capture()[start..start + expected.len()], expected);
    eprintln!("paced 64 {:?}", live.timing());

    let temp = tempfile::tempdir()?;
    let file = temp.path().join("song.json");
    let output = temp.path().join("song.wav");
    fs::write(&file, serde_json::to_vec(&chain)?)?;
    let render = |auth: &str| {
        helper(env!("CARGO_BIN_EXE_philoop-render"))
            .env("PATH", "")
            .env("PHILOOP_FAUST", "missing")
            .args(["processor-render"])
            .arg(&file)
            .args(["--authorize", auth, "--wav"])
            .arg(&output)
            .output()
    };
    assert!(!render("wrong")?.status.success());
    assert!(!output.exists());
    let done = render(&digest)?;
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(!render(&digest)?.status.success());
    assert_eq!(
        Wave::open(&output)?.read(0, expected.len())?,
        expected.as_flattened()
    );
    Ok(())
}

#[test]
#[ignore = "trusted C compiler invocations including intentional guest faults"]
fn trap_and_fuel_are_contained() -> Result<()> {
    for (code, fault) in [
        ("__builtin_trap();", Fault::ProcessorTrap),
        ("volatile int spin=1; while(spin) {}", Fault::ProcessorFuel),
        ("*left=__builtin_nanf(\"\");", Fault::NonFinite),
    ] {
        let mut s = reed();
        s.source=format!("void tick(float hz,const float *k,float *left,float *right) {{ if(k[1]>0) {{ {code} }} }}");
        let p = build(&s)?;
        let mut proc = p.instantiate(48000)?;
        let mut dry = [[1.; 2]; 7];
        assert!(proc.process(0, &mut dry, &[ev(3, 1, 1.)]).is_err());
        assert_eq!(dry, [[0.; 2]; 7]);
        assert!(proc.process(7, &mut dry, &[]).is_err());
        proc.reset()?;
        proc.process(0, &mut dry, &[])?;
        let c = Chain {
            format: "philoop.chain/1".into(),
            rate: 48000,
            frames: 32,
            chain: vec![stage(&p, vec![ev(3, 1, 1.)])?],
        };
        let mut session = c.prepare(&c.inspect()?, 16, Output::Manual)?;
        session.play(0, vec![[0, 32]], false)?;
        assert!(session.pull(16).is_err());
        assert_eq!(session.status().fault, Some(fault));
        assert_eq!(session.status().fault_at, 3);
    }
    Ok(())
}

#[test]
#[ignore = "trusted C and Faust compiler invocations"]
fn chord_edits_jump_stop_and_cost() -> Result<()> {
    let a = build(&reed())?;
    let b = build(&fold())?;
    let make = |block: usize, revised: bool| -> Result<Session> {
        let mut s = Session::new(48000, block, Output::Manual)?;
        let mut edits = vec![
            Edit::Bus {
                id: 0,
                parent: None,
                level: [1.; 2],
            },
            Edit::Insert {
                id: 0,
                effect: Box::new(b.scheduled(
                    48000,
                    if revised {
                        vec![ev(1400, 0, 0.1)]
                    } else {
                        vec![]
                    },
                )?),
            },
        ];
        for (i, f) in [220., 275., 330., 440.].into_iter().enumerate() {
            let id = i as u64 + 1;
            let mut events = note(f, if i == 3 { 45000 } else { 2000 + id * 500 });
            if revised && id == 2 {
                events.insert(2, ev(1500, 0, 277.));
            }
            edits.push(Edit::Bus {
                id,
                parent: Some(0),
                level: [0.3; 2],
            });
            edits.push(Edit::Insert {
                id,
                effect: Box::new(a.scheduled(48000, events)?),
            });
        }
        s.submit(0, 1, edits)?;
        s.play(0, vec![[0, 48000]], false)?;
        Ok(s)
    };
    let mut live = make(128, false)?;
    let mut original = live.pull(1400)?;
    assert!(live
        .submit(
            1,
            2,
            vec![Edit::Schedule {
                id: 0,
                events: vec![ev(4, 0, -1.)]
            }]
        )
        .is_err());
    let mut updated = note(275., 3000);
    updated.insert(2, ev(1500, 0, 277.));
    live.submit(
        1,
        2,
        vec![
            Edit::Schedule {
                id: 2,
                events: updated,
            },
            Edit::Schedule {
                id: 0,
                events: vec![ev(1400, 0, 0.1)],
            },
        ],
    )?;
    original.extend(live.pull(48000 - 1400)?);
    assert_eq!(live.status().applied_at, 1400);
    assert_eq!(original, make(64, true)?.pull(48000)?);
    assert_ne!(original, make(64, false)?.pull(48000)?);
    live.play(0, vec![[0, 48000]], false)?;
    assert_eq!(live.pull(2048)?, original[..2048]);
    assert!(live.status().playing);
    let epoch = live.stop_handle().stop();
    assert_eq!(live.pull(32)?, [[0.; 2]; 32]);
    assert!(live.play(0, vec![[2000, 3000]], false).is_err());
    live.play(epoch, vec![[2000, 3000], [2000, 3000]], false)?;
    let jump = live.pull(2000)?;
    assert_eq!(jump[..1000], jump[1000..]);
    assert!(jump.iter().flatten().any(|&x| x.abs() > 0.01));
    live.play(epoch, vec![[0, 48000]], false)?;
    assert_eq!(live.pull(48000)?, original);
    for block in [1, 32, 128, 512] {
        let mut s = make(block, true)?;
        let begin = Instant::now();
        let y = s.pull(48000)?;
        eprintln!(
            "4 voices + insert block={block}, 48000 frames {:?}",
            begin.elapsed()
        );
        assert_eq!(y, original);
    }
    Ok(())
}
