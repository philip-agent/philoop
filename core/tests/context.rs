//! Device-free selection history using only the public session API.
use airlathe_core::session::{
    Delay, Edit, Effect, Hit, Output, Patch, Session, Source, Stop, Voice,
};
use anyhow::Result;
use serde_json::json;
use std::{sync::Arc, time::Instant};

fn bus(id: u64, parent: Option<u64>) -> Edit {
    Edit::Bus {
        id,
        parent,
        level: [1.; 2],
    }
}
fn hit(source: Source, stop: u64) -> Edit {
    Edit::Put(Hit {
        id: 1,
        bus: 0,
        start: 17,
        stop,
        source,
        offset: 0,
        level: [1.; 2],
        fade_in: 0,
        fade_out: 0,
    })
}
fn delay() -> Result<Edit> {
    Ok(Edit::Insert {
        id: 0,
        effect: Box::new(Delay::new(
            vec![(111, [0.75, -0.5]), (1301, [0.5; 2])],
            1_000_000,
            0,
        )?),
    })
}

#[test]
fn correct_patch_history_across_repeats_partial_starts_and_replacement() -> Result<()> {
    let patch = Patch::new(
        json!({
            "nodes":{
                "hz":{"op":"control","value":440,"events":[{"frame":4000,"value":880,"ramp":8000}]},
                "wave":{"op":"sine","hz":"hz"},
                "echo":{"op":"delay","input":"wave","frames":121,"feedback":0.2},
                "filter":{"op":"lowpass","input":"wave","hz":"hz"}
            }, "outputs":["filter","echo"]
        }),
        48000,
        48000,
    )?;
    let mut s = Session::new(48000, 73, Output::Manual)?;
    s.submit(
        0,
        1,
        vec![
            bus(0, None),
            delay()?,
            bus(1, Some(0)),
            Edit::Insert {
                id: 1,
                effect: Box::new(patch),
            },
        ],
    )?;
    s.play(0, vec![[0, 48000]], false)?;
    let all = s.pull(48000)?;
    let visits = vec![[15472, 16720], [5520, 16128], [15472, 16720]];
    s.play_from(0, visits.clone(), false, 0, 15472)?;
    assert_ne!(s.pull(128)?, all[15472..15600]);
    s.play_context_from(0, visits.clone(), true, 1, 8027)?;
    assert_eq!(s.pull(16128 - 8027)?, all[8027..16128]);
    for _ in 0..2 {
        assert_eq!(s.pull(1248)?, all[15472..16720]);
        assert_eq!(s.pull(1248)?, all[15472..16720]);
        assert_eq!(s.pull(16128 - 5520)?, all[5520..16128]);
    }
    // Neither a stale edit nor a partially valid submission can replace the plan.
    assert!(s.submit(0, 2, vec![Edit::Bypass { id: 1 }]).is_err());
    assert!(s
        .submit(1, 2, vec![Edit::Bypass { id: 1 }, Edit::Bypass { id: 88 }])
        .is_err());
    assert_eq!(s.pull(1248)?, all[15472..16720]);
    // A different type of effect must never receive the old checkpoint.
    s.submit(
        1,
        2,
        vec![Edit::Insert {
            id: 1,
            effect: Box::new(Delay::new(vec![], 48000, 0)?),
        }],
    )?;
    s.pull(18000)?;
    s.play_context_from(0, visits, true, 0, 15472)?;
    assert_eq!(s.pull(1248)?, [[0.; 2]; 1248]);
    Ok(())
}

struct Cancel(Stop);
impl Voice for Cancel {
    fn sample(&self, age: u64) -> [f32; 2] {
        if age == 231 {
            self.0.stop();
        }
        [0.25; 2]
    }
}

#[test]
fn cancellation_while_priming_and_epoch_fencing() -> Result<()> {
    let mut s = Session::new(48000, 128, Output::Manual)?;
    let stop = s.stop_handle();
    let voice = Source::Voice(Arc::new(Cancel(stop.clone())));
    s.submit(0, 1, vec![bus(0, None), delay()?, hit(voice, 4096)])?;
    let start =
        |s: &mut Session, epoch| s.play_context_from(epoch, vec![[3000, 5000]], false, 0, 3000);
    assert!(start(&mut s, 0)
        .unwrap_err()
        .to_string()
        .contains("cancelled"));
    assert_eq!(stop.epoch(), 1);
    assert_eq!(s.pull(128)?, [[0.; 2]; 128]);
    assert!(!s.status().playing);
    assert!(start(&mut s, 0).is_err());
    s.pcm(1, vec![[0.5; 2]; 4096])?;
    s.submit(1, 2, vec![hit(Source::Media(1), 4096)])?;
    start(&mut s, 1)?;
    stop.stop(); // after publication, before the render boundary
    assert_eq!(s.pull(128)?, [[0.; 2]; 128]);
    start(&mut s, 2)?;
    assert_eq!(s.pull(1)?, [[1.125, 0.5]]);
    Ok(())
}

struct Unknown;
impl Effect for Unknown {
    fn tick(&mut self, _: u64, x: [f32; 2]) -> [f32; 2] {
        x
    }
    fn reset(&mut self) {}
}
struct Static;
impl Effect for Static {
    fn tick(&mut self, _: u64, _: [f32; 2]) -> [f32; 2] {
        [0.5; 2]
    }
    fn reset(&mut self) {}
    fn clone_stateless(&self) -> Option<Box<dyn Effect>> {
        Some(Box::new(Self))
    }
}

#[test]
fn reject_unsupported_history_and_oversized_requests_before_adoption() -> Result<()> {
    let mut s = Session::new(48000, 128, Output::Manual)?;
    s.submit(
        0,
        1,
        vec![
            bus(0, None),
            delay()?,
            bus(1, Some(0)),
            Edit::Insert {
                id: 1,
                effect: Box::new(Unknown),
            },
        ],
    )?;
    let visit = vec![[500, 1000]];
    assert!(s
        .play_context_from(0, visit.clone(), false, 0, 500)
        .is_err());
    s.play(0, visit.clone(), false)?;
    assert_eq!(s.pull(1)?, [[0.; 2]]);
    s.submit(
        1,
        2,
        vec![Edit::Insert {
            id: 1,
            effect: Box::new(Static),
        }],
    )?;
    s.play_context_from(0, visit, false, 0, 500)?;
    assert_eq!(s.pull(1)?, [[0.875, 0.25]]);
    assert!(s
        .play_context_from(
            0,
            (1..130).map(|i| [2 * i, 2 * i + 1]).collect(),
            false,
            0,
            2
        )
        .is_err());
    assert!(s
        .play_context_from(0, vec![[99_000_000, 99_000_010]], false, 0, 99_000_000)
        .is_err());
    assert_eq!(s.pull(1)?, [[0.875, 0.25]]);
    Ok(())
}

#[test]
fn streamed_media_uses_independent_read_heads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mono.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 44100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..300000 {
        wav.write_sample((i % 3000) as i16)?;
    }
    wav.finalize()?;
    let mut s = Session::new(48000, 128, Output::Manual)?;
    s.wav(1, &path)?;
    s.submit(
        0,
        1,
        vec![bus(0, None), delay()?, hit(Source::Media(1), 300000)],
    )?;
    s.play(0, vec![[0, 300000]], false)?;
    let all = s.pull(262128)?;
    for _ in 0..2 {
        let start = Instant::now();
        s.play_context_from(0, vec![[262000, 262128]], true, 0, 262000)?;
        eprintln!("streamed selection prime {:?}", start.elapsed());
        assert_eq!(s.pull(128)?, all[262000..]);
        assert_eq!(s.pull(128)?, all[262000..]);
    }
    Ok(())
}

// Each request owns just over 33 MiB. Two distinct revisions cannot
// coexist under the 64 MiB limit. No dummy Start should ever be needed.
fn many_starts() -> Vec<[u64; 2]> {
    (1..=120).map(|i| [2 * i, 2 * i + 1]).collect()
}
fn large_delay(output: Output) -> Result<Session> {
    let mut s = Session::new(48000, 128, output)?;
    s.pcm(1, vec![[0.5; 2]; 48000])?;
    s.submit(
        0,
        1,
        vec![
            bus(0, None),
            hit(Source::Media(1), 48000),
            Edit::Insert {
                id: 0,
                effect: Box::new(Delay::new(vec![(36000, [0.5; 2])], 100000, 0)?),
            },
        ],
    )?;
    Ok(s)
}
fn gain(value: f32) -> Edit {
    Edit::Level {
        id: 0,
        level: [value; 2],
        ramp: 0,
    }
}

#[test]
fn completed_stopped_and_stale_routes_reclaim_history_without_another_start() -> Result<()> {
    let mut s = large_delay(Output::Manual)?;
    let stop = s.stop_handle();
    let launch =
        |s: &mut Session, repeat| s.play_context_from(stop.epoch(), many_starts(), repeat, 0, 2);
    launch(&mut s, false)?;
    let original = s.pull(120)?;
    assert_eq!(original[119], [0.5; 2]);
    assert!(!s.status().playing);
    stop.stop();
    assert_eq!(s.pull(128)?, [[0.; 2]; 128]);
    // Natural end alone, early Stop, then a start fenced before claim.
    for revision in 2..=6 {
        let level = 1.0 / revision as f32;
        s.submit(revision - 1, revision, vec![gain(level)])?;
        assert_eq!(s.pull(128)?, [[0.; 2]; 128]);
        launch(&mut s, revision == 3)?;
        if revision == 4 {
            stop.stop();
            assert_eq!(s.pull(128)?, [[0.; 2]; 128]);
            continue;
        }
        let expected = original
            .iter()
            .map(|x| x.map(|v| v * level))
            .collect::<Vec<_>>();
        if revision == 3 {
            assert_eq!(s.pull(35)?, expected[..35]);
            stop.stop();
            assert_eq!(s.pull(128)?, [[0.; 2]; 128]);
        } else {
            assert_eq!(s.pull(120)?, expected);
            assert!(!s.status().playing);
            // A new start in this same revision can still reuse its cache.
            launch(&mut s, false)?;
            assert_eq!(s.pull(120)?, expected);
        }
    }
    s.submit(
        6,
        7,
        vec![Edit::Insert {
            id: 0,
            effect: Box::new(Delay::new(vec![(71000, [1.; 2])], 100000, 0)?),
        }],
    )?;
    assert!(launch(&mut s, false)
        .unwrap_err()
        .to_string()
        .contains("exceeds budget"));
    Ok(())
}

#[test]
fn active_repeats_keep_their_reservation_until_stopped() -> Result<()> {
    let mut s = large_delay(Output::Manual)?;
    s.play_context_from(0, many_starts(), true, 0, 2)?;
    let before = s.pull(120)?;
    s.submit(1, 2, vec![gain(0.5)])?;
    let expected = before
        .iter()
        .map(|x| x.map(|v| v * 0.5))
        .collect::<Vec<_>>();
    for _ in 0..2 {
        let err = s
            .play_context_from(0, many_starts(), false, 0, 2)
            .unwrap_err();
        assert!(err.to_string().contains("still active"), "{err}");
        assert_eq!(s.pull(120)?, expected);
    }
    let epoch = s.stop_handle().stop();
    assert_eq!(s.pull(1)?, [[0.; 2]]);
    s.play_context_from(epoch, many_starts(), false, 0, 2)?;
    assert_eq!(s.pull(120)?, expected);
    Ok(())
}

#[test]
fn paced_route_retires_after_completion_and_before_a_stop_restart() -> Result<()> {
    let mut s = large_delay(Output::Paced)?;
    let stop = s.stop_handle();
    let wait = |s: &Session, predicate: fn(airlathe_core::session::Status) -> bool| {
        let start = Instant::now();
        loop {
            let state = s.status();
            assert!(!state.failed && start.elapsed().as_secs() < 5, "{state:?}");
            if predicate(state) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    s.play_context_from(0, many_starts(), false, 0, 2)?;
    wait(&s, |state| !state.playing && state.position == 241);
    s.submit(1, 2, vec![gain(0.5)])?;
    let mut extended = many_starts();
    extended[0][1] = 480000;
    s.play_context_from(0, extended, false, 0, 2)?;
    wait(&s, |state| state.playing && state.revision == 2);
    stop.stop();
    wait(&s, |state| !state.playing && state.epoch == 1);
    s.submit(2, 3, vec![gain(0.25)])?;
    s.play_context_from(1, many_starts(), false, 0, 2)?;
    wait(&s, |state| {
        !state.playing && state.position == 241 && state.revision == 3
    });
    let start = s.status().started_at as usize;
    let samples = s.capture();
    assert_eq!(samples[start + 119], [0.125; 2]);
    Ok(())
}
