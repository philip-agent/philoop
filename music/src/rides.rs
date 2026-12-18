//! Playback-only mixer overrides. A release stays audible until the
//! authoring queue drains AND its last token reaches the follower.
//! Neither layer changes the score used for CAS, history or inspection.
use super::*;
use std::collections::BTreeMap;

type Control = (String, String);
#[derive(Default, Clone)]
pub(crate) struct Rides {
    released: BTreeMap<Control, f64>,
    held: BTreeMap<Control, f64>,
}

impl Rides {
    pub fn level(&self, id: &str, field: &str, original: f64) -> f64 {
        if self.held.is_empty() && self.released.is_empty() {
            return original;
        }
        let key = (id.to_owned(), field.to_owned());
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
            .map(|(id, _)| ("tracks".into(), id.clone()))
    }
}

impl Session {
    /// Hold a group of simultaneous faders, release it for persistence,
    /// cancel only the current drag, settle confirmed releases, or reject
    /// the whole local chain after a conflict. Always serialize with poll.
    pub fn ride(&mut self, phase: &str, edits: &[Value]) -> Result<()> {
        let mut next = self.score.rides.clone();
        match phase {
            "hold" | "release" => {
                ensure!(!self.blocked && !edits.is_empty(), "No playable gesture");
                next.held.clear();
                for edit in edits {
                    let p = edit["path"]
                        .as_array()
                        .filter(|p| p.len() == 3 && p[0] == "tracks")
                        .context("Expected a mixer path")?;
                    let id = p[1].as_str().context("Track ID")?;
                    ensure!(
                        self.score.raw["tracks"].get(id).is_some() || id == "backing",
                        "Missing track"
                    );
                    let field = p[2].as_str().context("Control name")?;
                    let value = edit["value"].as_f64().context("Fader value")?;
                    ensure!(
                        (field == "gain" && (0.0..=f32::MAX as f64).contains(&value))
                            || (field == "pan" && value.abs() <= 1.),
                        "Invalid fader"
                    );
                    next.held.insert((id.into(), field.into()), value);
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
            // In pattern mode the loop's own score keeps every other track
            // muted while a fader moves.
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
