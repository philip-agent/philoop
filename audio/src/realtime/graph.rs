use super::{Control, EqKind, Event, Graph, Op};
use std::f64::consts::TAU;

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

impl Event {
    pub(super) fn before(self, frame: u64) -> f64 {
        let elapsed = frame - self.frame;
        let target = f64::from(self.value);
        if elapsed >= self.ramp {
            target
        } else {
            self.from + (target - self.from) * (elapsed as f64 / self.ramp as f64)
        }
    }
}

impl Control {
    pub(super) fn seek(&mut self, frame: u64) {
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

impl Graph {
    pub fn value(&self, index: usize) -> f32 {
        self.values.get(index).copied().unwrap_or_default()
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
