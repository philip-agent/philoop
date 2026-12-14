//! Opt-in timing measurements with an independently paced output. Capture is
//! observed after the frame returns, so these are upper bounds, not device times.
use super::*;

fn report(name: &str, values: &mut [Duration]) {
    values.sort_unstable();
    let n = values.len();
    let q = |p: usize| values[(n * p).div_ceil(100) - 1].as_secs_f64() * 1000.;
    eprintln!(
        "{name} ms n={n} median={:.3} p95={:.3} p99={:.3} max={:.3}",
        q(50),
        q(95),
        q(99),
        q(100)
    );
}

impl Desktop {
    fn lock(&self) -> thread::JoinHandle<()> {
        let path = self.dir.path().join("test.sqlite");
        let (tx, rx) = std::sync::mpsc::channel();
        let lock = thread::spawn(move || {
            let db = rusqlite::Connection::open(path).unwrap();
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            tx.send(()).unwrap();
            thread::sleep(Duration::from_secs(2));
            db.execute_batch("ROLLBACK").unwrap();
        });
        rx.recv().unwrap();
        lock
    }
    fn until_audio(&mut self, predicate: impl Fn([f32; 2]) -> bool) {
        let start = Instant::now();
        loop {
            let pcm = self.inspect(|s| s.capture());
            if pcm.into_iter().any(&predicate) {
                return;
            }
            self.app.receive();
            self.check();
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "audio timeout {}",
                self.status()
            );
            thread::sleep(Duration::from_micros(200));
        }
    }
}

#[test]
fn stalled_writer_does_not_delay_next_adjustment_stop_or_pending_undo() {
    let mut d = Desktop::open("0", Output::Manual);
    d.space();
    d.pull(128);
    let lock = d.lock();
    let p = d.level(0.5);
    let q = d.level(0.25);
    d.button(p, true);
    d.motion(q);
    d.button(q, false);
    d.pull(128);
    assert_eq!(d.status()["pending"], 1);
    d.button(p, true);
    let sample = d.pull(128)[127];
    assert!((sample[0] - (0.25 + 383. / 96000.) * 0.5).abs() < 1e-6);
    d.button(p, false);
    d.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(d.status()["pending"], 3);
    assert!(d.app.pending());
    let start = Instant::now();
    d.space();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    eprintln!("Stop to first writable silent block {:?}", start.elapsed());
    assert!(!lock.is_finished());
    lock.join().unwrap();
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    assert!(d.app.song.as_ref().unwrap().redo);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
}

#[test]
#[ignore = "release measurements, run alone with --nocapture"]
fn paced_desktop() {
    for size in ["1000", "10000", "50000"] {
        let cold = Instant::now();
        let mut d = Desktop::open(size, Output::Paced);
        eprintln!("events={size} author + verify + open {:?}", cold.elapsed());
        d.app.set_range(Some([0, 4096]));
        d.app.repeat = true;
        let play = Instant::now();
        d.space();
        d.until_audio(|a| a[0] > 0.2);
        eprintln!("Play to PCM {:?}", play.elapsed());
        let mut lock = Some(d.lock());
        let press = Instant::now();
        let p = d.level(0.25);
        let q = d.level(0.6);
        d.button(p, true);
        d.until_audio(|a| a[0] < 0.05);
        eprintln!("first press to PCM {:?}", press.elapsed());
        let motion = Instant::now();
        d.motion(q);
        d.until_audio(|a| a[0] > 0.14);
        eprintln!("first motion to PCM {:?}", motion.elapsed());
        let release = Instant::now();
        d.button(q, false);
        let mut drags = vec![];
        let mut next = vec![];
        let mut stops = vec![];
        let mut saves = vec![];
        let mut ui = vec![];
        for i in 0..24 {
            let start = Instant::now();
            d.button(p, true);
            d.until_audio(|a| a[0] < 0.05);
            next.push(start.elapsed());
            for j in 0..6 {
                let high = j % 2 == 0;
                let start = Instant::now();
                d.motion(if high { q } else { p });
                d.until_audio(|a| if high { a[0] > 0.14 } else { a[0] < 0.05 });
                drags.push(start.elapsed());
                thread::sleep(Duration::from_micros(16667).saturating_sub(start.elapsed()));
            }
            let end = d.level(0.55 + i as f32 / 1000.);
            let up = Instant::now();
            d.button(end, false);
            d.until_audio(|a| a[0] > 0.14);
            if let Some(lock) = lock.take() {
                assert!(!lock.is_finished());
                assert!(d.app.pending());
                let start = Instant::now();
                d.space();
                d.until_audio(|a| a == [0.; 2]);
                stops.push(start.elapsed());
                lock.join().unwrap();
                d.saved();
                eprintln!("2s lock release to saved UI {:?}", release.elapsed());
                d.space();
                d.until_audio(|a| a[0] > 0.14);
            } else {
                d.saved();
                let (saved, shown) = d.app.probes.saved.take().unwrap();
                saves.push(saved.duration_since(up));
                ui.push(shown.duration_since(up));
            }
        }
        for _ in 0..100 {
            let start = Instant::now();
            d.space();
            d.until_audio(|a| a == [0.; 2]);
            stops.push(start.elapsed());
            d.space();
            d.until_audio(|a| a[0] > 0.14);
        }
        d.space();
        report("next press", &mut next);
        report("motion", &mut drags);
        report("Stop", &mut stops);
        report("release to save receipt", &mut saves);
        report("release to UI", &mut ui);
        report("control queue", &mut d.app.probes.queues);
        let status = d.status();
        eprintln!("timing {size} {}", d.inspect(|s| json!(s.timing())));
        eprintln!("final {status}");
        assert_eq!(status["gaps"], 0);
        assert_eq!(status["capture_dropped"], 0);
    }
}

#[test]
#[ignore = "full Night Bloom duration, two CPU loads, no device"]
fn paced_night_bloom() {
    let mut d = Desktop::open("demo", Output::Paced);
    let duration = Duration::from_secs_f64(d.app.song.as_ref().unwrap().frames as f64 / 48000.);
    let started = Instant::now();
    d.space();
    let mut pcm = Vec::with_capacity(d.app.song.as_ref().unwrap().frames as usize + 96000);
    loop {
        let block = d.inspect(|s| s.capture());
        let started_audio = block.iter().any(|a| a[0].abs() > 1e-6);
        pcm.extend(block);
        if started_audio {
            break;
        }
        d.app.receive();
        d.check();
        assert!(started.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_micros(200));
    }
    eprintln!("Night Bloom Play to PCM {:?}", started.elapsed());
    let load = Instant::now();
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(move || cpu_load(load, duration));
        }
        let mut i = 0;
        let mut frames = 0;
        let mut peak = 0f32;
        let mut latest = d.level(0.5);
        d.button(latest, true);
        let mut cost = vec![];
        let mut drain = vec![];
        while load.elapsed() < duration - Duration::from_secs(1) {
            let start = Instant::now();
            latest = d.level(0.5 + 0.3 * (i as f32 / 12.).sin());
            d.motion(latest);
            cost.push(start.elapsed());
            i += 1;
            let before_capture = Instant::now();
            let audio = d.inspect(|s| s.capture());
            drain.push(before_capture.elapsed());
            pcm.extend_from_slice(&audio);
            frames += audio.len();
            for a in audio {
                for v in a {
                    assert!(v.is_finite());
                    peak = peak.max(v.abs())
                }
            }
            d.check();
            thread::sleep(Duration::from_micros(16667).saturating_sub(start.elapsed()));
        }
        d.button(latest, false);
        d.saved();
        d.wait(|a| !a.playing);
        pcm.extend(d.inspect(|s| s.capture()));
        report("dense frame", &mut cost);
        report("dense capture round trip", &mut drain);
        report("dense queue", &mut d.app.probes.queues);
        eprintln!("{frames} captured during drag, peak {peak}");
        let state = d.status();
        let timing = d.inspect(|s| s.timing());
        eprintln!("Night Bloom timing {}", json!(timing));
        let lead = state["started_at"].as_u64().unwrap() as usize;
        let length = d.app.song.as_ref().unwrap().frames as usize;
        let rendered = &pcm[lead..lead + length];
        let silent = rendered
            .as_chunks::<128>()
            .0
            .iter()
            .filter(|b| b.iter().all(|a| *a == [0.; 2]))
            .count();
        eprintln!(
            "captured={} lead={lead} project={length} silent full blocks={silent}",
            pcm.len()
        );
        assert_eq!(state["frame"], length);
        assert_eq!(timing.active_blocks as usize, length.div_ceil(128));
        assert_eq!(
            state["missed"],
            timing.missed_before + timing.missed_process + timing.missed_capture
        );
        assert_eq!(silent, 0);
        assert!(rendered.iter().flatten().all(|v| v.is_finite()));
        eprintln!("Night Bloom final {state}");
        assert!(frames > 1500000 && peak > 0.1);
        assert_eq!(state["capture_dropped"], 0);
        assert_eq!(state["gaps"], 0);
    });
    // Measure shutdown separately from rendering, including the authoring\n    // worker's exit and removal of the disposable workspace.
    let shutdown = Instant::now();
    let worker = d.app.control.as_mut().unwrap().worker.take().unwrap();
    drop(d.app.control.take());
    worker.join().unwrap();
    let native = shutdown.elapsed();
    d.app.bridge.shutdown();
    let bridge = shutdown.elapsed() - native;
    d.dir.close().unwrap();
    eprintln!(
        "shutdown native={native:?} authoring={bridge:?} total={:?}",
        shutdown.elapsed()
    );
}

/// Cross the same 48 kHz / 128-frame sink with and without UI movement and
/// with the same two arithmetic loads. All reference comparisons are *after*
/// output ends. Positive pan of the centered Keys leaves the right channel
/// unchanged, so it serves as a continuous independent reference.
#[test]
#[ignore = "controlled comparison, run alone in a quiet window"]
fn deadline_matrix() {
    for loaded in [false, true] {
        for (song, drag) in [("basic", false), ("demo", false), ("demo", true)] {
            let mut d = Desktop::open(song, Output::Paced);
            let mut reference = d.reference();
            if song == "basic" {
                d.app.order = vec!["all".into(); 3];
                reference = reference.repeat(3);
            }
            let mut pcm = Vec::with_capacity(reference.len() + 96000);
            let mut frames = vec![];
            let mut observer = vec![];
            let mut skipped_ui = 0;
            let duration = Duration::from_secs_f64(reference.len() as f64 / 48000.);
            let label = format!("song={song} move={drag} load={loaded}");
            eprintln!("begin {label}");
            let start = Instant::now();
            thread::scope(|scope| {
                if loaded {
                    for _ in 0..2 {
                        scope.spawn(move || cpu_load(start, duration));
                    }
                }
                d.space();
                let mut next = start;
                let mut count = 0;
                let mut held = false;
                while d.app.playing {
                    assert!(start.elapsed() < duration + Duration::from_secs(10));
                    let t = Instant::now();
                    let pt = d
                        .app
                        .probes
                        .pan
                        .lerp_inside(vec2(0.74 + 0.18 * (count as f32 / 12.).sin(), 0.5));
                    if drag && t.duration_since(start) < duration - Duration::from_millis(300) {
                        if held {
                            d.motion(pt)
                        } else {
                            d.button(pt, true);
                            held = true
                        }
                    } else if held {
                        d.button(pt, false);
                        held = false
                    } else {
                        d.frame(vec![])
                    }
                    frames.push(t.elapsed());
                    let drain = Instant::now();
                    pcm.extend(d.inspect(|s| s.capture()));
                    observer.push(drain.elapsed());
                    d.check();
                    count += 1;
                    let interval = Duration::from_secs_f64(1. / 60.);
                    next += interval;
                    while next < Instant::now() {
                        skipped_ui += 1;
                        next += interval;
                    }
                    thread::sleep(next.saturating_duration_since(Instant::now()));
                }
            });
            let state = d.status();
            let counters = d.inspect(|s| s.timing());
            eprintln!("timing {label} {}", json!(counters));
            assert_eq!(
                state["missed"],
                counters.missed_before + counters.missed_process + counters.missed_capture
            );
            d.saved();
            report("egui frame", &mut frames);
            report("capture round trip", &mut observer);
            report("control wait", &mut d.app.probes.queues);
            let check = Instant::now();
            let edge =
                |samples: &[[f32; 2]]| samples.iter().position(|a| a[1].abs() > 1e-5).unwrap();
            let lead = edge(&pcm) - edge(&reference);
            assert_eq!(state["started_at"], lead);
            assert_eq!(lead % 128, 0);
            let heard = &pcm[lead..lead + reference.len()];
            let mut mismatch = 0;
            let mut changed = 0;
            for (a, b) in heard.iter().zip(reference.iter()) {
                if (a[1] - b[1]).abs() > 2e-6 || !a[1].is_finite() {
                    mismatch += 1
                }
                if (a[0] - b[0]).abs() > 2e-6 {
                    changed += 1
                }
            }
            eprintln!("{label} lead={lead} skipped_ui={skipped_ui} mismatches_right={mismatch} changed_left={changed} comparison={:?} {state}",check.elapsed());
            assert_eq!(mismatch, 0);
            assert_eq!(changed > 0, drag);
            assert_eq!(state["gaps"], 0);
            assert_eq!(state["capture_dropped"], 0);
        }
    }
}

fn cpu_load(start: Instant, duration: Duration) {
    let mut x = 1f64;
    while start.elapsed() < duration {
        for _ in 0..4096 {
            x = (x * 1.35).sin()
        }
        std::hint::black_box(x);
    }
}
