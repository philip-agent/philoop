//! Single scheduler, single renderer. The consumed position can lag the
//! render position by an entire device ring. It is never a prefetch hint.
use super::*;

// The low byte counts published commands. The upper bits name the next
// writable block. One atomic swap both closes that block and claims its
// commands, so a late publisher cannot slip a stale read head into it.
const COUNT: u64 = 255;
const UPDATING: u64 = COUNT + 1;
const _: () = assert!(QUEUE <= COUNT as usize);

#[derive(Default)]
pub(super) struct Horizon {
    gate: AtomicU64,
    position: AtomicU64,
    serial: AtomicU64,
}

impl Horizon {
    // Render thread only. No retry, even during a slow submission.
    pub fn claim(&self) -> usize {
        let generation = self.gate.load(SeqCst) & !COUNT;
        (self.gate.swap(generation.wrapping_add(UPDATING), SeqCst) & COUNT) as usize
    }

    pub fn open(&self, state: &Status, visits: &[[u64; 2]], started: u64, frames: usize) {
        let mut projected = *state;
        projected.advance_by(visits, frames as u64);
        self.position.store(projected.position, SeqCst);
        self.serial.store(started, SeqCst);
        self.gate.fetch_add(UPDATING, SeqCst);
    }

    // Scheduler only. A queued Start precedes any following revision. Until
    // the renderer has claimed it, use that Start's exact frame. Afterwards
    // use the projected position, even if consumption still reports starting.
    fn read(&self, serial: u64, requested: u64) -> Result<(u64, u64)> {
        let start = std::time::Instant::now();
        loop {
            let stamp = self.gate.load(SeqCst);
            if stamp & UPDATING == 0 {
                let frame = if self.serial.load(SeqCst) == serial {
                    self.position.load(SeqCst)
                } else {
                    requested
                };
                if self.gate.load(SeqCst) == stamp {
                    return Ok((stamp, frame));
                }
            }
            ensure!(
                start.elapsed() < std::time::Duration::from_millis(20),
                "render boundary unavailable"
            );
            std::thread::yield_now();
        }
    }

    pub fn publish(&self) {
        self.gate.fetch_add(1, SeqCst);
    }
    pub fn prepare<T>(
        &self,
        serial: u64,
        requested: u64,
        mut stage: impl FnMut(u64) -> Result<T>,
    ) -> Result<T> {
        for _ in 0..16 {
            let (stamp, frame) = self.read(serial, requested)?;
            let pins = stage(frame)?;
            if self
                .gate
                .compare_exchange(stamp, stamp + 1, SeqCst, SeqCst)
                .is_ok()
            {
                return Ok(pins);
            }
        }
        anyhow::bail!("stream preparation fell behind playback; retry revision")
    }
}

impl Status {
    // Advance across whole spans for the projection and single samples for
    // DSP. Work is bounded by the block length even for one-frame visits.
    pub(super) fn advance_by(&mut self, visits: &[[u64; 2]], mut frames: u64) -> bool {
        let mut jumped = false;
        while self.playing && frames > 0 {
            let end = visits[self.visit][1];
            let take = frames.min(end - self.position);
            frames -= take;
            self.position += take;
            if self.position < end {
                break;
            }
            if self.visit + 1 < visits.len() {
                self.visit += 1;
            } else if self.repeat {
                self.iteration += 1;
                self.visit = 0;
            } else {
                self.playing = false;
                break;
            }
            let next = visits[self.visit][0];
            jumped |= self.position != next;
            self.position = next;
        }
        jumped
    }
}

#[test]
fn advancing_during_preparation_requires_a_fresh_head() -> Result<()> {
    let h = Horizon::default();
    // A pending seek is claimed while its following edit is preparing.
    // The in-flight block straddles a discontinuity and ends at 100111.
    h.publish();
    let mut observed = Vec::new();
    let installed = h.prepare(1, 49983, |frame| {
        observed.push(frame);
        if observed.len() == 1 {
            assert_eq!(h.claim(), 1);
            h.open(
                &Status {
                    position: 49983,
                    playing: true,
                    ..Status::default()
                },
                &[[0, 50000], [100000, 150000]],
                1,
                128,
            );
        }
        Ok(frame)
    })?;
    assert_eq!(observed, [49983, 100111]);
    assert_eq!(installed, 100111);
    assert_eq!(h.claim(), 1);
    Ok(())
}

#[test]
fn sustained_race_cannot_publish_a_stale_head() {
    let h = Horizon::default();
    let mut position = 0;
    let result = h.prepare(0, 0, |frame| {
        assert_eq!(position, frame);
        assert_eq!(h.claim(), 0);
        let s = Status {
            position,
            playing: true,
            ..Status::default()
        };
        h.open(&s, &[[0, 100000]], 0, 128);
        position += 128;
        Ok(frame)
    });
    assert!(result.is_err());
    assert_eq!(h.claim(), 0);
}
