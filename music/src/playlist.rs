//! MIDI clips on tracks. A pattern (shown as a MIDI clip) belongs to one
//! track, whose instrument or sampler plays it, as in a track-based DAW. Each
//! placement repeats it on that track at a time, and these linked copies share
//! their notes. To hear a clip elsewhere, move it to another track or clone it
//! there. Audio clips sit on the track they play through. Resolve into
//! transient rows at the common graph and Session boundary.
use crate::{arrange::object, time::Clock};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const PPQ: u64 = 960;
pub const STEP: u64 = PPQ / 4;
pub const BAR: u64 = 4 * PPQ;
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
    /// The track whose instrument or sampler plays every copy.
    pub track: String,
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

/// One copy of a MIDI clip at a time, on the clip's own track.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub pattern: String,
    pub tick: u64,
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

fn track_name<'a>(score: &'a Value, track: &'a str) -> &'a str {
    score["tracks"][track]["name"].as_str().unwrap_or(track)
}

impl Playlist {
    pub fn read(score: &Value) -> Result<Self> {
        let raw = score.get("playlist").context("Score has no playlist")?;
        // Earlier builds kept display lanes apart from the sounding track, tied
        // each pattern to one instrument, or let each copy sit on any track.
        let rows = |kind: &str| raw[kind].as_object().into_iter().flat_map(|m| m.values());
        ensure!(
            raw.get("lanes").is_none()
                && rows("placements").all(|p| p.get("lane").is_none() && p.get("track").is_none())
                && rows("patterns")
                    .all(|p| p.get("instrument").is_none() && p.get("track").is_some()),
            "This song comes from an earlier Playlist. Now each MIDI clip belongs to one \
             track, whose instrument or sampler plays it. Open the song in an earlier build \
             or start a new one."
        );
        serde_json::from_value(raw.clone()).context("Invalid playlist")
    }

    /// Every live voice on a track: its samplers, then its instruments. They
    /// all play each MIDI clip placed there, like layers in an instrument rack.
    pub fn voices(&self, score: &Value, track: &str) -> Result<Vec<String>> {
        let row = score["tracks"]
            .get(track)
            .filter(|row| row.is_object())
            .context("Unknown track")?;
        let name = track_name(score, track);
        ensure!(
            !self.renders.contains_key(track),
            "Restore {name} to live playback before placing MIDI clips on it"
        );
        let mut voices: Vec<String> = self
            .samplers
            .iter()
            .filter(|(_, s)| s.track == track)
            .map(|(id, _)| id.clone())
            .collect();
        voices.extend(
            row["instruments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|id| {
                    matches!(
                        score["instruments"][*id]["op"].as_str(),
                        Some("native" | "stock" | "processor")
                    )
                })
                .map(str::to_owned),
        );
        ensure!(
            !voices.is_empty(),
            "{name} has no instrument. Choose an instrument or sampler track."
        );
        Ok(voices)
    }

    /// Move a copy to a new start. It stays on its MIDI clip's track.
    pub fn move_edits(&self, placement: &str, tick: u64) -> Result<Vec<Value>> {
        let place = self
            .placements
            .get(placement)
            .context("Unknown placement")?;
        let moved = Placement {
            tick,
            ..place.clone()
        };
        Ok(if moved == *place {
            vec![]
        } else {
            vec![json!({"path":["playlist","placements",placement],"value":moved})]
        })
    }

    /// Move a MIDI clip, with every copy, to another track, whose instrument
    /// or sampler then plays it. The copies keep sharing their notes.
    pub fn move_to(&self, score: &Value, pattern: &str, track: &str) -> Result<Vec<Value>> {
        let p = self.patterns.get(pattern).context("Unknown MIDI clip")?;
        if p.track == track {
            return Ok(vec![]);
        }
        ensure!(
            !self.renders.contains_key(&p.track),
            "Restore {} to live playback before moving its MIDI clips",
            track_name(score, &p.track)
        );
        self.voices(score, track)?;
        Ok(vec![
            json!({"path":["playlist","patterns",pattern,"track"],"value":track}),
        ])
    }

    /// Clone one copy onto another track at the same time, as a new MIDI clip
    /// with its own notes, so you can hear that track play it too.
    pub fn clone_to(
        &self,
        score: &Value,
        placement: &str,
        track: &str,
        id: &str,
    ) -> Result<Vec<Value>> {
        let place = self
            .placements
            .get(placement)
            .context("Unknown placement")?;
        let mut copy = self
            .patterns
            .get(&place.pattern)
            .context("Unknown pattern")?
            .clone();
        ensure!(
            copy.track != track,
            "Choose another track. Clone here gives this copy its own notes."
        );
        ensure!(
            valid_id(id) && !self.patterns.contains_key(id) && !self.placements.contains_key(id),
            "Choose a new MIDI clip ID"
        );
        self.voices(score, track)?;
        copy.variation_of = None;
        copy.local_events = None;
        copy.name.push_str(" · copy");
        copy.track = track.into();
        let at = Placement {
            pattern: id.into(),
            tick: place.tick,
        };
        Ok(vec![
            json!({"path":["playlist","patterns",id],"value":copy}),
            json!({"path":["playlist","placements",id],"value":at}),
        ])
    }

    /// Delete a MIDI clip with every copy of it, as deleting a pattern does
    /// in FL Studio. A copy given its own notes is a clip of its own and
    /// stays.
    pub fn delete_edits(&self, score: &Value, pattern: &str) -> Result<Vec<Value>> {
        let p = self.patterns.get(pattern).context("Unknown MIDI clip")?;
        ensure!(
            !self.renders.contains_key(&p.track),
            "Restore {} to live playback before deleting its MIDI clips",
            track_name(score, &p.track)
        );
        let mut edits: Vec<Value> = self
            .placements
            .iter()
            .filter(|(_, place)| place.pattern == pattern)
            .map(|(id, _)| json!({"path":["playlist","placements",id]}))
            .collect();
        edits.push(json!({"path":["playlist","patterns",pattern]}));
        Ok(edits)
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

    /// Add several new notes as one edit, such as copies of a selection.
    pub fn insert_edits(
        &self,
        pattern: &str,
        placement: Option<&str>,
        notes: BTreeMap<String, Note>,
        new_id: &str,
    ) -> Result<Vec<Value>> {
        let notes = notes.into_iter().map(|(k, n)| (k, Some(n))).collect();
        self.event_edits(pattern, placement, notes, true, new_id)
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
            }
        }
        // A MIDI clip needs one instrument or sampler on its track to play.
        // A rendered track keeps its clips silent until Restore live.
        for (id, p) in &self.patterns {
            ensure!(
                tracks.is_some_and(|rows| rows.contains_key(&p.track)),
                "MIDI clip {id} belongs to an unknown track {}",
                p.track
            );
            if !self.renders.contains_key(&p.track) {
                self.voices(score, &p.track)
                    .with_context(|| format!("MIDI clip {id} cannot play"))?;
            }
        }
        for (id, place) in &self.placements {
            ensure!(
                self.patterns.contains_key(&place.pattern),
                "Copy {id} repeats an unknown MIDI clip"
            );
        }
        for (label, &at) in &self.markers {
            ensure!(
                !label.trim().is_empty() && at <= frames,
                "Invalid marker {label}"
            );
        }
        if self.renders.is_empty() {
            return Ok(());
        }
        // Like a frozen DAW track, a render holds only its printed clip.
        for (id, clip) in score["clips"].as_object().into_iter().flatten() {
            let track = clip["track"].as_str().unwrap_or("backing");
            ensure!(
                generated(id) || self.renders.get(track).is_none_or(|r| r.clip == *id),
                "Restore {} to live playback before adding audio to it",
                track_name(score, track)
            );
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
            valid_id(key) && at(0)? < at(p.length)? && at(p.length)? <= frames,
            "Placement {key} outside playlist"
        );
        // A rendered track plays its print instead.
        if list.renders.contains_key(&p.track) {
            continue;
        }
        let voices = list.voices(raw, &p.track)?;
        remaining = remaining
            .checked_sub(p.events.len() * voices.len())
            .context("Too many placed pattern events")?;
        for (event, n) in &p.events {
            let first = occurrence_id(key, event);
            let a = at(n.tick)?;
            ensure!(a < frames, "Event outside song in placement {key}");
            for (layer, voice) in voices.iter().enumerate() {
                // The first voice keeps the plain ID. Each layer adds its own.
                let id = match layer {
                    0 => first.clone(),
                    _ => format!("{first}/{voice}"),
                };
                let kind = if let Some(s) = list.samplers.get(voice) {
                    // Like a drum rack, a note without a pad stays silent.
                    let Some(pad) = s.pads.get(&n.pitch) else {
                        continue;
                    };
                    let b = a.saturating_add(pad.frames).min(frames);
                    raw["clips"][&id] = json!({"track":s.track,"take":pad.take,"span":[a,b],"gain":n.velocity as f64 / 127.});
                    "clips"
                } else {
                    let b = at(n.tick + n.duration)?.min(frames);
                    ensure!(a < b, "Event shorter than a frame in placement {key}");
                    raw["notes"][&id] = json!({"instrument":voice,"pitch":n.pitch,"velocity":n.velocity,"span":[a,b]});
                    "notes"
                };
                if n.pan != 0 {
                    raw[kind][&id]["pan"] = json!(f64::from(n.pan) / 100.);
                }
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
                    "patterns":{"beat":{"name":"Pulse","track":"drums","length":3840,
                        "events":{"one":{"tick":0,"duration":240,"pitch":36,"velocity":110}}}},
                    "placements":{"first":{"pattern":"beat","tick":0}}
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

    fn studio() -> Value {
        json!({
            "tracks":{
                "keys":{"name":"Keys","instruments":["piano"]},
                "bass":{"name":"Bass","instruments":["sub"]},
                "drums":{"name":"Drums"},
                "fx":{"name":"Fx"}
            },
            "instruments":{"piano":{"op":"stock","wave":"sine"},"sub":{"op":"stock","wave":"square"}},
            "takes":{"Kick":"kick.wav"},
            "playlist":{
                "samplers":{"kit":{"track":"drums","pads":{"36":{"take":"Kick","frames":12000}}}},
                "patterns":{
                    "riff":{"name":"Riff","track":"keys","length":3840,
                        "events":{"a":{"tick":0,"duration":240,"pitch":60,"velocity":100}}},
                    "beat":{"name":"Beat","track":"drums","length":3840,
                        "events":{"k":{"tick":0,"duration":240,"pitch":36,"velocity":100}}}
                },
                "placements":{
                    "one":{"pattern":"riff","tick":0},
                    "two":{"pattern":"riff","tick":3840},
                    "hit":{"pattern":"beat","tick":0}
                }
            }
        })
    }

    fn load(score: &Value) -> Result<Score> {
        Score::load(
            json!({"score":score,"output":"out","rate":48000,"frames":192000,"layout":{"tracks":{}}}),
        )
    }

    #[test]
    fn a_midi_clip_moves_to_another_track_with_every_copy() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        // A copy moves in time and stays on its clip's track.
        assert_eq!(
            list.move_edits("one", 960)?,
            vec![json!({"path":["playlist","placements","one"],
                "value":{"pattern":"riff","tick":960}})]
        );
        assert!(list.move_edits("one", 0)?.is_empty());
        let live = load(&score)?;
        assert_eq!(live.raw["notes"]["@pattern/one/a"]["instrument"], "piano");
        // Moved to Bass, both copies play its voice and still share notes.
        assert!(list.move_to(&score, "riff", "keys")?.is_empty());
        let edits = list.move_to(&score, "riff", "bass")?;
        assert_eq!(
            edits,
            vec![json!({"path":["playlist","patterns","riff","track"],"value":"bass"})]
        );
        let moved = apply_paths(&score, &edits);
        let next = Playlist::read(&moved)?;
        assert_eq!(next.placements, list.placements);
        assert_eq!(next.patterns["riff"].events, list.patterns["riff"].events);
        let live = load(&moved)?;
        for copy in ["one", "two"] {
            assert_eq!(
                live.raw["notes"][format!("@pattern/{copy}/a")]["instrument"],
                "sub"
            );
        }
        // On a sampler track a note without a pad is silent, like a drum rack.
        let drums = apply_paths(&moved, &next.move_to(&moved, "riff", "drums")?);
        let live = load(&drums)?;
        assert!(live.raw["notes"].get("@pattern/one/a").is_none());
        assert!(live.raw["clips"].get("@pattern/one/a").is_none());
        assert_eq!(live.raw["clips"]["@pattern/hit/k"]["track"], "drums");
        Ok(())
    }

    #[test]
    fn a_clone_on_another_track_has_its_own_notes() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        let edits = list.clone_to(&score, "two", "bass", "fresh")?;
        let cloned = apply_paths(&score, &edits);
        let next = Playlist::read(&cloned)?;
        // The clone starts with the same notes, on Bass, at the same time.
        let copy = &next.patterns["fresh"];
        assert_eq!(
            (copy.name.as_str(), copy.track.as_str()),
            ("Riff · copy", "bass")
        );
        assert_eq!(copy.events, list.patterns["riff"].events);
        assert_eq!(next.placements["fresh"].tick, 3840);
        assert_eq!(next.patterns["riff"], list.patterns["riff"]);
        let live = load(&cloned)?;
        assert_eq!(live.raw["notes"]["@pattern/fresh/a"]["instrument"], "sub");
        assert_eq!(live.raw["notes"]["@pattern/two/a"]["instrument"], "piano");
        // Its own track, a track that can't play it or a used ID refuse it.
        let refused = |track, id| {
            list.clone_to(&score, "two", track, id)
                .unwrap_err()
                .to_string()
        };
        assert!(refused("keys", "fresh").contains("Clone here"));
        assert!(refused("fx", "fresh").contains("Fx has no instrument"));
        assert!(refused("bass", "one").contains("new MIDI clip ID"));
        Ok(())
    }

    #[test]
    fn deleting_a_midi_clip_removes_every_copy() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        // Riff goes with both of its copies, and Beat plays on.
        let deleted = crate::workspace::project_edits(&score, &list.delete_edits(&score, "riff")?)?;
        let next = Playlist::read(&deleted)?;
        assert!(!next.patterns.contains_key("riff"));
        assert_eq!(next.placements.keys().collect::<Vec<_>>(), ["hit"]);
        let live = load(&deleted)?;
        assert!(live.raw["notes"].get("@pattern/one/a").is_none());
        assert_eq!(live.raw["clips"]["@pattern/hit/k"]["track"], "drums");
        // A copy given its own notes is a clip of its own, so it stays.
        let note = Note {
            tick: 480,
            duration: 240,
            pitch: 64,
            velocity: 90,
            pan: 0,
        };
        let notes = BTreeMap::from([("b".to_owned(), note)]);
        let own = apply_paths(
            &score,
            &list.insert_edits("riff", Some("two"), notes, "own")?,
        );
        let edits = Playlist::read(&own)?.delete_edits(&own, "riff")?;
        let next = Playlist::read(&crate::workspace::project_edits(&own, &edits)?)?;
        assert_eq!(next.placements["two"].pattern, "own");
        assert!(next.patterns.contains_key("own") && !next.placements.contains_key("one"));
        // A clip with no copies goes alone, and an unknown one says so.
        let spare = apply_paths(
            &score,
            &[json!({"path":["playlist","patterns","spare"],
                "value":{"name":"Spare","track":"keys","length":3840,"events":{}}})],
        );
        assert_eq!(
            Playlist::read(&spare)?.delete_edits(&spare, "spare")?,
            vec![json!({"path":["playlist","patterns","spare"]})]
        );
        let error = list.delete_edits(&score, "gone").unwrap_err().to_string();
        assert!(error.contains("Unknown MIDI clip"), "{error}");
        Ok(())
    }

    #[test]
    fn copies_of_several_notes_arrive_as_one_edit() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        let copy = |tick| Note {
            tick,
            duration: 240,
            pitch: 64,
            velocity: 90,
            pan: 0,
        };
        let notes = BTreeMap::from([("b".to_owned(), copy(480)), ("c".to_owned(), copy(960))]);
        // Shared by both copies of the riff, each note is its own path.
        let shared = list.insert_edits("riff", None, notes.clone(), "fresh")?;
        assert_eq!(shared.len(), 2);
        let next = Playlist::read(&apply_paths(&score, &shared))?;
        assert_eq!(next.patterns["riff"].events.len(), 3);
        assert_eq!(next.patterns["riff"].events["c"], copy(960));
        // Inside one placement, the copies make one variation for it alone.
        let local = list.insert_edits("riff", Some("two"), notes.clone(), "fresh")?;
        let next = Playlist::read(&apply_paths(&score, &local))?;
        assert_eq!(next.placements["one"].pattern, "riff");
        assert_eq!(next.placements["two"].pattern, "fresh");
        let variation = &next.patterns["fresh"];
        assert_eq!(variation.events.len(), 3);
        assert_eq!(variation.track, "keys");
        assert_eq!(
            variation.local_events,
            Some(BTreeSet::from(["b".to_owned(), "c".to_owned()]))
        );
        // A note that is already there cannot arrive again.
        let taken = BTreeMap::from([("a".to_owned(), copy(0))]);
        assert!(list.insert_edits("riff", None, taken, "fresh").is_err());
        Ok(())
    }

    // Follow each edit's whole path, however deep.
    fn apply_paths(score: &Value, edits: &[Value]) -> Value {
        let mut next = score.clone();
        for e in edits {
            let mut at = &mut next;
            for key in e["path"].as_array().unwrap() {
                at = &mut at[key.as_str().unwrap()];
            }
            *at = e["value"].clone();
        }
        next
    }

    #[test]
    fn a_midi_clip_needs_a_track_that_can_play_it() -> Result<()> {
        let mut score = studio();
        let list = Playlist::read(&score)?;
        let error = |track| list.move_to(&score, "riff", track).unwrap_err().to_string();
        assert!(error("fx").contains("Fx has no instrument"));
        assert!(error("nowhere").contains("Unknown track"));
        // Even a clip with no copies keeps a track that can play it.
        let mut silent = score.clone();
        silent["playlist"]["placements"] = json!({});
        silent["playlist"]["patterns"]["riff"]["track"] = json!("fx");
        let error = format!("{:#}", load(&silent).err().unwrap());
        assert!(error.contains("MIDI clip riff cannot play"), "{error}");
        // Every instrument on a track plays its MIDI clips, like rack layers.
        score["instruments"]["lead"] = json!({"op":"stock","wave":"square"});
        score["tracks"]["bass"]["instruments"] = json!(["sub", "lead"]);
        score["playlist"]["patterns"]["riff"]["track"] = json!("bass");
        let list = Playlist::read(&score)?;
        assert_eq!(list.voices(&score, "bass")?, ["sub", "lead"]);
        let live = load(&score)?;
        assert_eq!(live.raw["notes"]["@pattern/two/a"]["instrument"], "sub");
        assert_eq!(
            live.raw["notes"]["@pattern/two/a/lead"]["instrument"],
            "lead"
        );
        Ok(())
    }

    #[test]
    fn a_rendered_track_keeps_only_its_print() -> Result<()> {
        let mut score = studio();
        score["takes"]["Print"] = json!("print.wav");
        score["takes"]["Loop"] = json!("loop.wav");
        score["clips"] = json!({"print":{"track":"bass","take":"Print","span":[0,192000]}});
        score["tracks"]["bass"]["instruments"] = json!([]);
        score["playlist"]["patterns"]["riff"]["track"] = json!("bass");
        score["playlist"]["renders"] = json!({"bass":{"clip":"print","instruments":["sub"],
            "samplers":[],"effects":[],"clips":{}}});
        // The rendered track's own clips stay silent while the print plays.
        let live = load(&score)?;
        assert!(live.raw["notes"].get("@pattern/two/a").is_none());
        let list = Playlist::read(&score)?;
        let error = list.move_to(&score, "beat", "bass");
        assert!(error
            .unwrap_err()
            .to_string()
            .contains("Restore Bass to live playback before placing MIDI clips"));
        let error = list.move_to(&score, "riff", "keys");
        assert!(error
            .unwrap_err()
            .to_string()
            .contains("Restore Bass to live playback before moving its MIDI clips"));
        let error = list.delete_edits(&score, "riff");
        assert!(error
            .unwrap_err()
            .to_string()
            .contains("Restore Bass to live playback before deleting its MIDI clips"));
        score["clips"]["loop"] = json!({"track":"bass","take":"Loop","span":[0,48000]});
        let error = format!("{:#}", load(&score).err().unwrap());
        assert!(error.contains("Restore Bass to live playback before adding audio to it"));
        Ok(())
    }

    #[test]
    fn earlier_playlists_are_rejected_with_a_reason() {
        for old in [
            json!({"playlist":{"placements":{"a":{"pattern":"p","tick":0,"lane":1}}}}),
            json!({"playlist":{"lanes":{"clip":3}}}),
            json!({"playlist":{"patterns":{"p":{"name":"P","instrument":"kit","length":1,"events":{}}}}}),
            // Each copy of a MIDI clip once chose its own track.
            json!({"playlist":{"placements":{"a":{"pattern":"p","tick":0,"track":"keys"}}}}),
            json!({"playlist":{"patterns":{"p":{"name":"P","length":1,"events":{}}}}}),
        ] {
            let error = Playlist::read(&old).unwrap_err().to_string();
            assert!(error.contains("earlier Playlist"), "{error}");
        }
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
