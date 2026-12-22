use super::{Clock, Input, Output};
use std::sync::atomic::Ordering::{Relaxed, Release};

impl Clock {
    // SAFETY: Only the output thread publishes these ranges. Read after stream shutdown.
    fn missing(&self, first: u64, stop: u64) {
        if first == stop {
            return;
        }
        self.underruns.fetch_add(stop - first, Relaxed);
        if let Some(log) = self.holes.get() {
            let i = self.hole_count.fetch_add(1, Relaxed);
            if let Some(entry) = log.get(i as usize) {
                entry[0].store(first, Relaxed);
                entry[1].store(stop, Relaxed);
            }
        }
    }
}

impl Input {
    pub fn process(&mut self, data: &[f32]) {
        let frames = (data.len() / self.channels).min((self.limit - self.sent) as usize);
        let src = &data[..frames * self.channels];
        crate::record::Capture::push(&mut self.capture, src);
        if let Some(tx) = &mut self.monitor {
            // SAFETY: Commit only complete frames. The consumer can only increase free space.
            let accepted = frames.min(tx.slots() / self.channels);
            for &x in &src[..accepted * self.channels] {
                let _ = rtrb::Producer::push(tx, x);
            }
            self.clock
                .overruns
                .fetch_add((frames - accepted) as u64, Relaxed);
        }
        self.sent += frames as u64;
        self.clock.captured.store(self.sent, Relaxed);
    }
}

impl Output {
    pub fn process(&mut self, data: &mut [f32], starts_callback: bool) {
        data.fill(0.0);
        let frames = (data.len() / self.width).min((self.limit - self.sent) as usize);
        if frames == 0 {
            if starts_callback && !data.is_empty() {
                self.clock.silence.fetch_add(1, Relaxed);
            }
            return;
        }
        let out = &mut data[..frames * self.width];
        if let Some(graph) = &mut self.graph {
            let start = std::time::Instant::now();
            let mut source = [0.; 256];
            let ready = self
                .monitor
                .as_ref()
                .map_or(0, |rx| frames.min(rx.slots() / self.channels));
            for (offset, dest) in out.chunks_exact_mut(self.width).enumerate() {
                let index = self.sent + offset as u64;
                let position = graph.backing_frame(index);
                let backing = self.backing.as_ref().map_or(&[][..], |a| a.frame(position));
                let input = if offset < ready {
                    let rx = self.monitor.as_mut().unwrap();
                    for x in &mut source[..self.channels] {
                        *x = rx.pop().unwrap_or(0.);
                    }
                    &source[..self.channels]
                } else {
                    &[][..]
                };
                graph.tick(index, input, backing, dest);
            }
            if self.monitor.is_some() {
                self.clock
                    .missing(self.sent + ready as u64, self.sent + frames as u64);
            }
            graph.measure(frames, start.elapsed());
        } else {
            if let Some(a) = &self.backing {
                a.add(self.sent, out, self.width, self.backing_gain);
            }
            if let Some(rx) = &mut self.monitor {
                let ready = frames.min(rx.slots() / self.channels);
                for frame in out.chunks_exact_mut(self.width).take(ready) {
                    if self.channels == 1 {
                        let x = rx.pop().unwrap_or(0.0) * self.monitor_gain;
                        for y in frame {
                            *y += x;
                        }
                    } else {
                        for channel in 0..self.channels {
                            let x = rx.pop().unwrap_or(0.0);
                            if let Some(y) = frame.get_mut(channel) {
                                *y += self.monitor_gain * x;
                            }
                        }
                    }
                }
                self.clock
                    .missing(self.sent + ready as u64, self.sent + frames as u64);
            }
        }
        self.sent += frames as u64;
        self.clock.played.store(self.sent, Release);
    }
}
