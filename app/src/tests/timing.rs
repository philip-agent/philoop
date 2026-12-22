use super::*;

fn report(name: &str, values: &mut [Duration]) {
    assert!(!values.is_empty(), "no measurements for {name}");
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

fn level(x: f32) -> f64 {
    2. * f64::from(x).powi(2)
}

fn check_audio(status: &Value) {
    assert_eq!(status["gaps"], 0, "{status}");
    assert_eq!(status["capture_dropped"], 0, "{status}");
    assert!(status["fault"].is_null(), "{status}");
}

impl Desktop {
    fn lock(&self) -> (std::sync::mpsc::Sender<()>, thread::JoinHandle<()>) {
        let path = self.workspace();
        let (tx, rx) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let lock = thread::spawn(move || {
            let db = rusqlite::Connection::open(path).unwrap();
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            tx.send(()).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(10));
            db.execute_batch("ROLLBACK").unwrap();
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        (release, lock)
    }
    fn confirm_while_capturing(&mut self) {
        let start = Instant::now();
        let mut last_drain = start;
        loop {
            let waiting = self.app.pending() || self.app.reloading || self.app.bridge.unsettled();
            if !waiting || last_drain.elapsed() >= Duration::from_millis(100) {
                let pcm = self.inspect(|s| s.capture());
                assert!(pcm.iter().flatten().all(|x| x.is_finite()));
                last_drain = Instant::now();
            }
            if !waiting {
                return;
            }
            self.frame(vec![]);
            self.check();
            assert!(
                start.elapsed() < Duration::from_secs(180),
                "waiting for confirmed edit: {}",
                self.app.status
            );
            thread::sleep(Duration::from_millis(2));
        }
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
    let (release, lock) = d.lock();
    d.grab();
    d.ride("backing", 0.5);
    d.ride("backing", 0.125);
    d.let_go("backing", 0.125);
    d.pull(128);
    assert!(d.app.pending());
    d.grab();
    d.ride("backing", 0.5);
    let sample = d.pull(128)[127];
    assert!((sample[0] - (0.25 + 383. / 96000.) * 0.5).abs() < 1e-6);
    d.let_go("backing", 0.5);
    d.key(Key::Z, Modifiers::COMMAND);
    assert!(d.app.pending());
    let start = Instant::now();
    d.space();
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    eprintln!("Stop to first writable silent block {:?}", start.elapsed());
    assert!(!lock.is_finished());
    release.send(()).unwrap();
    lock.join().unwrap();
    d.saved();
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.125);
    assert!(d.app.pages.can_reverse(false));
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
}

#[test]
#[ignore = "release measurements, run alone with --nocapture"]
fn paced_desktop() {
    for (size, releases) in [("1000", 24), ("10000", 3), ("50000", 2)] {
        let cold = Instant::now();
        let mut d = Desktop::open(size, Output::Paced);
        eprintln!("events={size} author + verify + open {:?}", cold.elapsed());
        d.app.set_range(Some([0, 4096]));
        d.app.set_repeat(true);
        let play = Instant::now();
        d.space();
        d.until_audio(|a| a[0] > 0.2);
        eprintln!("Play to PCM {:?}", play.elapsed());
        let mut lock = Some(d.lock());
        let press = Instant::now();
        let (p, q) = (level(0.25), level(0.6));
        d.grab();
        d.ride("backing", p);
        d.until_audio(|a| a[0] < 0.05);
        eprintln!("first press to PCM {:?}", press.elapsed());
        let motion = Instant::now();
        d.ride("backing", q);
        d.until_audio(|a| a[0] > 0.14);
        eprintln!("first motion to PCM {:?}", motion.elapsed());
        let release = Instant::now();
        d.let_go("backing", q);
        let mut drags = vec![];
        let mut next = vec![];
        let mut plays = vec![];
        let mut stops = vec![];
        let mut saves = vec![];
        let mut ui = vec![];
        for i in 0..releases {
            let start = Instant::now();
            d.grab();
            d.ride("backing", p);
            d.until_audio(|a| a[0] < 0.05);
            next.push(start.elapsed());
            for j in 0..144 / releases {
                let high = j % 2 == 0;
                let start = Instant::now();
                d.ride("backing", if high { q } else { p });
                d.until_audio(|a| if high { a[0] > 0.14 } else { a[0] < 0.05 });
                drags.push(start.elapsed());
                thread::sleep(Duration::from_micros(16667).saturating_sub(start.elapsed()));
            }
            let end = level(0.55 + i as f32 / 1000.);
            let before = pages::token(&d);
            let up = Instant::now();
            d.let_go("backing", end);
            ui.push(up.elapsed());
            assert!((f64::from(d.app.song.as_ref().unwrap().tracks[0].gain) - end).abs() < 1e-6);
            d.until_audio(|a| a[0] > 0.14);
            if let Some((unlock, lock)) = lock.take() {
                assert!(!lock.is_finished());
                assert!(d.app.pending());
                let start = Instant::now();
                d.space();
                d.until_audio(|a| a == [0.; 2]);
                stops.push(start.elapsed());
                unlock.send(()).unwrap();
                lock.join().unwrap();
                d.confirm_while_capturing();
                eprintln!("Blocked release to saved UI {:?}", release.elapsed());
                d.space();
                d.until_audio(|a| a[0] > 0.14);
            } else {
                d.confirm_while_capturing();
                saves.push(up.elapsed());
            }
            assert_ne!(pages::token(&d), before);
            assert!(d.app.pages.failed.is_empty(), "{}", d.app.pages.failed);
        }
        for _ in 0..100 {
            let start = Instant::now();
            d.space();
            d.until_audio(|a| a == [0.; 2]);
            stops.push(start.elapsed());
            let play = Instant::now();
            d.space();
            d.until_audio(|a| a[0] > 0.14);
            plays.push(play.elapsed());
        }
        d.space();
        d.until_audio(|a| a == [0.; 2]);
        report("Play", &mut plays);
        report("next press", &mut next);
        report("motion", &mut drags);
        report("Stop", &mut stops);
        report("release to confirmed edit", &mut saves);
        report("release to UI", &mut ui);
        report("control queue", &mut d.app.probes.queues);
        let status = d.status();
        eprintln!("timing {size} {}", d.inspect(|s| json!(s.timing())));
        eprintln!("final {status}");
        check_audio(&status);
    }
}

#[cfg(target_os = "linux")]
fn resident_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .expect("resident memory")
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[cfg(windows)]
fn resident_kib() -> u64 {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // SAFETY: The current process handle is valid and the output buffer spans exactly size bytes.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    (counters.WorkingSetSize / 1024) as u64
}

#[cfg(target_os = "macos")]
fn resident_kib() -> u64 {
    let output = std::process::Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    assert!(output.status.success());
    std::str::from_utf8(&output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

fn soak_sample(start: Instant, cycles: u64) {
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    let rss = resident_kib();
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    let rss = Value::Null;
    eprintln!(
        "soak {}",
        json!({"cycles":cycles,"elapsed_ms":start.elapsed().as_millis(),"rss_kib":rss})
    );
}

#[test]
#[ignore = "extended editing session, run alone with --nocapture"]
fn editing_soak() {
    let seconds = std::env::var("PHILOOP_SOAK_SECONDS").map_or(10, |value| {
        value
            .parse::<u64>()
            .expect("PHILOOP_SOAK_SECONDS must be an integer")
    });
    assert!(
        (1..=3600).contains(&seconds),
        "PHILOOP_SOAK_SECONDS must be 1..=3600"
    );
    let duration = Duration::from_secs(seconds);
    let mut d = Desktop::open("basic", Output::Manual);
    d.app.set_range(Some([0, 4096]));
    d.app.set_repeat(true);
    let reference = d.render(4096);
    let start = Instant::now();
    let mut last = start;
    let mut cycles = 0;
    soak_sample(start, cycles);
    while start.elapsed() < duration {
        let cycle = Instant::now();
        let hear = |audio: Vec<[f32; 2]>, gain: f32| {
            assert_eq!(audio.len(), reference.len());
            for (i, (frame, expected)) in audio.iter().zip(&reference).enumerate().skip(128) {
                for channel in 0..2 {
                    assert!(
                        (frame[channel] - expected[channel] * gain).abs() <= 2e-6,
                        "cycle {cycles}, frame {i}, expected {expected:?} at gain {gain}, heard {frame:?}"
                    );
                }
            }
        };
        let gain = [0.25, 0.5, 0.75][(cycles % 3) as usize];
        let before = pages::token(&d);
        d.space();
        hear(d.pull(4096), 1.);
        d.grab();
        d.ride("backing", gain);
        hear(d.pull(4096), gain as f32);
        d.let_go("backing", gain);
        d.saved();
        assert_ne!(pages::token(&d), before);
        hear(d.pull(4096), gain as f32);
        d.key(Key::Z, Modifiers::COMMAND);
        d.saved();
        hear(d.pull(4096), 1.);
        assert!(d.app.playing_song());
        d.space();
        assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
        check_audio(&d.status());
        assert!(d.app.pages.failed.is_empty(), "{}", d.app.pages.failed);
        assert!(d.app.unconfirmed.is_empty());
        d.app.probes.queues.clear();
        cycles += 1;
        if last.elapsed() >= duration / 10 {
            soak_sample(start, cycles);
            last = Instant::now();
        }
        thread::sleep(
            Duration::from_millis(500)
                .saturating_sub(cycle.elapsed())
                .min(duration.saturating_sub(start.elapsed())),
        );
    }
    soak_sample(start, cycles);
    compare(&d.render(4096), &reference);
}

#[test]
#[ignore = "full fixture song duration, two CPU loads, no device"]
fn paced_fixture_song() {
    let mut d = pages::open_with(Output::Paced);
    d.app.set_repeat(false);
    let length = d.app.song.as_ref().unwrap().frames;
    d.app.set_range(Some([0, length]));
    let duration = Duration::from_secs_f64(length as f64 / 48000.);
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
    eprintln!("Fixture song Play to PCM {:?}", started.elapsed());
    let load = Instant::now();
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(move || cpu_load(load, duration));
        }
        let mut i = 0;
        let mut frames = 0;
        let mut peak = 0f32;
        let mut latest = level(0.5);
        d.grab();
        d.ride("backing", latest);
        let mut cost = vec![];
        let mut drain = vec![];
        while load.elapsed() < duration - Duration::from_secs(1) {
            let start = Instant::now();
            latest = level(0.5 + 0.3 * (i as f32 / 12.).sin());
            d.ride("backing", latest);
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
        d.let_go("backing", latest);
        d.saved();
        while d.app.playing() {
            assert!(
                load.elapsed() < duration + Duration::from_secs(10),
                "song failed to finish: {}",
                d.status()
            );
            d.frame(vec![]);
            d.check();
            thread::sleep(Duration::from_millis(1));
        }
        pcm.extend(d.inspect(|s| s.capture()));
        report("dense frame", &mut cost);
        report("dense capture round trip", &mut drain);
        report("dense queue", &mut d.app.probes.queues);
        eprintln!("{frames} captured during drag, peak {peak}");
        let state = d.status();
        let timing = d.inspect(|s| s.timing());
        eprintln!("Fixture song timing {}", json!(timing));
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
        eprintln!("Fixture song final {state}");
        assert!(frames > length * 9 / 10 && peak > 0.1);
        check_audio(&state);
    });
    let shutdown = Instant::now();
    let worker = d.app.control.as_mut().unwrap().worker.take().unwrap();
    drop(d.app.control.take());
    worker.join().unwrap();
    let native = shutdown.elapsed();
    d.app.bridge.close();
    d.app.working.take();
    let bridge = shutdown.elapsed() - native;
    d.dir.close().unwrap();
    eprintln!(
        "shutdown native={native:?} authoring={bridge:?} total={:?}",
        shutdown.elapsed()
    );
}

#[test]
#[ignore = "controlled comparison, run alone in a quiet window"]
fn deadline_matrix() {
    for loaded in [false, true] {
        for (song, drag) in [("basic", false), ("fixture", false), ("fixture", true)] {
            let mut d = if song == "fixture" {
                pages::open_with(Output::Paced)
            } else {
                Desktop::open(song, Output::Paced)
            };
            d.app.set_repeat(false);
            let mut reference = d.reference();
            if song == "basic" {
                d.app.order = vec!["all".into(); 3];
                reference = reference.repeat(3);
            } else {
                d.app.set_range(Some([0, reference.len() as u64]));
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
                while d.app.playing() {
                    assert!(start.elapsed() < duration + Duration::from_secs(10));
                    let t = Instant::now();
                    let pan = 0.48 + 0.36 * (count as f64 / 12.).sin();
                    let parameter = crate::editor::Parameter::Pan("backing".into());
                    if drag && t.duration_since(start) < duration - Duration::from_millis(300) {
                        if !held {
                            d.grab();
                            held = true
                        }
                        parameter.hold(&mut d.app, pan);
                        d.frame(vec![])
                    } else if held {
                        parameter.finish(&mut d.app, 0., pan);
                        d.button(HOLD, false);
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
                assert!(a[0].is_finite());
                if (a[0] - b[0]).abs() > 2e-6 {
                    changed += 1
                }
            }
            eprintln!("{label} lead={lead} skipped_ui={skipped_ui} mismatches_right={mismatch} changed_left={changed} comparison={:?} {state}",check.elapsed());
            assert_eq!(mismatch, 0);
            assert_eq!(changed > 0, drag);
            check_audio(&state);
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
