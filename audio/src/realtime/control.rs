use super::{Edit, Processor, Ready, Stage, Stats, HISTORY, QUEUE};
use rtrb::PushError;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};

impl Stats {
    fn publish(&self, frame: u64, active: &Ready) {
        if self.samples.is_empty() {
            return;
        }
        let i = frame as usize % HISTORY;
        // SAFETY: Readers may lag by an arbitrary number of wraps. Invalidate the slot
        //   first and stamp it only after all taps represent the same frame.
        self.stamps[i].store(0, SeqCst);
        for (buf, &node) in self.samples.iter().zip(&active.taps) {
            buf[i].store(active.graph.value(node).to_bits(), SeqCst);
        }
        self.stamps[i].store(frame + 1, SeqCst);
    }
}

impl Processor {
    fn update(&mut self, frame: u64) {
        for _ in 0..QUEUE {
            if self.pending.is_none() {
                self.pending = self.rx.pop().ok();
            }
            let Some(next) = &self.pending else {
                break;
            };
            if next.frame > frame {
                break;
            }
            let cmd = self.pending.take().unwrap();
            let counts = &self.stats.counts;
            if cmd.scheduled && cmd.frame < frame {
                counts.late.fetch_add(1, Relaxed);
            }
            match cmd.edit {
                Edit::Set(index, value, ramp) => self.stage.active.graph.set(index, value, ramp),
                Edit::Seek(position) => self.seek = (frame, position),
                Edit::Replace(new, fade) => {
                    self.stage.replace(new, fade);
                    counts.swaps.fetch_add(1, Relaxed);
                }
            }
            let sequence = counts.sequence.fetch_add(1, SeqCst);
            self.stats.applied_frames[sequence as usize / 2].store(frame, SeqCst);
            counts.last_frame.store(frame, SeqCst);
            counts.sequence.fetch_add(1, SeqCst);
        }
    }

    /// Apply commands before the transport reads this sample of the backing.
    pub fn backing_frame(&mut self, frame: u64) -> u64 {
        self.update(frame);
        self.seek.1.saturating_add(frame - self.seek.0)
    }

    pub fn tick(&mut self, frame: u64, input: &[f32], backing: &[f32], out: &mut [f32]) {
        if !self.stage.tick(frame, input, backing, out) {
            self.stats.counts.invalid.fetch_add(1, Relaxed);
        }
        if let Some(old) = self.stage.finished() {
            if let Err(PushError::Full(old)) = rtrb::Producer::push(&mut self.retired, old) {
                self.stage.previous = Some(old);
            }
        }
        self.stats.publish(frame, &self.stage.active);
    }

    pub fn measure(&self, frames: usize, elapsed: std::time::Duration) {
        let counts = &self.stats.counts;
        let ns = elapsed.as_nanos() as u64;
        counts.total_ns.fetch_add(ns, Relaxed);
        counts.max_ns.fetch_max(ns, Relaxed);
        counts.blocks.fetch_add(1, Relaxed);
        if ns > frames as u64 * 1_000_000_000 / u64::from(self.stats.config.rate) {
            counts.over_budget.fetch_add(1, Relaxed);
        }
    }
}

impl Stage {
    pub(super) fn replace(&mut self, new: Box<Ready>, fade: u64) {
        self.previous = Some(std::mem::replace(&mut self.active, new));
        self.fade = fade;
        self.remaining = fade;
    }

    pub(super) fn finished(&mut self) -> Option<Box<Ready>> {
        if self.remaining == 0 {
            self.previous.take()
        } else {
            None
        }
    }

    pub(super) fn tick(
        &mut self,
        frame: u64,
        input: &[f32],
        backing: &[f32],
        out: &mut [f32],
    ) -> bool {
        let mut healthy = self.active.graph.tick(frame, input, backing, out);
        if let Some(old) = &mut self.previous {
            if self.remaining != 0 {
                let mut scratch = [0.; 256];
                let prev = &mut scratch[..out.len()];
                healthy &= old.graph.tick(frame, input, backing, prev);
                self.remaining -= 1;
                let weight = self.remaining as f64 / self.fade as f64;
                for (y, x) in out.iter_mut().zip(prev) {
                    *y = (f64::from(*y) * (1. - weight) + f64::from(*x) * weight) as f32;
                }
            }
        }
        healthy
    }
}
