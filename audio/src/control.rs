//! The controller owns JSON, lookup tables and reclamation. Only numeric
//! edits and fully prepared graphs cross the bounded queue to the output.
use crate::{graph::Graph, plan::Plan, transport::Clock};
use anyhow::{ensure, Context, Result};
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{
    atomic::{
        AtomicU32, AtomicU64,
        Ordering::{Acquire, Relaxed, SeqCst},
    },
    Arc, Mutex,
};

const QUEUE: usize = 256;
const WINDOW: usize = 65_536;
const HISTORY: usize = 2 * WINDOW;
const MAX_EDITS: usize = 65_536;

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
    // SAFETY: Twice the applied command ID. Odd during publication of its frame.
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
    journal: Mutex<Journal>,
    applied_frames: Vec<AtomicU64>,
}

struct Journal {
    initial: Value,
    queued: Vec<Value>,
}

fn trim_events(graph: &mut Value, played: u64) {
    for node in graph["nodes"].as_object_mut().unwrap().values_mut() {
        if let Some(events) = node.get_mut("events").and_then(Value::as_array_mut) {
            events.retain(|event| event["frame"].as_u64().unwrap() < played);
        }
    }
}

impl Stats {
    /// Materialize once, after the output callback has finished. Never include
    /// unplayed changes, even when a stop raced the last command.
    pub fn report(&self) -> Value {
        let mut journal = self.journal.lock().unwrap();
        let mut report = self.status();
        let played = report["played_frames"].as_u64().unwrap();
        let applied = report["applied"].as_u64().unwrap() as usize;
        let mut graph = journal.initial.take();
        trim_events(&mut graph, played);
        let outputs = graph["outputs"].as_array_mut().unwrap();
        outputs.resize(self.config.output, outputs[0].clone());
        let mut edits = Vec::new();
        let mut seeks = Vec::new();
        for (i, mut edit) in journal.queued.drain(..applied).enumerate() {
            edit["frame"] = json!(self.applied_frames[i].load(SeqCst));
            if edit["op"] == "seek" {
                edit.as_object_mut().unwrap().remove("op");
                seeks.push(edit);
            } else {
                if edit["op"] == "replace" {
                    trim_events(&mut edit["graph"], played);
                }
                edits.push(edit);
            }
        }
        let mut patch = json!({"op":"patch"});
        patch["graph"] = graph;
        patch["edits"] = Value::Array(edits);
        report["patch"] = patch;
        report["seeks"] = Value::Array(seeks);
        report
    }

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
        // SAFETY: Readers may lag by an arbitrary number of wraps. Invalidate the slot
        //   first and stamp it only after all taps represent the same frame.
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

// EXTERNAL: The graph's node table is keyed by producer-chosen IDs. Deserialize it
//   as a map so serde_json's internal number and raw-value tokens remain
//   ordinary names, including when decoding a buffered replacement edit.
struct GraphSpec(Value);

impl<'de> Deserialize<'de> for GraphSpec {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct GraphVisitor;
        impl<'de> serde::de::Visitor<'de> for GraphVisitor {
            type Value = GraphSpec;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a graph object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut fields: A,
            ) -> Result<GraphSpec, A::Error> {
                let mut graph = serde_json::Map::new();
                while let Some(key) = fields.next_key::<String>()? {
                    let value = if key == "nodes" {
                        let nodes = fields.next_value::<BTreeMap<String, Value>>()?;
                        Value::Object(nodes.into_iter().collect())
                    } else {
                        fields.next_value()?
                    };
                    graph.insert(key, value);
                }
                Ok(GraphSpec(Value::Object(graph)))
            }
        }
        d.deserialize_map(GraphVisitor)
    }
}

pub fn read_graph<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    Ok(GraphSpec::deserialize(d)?.0)
}

pub(crate) fn optional_graph<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Value>, D::Error> {
    Ok(Option::<GraphSpec>::deserialize(d)?.map(|g| g.0))
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Status {},
    Read {
        node: String,
        frames: usize,
    },
    Set {
        node: String,
        #[serde(deserialize_with = "crate::graph::sample")]
        value: f32,
        frame: Option<u64>,
        #[serde(default)]
        ramp: u64,
    },
    Replace {
        #[serde(deserialize_with = "read_graph")]
        graph: Value,
        frame: Option<u64>,
        fade: u64,
    },
    Seek {
        position: u64,
        frame: Option<u64>,
    },
}

enum Edit {
    Set(usize, f32, u64),
    Replace(Box<Ready>, u64),
    Seek(u64),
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
    backing_frames: u64,
    journal_bytes: usize,
}

impl Controller {
    pub fn command(&mut self, line: &str) -> Result<Value> {
        let req: Request = serde_json::from_str(line)?;
        if let Ok(old) = self.retired.pop() {
            drop(old);
            self.replacing = false;
        }
        let cfg = self.stats.config;
        match req {
            Request::Status {} => return Ok(self.stats.status()),
            Request::Read { node, frames } => return self.stats.read(node, frames),
            _ => (),
        }
        let bytes = self.journal_bytes + line.len();
        ensure!(
            bytes <= crate::LINE_LIMIT,
            "Live edit journal exceeds 16 MiB"
        );
        let payload = serde_json::to_value(&req)?;
        let mut layout = None;
        let (target, mut edit) = match req {
            Request::Status {} | Request::Read { .. } => unreachable!(),
            Request::Seek { position, frame } => {
                ensure!(
                    position < self.backing_frames,
                    "position outside backing WAV"
                );
                (frame, Edit::Seek(position))
            }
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
        // SAFETY: The consumer can be holding one future edit outside the ring. Count
        //   that edit too so a full queue still fits in one tick's work budget.
        ensure!(pending < QUEUE as u64, "Live command queue full");
        if let Edit::Replace(ready, _) = &mut edit {
            ready.graph.seek_controls(frame);
        }
        let mut journal = self.stats.journal.lock().unwrap();
        ensure!(journal.queued.len() < MAX_EDITS, "Live edit journal full");
        // SAFETY: Publish queue accounting before the consumer can apply the edit.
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
        journal.queued.push(payload);
        self.journal_bytes = bytes;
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
    stage: Stage,
    seek: (u64, u64),
}

struct Stage {
    active: Box<Ready>,
    previous: Option<Box<Ready>>,
    fade: u64,
    remaining: u64,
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
            if let Err(PushError::Full(old)) = self.retired.push(old) {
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
    fn new(active: Box<Ready>) -> Self {
        Self {
            active,
            previous: None,
            fade: 0,
            remaining: 0,
        }
    }

    fn replace(&mut self, new: Box<Ready>, fade: u64) {
        self.previous = Some(std::mem::replace(&mut self.active, new));
        self.fade = fade;
        self.remaining = fade;
    }

    fn finished(&mut self) -> Option<Box<Ready>> {
        if self.remaining == 0 {
            self.previous.take()
        } else {
            None
        }
    }

    fn tick(&mut self, frame: u64, input: &[f32], backing: &[f32], out: &mut [f32]) -> bool {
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

/// Batch shares the active and outgoing graph state machine with Live. Prepare
/// each replacement on demand so only two compiled graphs ever need memory.
pub struct Replay {
    config: Config,
    stage: Stage,
    edits: VecDeque<(u64, Request)>,
}

impl Replay {
    pub fn compile(
        graph: Value,
        edits: Vec<Request>,
        rate: u32,
        input: usize,
        backing: usize,
        output: usize,
        frames: u64,
    ) -> Result<Self> {
        let config = Config {
            rate,
            frames,
            input,
            backing,
            output,
        };
        let stage = Stage::new(config.compile(graph, &[])?);
        ensure!(edits.len() <= MAX_EDITS, "too many patch edits");
        let mut ordered = VecDeque::new();
        let mut last = 0;
        for edit in edits {
            let (Request::Set {
                frame: Some(frame), ..
            }
            | Request::Replace {
                frame: Some(frame), ..
            }) = edit
            else {
                anyhow::bail!("expected a set or replace edit with an absolute frame");
            };
            ensure!(
                frame >= last && frame < frames,
                "patch edits must be ordered and in range"
            );
            ordered.push_back((frame, edit));
            last = frame;
        }
        Ok(Self {
            config,
            stage,
            edits: ordered,
        })
    }

    pub fn tick(
        &mut self,
        frame: u64,
        input: &[f32],
        backing: &[f32],
        out: &mut [f32],
    ) -> Result<bool> {
        while self.edits.front().is_some_and(|e| e.0 == frame) {
            match self.edits.pop_front().unwrap().1 {
                Request::Set {
                    node, value, ramp, ..
                } => {
                    ensure!(value.is_finite(), "non-finite control");
                    let graph = &mut self.stage.active.graph;
                    let index = graph.control(&node).context("unknown control")?;
                    graph.set(index, value, ramp);
                }
                Request::Replace { graph, fade, .. } => {
                    ensure!(
                        self.stage.previous.is_none(),
                        "overlapping patch replacements"
                    );
                    let mut next = self.config.compile(graph, &[])?;
                    next.graph.seek_controls(frame);
                    self.stage.replace(next, fade);
                }
                _ => unreachable!(),
            }
        }
        let healthy = self.stage.tick(frame, input, backing, out);
        drop(self.stage.finished());
        Ok(healthy)
    }
}

pub fn prepare(plan: &mut Plan, clock: &Arc<Clock>) -> Result<(Processor, Controller, Arc<Stats>)> {
    let cfg = Config {
        rate: plan.rate,
        frames: plan.frames,
        input: plan.wet_channels,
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
    let initial = plan.req.graph.take().context("missing graph")?;
    let active = cfg.compile(initial.clone(), &names)?;
    let stats = Arc::new(Stats {
        journal: Mutex::new(Journal {
            initial,
            queued: Vec::new(),
        }),
        applied_frames: (0..MAX_EDITS).map(|_| AtomicU64::new(0)).collect(),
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
        journal_bytes: 0,
        backing_frames: plan.backing.as_ref().map_or(0, |a| a.frames()),
    };
    let processor = Processor {
        stats: Arc::clone(&stats),
        rx,
        retired,
        pending: None,
        stage: Stage::new(active),
        seek: (0, 0),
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
    fn node_names_are_preserved_in_live_requests_and_replacements() {
        for name in [
            "$serde_json::private::Number",
            "$serde_json::private::RawValue",
        ] {
            let graph = json!({"nodes":{(name):{"op":"control","value":0.125}},"outputs":[name]});
            let req = json!({
                "mode":"perform","rate":48000,"frames":64,"output_channels":1,
                "monitor_gain":0.0,"backing_gain":1.0,"block":32,"slots":8,"graph":graph
            });
            let plan: crate::plan::Request = serde_json::from_str(&req.to_string()).unwrap();
            assert_eq!(plan.graph.as_ref(), Some(&graph));
            let edit = json!({"op":"replace","graph":graph,"frame":1,"fade":0});
            let cmd: Request = serde_json::from_str(&edit.to_string()).unwrap();
            assert_eq!(serde_json::to_value(cmd).unwrap(), edit);
        }
    }

    #[test]
    fn primed_queue_delivers_every_acknowledged_edit_in_one_tick() {
        let (mut p, mut c, s) = setup();
        let set = |n| json!({"op":"set","frame":1,"node":"a","value":n}).to_string();
        let mut out = [0.];
        c.command(&set(0)).unwrap();
        p.backing_frame(0);
        p.tick(0, &[], &[], &mut out);
        for i in 1..QUEUE {
            c.command(&set(i)).unwrap();
        }
        assert!(c.command(&set(QUEUE)).is_err());
        p.backing_frame(1);
        p.tick(1, &[], &[], &mut out);
        assert_eq!(out[0], (QUEUE - 1) as f32);
        assert_eq!(s.status()["applied"], QUEUE);
        assert_eq!(s.status()["queued"], QUEUE);
        c.command(&set(0)).unwrap();
        p.backing_frame(2);
        p.tick(2, &[], &[], &mut out);
        assert_eq!(s.status()["late"], 1);
        assert_eq!(s.status()["last_applied_frame"], 2);
    }

    #[test]
    fn full_retirement_queue_keeps_the_faded_graph_until_the_controller_drains_it() {
        let (mut p, mut c, s) = setup();
        let graph = |value: f32| {
            let spec = json!({"nodes":{"a":{"op":"control","value":value}},"outputs":["a"]});
            s.config.compile(spec, &s.names).unwrap()
        };
        let mut out = [0.];
        let first = std::ptr::from_ref(&*p.stage.active);
        p.stage.replace(graph(0.25), 0);
        p.tick(0, &[], &[], &mut out);
        assert!(p.retired.is_full());

        let second = std::ptr::from_ref(&*p.stage.active);
        p.stage.replace(graph(0.75), 2);
        for (frame, expected) in [(1, 0.5), (2, 0.75), (3, 0.75)] {
            p.tick(frame, &[], &[], &mut out);
            assert_eq!(out[0], expected);
            assert_eq!(
                p.stage.previous.as_deref().map(std::ptr::from_ref),
                Some(second)
            );
        }

        assert_eq!(std::ptr::from_ref(&*c.retired.pop().unwrap()), first);
        p.tick(4, &[], &[], &mut out);
        assert!(p.stage.previous.is_none());
        assert_eq!(std::ptr::from_ref(&*c.retired.pop().unwrap()), second);
        assert!(c.retired.is_empty());
    }

    #[test]
    fn immediate_change_after_applied_edit_inside_one_block() {
        let (mut p, mut c, s) = setup();
        let mut out = [0.];
        let immediate = r#"{"op":"set","node":"a","value":2}"#;
        c.command(r#"{"op":"set","node":"a","frame":10,"value":1}"#)
            .unwrap();
        assert!(c.command(immediate).is_err());
        p.backing_frame(10);
        p.tick(10, &[], &[], &mut out);
        assert_eq!(out[0], 1.);
        assert_eq!(s.status()["played_frames"], 0);
        assert_eq!(c.command(immediate).unwrap()["frame"], 10);
        p.backing_frame(11);
        p.tick(11, &[], &[], &mut out);
        assert_eq!(out[0], 2.);
        assert_eq!(s.status()["late"], 0);
    }

    #[test]
    fn replay_actual_frames_with_late_edits_and_equal_frame_order() {
        let (mut p, mut c, s) = setup();
        let mut samples = [0.; 12];
        for (i, out) in samples.iter_mut().enumerate() {
            if i == 3 {
                c.command(r#"{"op":"set","node":"a","frame":1,"value":2}"#)
                    .unwrap();
                c.command(r#"{"op":"set","node":"a","frame":2,"value":1,"ramp":4}"#)
                    .unwrap();
            }
            if i == 5 {
                c.command(
                    r#"{"op":"replace","graph":{"nodes":{
                    "a":{"op":"control","value":0,"events":[{"frame":4,"value":10}]},
                    "d":{"op":"delay","input":"a","frames":1}
                },"outputs":["d"]},"fade":4}"#,
                )
                .unwrap();
                c.command(r#"{"op":"set","node":"a","frame":5,"value":0.1,"ramp":3}"#)
                    .unwrap();
            }
            p.backing_frame(i as u64);
            p.tick(i as u64, &[], &[], std::slice::from_mut(out));
        }
        s.clock.played.store(12, Release);
        let mut report = s.report();
        assert_eq!(report["late"], 2);
        assert_eq!(samples[3], 0.25);
        assert_eq!(samples[5], 0.75 * 0.75);
        let patch = &mut report["patch"];
        assert_eq!(patch["edits"][0]["frame"], 3);
        assert_eq!(patch["edits"][2]["frame"], 5);
        let edits = serde_json::from_value(patch["edits"].take()).unwrap();
        let mut replay = Replay::compile(patch["graph"].take(), edits, 48000, 0, 0, 1, 12).unwrap();
        for (i, sample) in samples.iter().enumerate() {
            let mut out = [0.];
            assert!(replay.tick(i as u64, &[], &[], &mut out).unwrap());
            assert_eq!(sample.to_bits(), out[0].to_bits());
        }
    }

    #[test]
    fn seek_changes_the_backing_origin_without_rewinding_the_output() {
        let (mut p, mut c, s) = setup();
        let seek = |pos| json!({"op":"seek","frame":1,"position":pos}).to_string();
        assert!(c.command(&seek(0)).is_err());
        c.backing_frames = 128;
        assert!(c.command(&seek(128)).is_err());
        c.command(&seek(80)).unwrap();
        c.command(&seek(12)).unwrap();
        assert_eq!(p.backing_frame(0), 0);
        assert_eq!(p.backing_frame(1), 12);
        assert_eq!(p.backing_frame(2), 13);
        s.clock.played.store(3, Release);
        let report = s.report();
        assert_eq!(
            report["seeks"],
            json!([{"frame":1,"position":80},{"frame":1,"position":12}])
        );
        assert_eq!(report["patch"]["edits"], json!([]));
    }

    #[test]
    fn wraps_history_and_refuses_to_report_overwritten_frames() {
        let (mut p, _, s) = setup();
        let mut out = [0.];
        for i in 0..HISTORY + 3 {
            p.stage.active.graph.set(0, i as f32, 0);
            p.backing_frame(i as u64);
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
