use super::*;
use crate::graph::Graph;

pub(super) enum Change {
    Schedule(usize, crate::processor::Schedule),
    Bus(Option<Bus>),
    Level(usize, Stereo, u32),
    Insert(usize, Option<Box<dyn Effect>>, Option<usize>),
    Control(usize, usize, f32, u32),
}

impl Change {
    pub fn carry(&mut self, buses: &mut [Bus]) {
        let Self::Insert(_, Some(next), Some(from)) = self else {
            return;
        };
        let Some(previous) = buses[*from].effect.as_deref_mut() else {
            return;
        };
        fn patch(e: &mut dyn Effect) -> Option<&mut Patch> {
            (e as &mut dyn std::any::Any).downcast_mut::<Patch>()
        }
        if let (Some(a), Some(b)) = (patch(next.as_mut()), patch(previous)) {
            a.graph.carry(&mut b.graph);
            a.cold = b.cold;
        }
    }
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
            Self::Schedule(i, schedule) => buses[*i]
                .effect
                .as_mut()
                .unwrap()
                .scheduled()
                .unwrap()
                .replace(schedule),
            Self::Insert(i, effect, _) => {
                buses[*i].contextual = false;
                std::mem::swap(&mut buses[*i].effect, effect);
            }
            Self::Control(i, index, value, ramp) => {
                let effect = buses[*i].effect.as_mut().unwrap();
                effect.controls().unwrap().set(*index, *value, *ramp);
            }
        }
    }
}

pub(super) struct Bus {
    pub parent: Option<usize>,
    pub(super) current: Stereo,
    from: Stereo,
    target: Stereo,
    elapsed: u32,
    length: u32,
    pub(super) effect: Option<Box<dyn Effect>>,
    pub(super) contextual: bool,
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
            contextual: false,
            sum: [0.; 2],
        }
    }
    pub fn settle_level(&mut self) {
        self.current = self.target;
        self.elapsed = self.length;
    }
    pub fn add(&mut self, x: Stereo) {
        self.sum[0] += x[0] as f64;
        self.sum[1] += x[1] as f64;
    }
    pub fn fault(&mut self) -> Option<Fault> {
        self.effect.as_mut()?.scheduled()?.fault()
    }
    pub fn reset(&mut self) {
        self.sum = [0.; 2];
        if let Some(e) = &mut self.effect {
            e.reset();
        }
    }
    pub fn relocate(&mut self, pos: u64) {
        if let Some(e) = &mut self.effect {
            e.relocate(pos);
        }
    }
    pub fn ring_out(&mut self) {
        if let Some(e) = &mut self.effect {
            e.ring_out();
        }
    }
    pub fn tick(&mut self, pos: u64) -> Stereo {
        let mut x = self.sum.map(|v| v as f32);
        self.sum = [0.; 2];
        // Casting a finite f64 sum to stereo f32 can overflow. An insert
        // may discard its input entirely, so validate before calling it.
        if !finite(x) {
            return x;
        }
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
#[derive(Clone)]
pub struct Delay {
    taps: Vec<(usize, Stereo)>,
    ring: Vec<Stereo>,
    cursor: usize,
    filled: usize,
    end: u64,
    fade: u64,
}
impl Delay {
    pub(super) fn settings(&self) -> (Vec<(usize, Stereo)>, u64, u64) {
        (self.taps.clone(), self.end, self.fade)
    }
    pub(super) fn resume(&mut self, state: &Self) {
        self.cursor = state.cursor;
        self.filled = state.filled;
        self.ring.copy_from_slice(&state.ring);
    }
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
        let scale = if left == 0 || (left == 1 && self.fade > 0) {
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
#[derive(Clone)]
pub struct Patch {
    bypassed: bool,
    pub(super) graph: Graph,
    pub(super) cold: bool,
}
impl Patch {
    /// Park a detached patch in a spare slot. Its history stays with its
    /// identity through a rapid disconnect/reconnect at the same frontier.
    pub fn bypass(&mut self) {
        self.bypassed = true;
    }
    pub fn new(graph: serde_json::Value, rate: u32, frames: u64) -> Result<Self> {
        Ok(Self {
            bypassed: false,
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
    fn relocate(&mut self, position: u64) {
        if !self.cold {
            self.graph.relocate(position);
        }
    }
    fn tick(&mut self, position: u64, input: Stereo) -> Stereo {
        if self.cold {
            self.graph.reset(position);
            self.cold = false;
        }
        let mut out = [0.; 2];
        // A parked insert still owns one bounded graph tick per frame.
        // Let existing tails decay and oscillators follow automation without
        // recording the dry signal or replaying missed samples on return.
        if self.bypassed {
            if !self.graph.tick(position, &[0.; 2], &[], &mut out) {
                self.cold = true;
            }
            return input;
        }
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

#[test]
fn child_patch_failure_silences_the_first_invalid_frame_before_parent_can_mask_it() -> Result<()> {
    use serde_json::json;
    let mut s = Session::new(48000, 128, Output::Manual)?;
    let child = Patch::new(
        json!({
            "nodes":{"x":{"op":"control","value":1.0},
                "square":{"op":"mul","a":"x","b":"x"}},
            "outputs":["square"]
        }),
        48000,
        32,
    )?;
    let parent = Patch::new(
        json!({
            "nodes":{"fixed":{"op":"control","value":0.25}},
            "outputs":["fixed"]
        }),
        48000,
        32,
    )?;
    s.submit(
        0,
        1,
        vec![
            Edit::Bus {
                id: 1,
                parent: None,
                level: [1.; 2],
            },
            Edit::Bus {
                id: 2,
                parent: Some(1),
                level: [1.; 2],
            },
            Edit::Insert {
                id: 1,
                effect: Box::new(parent),
            },
            Edit::Insert {
                id: 2,
                effect: Box::new(child),
            },
        ],
    )?;
    s.play(0, vec![[0, 32]], false)?;
    assert_eq!(s.pull(3)?, [[0.25; 2]; 3]);
    s.submit(
        1,
        2,
        vec![Edit::Control {
            id: 2,
            name: "x".into(),
            value: 1e30,
            ramp: 0,
        }],
    )?;
    let mut out = [[1.; 2]; 8];
    let e = s.manual.as_mut().unwrap();
    e.process(&mut out);
    assert_eq!(out, [[0.; 2]; 8]);
    assert_eq!(
        (e.state.fault, e.state.fault_at, e.state.gaps),
        (Some(Fault::NonFinite), 3, 8)
    );
    Ok(())
}

#[test]
fn elapsed_bypass_ticks_filters_and_oscillators_at_song_time() -> Result<()> {
    let graph = serde_json::json!({
        "nodes":{
            "hz":{"op":"control","value":123.0,"events":[{"frame":128,"value":440.0,"ramp":333},{"frame":1024,"value":300.0,"ramp":45}]},
            "tone":{"op":"sine","hz":"hz"},
            "dry":{"op":"input","channel":0},
            "filter":{"op":"lowpass","hz":"hz","input":"dry"}
        },"outputs":["filter","tone"]
    });
    let new = || Patch::new(graph.clone(), 48000, 32768);
    for elapsed in [0, 1, 128, 4096, 24000] {
        let mut actual = new()?;
        let mut reference = new()?;
        for frame in 0..128 {
            assert_eq!(
                actual.tick(frame, [0.25; 2]),
                reference.tick(frame, [0.25; 2])
            );
        }
        actual.bypass();
        for frame in 128..128 + elapsed {
            reference.tick(frame, [0.; 2]);
            assert_eq!(actual.tick(frame, [0.7, -0.1]), [0.7, -0.1]);
        }
        let mut reconnected = new()?;
        reconnected.graph.carry(&mut actual.graph);
        reconnected.cold = actual.cold;
        for frame in 128 + elapsed..1152 + elapsed {
            assert_eq!(
                reconnected.tick(frame, [-0.125; 2]),
                reference.tick(frame, [-0.125; 2]),
                "after {elapsed} parked samples at frame {frame}"
            );
        }
    }
    Ok(())
}
