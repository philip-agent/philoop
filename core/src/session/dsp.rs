use super::*;
use crate::graph::Graph;

pub(super) enum Change {
    Bus(Option<Bus>),
    Level(usize, Stereo, u32),
    Insert(usize, Option<Box<dyn Effect>>),
    Control(usize, usize, f32, u32),
}

impl Change {
    pub fn apply(&mut self, buses: &mut Vec<Bus>) {
        match self {
            Self::Bus(bus) => buses.push(bus.take().unwrap()),
            Self::Level(i, level, ramp) => {
                let b = &mut buses[*i];
                b.from = b.current;
                b.target = *level;
                b.length = *ramp;
                b.elapsed = 0;
                if *ramp == 0 {
                    b.current = *level;
                }
            }
            Self::Insert(i, effect) => std::mem::swap(&mut buses[*i].effect, effect),
            Self::Control(i, index, value, ramp) => {
                let effect = buses[*i].effect.as_mut().unwrap();
                effect.controls().unwrap().set(*index, *value, *ramp);
            }
        }
    }
}

pub(super) struct Bus {
    pub parent: Option<usize>,
    current: Stereo,
    from: Stereo,
    target: Stereo,
    elapsed: u32,
    length: u32,
    effect: Option<Box<dyn Effect>>,
    sum: [f64; 2],
}

impl Bus {
    pub fn new(parent: Option<usize>, level: Stereo) -> Self {
        Self {
            parent,
            current: level,
            from: level,
            target: level,
            elapsed: 0,
            length: 0,
            effect: None,
            sum: [0.; 2],
        }
    }
    pub fn add(&mut self, x: Stereo) {
        self.sum[0] += x[0] as f64;
        self.sum[1] += x[1] as f64;
    }
    pub fn reset(&mut self) {
        self.sum = [0.; 2];
        if let Some(e) = &mut self.effect {
            e.reset();
        }
    }
    pub fn tick(&mut self, pos: u64) -> Stereo {
        let mut x = self.sum.map(|v| v as f32);
        self.sum = [0.; 2];
        if let Some(e) = &mut self.effect {
            x = e.tick(pos, x);
        }
        if self.elapsed < self.length {
            self.elapsed += 1;
            let t = self.elapsed as f64 / self.length as f64;
            self.current = std::array::from_fn(|i| {
                ((1. - t) * self.from[i] as f64 + t * self.target[i] as f64) as f32
            });
        }
        [x[0] * self.current[0], x[1] * self.current[1]]
    }
}

/// Independent additive stereo taps, with an optional inclusive final fade.
pub struct Delay {
    taps: Vec<(usize, Stereo)>,
    ring: Vec<Stereo>,
    cursor: usize,
    filled: usize,
    end: u64,
    fade: u64,
}
impl Delay {
    pub fn new(taps: Vec<(usize, Stereo)>, end: u64, fade: u64) -> Result<Self> {
        ensure!(
            taps.len() <= 64
                && taps
                    .iter()
                    .all(|(n, x)| (1..=4194304).contains(n) && finite(*x)),
            "invalid delay tap or delay budget exceeded"
        );
        let len = taps.iter().map(|t| t.0).max().unwrap_or(1);
        Ok(Self {
            taps,
            ring: vec![[0.; 2]; len],
            cursor: 0,
            filled: 0,
            end,
            fade: fade.min(end),
        })
    }
}
impl Effect for Delay {
    fn reset(&mut self) {
        self.cursor = 0;
        self.filled = 0;
    }
    fn tick(&mut self, position: u64, input: Stereo) -> Stereo {
        let n = self.ring.len();
        let mut y = input.map(f64::from);
        for &(shift, gain) in &self.taps {
            if self.filled >= shift {
                let past = self.ring[(self.cursor + n - shift) % n];
                for i in 0..2 {
                    y[i] += past[i] as f64 * gain[i] as f64;
                }
            }
        }
        self.ring[self.cursor] = input;
        self.cursor = (self.cursor + 1) % n;
        self.filled = (self.filled + 1).min(n);
        let left = self.end.saturating_sub(position);
        let scale = if left == 0 {
            0.0
        } else if left < self.fade {
            (left - 1) as f64 / (self.fade - 1) as f64
        } else {
            1.0
        };
        y.map(|v| (v * scale) as f32)
    }
}

/// The existing Live graph as a stereo insert. Control events follow
/// project position. DSP history starts cold on transport discontinuities.
pub struct Patch {
    graph: Graph,
    cold: bool,
}
impl Patch {
    pub fn new(graph: serde_json::Value, rate: u32, frames: u64) -> Result<Self> {
        Ok(Self {
            graph: Graph::compile(graph, rate, 2, 0, 2, frames)?,
            cold: true,
        })
    }
}
impl Effect for Patch {
    fn controls(&mut self) -> Option<&mut dyn Controls> {
        Some(self)
    }
    fn reset(&mut self) {
        self.cold = true;
    }
    fn tick(&mut self, position: u64, input: Stereo) -> Stereo {
        if self.cold {
            self.graph.reset(position);
            self.cold = false;
        }
        let mut out = [0.; 2];
        if !self.graph.tick(position, &input, &[], &mut out) {
            return [f32::NAN; 2];
        }
        out
    }
}

impl Controls for Patch {
    fn names(&self) -> BTreeMap<String, usize> {
        self.graph
            .names()
            .iter()
            .filter_map(|name| self.graph.control(name).map(|i| (name.clone(), i)))
            .collect()
    }
    fn set(&mut self, index: usize, value: f32, ramp: u32) {
        self.graph.set(index, value, ramp.into());
    }
}
