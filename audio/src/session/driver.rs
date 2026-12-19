use super::*;
use std::{
    sync::atomic::AtomicU32,
    thread,
    time::{Duration, Instant},
};

/// Wall-clock diagnostics, separate from the device callback. Durations
/// are nanoseconds. Apart from blocks, all counters describe active audio.
#[derive(Default, Debug, Clone, Copy, serde::Serialize)]
pub struct Timing {
    pub blocks: u64,
    pub active_blocks: u64,
    pub max_wake_late_ns: u64,
    pub max_wake_gap_ns: u64,
    pub max_process_ns: u64,
    pub max_capture_ns: u64,
    pub process_ns: u64,
    pub capture_ns: u64,
    pub missed_before: u64,
    pub missed_process: u64,
    pub missed_capture: u64,
    pub over_budget: u64,
    pub streaks: u64,
    pub longest_streak: u64,
}

#[derive(Default)]
pub(super) struct Meter {
    seq: AtomicU64,
    fields: [AtomicU64; 14],
}
impl Meter {
    fn publish(&self, t: &Timing) {
        self.seq.fetch_add(1, SeqCst);
        for (dst, v) in self.fields.iter().zip([
            t.blocks,
            t.active_blocks,
            t.max_wake_late_ns,
            t.max_wake_gap_ns,
            t.max_process_ns,
            t.max_capture_ns,
            t.process_ns,
            t.capture_ns,
            t.missed_before,
            t.missed_process,
            t.missed_capture,
            t.over_budget,
            t.streaks,
            t.longest_streak,
        ]) {
            dst.store(v, SeqCst);
        }
        self.seq.fetch_add(1, SeqCst);
    }
    pub fn read(&self) -> Timing {
        loop {
            let before = self.seq.load(SeqCst);
            let [blocks, active_blocks, max_wake_late_ns, max_wake_gap_ns, max_process_ns, max_capture_ns, process_ns, capture_ns, missed_before, missed_process, missed_capture, over_budget, streaks, longest_streak] =
                std::array::from_fn(|i| self.fields[i].load(SeqCst));
            if before.is_multiple_of(2) && self.seq.load(SeqCst) == before {
                return Timing {
                    blocks,
                    active_blocks,
                    max_wake_late_ns,
                    max_wake_gap_ns,
                    max_process_ns,
                    max_capture_ns,
                    process_ns,
                    capture_ns,
                    missed_before,
                    missed_process,
                    missed_capture,
                    over_budget,
                    streaks,
                    longest_streak,
                };
            }
        }
    }
}

#[derive(Default)]
struct Pacing {
    totals: Timing,
    previous: Option<Instant>,
    streak: u64,
}
impl Pacing {
    fn observe(
        &mut self,
        active: bool,
        start: Instant,
        period: Duration,
        wake: Instant,
        processed: Instant,
        captured: Instant,
    ) -> bool {
        let t = &mut self.totals;
        t.blocks += 1;
        let previous = self.previous.replace(wake);
        if !active {
            self.streak = 0;
            return false;
        }
        t.active_blocks += 1;
        let ns = |a: Instant, b: Instant| b.saturating_duration_since(a).as_nanos() as u64;
        t.max_wake_late_ns = t.max_wake_late_ns.max(ns(start, wake));
        if let Some(p) = previous {
            t.max_wake_gap_ns = t.max_wake_gap_ns.max(ns(p, wake));
        }
        let cost = ns(wake, processed);
        let copy = ns(processed, captured);
        t.max_process_ns = t.max_process_ns.max(cost);
        t.max_capture_ns = t.max_capture_ns.max(copy);
        t.process_ns += cost;
        t.capture_ns += copy;
        if processed.duration_since(wake) > period {
            t.over_budget += 1;
        }
        let due = start + period;
        if wake > due {
            t.missed_before += 1;
        } else if processed > due {
            t.missed_process += 1;
        } else if captured > due {
            t.missed_capture += 1;
        } else {
            self.streak = 0;
            return false;
        }
        if self.streak == 0 {
            t.streaks += 1;
        }
        self.streak += 1;
        t.longest_streak = t.longest_streak.max(self.streak);
        true
    }
}

/// Each bus's loudest output sample on each side since the reader last
/// took it, as f32 bits. Peaks are never negative, and the bits of such
/// floats order like the numbers, so `fetch_max` keeps the louder one
/// without a lock. One fixed slot per possible bus, allocated with the
/// session.
pub(super) struct Peaks(Box<[[AtomicU32; 2]]>);
impl Default for Peaks {
    fn default() -> Self {
        Self((0..MAX_BUSES).map(|_| Default::default()).collect())
    }
}
impl Peaks {
    /// The renderer's side, once per block and metered bus. Lock-free: only
    /// the reader taking the same slot at that moment can make it retry.
    pub fn add(&self, bus: usize, peak: Stereo) {
        for (slot, x) in self.0[bus].iter().zip(peak) {
            // Silence changes nothing. A NaN is never stored.
            if x > 0. {
                slot.fetch_max(x.to_bits(), SeqCst);
            }
        }
    }
    pub fn take(&self, bus: usize) -> Stereo {
        self.0[bus]
            .each_ref()
            .map(|slot| f32::from_bits(slot.swap(0, SeqCst)))
    }
}

// One writer. The reader alone retries a torn observation.
#[derive(Default)]
#[repr(C)]
pub(super) struct Feedback {
    pub timing: Meter,
    pub peaks: Peaks,
    pub quit: AtomicBool,
    pub failed: AtomicBool,
    seq: AtomicU64,
    fields: [AtomicU64; 20],
}
impl Feedback {
    pub fn publish(&self, e: &Engine) {
        self.write(e.state, e.started);
    }
    pub fn write(&self, s: Status, started: u64) {
        self.seq.fetch_add(1, SeqCst);
        for (field, value) in self.fields.iter().zip([
            s.revision,
            s.clock,
            s.position,
            s.visit as u64,
            s.iteration,
            s.repeat as u64,
            s.playing as u64,
            s.epoch,
            s.applied_at,
            s.misses,
            s.gaps,
            s.capture_dropped,
            s.started_at,
            started,
            match s.fault {
                Some(Fault::MissingPage) => 1,
                Some(Fault::NonFinite) => 2,
                Some(Fault::Underrun) => 3,
                Some(Fault::ProcessorTrap) => 4,
                Some(Fault::ProcessorFuel) => 5,
                _ => 0,
            },
            s.fault_at,
            s.max_process_ns,
            s.realtime as u64,
            s.ring as u64,
            // A route always ends after its first frame.
            s.ended_at.unwrap_or(0),
        ]) {
            field.store(value, SeqCst);
        }
        if s.failed {
            self.failed.store(true, SeqCst);
        }
        self.seq.fetch_add(1, SeqCst);
    }
    pub fn read(&self) -> (Status, u64) {
        self.snapshot(|| {})
    }
    fn snapshot(&self, mut after_fields: impl FnMut()) -> (Status, u64) {
        loop {
            let before = self.seq.load(SeqCst);
            let [revision, clock, position, visit, iteration, repeat, playing, epoch, applied_at, misses, gaps, capture_dropped, started_at, started, fault, fault_at, max_process_ns, realtime, ring, ended_at] =
                std::array::from_fn(|i| self.fields[i].load(SeqCst));
            after_fields();
            let failed = self.failed.load(SeqCst);
            if before.is_multiple_of(2) && self.seq.load(SeqCst) == before {
                return (
                    Status {
                        revision,
                        clock,
                        position,
                        visit: visit as usize,
                        iteration,
                        repeat: repeat != 0,
                        ring: ring != 0,
                        ended_at: (ended_at != 0).then_some(ended_at),
                        playing: playing != 0 && !failed,
                        epoch,
                        applied_at,
                        misses,
                        gaps,
                        capture_dropped,
                        started_at,
                        failed,
                        fault: match fault {
                            1 => Some(Fault::MissingPage),
                            2 => Some(Fault::NonFinite),
                            3 => Some(Fault::Underrun),
                            4 => Some(Fault::ProcessorTrap),
                            5 => Some(Fault::ProcessorFuel),
                            _ if failed => Some(Fault::WorkerLost),
                            _ => None,
                        },
                        fault_at: if failed && fault == 0 {
                            clock
                        } else {
                            fault_at
                        },
                        max_process_ns,
                        starting: false,
                        realtime: realtime != 0,
                    },
                    started,
                );
            }
        }
    }
}

#[test]
fn fault_published_during_snapshot_retries_all_fields() {
    let feedback = Feedback::default();
    let barrier = std::sync::Barrier::new(2);
    thread::scope(|scope| {
        scope.spawn(|| {
            barrier.wait();
            feedback.write(
                Status {
                    failed: true,
                    clock: 128,
                    fault: Some(Fault::NonFinite),
                    fault_at: 7,
                    gaps: 121,
                    realtime: true,
                    ..Status::default()
                },
                1,
            );
            barrier.wait();
        });
        let mut first = true;
        let (s, serial) = feedback.snapshot(|| {
            if first {
                first = false;
                barrier.wait();
                barrier.wait();
            }
        });
        assert!(s.failed && s.realtime);
        assert_eq!(
            (s.clock, s.fault, s.fault_at, s.gaps, serial),
            (128, Some(Fault::NonFinite), 7, 121, 1)
        );
    });
}

pub(super) fn paced(
    rate: u32,
    block: usize,
    mut engine: Engine,
    feedback: Arc<Feedback>,
    mut tx: Producer<Stereo>,
) -> Result<JoinHandle<()>> {
    Ok(thread::Builder::new()
        .name("philoop-paced".into())
        .spawn(move || {
            let _guard = scopeguard::guard((), |_| feedback.failed.store(true, SeqCst));
            let mut out = vec![[0.; 2]; block];
            let period = Duration::from_secs_f64(block as f64 / rate as f64);
            let mut deadline = Instant::now();
            let mut pace = Pacing::default();
            while !feedback.quit.load(SeqCst) {
                loop {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    if left > Duration::from_micros(450) {
                        thread::sleep(
                            (left - Duration::from_micros(400)).min(Duration::from_millis(5)),
                        );
                        if feedback.quit.load(SeqCst) {
                            return;
                        }
                    } else {
                        std::hint::spin_loop();
                    }
                }
                let active = engine.state.playing;
                let begin = Instant::now();
                engine.process(&mut out);
                let processed = Instant::now();
                if tx.push_entire_slice(&out).is_err() {
                    engine.state.capture_dropped += block as u64;
                }
                let captured = Instant::now();
                let active = active
                    || engine.state.playing
                    || engine.state.started_at + block as u64 == engine.state.clock
                        && engine.started > 0;
                if pace.observe(active, deadline, period, begin, processed, captured) {
                    engine.state.misses += 1;
                }
                deadline += period;
                engine.state.max_process_ns = pace.totals.max_process_ns;
                feedback.timing.publish(&pace.totals);
                feedback.publish(&engine);
                engine.take_peaks(|bus, peak| feedback.peaks.add(bus, peak));
            }
        })?)
}

#[test]
fn missed_deadlines_include_catch_up_and_classify_first_crossing() {
    let origin = Instant::now();
    let at = |n| origin + Duration::from_nanos(n);
    let mut p = Pacing::default();
    // Absolute boundaries are 10, 20, ... ns. A single long sleep
    // causes two misses. Finishing exactly on the deadline is on time.
    for (i, (active, wake, processed, captured, miss)) in [
        (true, 24, 25, 26, true),
        (true, 26, 27, 28, true),
        (true, 28, 29, 30, false),
        (true, 30, 41, 42, true),
        (true, 42, 48, 51, true),
        (false, 61, 62, 63, false),
        (true, 70, 71, 72, true),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            p.observe(
                active,
                at(i as u64 * 10),
                Duration::from_nanos(10),
                at(wake),
                at(processed),
                at(captured)
            ),
            miss
        );
    }
    let meter = Meter::default();
    meter.publish(&p.totals);
    let t = meter.read();
    assert_eq!(
        (t.blocks, t.active_blocks, t.streaks, t.longest_streak),
        (7, 6, 3, 2)
    );
    assert_eq!(
        (
            t.missed_before,
            t.missed_process,
            t.missed_capture,
            t.over_budget
        ),
        (2, 2, 1, 1)
    );
    assert_eq!(
        (
            t.max_wake_late_ns,
            t.max_wake_gap_ns,
            t.max_process_ns,
            t.max_capture_ns
        ),
        (24, 12, 11, 3)
    );
    assert_eq!((t.process_ns, t.capture_ns), (21, 8));
}
