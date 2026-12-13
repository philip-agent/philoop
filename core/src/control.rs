//! The controller owns JSON, lookup tables and reclamation. Only numeric
//! edits and fully prepared graphs cross the bounded queue to the output.
use crate::{graph::Graph, plan::Plan, transport::Clock};
use anyhow::{ensure, Context, Result};
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{
        AtomicU32, AtomicU64,
        Ordering::{Acquire, Relaxed, SeqCst},
    },
    Arc,
};

const QUEUE: usize = 256;
const WINDOW: usize = 65_536;
const HISTORY: usize = 2 * WINDOW;

#[derive(Clone, Copy)]
struct Config {
    rate: u32,
    frames: u64,
    input: usize,
    backing: usize,
    output: usize,
}

struct Ready {
    graph: Graph,
    taps: Vec<usize>,
}

impl Config {
    fn compile(&self, spec: Value, names: &[String]) -> Result<Box<Ready>> {
        let graph = Graph::compile(
            spec,
            self.rate,
            self.input,
            self.backing,
            self.output,
            self.frames,
        )?;
        let taps = names
            .iter()
            .map(|n| graph.index(n).with_context(|| format!("unknown tap {n:?}")))
            .collect::<Result<_>>()?;
        Ok(Box::new(Ready { graph, taps }))
    }
}

type Controls = BTreeMap<String, usize>;
fn controls(graph: &Graph) -> Controls {
    graph
        .names()
        .iter()
        .filter_map(|n| graph.control(n).map(|i| (n.clone(), i)))
        .collect()
}

#[derive(Default)]
struct Counters {
    queued: AtomicU64,
    // Twice the applied command ID. Odd during publication of its frame.
    sequence: AtomicU64,
    last_frame: AtomicU64,
    late: AtomicU64,
    swaps: AtomicU64,
    invalid: AtomicU64,
    blocks: AtomicU64,
    total_ns: AtomicU64,
    max_ns: AtomicU64,
    over_budget: AtomicU64,
}

pub struct Stats {
    config: Config,
    clock: Arc<Clock>,
    counts: Counters,
    names: Vec<String>,
    stamps: Vec<AtomicU64>,
    samples: Vec<Vec<AtomicU32>>,
}

impl Stats {
    pub fn status(&self) -> Value {
        let c = &self.counts;
        let (applied, last) = loop {
            let seq = c.sequence.load(SeqCst);
            let frame = c.last_frame.load(SeqCst);
            if seq & 1 == 0 && seq == c.sequence.load(SeqCst) {
                break (seq / 2, frame);
            }
        };
        json!({
            "rate":self.config.rate, "requested_frames":self.config.frames,
            "played_frames":self.clock.played.load(Acquire),
            "captured_frames":self.clock.captured.load(Relaxed),
            "monitor_underflow_frames":self.clock.underruns.load(Relaxed),
            "monitor_overflow_frames":self.clock.overruns.load(Relaxed),
            "taps":self.names, "queued":c.queued.load(Relaxed), "applied":applied,
            "last_applied_frame":(applied>0).then_some(last),
            "late":c.late.load(Relaxed), "replacements":c.swaps.load(Relaxed),
            "nonfinite_frames":c.invalid.load(Relaxed),
            "blocks":c.blocks.load(Relaxed),"total_ns":c.total_ns.load(Relaxed),
            "max_ns":c.max_ns.load(Relaxed),"over_budget":c.over_budget.load(Relaxed),
        })
    }

    fn publish(&self, frame: u64, active: &Ready) {
        if self.samples.is_empty() {
            return;
        }
        let i = frame as usize % HISTORY;
        // Readers may lag by an arbitrary number of wraps. Invalidate the slot
        // first and stamp it only after all taps represent the same frame.
        self.stamps[i].store(0, SeqCst);
        for (buf, &node) in self.samples.iter().zip(&active.taps) {
            buf[i].store(active.graph.value(node).to_bits(), SeqCst);
        }
        self.stamps[i].store(frame + 1, SeqCst);
    }

    fn read(&self, node: String, frames: usize) -> Result<Value> {
        ensure!(
            (1..=WINDOW).contains(&frames),
            "read requires 1 to 65536 frames"
        );
        let index = self
            .names
            .iter()
            .position(|n| n == &node)
            .context("tap was not requested")?;
        let stop = self.clock.played.load(Acquire);
        let start = stop.saturating_sub(frames as u64);
        let mut samples = Vec::with_capacity(frames);
        for frame in start..stop {
            let i = frame as usize % HISTORY;
            let stamp = self.stamps[i].load(SeqCst);
            let bits = self.samples[index][i].load(SeqCst);
            ensure!(
                stamp == frame + 1 && self.stamps[i].load(SeqCst) == stamp,
                "tap overwritten during read, retry"
            );
            samples.push(f32::from_bits(bits));
        }
        Ok(json!({"node":node,"start":start,"stop":stop,"rate":self.config.rate,"samples":samples}))
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Status {},
    Read {
        node: String,
        frames: usize,
    },
    Set {
        node: String,
        value: f32,
        frame: Option<u64>,
        #[serde(default)]
        ramp: u64,
    },
    Replace {
        graph: Value,
        frame: Option<u64>,
        fade: u64,
    },
}

enum Edit {
    Set(usize, f32, u64),
    Replace(Box<Ready>, u64),
}
struct Command {
    frame: u64,
    scheduled: bool,
    edit: Edit,
}

pub struct Controller {
    stats: Arc<Stats>,
    tx: Producer<Command>,
    retired: Consumer<Box<Ready>>,
    replacing: bool,
    controls: Controls,
    last: u64,
}

impl Controller {
    pub fn command(&mut self, line: &str) -> Result<Value> {
        let req: Request = serde_json::from_str(line)?;
        if let Ok(old) = self.retired.pop() {
            drop(old);
            self.replacing = false;
        }
        let cfg = self.stats.config;
        let mut layout = None;
        let (target, mut edit) = match req {
            Request::Status {} => return Ok(self.stats.status()),
            Request::Read { node, frames } => return self.stats.read(node, frames),
            Request::Set {
                node,
                value,
                frame,
                ramp,
            } => {
                ensure!(value.is_finite(), "non-finite control");
                let &index = self.controls.get(&node).context("unknown control")?;
                (frame, Edit::Set(index, value, ramp))
            }
            Request::Replace { graph, frame, fade } => {
                ensure!(
                    !self.replacing,
                    "previous replacement is still pending or fading"
                );
                let ready = cfg.compile(graph, &self.stats.names)?;
                layout = Some(controls(&ready.graph));
                (frame, Edit::Replace(ready, fade))
            }
        };
        let now = self.stats.clock.played.load(Acquire);
        let counts = &self.stats.counts;
        let pending = counts.queued.load(Relaxed) - counts.sequence.load(Acquire) / 2;
        // The output cursor advances at block end. An edit can already have
        // applied inside the current block while that cursor still lags it.
        let frame = target.unwrap_or(if pending == 0 {
            now.max(self.last)
        } else {
            now
        });
        ensure!(
            frame >= now && frame < cfg.frames,
            "frame is past or outside the session"
        );
        ensure!(
            frame >= self.last,
            "queue edits in nondecreasing frame order"
        );
        // The consumer can be holding one future edit outside the ring. Count
        // that edit too so a full queue still fits in one tick's work budget.
        ensure!(pending < QUEUE as u64, "Live command queue full");
        if let Edit::Replace(ready, _) = &mut edit {
            ready.graph.seek_controls(frame);
        }
        // Publish queue accounting before the consumer can apply the edit.
        let id = self.stats.counts.queued.fetch_add(1, Relaxed) + 1;
        if self
            .tx
            .push(Command {
                frame,
                scheduled: target.is_some(),
                edit,
            })
            .is_err()
        {
            self.stats.counts.queued.fetch_sub(1, Relaxed);
            anyhow::bail!("Live command queue full");
        }
        self.last = frame;
        if let Some(next) = layout {
            self.controls = next;
            self.replacing = true;
        }
        Ok(json!({"queued":true,"id":id,"frame":frame}))
    }
}

pub struct Processor {
    stats: Arc<Stats>,
    rx: Consumer<Command>,
    retired: Producer<Box<Ready>>,
    pending: Option<Command>,
    active: Box<Ready>,
    previous: Option<Box<Ready>>,
    fade: u64,
    remaining: u64,
}

impl Processor {
    fn update(&mut self, frame: u64) {
        // Bound work even if a producer continuously refills the queue.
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
                Edit::Set(index, value, ramp) => self.active.graph.set(index, value, ramp),
                Edit::Replace(new, fade) => {
                    // Controller requires a retirement receipt before sending another.
                    self.previous = Some(std::mem::replace(&mut self.active, new));
                    self.fade = fade;
                    self.remaining = fade;
                    counts.swaps.fetch_add(1, Relaxed);
                }
            }
            counts.sequence.fetch_add(1, SeqCst);
            counts.last_frame.store(frame, SeqCst);
            counts.sequence.fetch_add(1, SeqCst);
        }
    }

    pub fn tick(&mut self, frame: u64, input: &[f32], backing: &[f32], out: &mut [f32]) {
        self.update(frame);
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
            if self.remaining == 0 {
                // Never drop a graph on this thread, even on a full return queue.
                if let Err(PushError::Full(old)) = self.retired.push(self.previous.take().unwrap())
                {
                    self.previous = Some(old);
                }
            }
        }
        if !healthy {
            self.stats.counts.invalid.fetch_add(1, Relaxed);
        }
        self.stats.publish(frame, &self.active);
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

pub fn prepare(plan: &mut Plan, clock: &Arc<Clock>) -> Result<(Processor, Controller, Arc<Stats>)> {
    let cfg = Config {
        rate: plan.rate,
        frames: plan.frames,
        input: plan.channels,
        backing: plan.backing.as_ref().map_or(0, |a| a.channels),
        output: plan.req.output_channels,
    };
    let names = std::mem::take(&mut plan.req.taps);
    ensure!(
        names.len() <= 16
            && names
                .iter()
                .enumerate()
                .all(|(i, n)| !names[..i].contains(n)),
        "select at most 16 distinct taps"
    );
    let active = cfg.compile(plan.req.graph.take().context("missing graph")?, &names)?;
    let stats = Arc::new(Stats {
        config: cfg,
        clock: Arc::clone(clock),
        counts: Counters::default(),
        stamps: if names.is_empty() {
            vec![]
        } else {
            (0..HISTORY).map(|_| AtomicU64::new(0)).collect()
        },
        samples: names
            .iter()
            .map(|_| (0..HISTORY).map(|_| AtomicU32::new(0)).collect())
            .collect(),
        names,
    });
    let (tx, rx) = RingBuffer::new(QUEUE);
    let (retired, receipt) = RingBuffer::new(1);
    let controller = Controller {
        stats: Arc::clone(&stats),
        tx,
        retired: receipt,
        replacing: false,
        controls: controls(&active.graph),
        last: 0,
    };
    let processor = Processor {
        stats: Arc::clone(&stats),
        rx,
        retired,
        pending: None,
        active,
        previous: None,
        fade: 0,
        remaining: 0,
    };
    Ok((processor, controller, stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering::Release;

    fn setup() -> (Processor, Controller, Arc<Stats>) {
        let mut plan = Plan::prepare(
            serde_json::from_value(json!({
                "mode":"perform","rate":48000,"frames":300000,"output_channels":1,
                "monitor_gain":0.0,"backing_gain":1.0,"block":128,"slots":8,
                "graph":{"nodes":{"a":{"op":"control","value":0.0}},"outputs":["a"]},
                "taps":["a"]
            }))
            .unwrap(),
        )
        .unwrap();
        prepare(&mut plan, &Arc::new(Clock::default())).unwrap()
    }

    #[test]
    fn primed_queue_delivers_every_acknowledged_edit_in_one_tick() {
        let (mut p, mut c, s) = setup();
        let set = |n| json!({"op":"set","frame":1,"node":"a","value":n}).to_string();
        let mut out = [0.];
        c.command(&set(0)).unwrap();
        p.tick(0, &[], &[], &mut out);
        for i in 1..QUEUE {
            c.command(&set(i)).unwrap();
        }
        assert!(c.command(&set(QUEUE)).is_err());
        p.tick(1, &[], &[], &mut out);
        assert_eq!(out[0], (QUEUE - 1) as f32);
        assert_eq!(s.status()["applied"], QUEUE);
        assert_eq!(s.status()["queued"], QUEUE);
        c.command(&set(0)).unwrap(); // arrives inside a callback after frame 1
        p.tick(2, &[], &[], &mut out);
        assert_eq!(s.status()["late"], 1);
        assert_eq!(s.status()["last_applied_frame"], 2);
    }

    #[test]
    fn immediate_change_after_applied_edit_inside_one_block() {
        let (mut p, mut c, s) = setup();
        let mut out = [0.];
        let immediate = r#"{"op":"set","node":"a","value":2}"#;
        c.command(r#"{"op":"set","node":"a","frame":10,"value":1}"#)
            .unwrap();
        assert!(c.command(immediate).is_err());
        p.tick(10, &[], &[], &mut out);
        assert_eq!(out[0], 1.);
        assert_eq!(s.status()["played_frames"], 0);
        assert_eq!(c.command(immediate).unwrap()["frame"], 10);
        p.tick(11, &[], &[], &mut out);
        assert_eq!(out[0], 2.);
        assert_eq!(s.status()["late"], 0);
    }

    #[test]
    fn wraps_history_and_refuses_to_report_overwritten_frames() {
        let (mut p, _, s) = setup();
        let mut out = [0.];
        for i in 0..HISTORY + 3 {
            p.active.graph.set(0, i as f32, 0);
            p.tick(i as u64, &[], &[], &mut out);
        }
        s.clock.played.store(1, Release);
        assert!(s.read("a".into(), 1).is_err());
        s.clock.played.store(HISTORY as u64 + 3, Release);
        let result = s.read("a".into(), 5).unwrap();
        for i in 0..5 {
            assert_eq!(
                result["samples"][i].as_f64().unwrap(),
                (HISTORY - 2 + i) as f64
            );
        }
    }
}
