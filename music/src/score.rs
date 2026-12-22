use crate::time::Clock;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub type Keys = BTreeSet<(String, String)>;

/// Track fields a live session edits like a fader, without a new graph.
fn mix_field(key: &str) -> bool {
    matches!(
        key,
        "gain" | "pan" | "mute" | "solo" | "name" | "color" | "separator" | "stereo_sep"
    )
}
/// The fields a score track row can hold. A Playlist song's tracks have a
/// kind, a position and routing; a plain score's tracks list instruments.
pub(crate) fn track_field(key: &str, playlist: bool) -> bool {
    mix_field(key)
        || matches!(
            key,
            "effects" | "fx_enabled" | "swap_stereo" | "invert_phase" | "delay_samples" | "eq"
        )
        || if playlist {
            matches!(
                key,
                "kind"
                    | "position"
                    | "folded"
                    | "output"
                    | "sends"
                    | "pre_sends"
                    | "cut_self"
                    | "cut_by"
                    | "swing_mix"
            )
        } else {
            key == "instruments"
        }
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
    // A Sampler's hits sum on its stereo stage, never directly on the track.
    fn route(&self, clip: &Value) -> Option<(String, u64)> {
        if clip["sampler"] == true {
            return None;
        }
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
    /// The tracks a solo elsewhere silences, with their pre-fader sends.
    pub silenced: BTreeSet<String>,
    /// Project panning law (Circular default for Playlist songs, Triangular for plain scores).
    pub pan_law: crate::mixer::PanLaw,
    /// Muted audio clips. They stay in the score, silent.
    pub(crate) muted_clips: BTreeSet<String>,
    layout: Layout,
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

/// Whether the song has a PACT instrument or effect, which hears the meter.
fn hears_meter(raw: &Value) -> bool {
    ["instruments", "effects"].iter().any(|kind| {
        raw[kind]
            .as_object()
            .is_some_and(|rows| rows.values().any(|row| row["op"] == "pact"))
    })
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
        (Some("playlist"), Some("patterns"), 4) => matches!(seg(3), Some("name" | "color")),
        // A track's place in the Playlist and Mixer, and a bus's fold, are
        // only shown.
        (Some("tracks"), Some(id), 3) => {
            id != "backing" && matches!(seg(2), Some("position" | "folded"))
        }
        // The face a plugin shows. It sounds the same.
        (Some("instruments" | "effects"), Some(_), 3) => seg(2) == Some("view"),
        _ => false,
    }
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

pub fn supported(e: &Value) -> bool {
    let Some(p) = e["path"].as_array() else {
        return false;
    };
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
        let silenced = crate::mixer::silenced(&raw);
        let pan_law = if raw.get("playlist").is_some() {
            raw["playlist"]
                .get("pan_law")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or(crate::mixer::PanLaw::Circular)
        } else {
            crate::mixer::PanLaw::Triangular
        };
        Ok(Self {
            rides: Default::default(),
            omitted_maps,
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
            silenced,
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

    /// The level of a track's pre-fader send to `dst`: its gain, or silence
    /// when the track is muted or a solo silences it.
    pub(crate) fn pre_send_gain(&self, src: &str, dst: &str, base: f64) -> f32 {
        if self.silent(src) {
            0.0
        } else {
            self.effective_send_gain(src, dst, base)
        }
    }

    pub fn span(&self, v: &Value) -> Result<[u64; 2]> {
        self.clock.span(&self.raw, v)
    }
    /// Whether a track's fader and pre-fader sends are silent: it is muted
    /// or a solo silences it. Master is never silenced by a solo.
    pub fn silent(&self, id: &str) -> bool {
        self.raw["tracks"][id]["mute"] == true || self.silenced.contains(id)
    }
    /// One balance law for both playback and the exported patch. Keep the
    /// number type for the batch graph because it participates in v1 seals.
    pub fn balance(&self, id: &str) -> [(f64, bool); 2] {
        let t = &self.raw["tracks"][id];
        let muted = self.silent(id);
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
    /// A Sampler track's polarity, as the level of its Sampler stage.
    pub(crate) fn sampler_level(&self, id: &str) -> [f32; 2] {
        if self.raw["playlist"]["samplers"][id]["invert_phase"] == true {
            [-1.; 2]
        } else {
            [1.; 2]
        }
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
            // The meter groups beats on screen. A PACT plugin also hears it
            // as the time signature of its bars, so for one a new meter
            // builds the graph again, as a new tempo does.
            let shown = match key.as_str() {
                "playlist" | "notes" | "clips" | "effects" | "tracks" => true,
                "meter" => !hears_meter(&self.raw) && !hears_meter(&next.raw),
                _ => false,
            };
            if !shown && self.raw.get(key) != next.raw.get(key) {
                return None;
            }
        }
        let mut keys = Keys::new();
        // A new track, output or send target needs new buses. Levels, send
        // gains and Pre switches play live.
        if self.track_ids() != next.track_ids()
            || crate::mixer::routed(&self.raw) != crate::mixer::routed(&next.raw)
        {
            return None;
        }
        for track in self.track_ids() {
            if track != "backing" {
                let old_sends: BTreeSet<&str> = self.raw["tracks"][track]["sends"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| k.as_str())
                    .collect();
                let new_sends: BTreeSet<&str> = next.raw["tracks"][track]["sends"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| k.as_str())
                    .collect();
                if crate::mixer::track_output(&self.raw, track)
                    != crate::mixer::track_output(&next.raw, track)
                    || old_sends != new_sends
                {
                    return None;
                }
            }
            let old = &self.raw["tracks"][track];
            let new = &next.raw["tracks"][track];
            if old["instruments"] != new["instruments"] || old["kind"] != new["kind"] {
                return None;
            }
            if old["sends"] != new["sends"] || old["pre_sends"] != new["pre_sends"] {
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
            }
        }
        // A muted audio clip goes silent and back.
        for id in self.muted_clips.symmetric_difference(&next.muted_clips) {
            keys.insert(("clips".into(), id.clone()));
        }
        // A new Sampler or a swapped one needs new buses. Its polarity
        // plays live.
        let (old, new) = (&self.raw["playlist"], &next.raw["playlist"]);
        let ids = |list: &Value, kind: &str| {
            list[kind]
                .as_object()
                .map(|m| m.keys().cloned().collect::<BTreeSet<_>>())
                .unwrap_or_default()
        };
        if ids(old, "samplers") != ids(new, "samplers")
            || ids(old, "samplers")
                .iter()
                .any(|id| old["samplers"][id]["swap_stereo"] != new["samplers"][id]["swap_stereo"])
        {
            return None;
        }
        for id in ids(old, "samplers") {
            let (a, b) = (&old["samplers"][&id], &new["samplers"][&id]);
            if a["invert_phase"] != b["invert_phase"] {
                keys.insert(("samplers".into(), id.clone()));
            }
            // A hit rings on past the end of the song by its Sampler's trim
            // and rate, which its row doesn't show.
            if a != b {
                for (clip, row) in next.raw["clips"].as_object().into_iter().flatten() {
                    if row["sampler"] == true && row["track"] == id.as_str() {
                        keys.insert(("clips".into(), clip.clone()));
                    }
                }
            }
        }
        for id in ids(old, "fx").union(&ids(new, "fx")) {
            if old["fx"][id]["mix"] != new["fx"][id]["mix"] {
                keys.insert(("fx_mix".into(), id.clone()));
            }
        }
        Some(keys)
    }
    pub(crate) fn validate(&self, kind: &str, id: &str) -> Result<()> {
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
            // A Playlist track's fader tops out at FL Studio's +5.6 dB.
            let top = if self.raw["playlist"].is_object() {
                crate::mixer::MAX_VOLUME
            } else {
                f32::MAX as f64
            };
            ensure!(
                (0.0..=top).contains(&number(v.get("gain"), 1.)?)
                    && number(v.get("pan"), 0.)?.abs() <= 1.,
                "invalid gain or pan"
            );
            crate::mixer::validate_track_dsp(&self.raw, id, v)?;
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
                    Some("native" | "pact")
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
            // Only a clip's generated Sampler hit plays through a Sampler.
            ensure!(
                v.get("sampler").is_none() || crate::playlist::generated(id),
                "An audio clip plays on its audio track, not a Sampler"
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
                    "sampler" | "mute" | "group" | "color" | "reverse"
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
        if let Some(sampler) = v.get("sampler") {
            let track = v["track"].as_str().unwrap_or("");
            ensure!(
                sampler == true && raw["playlist"]["samplers"][track].is_object(),
                "A Sampler hit plays on its Sampler track"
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
            ensure!(!crate::playlist::generated(id), "Edit the source clip");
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
        let routed = kind == "clips" && (p.len() == 2 || p[2] == "track" || p[2] == "take");
        let previous = if routed {
            self.layout.route(&self.raw[kind][id])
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
        // A solo, or a row replaced whole, can silence or restore any track.
        if kind == "tracks" && (p.len() == 2 || key == "solo") {
            self.silenced = crate::mixer::silenced(&self.raw);
        }
        if routed {
            self.layout.change(previous, &self.raw[kind][id]);
        }
        if kind == "clips" && self.raw.get("playlist").is_some() {
            let row = &self.raw[kind][id];
            if row.is_object() && row["mute"] == true {
                self.muted_clips.insert(id.into());
            } else {
                self.muted_clips.remove(id);
            }
        }
        let sep_changed = kind == "tracks"
            && (key == "stereo_sep"
                || (p.len() == 2
                    && old
                        .as_ref()
                        .and_then(|v| v["stereo_sep"].as_f64())
                        .unwrap_or(0.0)
                        != edit
                            .get("value")
                            .and_then(|v| v["stereo_sep"].as_f64())
                            .unwrap_or(0.0)));
        if routing(edit) {
            if kind == "tracks" {
                keys.insert(("rack".into(), id.into()));
            }
        } else if sep_changed {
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
                // Master holds only its own fields, and a track keeps a name.
                check_playlist |= routing(edit)
                    || visual(edit)
                    || (path[0] == "clips" && (path[2].is_null() || path[2] == "track"))
                    || (path[0] == "tracks"
                        && (path[1] == "backing" || path[2].is_null() || path[2] == "name"));
                timed |= timed_edit(edit);
            }
            if timed {
                self.fit_length()?;
            }
            // A live row edit can put a clip on the wrong kind of track or
            // leave a track nameless even if the row itself validates.
            // Check the transaction.
            if check_playlist && self.raw.get("playlist").is_some() {
                crate::playlist::Playlist::read(&self.raw)?.validate(&self.raw)?;
            }
            for (kind, id) in keys.iter() {
                if matches!(
                    kind.as_str(),
                    "rack" | "dsp" | "sends" | "fx_mix" | "samplers"
                ) {
                    continue;
                }
                self.validate(kind, id)?;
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
