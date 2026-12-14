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
