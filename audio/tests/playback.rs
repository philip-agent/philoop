//! Device-free contract tests for the public Rust session.
use anyhow::Result;
use philoop_engine::session::*;
use std::{
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

fn bus(id: u64) -> Edit {
    Edit::Bus {
        id,
        parent: None,
        level: [1.; 2],
    }
}
fn trim(id: u64, level: [f32; 2], ramp: u32) -> Edit {
    Edit::Level { id, level, ramp }
}
fn hit(id: u64, bus: u64, start: u64, stop: u64, source: Source) -> Hit {
    Hit {
        id,
        bus,
        start,
        stop,
        source,
        level: [1.; 2],
        offset: 0,
        fade_in: 0,
        fade_out: 0,
        release: 0,
    }
}
struct Clock;
impl Voice for Clock {
    fn sample(&self, age: u64) -> [f32; 2] {
        [1., (age + 1) as f32 / 1024.]
    }
}
fn voice(id: u64, bus: u64, start: u64, stop: u64) -> Edit {
    Edit::Put(hit(id, bus, start, stop, Source::Voice(Arc::new(Clock))))
}
fn manual() -> Result<Session> {
    Session::new(48000, 128, Output::Manual)
}

#[test]
fn independent_bed_and_delay_are_bit_identical_through_overlapping_edits() -> Result<()> {
    let mut sessions = [manual()?, manual()?];
    for s in &mut sessions {
        s.submit(
            0,
            1,
            vec![
                bus(1),
                bus(2),
                trim(1, [0., 1.], 0),
                trim(2, [1., 0.], 0),
                Edit::Insert {
                    id: 1,
                    effect: Box::new(Delay::new(vec![(31, [1., 0.7])], 1024, 0)?),
                },
                voice(1, 1, 0, 350),
                voice(2, 2, 200, 210),
            ],
        )?;
        s.play(0, vec![[0, 1024]], false)?;
        s.pull(128)?;
    }
    let [mut subject, mut control] = sessions;
    subject.submit(
        1,
        2,
        vec![
            voice(2, 2, 260, 268),
            voice(3, 2, 265, 275),
            trim(2, [0.5, 0.], 8),
        ],
    )?;
    let mut samples = subject.pull(144)?;
    assert_eq!(subject.status().applied_at, 128);
    subject.submit(2, 3, vec![Edit::Remove(3), trim(2, [0.25, 0.], 64)])?;
    samples.extend(subject.pull(256)?);
    for (i, (sample, reference)) in samples.iter().zip(control.pull(samples.len())?).enumerate() {
        let pos = i + 128;
        assert_eq!(sample[1].to_bits(), reference[1].to_bits(), "frame {pos}");
        let count = u8::from((260..268).contains(&pos)) + u8::from((265..272).contains(&pos));
        assert_eq!(sample[0], count as f32 * 0.5, "frame {pos}");
    }
    assert_ne!(samples[350 - 128][1], 0.);
    Ok(())
}

#[test]
fn interrupted_ramp_starts_from_last_sample_and_rejection_is_atomic() -> Result<()> {
    let mut s = manual()?;
    s.pcm(1, vec![[1.; 2]; 32])?;
    s.submit(
        0,
        10,
        vec![bus(9), Edit::Put(hit(1, 9, 0, 32, Source::Media(1)))],
    )?;
    s.play(0, vec![[0, 32]], false)?;
    s.submit(10, 11, vec![trim(9, [0., 0.5], 4)])?;
    assert_eq!(s.status().revision, 0);
    assert!(s.submit(0, 12, vec![Edit::Remove(1)]).is_err());
    assert_eq!(s.pull(2)?, [[0.75, 0.875], [0.5, 0.75]]);
    assert_eq!(s.status().revision, 11);
    assert!(s
        .submit(11, 12, vec![Edit::Remove(1), trim(999, [0.; 2], 0)])
        .is_err());
    assert!(s.submit(10, 12, vec![trim(9, [0.; 2], 0)]).is_err());
    s.submit(11, 12, vec![trim(9, [1., 0.], 2)])?;
    assert_eq!(s.status().revision, 11);
    assert_eq!(s.pull(3)?, [[0.75, 0.375], [1., 0.], [1., 0.]]);
    assert_eq!(s.status().revision, 12);
    assert_eq!(s.status().applied_at, 2);
    Ok(())
}

#[test]
fn visits_cut_at_exact_frames_and_stop_fences_every_queued_start() -> Result<()> {
    let stop = Stop::default();
    let old = stop.epoch();
    let current = stop.stop();
    let mut s = Session::with_stop(48000, 128, Output::Manual, stop.clone())?;
    s.submit(0, 1, vec![bus(1), voice(1, 1, 0, 512)])?;
    assert!(s.play(old, vec![[0, 10]], true).is_err());
    s.play_from(current, vec![[1, 4], [9, 11]], true, 1, 10)?;
    assert!(s.status().starting);
    let samples = s.pull(5)?;
    assert_eq!(
        samples.iter().map(|s| s[1] * 1024.).collect::<Vec<_>>(),
        [11., 2., 3., 4., 10.]
    );
    let a = s.status();
    assert_eq!((a.visit, a.position, a.iteration, a.clock), (1, 10, 1, 5));
    s.set_repeat(current, false)?;
    assert_eq!(s.pull(2)?, [[1., 11. / 1024.], [0.; 2]]);
    assert!(!s.status().playing);
    for _ in 0..128 {
        s.play(current, vec![[0, 64]], true)?;
    }
    assert!(s.play(current, vec![[0, 64]], true).is_err());
    let next = stop.stop();
    assert_eq!(s.pull(256)?, [[0.; 2]; 256]);
    assert!(!s.status().playing && !s.status().starting);
    s.submit(1, 2, vec![trim(1, [1.; 2], 0)])?;
    assert_eq!(s.pull(1)?, [[0.; 2]]);
    s.play(next, vec![[4, 6]], false)?;
    assert_eq!(s.pull(1)?, [[1., 5. / 1024.]]);
    assert_eq!(s.status().clock, 265);
    Ok(())
}

fn wav(path: &std::path::Path, len: u64) -> Result<()> {
    let mut out = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for i in 0..len {
        out.write_sample((i + 1) as f32)?;
    }
    out.finalize()?;
    Ok(())
}

#[test]
fn wav_offset_zero_extension_and_tail_preserve_other_source_and_clock() -> Result<()> {
    for len in [9, 270001] {
        let root = tempfile::tempdir()?;
        let path = root.path().join("source.wav");
        wav(&path, len)?;
        let mut s = manual()?;
        assert_eq!(s.wav(8, &path)?, len);
        std::fs::remove_file(&path)?;
        let mut clip = hit(1, 2, 0, 4, Source::Media(8));
        clip.offset = len - 3;
        clip.level = [1., 0.];
        s.submit(
            0,
            1,
            vec![
                bus(2),
                bus(3),
                Edit::Put(clip.clone()),
                voice(2, 3, 0, 400),
                trim(3, [0., 1.], 0),
                Edit::Insert {
                    id: 2,
                    effect: Box::new(Delay::new(vec![(4, [0.5; 2])], 400, 0)?),
                },
            ],
        )?;
        s.play(0, vec![[0, 400]], false)?;
        let first = s.pull(4)?;
        assert_eq!(first[2][0], len as f32);
        assert_eq!(first[3][0], 0.);
        clip.stop = 300;
        s.submit(1, 2, vec![Edit::Put(clip)])?;
        let after = s.pull(396)?;
        assert_eq!(after[2][0], len as f32 * 0.5);
        assert!(after[3..].iter().all(|x| x[0] == 0.));
        assert_eq!(after.last().unwrap()[1], 400. / 1024.);
        assert_eq!(
            (s.status().clock, s.status().position, s.status().gaps),
            (400, 400, 0)
        );
    }
    Ok(())
}

#[test]
fn streamed_seek_visit_prefetch_and_moved_interval() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("source.wav");
    wav(&path, 300000)?;
    let mut s = manual()?;
    s.wav(1, &path)?;
    let mut clip = hit(7, 1, 0, 299000, Source::Media(1));
    clip.offset = 33;
    s.submit(0, 1, vec![bus(1), Edit::Put(clip.clone())])?;
    s.play_from(0, vec![[0, 66000], [290000, 291000]], true, 0, 4095)?;
    let pcm = s.pull(64000)?;
    for (i, x) in pcm.iter().enumerate() {
        let p = i + 4095;
        let frame = if p < 66000 {
            p
        } else if p < 67000 {
            290000 + p - 66000
        } else {
            p - 67000
        };
        assert_eq!(*x, [(frame + 34) as f32; 2]);
    }
    clip.start = 1095;
    clip.offset = 64;
    clip.fade_in = 3;
    s.submit(1, 2, vec![Edit::Put(clip)])?;
    assert_eq!(s.pull(3)?, [[0.; 2], [33.; 2], [67.; 2]]);
    assert!(s
        .play(
            0,
            (0..6).map(|i| [i * 20000, i * 20000 + 10000]).collect(),
            false
        )
        .is_err());
    assert_eq!(s.pull(1)?, [[68.; 2]]);
    Ok(())
}

#[test]
fn peak_admission_and_random_moves_match_direct_evaluation() -> Result<()> {
    let mut s = manual()?;
    s.submit(0, 1, vec![bus(1)])?;
    assert!(s
        .submit(1, 2, (0..513).map(|id| voice(id, 1, 0, 1)).collect())
        .is_err());
    let mut spans = std::collections::BTreeMap::new();
    let mut seed = 87654_u64;
    for revision in 2..101 {
        let mut ops = vec![];
        for _ in 0..71 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let id = (seed >> 19) % 320;
            if seed.is_multiple_of(4) && spans.remove(&id).is_some() {
                ops.push(Edit::Remove(id));
                continue;
            }
            let a = (seed >> 12) % 256;
            let b = a + 1 + (seed >> 37) % 21;
            spans.insert(id, (a, b));
            ops.push(voice(id, 1, a, b));
        }
        s.submit(revision - 1, revision, ops)?;
        s.play(0, vec![[0, 256]], false)?;
        for (pos, x) in s.pull(256)?.iter().enumerate() {
            assert_eq!(
                x[0],
                spans
                    .values()
                    .filter(|&&(a, b)| (a..b).contains(&(pos as u64)))
                    .count() as f32
            );
        }
    }
    Ok(())
}

fn wait(s: &Session, test: impl Fn(Status) -> bool) {
    let start = Instant::now();
    while !test(s.status()) {
        assert!(start.elapsed() < Duration::from_secs(3), "{:?}", s.status());
        thread::sleep(Duration::from_millis(1));
    }
}

struct Retire(mpsc::Sender<()>, mpsc::Receiver<()>);
impl Drop for Retire {
    fn drop(&mut self) {
        self.0.send(()).unwrap();
        self.1.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
impl Effect for Retire {
    fn tick(&mut self, _: u64, x: [f32; 2]) -> [f32; 2] {
        x
    }
    fn reset(&mut self) {}
}

#[test]
fn stalled_retirement_cannot_block_render_or_stop() -> Result<()> {
    let (entered, signal) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let mut s = Session::new(48000, 128, Output::Paced)?;
    let stop = s.stop_handle();
    s.submit(
        0,
        1,
        vec![
            bus(1),
            voice(1, 1, 0, 48000),
            Edit::Insert {
                id: 1,
                effect: Box::new(Retire(entered, gate)),
            },
        ],
    )?;
    s.play(0, vec![[0, 48000]], true)?;
    wait(&s, |x| x.playing);
    s.submit(1, 2, vec![Edit::Bypass { id: 1 }])?;
    wait(&s, |x| x.revision == 2);
    s.capture();
    let owner = thread::spawn(move || {
        s.submit(2, 3, vec![trim(1, [0.1; 2], 1)]).unwrap();
        s
    });
    signal.recv_timeout(Duration::from_secs(2))?;
    thread::sleep(Duration::from_millis(25));
    let epoch = stop.stop();
    thread::sleep(Duration::from_millis(45));
    release.send(())?;
    let mut s = owner.join().unwrap();
    let out = s.capture();
    let timing = s.timing();
    assert!(
        timing.active_blocks > 0 && timing.process_ns > 0 && timing.blocks >= timing.active_blocks
    );
    assert_eq!(
        timing.missed_before + timing.missed_process + timing.missed_capture,
        s.status().misses
    );
    assert!(out.iter().any(|x| x[0] == 1.));
    let silent = out.iter().position(|x| x[0] == 0.).unwrap();
    assert_eq!(silent % 128, 0);
    assert!(out[silent..].iter().all(|x| *x == [0.; 2]));
    assert!(out.len() >= silent + 128);
    assert_eq!(s.status().epoch, epoch);
    assert!(!s.status().playing);
    Ok(())
}

#[test]
fn streamed_endpoints_snap_and_tiny_rates_seek_without_wrapping() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("ramp.wav");
    wav(&path, 270003)?;
    let mut s = manual()?;
    s.wav(1, &path)?;
    s.submit(0, 1, vec![bus(1)])?;
    for (revision, (speed, offset, start, value)) in (1..).zip([
        (1.0_f64.next_up(), 0, 270002, 270003.),
        (-1.0_f64.next_up(), 270002, 270002, 1.),
        (2.0_f64.powi(-64), 4, u64::MAX - 1, 6.),
        (0., u64::MAX, u64::MAX - 1, 0.),
    ]) {
        let mut clip = hit(1, 1, 0, u64::MAX, Source::Varispeed { media: 1, speed });
        clip.offset = offset;
        s.submit(revision, revision + 1, vec![Edit::Put(clip)])?;
        s.play(0, vec![[start, u64::MAX]], false)?;
        assert_eq!(s.pull(2)?, [[value; 2], [0.; 2]]);
        assert_eq!(s.status().fault, None);
    }
    Ok(())
}

#[test]
fn simultaneous_streams_follow_project_age_across_edits_jumps_and_stop() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("ramp.wav");
    wav(&path, 300000)?;
    let mut s = Session::new(48000, 4096, Output::Manual)?;
    s.wav(1, &path)?;
    let clip = |id, start, offset, speed| {
        let mut h = hit(id, id, start, 120000, Source::Varispeed { media: 1, speed });
        h.offset = offset;
        Edit::Put(h)
    };
    let bed = clip(2, 0, 4095, 0.125);
    s.submit(
        0,
        1,
        vec![
            bus(1),
            bus(2),
            trim(1, [1., 0.], 0),
            trim(2, [0., 1.], 0),
            clip(1, 0, 3, 8.5),
            bed,
        ],
    )?;
    let visits = vec![[0, 24000], [90000, 90003]];
    s.play_from(0, visits.clone(), true, 0, 4095)?;
    for (age, x) in (4095..16383).zip(s.pull(12288)?) {
        assert_eq!(x, [4. + age as f32 * 8.5, 4096. + age as f32 * 0.125]);
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(s.submit(1, 2, vec![clip(1, 0, 0, bad)]).is_err());
    }
    s.submit(
        1,
        2,
        vec![clip(1, 1023, 250000, -2.5), trim(1, [0.5, 0.], 4)],
    )?;
    let positions = (16383..24000).chain(90000..90003).chain(0..1025);
    for (i, (pos, x)) in positions.zip(s.pull(8645)?).enumerate() {
        let level = 1. - (i + 1).min(4) as f32 / 8.;
        let l = if pos < 1023 {
            0.
        } else {
            (250001. - (pos - 1023) as f32 * 2.5) * level
        };
        assert_eq!(x, [l, 4096. + pos as f32 * 0.125], "frame {pos}");
    }
    assert_eq!(s.status().iteration, 1);
    assert_eq!(s.status().applied_at, 12288);
    s.play_from(0, visits.clone(), true, 0, 12345)?;
    let epoch = s.stop_handle().stop();
    assert_eq!(s.pull(4)?, [[0.; 2]; 4]);
    s.submit(2, 3, vec![clip(1, 0, 2, 0.)])?;
    s.play_from(epoch, visits, true, 1, 90002)?;
    assert_eq!(s.pull(2)?, [[1.5, 4096. + 90002. * 0.125], [1.5, 4096.]]);
    assert_eq!((s.status().gaps, s.status().fault), (0, None));
    Ok(())
}

#[test]
fn cut_short_wav_is_not_treated_as_zero_extension() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("short.wav");
    wav(&path, 265000)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)?
        .set_len(512)?;
    let mut s = manual()?;
    assert!(s.wav(7, &path).is_err());
    s.pcm(7, vec![[0.25, 0.5]])?;
    Ok(())
}

#[test]
fn invalid_signals_cannot_be_hidden_by_an_insert() -> Result<()> {
    use serde_json::json;
    for overflow in ["patch", "event", "sum"] {
        let mut s = manual()?;
        let mut edits = vec![
            bus(1),
            Edit::Bus {
                id: 2,
                parent: Some(1),
                level: [1.; 2],
            },
            Edit::Insert {
                id: 1,
                effect: Box::new(Patch::new(
                    json!({
                        "nodes":{"fixed":{"op":"control","value":0.25}},
                        "outputs":["fixed"]
                    }),
                    48000,
                    32,
                )?),
            },
        ];
        if overflow == "patch" {
            edits.push(Edit::Insert {
                id: 2,
                effect: Box::new(Patch::new(
                    json!({
                        "nodes":{"big":{"op":"control","value":1e30},
                                 "bad":{"op":"mul","a":"big","b":"big"}},
                        "outputs":["bad"]
                    }),
                    48000,
                    32,
                )?),
            });
        } else {
            s.pcm(1, vec![[f32::MAX; 2]; 32])?;
            let mut event = hit(1, 1, 0, 32, Source::Media(1));
            if overflow == "event" {
                event.level = [2.; 2];
            } else {
                edits.push(Edit::Put(hit(2, 1, 0, 32, Source::Media(1))));
            }
            edits.push(Edit::Put(event));
        }
        s.submit(0, 1, edits)?;
        s.play(0, vec![[0, 32]], false)?;
        assert!(s.pull(16).is_err(), "{overflow}");
        let a = s.status();
        assert!(a.failed && !a.playing);
        assert_eq!(
            (a.fault, a.fault_at, a.position, a.gaps),
            (Some(Fault::NonFinite), 0, 0, 16)
        );
    }
    Ok(())
}

#[test]
fn delay_fade_reaches_zero_even_with_only_one_frame() -> Result<()> {
    for (fade, expected) in [
        (0, [1., 2., 2., 2., 0., 0.]),
        (1, [1., 2., 2., 0., 0., 0.]),
        (2, [1., 2., 2., 0., 0., 0.]),
        (3, [1., 2., 1., 0., 0., 0.]),
    ] {
        let mut delay = Delay::new(vec![(1, [1.; 2])], 4, fade)?;
        for (i, x) in expected.into_iter().enumerate() {
            assert_eq!(delay.tick(i as u64, [1.; 2]), [x; 2]);
        }
    }
    Ok(())
}

#[test]
fn contiguous_wrap_keeps_history_and_discontinuity_resets_it() -> Result<()> {
    let mut s = manual()?;
    s.pcm(1, vec![[1.; 2]; 4])?;
    s.submit(
        0,
        1,
        vec![
            bus(1),
            Edit::Put(hit(1, 1, 0, 4, Source::Media(1))),
            Edit::Insert {
                id: 1,
                effect: Box::new(Delay::new(vec![(1, [1.; 2])], 4, 0)?),
            },
        ],
    )?;
    s.play(0, vec![[2, 4], [0, 2]], true)?;
    assert_eq!(s.pull(5)?, [[1.; 2], [2.; 2], [1.; 2], [2.; 2], [2.; 2]]);
    assert_eq!(s.status().iteration, 1);
    Ok(())
}

#[test]
fn nonfinite_kernel_reports_first_bad_output_and_latches_failure() -> Result<()> {
    struct Invalid;
    impl Voice for Invalid {
        fn sample(&self, _: u64) -> [f32; 2] {
            [f32::NAN; 2]
        }
    }
    let mut s = manual()?;
    s.submit(
        0,
        1,
        vec![
            bus(1),
            Edit::Put(hit(1, 1, 7, 20, Source::Voice(Arc::new(Invalid)))),
        ],
    )?;
    s.play(0, vec![[4, 20]], false)?;
    assert!(s.pull(16).is_err());
    let state = s.status();
    assert_eq!(state.fault, Some(Fault::NonFinite));
    assert_eq!((state.fault_at, state.position, state.gaps), (3, 7, 13));
    assert!(s.play(0, vec![[0, 1]], false).is_err());
    Ok(())
}

fn meter(id: u64) -> Edit {
    Edit::Meter { id }
}
/// The loudest sample on each side.
fn loudest(audio: impl IntoIterator<Item = [f32; 2]>) -> [f32; 2] {
    audio
        .into_iter()
        .fold([0.; 2], |p, x| [p[0].max(x[0].abs()), p[1].max(x[1].abs())])
}

#[test]
fn a_metered_bus_reports_its_exact_peak_after_its_insert_and_level() -> Result<()> {
    // Loud for 256 frames, then quiet. Dyadic values keep every step exact.
    let x: Vec<[f32; 2]> = (0..512)
        .map(|i| {
            let [a, b] = if i < 256 { [0.5, 0.75] } else { [0.125, 0.25] };
            let sign = if i % 3 == 0 { -1. } else { 1. };
            [
                sign * a * (i % 4 + 1) as f32 / 4.,
                -sign * b * (i % 2 + 1) as f32 / 2.,
            ]
        })
        .collect();
    // Bus 2 echoes half its input three frames later, then its level and
    // that of its parent, bus 1, apply. Bus 3 has no meter.
    let two = |n: usize| {
        let echo = |c: usize| if n >= 3 { 0.5 * x[n - 3][c] } else { 0. };
        [x[n][0] + echo(0), (x[n][1] + echo(1)) * 0.5]
    };
    let one = |n: usize| {
        let y = two(n);
        [y[0] * 0.5, y[1] * 0.25]
    };
    let mut s = manual()?;
    let stop = s.stop_handle();
    s.pcm(1, x.clone())?;
    s.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [0.5, 0.25],
            },
            Edit::Bus {
                id: 2,
                parent: Some(1),
                level: [1., 0.5],
            },
            bus(3),
            Edit::Insert {
                id: 2,
                effect: Box::new(Delay::new(vec![(3, [0.5; 2])], u64::MAX, 0)?),
            },
            meter(1),
            meter(2),
            Edit::Put(hit(1, 2, 0, 512, Source::Media(1))),
            voice(2, 3, 300, 320),
        ],
    )?;
    s.play(0, vec![[0, 1024]], false)?;
    let loud = s.pull(256)?;
    // Bus 1 is all the output hears until bus 3 plays.
    assert_eq!(loud, (0..256).map(one).collect::<Vec<_>>());
    let peaks = s.peaks();
    assert_eq!(peaks.keys().copied().collect::<Vec<_>>(), [1, 2]);
    assert_eq!(peaks[&1], loudest(loud));
    assert_eq!(peaks[&2], loudest((0..256).map(two)));
    assert_eq!(peaks[&2], [0.625, 0.46875]);
    // Reading starts each meter over.
    assert!(s.peaks().values().all(|p| *p == [0.; 2]));
    // The quiet half alone, though bus 3 plays over it.
    let quiet = s.pull(256)?;
    assert_ne!(loudest(quiet), loudest((256..512).map(one)));
    let next = s.peaks();
    assert_eq!(next[&1], loudest((256..512).map(one)));
    assert_eq!(next[&2], loudest((256..512).map(two)));
    assert!(next[&2][0] < peaks[&2][0] && next[&2][1] < peaks[&2][1]);
    // Stopped, nothing is measured.
    stop.stop();
    s.pull(128)?;
    assert!(s.peaks().values().all(|p| *p == [0.; 2]));
    Ok(())
}

#[test]
fn metering_changes_no_sample_and_unmetered_buses_report_nothing() -> Result<()> {
    let open = |metered: bool| -> Result<Session> {
        let mut s = manual()?;
        let x = (0..4096).map(|i| [((i % 97) as f32 - 48.) / 61., (i % 31) as f32 / 37.]);
        s.pcm(1, x.collect())?;
        let mut edits = vec![
            bus(1),
            Edit::Bus {
                id: 2,
                parent: Some(1),
                level: [0.7, 0.3],
            },
            Edit::Bus {
                id: 3,
                parent: Some(1),
                level: [0.9; 2],
            },
            bus(4),
            Edit::Insert {
                id: 2,
                effect: Box::new(Delay::new(vec![(31, [0.6, 0.2])], u64::MAX, 0)?),
            },
            Edit::Put(hit(1, 2, 0, 4096, Source::Media(1))),
            Edit::Put(hit(
                2,
                3,
                100,
                2000,
                Source::Varispeed {
                    media: 1,
                    speed: 0.75,
                },
            )),
            voice(3, 4, 500, 3000),
        ];
        if metered {
            edits.extend([1, 2, 3, 4].map(meter));
        }
        s.submit(0, 1, edits)?;
        Ok(s)
    };
    let mut runs = vec![];
    for metered in [true, false] {
        let mut s = open(metered)?;
        s.play(0, vec![[0, 4096]], true)?;
        let mut out = s.pull(700)?;
        // A ramp and a new note mid-block, a seek into a second visit and
        // Repeat wrapping back to the first.
        s.submit(1, 2, vec![trim(2, [0.1, 0.9], 50), voice(4, 3, 900, 1200)])?;
        out.extend(s.pull(333)?);
        s.play_from(0, vec![[0, 2048], [3000, 4096]], true, 1, 3500)?;
        out.extend(s.pull(3000)?);
        runs.push((out, s.peaks()));
    }
    let (plain, none) = runs.pop().unwrap();
    let (metered, peaks) = runs.pop().unwrap();
    // Bit for bit, signed zeros included.
    assert_eq!(metered.len(), plain.len());
    for (i, (a, b)) in metered.iter().zip(&plain).enumerate() {
        assert_eq!(a.map(f32::to_bits), b.map(f32::to_bits), "frame {i}");
    }
    assert!(none.is_empty());
    assert_eq!(peaks.keys().copied().collect::<Vec<_>>(), [1, 2, 3, 4]);
    assert!(peaks.values().all(|p| p[0] > 0. && p[1] > 0.));
    // An unknown bus rejects the whole revision.
    let mut s = open(false)?;
    assert!(s.submit(1, 2, vec![meter(2), meter(99)]).is_err());
    assert!(s.peaks().is_empty());
    // A bus can be metered as it is created, or later.
    s.submit(
        1,
        2,
        vec![
            Edit::Bus {
                id: 5,
                parent: Some(1),
                level: [1.; 2],
            },
            meter(5),
            meter(2),
        ],
    )?;
    assert_eq!(s.peaks().into_keys().collect::<Vec<_>>(), [2, 5]);
    Ok(())
}

#[test]
fn paced_output_hands_out_peaks_while_it_plays() -> Result<()> {
    let mut s = Session::new(48000, 128, Output::Paced)?;
    s.pcm(1, vec![[0.25, -0.5]; 48000])?;
    s.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [0.5, 1.],
            },
            meter(1),
            Edit::Put(hit(1, 1, 0, 48000, Source::Media(1))),
        ],
    )?;
    s.play(0, vec![[0, 48000]], true)?;
    wait(&s, |x| x.playing && x.clock > x.started_at + 1024);
    let start = Instant::now();
    while s.peaks()[&1] != [0.125, 0.5] {
        assert!(start.elapsed() < Duration::from_secs(3), "no peaks");
        thread::sleep(Duration::from_millis(1));
    }
    // Once stopped, nothing more is measured.
    s.stop_handle().stop();
    wait(&s, |x| !x.playing);
    s.peaks();
    thread::sleep(Duration::from_millis(20));
    assert_eq!(s.peaks()[&1], [0.; 2]);
    Ok(())
}

#[test]
#[ignore = "release pressure test with about 260 MiB of temporary WAV and decoded data"]
fn simultaneous_streams() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cold = Instant::now();
    let mut s = Session::new(48000, 128, Output::Paced)?;
    let mut edits = vec![bus(1)];
    for id in 0..86 {
        let path = root.path().join(format!("{id}.wav"));
        wav(&path, 262145 + id)?;
        s.wav(id, &path)?;
        std::fs::remove_file(&path)?;
        let mut h = hit(id, 1, 0, 200000, Source::Media(id));
        h.offset = id;
        edits.push(Edit::Put(h));
    }
    s.submit(0, 1, edits)?;
    let prep = cold.elapsed();
    let t = Instant::now();
    s.play(0, vec![[0, 48000]], true)?;
    wait(&s, |a| a.playing || a.failed);
    let launch = t.elapsed();
    let mut first = s.status();
    let mut frames = Vec::new();
    while first.iteration < 2 && !first.failed && t.elapsed() < Duration::from_secs(4) {
        thread::sleep(Duration::from_millis(10));
        frames.extend(s.capture());
        first = s.status();
    }
    eprintln!("86 streams, fixture + prepare {prep:?}, launch {launch:?}, status {first:?}");
    assert!(!first.failed && first.gaps == 0 && first.iteration >= 2 && first.capture_dropped == 0);
    for (i, x) in frames[first.started_at as usize..].iter().enumerate() {
        assert_eq!(
            *x,
            [(86 * (i % 48000 + 1) + 85 * 43) as f32; 2],
            "frame {i}"
        );
    }
    Ok(())
}
