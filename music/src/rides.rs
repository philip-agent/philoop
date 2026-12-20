//! Playback-only mixer overrides. A release stays audible until the
//! authoring queue drains AND its last token reaches the follower.
//! Neither layer changes the score used for CAS, history or inspection.
use super::*;
use std::collections::BTreeMap;

/// The kind of row ("tracks", "channels", "dsp", "sends", or "fx_mix"), its ID and the knob.
type Control = (String, String, String);
#[derive(Default, Clone)]
pub(crate) struct Rides {
    released: BTreeMap<Control, f64>,
    held: BTreeMap<Control, f64>,
}

impl Rides {
    pub fn level(&self, kind: &str, id: &str, field: &str, original: f64) -> f64 {
        if self.held.is_empty() && self.released.is_empty() {
            return original;
        }
        let key = (kind.to_owned(), id.to_owned(), field.to_owned());
        self.held
            .get(&key)
            .or_else(|| self.released.get(&key))
            .copied()
            .unwrap_or(original)
    }
    fn keys(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.held
            .keys()
            .chain(self.released.keys())
            .map(|(kind, id, field)| {
                if kind == "tracks" && field == "stereo_sep" {
                    ("dsp".to_owned(), id.clone())
                } else {
                    (kind.clone(), id.clone())
                }
            })
    }
}

fn valid_track_target(score: &Value, id: &str) -> bool {
    score["tracks"].get(id).is_some()
        || id == "backing"
        || (score.get("playlist").is_some() && crate::playlist::insert_key(id).is_ok())
}

/// A mixer fader, pan, stereo separation, send gain, EQ control, FX slot mix,
/// or a channel's volume or pan knob.
fn control(score: &Value, edit: &Value) -> Result<(Control, f64)> {
    let p = edit["path"].as_array().context("Expected a mixer path")?;
    let value = edit["value"]
        .as_f64()
        .filter(|v| v.is_finite())
        .context("Fader value")?;
    let text = |i: usize| {
        p.get(i)
            .and_then(Value::as_str)
            .context("Expected a mixer path")
    };
    if p.len() == 3 && p[0] == "tracks" {
        let id = text(1)?;
        ensure!(valid_track_target(score, id), "Missing track");
        let field = text(2)?;
        ensure!(
            (field == "gain" && (0.0..=f32::MAX as f64).contains(&value))
                || (matches!(field, "pan" | "stereo_sep") && value.abs() <= 1.),
            "Invalid fader"
        );
        return Ok((("tracks".into(), id.into(), field.into()), value));
    }
    if p.len() == 4 && p[0] == "tracks" && p[2] == "sends" {
        let id = text(1)?;
        let dst = text(3)?;
        ensure!(
            valid_track_target(score, id) && valid_track_target(score, dst),
            "Missing track"
        );
        ensure!(
            (0.0..=f32::MAX as f64).contains(&value),
            "Invalid send gain"
        );
        return Ok((("sends".into(), id.into(), dst.into()), value));
    }
    if p.len() == 5 && p[0] == "tracks" && p[2] == "eq" {
        let id = text(1)?;
        ensure!(valid_track_target(score, id), "Missing track");
        let band = text(3)?;
        ensure!(matches!(band, "0" | "1" | "2"), "Invalid EQ band");
        let field = text(4)?;
        ensure!(
            (field == "db" && value.abs() <= crate::mixer::EQ_MAX_DB)
                || (field == "hz"
                    && (crate::mixer::EQ_MIN_HZ..=crate::mixer::EQ_MAX_HZ).contains(&value))
                || (field == "width" && (0.0..=1.0).contains(&value)),
            "Invalid EQ value"
        );
        return Ok((("dsp".into(), id.into(), format!("{band}.{field}")), value));
    }
    if p.len() == 4 && p[0] == "playlist" && p[1] == "channels" {
        let id = text(2)?;
        ensure!(
            score["playlist"]["channels"].get(id).is_some(),
            "Missing channel"
        );
        let field = text(3)?;
        ensure!(
            (field == "volume" && (0.0..=crate::playlist::MAX_VOLUME).contains(&value))
                || (field == "pan" && value.abs() <= 1.),
            "Invalid fader"
        );
        return Ok((("channels".into(), id.into(), field.into()), value));
    }
    if p.len() == 4 && p[0] == "playlist" && p[1] == "fx" && p[3] == "mix" {
        let id = text(2)?;
        ensure!(score["effects"].get(id).is_some(), "Missing effect");
        ensure!((0.0..=1.0).contains(&value), "Invalid FX mix");
        return Ok((("fx_mix".into(), id.into(), "mix".into()), value));
    }
    anyhow::bail!("Expected a mixer path")
}

impl Session {
    /// Hold a group of simultaneous faders and knobs, release it for
    /// persistence, cancel only the current drag, settle confirmed
    /// releases, or reject the whole local chain after a conflict. Mixer
    /// faders take `["tracks", id, "gain" | "pan"]`, channel knobs
    /// `["playlist", "channels", id, "volume" | "pan"]`. Always serialize
    /// with poll.
    pub fn ride(&mut self, phase: &str, edits: &[Value]) -> Result<()> {
        let mut next = self.score.rides.clone();
        match phase {
            "hold" | "release" => {
                ensure!(!self.blocked && !edits.is_empty(), "No playable gesture");
                next.held.clear();
                for edit in edits {
                    let (key, value) = control(&self.score.raw, edit)?;
                    next.held.insert(key, value);
                }
                if phase == "release" {
                    next.released.append(&mut next.held);
                }
            }
            "cancel" => next.held.clear(),
            "settle" => next.released.clear(),
            "reject" => next = Rides::default(),
            _ => anyhow::bail!("Unknown gesture phase"),
        }
        let keys: Keys = self.score.rides.keys().chain(next.keys()).collect();
        if keys.is_empty() {
            return Ok(());
        }
        let old = std::mem::replace(&mut self.score.rides, next);
        if let Some(audio) = &mut self.audio {
            // In pattern mode the loop's own score follows the same rides.
            let score = match &mut self.looped {
                Some(looped) => {
                    looped.score.rides = self.score.rides.clone();
                    &looped.score
                }
                None => &self.score,
            };
            if let Err(e) = audio.update(score, &keys, false, self.version + 1) {
                if matches!(phase, "hold" | "release") {
                    if let Some(looped) = &mut self.looped {
                        looped.score.rides = old.clone();
                    }
                    self.score.rides = old;
                } else {
                    self.stop.stop();
                    self.release();
                }
                return Err(e);
            }
        }
        self.version += 1;
        Ok(())
    }
}
