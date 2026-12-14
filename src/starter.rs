//! Native implementation of roomful/voices.py. Endpin authenticates the
//! actual project source against these reviewed identities before dispatch.
use anyhow::{bail, Context, Result};
use endpin_session::{Delay, Effect, Processor, Registry, Voice};
use serde_json::Value;
use std::{f64::consts::TAU, sync::Arc};

const IDENTITIES: [&str; 2] = [
    "6240c876bef945013778eb49c5e16c5705cbeeef3ddf60191dfdebf21e8501ac",
    "de229e6fa8c88ee0c6c40dc52c68de478d51eae7c0ce768a4b1492963788f60c",
];

pub fn registry() -> Registry {
    let mut registry = Registry::default();
    for hash in IDENTITIES {
        registry.register(hash, Arc::new(Starter));
    }
    registry
}

struct Starter;
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Keys,
    Pad,
    Bass,
    Pluck,
}

fn tone(spec: &Value) -> Result<Tone> {
    Ok(match spec["params"]["voice"].as_str() {
        Some("Keys") => Tone::Keys,
        Some("Pad") => Tone::Pad,
        Some("Bass") => Tone::Bass,
        Some("Pluck") => Tone::Pluck,
        _ => bail!("Unknown starter instrument {}", spec["params"]["voice"]),
    })
}

// Validate the source contract even when there are no notes. The bass
// generator never reads delay. Additional user parameters are inert.
fn starter_delay(spec: &Value) -> Result<i64> {
    let caps = &spec["capabilities"];
    if caps.get("channels").is_some_and(|n| n != 2)
        || caps.get("block").is_some()
        || caps["range"] == true
    {
        bail!("Starter instruments require whole-song processing with stereo output.")
    }
    if tone(spec)? == Tone::Bass {
        return Ok(0);
    }
    spec["params"]["delay"]
        .as_i64()
        .context("Starter delay must be an integer number of frames")
}

// voices.py never reads the input bus. Only MIDI events can excite it.
// With no events, its generated signal and every delay tap are exactly zero.
struct EventlessStarter;
impl Effect for EventlessStarter {
    fn clone_stateless(&self) -> Option<Box<dyn Effect>> {
        Some(Box::new(EventlessStarter))
    }
    fn tick(&mut self, _position: u64, _input: [f32; 2]) -> [f32; 2] {
        [0.; 2]
    }
    fn reset(&mut self) {}
}

impl Processor for Starter {
    fn voice(
        &self,
        spec: &Value,
        _id: &str,
        note: &Value,
        span: [u64; 2],
        rate: u32,
        _frames: u64,
    ) -> Result<(Arc<dyn Voice>, u64)> {
        let tone = tone(spec)?;
        let release = match tone {
            Tone::Keys => 0.72,
            Tone::Pad => 0.85,
            Tone::Bass => 0.09,
            Tone::Pluck => 0.35,
        };
        let rate = f64::from(rate);
        let gate = (span[1] - span[0]) as f64 / rate;
        let voice = NoteVoice {
            tone,
            rate,
            gate,
            release,
            omega: frequency(note["pitch"].as_f64().context("Missing pitch")?),
            scale: note["velocity"].as_f64().context("Missing velocity")? / 110.,
        };
        let tail =
            (((gate + release) * rate).round_ties_even() as u64).saturating_sub(span[1] - span[0]);
        Ok((Arc::new(voice), tail))
    }
    fn insert(&self, spec: &Value, _rate: u32, _frames: u64) -> Result<Option<Box<dyn Effect>>> {
        starter_delay(spec)?;
        if spec
            .get("events")
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        {
            bail!("Starter inserts with explicit events require WAV export.")
        }
        Ok(Some(Box::new(EventlessStarter)))
    }
    fn effect(&self, spec: &Value, rate: u32, frames: u64) -> Result<Option<Box<dyn Effect>>> {
        let delay = starter_delay(spec)?;
        let mut taps = vec![];
        for (i, level) in [0.24, 0.15, 0.09, 0.055].into_iter().enumerate() {
            let shift = delay.saturating_mul(i as i64 + 1);
            if shift > 0 && (shift as u64) < frames {
                let mut stereo = [0.; 2];
                stereo[(i + 1) % 2] = level;
                taps.push((usize::try_from(shift)?, stereo));
            }
        }
        Ok(Some(Box::new(Delay::new(
            taps,
            frames,
            frames.min((0.06 * f64::from(rate)) as u64),
        )?)))
    }
}

fn frequency(pitch: f64) -> f64 {
    TAU * 440. * 2f64.powf((pitch - 69.) / 12.)
}

struct NoteVoice {
    tone: Tone,
    rate: f64,
    gate: f64,
    release: f64,
    omega: f64,
    scale: f64,
}
impl Voice for NoteVoice {
    fn sample(&self, age: u64) -> [f32; 2] {
        let t = age as f64 / self.rate;
        let phase = self.omega * t;
        let attack = if self.tone == Tone::Pad { 0.19 } else { 0.006 };
        let envelope = (t / attack).min(1.)
            * (1. - (t - self.gate).max(0.) / self.release)
                .max(0.)
                .powi(2);
        let signal = match self.tone {
            Tone::Keys => {
                let tine = (phase * 2.003).sin() * (-6. * t).exp();
                ((phase + 0.82 * tine).sin() + 0.32 * (phase * 1.002).sin() + 0.23 * tine)
                    * 0.16
                    * (-1.65 * t).exp()
            }
            Tone::Pad => {
                ((phase * 0.997).sin()
                    + (phase * 1.003).sin()
                    + 0.38 * (phase * 2.001).sin()
                    + 0.14 * (phase * 3.).sin())
                    * 0.041
            }
            Tone::Bass => 0.23 * (1.4 * phase.sin() + 0.46 * (2. * phase).sin()).tanh(),
            Tone::Pluck => 0.12 * (phase.sin() + 0.42 * (phase * 3.).sin()) * (-13. * t).exp(),
        };
        [(signal * envelope * self.scale) as f32; 2]
    }
}

/// Independent reference tone, only on explicit headphone audition.
pub struct Reference(pub f64, pub u64);
impl Voice for Reference {
    fn sample(&self, age: u64) -> [f32; 2] {
        let t = age as f64 / self.1 as f64;
        let envelope = (t * 200.).min(1.).min(((0.18 - t) * 100.).max(0.));
        [(0.08 * envelope * (frequency(self.0) * t).sin()) as f32; 2]
    }
}

#[test]
fn both_roles_validate_the_starter_contract_before_any_notes() {
    use serde_json::json;
    let supported = json!({"params":{"voice":"Bass"}, "inputs":{}, "automation":{},
                           "capabilities":{"channels":2}, "events":[]});
    assert!(Starter.effect(&supported, 48000, 4096).is_ok());
    assert!(Starter.insert(&supported, 48000, 4096).is_ok());
    for bad in [
        json!({"params":{"voice":"Unknown","delay":128}}),
        json!({"params":{"voice":"Keys"}}),
        json!({"params":{"voice":"Pad","delay":1.5}}),
        json!({"params":{"voice":"Bass"},"capabilities":{"channels":1}}),
        json!({"params":{"voice":"Bass"},"capabilities":{"block":128}}),
        json!({"params":{"voice":"Bass"},"capabilities":{"range":true}}),
    ] {
        assert!(Starter.effect(&bad, 48000, 4096).is_err(), "{bad}");
        assert!(Starter.insert(&bad, 48000, 4096).is_err(), "{bad}");
    }
}

#[test]
fn reviewed_starter_matches_both_checkout_line_endings() {
    use sha2::{Digest, Sha256};
    let lf = include_str!("../roomful/voices.py").replace("\r\n", "\n");
    for (bytes, expected) in [lf.clone(), lf.replace('\n', "\r\n")]
        .iter()
        .zip(IDENTITIES)
    {
        assert_eq!(format!("{:x}", Sha256::digest(bytes)), expected);
    }
}
