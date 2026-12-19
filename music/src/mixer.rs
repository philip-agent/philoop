//! FL Studio 2026 mixer curves, panning law, 3-band track EQ, stereo
//! separation, DAG send routing, fixed 25-slot FX metadata and
//! solo-by-muting helpers shared by `arrange`, `audio` and the desktop.
use crate::arrange::object;
use crate::playlist::{insert_key, track_number, DEFAULT_INSERTS, FX_SLOTS, INSERTS, TRACKS};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// FL Studio's default channel volume knob position (78%, -5.2 dB, ~0.551 gain).
pub const DEFAULT_CHANNEL_VOLUME_NORM: f64 = 100.0 / 128.0;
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
/// Maximum manual per-insert delay compensation in samples (2 s at 48 kHz).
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

/// Linear gain of FL Studio's default 78% (`100/128`) channel volume (`≈ 0.551`).
pub fn default_channel_volume() -> f64 {
    fl_volume_gain(DEFAULT_CHANNEL_VOLUME_NORM)
}

/// FL Studio's project panning law (Project general settings).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PanLaw {
    /// Constant-power (-3 dB at center on channels; 0 dB center stereo balance on mixer/notes).
    #[default]
    Circular,
    /// Linear balance (0 dB at center and hard pan).
    Triangular,
}

impl PanLaw {
    /// Left/right linear gains for a channel-rack pan in `-1.0..=1.0`.
    pub fn channel(self, pan: f64) -> [f64; 2] {
        let p = pan.clamp(-1.0, 1.0);
        match self {
            Self::Circular => {
                let theta = (p + 1.0) * std::f64::consts::FRAC_PI_4;
                [theta.cos(), theta.sin()]
            }
            Self::Triangular => [1.0 - p.max(0.0), 1.0 + p.min(0.0)],
        }
    }

    /// Left/right linear gains for a stereo balance control (mixer tracks and
    /// individual notes): strictly `[1.0, 1.0]` at center so chained inserts stay unity.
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

/// Where a mixer insert is docked in FL Studio's Mixer.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    Left,
    #[default]
    Middle,
    Right,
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
            for b in &bands {
                ensure!(
                    b.db.is_finite()
                        && b.db.abs() <= EQ_MAX_DB
                        && b.hz.is_finite()
                        && (EQ_MIN_HZ..=EQ_MAX_HZ).contains(&b.hz)
                        && b.width.is_finite()
                        && (0.0..=1.0).contains(&b.width),
                    "track EQ parameter out of range"
                );
            }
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

/// Validates a track's extended mixer fields (beyond `gain`/`pan`/`mute`/`solo`/`name`).
pub fn validate_track_dsp(score: &Value, id: &str, track: &Value) -> Result<()> {
    if let Some(v) = track.get("locked") {
        ensure!(v.is_boolean(), "track {id}: locked must be boolean");
    }
    if let Some(v) = track.get("separator") {
        ensure!(v.is_boolean(), "track {id}: separator must be boolean");
    }
    if let Some(v) = track.get("fx_enabled") {
        ensure!(v.is_boolean(), "track {id}: fx_enabled must be boolean");
    }
    if let Some(v) = track.get("swap_stereo") {
        ensure!(v.is_boolean(), "track {id}: swap_stereo must be boolean");
    }
    if let Some(v) = track.get("invert_phase") {
        ensure!(v.is_boolean(), "track {id}: invert_phase must be boolean");
    }
    if let Some(v) = track.get("color") {
        ensure!(
            v.as_str().is_some_and(valid_color),
            "track {id}: color must be #RRGGBB"
        );
    }
    if let Some(v) = track.get("dock") {
        let _: Dock = serde_json::from_value(v.clone()).context("invalid track dock")?;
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
    if let Some(v) = track.get("sends") {
        ensure!(id != "backing", "Master cannot send to other inserts");
        let map = object(v).context("track sends must be an object")?;
        for (dst, gain) in map {
            ensure!(dst != id, "track {id} cannot send to itself");
            ensure!(
                dst == "backing" || insert_key(dst).is_ok(),
                "track {id}: invalid send target {dst}"
            );
            if score["tracks"].is_object() && dst != "backing" {
                ensure!(
                    score["tracks"].get(dst).is_some(),
                    "track {id}: unknown send target {dst}"
                );
            }
            ensure!(
                gain.as_f64()
                    .is_some_and(|g| g.is_finite() && (0.0..=f32::MAX as f64).contains(&g)),
                "track {id}: invalid send gain to {dst}"
            );
        }
    }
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

/// Stereo L/R swap patch for a Sampler channel.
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

/// Returns a track's outgoing sends (`dst -> linear gain`). Inserts without an
/// explicit `sends` map default to `{"backing": 1.0}`; Master returns empty.
pub fn insert_sends(score: &Value, id: &str) -> BTreeMap<String, f64> {
    if id == "backing" {
        return BTreeMap::new();
    }
    match score["tracks"][id].get("sends").and_then(Value::as_object) {
        Some(map) => map
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
            .collect(),
        None => BTreeMap::from([("backing".to_owned(), 1.0)]),
    }
}

/// True when any insert uses non-default routing (anything other than a single
/// 1.0 send to Master).
pub fn has_custom_sends(score: &Value) -> bool {
    score["tracks"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, _)| id.as_str() != "backing")
        .any(|(id, row)| {
            row.get("sends").is_some_and(|_| {
                let s = insert_sends(score, id);
                s.len() != 1 || s.get("backing").copied() != Some(1.0)
            })
        })
}

/// Topological order of all tracks in `score` (`backing` first, every target
/// before every source that sends to it). Rejects routing cycles.
pub fn insert_topo_order(score: &Value) -> Result<Vec<String>> {
    let mut ids = BTreeSet::from(["backing".to_owned()]);
    if let Some(map) = score["tracks"].as_object() {
        ids.extend(map.keys().cloned());
    }
    // Edge: dst -> src (we want dst emitted BEFORE src so src's bus index > dst's).
    let mut indegree: BTreeMap<String, usize> = ids.iter().map(|id| (id.clone(), 0)).collect();
    let mut feeders: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for src in &ids {
        for dst in insert_sends(score, src).keys() {
            ensure!(ids.contains(dst), "track {src}: unknown send target {dst}");
            *indegree.get_mut(src).unwrap() += 1;
            feeders.entry(dst.clone()).or_default().push(src.clone());
        }
    }
    // Deterministic min-heap-like order via BTreeSet; "backing" comes first.
    let mut ready: BTreeSet<(u8, String)> = indegree
        .iter()
        .filter(|(_, &deg)| deg == 0)
        .map(|(id, _)| (u8::from(id != "backing"), id.clone()))
        .collect();
    let mut order = Vec::with_capacity(ids.len());
    while let Some((_, dst)) = ready.pop_first() {
        order.push(dst.clone());
        if let Some(list) = feeders.get(&dst) {
            for src in list {
                let deg = indegree.get_mut(src).unwrap();
                *deg -= 1;
                if *deg == 0 {
                    ready.insert((u8::from(src != "backing"), src.clone()));
                }
            }
        }
    }
    ensure!(order.len() == ids.len(), "Mixer routing cycle detected");
    Ok(order)
}

/// All tracks reachable downstream from `starts` (inclusive) via non-zero sends.
pub fn reachable_downstream(score: &Value, starts: &BTreeSet<String>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut q: VecDeque<String> = starts.iter().cloned().collect();
    while let Some(id) = q.pop_front() {
        if !seen.insert(id.clone()) {
            continue;
        }
        for (dst, gain) in insert_sends(score, &id) {
            if gain > 0.0 && !seen.contains(&dst) {
                q.push_back(dst);
            }
        }
    }
    seen
}

/// All tracks reachable upstream from `starts` (inclusive) via non-zero sends.
pub fn reachable_upstream(score: &Value, starts: &BTreeSet<String>) -> BTreeSet<String> {
    let mut rev: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(map) = score["tracks"].as_object() {
        for src in map.keys() {
            for (dst, gain) in insert_sends(score, src) {
                if gain > 0.0 {
                    rev.entry(dst).or_default().push(src.clone());
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut q: VecDeque<String> = starts.iter().cloned().collect();
    while let Some(id) = q.pop_front() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(list) = rev.get(&id) {
            for src in list {
                if !seen.contains(src) {
                    q.push_back(src.clone());
                }
            }
        }
    }
    seen
}

/// True if routing `src` to `dst` would introduce a cycle.
pub fn would_cycle(score: &Value, src: &str, dst: &str) -> bool {
    if src == dst || src == "backing" {
        return true;
    }
    // A cycle exists iff `src` is already reachable downstream from `dst` (including 0-gain sidechains).
    let mut seen = BTreeSet::new();
    let mut q = VecDeque::from([dst.to_owned()]);
    while let Some(id) = q.pop_front() {
        if id == src {
            return true;
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        for next in insert_sends(score, &id).into_keys() {
            if !seen.contains(&next) {
                q.push_back(next);
            }
        }
    }
    false
}

/// Resolves an insert's fixed `0..FX_SLOTS` effect slots from its active
/// `tracks[track].effects`, `bypassed`, and `fx` metadata. Legacy effects
/// without `FxMeta` are placed in the next free slot.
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

/// FL Studio's mixer track solo-by-muting (`owners` stay unmuted, plus
/// downstream targets including Master, plus upstream sources when
/// `include_upstream` is true). Prior mute states are saved in
/// `playlist.solo_inserts` and restored when unsoloing.
pub fn solo_insert_edits(
    score: &Value,
    old_restore: &BTreeMap<String, bool>,
    old_owners: &BTreeSet<String>,
    owners: &BTreeSet<String>,
    include_upstream: bool,
) -> Result<Vec<Value>> {
    ensure!(!owners.is_empty(), "Choose at least one insert to solo");
    let mut keys = BTreeSet::from(["backing".to_owned()]);
    if let Some(map) = score["tracks"].as_object() {
        keys.extend(map.keys().cloned());
    }
    keys.extend(owners.iter().cloned());
    let is_locked = |id: &str| score["tracks"][id]["locked"] == true;
    let is_muted = |id: &str| score["tracks"][id]["mute"] == true;
    let mut keep = reachable_downstream(score, owners);
    if include_upstream {
        keep.extend(reachable_upstream(score, owners));
    }
    // Check whether the exact requested solo is already active (every unlocked
    // non-kept insert is muted and every owner is unmuted).
    let already = !old_owners.is_empty()
        && *old_owners == *owners
        && owners.iter().all(|id| !is_muted(id))
        && keys
            .iter()
            .filter(|id| !keep.contains(*id) && !is_locked(id))
            .all(|id| is_muted(id));
    let mut edits = vec![];
    if already {
        for id in &keys {
            if is_locked(id) {
                continue;
            }
            if let Some(&was_muted) = old_restore.get(id) {
                if is_muted(id) != was_muted {
                    edits.push(json!({"path": ["tracks", id, "mute"], "value": was_muted}));
                }
            }
        }
        if !old_restore.is_empty() {
            edits.push(json!({"path": ["playlist", "solo_inserts"]}));
        }
        if !old_owners.is_empty() {
            edits.push(json!({"path": ["playlist", "solo_insert_owners"]}));
        }
        return Ok(edits);
    }
    let restore = if old_owners.is_empty() {
        keys.iter().map(|id| (id.clone(), is_muted(id))).collect()
    } else {
        old_restore.clone()
    };
    for id in &keys {
        if is_locked(id) && !owners.contains(id) {
            continue;
        }
        let want_muted = !keep.contains(id);
        if score["tracks"].get(id).is_none() && id != "backing" {
            edits.push(json!({"path": ["tracks", id], "value": {"mute": want_muted}}));
        } else if is_muted(id) != want_muted {
            edits.push(json!({"path": ["tracks", id, "mute"], "value": want_muted}));
        }
    }
    if restore != *old_restore {
        edits.push(json!({"path": ["playlist", "solo_inserts"], "value": restore}));
    }
    edits.push(json!({"path": ["playlist", "solo_insert_owners"], "value": owners}));
    Ok(edits)
}

/// Remaps every numeric insert key in `score` according to `map` (`None` drops
/// the insert and redirects its channels/clips to Master `"backing"`).
pub fn remap_inserts_edits(
    score: &Value,
    new_count: u16,
    map: &BTreeMap<u16, Option<u16>>,
) -> Result<Vec<Value>> {
    ensure!(
        (1..=INSERTS as u16).contains(&new_count),
        "Insert count must be between 1 and {INSERTS}"
    );
    let translate = |key: &str| -> String {
        let Ok(n) = key.parse::<u16>() else {
            return key.to_owned();
        };
        match map.get(&n) {
            Some(Some(to)) => to.to_string(),
            Some(None) => "backing".to_owned(),
            None => key.to_owned(),
        }
    };
    let mut edits = vec![];
    let mut new_tracks = serde_json::Map::new();
    let mut master_instruments: Vec<String> = score["tracks"]["backing"]["instruments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    if let Some(tracks) = score["tracks"].as_object() {
        for (k, row) in tracks {
            if k == "backing" {
                continue;
            }
            let Some(n) = k.parse::<u16>().ok() else {
                new_tracks.insert(k.clone(), row.clone());
                continue;
            };
            match map.get(&n) {
                Some(None) => {
                    for inst in row["instruments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        master_instruments.push(inst.to_owned());
                    }
                }
                _ => {
                    let dst = translate(k);
                    let mut moved = row.clone();
                    if let Some(sends) = moved.get_mut("sends").and_then(Value::as_object_mut) {
                        let mut updated = serde_json::Map::new();
                        for (sk, sv) in sends.iter() {
                            if let Ok(sn) = sk.parse::<u16>() {
                                if matches!(map.get(&sn), Some(None)) {
                                    continue;
                                }
                            }
                            let tk = translate(sk);
                            if tk != dst {
                                updated.insert(tk, sv.clone());
                            }
                        }
                        *sends = updated;
                    }
                    new_tracks.insert(dst, moved);
                }
            }
        }
    }
    let mut master = score["tracks"]
        .get("backing")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !master_instruments.is_empty() || master.get("instruments").is_some() {
        master["instruments"] = json!(master_instruments);
    }
    new_tracks.insert("backing".into(), master);
    edits.push(json!({"path": ["tracks"], "value": Value::Object(new_tracks)}));
    if let Some(samplers) = score["playlist"]["samplers"].as_object() {
        for (id, s) in samplers {
            if let Some(t) = s["track"].as_str() {
                let nt = translate(t);
                if nt != t {
                    edits.push(json!({"path": ["playlist", "samplers", id, "track"], "value": nt}));
                }
            }
        }
    }
    if let Some(clips) = score["clips"].as_object() {
        for (id, c) in clips {
            if let Some(t) = c["track"].as_str() {
                let nt = translate(t);
                if nt != t {
                    edits.push(json!({"path": ["clips", id, "track"], "value": nt}));
                }
            }
        }
    }
    if let Some(bypassed) = score["playlist"]["bypassed"].as_object() {
        let mut nb = serde_json::Map::new();
        for (fx, pair) in bypassed {
            if let Some(t) = pair[0].as_str() {
                if let Ok(n) = t.parse::<u16>() {
                    if matches!(map.get(&n), Some(None)) {
                        continue;
                    }
                }
                nb.insert(fx.clone(), json!([translate(t), pair[1]]));
            }
        }
        let mut e = json!({"path": ["playlist", "bypassed"]});
        if !nb.is_empty() {
            e["value"] = Value::Object(nb);
        }
        edits.push(e);
    }
    let mut dropped_fx = BTreeSet::new();
    if let Some(tracks) = score["tracks"].as_object() {
        for (k, row) in tracks {
            if let Ok(n) = k.parse::<u16>() {
                if matches!(map.get(&n), Some(None)) {
                    for id in row["effects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        dropped_fx.insert(id.to_owned());
                    }
                }
            }
        }
    }
    if let Some(bypassed) = score["playlist"]["bypassed"].as_object() {
        for (fx, pair) in bypassed {
            if let Some(Ok(n)) = pair[0].as_str().map(str::parse::<u16>) {
                if matches!(map.get(&n), Some(None)) {
                    dropped_fx.insert(fx.clone());
                }
            }
        }
    }
    if !dropped_fx.is_empty() {
        for id in &dropped_fx {
            edits.push(json!({"path": ["effects", id]}));
        }
        if let Some(fx_map) = score["playlist"]["fx"].as_object() {
            let mut nfx = fx_map.clone();
            for id in &dropped_fx {
                nfx.remove(id);
            }
            let mut e = json!({"path": ["playlist", "fx"]});
            if !nfx.is_empty() {
                e["value"] = Value::Object(nfx);
            }
            edits.push(e);
        }
    }
    let old_count = score["playlist"]["inserts"]
        .as_u64()
        .map_or(DEFAULT_INSERTS, |n| n as u16);
    if new_count != old_count {
        let mut e = json!({"path": ["playlist", "inserts"]});
        if new_count != DEFAULT_INSERTS {
            e["value"] = json!(new_count);
        }
        edits.push(e);
    }
    // Clear active solo mask when topology changes.
    if score["playlist"].get("solo_inserts").is_some() {
        edits.push(json!({"path": ["playlist", "solo_inserts"]}));
    }
    if score["playlist"].get("solo_insert_owners").is_some() {
        edits.push(json!({"path": ["playlist", "solo_insert_owners"]}));
    }
    Ok(edits)
}

/// Inserts `add` new empty mixer tracks at 1-based position `at` (shifting
/// `at..=count` up by `add`).
pub fn insert_mixer_tracks_edits(
    score: &Value,
    count: u16,
    at: u16,
    add: u16,
) -> Result<Vec<Value>> {
    ensure!(add > 0, "Add at least one track");
    let new_count = count.saturating_add(add);
    ensure!(
        new_count <= INSERTS as u16,
        "Maximum mixer track count is {INSERTS}"
    );
    let at = at.clamp(1, count + 1);
    let mut map = BTreeMap::new();
    for n in 1..=count {
        map.insert(n, Some(if n >= at { n + add } else { n }));
    }
    remap_inserts_edits(score, new_count, &map)
}

/// Deletes the specified 1-based mixer inserts, rerouting their channels and
/// clips to Master and shifting higher inserts down.
pub fn delete_mixer_tracks_edits(score: &Value, count: u16, indices: &[u16]) -> Result<Vec<Value>> {
    let drop_set: BTreeSet<u16> = indices
        .iter()
        .copied()
        .filter(|&n| (1..=count).contains(&n))
        .collect();
    if drop_set.is_empty() {
        return Ok(vec![]);
    }
    let mut map = BTreeMap::new();
    let mut next = 1u16;
    for n in 1..=count {
        if drop_set.contains(&n) {
            map.insert(n, None);
        } else {
            map.insert(n, Some(next));
            next += 1;
        }
    }
    remap_inserts_edits(score, (next - 1).max(1), &map)
}

/// Moves the selected 1-based inserts left (`delta = -1`) or right (`delta = 1`).
pub fn reorder_inserts_edits(
    score: &Value,
    count: u16,
    indices: &[u16],
    delta: i32,
) -> Result<Vec<Value>> {
    let sel: BTreeSet<u16> = indices
        .iter()
        .copied()
        .filter(|&n| (1..=count).contains(&n))
        .collect();
    if sel.is_empty() || delta == 0 {
        return Ok(vec![]);
    }
    let mut order: Vec<u16> = (1..=count).collect();
    if delta < 0 {
        for i in 1..order.len() {
            if sel.contains(&order[i]) && !sel.contains(&order[i - 1]) {
                order.swap(i - 1, i);
            }
        }
    } else {
        for i in (0..order.len() - 1).rev() {
            if sel.contains(&order[i]) && !sel.contains(&order[i + 1]) {
                order.swap(i, i + 1);
            }
        }
    }
    if order.iter().enumerate().all(|(i, &n)| n == i as u16 + 1) {
        return Ok(vec![]);
    }
    let mut map = BTreeMap::new();
    for (i, &old_n) in order.iter().enumerate() {
        map.insert(old_n, Some(i as u16 + 1));
    }
    remap_inserts_edits(score, count, &map)
}

/// FL Studio's "Trim unused tracks": shrinks trailing unused mixer inserts
/// (down to at least the highest used insert, or 1).
pub fn trim_unused_inserts_edits(score: &Value, count: u16) -> Result<Vec<Value>> {
    let used = |n: u16| -> bool {
        let k = n.to_string();
        if let Some(t) = score["tracks"].get(&k) {
            if t.as_object().is_some_and(|m| !m.is_empty()) {
                return true;
            }
        }
        score["playlist"]["samplers"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(_, s)| s["track"] == k)
            || score["clips"]
                .as_object()
                .into_iter()
                .flatten()
                .any(|(_, c)| c["track"] == k)
            || score["playlist"]["bypassed"]
                .as_object()
                .into_iter()
                .flatten()
                .any(|(_, pair)| pair[0] == k)
            || score["tracks"]
                .as_object()
                .into_iter()
                .flatten()
                .any(|(_, t)| t["sends"].get(&k).is_some())
    };
    let mut highest = 1u16;
    for n in 1..=count {
        if used(n) {
            highest = n;
        }
    }
    if highest >= count {
        return Ok(vec![]);
    }
    let mut e = json!({"path": ["playlist", "inserts"]});
    if highest != DEFAULT_INSERTS {
        e["value"] = json!(highest);
    }
    Ok(vec![e])
}

/// Moves a Playlist track `from` to `to` (1..=500), shifting intervening tracks
/// and remapping `placements`, `clips[].lane`, and `playlist.tracks`.
pub fn remap_playlist_tracks_edits(score: &Value, map: &BTreeMap<u16, u16>) -> Result<Vec<Value>> {
    for (&a, &b) in map {
        ensure!(
            (1..=TRACKS).contains(&a) && (1..=TRACKS).contains(&b),
            "Choose a Playlist track from 1 to {TRACKS}"
        );
    }
    let mut edits = vec![];
    if let Some(tracks) = score["playlist"]["tracks"].as_object() {
        let mut next = serde_json::Map::new();
        for (k, v) in tracks {
            let Some(n) = track_number(k) else {
                continue;
            };
            let to = map.get(&n).copied().unwrap_or(n);
            next.insert(to.to_string(), v.clone());
        }
        edits.push(json!({"path": ["playlist", "tracks"], "value": Value::Object(next)}));
    }
    if let Some(placements) = score["playlist"]["placements"].as_object() {
        for (id, p) in placements {
            if let Some(n) = p["track"].as_u64().map(|x| x as u16) {
                if let Some(&to) = map.get(&n) {
                    if to != n {
                        edits.push(
                            json!({"path": ["playlist", "placements", id, "track"], "value": to}),
                        );
                    }
                }
            }
        }
    }
    if let Some(clips) = score["clips"].as_object() {
        for (id, c) in clips {
            let n = c["lane"].as_u64().unwrap_or(1) as u16;
            if let Some(&to) = map.get(&n) {
                if to != n {
                    let mut e = json!({"path": ["clips", id, "lane"]});
                    if to != 1 {
                        e["value"] = json!(to);
                    }
                    edits.push(e);
                }
            }
        }
    }
    Ok(edits)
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
        let chan = default_channel_volume();
        assert!((chan - 0.551).abs() < 0.002, "{chan}");
        let chan_db = 20.0 * chan.log10();
        assert!((chan_db - (-5.18)).abs() < 0.05, "{chan_db}");
        for v in [0.0, 0.25, 0.5, DEFAULT_CHANNEL_VOLUME_NORM, 1.0, 1.25] {
            let round = fl_volume_norm(fl_volume_gain(v));
            assert!((round - v).abs() < 1e-12, "{v} -> {round}");
        }
    }

    #[test]
    fn circular_pan_law_is_minus_3db_on_channel_and_unity_on_mixer_center() {
        let [l, r] = PanLaw::Circular.channel(0.0);
        assert!((l - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
        assert!((r - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
        assert_eq!(PanLaw::Circular.balance(0.0), [1.0, 1.0]);
        assert_eq!(PanLaw::Circular.balance(-1.0), [1.0, 0.0]);
        assert_eq!(PanLaw::Circular.balance(1.0), [0.0, 1.0]);
        assert_eq!(PanLaw::Triangular.channel(0.0), [1.0, 1.0]);
    }

    #[test]
    fn stereo_separation_matches_fl_direction() {
        assert_eq!(stereo_sep_gains(0.0), (1.0, 1.0));
        // Positive = merged (mono: side = 0).
        assert_eq!(stereo_sep_gains(1.0), (1.0, 0.0));
        // Negative = separated (side-only: mid = 0).
        assert_eq!(stereo_sep_gains(-1.0), (0.0, 1.0));
    }

    #[test]
    fn topo_order_puts_destinations_first_and_rejects_cycles() {
        let s = json!({
            "tracks": {
                "1": {"sends": {"2": 0.5, "backing": 1.0}},
                "2": {"sends": {"backing": 1.0}},
                "backing": {}
            }
        });
        let order = insert_topo_order(&s).unwrap();
        let pos = |k: &str| order.iter().position(|x| x == k).unwrap();
        assert_eq!(pos("backing"), 0);
        assert!(pos("2") < pos("1"));
        assert!(would_cycle(&s, "2", "1"));
        assert!(!would_cycle(&s, "1", "2"));
        let cyc = json!({"tracks": {"1": {"sends": {"2": 1.0}}, "2": {"sends": {"1": 1.0}}}});
        assert!(insert_topo_order(&cyc).is_err());
    }
}
