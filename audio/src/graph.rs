//! Compile a mono-per-node signal graph before handing it to the audio thread.
//! A tick evaluates every node once, including branches used only for taps.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, f64::consts::TAU};

const MAX_NODES: usize = 1024;
const MAX_EVENTS: usize = 1_000_000;
const MAX_DELAY: usize = 4 * 1024 * 1024;

// Internally tagged serde enums buffer numeric tokens. Accept serde_json's
// arbitrary-precision representation too, without narrowing processor JSON.
pub(crate) fn sample<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let n = Value::deserialize(d)?;
    let value = n
        .as_f64()
        .ok_or_else(|| serde::de::Error::custom("expected numeric value"))? as f32;
    if !value.is_finite() {
        return Err(serde::de::Error::custom("invalid non-finite value"));
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum EqKind {
    LowShelf,
    Peak,
    HighShelf,
}

/// Robert Bristow-Johnson biquad coefficients normalized by `a0`, returning
/// `[b0, b1, b2, a1, a2]`. Zero gain yields the exact identity pass-through.
fn biquad_coeff(kind: EqKind, rate: f64, hz: f64, db: f64, q: f64) -> [f64; 5] {
    if !hz.is_finite() || !db.is_finite() || !q.is_finite() || db == 0.0 {
        return [1.0, 0.0, 0.0, 0.0, 0.0];
    }
    let fc = hz.clamp(10.0, (rate * 0.49).max(10.0));
    let db = db.clamp(-36.0, 36.0);
    let q = q.clamp(0.1, 20.0);
    let a = 10.0_f64.powf(db / 40.0);
    let w0 = TAU * fc / rate;
    let (sin, cos) = w0.sin_cos();
    let (b0, b1, b2, a0, a1, a2) = match kind {
        EqKind::Peak => {
            let alpha = sin / (2.0 * q);
            (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            )
        }
        EqKind::LowShelf => {
            let slope = q.clamp(0.1, 1.5);
            let alpha = (sin / 2.0) * ((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.0).sqrt();
            let k = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos + k),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - k),
                (a + 1.0) + (a - 1.0) * cos + k,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - k,
            )
        }
        EqKind::HighShelf => {
            let slope = q.clamp(0.1, 1.5);
            let alpha = (sin / 2.0) * ((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.0).sqrt();
            let k = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos + k),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - k),
                (a + 1.0) - (a - 1.0) * cos + k,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - k,
            )
        }
    };
    if a0 == 0.0 || !a0.is_finite() {
        return [1.0, 0.0, 0.0, 0.0, 0.0];
    }
    let inv = 1.0 / a0;
    [b0 * inv, b1 * inv, b2 * inv, a1 * inv, a2 * inv]
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Node {
    Input {
        channel: usize,
    },
    Backing {
        channel: usize,
    },
    Control {
        #[serde(deserialize_with = "sample")]
        value: f32,
        #[serde(default)]
        events: Vec<Event>,
    },
    Sine {
        hz: String,
    },
    Add {
        a: String,
        b: String,
    },
    Sub {
        a: String,
        b: String,
    },
    Mul {
        a: String,
        b: String,
    },
    Tanh {
        input: String,
    },
    Sin {
        input: String,
    },
    Abs {
        input: String,
    },
    Lowpass {
        input: String,
        hz: String,
    },
    Biquad {
        input: String,
        kind: EqKind,
        hz: String,
        db: String,
        q: String,
    },
    Delay {
        input: String,
        frames: usize,
        #[serde(default, deserialize_with = "sample")]
        feedback: f32,
    },
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    frame: u64,
    #[serde(deserialize_with = "sample")]
    value: f32,
    #[serde(default)]
    ramp: u64,
    #[serde(skip)]
    from: f64,
}

impl Event {
    // Evaluate at the boundary immediately BEFORE a sample. Absolute elapsed
    // time avoids accumulating rounding error and makes seeks exact.
    fn before(self, frame: u64) -> f64 {
        let elapsed = frame - self.frame;
        let target = f64::from(self.value);
        if elapsed >= self.ramp {
            target
        } else {
            self.from + (target - self.from) * (elapsed as f64 / self.ramp as f64)
        }
    }
}

#[derive(Clone)]
struct Control {
    initial: Event,
    events: std::sync::Arc<[Event]>,
    next: usize,
    active: Event,
    pending: Option<(f32, u64)>,
}

impl Control {
    fn new(value: f32, mut events: Vec<Event>, frames: u64) -> Result<Self> {
        ensure!(value.is_finite(), "non-finite control");
        let initial = Event {
            frame: 0,
            value,
            ramp: 0,
            from: 0.0,
        };
        let mut previous = initial;
        for (i, event) in events.iter_mut().enumerate() {
            ensure!(
                event.frame < frames && (i == 0 || event.frame > previous.frame),
                "control events must be strictly increasing within the timeline"
            );
            ensure!(event.value.is_finite(), "non-finite control event");
            event.from = previous.before(event.frame);
            previous = *event;
        }
        Ok(Self {
            initial,
            events: events.into(),
            next: 0,
            active: initial,
            pending: None,
        })
    }

    fn seek(&mut self, frame: u64) {
        self.next = self.events.partition_point(|event| event.frame < frame);
        self.active = self.events[..self.next]
            .last()
            .copied()
            .unwrap_or(self.initial);
        self.pending = None;
    }

    fn tick(&mut self, frame: u64) -> f32 {
        let mut change = self.pending.take();
        if frame < self.active.frame || self.events.get(self.next).is_some_and(|e| e.frame < frame)
        {
            // A swap can arrive later than its prepared start. Skip missed
            // events in logarithmic time even on a dense automation lane.
            self.seek(frame);
        }
        if let Some(event) = self.events.get(self.next).filter(|e| e.frame == frame) {
            self.next += 1;
            change.get_or_insert((event.value, event.ramp));
        }
        if let Some((value, ramp)) = change {
            if !value.is_finite() {
                self.active = self.initial;
                return f32::NAN;
            }
            self.active = Event {
                frame,
                value,
                ramp,
                from: self.active.before(frame),
            };
        }
        self.active.before(frame.saturating_add(1)) as f32
    }
}

#[derive(Clone)]
enum Op {
    Input(usize),
    Backing(usize),
    Control(Control),
    Sine {
        hz: usize,
        phase: f64,
    },
    Add(usize, usize),
    Sub(usize, usize),
    Mul(usize, usize),
    Tanh(usize),
    Sin(usize),
    Abs(usize),
    Lowpass {
        input: usize,
        hz: usize,
        state: f64,
    },
    Biquad {
        input: usize,
        kind: EqKind,
        hz: usize,
        db: usize,
        q: usize,
        cached: [f32; 3],
        coeff: [f64; 5],
        z1: f64,
        z2: f64,
    },
    Delay {
        input: usize,
        ring: Vec<f32>,
        cursor: usize,
        filled: usize,
        feedback: f32,
    },
}

#[derive(Clone)]
pub struct Graph {
    rate: f64,
    names: std::sync::Arc<[String]>,
    ops: Vec<Op>,
    order: Vec<usize>,
    values: Vec<f32>,
    outputs: Vec<usize>,
}

impl Graph {
    pub fn compile(
        mut spec: Value,
        rate: u32,
        inputs: usize,
        backing: usize,
        outputs: usize,
        frames: u64,
    ) -> Result<Self> {
        ensure!(rate > 0 && frames > 0, "invalid graph timeline");
        ensure!(
            inputs <= 256 && backing <= 256 && (1..=256).contains(&outputs),
            "invalid graph dimensions"
        );
        // Move node payloads intact so event budgets can be checked before
        // deserializing any potentially large automation arrays.
        let fields = spec.as_object_mut().context("expected graph object")?;
        ensure!(fields.len() == 2, "expected only graph nodes and outputs");
        let Some(Value::Object(nodes)) = fields.remove("nodes") else {
            anyhow::bail!("expected graph nodes object");
        };
        let n = nodes.len();
        ensure!((1..=MAX_NODES).contains(&n), "invalid graph node count");
        let ids = fields
            .get("outputs")
            .and_then(Value::as_array)
            .context("expected graph outputs array")?;
        ensure!(
            ids.len() == 1 || ids.len() == outputs,
            "invalid graph output width"
        );
        let nodes: BTreeMap<_, _> = nodes.into_iter().collect();
        ensure!(
            nodes.keys().all(|id| (1..=128).contains(&id.len())),
            "invalid graph node ID"
        );
        let names: Vec<_> = nodes.keys().cloned().collect();
        let lookup = |name: &str| {
            names
                .binary_search_by(|id| id.as_str().cmp(name))
                .ok()
                .with_context(|| format!("unknown graph node {name:?}"))
        };
        let mut routes = ids
            .iter()
            .map(|id| lookup(id.as_str().context("expected output node ID")?))
            .collect::<Result<Vec<_>>>()?;
        routes.resize(outputs, routes[0]);

        let mut ops = Vec::with_capacity(n);
        let mut indegree = vec![0usize; n];
        let mut downstream = vec![Vec::new(); n];
        let mut delay_left = MAX_DELAY;
        let mut events_left = MAX_EVENTS;
        for (i, (name, raw)) in nodes.into_iter().enumerate() {
            ensure!(raw.is_object(), "expected graph node object");
            if let Some(events) = raw.get("events").and_then(Value::as_array) {
                ensure!(events.len() <= events_left, "too many control events");
                ensure!(
                    events.iter().all(Value::is_object),
                    "expected control event objects"
                );
                events_left -= events.len();
            }
            let node = serde_json::from_value(raw)
                .with_context(|| format!("invalid graph node {name:?}"))?;
            let mut edge = |id: &str| -> Result<usize> {
                let src = lookup(id)?;
                indegree[i] += 1;
                downstream[src].push(i);
                Ok(src)
            };
            ops.push(match node {
                Node::Input { channel } => {
                    ensure!(channel < inputs, "invalid graph input channel");
                    Op::Input(channel)
                }
                Node::Backing { channel } => {
                    ensure!(channel < backing, "invalid graph backing channel");
                    Op::Backing(channel)
                }
                Node::Control { value, events } => {
                    Op::Control(Control::new(value, events, frames)?)
                }
                Node::Sine { hz } => Op::Sine {
                    hz: edge(&hz)?,
                    phase: 0.0,
                },
                Node::Add { a, b } => Op::Add(edge(&a)?, edge(&b)?),
                Node::Sub { a, b } => Op::Sub(edge(&a)?, edge(&b)?),
                Node::Mul { a, b } => Op::Mul(edge(&a)?, edge(&b)?),
                Node::Sin { input } => Op::Sin(edge(&input)?),
                Node::Abs { input } => Op::Abs(edge(&input)?),
                Node::Tanh { input } => Op::Tanh(edge(&input)?),
                Node::Lowpass { input, hz } => Op::Lowpass {
                    input: edge(&input)?,
                    hz: edge(&hz)?,
                    state: 0.0,
                },
                Node::Biquad {
                    input,
                    kind,
                    hz,
                    db,
                    q,
                } => Op::Biquad {
                    input: edge(&input)?,
                    kind,
                    hz: edge(&hz)?,
                    db: edge(&db)?,
                    q: edge(&q)?,
                    cached: [f32::NAN; 3],
                    coeff: [1.0, 0.0, 0.0, 0.0, 0.0],
                    z1: 0.0,
                    z2: 0.0,
                },
                Node::Delay {
                    input,
                    frames,
                    feedback,
                } => {
                    ensure!(
                        (1..=delay_left).contains(&frames),
                        "invalid or excessive graph delay"
                    );
                    ensure!(feedback.abs() < 1.0, "unstable graph delay feedback");
                    delay_left -= frames;
                    Op::Delay {
                        input: edge(&input)?,
                        ring: vec![0.0; frames],
                        cursor: 0,
                        filled: 0,
                        feedback,
                    }
                }
            });
        }

        // Iterative topological sort also rejects cycles on unconnected branches.
        let mut order: Vec<_> = (0..n).filter(|&i| indegree[i] == 0).collect();
        for pos in 0..n {
            let &src = order.get(pos).context("cycle in graph")?;
            for &dst in &downstream[src] {
                indegree[dst] -= 1;
                if indegree[dst] == 0 {
                    order.push(dst);
                }
            }
        }
        Ok(Self {
            rate: f64::from(rate),
            names: names.into(),
            ops,
            order,
            values: vec![0.0; n],
            outputs: routes,
        })
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn index(&self, name: &str) -> Option<usize> {
        self.names.binary_search_by(|id| id.as_str().cmp(name)).ok()
    }

    pub fn control(&self, name: &str) -> Option<usize> {
        self.index(name)
            .filter(|&i| matches!(self.ops[i], Op::Control(_)))
    }

    pub fn value(&self, index: usize) -> f32 {
        self.values.get(index).copied().unwrap_or_default()
    }

    /// Prepare a newly compiled graph. Oscillator and effect history stays cold.
    pub fn seek_controls(&mut self, frame: u64) {
        for op in &mut self.ops {
            if let Op::Control(control) = op {
                control.seek(frame);
            }
        }
    }

    // Snapshot only mutable history. Avoid retaining old automation arrays
    // and names after the insert has been replaced on the renderer.
    pub(crate) fn history(&self) -> Self {
        let mut saved = self.clone();
        saved.names = Default::default();
        for op in &mut saved.ops {
            if let Op::Control(control) = op {
                control.events = Default::default();
            }
        }
        saved
    }

    pub(crate) fn history_bytes(&self) -> usize {
        std::mem::size_of_val(&self.ops[..])
            + std::mem::size_of_val(&self.values[..])
            + std::mem::size_of_val(&self.order[..])
            + std::mem::size_of_val(&self.outputs[..])
            + self
                .ops
                .iter()
                .map(|op| match op {
                    Op::Delay { ring, .. } => std::mem::size_of_val(&ring[..]),
                    _ => 0,
                })
                .sum::<usize>()
    }

    /// Transfer mutable DSP state for named nodes that kept their kind.
    /// Swap delay storage in constant time. No samples are replayed and
    /// the outgoing graph is reclaimed by the writer.
    pub(crate) fn carry(&mut self, old: &mut Self) {
        if self.names != old.names {
            return;
        }
        for (new, prior) in self.ops.iter_mut().zip(&mut old.ops) {
            match (new, prior) {
                (Op::Sine { phase, .. }, Op::Sine { phase: before, .. })
                | (Op::Lowpass { state: phase, .. }, Op::Lowpass { state: before, .. }) => {
                    *phase = *before
                }
                (
                    Op::Biquad { kind, z1, z2, .. },
                    Op::Biquad {
                        kind: prev_kind,
                        z1: p1,
                        z2: p2,
                        ..
                    },
                ) if kind == prev_kind => {
                    *z1 = *p1;
                    *z2 = *p2;
                }
                (
                    Op::Delay {
                        ring,
                        cursor,
                        filled,
                        ..
                    },
                    Op::Delay {
                        ring: previous,
                        cursor: at,
                        filled: count,
                        ..
                    },
                ) if ring.len() == previous.len() => {
                    std::mem::swap(ring, previous);
                    *cursor = *at;
                    *filled = *count;
                }
                _ => {}
            }
        }
    }

    // Source and destination are instances of the same insert generation.
    // Leave immutable wiring, event arrays and pending live controls alone.
    pub(crate) fn resume(&mut self, snapshot: &Self) {
        for (op, saved) in self.ops.iter_mut().zip(&snapshot.ops) {
            match (op, saved) {
                (Op::Control(a), Op::Control(b)) => {
                    a.active = b.active;
                    a.next = b.next;
                }
                (Op::Sine { phase, .. }, Op::Sine { phase: old, .. })
                | (Op::Lowpass { state: phase, .. }, Op::Lowpass { state: old, .. }) => {
                    *phase = *old
                }
                (Op::Biquad { z1, z2, .. }, Op::Biquad { z1: p1, z2: p2, .. }) => {
                    *z1 = *p1;
                    *z2 = *p2;
                }
                (
                    Op::Delay {
                        ring,
                        cursor,
                        filled,
                        ..
                    },
                    Op::Delay {
                        ring: prev,
                        cursor: at,
                        filled: count,
                        ..
                    },
                ) => {
                    ring.copy_from_slice(prev);
                    *cursor = *at;
                    *filled = *count;
                }
                _ => {}
            }
        }
    }

    /// Follow automation from `frame` and keep every other state, so
    /// echoes and filters ring on across a loop point.
    pub(crate) fn relocate(&mut self, frame: u64) {
        for op in &mut self.ops {
            if let Op::Control(control) = op {
                // A queued set belongs to the first writable sample,
                // including a start or seek in the same block.
                let pending = control.pending.take();
                control.seek(frame);
                control.pending = pending;
            }
        }
    }

    pub(crate) fn reset(&mut self, frame: u64) {
        self.relocate(frame);
        for op in &mut self.ops {
            match op {
                Op::Sine { phase, .. } => *phase = 0.0,
                Op::Lowpass { state, .. } => *state = 0.0,
                Op::Biquad { z1, z2, .. } => {
                    *z1 = 0.0;
                    *z2 = 0.0;
                }
                Op::Delay { cursor, filled, .. } => {
                    *cursor = 0;
                    *filled = 0;
                }
                _ => {}
            }
        }
    }

    /// Last change wins for the next sample, including over a static event.
    pub fn set(&mut self, index: usize, value: f32, ramp: u64) {
        if let Some(Op::Control(control)) = self.ops.get_mut(index) {
            control.pending = Some((value, ramp));
        }
    }

    /// Process consecutive absolute frames after initial activation.
    pub fn tick(&mut self, frame: u64, input: &[f32], backing: &[f32], out: &mut [f32]) -> bool {
        if out.len() != self.outputs.len() {
            out.fill(0.0);
            return false;
        }
        let mut healthy = true;
        let v = &mut self.values;
        for &i in &self.order {
            let sample = match &mut self.ops[i] {
                Op::Input(ch) => input.get(*ch).copied().unwrap_or_default(),
                Op::Backing(ch) => backing.get(*ch).copied().unwrap_or_default(),
                Op::Control(control) => control.tick(frame),
                Op::Sine { hz, phase } => {
                    let sample = (TAU * *phase).sin() as f32;
                    *phase = (*phase + f64::from(v[*hz]) / self.rate).rem_euclid(1.0);
                    sample
                }
                Op::Add(a, b) => v[*a] + v[*b],
                Op::Sub(a, b) => v[*a] - v[*b],
                Op::Mul(a, b) => v[*a] * v[*b],
                Op::Tanh(x) => v[*x].tanh(),
                Op::Sin(x) => v[*x].sin(),
                Op::Abs(x) => v[*x].abs(),
                Op::Lowpass { input, hz, state } => {
                    let cutoff = f64::from(v[*hz]).clamp(0.0, self.rate * 0.5);
                    let alpha = -(-TAU * cutoff / self.rate).exp_m1();
                    *state += alpha * (f64::from(v[*input]) - *state);
                    *state as f32
                }
                Op::Biquad {
                    input,
                    kind,
                    hz,
                    db,
                    q,
                    cached,
                    coeff,
                    z1,
                    z2,
                } => {
                    let params = [v[*hz], v[*db], v[*q]];
                    if params[0].to_bits() != cached[0].to_bits()
                        || params[1].to_bits() != cached[1].to_bits()
                        || params[2].to_bits() != cached[2].to_bits()
                    {
                        *cached = params;
                        *coeff = biquad_coeff(
                            *kind,
                            self.rate,
                            f64::from(params[0]),
                            f64::from(params[1]),
                            f64::from(params[2]),
                        );
                    }
                    let x = f64::from(v[*input]);
                    let [b0, b1, b2, a1, a2] = *coeff;
                    let y = b0 * x + *z1;
                    *z1 = b1 * x - a1 * y + *z2;
                    *z2 = b2 * x - a2 * y;
                    if !y.is_finite() {
                        *z1 = 0.0;
                        *z2 = 0.0;
                        f32::NAN
                    } else {
                        y as f32
                    }
                }
                Op::Delay {
                    input,
                    ring,
                    cursor,
                    filled,
                    feedback,
                } => {
                    let delayed = if *filled == ring.len() {
                        ring[*cursor]
                    } else {
                        *filled += 1;
                        0.0
                    };
                    let next = v[*input] + delayed * *feedback;
                    let result = if next.is_finite() {
                        ring[*cursor] = next;
                        delayed
                    } else {
                        ring[*cursor] = 0.0;
                        f32::NAN
                    };
                    *cursor += 1;
                    if *cursor == ring.len() {
                        *cursor = 0;
                    }
                    result
                }
            };
            v[i] = if sample.is_finite() {
                sample
            } else {
                healthy = false;
                0.0
            };
        }
        for (dst, &src) in out.iter_mut().zip(&self.outputs) {
            *dst = v[src];
        }
        healthy
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lane() -> Graph {
        Graph::compile(
            json!({
                "nodes": {"gain":{"op":"control","value":0,"events":[
                    {"frame":1,"value":4,"ramp":4},
                    {"frame":3,"value":10,"ramp":4},
                    {"frame":6,"value":-10,"ramp":4},
                    {"frame":10,"value":1}
                ]}},
                "outputs":["gain"]
            }),
            48000,
            0,
            0,
            2,
            12,
        )
        .unwrap()
    }

    fn sample(graph: &mut Graph, frame: u64) -> f32 {
        let mut out = [f32::NAN; 2];
        assert!(graph.tick(frame, &[], &[], &mut out));
        assert_eq!(out[0], out[1]);
        out[0]
    }

    #[test]
    fn interrupted_ramps_match_after_seek_or_late_activation() {
        let expected = [0., 1., 2., 4., 6., 8., 3.5, -1., -5.5, -10., 1., 1.];
        for start in 0..expected.len() {
            let mut exact = lane();
            let mut late = lane();
            exact.seek_controls(start as u64);
            late.seek_controls(1.min(start) as u64);
            for (frame, &value) in expected.iter().enumerate().skip(start) {
                assert_eq!(sample(&mut exact, frame as u64), value);
                assert_eq!(sample(&mut late, frame as u64), value);
            }
        }
    }

    #[test]
    fn live_change_wins_same_frame_then_automation_resumes() {
        let mut graph = lane();
        let gain = graph.control("gain").unwrap();
        graph.seek_controls(0);
        graph.set(gain, -10., 0);
        graph.set(gain, 20., 2);
        // Missed frame 1 at activation. Ramp from 2 (previous sample), even
        // though the lane also schedules a change on this exact frame.
        assert_eq!(sample(&mut graph, 3), 11.);
        assert_eq!(sample(&mut graph, 4), 20.);
        graph.set(gain, 6., 0);
        assert_eq!(sample(&mut graph, 5), 6.);
        assert_eq!(sample(&mut graph, 6), 2.);
    }

    #[test]
    fn stateless_shaping_uses_frame_zero_and_recovers_after_invalid_control() {
        let mut graph = Graph::compile(
            json!({
                "nodes":{
                    "x":{"op":"control","value":0,"events":[{"frame":0,"value":-1,"ramp":1}]},
                    "magnitude":{"op":"abs","input":"x"},
                    "shape":{"op":"sin","input":"magnitude"}
                }, "outputs":["shape"]
            }),
            48000,
            0,
            0,
            2,
            3,
        )
        .unwrap();
        assert_eq!(sample(&mut graph, 0), 1.0_f32.sin());
        let control = graph.control("x").unwrap();
        graph.set(control, f32::INFINITY, 1);
        let mut out = [1.; 2];
        assert!(!graph.tick(1, &[], &[], &mut out));
        assert_eq!(out, [0.; 2]);
        graph.set(control, 2., 1);
        assert_eq!(sample(&mut graph, 2), 2.0_f32.sin());
    }

    #[test]
    fn feedback_and_fanout_use_one_tick_per_node() {
        let mut graph = Graph::compile(
            json!({
                "nodes":{
                    "both":{"op":"add","a":"wet","b":"wet"},
                    "wet":{"op":"delay","input":"z","frames":2,"feedback":-0.5},
                    "z":{"op":"input","channel":1}
                }, "outputs":["both","wet"]
            }),
            48000,
            2,
            0,
            2,
            7,
        )
        .unwrap();
        assert_eq!(graph.names(), ["both", "wet", "z"]);
        assert_eq!(graph.control("z"), None);
        let tap = graph.index("z").unwrap();
        for (i, wet) in [0., 0., 1., 0., -0.5, 0., 0.25].into_iter().enumerate() {
            let input = if i == 0 { 1. } else { 0. };
            let mut out = [0.; 2];
            assert!(graph.tick(i as u64, &[4., input], &[], &mut out));
            assert_eq!(out, [wet * 2., wet]);
            assert_eq!(graph.value(tap), input);
        }
    }

    #[test]
    fn block_partition_does_not_change_phase_or_filter_history() {
        fn run(block: usize) -> Vec<[f32; 2]> {
            let mut graph = Graph::compile(json!({
                "nodes":{
                    "pitch":{"op":"control","value":12000,"events":[{"frame":7,"value":-100,"ramp":4}]},
                    "osc":{"op":"sine","hz":"pitch"},
                    "track":{"op":"backing","channel":0},
                    "raw":{"op":"mul","a":"osc","b":"track"},
                    "filtered":{"op":"lowpass","input":"raw","hz":"pitch"},
                    "wet":{"op":"tanh","input":"filtered"}
                }, "outputs":["osc","wet"]
            }), 48000, 0, 1, 2, 25).unwrap();
            let mut out = vec![[0.; 2]; 25];
            let mut frame = 0;
            for chunk in out.chunks_mut(block) {
                for dst in chunk {
                    assert!(graph.tick(frame, &[], &[0.5], dst));
                    frame += 1;
                }
            }
            out
        }
        let out = run(25);
        assert_eq!(out, run(1));
        assert_eq!(out, run(6));
        assert_eq!(out[0], [0., 0.]);
        assert_eq!(out[1][0], 1.);
        assert_eq!(out[3][0], -1.);
        let expected = (0.5 * (1. - (-TAU / 4.).exp())).tanh();
        assert!((f64::from(out[1][1]) - expected).abs() < 1e-6);
        assert_eq!(out[10][1], out[24][1]); // Negative cutoff clamps to zero.
    }

    #[test]
    fn overflow_and_nonfinite_samples_do_not_poison_later_ticks() {
        let mut graph = Graph::compile(
            json!({
                "nodes":{
                    "x":{"op":"input","channel":0},
                    "square":{"op":"mul","a":"x","b":"x"},
                    "wet":{"op":"delay","input":"x","frames":1,"feedback":0.5}
                }, "outputs":["square","wet"]
            }),
            48000,
            1,
            0,
            2,
            5,
        )
        .unwrap();
        let mut out = [0.; 2];
        for (i, input) in [f32::MAX, f32::MAX, f32::NAN].into_iter().enumerate() {
            assert!(!graph.tick(i as u64, &[input], &[], &mut out));
            assert_eq!(out, [0., 0.]);
        }
        assert!(graph.tick(3, &[0.5], &[], &mut out));
        assert_eq!(out, [0.25, 0.]);
        assert!(graph.tick(4, &[0.], &[], &mut out));
        assert_eq!(out, [0., 0.5]);
    }

    #[test]
    fn biquad_is_identity_at_zero_db_and_shapes_bands() {
        for kind in ["low_shelf", "peak", "high_shelf"] {
            let mut g = Graph::compile(
                json!({
                    "nodes": {
                        "x": {"op": "input", "channel": 0},
                        "hz": {"op": "control", "value": 1000.0},
                        "db": {"op": "control", "value": 0.0},
                        "q": {"op": "control", "value": 1.0},
                        "eq": {"op": "biquad", "input": "x", "kind": kind, "hz": "hz", "db": "db", "q": "q"}
                    },
                    "outputs": ["eq"]
                }),
                48000,
                1,
                0,
                1,
                16,
            )
            .unwrap();
            for i in 0..8u64 {
                let s = (i as f32) * 0.1 - 0.3;
                let mut out = [0.0];
                assert!(g.tick(i, &[s], &[], &mut out));
                assert_eq!(out[0], s, "{kind}");
            }
            let db = g.control("db").unwrap();
            g.set(db, 12.0, 0);
            let mut out = [0.0];
            assert!(g.tick(8, &[1.0], &[], &mut out));
            assert!(out[0] > 1.0, "{kind} boosted sample: {}", out[0]);
        }
    }

    #[test]
    fn reject_malformed_nodes_cycles_and_excess_resources() {
        let compile = |spec| Graph::compile(spec, 48000, 1, 0, 2, 10);
        let input = json!({"op":"input","channel":0});
        for bad in [
            json!({"op":"input","channel":0,"unknown":true}),
            json!({"op":"input","channel":0.0}),
            json!({"op":"input","channel":1}),
            json!({"op":"backing","channel":0}),
            json!({"op":"missing"}),
            json!({"op":"sin","input":"missing"}),
            json!({"op":"abs","input":"bad"}),
            json!({"op":"delay","input":"x","frames":0}),
            json!({"op":"delay","input":"x","frames":1,"feedback":-1.0}),
            json!({"op":"delay","input":"x","frames":u64::MAX}),
            json!({"op":"control","value":1e100}),
            json!({"op":"control","value":0,"events":[{"frame":10,"value":1}]}),
            json!({"op":"control","value":0,"events":[{"frame":1,"value":1,"ramp":-1}]}),
            json!({"op":"control","value":0,"events":[{"frame":1,"value":1,"from":0}]}),
            json!({"op":"control","value":0,"events":[[1,2,3]]}),
            json!({"op":"control","value":0,"events":[{"frame":1,"value":1},{"frame":1,"value":2}]}),
        ] {
            assert!(
                compile(json!({"nodes":{"x":input,"bad":bad},"outputs":["x"]})).is_err(),
                "{bad}"
            );
        }
        let mut nodes = json!({"x":input});
        assert!(compile(json!({"nodes":nodes,"outputs":["missing"]})).is_err());
        assert!(compile(json!({"nodes":nodes,"outputs":["x","x","x"]})).is_err());
        assert!(compile(json!({"nodes":nodes,"outputs":[]})).is_err());
        nodes["a"] = json!({"op":"delay","input":"x","frames":1});
        nodes["b"] = json!({"op":"delay","input":"x","frames":MAX_DELAY});
        assert!(compile(json!({"nodes":nodes,"outputs":["x"]})).is_err());
        let many: BTreeMap<_, _> = (0..=MAX_NODES).map(|i| (i.to_string(), &input)).collect();
        assert!(compile(json!({"nodes":many,"outputs":["0"]})).is_err());
    }
}
