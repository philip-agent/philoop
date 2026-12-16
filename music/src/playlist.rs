//! Reusable event material. A placement owns a time and a display lane.
//! Only the instrument (or the sampler's output) determines where it sounds.
//! Resolve into transient rows at the common graph and Session boundary.
use crate::{arrange::object, time::Clock};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const PPQ: u64 = 960;
pub const STEP: u64 = PPQ / 4;
pub const BAR: u64 = 4 * PPQ;
pub const LANES: u16 = 256;
const LIMIT: usize = 262_144;
const PREFIX: &str = "@pattern/";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Playlist {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub panels: BTreeMap<String, Panel>,
    pub patterns: BTreeMap<String, Pattern>,
    pub placements: BTreeMap<String, Placement>,
    pub samplers: BTreeMap<String, Sampler>,
    pub markers: BTreeMap<String, u64>,
    pub lanes: BTreeMap<String, u16>,
    pub renders: BTreeMap<String, Render>,
    /// Printed media keyed by take, so moving or trimming a clip keeps
    /// its origin. A recipe is inert until an explicit render request.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub recipes: BTreeMap<String, Recipe>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bypassed: BTreeMap<String, (String, usize)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    pub name: String,
    pub pins: BTreeSet<String>,
}

/// Expose declared controls even before a value has been written. Merely
/// opening or pinning one must not materialize defaults in the signal path.
pub fn instrument_controls(spec: &Value) -> BTreeMap<String, Value> {
    let mut params = BTreeMap::new();
    match spec["op"].as_str() {
        Some("stock") => params.extend(crate::stock::defaults().as_object().unwrap().clone()),
        Some("processor") => {
            for control in spec["spec"]["controls"].as_array().into_iter().flatten() {
                if let Some(name) = control["name"]
                    .as_str()
                    .filter(|n| !matches!(*n, "gate" | "freq"))
                {
                    // Level scales the note's velocity, independently of the free-running default.
                    params.insert(
                        name.into(),
                        if name == "level" {
                            json!(1.0)
                        } else {
                            control["default"].clone()
                        },
                    );
                }
            }
        }
        _ => {}
    }
    if let Some(explicit) = spec["params"].as_object() {
        params.extend(explicit.clone());
    }
    params
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub output_sha256: String,
    pub project: Value,
    pub inputs: BTreeMap<String, String>,
    pub renderer: String,
    pub digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Render {
    pub clip: String,
    pub instruments: Vec<String>,
    pub samplers: BTreeSet<String>,
    pub effects: Vec<String>,
    pub clips: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pattern {
    /// For occurrence edits only. A comparison can carry a shared change
    /// through a sibling's detached repeat without guessing from its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variation_of: Option<String>,
    /// The local decisions at detachment, including deleted hits. Absent
    /// provenance on an older copy cannot authorize a selective reversal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_events: Option<BTreeSet<String>>,
    pub name: String,
    pub instrument: String,
    pub length: u64,
    pub events: BTreeMap<String, Note>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub tick: u64,
    pub duration: u64,
    pub pitch: u8,
    pub velocity: u8,
    /// Stereo balance in percent. Center is implicit.
    #[serde(default, skip_serializing_if = "center")]
    pub pan: i8,
}
fn center(pan: &i8) -> bool {
    *pan == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub pattern: String,
    pub tick: u64,
    pub lane: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sampler {
    pub track: String,
    pub pads: BTreeMap<u8, Pad>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pad {
    pub take: String,
    /// One-shot length in project frames, independent of the grid and tempo.
    pub frames: u64,
}

pub fn beat(tick: u64) -> Value {
    json!(format!("{tick}/{PPQ}"))
}

pub fn frame(score: &Value, rate: u32, tick: u64) -> Result<u64> {
    crate::beat_frame(score, rate, &beat(tick))
}

pub(crate) fn generated(key: &str) -> bool {
    key.starts_with(PREFIX)
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty()
        && id.len() <= 96
        && !id.contains('/')
        && !id.chars().any(char::is_control)
}

impl Playlist {
    pub fn read(score: &Value) -> Result<Self> {
        serde_json::from_value(
            score
                .get("playlist")
                .context("Score has no playlist")?
                .clone(),
        )
        .context("Invalid playlist")
    }

    /// Validate the whole selection before emitting a single copy-on-write.
    pub fn selection_edits(
        &self,
        pattern: &str,
        placement: Option<&str>,
        notes: BTreeMap<String, Option<Note>>,
        new_id: &str,
    ) -> Result<Vec<Value>> {
        self.event_edits(pattern, placement, notes, false, new_id)
    }

    pub fn hit_edits(
        &self,
        pattern: &str,
        event: &str,
        placement: Option<&str>,
        note: Option<Note>,
        insert: bool,
        new_id: &str,
    ) -> Result<Vec<Value>> {
        self.event_edits(
            pattern,
            placement,
            BTreeMap::from([(event.to_owned(), note)]),
            insert,
            new_id,
        )
    }

    fn event_edits(
        &self,
        pattern: &str,
        placement: Option<&str>,
        mut notes: BTreeMap<String, Option<Note>>,
        insert: bool,
        new_id: &str,
    ) -> Result<Vec<Value>> {
        let p = self.patterns.get(pattern).context("Missing pattern")?;
        for (event, note) in &notes {
            ensure!(valid_id(event), "Invalid event ID");
            ensure!(
                p.events.contains_key(event) != insert && (!insert || note.is_some()),
                "Missing or replaced selected event"
            );
        }
        notes.retain(|event, note| p.events.get(event) != note.as_ref());
        if let Some(id) = placement {
            ensure!(
                self.placements
                    .get(id)
                    .is_some_and(|p| p.pattern == pattern),
                "Selection no longer refers to this placement"
            );
        }
        if notes.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(id) = placement.filter(|_| {
            self.placements
                .values()
                .filter(|p| p.pattern == pattern)
                .nth(1)
                .is_some()
        }) {
            ensure!(
                valid_id(new_id) && !self.patterns.contains_key(new_id),
                "Choose a new pattern ID"
            );
            let mut copy = p.clone();
            copy.variation_of = Some(pattern.to_owned());
            copy.local_events = Some(notes.keys().cloned().collect());
            copy.name.push_str(" · copy");
            for (event, note) in notes {
                if let Some(n) = note {
                    copy.events.insert(event, n);
                } else {
                    copy.events.remove(&event);
                }
            }
            return Ok(vec![
                json!({"path":["playlist","patterns",new_id],"value":copy}),
                json!({"path":["playlist","placements",id,"pattern"],"value":new_id}),
            ]);
        }
        Ok(notes
            .into_iter()
            .map(|(event, note)| {
                let mut edit = json!({"path":["playlist","patterns",pattern,"events",event]});
                if let Some(n) = note {
                    edit["value"] = json!(n);
                }
                edit
            })
            .collect())
    }

    /// Return a bypassed insert to its old slot on the same track.
    /// Connecting elsewhere is an explicit move to the end of the chain.
    pub fn route_effect(
        &self,
        track: &str,
        effects: &[String],
        id: &str,
        connected: bool,
    ) -> Result<Vec<Value>> {
        let mut order = effects.to_vec();
        let mut slots = self.bypassed.clone();
        let pos = order.iter().position(|e| e == id);
        if connected {
            ensure!(pos.is_none(), "Insert already connected");
            let i = slots
                .remove(id)
                .filter(|(t, _)| t == track)
                .map_or(order.len(), |(_, i)| i.min(order.len()));
            order.insert(i, id.into());
        } else {
            let i = pos.context("Insert is not on this track")?;
            order.remove(i);
            slots.insert(id.into(), (track.into(), i));
        }
        let mut edits = vec![json!({"path":["tracks",track,"effects"],"value":order})];
        if slots != self.bypassed {
            let mut edit = json!({"path":["playlist","bypassed"]});
            if !slots.is_empty() {
                edit["value"] = json!(slots);
            }
            edits.push(edit);
        }
        Ok(edits)
    }

    pub fn clone_at(&mut self, placement: &str, id: &str) -> Result<()> {
        ensure!(
            valid_id(id) && !self.patterns.contains_key(id),
            "Choose a new pattern ID"
        );
        let place = self
            .placements
            .get_mut(placement)
            .context("Unknown placement")?;
        let mut pattern = self
            .patterns
            .get(&place.pattern)
            .context("Unknown pattern")?
            .clone();
        pattern.variation_of = None;
        pattern.local_events = None;
        pattern.name.push_str(" · copy");
        self.patterns.insert(id.into(), pattern);
        place.pattern = id.into();
        Ok(())
    }

    pub fn edit(&self) -> Value {
        json!({"path":["playlist"],"value":self})
    }

    /// Remove the printed clip and reconnect a track. Apply these score
    /// edits and the updated playlist together, also during layout preflight.
    pub fn restore(&mut self, track: &str) -> Result<Vec<Value>> {
        let render = self
            .renders
            .remove(track)
            .context("Track is already live")?;
        self.lanes.remove(&render.clip);
        let mut edits = vec![
            json!({"path":["clips",render.clip]}),
            json!({"path":["tracks",track,"instruments"],"value":render.instruments}),
            json!({"path":["tracks",track,"effects"],"value":render.effects}),
        ];
        for (id, clip) in render.clips {
            edits.push(json!({"path":["clips",id],"value":clip}));
        }
        Ok(edits)
    }

    pub(crate) fn validate(&self, score: &Value, clock: &Clock, frames: u64) -> Result<()> {
        let tracks = score.get("tracks").map(object).transpose()?;
        for (id, panel) in &self.panels {
            let spec = &score["instruments"][id];
            let controls = instrument_controls(spec);
            ensure!(
                spec.is_object()
                    && valid_id(&panel.name)
                    && panel.pins.iter().all(|k| controls.contains_key(k)),
                "Panel {id} needs an instrument and existing parameters"
            );
        }
        for (take, recipe) in &self.recipes {
            ensure!(
                score["takes"][take].is_string() && recipe.project.is_object(),
                "Missing printed take or graph"
            );
            let output = recipe.project["output"]
                .as_str()
                .context("Expected printed output")?;
            philoop_engine::batch::project::validate(&recipe.project, &[output.to_owned()])?;
            ensure!(
                philoop_engine::batch::digest(&recipe.project)? == recipe.digest
                    && philoop_engine::batch::project::files(&recipe.project)
                        == recipe.inputs.keys().map(String::as_str).collect(),
                "Printed graph or its input list changed for {take}"
            );
            ensure!(
                score["clips"]
                    .get(take)
                    .is_none_or(|clip| clip["take"] == *take),
                "Keep the printed take on its original clip"
            );
            for name in recipe.inputs.keys() {
                ensure!(
                    score["takes"]
                        .as_object()
                        .is_some_and(|m| m.values().any(|v| v == name)),
                    "Keep the original recipe input {name}"
                );
            }
        }
        for (id, s) in &self.samplers {
            ensure!(
                valid_id(id)
                    && score["instruments"].get(id).is_none()
                    && (s.track == "backing"
                        || tracks.is_some_and(|rows| rows.contains_key(&s.track))),
                "Invalid sampler or output {id}"
            );
            ensure!(
                self.renders
                    .get(&s.track)
                    .is_none_or(|r| r.samplers.contains(id)),
                "Restore live playback before routing sampler {id} to {}",
                s.track
            );
            for (&pitch, pad) in &s.pads {
                ensure!(
                    pitch <= 127 && pad.frames > 0 && score["takes"][&pad.take].is_string(),
                    "Sampler {id} needs a valid take and length at pitch {pitch}"
                );
            }
        }
        for (id, p) in &self.patterns {
            ensure!(
                valid_id(id) && !p.name.trim().is_empty() && p.length > 0,
                "Invalid pattern {id}"
            );
            let sampler = self.samplers.get(&p.instrument);
            ensure!(
                sampler.is_some()
                    || matches!(
                        score["instruments"][&p.instrument]["op"].as_str(),
                        Some("native" | "stock" | "processor")
                    ),
                "Pattern {id} requires a single playable instrument"
            );
            for (key, note) in &p.events {
                ensure!(
                    valid_id(key)
                        && note.pitch <= 127
                        && (-100..=100).contains(&note.pan)
                        && (1..=127).contains(&note.velocity)
                        && note.duration > 0
                        && note.tick < p.length
                        && note.tick.checked_add(note.duration).is_some(),
                    "Invalid event {key} in {id}"
                );
                ensure!(
                    sampler.is_none_or(|s| s.pads.contains_key(&note.pitch)),
                    "No sampler pad for event {key} at pitch {}",
                    note.pitch
                );
            }
        }
        for (label, &at) in &self.markers {
            ensure!(
                !label.trim().is_empty() && at <= frames,
                "Invalid marker {label}"
            );
        }
        for (clip, &lane) in &self.lanes {
            ensure!(
                lane < LANES
                    && (score["clips"].get(clip).is_some()
                        || self.renders.values().any(|r| r.clips.contains_key(clip))),
                "Invalid audio lane for {clip}"
            );
        }
        if self.renders.is_empty() {
            return Ok(());
        }
        // A render temporarily removes its live routes. Keep the IDs reserved
        // so another track can't play them or prevent restoration.
        let mut voices = BTreeSet::new();
        let mut inserts = BTreeSet::new();
        let mut parked = BTreeSet::new();
        for (_, row) in tracks.into_iter().flatten() {
            voices.extend(crate::arrange::names(row, "instruments")?);
            inserts.extend(crate::arrange::names(row, "effects")?);
        }
        for (track, render) in &self.renders {
            let row = &score["tracks"][track];
            ensure!(
                score["clips"][&render.clip]["track"] == *track
                    && tracks.is_some_and(|rows| rows.contains_key(track))
                    && ["instruments", "effects"].iter().all(|&k| row
                        .get(k)
                        .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)))
                    && render
                        .instruments
                        .iter()
                        .all(|i| score["instruments"].get(i).is_some() && voices.insert(i.as_str()))
                    && render
                        .samplers
                        .iter()
                        .all(|id| self.samplers.get(id).is_some_and(|s| s.track == *track))
                    && render
                        .effects
                        .iter()
                        .all(|i| score["effects"].get(i).is_some() && inserts.insert(i.as_str())),
                "Invalid render on {track}. Restore live playback before changing its routing."
            );
            for (id, clip) in &render.clips {
                ensure!(
                    !id.is_empty()
                        && !generated(id)
                        && parked.insert(id)
                        && clip["track"].as_str().unwrap_or("backing") == track
                        && score["clips"].get(id).is_none(),
                    "Invalid render source clip {id}"
                );
                crate::score::Score::validate_clip(score, clock, clip)
                    .with_context(|| format!("Invalid render source clip {id}"))?;
            }
        }
        Ok(())
    }
}

pub fn occurrence_id(placement: &str, event: &str) -> String {
    format!("{PREFIX}{placement}/{event}")
}

pub(crate) fn expand(raw: &mut Value, clock: &Clock, frames: u64) -> Result<()> {
    if raw.get("playlist").is_none() {
        return Ok(());
    }
    for kind in ["notes", "clips"] {
        ensure!(
            crate::arrange::rows(raw, kind)?.all(|(key, _)| !generated(key)),
            "Reserved pattern event ID in {kind}"
        );
    }
    let list = Playlist::read(raw)?;
    list.validate(raw, clock, frames)?;
    let position = |tick| clock.position(&json!({"beat":beat(tick)}));
    let mut remaining = LIMIT;
    for (key, place) in &list.placements {
        let p = list
            .patterns
            .get(&place.pattern)
            .with_context(|| format!("Unknown pattern in placement {key}"))?;
        let at = |delta| {
            position(
                place
                    .tick
                    .checked_add(delta)
                    .context("Pattern position overflow")?,
            )
        };
        ensure!(
            valid_id(key)
                && place.lane < LANES
                && at(0)? < at(p.length)?
                && at(p.length)? <= frames,
            "Placement {key} outside playlist"
        );
        remaining = remaining
            .checked_sub(p.events.len())
            .context("Too many placed pattern events")?;
        let sampler = list.samplers.get(&p.instrument);
        for (event, n) in &p.events {
            let id = occurrence_id(key, event);
            let a = at(n.tick)?;
            ensure!(a < frames, "Event outside song in placement {key}");
            if let Some(s) = sampler {
                if list.renders.contains_key(&s.track) {
                    continue;
                }
                let pad = &s.pads[&n.pitch];
                let b = a.saturating_add(pad.frames).min(frames);
                raw["clips"][&id] = json!({"track":s.track,"take":pad.take,"span":[a,b],"gain":n.velocity as f64 / 127.});
            } else {
                let b = at(n.tick + n.duration)?.min(frames);
                ensure!(a < b, "Event shorter than a frame in placement {key}");
                raw["notes"][&id] = json!({"instrument":p.instrument,"pitch":n.pitch,"velocity":n.velocity,"span":[a,b]});
            }
            if n.pan != 0 {
                raw[if sampler.is_some() { "clips" } else { "notes" }][id]["pan"] =
                    json!(f64::from(n.pan) / 100.);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::Score;

    #[test]
    fn expansion_preserves_absent_score_maps() -> Result<()> {
        for sampler in [false, true] {
            let mut score = json!({
                "tracks":{"drums":{}},
                "playlist":{
                    "patterns":{"beat":{"name":"Pulse","instrument":"kit","length":3840,
                        "events":{"one":{"tick":0,"duration":240,"pitch":36,"velocity":110}}}},
                    "placements":{"first":{"pattern":"beat","tick":0,"lane":2}}
                }
            });
            if sampler {
                score["takes"] = json!({"Kick":"kick.wav"});
                score["playlist"]["samplers"] =
                    json!({"kit":{"track":"drums","pads":{"36":{"take":"Kick","frames":12000}}}});
            } else {
                score["instruments"] = json!({"kit":{"op":"stock","wave":"sine"}});
                score["tracks"]["drums"]["instruments"] = json!(["kit"]);
            }
            let live = Score::load(
                json!({"score":score,"output":"out","rate":48000,"frames":96000,"layout":{"tracks":{}}}),
            )?;
            let kind = if sampler { "clips" } else { "notes" };
            assert!(live.raw[kind]["@pattern/first/one"].is_object());
            assert_eq!(live.authored(), score);
        }
        Ok(())
    }

    #[test]
    fn render_keeps_original_exact_beats_in_the_seal() {
        let mut lo = json!({"playlist":{"renders":{"kit":{"clips":{"kick":{"span":[{"beat":0.0078125},5000]}}}}}});
        let short = crate::time::timing_extension(&lo);
        lo["playlist"]["renders"]["kit"]["clips"]["kick"]["span"][0]["beat"] =
            serde_json::from_str("0.00781249999999999999").unwrap();
        assert_ne!(short, crate::time::timing_extension(&lo));
    }
}
