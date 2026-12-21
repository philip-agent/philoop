//! The mixer shared by `arrange`, `audio` and the desktop: FL Studio 2026's
//! fader curve and panning law, the 3-band track EQ, stereo separation, fixed
//! 25-slot FX metadata, and the routing of a traditional DAW. Every track
//! outputs to Master or a bus and can send to buses, before or after its
//! fader. Feedback loops are refused, and solo follows each soloed track's
//! path.
use crate::playlist::FX_SLOTS;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// FL Studio's mixer fader top position in the `0..=1.25` volume scale (+5.6 dB).
pub const MAX_VOLUME_NORM: f64 = 1.25;
/// Exact linear gain at `MAX_VOLUME_NORM` (`(11^1.25 - 1) / 10 ≈ 1.90328`).
pub const MAX_VOLUME: f64 = 1.903_281_656_839_282;
/// Where 0 dB sits on a mixer fader as a share of its `0..=1` travel (`1.0 / 1.25`).
pub const FADER_UNITY: f64 = 0.8;
/// FL Studio 2026 default 3-band mixer EQ center frequencies (Hz).
pub const DEFAULT_EQ_HZ: [f64; 3] = [90.0, 1500.0, 8000.0];
/// FL Studio 2026 default 3-band mixer EQ width (`17500 / 65536 ≈ 0.27`).
pub const DEFAULT_EQ_WIDTH: f64 = 17500.0 / 65536.0;
/// Maximum manual per-track delay compensation in samples (2 s at 48 kHz).
pub const MAX_DELAY_SAMPLES: u32 = 96_000;
/// Minimum and maximum mixer EQ frequencies in Hz.
pub const EQ_MIN_HZ: f64 = 10.0;
pub const EQ_MAX_HZ: f64 = 20_000.0;
/// Minimum and maximum mixer EQ gain in dB (`TFXFORM`: -1800..+1800 centi-dB).
pub const EQ_MAX_DB: f64 = 18.0;

/// FL Studio's volume taper: maps `norm` (`0.0` silence, `0.78125` = -5.2 dB,
/// `1.0` = 0.0 dB, `1.25` = +5.6 dB) to a linear amplitude multiplier.
pub fn fl_volume_gain(norm: f64) -> f64 {
    if !norm.is_finite() || norm <= 0.0 {
        0.0
    } else if norm == 1.0 {
        1.0
    } else if norm >= MAX_VOLUME_NORM {
        MAX_VOLUME
    } else {
        (11.0_f64.powf(norm) - 1.0) / 10.0
    }
}

/// Inverse of [`fl_volume_gain`]: maps linear amplitude to FL's `0.0..=1.25` scale.
pub fn fl_volume_norm(gain: f64) -> f64 {
    if !gain.is_finite() || gain <= 0.0 {
        0.0
    } else if gain == 1.0 {
        1.0
    } else {
        ((gain * 10.0 + 1.0).ln() / 11.0_f64.ln()).clamp(0.0, MAX_VOLUME_NORM)
    }
}

/// FL Studio's project panning law (Project general settings).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PanLaw {
    /// Constant-power balance: 0 dB at center, the far side falls off.
    #[default]
    Circular,
    /// Linear balance (0 dB at center and hard pan).
    Triangular,
}

impl PanLaw {
    /// Left/right linear gains for a stereo balance control (track faders
    /// and individual notes): strictly `[1.0, 1.0]` at center so chained
    /// tracks stay unity.
    pub fn balance(self, pan: f64) -> [f64; 2] {
        let p = pan.clamp(-1.0, 1.0);
        if p == 0.0 {
            return [1.0, 1.0];
        }
        match self {
            Self::Circular => {
                if p > 0.0 {
                    [(1.0 - p).sqrt(), 1.0]
                } else {
                    [1.0, (1.0 + p).sqrt()]
                }
            }
            Self::Triangular => [1.0 - p.max(0.0), 1.0 + p.min(0.0)],
        }
    }
}

fn default_eq_width() -> f64 {
    DEFAULT_EQ_WIDTH
}

/// One band of FL Studio's built-in 3-band mixer track EQ.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EqBand {
    #[serde(default)]
    pub db: f64,
    pub hz: f64,
    #[serde(default = "default_eq_width")]
    pub width: f64,
}

impl Default for EqBand {
    fn default() -> Self {
        Self {
            db: 0.0,
            hz: DEFAULT_EQ_HZ[1],
            width: DEFAULT_EQ_WIDTH,
        }
    }
}

impl EqBand {
    pub fn defaults() -> [Self; 3] {
        DEFAULT_EQ_HZ.map(|hz| Self {
            db: 0.0,
            hz,
            width: DEFAULT_EQ_WIDTH,
        })
    }

    pub fn is_flat(&self) -> bool {
        self.db == 0.0
    }

    /// Whether every parameter is in range.
    pub fn valid(&self) -> bool {
        self.db.is_finite()
            && self.db.abs() <= EQ_MAX_DB
            && self.hz.is_finite()
            && (EQ_MIN_HZ..=EQ_MAX_HZ).contains(&self.hz)
            && self.width.is_finite()
            && (0.0..=1.0).contains(&self.width)
    }

    /// Maps FL's normalized `0.0..=1.0` width knob to biquad Q (peaking) or
    /// shelf slope S (low/high shelf).
    pub fn q_or_slope(width: f64, shelf: bool) -> f64 {
        let w = width.clamp(0.0, 1.0);
        if shelf {
            (1.2 - 0.9 * w).clamp(0.25, 1.2)
        } else {
            2.0_f64.powf(2.0 - 4.0 * w)
        }
    }

    /// Maps a normalized knob position `0.0..=1.0` logarithmically to Hz.
    pub fn hz_from_norm(t: f64) -> f64 {
        EQ_MIN_HZ * (EQ_MAX_HZ / EQ_MIN_HZ).powf(t.clamp(0.0, 1.0))
    }

    /// Inverse of [`Self::hz_from_norm`].
    pub fn norm_from_hz(hz: f64) -> f64 {
        (hz.clamp(EQ_MIN_HZ, EQ_MAX_HZ) / EQ_MIN_HZ).ln() / (EQ_MAX_HZ / EQ_MIN_HZ).ln()
    }
}

fn one_f64() -> f64 {
    1.0
}
fn is_one_f64(v: &f64) -> bool {
    *v == 1.0
}

/// Fixed slot placement (`0..FX_SLOTS`) and wet/dry mix (`0.0..=1.0`) for an effect.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FxMeta {
    pub slot: u8,
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub mix: f64,
}

impl FxMeta {
    pub fn at(slot: usize) -> Self {
        Self {
            slot: slot as u8,
            mix: 1.0,
        }
    }
}

/// Validate a hex color like `#RRGGBB`.
pub fn valid_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parses a track's 3-band EQ, returning defaults when absent.
pub fn track_eq(track: &Value) -> Result<[EqBand; 3]> {
    match track.get("eq") {
        None | Some(Value::Null) => Ok(EqBand::defaults()),
        Some(v) => {
            let bands: [EqBand; 3] =
                serde_json::from_value(v.clone()).context("invalid track eq")?;
            ensure!(
                bands.iter().all(EqBand::valid),
                "track EQ parameter out of range"
            );
            Ok(bands)
        }
    }
}

/// Converts FL Studio's stereo separation (`-1.0` = 100% separated, `0.0` =
/// original, `+1.0` = 100% merged/mono) into `(mid_gain, side_gain)`.
pub fn stereo_sep_gains(sep: f64) -> (f64, f64) {
    let s = sep.clamp(-1.0, 1.0);
    if s >= 0.0 {
        (1.0, 1.0 - s)
    } else {
        (1.0 + s, 1.0)
    }
}

/// Validates a track's strip fields beyond `gain`/`pan`/`mute`/`solo`/`name`:
/// its separator and DSP toggles, color, stereo separation, delay and EQ.
pub fn validate_track_dsp(_score: &Value, id: &str, track: &Value) -> Result<()> {
    for flag in ["separator", "fx_enabled", "swap_stereo", "invert_phase"] {
        if let Some(v) = track.get(flag) {
            ensure!(v.is_boolean(), "track {id}: {flag} must be boolean");
        }
    }
    if let Some(v) = track.get("color") {
        ensure!(
            v.as_str().is_some_and(valid_color),
            "track {id}: color must be #RRGGBB"
        );
    }
    if let Some(v) = track.get("stereo_sep") {
        ensure!(
            v.as_f64().is_some_and(|x| x.is_finite() && x.abs() <= 1.0),
            "track {id}: stereo_sep must be in -1..=1"
        );
    }
    if let Some(v) = track.get("delay_samples") {
        ensure!(
            v.as_u64()
                .is_some_and(|n| n <= u64::from(MAX_DELAY_SAMPLES)),
            "track {id}: delay_samples exceeds {MAX_DELAY_SAMPLES}"
        );
    }
    track_eq(track)?;
    Ok(())
}

/// Whether `track` has any non-default strip DSP (EQ, stereo separation, swap,
/// polarity inversion, or manual delay).
pub fn has_strip_dsp(track: &Value) -> bool {
    let eq = track_eq(track).is_ok_and(|b| b.iter().any(|x| !x.is_flat()));
    let sep = track["stereo_sep"].as_f64().unwrap_or(0.0) != 0.0;
    let swap = track["swap_stereo"] == true;
    let invert = track["invert_phase"] == true;
    let delay = track["delay_samples"].as_u64().unwrap_or(0) > 0;
    eq || sep || swap || invert || delay
}

/// Whether `track` has its EQ active (or live EQ control nodes).
pub fn has_track_eq(track: &Value) -> bool {
    track_eq(track).is_ok_and(|b| b.iter().any(|x| !x.is_flat()))
}

/// Builds the single stereo `patch` graph for a track's post-FX, pre-fader DSP
/// (3-band EQ -> stereo separation -> swap stereo -> reverse polarity -> delay).
/// Returns `None` when every control is at its default, emitting zero overhead.
pub fn strip_dsp_patch(track: &Value) -> Option<Value> {
    if !has_strip_dsp(track) {
        return None;
    }
    let eq = track_eq(track).ok()?;
    let sep = track["stereo_sep"].as_f64().unwrap_or(0.0);
    let swap = track["swap_stereo"] == true;
    let invert = track["invert_phase"] == true;
    let delay = track["delay_samples"].as_u64().unwrap_or(0) as usize;
    let mut nodes = json!({
        "in_l": {"op": "input", "channel": 0},
        "in_r": {"op": "input", "channel": 1}
    });
    let mut l = "in_l".to_owned();
    let mut r = "in_r".to_owned();
    let kinds = ["low_shelf", "peak", "high_shelf"];
    if eq.iter().any(|b| !b.is_flat()) {
        for i in 0..3 {
            let b = eq[i];
            let shelf = i != 1;
            nodes[format!("eq{i}_hz")] = json!({"op": "control", "value": b.hz});
            nodes[format!("eq{i}_db")] = json!({"op": "control", "value": b.db});
            nodes[format!("eq{i}_q")] =
                json!({"op": "control", "value": EqBand::q_or_slope(b.width, shelf)});
            let nl = format!("eq{i}_l");
            let nr = format!("eq{i}_r");
            nodes[&nl] = json!({
                "op": "biquad", "input": l, "kind": kinds[i],
                "hz": format!("eq{i}_hz"), "db": format!("eq{i}_db"), "q": format!("eq{i}_q")
            });
            nodes[&nr] = json!({
                "op": "biquad", "input": r, "kind": kinds[i],
                "hz": format!("eq{i}_hz"), "db": format!("eq{i}_db"), "q": format!("eq{i}_q")
            });
            l = nl;
            r = nr;
        }
    }
    if sep != 0.0 {
        let (mg, sg) = stereo_sep_gains(sep);
        nodes["half"] = json!({"op": "control", "value": 0.5});
        nodes["sep_m"] = json!({"op": "control", "value": mg});
        nodes["sep_s"] = json!({"op": "control", "value": sg});
        nodes["sum"] = json!({"op": "add", "a": l, "b": r});
        nodes["diff"] = json!({"op": "sub", "a": l, "b": r});
        nodes["mid"] = json!({"op": "mul", "a": "sum", "b": "half"});
        nodes["side"] = json!({"op": "mul", "a": "diff", "b": "half"});
        nodes["ms_m"] = json!({"op": "mul", "a": "mid", "b": "sep_m"});
        nodes["ms_s"] = json!({"op": "mul", "a": "side", "b": "sep_s"});
        nodes["sep_l"] = json!({"op": "add", "a": "ms_m", "b": "ms_s"});
        nodes["sep_r"] = json!({"op": "sub", "a": "ms_m", "b": "ms_s"});
        l = "sep_l".into();
        r = "sep_r".into();
    }
    if swap {
        std::mem::swap(&mut l, &mut r);
    }
    if invert {
        nodes["neg"] = json!({"op": "control", "value": -1.0});
        nodes["inv_l"] = json!({"op": "mul", "a": l, "b": "neg"});
        nodes["inv_r"] = json!({"op": "mul", "a": r, "b": "neg"});
        l = "inv_l".into();
        r = "inv_r".into();
    }
    if delay > 0 {
        nodes["dly_l"] = json!({"op": "delay", "input": l, "frames": delay, "feedback": 0.0});
        nodes["dly_r"] = json!({"op": "delay", "input": r, "frames": delay, "feedback": 0.0});
        l = "dly_l".into();
        r = "dly_r".into();
    }
    Some(json!({"op": "patch", "graph": {"nodes": nodes, "outputs": [l, r]}}))
}

/// Stereo L/R swap patch for a Sampler.
pub fn swap_stereo_patch() -> Value {
    json!({
        "op": "patch",
        "graph": {
            "nodes": {
                "l": {"op": "input", "channel": 0},
                "r": {"op": "input", "channel": 1}
            },
            "outputs": ["r", "l"]
        }
    })
}

/// Where a track's output goes: a bus's ID, or `backing` for Master. Master
/// itself goes nowhere and returns `backing`.
pub fn track_output(score: &Value, id: &str) -> String {
    score["tracks"][id]["output"]
        .as_str()
        .unwrap_or("backing")
        .to_owned()
}

/// A track's sends: each bus it sends to and the send's linear gain. Master
/// has none.
pub fn track_sends(score: &Value, id: &str) -> BTreeMap<String, f64> {
    if id == "backing" {
        return BTreeMap::new();
    }
    score["tracks"][id]["sends"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
        .collect()
}

/// The buses a track sends to before its fader, from the stem. The others
/// tap after the fader.
pub fn pre_sends(score: &Value, id: &str) -> BTreeSet<String> {
    score["tracks"][id]["pre_sends"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// Whether any track outputs to a bus or sends anywhere. Without, every
/// track plays straight into Master through the pairwise sum tree.
pub fn routed(score: &Value) -> bool {
    score["tracks"]
        .as_object()
        .into_iter()
        .flatten()
        .any(|(id, row)| {
            id != "backing"
                && (row.get("output").is_some()
                    || row["sends"].as_object().is_some_and(|m| !m.is_empty()))
        })
}

/// The tracks each track's sound reaches directly: its output (Master when
/// absent) and every bus it sends to, even at zero gain. Master reaches none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Routes {
    targets: BTreeMap<String, BTreeSet<String>>,
}

impl Routes {
    pub fn read(score: &Value) -> Self {
        let mut targets = BTreeMap::from([("backing".to_owned(), BTreeSet::new())]);
        for (id, row) in score["tracks"].as_object().into_iter().flatten() {
            if id == "backing" {
                continue;
            }
            let mut to = BTreeSet::from([row["output"].as_str().unwrap_or("backing").to_owned()]);
            to.extend(
                row["sends"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| k.clone()),
            );
            targets.insert(id.clone(), to);
        }
        Self { targets }
    }

    /// Every track, Master included.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.targets.keys().map(String::as_str)
    }

    /// Where `id` outputs and sends.
    pub fn targets(&self, id: &str) -> impl Iterator<Item = &str> {
        self.targets
            .get(id)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    /// The tracks feeding `id` directly.
    pub fn sources<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.targets
            .iter()
            .filter(move |(_, to)| to.contains(id))
            .map(|(from, _)| from.as_str())
    }

    /// `starts` and every track their sound reaches: their output chains and
    /// send targets, transitively.
    pub fn downstream<'a>(&self, starts: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut queue: VecDeque<String> = starts.into_iter().map(str::to_owned).collect();
        while let Some(id) = queue.pop_front() {
            if seen.insert(id.clone()) {
                queue.extend(self.targets(&id).map(str::to_owned));
            }
        }
        seen
    }

    /// `starts` and every track whose sound reaches them through outputs or
    /// sends, transitively.
    pub fn upstream<'a>(&self, starts: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut queue: VecDeque<String> = starts.into_iter().map(str::to_owned).collect();
        while let Some(id) = queue.pop_front() {
            if seen.insert(id.clone()) {
                queue.extend(self.sources(&id).map(str::to_owned));
            }
        }
        seen
    }

    /// Whether `from`'s sound reaches `to`.
    pub fn reaches(&self, from: &str, to: &str) -> bool {
        self.downstream([from]).contains(to)
    }

    /// Whether routing `src` into `dst` would make a feedback loop.
    pub fn would_loop(&self, src: &str, dst: &str) -> bool {
        src == dst || src == "backing" || self.reaches(dst, src)
    }

    /// Every track with the tracks it plays into before it: Master first,
    /// then each target before its sources, ties by ID. Refuses a feedback
    /// loop or a route into a missing track.
    pub fn order(&self) -> Result<Vec<String>> {
        let mut waiting: BTreeMap<&str, usize> = BTreeMap::new();
        let mut feeders: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (src, to) in &self.targets {
            for dst in to {
                ensure!(
                    self.targets.contains_key(dst),
                    "Track {src} plays into a missing track {dst}"
                );
                feeders.entry(dst).or_default().push(src);
            }
            waiting.insert(src, to.len());
        }
        let mut ready: BTreeSet<(bool, &str)> = waiting
            .iter()
            .filter(|(_, n)| **n == 0)
            .map(|(id, _)| (*id != "backing", *id))
            .collect();
        let mut order = Vec::with_capacity(self.targets.len());
        while let Some((_, dst)) = ready.pop_first() {
            order.push(dst.to_owned());
            for src in feeders.get(dst).into_iter().flatten() {
                let n = waiting.get_mut(src).unwrap();
                *n -= 1;
                if *n == 0 {
                    ready.insert((*src != "backing", src));
                }
            }
        }
        ensure!(
            order.len() == self.targets.len(),
            "These outputs and sends make a feedback loop"
        );
        Ok(order)
    }
}

/// The tracks a solo silences. With any track soloed, a track is heard only
/// if it is soloed, downstream of a soloed track (its output chain and send
/// targets) or upstream of one (the tracks feeding it). Master is always
/// heard. Mute is separate.
pub fn silenced(score: &Value) -> BTreeSet<String> {
    let tracks = score["tracks"].as_object();
    let soloed: Vec<&str> = tracks
        .into_iter()
        .flatten()
        .filter(|(id, row)| *id != "backing" && row["solo"] == true)
        .map(|(id, _)| id.as_str())
        .collect();
    if soloed.is_empty() {
        return BTreeSet::new();
    }
    let routes = Routes::read(score);
    let mut heard = routes.downstream(soloed.iter().copied());
    heard.extend(routes.upstream(soloed.iter().copied()));
    tracks
        .into_iter()
        .flatten()
        .map(|(id, _)| id)
        .filter(|id| *id != "backing" && !heard.contains(*id))
        .cloned()
        .collect()
}

/// Resolves a track's fixed `0..FX_SLOTS` effect slots from its active
/// `tracks[track].effects`, `bypassed`, and `fx` metadata. Effects without
/// `FxMeta` are placed in the next free slot.
pub fn resolve_slots(
    score: &Value,
    bypassed: &BTreeMap<String, (String, usize)>,
    fx: &BTreeMap<String, FxMeta>,
    track: &str,
) -> [Option<(String, bool, f64)>; FX_SLOTS] {
    let mut out: [Option<(String, bool, f64)>; FX_SLOTS] = std::array::from_fn(|_| None);
    let active: Vec<String> = score["tracks"][track]["effects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let mut parked: Vec<(usize, String)> = bypassed
        .iter()
        .filter(|(_, (t, _))| t == track)
        .map(|(id, (_, at))| (*at, id.clone()))
        .collect();
    parked.sort();
    // Place effects that carry an explicit slot first.
    let mut unplaced = vec![];
    for id in &active {
        if let Some(meta) = fx.get(id) {
            let s = usize::from(meta.slot);
            if s < FX_SLOTS && out[s].is_none() {
                out[s] = Some((id.clone(), true, meta.mix));
                continue;
            }
        }
        unplaced.push((id.clone(), true, fx.get(id).map_or(1.0, |m| m.mix)));
    }
    for (at, id) in parked {
        if let Some(meta) = fx.get(&id) {
            let s = usize::from(meta.slot);
            if s < FX_SLOTS && out[s].is_none() {
                out[s] = Some((id, false, meta.mix));
                continue;
            }
        }
        if at < FX_SLOTS && out[at].is_none() {
            out[at] = Some((id.clone(), false, fx.get(&id).map_or(1.0, |m| m.mix)));
        } else {
            unplaced.push((id, false, 1.0));
        }
    }
    for entry in unplaced {
        if let Some(slot) = out.iter_mut().find(|s| s.is_none()) {
            *slot = Some(entry);
        }
    }
    out
}

/// Converts a fixed `0..FX_SLOTS` layout back into `tracks[track].effects`,
/// updated `bypassed`, and updated `fx` metadata edits.
pub fn commit_slots_edits(
    track: &str,
    slots: &[Option<(String, bool, f64)>; FX_SLOTS],
    old_bypassed: &BTreeMap<String, (String, usize)>,
    old_fx: &BTreeMap<String, FxMeta>,
) -> Vec<Value> {
    let mut effects = vec![];
    let mut bypassed: BTreeMap<String, (String, usize)> = old_bypassed
        .iter()
        .filter(|(_, (t, _))| t != track)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut fx = old_fx.clone();
    // Remove metadata for effects that used to live on this track; re-add below.
    let kept: BTreeSet<&str> = slots
        .iter()
        .flatten()
        .map(|(id, _, _)| id.as_str())
        .collect();
    for (id, (t, _)) in old_bypassed {
        if t == track && !kept.contains(id.as_str()) {
            fx.remove(id);
        }
    }
    let mut playing = 0usize;
    for (idx, entry) in slots.iter().enumerate() {
        let Some((id, on, mix)) = entry else {
            continue;
        };
        if *on {
            effects.push(id.clone());
            playing += 1;
        } else {
            bypassed.insert(id.clone(), (track.to_owned(), playing));
        }
        fx.insert(
            id.clone(),
            FxMeta {
                slot: idx as u8,
                mix: mix.clamp(0.0, 1.0),
            },
        );
    }
    let mut edits = vec![json!({"path": ["tracks", track, "effects"], "value": effects})];
    if bypassed != *old_bypassed {
        let mut e = json!({"path": ["playlist", "bypassed"]});
        if !bypassed.is_empty() {
            e["value"] = json!(bypassed);
        }
        edits.push(e);
    }
    if fx != *old_fx {
        let mut e = json!({"path": ["playlist", "fx"]});
        if !fx.is_empty() {
            e["value"] = json!(fx);
        }
        edits.push(e);
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_curve_matches_fl_studio_landmarks() {
        assert_eq!(fl_volume_gain(0.0), 0.0);
        assert_eq!(fl_volume_gain(1.0), 1.0);
        let top_db = 20.0 * fl_volume_gain(1.25).log10();
        assert!((top_db - 5.59).abs() < 0.02, "{top_db}");
        // FL's 78% channel knob, which After Hours' faders fold in.
        let knob = fl_volume_gain(100.0 / 128.0);
        assert!((knob - 0.551).abs() < 0.002, "{knob}");
        for v in [0.0, 0.25, 0.5, 100.0 / 128.0, 1.0, 1.25] {
            let round = fl_volume_norm(fl_volume_gain(v));
            assert!((round - v).abs() < 1e-12, "{v} -> {round}");
        }
    }

    #[test]
    fn a_fader_pan_is_unity_at_center_under_either_law() {
        for law in [PanLaw::Circular, PanLaw::Triangular] {
            assert_eq!(law.balance(0.0), [1.0, 1.0]);
            assert_eq!(law.balance(-1.0), [1.0, 0.0]);
            assert_eq!(law.balance(1.0), [0.0, 1.0]);
        }
        let [l, r] = PanLaw::Circular.balance(0.5);
        assert!((l - 0.5f64.sqrt()).abs() < 1e-15 && r == 1.0);
        assert_eq!(PanLaw::Triangular.balance(0.5), [0.5, 1.0]);
    }

    #[test]
    fn stereo_separation_matches_fl_direction() {
        assert_eq!(stereo_sep_gains(0.0), (1.0, 1.0));
        // Positive = merged (mono: side = 0).
        assert_eq!(stereo_sep_gains(1.0), (1.0, 0.0));
        // Negative = separated (side-only: mid = 0).
        assert_eq!(stereo_sep_gains(-1.0), (0.0, 1.0));
    }

    /// Drums and Keys output to the Group bus, which outputs to Master.
    /// Keys sends to the Verb bus before its fader.
    fn routed_song() -> Value {
        json!({"tracks":{
            "drums":{"kind":"instrument","name":"Drums","position":0,"output":"group"},
            "keys":{"kind":"instrument","name":"Keys","position":1,"output":"group",
                "sends":{"verb":0.5},"pre_sends":["verb"]},
            "bass":{"kind":"instrument","name":"Bass","position":2},
            "group":{"kind":"bus","name":"Group","position":3},
            "verb":{"kind":"bus","name":"Verb","position":4,"output":"group"},
            "backing":{}
        }})
    }

    #[test]
    fn outputs_and_sends_order_targets_first_and_refuse_loops() -> Result<()> {
        let song = routed_song();
        assert!(routed(&song));
        assert_eq!(track_output(&song, "keys"), "group");
        assert_eq!(track_output(&song, "bass"), "backing");
        assert_eq!(
            track_sends(&song, "keys"),
            BTreeMap::from([("verb".into(), 0.5)])
        );
        assert_eq!(pre_sends(&song, "keys"), BTreeSet::from(["verb".into()]));
        let routes = Routes::read(&song);
        let order = routes.order()?;
        let at = |id: &str| order.iter().position(|x| x == id).unwrap();
        assert_eq!(order[0], "backing");
        assert!(at("group") < at("verb") && at("verb") < at("keys"));
        assert!(at("group") < at("drums"));
        // Routing a bus back into a track that feeds it is a loop, even
        // through a zero-gain send.
        assert!(routes.would_loop("group", "verb"));
        assert!(routes.would_loop("verb", "verb"));
        assert!(!routes.would_loop("bass", "verb"));
        let mut looped = song.clone();
        looped["tracks"]["group"]["sends"] = json!({"verb":0.0});
        assert!(Routes::read(&looped).order().is_err());
        // Every track on Master and no sends is the plain sum.
        let plain = json!({"tracks":{"a":{"kind":"audio","name":"A","position":0}}});
        assert!(!routed(&plain));
        Ok(())
    }

    #[test]
    fn solo_keeps_a_tracks_path_and_what_feeds_it() {
        let silenced_with = |song: &Value, solo: &[&str]| {
            let mut s = song.clone();
            for id in solo {
                s["tracks"][*id]["solo"] = json!(true);
            }
            silenced(&s)
        };
        let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let mut song = routed_song();
        assert!(silenced(&song).is_empty());
        // Keys keeps its bus, its send target and Master. Drums and Bass go.
        assert_eq!(silenced_with(&song, &["keys"]), ids(&["bass", "drums"]));
        // A soloed bus keeps what feeds it, sends included.
        assert_eq!(silenced_with(&song, &["verb"]), ids(&["bass", "drums"]));
        assert_eq!(silenced_with(&song, &["group"]), ids(&["bass"]));
        // Bass alone plays into Master.
        assert_eq!(
            silenced_with(&song, &["bass"]),
            ids(&["drums", "group", "keys", "verb"])
        );
        // Two soloed tracks keep both paths.
        assert_eq!(
            silenced_with(&song, &["bass", "drums"]),
            ids(&["keys", "verb"])
        );
        // A muted path stays in the solo; mute is separate.
        song["tracks"]["group"]["mute"] = json!(true);
        assert_eq!(silenced_with(&song, &["keys"]), ids(&["bass", "drums"]));
    }
}
