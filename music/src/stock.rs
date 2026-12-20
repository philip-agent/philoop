//! Stateless oscillators, addressed by note age even after a seek.
use crate::{Processor, Voice};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::sync::Arc;
pub(crate) struct Stock;

const WAVE: &str = "sine";
const GAIN: f64 = 0.2;
const ATTACK: f64 = 0.005;
const RELEASE: f64 = 0.1;
const SEED: u64 = 1;

pub(crate) fn defaults() -> Value {
    serde_json::json!({"wave":WAVE,"attack":ATTACK,"release":RELEASE,"gain":GAIN,"seed":SEED})
}

pub(crate) fn validate(n: &Value) -> Result<()> {
    ensure!(
        crate::arrange::object(n)?
            .keys()
            .all(|k| matches!(k.as_str(), "op" | "params")),
        "stock expects params only"
    );
    if let Some(p) = n.get("params") {
        for (key, v) in crate::arrange::object(p)? {
            match key.as_str() {
                "wave" => ensure!(
                    matches!(
                        v.as_str(),
                        Some("sine" | "triangle" | "saw" | "square" | "noise")
                    ),
                    "unknown wave"
                ),
                "attack" | "release" | "gain" => ensure!(
                    (0.0..=60.).contains(&v.as_f64().context("expected number")?),
                    "invalid {key}"
                ),
                "seed" => ensure!(v.is_u64(), "invalid seed"),
                _ => anyhow::bail!("unknown stock parameter {key}"),
            }
        }
    }
    Ok(())
}
struct Oscillator {
    wave: String,
    frequency: f64,
    gain: f64,
    attack: f64,
    gate: u64,
    release: u64,
    seed: u64,
}
impl Voice for Oscillator {
    fn sample(&self, age: u64) -> [f32; 2] {
        let p = (age as f64 * self.frequency).fract();
        let signal = match self.wave.as_str() {
            "triangle" => 1. - 4. * (p - 0.5).abs(),
            "saw" => 2. * p - 1.,
            "square" => {
                if p < 0.5 {
                    1.
                } else {
                    -1.
                }
            }
            "noise" => {
                let x = (age ^ self.seed).wrapping_mul(0x9e3779b97f4a7c15);
                let x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
                (x ^ (x >> 27)) as i64 as f64 / i64::MAX as f64
            }
            _ => (p * std::f64::consts::TAU).sin(),
        };
        let env = if self.attack == 0. {
            1.
        } else {
            (age.min(self.gate) as f64 / self.attack).min(1.)
        };
        let tail = 1. - age.saturating_sub(self.gate) as f64 / self.release.max(1) as f64;
        [(signal * self.gain * env * tail) as f32; 2]
    }
}
impl Processor for Stock {
    fn voice(
        &self,
        spec: &Value,
        id: &str,
        n: &Value,
        [start, stop]: [u64; 2],
        rate: u32,
        _: u64,
    ) -> Result<(Arc<dyn Voice>, u64)> {
        let p = &spec["params"];
        let release = (p["release"].as_f64().unwrap_or(RELEASE) * rate as f64).round() as u64;
        let fine = n["fine_pitch"].as_f64().unwrap_or(0.0);
        let osc = Oscillator {
            wave: p["wave"].as_str().unwrap_or(WAVE).into(),
            frequency: 440.
                * 2f64.powf((n["pitch"].as_f64().context("pitch")? + fine / 100.0 - 69.) / 12.)
                / rate as f64,
            gain: p["gain"].as_f64().unwrap_or(GAIN)
                * n["velocity"].as_f64().context("velocity")?
                / 127.,
            attack: p["attack"].as_f64().unwrap_or(ATTACK) * rate as f64,
            gate: stop - start,
            release,
            seed: id.bytes().fold(p["seed"].as_u64().unwrap_or(SEED), |a, b| {
                a.wrapping_mul(31) ^ b as u64
            }),
        };
        Ok((Arc::new(osc), release))
    }
}
