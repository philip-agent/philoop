//! The same block functions drive file rehearsals and native callbacks.
//! Neither block function waits for disk, allocates, or calls external code.
use crate::control::Processor;
use crate::plan::{Audio, Plan};
use crate::record::Capture;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{
    AtomicU64,
    Ordering::{Relaxed, Release},
};
use std::sync::{Arc, OnceLock};

#[derive(Default)]
pub struct Clock {
    pub captured: AtomicU64,
    pub played: AtomicU64,
    pub underruns: AtomicU64,
    pub overruns: AtomicU64,
    pub silence: AtomicU64,
    /// Glitches each device reported while its stream kept running.
    pub input_xruns: AtomicU64,
    pub output_xruns: AtomicU64,
    holes: OnceLock<Box<[[AtomicU64; 2]]>>,
    hole_count: AtomicU64,
}

impl Clock {
    // Only the output thread publishes these ranges. Read after stream shutdown.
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

    pub fn monitor_gaps(&self) -> Option<Vec<[u64; 2]>> {
        let count = self.hole_count.load(Relaxed) as usize;
        let entries = self.holes.get()?.get(..count)?;
        Some(
            entries
                .iter()
                .map(|pair| [pair[0].load(Relaxed), pair[1].load(Relaxed)])
                .collect(),
        )
    }
}

pub struct Input {
    pub capture: Capture,
    channels: usize,
    limit: u64,
    sent: u64,
    monitor: Option<Producer<f32>>,
    clock: Arc<Clock>,
}

impl Input {
    pub fn process(&mut self, data: &[f32]) {
        let frames = (data.len() / self.channels).min((self.limit - self.sent) as usize);
        let src = &data[..frames * self.channels];
        self.capture.push(src);
        if let Some(tx) = &mut self.monitor {
            // Commit only complete frames. The consumer can only increase free space.
            let accepted = frames.min(tx.slots() / self.channels);
            for &x in &src[..accepted * self.channels] {
                let _ = tx.push(x);
            }
            self.clock
                .overruns
                .fetch_add((frames - accepted) as u64, Relaxed);
        }
        self.sent += frames as u64;
        self.clock.captured.store(self.sent, Relaxed);
    }
}

pub struct Output {
    graph: Option<Processor>,
    channels: usize,
    width: usize,
    monitor_gain: f32,
    backing_gain: f32,
    backing: Option<Audio>,
    limit: u64,
    sent: u64,
    monitor: Option<Consumer<f32>>,
    clock: Arc<Clock>,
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

pub fn connect(
    plan: &mut Plan,
    capture: Option<Capture>,
    clock: &Arc<Clock>,
    graph: Option<Processor>,
    effects: Option<crate::monitor::Ports>,
) -> (Option<Input>, Option<Output>) {
    let req = &plan.req;
    let (tx, rx) = if let Some((tx, rx)) = effects {
        (Some(tx), Some(rx))
    } else if capture.is_some() && plan.output && (req.monitor_gain != 0.0 || graph.is_some()) {
        // Independent of the disk queue. Never wait for a slow monitor.
        let (tx, rx) = RingBuffer::new(plan.channels * req.block * req.slots.min(8));
        (Some(tx), Some(rx))
    } else {
        (None, None)
    };
    if rx.is_some() {
        clock
            .holes
            .get_or_init(|| (0..65536).map(|_| Default::default()).collect());
    }
    let input = capture.map(|capture| Input {
        capture,
        channels: plan.channels,
        limit: plan.frames,
        sent: 0,
        monitor: tx,
        clock: Arc::clone(clock),
    });
    let output = plan.output.then(|| Output {
        graph,
        channels: plan.wet_channels,
        width: req.output_channels,
        monitor_gain: req.monitor_gain,
        backing_gain: req.backing_gain,
        backing: plan.backing.take(),
        limit: plan.frames,
        sent: 0,
        monitor: rx,
        clock: Arc::clone(clock),
    });
    (input, output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record;

    #[test]
    fn perform_synthesizes_without_capture_and_silences_callback_tail() {
        let mut plan = Plan::prepare(
            serde_json::from_value(serde_json::json!({
                "mode":"perform","rate":48000,"frames":4,"output_channels":2,
                "monitor_gain":0,"backing_gain":1,"block":128,"slots":8,
                "graph":{"nodes":{
                    "pitch":{"op":"control","value":12000},
                    "voice":{"op":"sine","hz":"pitch"}
                },"outputs":["voice"]}
            }))
            .unwrap(),
        )
        .unwrap();
        let clock = Arc::new(Clock::default());
        let (processor, _controller, stats) = crate::control::prepare(&mut plan, &clock).unwrap();
        let (input, output) = connect(&mut plan, None, &clock, Some(processor), None);
        assert!(input.is_none());
        let mut sink = output.unwrap();
        let mut data = [9.; 12];
        sink.process(&mut data[..2], true);
        sink.process(&mut data[2..], true);
        for (pair, expected) in data
            .as_chunks::<2>()
            .0
            .iter()
            .zip([0., 1., 0., -1., 0., 0.])
        {
            assert_eq!(pair[0], pair[1]);
            assert!((pair[0] - expected).abs() < 1e-6);
        }
        assert_eq!(stats.status()["played_frames"], 4);
        assert_eq!(stats.status()["monitor_underflow_frames"], 0);
    }

    #[test]
    fn unbalanced_callbacks_never_shift_interleaved_channels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.wav");
        let req = serde_json::from_value(serde_json::json!({
            "mode":"record","take":path,"rate":48000,"channels":2,
            "frames":5,"output_channels":2,"monitor_gain":0.5,"backing_gain":1.0,
            "block":1,"slots":2
        }))
        .unwrap();
        let mut plan = Plan::prepare(req).unwrap();
        let (capture, writer) = record::start(&path, 48000, 2, 4, 8).unwrap();
        let clock = Arc::new(Clock::default());
        let (input, output) = connect(&mut plan, Some(capture), &clock, None, None);
        let (mut input, mut output) = (input.unwrap(), output.unwrap());
        input.process(&[1., 2., 3., 4., 5., 6.]);
        let mut out = [9.; 6];
        output.process(&mut out, true);
        assert_eq!(out, [0.5, 1., 1.5, 2., 0., 0.]);
        input.process(&[7., 8., 9., 10., 11., 12.]);
        output.process(&mut out, true);
        assert_eq!(out, [3.5, 4., 4.5, 5., 0., 0.]);
        assert_eq!(clock.overruns.load(Relaxed), 1);
        assert_eq!(clock.underruns.load(Relaxed), 1);
        assert_eq!(clock.monitor_gaps(), Some(vec![[2, 3]]));
        drop(input);
        let summary = writer.finish().unwrap();
        assert_eq!(summary.frames, 5);
        assert!(summary.gaps.is_empty());
        let data: Vec<_> = hound::WavReader::open(path)
            .unwrap()
            .into_samples::<f32>()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(data, [1., 2., 3., 4., 5., 6., 7., 8., 9., 10.]);
    }
}
