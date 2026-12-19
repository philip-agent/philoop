use crate::time::Clock;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub type Keys = BTreeSet<(String, String)>;

fn mix_field(key: &str) -> bool {
    matches!(
        key,
        "gain"
            | "pan"
            | "mute"
            | "solo"
            | "name"
            | "locked"
            | "color"
            | "dock"
            | "separator"
            | "stereo_sep"
    )
}
pub(crate) fn track_field(key: &str) -> bool {
    mix_field(key)
        || matches!(
            key,
            "instruments"
                | "effects"
                | "fx_enabled"
                | "swap_stereo"
                | "invert_phase"
                | "delay_samples"
                | "eq"
                | "sends"
        )
}
#[derive(Debug)]
pub(crate) struct LayoutConflict(String);
impl std::fmt::Display for LayoutConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "channel layout conflict: {}", self.0)
    }
}
impl std::error::Error for LayoutConflict {}

// The cold importer derives these constraints from the same graphs used for
// standalone edits. Count sources, not hits in a playback window. Even a
// silent, muted or future clip participates in the Batch channel layout.
struct Layout {
    rules: Value,
    counts: BTreeMap<String, BTreeMap<u64, usize>>,
    dirty: BTreeSet<String>,
    invalid: BTreeMap<String, String>,
}

impl Layout {
    fn new(rules: Value, raw: &Value) -> Result<Self> {
        let mut counts = BTreeMap::new();
        for (key, track) in rules["tracks"].as_object().context("missing layout")? {
            let mut widths = BTreeMap::new();
            for w in track["fixed"].as_array().context("source channels")? {
                *widths
                    .entry(w.as_u64().context("source width")?)
                    .or_default() += 1;
            }
            counts.insert(key.clone(), widths);
        }
        let mut layout = Self {
            rules,
            dirty: counts.keys().cloned().collect(),
            counts,
            invalid: BTreeMap::new(),
        };
        for clip in raw["clips"]
            .as_object()
            .into_iter()
            .flat_map(|clips| clips.values())
        {
            if let Some((key, width)) = layout.route(clip) {
                *layout
                    .counts
                    .get_mut(&key)
                    .unwrap()
                    .entry(width)
                    .or_default() += 1;
            }
        }
        layout.refresh();
        Ok(layout)
    }
    fn route(&self, clip: &Value) -> Option<(String, u64)> {
        let key = clip["track"].as_str().unwrap_or("backing");
        let width = self.rules["takes"][clip["take"].as_str()?].as_u64()?;
        self.counts
            .contains_key(key)
            .then(|| (key.to_owned(), width))
    }
    fn change(&mut self, old: Option<(String, u64)>, clip: &Value) {
        let new = self.route(clip);
        if old == new {
            return;
        }
        if let Some((key, width)) = old {
            let counts = self.counts.get_mut(&key).unwrap();
            let n = counts.get_mut(&width).unwrap();
            *n -= 1;
            if *n == 0 {
                counts.remove(&width);
            }
            self.dirty.insert(key);
        }
        if let Some((key, width)) = new {
            *self.counts.get_mut(&key).unwrap().entry(width).or_default() += 1;
            self.dirty.insert(key);
        }
    }
    // A draft may contain unplayable buses. Keep their errors
    // resident so a repair can be applied without rescanning unaffected tracks.
    fn refresh(&mut self) {
        for key in std::mem::take(&mut self.dirty) {
            if let Some(error) = self.error(&key) {
                self.invalid.insert(key, error);
            } else {
                self.invalid.remove(&key);
            }
        }
    }
    fn error(&self, key: &str) -> Option<String> {
        let counts = &self.counts[key];
        let mut wide = counts.range(2..);
        let width = wide
            .next()
            .or_else(|| counts.first_key_value())
            .map_or(2, |(w, _)| *w);
        if wide.next().is_some() {
            return Some(format!(
                "score/source/{key}: mix expects matched channels or mono"
            ));
        }
        self.rules["tracks"][key]["errors"][width.to_string()]
            .as_str()
            .map(str::to_owned)
    }
}

pub struct Score {
    pub(crate) rides: crate::rides::Rides,
    pub raw: Value,
    // Expansion can create a notes or clips object absent in the original.
    omitted_maps: [bool; 2],
    pub rate: u32,
    /// The end of the song: the first bar line after its content.
    pub frames: u64,
    /// The shortest end, set by an original project that makes sound.
    floor: u64,
    pub clock: Clock,
    pub files: Value,
    pub backing: Value,
    pub output: String,
    clip_inputs: Value,
    /// Soloed inserts, not counting Master.
    pub solos: usize,
    /// Soloed channels in the Channel rack.
    pub channel_solos: usize,
    /// Project panning law (Circular default for Playlist songs, Triangular for plain scores).
    pub pan_law: crate::mixer::PanLaw,
    /// Audio clips on muted Playlist tracks (or individually muted). They stay in the score, silent.
    pub(crate) muted_clips: BTreeSet<String>,
    layout: Layout,
    // Only isolated instruments need whole ordered schedules. Keep ordinary
    // voice and clip gestures independent of the total note count.
    pub scheduled_notes: BTreeMap<String, BTreeSet<String>>,
}

/// Match the v1 seal. Decimal and exponent tokens are binary64, integers
/// retain their exact spelling. A float and an integer are distinct.
pub(crate) fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(Value::Number(x)), Some(Value::Number(y))) if x != y => {
            let float = |n: &serde_json::Number| n.as_str().contains(['.', 'e', 'E']);
            float(x)
                && float(y)
                && x.as_f64()
                    .zip(y.as_f64())
                    .is_some_and(|(x, y)| x.to_bits() == y.to_bits())
        }
        (Some(Value::Array(x)), Some(Value::Array(y))) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(Some(a), Some(b)))
        }
        (Some(Value::Object(x)), Some(Value::Object(y))) => {
            x.len() == y.len() && x.iter().all(|(k, a)| same(Some(a), y.get(k)))
        }
        _ => a == b,
    }
}

/// These paths never affect generated event identity, timing or routing.
pub(crate) fn visual(e: &Value) -> bool {
    let Some(p) = e["path"].as_array() else {
        return false;
    };
    if !p.iter().all(Value::is_string) {
        return false;
    }
    let seg = |i: usize| p.get(i).and_then(Value::as_str);
    match (seg(0), seg(1), p.len()) {
        (Some("playlist"), Some("markers"), 2..=3) => true,
        (Some("playlist"), Some("inserts"), 2) => true,
        (
            Some("playlist"),
            Some("solo_channels" | "solo_tracks" | "solo_inserts" | "solo_insert_owners"),
            2..=3,
        ) => true,
        (Some("playlist"), Some("tracks"), 4) => {
            matches!(
                seg(3),
                Some("name" | "color" | "locked" | "lock_to_content")
            )
        }
        (Some("playlist"), Some("channels"), 4) => {
            matches!(seg(3), Some("name" | "color" | "locked"))
        }
        (Some("playlist"), Some("patterns"), 4) => matches!(seg(3), Some("name" | "color")),
        _ => false,
    }
}

pub(crate) fn live_parameters(kind: &str, node: &Value) -> bool {
    (node["op"] == "processor" || (kind == "instruments" && node["op"] == "stock"))
        && node["params"].is_object()
}

pub(crate) fn routing(e: &Value) -> bool {
    let p = &e["path"];
    (p[0] == "tracks"
        && p[2] == "effects"
        && p[1].is_string()
        && p.as_array().is_some_and(|a| a.len() == 3))
        || (p[0] == "playlist"
            && p[1] == "bypassed"
            && p.as_array()
                .is_some_and(|a| a.len() == 2 || (a.len() == 3 && a[2].is_string())))
}

/// The channel whose rack knob or light an edit sets, if it does.
pub(crate) fn channel_field(e: &Value) -> Option<&str> {
    let p = e["path"].as_array()?;
    (p.len() == 4
        && p[0] == "playlist"
        && p[1] == "channels"
        && matches!(p[3].as_str(), Some("volume" | "pan" | "mute" | "solo"))
        && e.get("value").is_some())
    .then(|| p[2].as_str().filter(|s| !s.is_empty()))
    .flatten()
}

pub fn supported(e: &Value) -> bool {
    let Some(p) = e["path"].as_array() else {
        return false;
    };
    if (p.len() == 4 || (p.len() == 3 && e["value"].is_object()))
        && matches!(p[0].as_str(), Some("instruments" | "effects"))
        && p[2] == "params"
    {
        return p.iter().all(|v| v.as_str().is_some_and(|s| !s.is_empty()));
    }
    // A channel's volume, pan, mute and solo play live, like mixer faders.
    if channel_field(e).is_some() {
        return true;
    }
    if !(2..=3).contains(&p.len()) || !p.iter().all(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
        return false;
    }
    match p[0].as_str().unwrap() {
        "tracks" if p.len() == 2 => {
            p[1] == "backing"
                && e.get("value").is_none_or(|v| {
                    v.as_object()
                        .is_some_and(|row| row.keys().all(|k| mix_field(k)))
                })
        }
        "tracks" => mix_field(p[2].as_str().unwrap()),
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
/// Soloed inserts. Like FL Studio, every insert feeds Master, so Master's
/// own solo silences nothing and a soloed insert leaves Master playing.
fn insert_solos(tracks: &Value) -> usize {
    tracks
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, _)| *id != "backing")
        .map(|(_, row)| solo(row))
        .sum()
}
fn channel_solos(raw: &Value) -> usize {
    raw["playlist"]["channels"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, c)| solo(c))
        .sum()
}

impl Score {
    pub fn authored(&self) -> Value {
        let mut score = self.raw.clone();
        if score.get("playlist").is_some() {
            for (kind, absent) in ["notes", "clips"].into_iter().zip(self.omitted_maps) {
                if let Some(rows) = score.get_mut(kind).and_then(Value::as_object_mut) {
                    rows.retain(|key, _| !crate::playlist::generated(key));
                    if absent && rows.is_empty() {
                        score.as_object_mut().unwrap().remove(kind);
                    }
                }
            }
        }
        score
    }

    pub fn load(mut data: Value) -> Result<Self> {
        let mut raw = data["score"].take();
        let rate = data["rate"].as_u64().context("rate")?.try_into()?;
        let frames = data["frames"].as_u64().context("frames")?;
        let floor = data["floor"].as_u64().unwrap_or(1);
        let clock = Clock::new(rate, frames, &raw)?;
        let omitted_maps = ["notes", "clips"].map(|k| raw.get(k).is_none());
        let muted_clips = crate::playlist::expand(&mut raw, &clock, frames)?;
        let solos = insert_solos(&raw["tracks"]);
        let channel_solos = channel_solos(&raw);
        let pan_law = if raw.get("playlist").is_some() {
            raw["playlist"]
                .get("pan_law")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or(crate::mixer::PanLaw::Circular)
        } else {
            crate::mixer::PanLaw::Triangular
        };
        let mut scheduled_notes = BTreeMap::new();
        for (name, node) in crate::arrange::rows(&raw, "instruments")? {
            if node["op"] == "processor" {
                scheduled_notes.insert(name.clone(), BTreeSet::new());
            }
        }
        if !scheduled_notes.is_empty() {
            for (key, note) in crate::arrange::rows(&raw, "notes")? {
                if let Some(notes) = note["instrument"]
                    .as_str()
                    .and_then(|i| scheduled_notes.get_mut(i))
                {
                    notes.insert(key.clone());
                }
            }
        }
        Ok(Self {
            rides: Default::default(),
            omitted_maps,
            scheduled_notes,
            layout: Layout::new(data["layout"].take(), &raw)?,
            raw,
            rate,
            frames,
            floor,
            clock,
            files: data["files"].take(),
            backing: data["backing"].take(),
            clip_inputs: data["clip_inputs"].take(),
            output: data["output"].as_str().context("output")?.into(),
            solos,
            channel_solos,
            pan_law,
            muted_clips,
        })
    }
    /// The last frame playback and rendering can reach, past any end.
    /// Prepared audio keeps it, so moving the end never rebuilds playback.
    pub fn horizon(&self) -> u64 {
        crate::length::horizon(self.rate)
    }
    /// Move the end after a change to the content. Rebuild the clock and
    /// the expanded Playlist rows at the new end, as a reopen would.
    fn fit_length(&mut self) -> Result<()> {
        let frames = crate::length::end(&self.raw, self.rate, self.floor)?;
        if frames != self.frames {
            let mut next = Self::load(json!({
                "rate":self.rate,"frames":frames,"floor":self.floor,"score":self.authored(),
                "output":self.output,"files":self.files,"backing":self.backing,
                "clip_inputs":self.clip_inputs,"layout":self.layout.rules
            }))?;
            next.rides = std::mem::take(&mut self.rides);
            *self = next;
        }
        Ok(())
    }
    /// FL Studio's pattern mode (PAT) plays one pattern on its own. This is
    /// the song holding only that pattern, once from the start on Playlist
    /// track 1, with no audio clips, raw notes or backing. Like FL, it plays
    /// through the normal mixer: no mute or solo changes. Returns the score
    /// and the pattern's span in frames.
    pub(crate) fn pattern_loop(&self, pattern: &str) -> Result<(Self, [u64; 2])> {
        let list = crate::playlist::Playlist::read(&self.raw)?;
        let bar = crate::Meter::read(&self.raw)?.bar();
        let length = list
            .patterns
            .get(pattern)
            .context("That pattern is gone")?
            .length(bar);
        let mut raw = self.authored();
        raw["playlist"]["placements"] = json!({"loop":{"pattern":pattern,"tick":0,"track":1}});
        // Playlist tracks only hold clips. Track 1 plays the pattern.
        raw["playlist"].as_object_mut().unwrap().remove("tracks");
        for kind in ["clips", "notes"] {
            if let Some(rows) = raw.get_mut(kind).and_then(Value::as_object_mut) {
                rows.clear();
            }
        }
        // A pattern with no clips can outlast the song, which ends after its
        // last clip, so the loop reaches the pattern's own end.
        let end = crate::playlist::frame(&raw, self.rate, length)?;
        ensure!(end > 0, "That pattern is shorter than a frame");
        let mut score = Self::load(json!({
            "score":raw, "rate":self.rate, "frames":self.frames.max(end),
            "layout":self.layout.rules, "files":self.files, "output":self.output,
            "clip_inputs":self.clip_inputs, "backing":crate::arrange::silence(),
        }))?;
        score.rides = self.rides.clone();
        Ok((score, [0, end]))
    }

    pub fn validate_layout(&self) -> Result<()> {
        if let Some((_, msg)) = self.layout.invalid.first_key_value() {
            return Err(LayoutConflict(msg.clone()).into());
        }
        Ok(())
    }
    pub(crate) fn clip<'a>(&'a self, v: &'a Value) -> Result<Clip<'a>> {
        Ok(Clip {
            track: v["track"].as_str().unwrap_or("backing"),
            file: self.raw["takes"][v["take"].as_str().context("take")?]
                .as_str()
                .context("media")?,
            span: self.span(&v["span"])?,
            fades: [
                v["fade_in"].as_u64().unwrap_or(0),
                v["fade_out"].as_u64().unwrap_or(0),
            ],
            offset: v["offset"].as_u64().unwrap_or(0),
            gain: v.get("gain").cloned().unwrap_or(json!(1)),
            balance: self.pan_balance(v),
        })
    }

    pub(crate) fn pan_balance(&self, row: &Value) -> [f32; 2] {
        let p = row["pan"].as_f64().unwrap_or_default();
        self.pan_law.balance(p).map(|v| v as f32)
    }

    /// Track DSP JSON with any active live ride overrides (`stereo_sep`, `eq`) applied.
    pub(crate) fn effective_track_dsp(&self, id: &str) -> Value {
        let mut row = self.raw["tracks"]
            .get(id)
            .cloned()
            .unwrap_or_else(|| json!({}));
        let Some(obj) = row.as_object_mut() else {
            return row;
        };
        let base_sep = obj.get("stereo_sep").and_then(Value::as_f64).unwrap_or(0.0);
        let sep = self.rides.level("tracks", id, "stereo_sep", base_sep);
        if sep != base_sep {
            obj.insert("stereo_sep".into(), json!(sep.clamp(-1.0, 1.0)));
        }
        if let Ok(mut bands) = crate::mixer::track_eq(&Value::Object(obj.clone())) {
            let mut changed = false;
            for (i, b) in bands.iter_mut().enumerate() {
                let db = self
                    .rides
                    .level("dsp", id, &format!("{i}.db"), b.db)
                    .clamp(-crate::mixer::EQ_MAX_DB, crate::mixer::EQ_MAX_DB);
                let hz = self
                    .rides
                    .level("dsp", id, &format!("{i}.hz"), b.hz)
                    .clamp(crate::mixer::EQ_MIN_HZ, crate::mixer::EQ_MAX_HZ);
                let width = self
                    .rides
                    .level("dsp", id, &format!("{i}.width"), b.width)
                    .clamp(0.0, 1.0);
                if db != b.db || hz != b.hz || width != b.width {
                    b.db = db;
                    b.hz = hz;
                    b.width = width;
                    changed = true;
                }
            }
            if changed {
                obj.insert("eq".into(), json!(bands));
            }
        }
        row
    }

    /// Effective wet/dry mix (`0.0..=1.0`) for an FX slot, including live rides.
    pub(crate) fn fx_mix(&self, fx_id: &str) -> f32 {
        let base = self.raw["playlist"]["fx"][fx_id]["mix"]
            .as_f64()
            .unwrap_or(1.0);
        self.rides
            .level("fx_mix", fx_id, "mix", base)
            .clamp(0.0, 1.0) as f32
    }

    /// Effective send gain from `src` to `dst`, including live rides.
    pub(crate) fn effective_send_gain(&self, src: &str, dst: &str, base: f64) -> f32 {
        self.rides.level("sends", src, dst, base).max(0.0) as f32
    }

    pub fn span(&self, v: &Value) -> Result<[u64; 2]> {
        self.clock.span(&self.raw, v)
    }
    /// One balance law for both playback and the exported patch. Keep the
    /// number type for the batch graph because it participates in v1 seals.
    pub fn balance(&self, id: &str) -> [(f64, bool); 2] {
        let t = &self.raw["tracks"][id];
        // A soloed insert silences the other inserts, never Master.
        let muted = t["mute"] == true || (id != "backing" && self.solos > 0 && solo(t) == 0);
        let gain = if muted {
            0.
        } else {
            self.rides
                .level("tracks", id, "gain", t["gain"].as_f64().unwrap_or(1.))
        };
        let integer = muted || t.get("gain").is_none_or(Value::is_i64);
        let pan = self
            .rides
            .level("tracks", id, "pan", t["pan"].as_f64().unwrap_or(0.));
        let sides = self.pan_law.balance(pan);
        let tri_int = self.pan_law == crate::mixer::PanLaw::Triangular && t["pan"].is_i64();
        sides.map(|side| (gain * side, integer && (side == 1.0 || tri_int)))
    }
    pub fn track_ids(&self) -> BTreeSet<&str> {
        let mut ids = BTreeSet::from(["backing"]);
        if let Some(map) = self.raw["tracks"].as_object() {
            ids.extend(map.keys().map(String::as_str));
        }
        ids
    }
    pub fn levels(&self, id: &str) -> [f32; 2] {
        self.balance(id).map(|(value, _)| value as f32)
    }
    /// A channel's level after its instrument or Sampler: volume and pan
    /// with the track law, silent when muted or when another channel is
    /// soloed, as FL's channel light works.
    pub fn channel_balance(&self, id: &str) -> [f64; 2] {
        let c = &self.raw["playlist"]["channels"][id];
        let muted = c["mute"] == true || (self.channel_solos > 0 && solo(c) == 0);
        let gain = if muted {
            0.
        } else {
            self.rides
                .level("channels", id, "volume", c["volume"].as_f64().unwrap_or(1.))
        };
        let pan = self
            .rides
            .level("channels", id, "pan", c["pan"].as_f64().unwrap_or(0.));
        let [l, r] = self.pan_law.channel(pan);
        let sign = if self.raw["playlist"]["samplers"][id]["invert_phase"] == true {
            -1.0
        } else {
            1.0
        };
        [gain * l * sign, gain * r * sign]
    }
    pub fn channel_levels(&self, id: &str) -> [f32; 2] {
        self.channel_balance(id).map(|value| value as f32)
    }
    /// Whether a score instrument or Sampler is a Channel rack channel.
    pub(crate) fn channel(&self, id: &str) -> bool {
        self.raw["playlist"]["channels"].get(id).is_some()
    }

    /// Verified snapshots may contain expanded Playlist edits outside
    /// the small leaf-edit vocabulary. Diff only when the complete routing,
    /// clock, processors and media still describe the prepared graph.
    pub(crate) fn event_changes(&self, next: &Self) -> Option<Keys> {
        // Prepared audio reaches the horizon, so a moved end keeps it.
        if self.rate != next.rate
            || self.pan_law != next.pan_law
            || self.files != next.files
            || self.backing != next.backing
            || self.output != next.output
            || self.clip_inputs != next.clip_inputs
            || self.layout.rules["takes"] != next.layout.rules["takes"]
            || !self.raw["playlist"].is_object()
            || !next.raw["playlist"].is_object()
        {
            return None;
        }
        for key in self
            .raw
            .as_object()?
            .keys()
            .chain(next.raw.as_object()?.keys())
        {
            // The meter only groups beats on screen.
            if !matches!(
                key.as_str(),
                "playlist" | "notes" | "clips" | "effects" | "tracks" | "meter"
            ) && self.raw.get(key) != next.raw.get(key)
            {
                return None;
            }
        }
        let mut keys = Keys::new();
        if self.track_ids() != next.track_ids()
            || crate::mixer::has_custom_sends(&self.raw)
                != crate::mixer::has_custom_sends(&next.raw)
        {
            return None;
        }
        for track in self.track_ids() {
            let old = &self.raw["tracks"][track];
            let new = &next.raw["tracks"][track];
            if old["instruments"] != new["instruments"] {
                return None;
            }
            if old["sends"] != new["sends"] {
                let a = crate::mixer::insert_sends(&self.raw, track);
                let b = crate::mixer::insert_sends(&next.raw, track);
                if a.len() != b.len() || a.keys().ne(b.keys()) {
                    return None;
                }
                keys.insert(("sends".into(), track.into()));
            }
            if [
                "eq",
                "stereo_sep",
                "swap_stereo",
                "invert_phase",
                "delay_samples",
            ]
            .iter()
            .any(|f| old.get(*f) != new.get(*f))
            {
                keys.insert(("dsp".into(), track.into()));
            }
            if old != new {
                keys.insert(("tracks".into(), track.into()));
            }
            let fx_toggle = old["fx_enabled"] != new["fx_enabled"];
            let rack_changed = fx_toggle
                || old["effects"] != new["effects"]
                || new["effects"].as_array().into_iter().flatten().any(|key| {
                    let id = key.as_str().unwrap();
                    self.raw["effects"][id] != next.raw["effects"][id]
                });
            if rack_changed {
                if fx_toggle {
                    let all_patch = |score: &Value, row: &Value| {
                        row["effects"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .all(|id| score["effects"][id]["op"] == "patch")
                    };
                    if !all_patch(&self.raw, old) || !all_patch(&next.raw, new) {
                        return None;
                    }
                }
                keys.insert(("rack".into(), track.into()));
            }
        }
        for kind in ["notes", "clips"] {
            let ids = |v: &Value| {
                v[kind]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.keys().cloned())
                    .collect::<BTreeSet<_>>()
            };
            for id in ids(&self.raw).union(&ids(&next.raw)) {
                let old = &self.raw[kind][id];
                let new = &next.raw[kind][id];
                if old == new {
                    continue;
                }
                keys.insert((kind.to_owned(), id.clone()));
                for row in [old, new] {
                    if let Some(inst) = row["instrument"]
                        .as_str()
                        .filter(|i| self.scheduled_notes.contains_key(*i))
                    {
                        keys.insert(("schedules".into(), inst.into()));
                    }
                }
            }
        }
        // A Playlist track's mute silences or restores its audio clips.
        for id in self.muted_clips.symmetric_difference(&next.muted_clips) {
            keys.insert(("clips".into(), id.clone()));
        }
        // Rack knobs and lights play live. A new channel or a Sampler on
        // another insert needs new buses.
        let (old, new) = (&self.raw["playlist"], &next.raw["playlist"]);
        let ids = |list: &Value, kind: &str| {
            list[kind]
                .as_object()
                .map(|m| m.keys().cloned().collect::<BTreeSet<_>>())
                .unwrap_or_default()
        };
        if ids(old, "channels") != ids(new, "channels")
            || ids(old, "samplers") != ids(new, "samplers")
            || ids(old, "samplers").iter().any(|id| {
                old["samplers"][id]["track"] != new["samplers"][id]["track"]
                    || old["samplers"][id]["swap_stereo"] != new["samplers"][id]["swap_stereo"]
            })
        {
            return None;
        }
        for id in ids(old, "samplers") {
            if old["samplers"][&id]["invert_phase"] != new["samplers"][&id]["invert_phase"] {
                keys.insert(("channels".into(), id));
            }
        }
        for id in ids(old, "fx").union(&ids(new, "fx")) {
            if old["fx"][id]["mix"] != new["fx"][id]["mix"] {
                keys.insert(("fx_mix".into(), id.clone()));
            }
        }
        for id in ids(old, "channels") {
            let (a, b) = (&old["channels"][&id], &new["channels"][&id]);
            if ["volume", "pan", "mute", "solo"]
                .iter()
                .any(|field| a[field] != b[field])
            {
                keys.insert(("channels".into(), id));
            }
        }
        Some(keys)
    }
    pub(crate) fn validate(&self, kind: &str, id: &str) -> Result<()> {
        if kind == "channels" {
            let c = &self.raw["playlist"]["channels"][id];
            let number = |field: &str| c[field].as_f64().filter(|x| x.is_finite());
            ensure!(
                number("volume").is_some_and(|v| (0.0..=crate::playlist::MAX_VOLUME).contains(&v))
                    && number("pan").is_some_and(|v| v.abs() <= 1.)
                    && c["mute"].is_boolean()
                    && c["solo"].is_boolean(),
                "Channel {id} needs a volume from 0 to {}, a pan from -1 to 1 and on or off lights",
                crate::playlist::MAX_VOLUME
            );
            return Ok(());
        }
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
            crate::mixer::validate_track_dsp(&self.raw, id, v)?;
            return Ok(());
        }
        if matches!(kind, "instruments" | "effects") {
            if kind == "instruments" && v["op"] == "stock" {
                return crate::stock::validate(v);
            }
            ensure!(
                v["op"] == "processor",
                "incremental controls require an isolated processor"
            );
            crate::program::schedules(self, kind, id, self.horizon())?;
            return Ok(());
        }
        if kind == "notes" {
            self.span(&v["span"])?;
            ensure!(
                row.keys().all(|k| matches!(
                    k.as_str(),
                    "instrument"
                        | "span"
                        | "velocity"
                        | "pan"
                        | "release"
                        | "pitch"
                        | "fine_pitch"
                        | "channel"
                        | "midi_track"
                )),
                "unknown note field"
            );
            let inst = v["instrument"].as_str().context("instrument")?;
            ensure!(
                matches!(
                    self.raw["instruments"][inst]["op"].as_str(),
                    Some("native" | "stock" | "processor")
                ),
                "unknown note instrument {inst}"
            );
            ensure!(
                number(v.get("pan"), 0.)?.abs() <= 1.
                    && number(v.get("fine_pitch"), 0.)?.abs() <= 1200.
                    && integer(v.get("pitch"), 128)? <= 127
                    && (1..=127).contains(&integer(v.get("velocity"), 0)?)
                    && integer(v.get("release"), 0)? <= 127
                    && integer(v.get("channel"), 0)? <= 15
                    && integer(v.get("midi_track"), 0)? < 65535,
                "invalid MIDI note"
            );
        } else {
            // Only a Sampler note plays through its channel.
            ensure!(
                v.get("channel").is_none() || crate::playlist::generated(id),
                "An audio clip plays through its insert, not a channel"
            );
            Self::validate_clip(&self.raw, &self.clock, v)?;
        }
        Ok(())
    }

    pub(crate) fn validate_clip(raw: &Value, clock: &Clock, v: &Value) -> Result<()> {
        let row = v.as_object().context("expected clip")?;
        let [a, b] = clock.span(raw, &v["span"])?;
        ensure!(
            row.keys().all(|k| matches!(
                k.as_str(),
                "take" | "span" | "pan" | "gain" | "speed" | "offset" | "fade_in" | "fade_out"
            ) || (k == "track" && raw["tracks"].is_object())
                || (matches!(
                    k.as_str(),
                    "lane" | "channel" | "mute" | "group" | "color" | "reverse"
                ) && raw["playlist"].is_object())),
            "unknown clip field"
        );
        let take = v["take"].as_str().context("take")?;
        ensure!(raw["takes"][take].is_string(), "unknown take {take}");
        if let Some(track) = v.get("track") {
            ensure!(
                track == "backing" || raw["tracks"][track.as_str().context("track")?].is_object(),
                "unknown track"
            );
        }
        // An audio clip shows on a Playlist track. Its insert routes it.
        if let Some(lane) = v.get("lane") {
            ensure!(
                lane.as_u64()
                    .is_some_and(|n| (1..=u64::from(crate::playlist::TRACKS)).contains(&n)),
                "Choose a Playlist track from 1 to {}",
                crate::playlist::TRACKS
            );
        }
        if let Some(channel) = v.get("channel") {
            let sampler = &raw["playlist"]["samplers"][channel.as_str().context("channel")?];
            ensure!(
                sampler.is_object()
                    && sampler["track"] == *v.get("track").unwrap_or(&json!("backing")),
                "A Sampler note plays through its Sampler's insert"
            );
        }
        if let Some(mute) = v.get("mute") {
            ensure!(mute.is_boolean(), "clip mute must be boolean");
        }
        if let Some(rev) = v.get("reverse") {
            ensure!(rev.is_boolean(), "clip reverse must be boolean");
        }
        if let Some(group) = v.get("group") {
            ensure!(
                group.as_str().is_some_and(|s| !s.trim().is_empty()),
                "clip group must be nonempty"
            );
        }
        if let Some(color) = v.get("color") {
            ensure!(
                color.as_str().is_some_and(crate::mixer::valid_color),
                "clip color must be #RRGGBB"
            );
        }
        ensure!(
            number(v.get("pan"), 0.)?.abs() <= 1.,
            "invalid clip balance"
        );
        let left = integer(v.get("fade_in"), 0)?;
        let right = integer(v.get("fade_out"), 0)?;
        ensure!(
            left != 1 && right != 1 && left.checked_add(right).is_some_and(|n| n <= b - a),
            "invalid clip fades"
        );
        integer(v.get("offset"), 0)?;
        ensure!(
            (number(v.get("gain"), 1.)? as f32).is_finite(),
            "Clip gain exceeds the playback range"
        );
        number(v.get("speed"), 1.)?;
        Ok(())
    }

    fn swap(&mut self, edit: &Value, keys: &mut Keys) -> Result<Value> {
        ensure!(
            (supported(edit) || visual(edit) || routing(edit))
                && edit
                    .as_object()
                    .unwrap()
                    .keys()
                    .all(|k| k == "path" || k == "value"),
            "unsupported edit path"
        );
        let p = edit["path"].as_array().unwrap();
        let (kind, id) = (p[0].as_str().unwrap(), p[1].as_str().unwrap());
        if self.raw.get("playlist").is_some() && matches!(kind, "clips" | "notes") {
            ensure!(!crate::playlist::generated(id), "Edit the source pattern");
            ensure!(
                !self.omitted_maps[usize::from(kind == "clips")],
                "Create the score map through a workspace edit first"
            );
        }
        if kind == "tracks" && p.len() == 2 {
            ensure!(
                self.raw[kind].get(id).is_none_or(|v| v
                    .as_object()
                    .is_some_and(|row| row.keys().all(|k| mix_field(k)))),
                "structural backing change requires workspace editing"
            );
        }
        if matches!(kind, "instruments" | "effects") {
            ensure!(
                live_parameters(kind, &self.raw[kind][id]),
                "Live controls require a processor or stock instrument with params"
            );
        }
        let routed = kind == "clips" && (p.len() == 2 || p[2] == "track" || p[2] == "take");
        let previous = if routed {
            self.layout.route(&self.raw[kind][id])
        } else {
            None
        };
        let old_instrument = if kind == "notes" && !self.scheduled_notes.is_empty() {
            self.raw[kind][id]["instrument"].as_str().map(str::to_owned)
        } else {
            None
        };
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
        let channel = channel_field(edit);
        let lit = |v: Option<&Value>| usize::from(v.is_some_and(|v| v == true));
        if kind == "tracks" && id != "backing" && p.len() == 2 {
            self.solos -= old.as_ref().map_or(0, solo);
            self.solos += solo(&edit["value"]);
        } else if kind == "tracks" && id != "backing" && key == "solo" {
            self.solos -= lit(old.as_ref());
            self.solos += lit(edit.get("value"));
        } else if channel.is_some() && key == "solo" {
            self.channel_solos -= lit(old.as_ref());
            self.channel_solos += lit(edit.get("value"));
        }
        if routed {
            self.layout.change(previous, &self.raw[kind][id]);
        }
        if kind == "clips" && self.raw.get("playlist").is_some() {
            let row = &self.raw[kind][id];
            let lane = row["lane"].as_u64().unwrap_or(1).to_string();
            if row.is_object()
                && (row["mute"] == true || self.raw["playlist"]["tracks"][lane]["mute"] == true)
            {
                self.muted_clips.insert(id.into());
            } else {
                self.muted_clips.remove(id);
            }
        }
        if kind == "notes" && !self.scheduled_notes.is_empty() {
            if let Some(inst) = old_instrument {
                if let Some(notes) = self.scheduled_notes.get_mut(&inst) {
                    notes.remove(id);
                    // Keep dependencies distinct from explicit edits. A neutral
                    // parameter in the same gesture cannot cancel a note change.
                    keys.insert(("schedules".into(), inst));
                }
            }
            if let Some(inst) = self.raw[kind][id]["instrument"].as_str() {
                if let Some(notes) = self.scheduled_notes.get_mut(inst) {
                    notes.insert(id.into());
                    keys.insert(("schedules".into(), inst.into()));
                }
            }
        }
        if routing(edit) {
            if kind == "tracks" {
                keys.insert(("rack".into(), id.into()));
            }
        } else if let Some(channel) = channel {
            keys.insert(("channels".into(), channel.into()));
        } else if kind == "tracks" && key == "stereo_sep" {
            keys.insert(("tracks".into(), id.into()));
            keys.insert(("dsp".into(), id.into()));
        } else if !visual(edit) {
            keys.insert((kind.into(), id.into()));
        }
        let mut inverse = json!({"path":p});
        if let Some(old) = old {
            inverse["value"] = old
        }
        Ok(inverse)
    }

    pub fn apply(&mut self, edits: &[Value], keys: &mut Keys) -> Result<Vec<Value>> {
        let inverse = self.replay(edits, keys)?;
        if let Err(e) = self.validate_layout() {
            self.restore(&inverse);
            return Err(e);
        }
        Ok(inverse)
    }
    /// A peer's committed score can have the same unplayable layout as a
    /// freshly opened workspace. Keep its indexed channel errors for local
    /// edit and audio admission without discarding the committed changes.
    pub fn replay<'a>(
        &mut self,
        edits: impl IntoIterator<Item = &'a Value>,
        keys: &mut Keys,
    ) -> Result<Vec<Value>> {
        let mut inverse = vec![];
        let result = (|| {
            let mut check_playlist = false;
            let mut timed = false;
            for edit in edits {
                inverse.push(self.swap(edit, keys)?);
                let path = &edit["path"];
                check_playlist |= routing(edit)
                    || visual(edit)
                    || (path[0] == "clips" && (path[2].is_null() || path[2] == "track"))
                    || (path[0] == "tracks" && path[2].is_null());
                timed |= timed_edit(edit);
            }
            if timed {
                self.fit_length()?;
            }
            // A live row edit can invalidate a channel's route or a Sampler's
            // insert even if the row itself validates. Check the transaction.
            if check_playlist && self.raw.get("playlist").is_some() {
                crate::playlist::Playlist::read(&self.raw)?.validate(&self.raw)?;
            }
            for (kind, id) in keys.iter() {
                if matches!(kind.as_str(), "rack" | "dsp" | "sends" | "fx_mix") {
                    continue;
                }
                self.validate(
                    if kind == "schedules" {
                        "instruments"
                    } else {
                        kind
                    },
                    id,
                )?;
            }
            self.layout.refresh();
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
        self.restore_with_keys(inverse, &mut Keys::new());
    }
    /// An exact inverse can restore an unfinished draft that fails current
    /// admission. Maintain the indexes without treating it as a new edit.
    pub fn restore_with_keys(&mut self, inverse: &[Value], keys: &mut Keys) {
        for edit in inverse {
            self.swap(edit, keys).expect("inverse of accepted edit");
        }
        // The restored content had this length before. A failure leaves the
        // previous end, which the next accepted change or reload replaces.
        if inverse.iter().any(timed_edit) {
            let _ = self.fit_length();
        }
        self.layout.refresh();
    }
}

/// Live edits that can move the end of the song. Mixer, control and
/// routing gestures never scan the score.
fn timed_edit(e: &Value) -> bool {
    let p = &e["path"];
    matches!(p[0].as_str(), Some("notes" | "clips" | "regions"))
        || (p[0] == "playlist" && p[1] == "markers")
}

/// The same audible interval, source and envelope feed Manual and Batch.
pub(crate) struct Clip<'a> {
    pub track: &'a str,
    pub file: &'a str,
    pub span: [u64; 2],
    pub fades: [u64; 2],
    pub offset: u64,
    pub gain: Value,
    pub balance: [f32; 2],
}

#[cfg(test)]
mod equality_tests {
    use super::same;
    use serde_json::Value;
    #[test]
    fn canonical_numeric_comparison_matches_v1() {
        for (a, b, equal) in [
            ("0.500", "0.5", true),
            ("1e-06", "0.000001", true),
            ("-0.0", "0.0", false),
            ("1", "1.0", false),
            ("9007199254740992", "9007199254740993", false),
            ("18446744073709551616", "18446744073709551617", false),
            ("[{\"level\":0.500}]", "[{\"level\":0.5}]", true),
        ] {
            let x: Value = serde_json::from_str(a).unwrap();
            let y: Value = serde_json::from_str(b).unwrap();
            assert_eq!(same(Some(&x), Some(&y)), equal);
            assert_eq!(
                crate::arrange::digest(&x).unwrap() == crate::arrange::digest(&y).unwrap(),
                equal
            );
        }
    }
}
