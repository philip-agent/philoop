use crate::time::Clock;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub type Keys = BTreeSet<(String, String)>;

pub struct Score {
    pub raw: Value,
    pub rate: u32,
    pub frames: u64,
    pub clock: Clock,
    pub files: Value,
    pub backing: Value,
    pub output: String,
    clip_inputs: Value,
    pub solos: usize,
}

pub fn supported(e: &Value) -> bool {
    let Some(p) = e["path"].as_array() else {
        return false;
    };
    if !(2..=3).contains(&p.len()) || !p.iter().all(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
        return false;
    }
    match p[0].as_str().unwrap() {
        "tracks" => {
            p.len() == 3
                && matches!(
                    p[2].as_str(),
                    Some("gain" | "pan" | "mute" | "solo" | "name")
                )
        }
        "clips" | "notes" => true,
        _ => false,
    }
}

fn number(v: Option<&Value>, default: f64) -> Result<f64> {
    v.map_or(Ok(default), |x| {
        x.as_f64()
            .filter(|n| n.is_finite())
            .context("expected finite number")
    })
}
fn integer(v: Option<&Value>, default: u64) -> Result<u64> {
    v.map_or(Ok(default), |x| {
        x.as_u64().context("expected nonnegative integer")
    })
}
fn solo(v: &Value) -> usize {
    usize::from(v["solo"] == true)
}

impl Score {
    pub fn load(mut data: Value) -> Result<Self> {
        let raw = data["score"].take();
        let rate = data["rate"].as_u64().context("rate")?.try_into()?;
        let frames = data["frames"].as_u64().context("frames")?;
        let clock = Clock::new(rate, frames, &raw)?;
        let solos = raw["tracks"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .map(solo)
            .sum();
        Ok(Self {
            raw,
            rate,
            frames,
            clock,
            files: data["files"].take(),
            backing: data["backing"].take(),
            clip_inputs: data["clip_inputs"].take(),
            output: data["output"].as_str().context("output")?.into(),
            solos,
        })
    }
    pub fn span(&self, v: &Value) -> Result<[u64; 2]> {
        self.clock.span(&self.raw, v)
    }
    pub fn levels(&self, id: &str) -> [f32; 2] {
        let t = &self.raw["tracks"][id];
        if t["mute"] == true || (self.solos > 0 && solo(t) == 0) {
            return [0.; 2];
        }
        let g = t["gain"].as_f64().unwrap_or(1.);
        let p = t["pan"].as_f64().unwrap_or(0.);
        [(g * (1. - p.max(0.))) as f32, (g * (1. + p.min(0.))) as f32]
    }
    fn validate(&self, kind: &str, id: &str) -> Result<()> {
        let Some(v) = self.raw[kind].get(id) else {
            ensure!(
                kind != "clips" || self.clip_inputs.get(id).is_none(),
                "clip {id} is routed directly by the project"
            );
            return Ok(());
        };
        let row = v.as_object().context("expected object")?;
        if kind == "tracks" {
            ensure!(
                v.get("name").is_none_or(Value::is_string)
                    && ["mute", "solo"]
                        .iter()
                        .all(|k| v.get(k).is_none_or(Value::is_boolean)),
                "invalid track fields"
            );
            ensure!(
                (0.0..=f32::MAX as f64).contains(&number(v.get("gain"), 1.)?)
                    && number(v.get("pan"), 0.)?.abs() <= 1.,
                "invalid gain or pan"
            );
            return Ok(());
        }
        let [a, b] = self.span(&v["span"])?;
        if kind == "notes" {
            ensure!(
                row.keys().all(|k| matches!(
                    k.as_str(),
                    "instrument" | "span" | "velocity" | "release" | "pitch" | "channel"
                )),
                "unknown note field"
            );
            let inst = v["instrument"].as_str().context("instrument")?;
            ensure!(
                self.raw["instruments"][inst]["op"] == "python",
                "unknown note instrument {inst}"
            );
            ensure!(
                integer(v.get("pitch"), 128)? <= 127
                    && (1..=127).contains(&integer(v.get("velocity"), 0)?)
                    && integer(v.get("release"), 0)? <= 127
                    && integer(v.get("channel"), 0)? <= 15,
                "invalid MIDI note"
            );
        } else {
            ensure!(
                row.keys().all(|k| matches!(
                    k.as_str(),
                    "take" | "span" | "gain" | "speed" | "offset" | "fade_in" | "fade_out"
                ) || (k == "track" && self.raw["tracks"].is_object())),
                "unknown clip field"
            );
            let take = v["take"].as_str().context("take")?;
            ensure!(self.raw["takes"][take].is_string(), "unknown take {take}");
            if let Some(track) = v.get("track") {
                ensure!(
                    track == "backing"
                        || self.raw["tracks"][track.as_str().context("track")?].is_object(),
                    "unknown track"
                );
            }
            let left = integer(v.get("fade_in"), 0)?;
            let right = integer(v.get("fade_out"), 0)?;
            ensure!(
                left != 1 && right != 1 && left.checked_add(right).is_some_and(|n| n <= b - a),
                "invalid clip fades"
            );
            integer(v.get("offset"), 0)?;
            number(v.get("gain"), 1.)?;
            number(v.get("speed"), 1.)?;
        }
        Ok(())
    }

    fn swap(&mut self, edit: &Value, keys: &mut Keys) -> Result<Value> {
        ensure!(
            supported(edit)
                && edit
                    .as_object()
                    .unwrap()
                    .keys()
                    .all(|k| k == "path" || k == "value"),
            "unsupported edit path"
        );
        let p = edit["path"].as_array().unwrap();
        let (kind, id) = (p[0].as_str().unwrap(), p[1].as_str().unwrap());
        let mut parent = &mut self.raw;
        for segment in &p[..p.len() - 1] {
            parent = parent
                .get_mut(segment.as_str().unwrap())
                .context("missing parent")?;
        }
        let parent = parent.as_object_mut().context("expected object")?;
        let key = p.last().unwrap().as_str().unwrap();
        let old = if let Some(v) = edit.get("value") {
            parent.insert(key.into(), v.clone())
        } else {
            Some(parent.remove(key).context("cannot remove missing key")?)
        };
        if kind == "tracks" && key == "solo" {
            self.solos -= usize::from(old.as_ref().is_some_and(|v| v == true));
            self.solos += usize::from(edit["value"] == true);
        }
        keys.insert((kind.into(), id.into()));
        let mut inverse = json!({"path":p});
        if let Some(old) = old {
            inverse["value"] = old
        }
        Ok(inverse)
    }

    pub fn apply(&mut self, edits: &[Value], keys: &mut Keys) -> Result<Vec<Value>> {
        let mut inverse = vec![];
        let result = (|| {
            for edit in edits {
                inverse.push(self.swap(edit, keys)?);
            }
            for (kind, id) in keys.iter() {
                self.validate(kind, id)?;
            }
            Ok(())
        })();
        inverse.reverse();
        if let Err(e) = result {
            self.restore(&inverse);
            return Err(e);
        }
        Ok(inverse)
    }
    pub fn restore(&mut self, inverse: &[Value]) {
        let mut keys = Keys::new();
        for edit in inverse {
            self.swap(edit, &mut keys)
                .expect("inverse of accepted edit");
        }
    }
}
