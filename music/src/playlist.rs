//! FL Studio's song model. Channels in the Channel rack, instruments or
//! Samplers, play the notes of patterns. A pattern clip places a pattern on
//! a free Playlist track at a tick, and every clip of a pattern shares its
//! notes, until Make unique gives one clip its own copy. Each channel plays
//! through one mixer insert or straight into Master. Audio clips are score
//! clips, shown on a Playlist track and routed by their insert. Resolve
//! into transient rows at the common graph and Session boundary.
use crate::{arrange::object, time::Clock, Meter};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub use crate::mixer::*;

pub const PPQ: u64 = 960;
pub const STEP: u64 = PPQ / 4;
pub const BAR: u64 = 4 * PPQ;
/// FL Studio's Playlist has 500 tracks.
pub const TRACKS: u16 = 500;
/// FL Studio 2026's mixer supports up to 500 inserts besides Master.
pub const INSERTS: u32 = 500;
/// FL Studio 2026's default visible insert count in a new project.
pub const DEFAULT_INSERTS: u16 = 16;
/// Fixed FX slot count per mixer insert (10 shown at once, scrollable to 25).
pub const FX_SLOTS: usize = 25;
/// Maximum explicit pattern length in 16th-note steps (32 bars of 4/4).
pub const MAX_PATTERN_STEPS: u64 = 512;
/// FL Studio's default MIDI note release velocity (`64` in `0..=127`).
pub const DEFAULT_RELEASE: u8 = 64;
/// A Sampler plays its sample at the original pitch on C5, MIDI 60.
pub const ROOT: u8 = 60;
const LIMIT: usize = 262_144;
const PREFIX: &str = "@pattern/";
const EARLIER: &str =
    "This song comes from an earlier Playlist. Open it in an earlier build or start a new one.";

fn default_inserts() -> u16 {
    DEFAULT_INSERTS
}
fn is_default_inserts(n: &u16) -> bool {
    *n == DEFAULT_INSERTS
}
fn is_default_pan_law(law: &PanLaw) -> bool {
    *law == PanLaw::Circular
}
fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}
fn one_f64() -> f64 {
    1.0
}
fn is_one_f64(v: &f64) -> bool {
    *v == 1.0
}
fn is_zero_i16(v: &i16) -> bool {
    *v == 0
}
fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}
fn default_pitch_range() -> u8 {
    2
}
fn is_default_pitch_range(v: &u8) -> bool {
    *v == 2
}
fn default_release() -> u8 {
    DEFAULT_RELEASE
}
fn is_default_release(v: &u8) -> bool {
    *v == DEFAULT_RELEASE
}
fn deserialize_some<'de, T, D>(d: D) -> std::result::Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(d).map(Some)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Playlist {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub panels: BTreeMap<String, Panel>,
    /// The Channel rack, keyed by instrument or Sampler ID.
    pub channels: BTreeMap<String, Channel>,
    pub samplers: BTreeMap<String, Sampler>,
    pub patterns: BTreeMap<String, Pattern>,
    /// Pattern clips.
    pub placements: BTreeMap<String, Placement>,
    /// Playlist tracks "1" to "500" that have a name or are muted. These
    /// are lanes for clips, apart from the mixer's score `tracks`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub tracks: BTreeMap<String, Track>,
    /// Ticks, so a marker stays on its bar when the tempo changes.
    pub markers: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bypassed: BTreeMap<String, (String, usize)>,
    /// Persistent mixer insert count (`1..=500`, default `16`).
    #[serde(
        default = "default_inserts",
        skip_serializing_if = "is_default_inserts"
    )]
    pub inserts: u16,
    /// Project panning law (Circular default in FL Studio 2026).
    #[serde(default, skip_serializing_if = "is_default_pan_law")]
    pub pan_law: PanLaw,
    /// Main swing amount (`0.0..=1.0`, delays odd 16th-note steps).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub swing: f64,
    /// Fixed slot index (`0..FX_SLOTS`) and wet/dry mix per effect ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fx: BTreeMap<String, FxMeta>,
    /// Saved mute mask for FL Studio's solo-by-muting on the Channel rack.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub solo_channels: BTreeMap<String, bool>,
    /// Saved mute mask for FL Studio's solo-by-muting on Playlist tracks.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub solo_tracks: BTreeMap<String, bool>,
    /// Saved mute mask for FL Studio's solo-by-muting on Mixer inserts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub solo_inserts: BTreeMap<String, bool>,
    /// Active solo owner insert keys for FL Studio's Mixer solo-by-muting.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub solo_insert_owners: BTreeSet<String>,
    /// Custom Channel rack filter groups, kept sorted case-insensitively.
    /// `"All"` and `"Unsorted"` are built-in views and never stored here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filter_groups: Vec<String>,
}

impl Default for Playlist {
    fn default() -> Self {
        Self {
            panels: BTreeMap::new(),
            channels: BTreeMap::new(),
            samplers: BTreeMap::new(),
            patterns: BTreeMap::new(),
            placements: BTreeMap::new(),
            tracks: BTreeMap::new(),
            markers: BTreeMap::new(),
            bypassed: BTreeMap::new(),
            inserts: DEFAULT_INSERTS,
            pan_law: PanLaw::Circular,
            swing: 0.0,
            fx: BTreeMap::new(),
            solo_channels: BTreeMap::new(),
            solo_tracks: BTreeMap::new(),
            solo_inserts: BTreeMap::new(),
            solo_insert_owners: BTreeSet::new(),
            filter_groups: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    pub name: String,
    pub pins: BTreeSet<String>,
}

/// A channel's rack knobs and green light. They act after the instrument
/// or Sampler and before its insert.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    pub name: String,
    /// Rack order. Channels in the same position go by ID.
    pub position: u64,
    /// Linear gain from 0 to `MAX_VOLUME`.
    pub volume: f64,
    /// From -1, hard left, to 1, hard right.
    pub pan: f64,
    pub mute: bool,
    /// Any soloed channel silences the channels that are not.
    #[serde(default)]
    pub solo: bool,
    /// Shift+click mute lock: immune to solo-by-muting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Optional `#RRGGBB` channel button color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Cut group triggered by this channel (`1..=255`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_self: Option<u8>,
    /// Cut group that stops this channel (`1..=255`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_by: Option<u8>,
    /// Multiplier for the project's main swing (`0.0..=1.0`, default `1.0`).
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub swing_mix: f64,
    /// Optional Channel rack filter group (`None` = Unsorted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Channel {
    /// A new channel at FL Studio's default 78% volume (`100/128`, -5.2 dB),
    /// centered, unmuted.
    pub fn new(name: &str, position: u64) -> Self {
        Self {
            name: name.into(),
            position,
            volume: default_channel_volume(),
            pan: 0.,
            mute: false,
            solo: false,
            locked: false,
            color: None,
            cut_self: None,
            cut_by: None,
            swing_mix: 1.0,
            group: None,
        }
    }
}

/// FL's Sampler in Resample mode: each note plays the take from `start`
/// (or reversed from `start + length - 1`), repitched from C5.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sampler {
    /// The insert it plays through. `backing` is Master.
    pub track: String,
    /// The loaded sample. Like the Sampler in FL's empty project, a
    /// Sampler without one is silent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take: Option<String>,
    /// The take's length in source frames.
    #[serde(default, skip_serializing_if = "zero")]
    pub frames: u64,
    /// Native sample rate of the take in Hz. Absent means the song's rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32>,
    /// Trim start offset in source frames.
    #[serde(default, skip_serializing_if = "zero")]
    pub start: u64,
    /// Optional trimmed length in source frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
    /// Channel pitch offset in cents (`-4800..=4800`).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub pitch_cents: i32,
    /// Pitch knob range in semitones (`1..=48`, default `2`).
    #[serde(
        default = "default_pitch_range",
        skip_serializing_if = "is_default_pitch_range"
    )]
    pub pitch_range: u8,
    /// Play the sample backwards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    /// Normalize playback using `normalize_gain`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub normalize: bool,
    /// Precomputed linear peak-normalization gain (`1.0 / peak`).
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub normalize_gain: f64,
    /// Swap left and right stereo channels.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub swap_stereo: bool,
    /// Reverse polarity (invert phase).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invert_phase: bool,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::empty("backing")
    }
}

impl Sampler {
    pub fn empty(track: impl Into<String>) -> Self {
        Self {
            track: track.into(),
            take: None,
            frames: 0,
            rate: None,
            start: 0,
            length: None,
            pitch_cents: 0,
            pitch_range: 2,
            reverse: false,
            normalize: false,
            normalize_gain: 1.0,
            swap_stereo: false,
            invert_phase: false,
        }
    }

    /// Native sample rate of the loaded take, falling back to `song_rate`.
    pub fn sample_rate(&self, song_rate: u32) -> u32 {
        self.rate.filter(|&r| r > 0).unwrap_or(song_rate)
    }

    /// Active `(start, length)` frame window inside the loaded take.
    pub fn region(&self) -> (u64, u64) {
        let len = self
            .length
            .unwrap_or_else(|| self.frames.saturating_sub(self.start));
        (self.start, len.min(self.frames.saturating_sub(self.start)))
    }
}

fn zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pattern {
    pub name: String,
    /// Notes for any channels, at ticks from the pattern's start.
    pub events: BTreeMap<String, Note>,
    /// Optional `#RRGGBB` pattern color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Explicit pattern length in 16th-note steps (`1..=MAX_PATTERN_STEPS`),
    /// or `None` for FL Studio's automatic length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_steps: Option<u64>,
}

impl Pattern {
    /// FL's pattern length: explicit step count when set, otherwise to the end
    /// of the last bar holding a note, at least one bar. `bar` counts ticks.
    pub fn length(&self, bar: u64) -> u64 {
        if let Some(steps) = self.length_steps {
            return steps.saturating_mul(STEP);
        }
        let end = self
            .events
            .values()
            .map(|n| n.tick.saturating_add(n.duration))
            .max()
            .unwrap_or(0);
        end.div_ceil(bar).max(1).saturating_mul(bar)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// The channel that plays it.
    pub channel: String,
    pub tick: u64,
    pub duration: u64,
    pub pitch: u8,
    pub velocity: u8,
    /// Stereo balance in percent (`-100..=100`). Center is implicit.
    #[serde(default, skip_serializing_if = "center")]
    pub pan: i8,
    /// Muted individual note (FL Studio Mute tool / Alt+M).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    /// Fine pitch offset in cents (`-1200..=1200`).
    #[serde(default, skip_serializing_if = "is_zero_i16")]
    pub fine_pitch: i16,
    /// MIDI release velocity (`0..=127`, default `64`).
    #[serde(
        default = "default_release",
        skip_serializing_if = "is_default_release"
    )]
    pub release: u8,
    /// FL Studio note color group (`0..=15`, displayed as `1..=16`, MIDI channel).
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub color: u8,
}

impl Default for Note {
    fn default() -> Self {
        Self {
            channel: String::new(),
            tick: 0,
            duration: STEP,
            pitch: ROOT,
            velocity: 100,
            pan: 0,
            mute: false,
            fine_pitch: 0,
            release: DEFAULT_RELEASE,
            color: 0,
        }
    }
}

fn center(pan: &i8) -> bool {
    *pan == 0
}

/// A pattern clip: the pattern at a tick on a Playlist track, optionally
/// trimmed via `offset` and `length`, muted, or grouped.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub pattern: String,
    pub tick: u64,
    /// Playlist track 1 to `TRACKS`.
    pub track: u16,
    /// Trim start offset into the pattern in ticks.
    #[serde(default, skip_serializing_if = "zero")]
    pub offset: u64,
    /// Explicit visible/audible length in ticks, or `None` for the rest of the pattern.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
    /// Muted clip (FL Studio Mute tool / Alt+M).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    /// Optional clip group identifier (`Shift+G` / `Alt+G`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            tick: 0,
            track: 1,
            offset: 0,
            length: None,
            mute: false,
            group: None,
        }
    }
}

impl Placement {
    /// Visible and audible clip length in ticks under `bar`.
    pub fn span_ticks(&self, p: &Pattern, bar: u64) -> u64 {
        self.length
            .unwrap_or_else(|| p.length(bar).saturating_sub(self.offset).max(1))
    }
}

/// A Playlist track. An absent one is "Track n" and plays.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Track {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Silences every clip on the track, pattern and audio.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    /// Shift+click mute lock: immune to solo-by-muting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Optional `#RRGGBB` track header color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// FL Studio's "Lock to content": pattern ID automatically painted on this track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_to_content: Option<String>,
}

/// One row of the Channel rack.
#[derive(Clone, Debug, PartialEq)]
pub struct RackChannel {
    pub id: String,
    pub channel: Channel,
    /// The insert it plays through. `backing` is Master.
    pub insert: String,
    pub sampler: bool,
}

/// What a new channel plays.
#[derive(Clone, Debug, PartialEq)]
pub enum NewChannel {
    /// An instrument declaration that plays notes, such as a starter voice.
    Instrument(Value),
    /// A Sampler, empty or with a take `frames` long at native `rate` Hz
    /// (`None` means the song's sample rate).
    Sampler {
        take: Option<String>,
        frames: u64,
        rate: Option<u32>,
    },
}

/// Rack knob, light and metadata changes. Absent fields stay as they are.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ChannelChange {
    pub name: Option<String>,
    pub volume: Option<f64>,
    pub pan: Option<f64>,
    pub mute: Option<bool>,
    pub solo: Option<bool>,
    pub locked: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub color: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub cut_self: Option<Option<u8>>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub cut_by: Option<Option<u8>>,
    pub swing_mix: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub group: Option<Option<String>>,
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

/// Whether an instrument declaration plays notes, and so is a channel.
pub fn plays_notes(spec: &Value) -> bool {
    matches!(spec["op"].as_str(), Some("native" | "stock" | "processor"))
}

/// The playback speed of a Sampler note, 2^((pitch − 60)/12): one octave
/// up doubles it. Exact powers of two times correctly rounded semitone
/// ratios, so every platform compiles the same graph.
pub fn speed(pitch: u8) -> f64 {
    const RATIOS: [f64; 12] = [
        1.0,
        1.059_463_094_359_295_3,
        1.122_462_048_309_373,
        1.189_207_115_002_721,
        1.259_921_049_894_873_2,
        1.334_839_854_170_034_4,
        std::f64::consts::SQRT_2,
        1.498_307_076_876_681_5,
        1.587_401_051_968_199_6,
        1.681_792_830_507_429,
        1.781_797_436_280_678_5,
        1.887_748_625_363_387,
    ];
    let steps = i32::from(pitch) - i32::from(ROOT);
    let octave = steps.div_euclid(12);
    let scale = if octave >= 0 {
        (1u64 << octave) as f64
    } else {
        1. / (1u64 << -octave) as f64
    };
    RATIOS[steps.rem_euclid(12) as usize] * scale
}

/// Playback speed for `pitch` plus `cents` (channel pitch + note fine pitch).
/// Returns the exact [`speed`] value when `cents == 0`.
pub fn speed_cents(pitch: u8, cents: i32) -> f64 {
    if cents == 0 {
        return speed(pitch);
    }
    let total = (i32::from(pitch) - i32::from(ROOT)) * 100 + cents;
    let semis = total.div_euclid(100);
    let rem = total.rem_euclid(100);
    let base = if (0..=127).contains(&(semis + i32::from(ROOT))) {
        speed((semis + i32::from(ROOT)) as u8)
    } else {
        2.0_f64.powf(f64::from(semis) / 12.0)
    };
    if rem == 0 {
        base
    } else {
        base * 2.0_f64.powf(f64::from(rem) / 1200.0)
    }
}

/// Applies FL Studio's main swing (`0.0..=1.0`) scaled by a channel's
/// `swing_mix` (`0.0..=1.0`) to a tick: odd 16th-note steps delay by up to
/// 2/3 of a step (50% = exact 2:1 triplet shuffle).
pub fn channel_swing_tick(tick: u64, swing: f64, swing_mix: f64) -> u64 {
    if swing <= 0.0 || swing_mix <= 0.0 {
        return tick;
    }
    if tick % (2 * STEP) == STEP {
        let delay = (swing.clamp(0.0, 1.0) * swing_mix.clamp(0.0, 1.0) * STEP as f64 * (2.0 / 3.0))
            .round() as u64;
        tick.saturating_add(delay)
    } else {
        tick
    }
}

/// Output frames of a take `frames` long played at `speed`.
pub fn sampler_frames(frames: u64, speed: f64) -> u64 {
    (frames as f64 / speed.abs()).ceil() as u64
}

/// Song-rate output frames of a take `frames` source frames long at
/// `source_rate` Hz played at `speed` in a `song_rate` Hz project.
pub fn sampler_frames_at(frames: u64, speed: f64, source_rate: u32, song_rate: u32) -> u64 {
    if source_rate == 0 || source_rate == song_rate {
        return sampler_frames(frames, speed);
    }
    ((frames as f64) * (song_rate as f64) / (source_rate as f64 * speed.abs()))
        .ceil()
        .max(1.) as u64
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

/// Whether `name` is a valid custom Channel rack filter group name.
/// Rejects blank names, leading/trailing whitespace, control characters,
/// and FL Studio's built-in `"All"` and `"Unsorted"` views (case-insensitive).
pub fn valid_filter_group_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed == name
        && name.len() <= 96
        && !name.chars().any(char::is_control)
        && !name.eq_ignore_ascii_case("all")
        && !name.eq_ignore_ascii_case("unsorted")
}

/// Sorts custom Channel rack filter groups alphabetically (case-insensitive),
/// matching FL Studio's Channel rack filter dropdown order.
pub fn sort_filter_groups(groups: &mut [String]) {
    groups.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then(a.cmp(b))
    });
}

/// The number of a Playlist track key, "1" to "500" written plainly.
pub fn track_number(key: &str) -> Option<u16> {
    key.parse::<u16>()
        .ok()
        .filter(|n| (1..=TRACKS).contains(n) && n.to_string() == key)
}

/// The score track of an insert: "master" or `backing` for Master, or an
/// insert number from 1 to `INSERTS`.
pub fn insert_key(insert: &str) -> Result<String> {
    if matches!(insert, "master" | "backing") {
        return Ok("backing".into());
    }
    let n = insert
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=INSERTS).contains(n) && n.to_string() == insert)
        .with_context(|| format!("Choose Master or an insert from 1 to {INSERTS}"))?;
    Ok(n.to_string())
}

/// The first insert number from 1 to `INSERTS` with no mixer track yet.
pub fn next_insert(score: &Value) -> Option<String> {
    (1..=INSERTS)
        .map(|n| n.to_string())
        .find(|n| score["tracks"].get(n).is_none())
}

/// Every older layout: display lanes, patterns tied to an instrument or to
/// one track with a fixed length, copies on their own track, per-copy
/// variations, drum pads, and rendered tracks with their recipes.
fn earlier(raw: &Value) -> bool {
    let rows = |kind: &str| raw[kind].as_object().into_iter().flat_map(|m| m.values());
    ["lanes", "renders", "recipes"]
        .iter()
        .any(|k| raw.get(*k).is_some())
        || rows("patterns").any(|p| {
            [
                "track",
                "instrument",
                "length",
                "variation_of",
                "local_events",
            ]
            .iter()
            .any(|k| p.get(*k).is_some())
                || p["events"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .any(|(_, n)| n.get("channel").is_none())
        })
        || rows("placements").any(|p| p.get("lane").is_some() || !p["track"].is_u64())
        || rows("samplers").any(|s| s.get("pads").is_some())
}

fn path(segments: &[&str]) -> Value {
    json!(segments)
}

impl Playlist {
    pub fn read(score: &Value) -> Result<Self> {
        let raw = score.get("playlist").context("Score has no playlist")?;
        ensure!(!earlier(raw), EARLIER);
        serde_json::from_value(raw.clone()).context("Invalid playlist")
    }

    pub fn edit(&self) -> Value {
        json!({"path":["playlist"],"value":self})
    }

    /// The insert a channel plays through. `backing` is Master.
    pub fn insert_of(&self, score: &Value, channel: &str) -> Option<String> {
        if let Some(s) = self.samplers.get(channel) {
            return Some(s.track.clone());
        }
        score["tracks"]
            .as_object()
            .into_iter()
            .flatten()
            .find(|(_, t)| {
                t["instruments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|i| i == channel)
            })
            .map(|(id, _)| id.clone())
    }

    /// The Channel rack in order, each channel with its insert.
    pub fn rack(&self, score: &Value) -> Vec<RackChannel> {
        let mut rows: Vec<RackChannel> = self
            .channels
            .iter()
            .map(|(id, channel)| RackChannel {
                id: id.clone(),
                channel: channel.clone(),
                insert: self.insert_of(score, id).unwrap_or_default(),
                sampler: self.samplers.contains_key(id),
            })
            .collect();
        rows.sort_by(|a, b| (a.channel.position, &a.id).cmp(&(b.channel.position, &b.id)));
        rows
    }

    /// A pattern's automatic length in ticks under a meter.
    pub fn pattern_length(&self, pattern: &str, meter: Meter) -> Result<u64> {
        Ok(self
            .patterns
            .get(pattern)
            .context("Unknown pattern")?
            .length(meter.bar()))
    }

    /// Whether the Channel rack can show a channel's notes in a pattern as
    /// steps: each on a 16th, one step long and alone on its step. If not,
    /// FL shows a small piano roll instead.
    pub fn steps(&self, pattern: &str, channel: &str) -> bool {
        let Some(p) = self.patterns.get(pattern) else {
            return true;
        };
        let mut taken = BTreeSet::new();
        p.events
            .values()
            .filter(|n| n.channel == channel)
            .all(|n| n.tick % STEP == 0 && n.duration == STEP && taken.insert(n.tick))
    }

    /// The first free "Pattern N".
    pub fn next_pattern_name(&self) -> String {
        let names: BTreeSet<&str> = self.patterns.values().map(|p| p.name.as_str()).collect();
        (1..)
            .map(|n| format!("Pattern {n}"))
            .find(|name| !names.contains(name.as_str()))
            .unwrap()
    }

    /// The name of a copy of a pattern, as FL's Clone and Make unique
    /// name it: "Name #2", then "#3".
    pub fn clone_name(&self, name: &str) -> String {
        let names: BTreeSet<&str> = self.patterns.values().map(|p| p.name.as_str()).collect();
        let base = match name.rsplit_once(" #") {
            Some((base, n)) if !base.is_empty() && n.parse::<u32>().is_ok_and(|n| n > 1) => base,
            _ => name,
        };
        (2..)
            .map(|n| format!("{base} #{n}"))
            .find(|name| !names.contains(name.as_str()))
            .unwrap()
    }

    /// "Track n" unless it has a name.
    pub fn track_name(&self, n: u16) -> String {
        self.tracks
            .get(&n.to_string())
            .and_then(|t| t.name.clone())
            .unwrap_or_else(|| format!("Track {n}"))
    }

    pub fn muted(&self, n: u64) -> bool {
        self.tracks.get(&n.to_string()).is_some_and(|t| t.mute)
    }

    fn fresh(&self, id: &str) -> Result<()> {
        ensure!(
            valid_id(id)
                && !generated(id)
                && !self.patterns.contains_key(id)
                && !self.placements.contains_key(id),
            "Choose a new ID"
        );
        Ok(())
    }

    fn placement(&self, id: &str) -> Result<&Placement> {
        self.placements.get(id).context("Unknown pattern clip")
    }

    fn pattern(&self, id: &str) -> Result<&Pattern> {
        self.patterns.get(id).context("Unknown pattern")
    }

    /// FL's new pattern, "Pattern N" unless named.
    pub fn new_pattern_edits(&self, id: &str, name: Option<&str>) -> Result<Vec<Value>> {
        self.fresh(id)?;
        let name = name.map_or_else(|| self.next_pattern_name(), str::to_owned);
        ensure!(!name.trim().is_empty(), "A pattern needs a name");
        let p = Pattern {
            name,
            events: BTreeMap::new(),
            ..Default::default()
        };
        Ok(vec![json!({"path":["playlist","patterns",id],"value":p})])
    }

    pub fn rename_pattern_edits(&self, pattern: &str, name: &str) -> Result<Vec<Value>> {
        let p = self.pattern(pattern)?;
        ensure!(!name.trim().is_empty(), "A pattern needs a name");
        Ok(if p.name == name {
            vec![]
        } else {
            vec![json!({"path":["playlist","patterns",pattern,"name"],"value":name})]
        })
    }

    /// FL's Clone: a new pattern with the same notes, not placed anywhere.
    pub fn clone_pattern_edits(&self, pattern: &str, id: &str) -> Result<Vec<Value>> {
        self.fresh(id)?;
        let mut copy = self.pattern(pattern)?.clone();
        copy.name = self.clone_name(&copy.name);
        Ok(vec![
            json!({"path":["playlist","patterns",id],"value":copy}),
        ])
    }

    /// Delete a pattern with every clip of it, as FL Studio does.
    pub fn delete_edits(&self, pattern: &str) -> Result<Vec<Value>> {
        self.pattern(pattern)?;
        let mut edits: Vec<Value> = self
            .placements
            .iter()
            .filter(|(_, place)| place.pattern == pattern)
            .map(|(id, _)| json!({"path":["playlist","placements",id]}))
            .collect();
        for (tk, tr) in &self.tracks {
            if tr.lock_to_content.as_deref() == Some(pattern) {
                edits.push(json!({"path":["playlist","tracks",tk,"lock_to_content"]}));
            }
        }
        edits.push(json!({"path":["playlist","patterns",pattern]}));
        Ok(edits)
    }

    /// Add, change and remove notes of a pattern as one edit. Every clip of
    /// the pattern plays them.
    pub fn note_edits(
        &self,
        pattern: &str,
        set: &BTreeMap<String, Note>,
        remove: &[String],
    ) -> Result<Vec<Value>> {
        let p = self.pattern(pattern)?;
        let mut edits = vec![];
        for (event, note) in set {
            ensure!(
                valid_id(event) && !remove.contains(event),
                "Invalid note ID {event}"
            );
            ensure!(
                self.channels.contains_key(&note.channel),
                "Unknown channel {}",
                note.channel
            );
            if p.events.get(event) != Some(note) {
                edits.push(
                    json!({"path":["playlist","patterns",pattern,"events",event],"value":note}),
                );
            }
        }
        for event in remove.iter().collect::<BTreeSet<_>>() {
            ensure!(p.events.contains_key(event), "Missing note {event}");
            edits.push(json!({"path":["playlist","patterns",pattern,"events",event]}));
        }
        Ok(edits)
    }

    /// Place a pattern clip on a Playlist track.
    pub fn place_edits(
        &self,
        id: &str,
        pattern: &str,
        track: u16,
        tick: u64,
    ) -> Result<Vec<Value>> {
        self.fresh(id)?;
        self.pattern(pattern)?;
        ensure!(
            (1..=TRACKS).contains(&track),
            "Choose a Playlist track from 1 to {TRACKS}"
        );
        let place = Placement {
            pattern: pattern.into(),
            tick,
            track,
            ..Default::default()
        };
        Ok(vec![
            json!({"path":["playlist","placements",id],"value":place}),
        ])
    }

    /// Move a pattern clip in time, to another Playlist track, or both.
    pub fn move_edits(
        &self,
        placement: &str,
        tick: Option<u64>,
        track: Option<u16>,
    ) -> Result<Vec<Value>> {
        let place = self.placement(placement)?;
        let mut moved = place.clone();
        moved.tick = tick.unwrap_or(place.tick);
        moved.track = track.unwrap_or(place.track);
        ensure!(
            (1..=TRACKS).contains(&moved.track),
            "Choose a Playlist track from 1 to {TRACKS}"
        );
        Ok(if moved == *place {
            vec![]
        } else {
            vec![json!({"path":["playlist","placements",placement],"value":moved})]
        })
    }

    pub fn delete_clip_edits(&self, placement: &str) -> Result<Vec<Value>> {
        self.placement(placement)?;
        Ok(vec![json!({"path":["playlist","placements",placement]})])
    }

    /// FL's Make unique: the clip gets a copy of its pattern of its own.
    pub fn make_unique_edits(&self, placement: &str, id: &str) -> Result<Vec<Value>> {
        let place = self.placement(placement)?;
        let mut edits = self.clone_pattern_edits(&place.pattern, id)?;
        edits.push(json!({"path":["playlist","placements",placement,"pattern"],"value":id}));
        Ok(edits)
    }

    /// Append a channel to the rack, playing straight into Master.
    pub fn add_channel_edits(
        &self,
        score: &Value,
        id: &str,
        name: &str,
        source: NewChannel,
    ) -> Result<Vec<Value>> {
        self.add_channel_edits_at(score, id, name, source, None)
    }

    /// Add a channel to the rack at `at` (0-based rack index, or appended at
    /// the end when `None`), playing straight into Master.
    pub fn add_channel_edits_at(
        &self,
        score: &Value,
        id: &str,
        name: &str,
        source: NewChannel,
        at: Option<usize>,
    ) -> Result<Vec<Value>> {
        self.add_channel_edits_at_group(score, id, name, source, at, None)
    }

    /// Add a channel to the rack at `at` (0-based rack index, or appended at
    /// the end when `None`) and optionally inside an existing filter `group`.
    pub fn add_channel_edits_at_group(
        &self,
        score: &Value,
        id: &str,
        name: &str,
        source: NewChannel,
        at: Option<usize>,
        group: Option<&str>,
    ) -> Result<Vec<Value>> {
        ensure!(
            valid_id(id)
                && !self.channels.contains_key(id)
                && !self.samplers.contains_key(id)
                && score["instruments"].get(id).is_none()
                && !self.panels.contains_key(id),
            "Choose a new channel ID"
        );
        ensure!(!name.trim().is_empty(), "A channel needs a name");
        let resolved_group = match group.map(str::trim) {
            None | Some("") => None,
            Some(g) if g.eq_ignore_ascii_case("unsorted") => None,
            Some(g) => Some(
                self.filter_groups
                    .iter()
                    .find(|existing| existing.eq_ignore_ascii_case(g))
                    .cloned()
                    .with_context(|| format!("Unknown filter group {g}"))?,
            ),
        };
        let mut edits = match source {
            NewChannel::Instrument(spec) => {
                ensure!(plays_notes(&spec), "Choose an instrument that plays notes");
                let mut edits = vec![json!({"path":["instruments",id],"value":spec})];
                edits.extend(self.join_insert(score, id, "backing")?);
                edits
            }
            NewChannel::Sampler { take, frames, rate } => {
                ensure!(
                    take.is_some() == (frames > 0),
                    "A Sampler with a sample needs its length"
                );
                ensure!(
                    rate.is_none_or(|r| take.is_some() && (1..=384_000).contains(&r)),
                    "A Sampler rate must be between 1 and 384000 Hz"
                );
                let sampler = Sampler {
                    track: "backing".into(),
                    take,
                    frames,
                    rate,
                    ..Default::default()
                };
                vec![json!({"path":["playlist","samplers",id],"value":sampler})]
            }
        };
        let position = if let Some(idx) = at {
            let mut ordered: Vec<(&String, &Channel)> = self.channels.iter().collect();
            ordered
                .sort_by(|(a_id, a), (b_id, b)| a.position.cmp(&b.position).then(a_id.cmp(b_id)));
            let insert_at = idx.min(ordered.len());
            for (i, (cid, c)) in ordered.iter().enumerate() {
                let want = if i < insert_at {
                    i as u64
                } else {
                    (i + 1) as u64
                };
                if c.position != want {
                    edits.push(json!({"path":["playlist","channels",cid,"position"],"value":want}));
                }
            }
            insert_at as u64
        } else {
            self.channels
                .values()
                .map(|c| c.position + 1)
                .max()
                .unwrap_or(0)
        };
        let mut channel = Channel::new(name, position);
        channel.group = resolved_group;
        edits.push(json!({"path":["playlist","channels",id],"value":channel}));
        Ok(edits)
    }

    /// Creates a new empty Channel rack filter group, kept sorted alphabetically.
    pub fn add_filter_group_edits(&self, name: &str) -> Result<Vec<Value>> {
        let name = name.trim();
        ensure!(
            valid_filter_group_name(name),
            "Choose a filter group name other than All or Unsorted"
        );
        ensure!(
            !self
                .filter_groups
                .iter()
                .any(|g| g.eq_ignore_ascii_case(name)),
            "Filter group {name} already exists"
        );
        let mut groups = self.filter_groups.clone();
        groups.push(name.to_owned());
        sort_filter_groups(&mut groups);
        Ok(vec![
            json!({"path":["playlist","filter_groups"],"value":groups}),
        ])
    }

    /// Renames a custom Channel rack filter group, re-sorting the list and
    /// updating every channel belonging to it in one undoable edit.
    pub fn rename_filter_group_edits(&self, from: &str, to: &str) -> Result<Vec<Value>> {
        let from_name = self
            .filter_groups
            .iter()
            .find(|g| g.eq_ignore_ascii_case(from.trim()))
            .cloned()
            .context("Unknown filter group")?;
        let to = to.trim();
        ensure!(
            valid_filter_group_name(to),
            "Choose a filter group name other than All or Unsorted"
        );
        ensure!(
            from_name.eq_ignore_ascii_case(to)
                || !self
                    .filter_groups
                    .iter()
                    .any(|g| g.eq_ignore_ascii_case(to)),
            "Filter group {to} already exists"
        );
        if from_name == to {
            return Ok(vec![]);
        }
        let mut groups: Vec<String> = self
            .filter_groups
            .iter()
            .map(|g| {
                if g == &from_name {
                    to.to_owned()
                } else {
                    g.clone()
                }
            })
            .collect();
        sort_filter_groups(&mut groups);
        let mut edits = vec![json!({"path":["playlist","filter_groups"],"value":groups})];
        for (id, c) in &self.channels {
            if c.group.as_deref() == Some(from_name.as_str()) {
                edits.push(json!({"path":["playlist","channels",id,"group"],"value":to}));
            }
        }
        Ok(edits)
    }

    /// Deletes a custom Channel rack filter group without deleting its channels,
    /// returning every member channel to Unsorted (`None`) in one undoable edit.
    pub fn delete_filter_group_edits(&self, name: &str) -> Result<Vec<Value>> {
        let target = self
            .filter_groups
            .iter()
            .find(|g| g.eq_ignore_ascii_case(name.trim()))
            .cloned()
            .context("Unknown filter group")?;
        let groups: Vec<String> = self
            .filter_groups
            .iter()
            .filter(|g| *g != &target)
            .cloned()
            .collect();
        let mut edits = vec![];
        let mut fg = json!({"path":["playlist","filter_groups"]});
        if !groups.is_empty() {
            fg["value"] = json!(groups);
        }
        edits.push(fg);
        for (id, c) in &self.channels {
            if c.group.as_deref() == Some(target.as_str()) {
                edits.push(json!({"path":["playlist","channels",id,"group"]}));
            }
        }
        Ok(edits)
    }

    /// Assigns `channels` to a filter group (creating it if missing) or moves
    /// them back to Unsorted when `group` is `None`, empty, or `"Unsorted"`,
    /// matching FL Studio's `Group selected` (`Alt+G`).
    pub fn group_channels_edits(
        &self,
        channels: &[String],
        group: Option<&str>,
    ) -> Result<Vec<Value>> {
        ensure!(!channels.is_empty(), "Choose at least one channel");
        let unique: BTreeSet<&str> = channels.iter().map(String::as_str).collect();
        for id in &unique {
            ensure!(self.channels.contains_key(*id), "Unknown channel {id}");
        }
        let target: Option<String> = match group.map(str::trim) {
            None | Some("") => None,
            Some(g) if g.eq_ignore_ascii_case("unsorted") => None,
            Some(g) => {
                ensure!(
                    valid_filter_group_name(g),
                    "Choose a filter group name other than All"
                );
                Some(
                    self.filter_groups
                        .iter()
                        .find(|existing| existing.eq_ignore_ascii_case(g))
                        .cloned()
                        .unwrap_or_else(|| g.to_owned()),
                )
            }
        };
        let mut edits = vec![];
        if let Some(ref g) = target {
            if !self.filter_groups.iter().any(|x| x == g) {
                let mut groups = self.filter_groups.clone();
                groups.push(g.clone());
                sort_filter_groups(&mut groups);
                edits.push(json!({"path":["playlist","filter_groups"],"value":groups}));
            }
        }
        for id in unique {
            let c = &self.channels[id];
            if c.group != target {
                let mut e = json!({"path":["playlist","channels",id,"group"]});
                if let Some(ref g) = target {
                    e["value"] = json!(g);
                }
                edits.push(e);
            }
        }
        Ok(edits)
    }

    /// Change a channel's name, volume, pan, mute or solo.
    pub fn channel_edits(&self, channel: &str, change: &ChannelChange) -> Result<Vec<Value>> {
        let c = self.channels.get(channel).context("Unknown channel")?;
        let mut edits = vec![];
        let mut set = |field: &str, old: Value, new: Value| {
            if old != new {
                edits.push(json!({"path":["playlist","channels",channel,field],"value":new}));
            }
        };
        if let Some(name) = &change.name {
            ensure!(!name.trim().is_empty(), "A channel needs a name");
            set("name", json!(c.name), json!(name));
        }
        if let Some(volume) = change.volume {
            ensure!(
                volume.is_finite() && (0.0..=MAX_VOLUME).contains(&volume),
                "Choose a volume from 0 to {MAX_VOLUME}"
            );
            set("volume", json!(c.volume), json!(volume));
        }
        if let Some(pan) = change.pan {
            ensure!(
                pan.is_finite() && pan.abs() <= 1.,
                "Choose a pan from -1 to 1"
            );
            set("pan", json!(c.pan), json!(pan));
        }
        if let Some(mute) = change.mute {
            set("mute", json!(c.mute), json!(mute));
        }
        if let Some(solo) = change.solo {
            set("solo", json!(c.solo), json!(solo));
        }
        if let Some(locked) = change.locked {
            if c.locked != locked {
                let mut e = json!({"path":["playlist","channels",channel,"locked"]});
                if locked {
                    e["value"] = json!(true);
                }
                edits.push(e);
            }
        }
        if let Some(color) = &change.color {
            if let Some(hex) = color {
                ensure!(valid_color(hex), "Color must be #RRGGBB");
            }
            if c.color != *color {
                let mut e = json!({"path":["playlist","channels",channel,"color"]});
                if let Some(hex) = color {
                    e["value"] = json!(hex);
                }
                edits.push(e);
            }
        }
        for (field, old, next) in [
            ("cut_self", c.cut_self, change.cut_self),
            ("cut_by", c.cut_by, change.cut_by),
        ] {
            if let Some(val) = next {
                if let Some(g) = val {
                    ensure!(g >= 1, "Cut group must be between 1 and 255");
                }
                if old != val {
                    let mut e = json!({"path":["playlist","channels",channel,field]});
                    if let Some(g) = val {
                        e["value"] = json!(g);
                    }
                    edits.push(e);
                }
            }
        }
        if let Some(swing_mix) = change.swing_mix {
            ensure!(
                swing_mix.is_finite() && (0.0..=1.0).contains(&swing_mix),
                "Choose a swing mix from 0 to 1"
            );
            if c.swing_mix != swing_mix {
                let mut e = json!({"path":["playlist","channels",channel,"swing_mix"]});
                if swing_mix != 1.0 {
                    e["value"] = json!(swing_mix);
                }
                edits.push(e);
            }
        }
        if let Some(group) = &change.group {
            let target = match group.as_deref().map(str::trim) {
                None | Some("") => None,
                Some(g) if g.eq_ignore_ascii_case("unsorted") => None,
                Some(g) => Some(
                    self.filter_groups
                        .iter()
                        .find(|existing| existing.eq_ignore_ascii_case(g))
                        .cloned()
                        .with_context(|| format!("Unknown filter group {g}"))?,
                ),
            };
            if c.group != target {
                let mut e = json!({"path":["playlist","channels",channel,"group"]});
                if let Some(ref g) = target {
                    e["value"] = json!(g);
                }
                edits.push(e);
            }
        }
        Ok(edits)
    }

    /// The edits that add an instrument to an insert's sources, creating
    /// the insert if it has no mixer track yet.
    fn join_insert(&self, score: &Value, id: &str, track: &str) -> Result<Vec<Value>> {
        let row = &score["tracks"][track];
        if !row.is_object() {
            return Ok(vec![
                json!({"path":path(&["tracks", track]),"value":{"instruments":[id]}}),
            ]);
        }
        let mut list: Vec<Value> = row["instruments"].as_array().cloned().unwrap_or_default();
        list.push(json!(id));
        Ok(vec![
            json!({"path":path(&["tracks", track, "instruments"]),"value":list}),
        ])
    }

    /// Send a channel to Master or an insert, as the rack's target insert
    /// does. `insert` is "master" or an insert number. A missing insert is
    /// created.
    pub fn route_edits(&self, score: &Value, channel: &str, insert: &str) -> Result<Vec<Value>> {
        ensure!(self.channels.contains_key(channel), "Unknown channel");
        let to = insert_key(insert)?;
        let from = self.insert_of(score, channel).context("Unrouted channel")?;
        if from == to {
            return Ok(vec![]);
        }
        if self.samplers.contains_key(channel) {
            let mut edits = vec![];
            if !score["tracks"][&to].is_object() {
                edits.push(json!({"path":["tracks",to],"value":{}}));
            }
            edits.push(json!({"path":["playlist","samplers",channel,"track"],"value":to}));
            return Ok(edits);
        }
        let rest: Vec<&Value> = score["tracks"][&from]["instruments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| *i != channel)
            .collect();
        let mut edits = vec![json!({"path":["tracks",from,"instruments"],"value":rest})];
        edits.extend(self.join_insert(score, channel, &to)?);
        Ok(edits)
    }

    /// Delete a channel, its notes in every pattern and its instrument or
    /// Sampler, as FL's Delete does. Its takes stay in the song.
    pub fn delete_channel_edits(&self, score: &Value, channel: &str) -> Result<Vec<Value>> {
        ensure!(self.channels.contains_key(channel), "Unknown channel");
        let mut edits = vec![];
        for (id, p) in &self.patterns {
            for (event, n) in &p.events {
                if n.channel == channel {
                    edits.push(json!({"path":["playlist","patterns",id,"events",event]}));
                }
            }
        }
        if self.solo_channels.contains_key(channel) {
            edits.push(json!({"path":["playlist","solo_channels",channel]}));
        }
        edits.push(json!({"path":["playlist","channels",channel]}));
        if self.samplers.contains_key(channel) {
            edits.push(json!({"path":["playlist","samplers",channel]}));
            return Ok(edits);
        }
        if let Some(from) = self.insert_of(score, channel) {
            let rest: Vec<&Value> = score["tracks"][&from]["instruments"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|i| *i != channel)
                .collect();
            edits.push(json!({"path":["tracks",from,"instruments"],"value":rest}));
        }
        if self.panels.contains_key(channel) {
            edits.push(json!({"path":["playlist","panels",channel]}));
        }
        edits.push(json!({"path":["instruments",channel]}));
        Ok(edits)
    }

    /// Load a take into a Sampler. Add the take itself in the same edit.
    pub fn sample_edits(
        &self,
        channel: &str,
        take: &str,
        frames: u64,
        rate: Option<u32>,
    ) -> Result<Vec<Value>> {
        let s = self.samplers.get(channel).context("Choose a Sampler")?;
        ensure!(frames > 0 && !take.is_empty(), "A sample needs a length");
        ensure!(
            rate.is_none_or(|r| (1..=384_000).contains(&r)),
            "A sample rate must be between 1 and 384000 Hz"
        );
        let mut edits = vec![];
        if s.take.as_deref() != Some(take) {
            edits.push(json!({"path":["playlist","samplers",channel,"take"],"value":take}));
        }
        if s.frames != frames {
            edits.push(json!({"path":["playlist","samplers",channel,"frames"],"value":frames}));
        }
        if s.rate != rate {
            if let Some(r) = rate {
                edits.push(json!({"path":["playlist","samplers",channel,"rate"],"value":r}));
            } else {
                edits.push(json!({"path":["playlist","samplers",channel,"rate"]}));
            }
        }
        if s.start != 0 {
            edits.push(json!({"path":["playlist","samplers",channel,"start"]}));
        }
        if s.length.is_some() {
            edits.push(json!({"path":["playlist","samplers",channel,"length"]}));
        }
        if s.normalize_gain != 1.0 {
            edits.push(json!({"path":["playlist","samplers",channel,"normalize_gain"]}));
        }
        Ok(edits)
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

    /// The first free `"Name #N"` among Channel rack channels.
    pub fn clone_channel_name(&self, name: &str) -> String {
        let names: BTreeSet<&str> = self.channels.values().map(|c| c.name.as_str()).collect();
        let base = match name.rsplit_once(" #") {
            Some((base, n)) if !base.is_empty() && n.parse::<u32>().is_ok_and(|n| n > 1) => base,
            _ => name,
        };
        (2..)
            .map(|n| format!("{base} #{n}"))
            .find(|name| !names.contains(name.as_str()))
            .unwrap()
    }

    /// FL Studio's channel solo-by-muting (`Ctrl+click` / right-click mute light).
    /// Saves the prior mute mask only when entering solo; restores it when
    /// re-soloing the only enabled channel(s). Skips `locked` channels.
    pub fn solo_channel_edits(&self, targets: &BTreeSet<String>) -> Result<Vec<Value>> {
        ensure!(!targets.is_empty(), "Choose at least one channel to solo");
        for id in targets {
            ensure!(self.channels.contains_key(id), "Unknown channel {id}");
        }
        let already = targets.iter().all(|id| !self.channels[id].mute)
            && self
                .channels
                .iter()
                .filter(|(id, c)| !targets.contains(*id) && !c.locked)
                .all(|(_, c)| c.mute);
        let mut edits = vec![];
        if already {
            for (id, c) in &self.channels {
                if c.locked {
                    continue;
                }
                let want_muted = self.solo_channels.get(id).copied().unwrap_or(false);
                if c.mute != want_muted {
                    edits
                        .push(json!({"path":["playlist","channels",id,"mute"],"value":want_muted}));
                }
                if c.solo {
                    edits.push(json!({"path":["playlist","channels",id,"solo"],"value":false}));
                }
            }
            if !self.solo_channels.is_empty() {
                edits.push(json!({"path":["playlist","solo_channels"]}));
            }
            return Ok(edits);
        }
        let restore = if self.solo_channels.is_empty() {
            self.channels
                .iter()
                .map(|(id, c)| (id.clone(), c.mute))
                .collect()
        } else {
            self.solo_channels.clone()
        };
        for (id, c) in &self.channels {
            if c.locked && !targets.contains(id) {
                continue;
            }
            let want_muted = !targets.contains(id);
            if c.mute != want_muted {
                edits.push(json!({"path":["playlist","channels",id,"mute"],"value":want_muted}));
            }
            if c.solo {
                edits.push(json!({"path":["playlist","channels",id,"solo"],"value":false}));
            }
        }
        if restore != self.solo_channels {
            edits.push(json!({"path":["playlist","solo_channels"],"value":restore}));
        }
        Ok(edits)
    }

    /// FL Studio's Playlist track solo-by-muting. Scoped to
    /// `1..=max(existing_or_referenced_track, target)` so 500 empty rows are not written.
    pub fn solo_track_edits(&self, score: &Value, target: u16) -> Result<Vec<Value>> {
        ensure!(
            (1..=TRACKS).contains(&target),
            "Choose a Playlist track from 1 to {TRACKS}"
        );
        let mut highest = target;
        for k in self.tracks.keys().chain(self.solo_tracks.keys()) {
            if let Some(n) = track_number(k) {
                highest = highest.max(n);
            }
        }
        for p in self.placements.values() {
            highest = highest.max(p.track);
        }
        if let Some(clips) = score["clips"].as_object() {
            for c in clips.values() {
                if let Some(n) = c["lane"].as_u64() {
                    highest = highest.max((n as u16).min(TRACKS));
                }
            }
        }
        let is_locked = |n: u16| self.tracks.get(&n.to_string()).is_some_and(|t| t.locked);
        let is_muted = |n: u16| self.tracks.get(&n.to_string()).is_some_and(|t| t.mute);
        let already = !is_muted(target)
            && (1..=highest)
                .filter(|&n| n != target && !is_locked(n))
                .all(is_muted);
        let mut edits = vec![];
        if already {
            for n in 1..=highest {
                if is_locked(n) {
                    continue;
                }
                let k = n.to_string();
                let want = self.solo_tracks.get(&k).copied().unwrap_or(false);
                if is_muted(n) != want {
                    if let Some(t) = self.tracks.get(&k) {
                        let mut next = t.clone();
                        next.mute = want;
                        let mut e = json!({"path":["playlist","tracks",k]});
                        if next != Track::default() {
                            e["value"] = json!(next);
                        }
                        edits.push(e);
                    } else if want {
                        edits.push(json!({"path":["playlist","tracks",k],"value":{"mute":true}}));
                    }
                }
            }
            if !self.solo_tracks.is_empty() {
                edits.push(json!({"path":["playlist","solo_tracks"]}));
            }
            return Ok(edits);
        }
        let restore = if self.solo_tracks.is_empty() {
            (1..=highest)
                .map(|n| (n.to_string(), is_muted(n)))
                .collect()
        } else {
            self.solo_tracks.clone()
        };
        for n in 1..=highest {
            if is_locked(n) && n != target {
                continue;
            }
            let k = n.to_string();
            let want = n != target;
            if is_muted(n) != want {
                if let Some(t) = self.tracks.get(&k) {
                    let mut next = t.clone();
                    next.mute = want;
                    let mut e = json!({"path":["playlist","tracks",k]});
                    if next != Track::default() {
                        e["value"] = json!(next);
                    }
                    edits.push(e);
                } else if want {
                    edits.push(json!({"path":["playlist","tracks",k],"value":{"mute":true}}));
                }
            }
        }
        if restore != self.solo_tracks {
            edits.push(json!({"path":["playlist","solo_tracks"],"value":restore}));
        }
        Ok(edits)
    }

    /// Reassigns `position = 0, 1, ...` to match `ordered_ids` (must list every channel once).
    pub fn reorder_channels_edits(&self, ordered_ids: &[String]) -> Result<Vec<Value>> {
        let seen: BTreeSet<&str> = ordered_ids.iter().map(String::as_str).collect();
        ensure!(
            ordered_ids.len() == self.channels.len()
                && seen.len() == self.channels.len()
                && ordered_ids.iter().all(|id| self.channels.contains_key(id)),
            "Channel order must list every channel once"
        );
        let mut edits = vec![];
        for (pos, id) in ordered_ids.iter().enumerate() {
            let pos = pos as u64;
            if self.channels[id].position != pos {
                edits.push(json!({"path":["playlist","channels",id,"position"],"value":pos}));
            }
        }
        Ok(edits)
    }

    /// FL Studio's Clone channel (`Alt+C`): duplicates a Sampler or instrument
    /// channel right after the original, keeping its settings and insert (not its notes).
    pub fn clone_channel_edits(
        &self,
        score: &Value,
        channel: &str,
        new_id: &str,
    ) -> Result<Vec<Value>> {
        let orig = self.channels.get(channel).context("Unknown channel")?;
        ensure!(
            valid_id(new_id)
                && !self.channels.contains_key(new_id)
                && !self.samplers.contains_key(new_id)
                && score["instruments"].get(new_id).is_none()
                && !self.panels.contains_key(new_id),
            "Choose a new channel ID"
        );
        let mut edits = vec![];
        if let Some(sampler) = self.samplers.get(channel) {
            edits.push(json!({"path":["playlist","samplers",new_id],"value":sampler}));
        } else {
            let spec = score["instruments"]
                .get(channel)
                .context("Missing instrument declaration")?
                .clone();
            let insert = self
                .insert_of(score, channel)
                .unwrap_or_else(|| "backing".into());
            edits.push(json!({"path":["instruments",new_id],"value":spec}));
            edits.extend(self.join_insert(score, new_id, &insert)?);
            if let Some(panel) = self.panels.get(channel) {
                edits.push(json!({"path":["playlist","panels",new_id],"value":panel}));
            }
        }
        let rack = self.rack(score);
        let mut copy = orig.clone();
        copy.name = self.clone_channel_name(&orig.name);
        let mut pos = 0u64;
        for row in rack {
            if row.channel.position != pos {
                edits.push(json!({"path":["playlist","channels",row.id,"position"],"value":pos}));
            }
            pos += 1;
            if row.id == channel {
                copy.position = pos;
                pos += 1;
            }
        }
        edits.push(json!({"path":["playlist","channels",new_id],"value":copy}));
        Ok(edits)
    }

    /// Places a new effect `id` with declaration `spec` into an exact fixed slot
    /// (`0..FX_SLOTS`) or the first free slot when `slot` is `None`.
    pub fn place_effect_edits(
        &self,
        score: &Value,
        track: &str,
        id: &str,
        spec: Value,
        slot: Option<usize>,
    ) -> Result<(usize, Vec<Value>)> {
        ensure!(
            valid_id(id) && score["effects"].get(id).is_none() && !self.fx.contains_key(id),
            "Choose a new effect ID"
        );
        let mut slots = resolve_slots(score, &self.bypassed, &self.fx, track);
        let chosen = match slot {
            Some(s) => {
                ensure!(s < FX_SLOTS, "Choose an FX slot from 1 to {FX_SLOTS}");
                ensure!(slots[s].is_none(), "FX slot {} is already occupied", s + 1);
                s
            }
            None => slots
                .iter()
                .position(Option::is_none)
                .context("All FX slots on this insert are full")?,
        };
        let mut edits = vec![];
        if !score["tracks"][track].is_object() {
            edits.push(json!({"path":["tracks",track],"value":{}}));
        }
        edits.push(json!({"path":["effects",id],"value":spec}));
        slots[chosen] = Some((id.to_owned(), true, 1.0));
        edits.extend(commit_slots_edits(track, &slots, &self.bypassed, &self.fx));
        Ok((chosen, edits))
    }

    /// Replaces the effect in fixed `slot` (`0..FX_SLOTS`) in one undoable gesture.
    pub fn replace_effect_edits(
        &self,
        score: &Value,
        track: &str,
        slot: usize,
        new_id: &str,
        spec: Value,
    ) -> Result<Vec<Value>> {
        ensure!(slot < FX_SLOTS, "Choose an FX slot from 1 to {FX_SLOTS}");
        ensure!(
            valid_id(new_id) && score["effects"].get(new_id).is_none(),
            "Choose a new effect ID"
        );
        let mut slots = resolve_slots(score, &self.bypassed, &self.fx, track);
        let old = slots[slot].take();
        let (on, mix) = old.as_ref().map_or((true, 1.0), |(_, on, mix)| (*on, *mix));
        let mut edits = vec![];
        if !score["tracks"][track].is_object() {
            edits.push(json!({"path":["tracks",track],"value":{}}));
        }
        edits.push(json!({"path":["effects",new_id],"value":spec}));
        slots[slot] = Some((new_id.to_owned(), on, mix));
        let mut old_fx = self.fx.clone();
        if let Some((old_id, _, _)) = old {
            old_fx.remove(&old_id);
            edits.push(json!({"path":["effects",old_id]}));
        }
        edits.extend(commit_slots_edits(track, &slots, &self.bypassed, &old_fx));
        // Ensure removed effect metadata is deleted when old_fx changed even if commit skipped it.
        if old_fx != self.fx && !edits.iter().any(|e| e["path"] == json!(["playlist", "fx"])) {
            let mut e = json!({"path":["playlist","fx"]});
            if !old_fx.is_empty() {
                e["value"] = json!(old_fx);
            }
            edits.push(e);
        }
        Ok(edits)
    }

    /// Moves or swaps the effect in fixed slot `from` to fixed slot `to` (`0..FX_SLOTS`).
    pub fn move_effect_slot_edits(
        &self,
        score: &Value,
        track: &str,
        from: usize,
        to: usize,
    ) -> Result<Vec<Value>> {
        ensure!(
            from < FX_SLOTS && to < FX_SLOTS,
            "Choose an FX slot from 1 to {FX_SLOTS}"
        );
        if from == to {
            return Ok(vec![]);
        }
        let mut slots = resolve_slots(score, &self.bypassed, &self.fx, track);
        ensure!(slots[from].is_some(), "FX slot {} is empty", from + 1);
        slots.swap(from, to);
        Ok(commit_slots_edits(track, &slots, &self.bypassed, &self.fx))
    }

    /// Removes the effect in fixed `slot` (`0..FX_SLOTS`) from `track` and `score["effects"]`.
    pub fn remove_effect_slot_edits(
        &self,
        score: &Value,
        track: &str,
        slot: usize,
    ) -> Result<Vec<Value>> {
        ensure!(slot < FX_SLOTS, "Choose an FX slot from 1 to {FX_SLOTS}");
        let mut slots = resolve_slots(score, &self.bypassed, &self.fx, track);
        let (old_id, _, _) = slots[slot]
            .take()
            .with_context(|| format!("FX slot {} is empty", slot + 1))?;
        let mut edits = commit_slots_edits(track, &slots, &self.bypassed, &self.fx);
        // Strip old_id from playlist.fx if commit_slots_edits kept it (when it was active).
        let mut cleaned = self.fx.clone();
        for (idx, entry) in slots.iter().enumerate() {
            if let Some((id, _, mix)) = entry {
                cleaned.insert(
                    id.clone(),
                    FxMeta {
                        slot: idx as u8,
                        mix: *mix,
                    },
                );
            }
        }
        cleaned.remove(&old_id);
        if cleaned != self.fx {
            edits.retain(|e| e["path"] != json!(["playlist", "fx"]));
            let mut e = json!({"path":["playlist","fx"]});
            if !cleaned.is_empty() {
                e["value"] = json!(cleaned);
            }
            edits.push(e);
        }
        edits.push(json!({"path":["effects",old_id]}));
        Ok(edits)
    }

    /// Toggles bypass on the effect in fixed `slot` (`0..FX_SLOTS`).
    pub fn toggle_effect_slot_edits(
        &self,
        score: &Value,
        track: &str,
        slot: usize,
        enabled: Option<bool>,
    ) -> Result<Vec<Value>> {
        ensure!(slot < FX_SLOTS, "Choose an FX slot from 1 to {FX_SLOTS}");
        let mut slots = resolve_slots(score, &self.bypassed, &self.fx, track);
        let entry = slots[slot]
            .as_mut()
            .with_context(|| format!("FX slot {} is empty", slot + 1))?;
        let want = enabled.unwrap_or(!entry.1);
        if entry.1 == want {
            return Ok(vec![]);
        }
        entry.1 = want;
        let mut edits = commit_slots_edits(track, &slots, &self.bypassed, &self.fx);
        // Toggling bypass never moves a slot or changes wet/dry mix; omit
        // newly-synthesized `playlist.fx` metadata unless two bypassed effects
        // on this track would otherwise share a packed slot index.
        let mut parked_at = std::collections::BTreeSet::new();
        let mut ambiguous = false;
        let mut playing = 0usize;
        for entry in slots.iter().flatten() {
            if entry.1 {
                playing += 1;
            } else if !parked_at.insert(playing) {
                ambiguous = true;
            }
        }
        if !ambiguous {
            edits.retain(|e| e["path"] != json!(["playlist", "fx"]));
        }
        Ok(edits)
    }

    /// Trims a pattern clip's `tick`, `offset`, and optional `length`.
    pub fn trim_clip_edits(
        &self,
        placement: &str,
        tick: u64,
        offset: u64,
        length: Option<u64>,
    ) -> Result<Vec<Value>> {
        let place = self.placement(placement)?;
        ensure!(length.is_none_or(|l| l > 0), "Clip length must be positive");
        let mut next = place.clone();
        next.tick = tick;
        next.offset = offset;
        next.length = length;
        Ok(if next == *place {
            vec![]
        } else {
            vec![json!({"path":["playlist","placements",placement],"value":next})]
        })
    }

    /// Slices a pattern clip at absolute tick `at_tick`, creating `right_id`.
    pub fn slice_clip_edits(
        &self,
        placement: &str,
        bar: u64,
        at_tick: u64,
        right_id: &str,
    ) -> Result<Vec<Value>> {
        self.fresh(right_id)?;
        let place = self.placement(placement)?;
        let p = self.pattern(&place.pattern)?;
        let span = place.span_ticks(p, bar);
        ensure!(
            at_tick > place.tick && at_tick < place.tick.saturating_add(span),
            "Slice point must lie inside the clip"
        );
        let left_len = at_tick - place.tick;
        let right_len = span - left_len;
        let mut left = place.clone();
        left.length = Some(left_len);
        let right = Placement {
            pattern: place.pattern.clone(),
            tick: at_tick,
            track: place.track,
            offset: place.offset.saturating_add(left_len),
            length: place.length.map(|_| right_len),
            mute: place.mute,
            group: place.group.clone(),
        };
        Ok(vec![
            json!({"path":["playlist","placements",placement],"value":left}),
            json!({"path":["playlist","placements",right_id],"value":right}),
        ])
    }

    /// Mutes or unmutes a single pattern clip.
    pub fn mute_clip_edits(&self, placement: &str, mute: bool) -> Result<Vec<Value>> {
        let place = self.placement(placement)?;
        if place.mute == mute {
            return Ok(vec![]);
        }
        let mut e = json!({"path":["playlist","placements",placement,"mute"]});
        if mute {
            e["value"] = json!(true);
        }
        Ok(vec![e])
    }

    /// Slips a pattern clip's internal `offset` by `delta_ticks` while keeping
    /// its Playlist position and length fixed.
    pub fn slip_clip_edits(
        &self,
        placement: &str,
        bar: u64,
        delta_ticks: i64,
    ) -> Result<Vec<Value>> {
        let place = self.placement(placement)?;
        let p = self.pattern(&place.pattern)?;
        let span = place.span_ticks(p, bar);
        let next_offset = if delta_ticks >= 0 {
            place.offset.saturating_add(delta_ticks as u64)
        } else {
            place.offset.saturating_sub(delta_ticks.unsigned_abs())
        };
        let mut next = place.clone();
        next.offset = next_offset;
        if next.length.is_none() && next_offset != place.offset {
            next.length = Some(span);
        }
        Ok(if next == *place {
            vec![]
        } else {
            vec![json!({"path":["playlist","placements",placement],"value":next})]
        })
    }

    /// FL Studio's "Split by channel": splits `pattern` into one pattern per
    /// active channel, stacks any existing placements onto consecutive tracks,
    /// and removes the original pattern.
    pub fn split_pattern_edits(
        &self,
        score: &Value,
        pattern: &str,
        mut next_id: impl FnMut(&str) -> String,
    ) -> Result<(Vec<String>, Vec<Value>)> {
        let p = self.pattern(pattern)?;
        let used: BTreeSet<&str> = p.events.values().map(|n| n.channel.as_str()).collect();
        let ordered: Vec<String> = self
            .rack(score)
            .into_iter()
            .filter(|r| used.contains(r.id.as_str()))
            .map(|r| r.id)
            .collect();
        ensure!(
            ordered.len() >= 2,
            "Need notes from at least two channels to split by channel"
        );
        let mut taken_names: BTreeSet<String> = self
            .patterns
            .iter()
            .filter(|(id, _)| id.as_str() != pattern)
            .map(|(_, pat)| pat.name.clone())
            .collect();
        let mut created = vec![];
        let mut edits = vec![];
        for ch_id in &ordered {
            let pid = next_id("pat");
            let base = &self.channels[ch_id].name;
            let name = if !taken_names.contains(base) {
                base.clone()
            } else {
                (2..)
                    .map(|n| format!("{base} #{n}"))
                    .find(|n| !taken_names.contains(n))
                    .unwrap()
            };
            taken_names.insert(name.clone());
            let events: BTreeMap<String, Note> = p
                .events
                .iter()
                .filter(|(_, n)| &n.channel == ch_id)
                .map(|(k, n)| (k.clone(), n.clone()))
                .collect();
            let np = Pattern {
                name,
                events,
                color: self.channels[ch_id]
                    .color
                    .clone()
                    .or_else(|| p.color.clone()),
                length_steps: p.length_steps,
            };
            edits.push(json!({"path":["playlist","patterns",pid],"value":np}));
            created.push(pid);
        }
        let old_places: Vec<(String, Placement)> = self
            .placements
            .iter()
            .filter(|(_, pl)| pl.pattern == pattern)
            .map(|(k, pl)| (k.clone(), pl.clone()))
            .collect();
        for (old_id, pl) in old_places {
            edits.push(json!({"path":["playlist","placements",old_id]}));
            for (idx, pid) in created.iter().enumerate() {
                let nid = next_id("clip");
                let mut copy = pl.clone();
                copy.pattern = pid.clone();
                copy.track = (usize::from(pl.track) + idx).min(usize::from(TRACKS)) as u16;
                edits.push(json!({"path":["playlist","placements",nid],"value":copy}));
            }
        }
        for (tk, tr) in &self.tracks {
            if tr.lock_to_content.as_deref() == Some(pattern) {
                edits.push(json!({"path":["playlist","tracks",tk,"lock_to_content"]}));
            }
        }
        edits.push(json!({"path":["playlist","patterns",pattern]}));
        Ok((created, edits))
    }

    /// FL Studio's "Merge pattern clips" (`Ctrl+G`): merges the specified
    /// pattern clips into one new pattern and placement spanning their union.
    pub fn merge_patterns_edits(
        &self,
        placements: &[String],
        bar: u64,
        new_pattern_id: &str,
        new_placement_id: &str,
    ) -> Result<Vec<Value>> {
        ensure!(!placements.is_empty(), "Select pattern clips to merge");
        ensure!(new_pattern_id != new_placement_id, "Choose distinct IDs");
        self.fresh(new_pattern_id)?;
        self.fresh(new_placement_id)?;
        let mut items: Vec<(&String, &Placement, &Pattern)> = placements
            .iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|id| {
                let pl = self.placement(id)?;
                let p = self.pattern(&pl.pattern)?;
                Ok((id, pl, p))
            })
            .collect::<Result<Vec<_>>>()?;
        items.sort_by_key(|(id, pl, _)| (pl.tick, pl.track, (*id).as_str()));
        let min_tick = items.iter().map(|(_, pl, _)| pl.tick).min().unwrap();
        let min_track = items.iter().map(|(_, pl, _)| pl.track).min().unwrap();
        let max_end = items
            .iter()
            .map(|(_, pl, p)| pl.tick.saturating_add(pl.span_ticks(p, bar)))
            .max()
            .unwrap();
        let total = max_end.saturating_sub(min_tick).max(1);
        let mut events = BTreeMap::new();
        let mut counter = 0usize;
        for (_, pl, p) in &items {
            if pl.mute {
                continue;
            }
            let span = pl.span_ticks(p, bar);
            let win_end = pl.offset.saturating_add(span);
            let shift = pl.tick - min_tick;
            for n in p.events.values() {
                if n.tick < pl.offset || n.tick >= win_end {
                    continue;
                }
                let mut copy = n.clone();
                copy.tick = shift.saturating_add(n.tick - pl.offset);
                copy.duration = n.duration.min(win_end - n.tick);
                events.insert(format!("n{counter}"), copy);
                counter += 1;
            }
        }
        let first_pat = items[0].2;
        let name = self.clone_name(&first_pat.name);
        let np = Pattern {
            name,
            events,
            color: first_pat.color.clone(),
            length_steps: None,
        };
        let auto_len = np.length(bar);
        let place = Placement {
            pattern: new_pattern_id.into(),
            tick: min_tick,
            track: min_track,
            offset: 0,
            length: (total != auto_len).then_some(total),
            mute: false,
            group: None,
        };
        let mut edits: Vec<Value> = items
            .iter()
            .map(|(id, _, _)| json!({"path":["playlist","placements",id]}))
            .collect();
        edits.push(json!({"path":["playlist","patterns",new_pattern_id],"value":np}));
        edits.push(json!({"path":["playlist","placements",new_placement_id],"value":place}));
        Ok(edits)
    }

    pub(crate) fn validate(&self, score: &Value) -> Result<()> {
        let tracks = score.get("tracks").map(object).transpose()?;
        ensure!(
            (1..=INSERTS as u16).contains(&self.inserts),
            "Mixer insert count must be between 1 and {INSERTS}"
        );
        ensure!(
            self.swing.is_finite() && (0.0..=1.0).contains(&self.swing),
            "Main swing must be between 0 and 1"
        );
        let mut seen_groups = BTreeSet::new();
        for g in &self.filter_groups {
            ensure!(valid_filter_group_name(g), "Invalid filter group name {g}");
            ensure!(
                seen_groups.insert(g.to_ascii_lowercase()),
                "Duplicate filter group {g}"
            );
        }
        for (fx_id, meta) in &self.fx {
            ensure!(
                score["effects"].get(fx_id).is_some(),
                "FX metadata references unknown effect {fx_id}"
            );
            ensure!(
                usize::from(meta.slot) < FX_SLOTS,
                "FX slot for {fx_id} must be less than {FX_SLOTS}"
            );
            ensure!(
                meta.mix.is_finite() && (0.0..=1.0).contains(&meta.mix),
                "FX mix for {fx_id} must be between 0 and 1"
            );
        }
        if let Some(rows) = tracks {
            for (tid, row) in rows {
                validate_track_dsp(score, tid, row)?;
            }
        }
        insert_topo_order(score)?;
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
        // Every instrument that plays notes and every Sampler is a channel.
        for (id, spec) in score["instruments"].as_object().into_iter().flatten() {
            ensure!(
                !plays_notes(spec) || self.channels.contains_key(id),
                "Instrument {id} needs a channel in the Channel rack"
            );
        }
        for (id, c) in &self.channels {
            ensure!(
                valid_id(id) && !c.name.trim().is_empty(),
                "Invalid channel {id}"
            );
            ensure!(
                c.volume.is_finite()
                    && (0.0..=MAX_VOLUME).contains(&c.volume)
                    && c.pan.is_finite()
                    && c.pan.abs() <= 1.,
                "Channel {id} needs a volume from 0 to {MAX_VOLUME} and a pan from -1 to 1"
            );
            ensure!(
                c.swing_mix.is_finite() && (0.0..=1.0).contains(&c.swing_mix),
                "Channel {id} swing mix must be between 0 and 1"
            );
            ensure!(
                c.color.as_deref().is_none_or(valid_color),
                "Channel {id} color must be #RRGGBB"
            );
            ensure!(
                c.cut_self.is_none_or(|g| g >= 1) && c.cut_by.is_none_or(|g| g >= 1),
                "Channel {id} cut groups must be between 1 and 255"
            );
            ensure!(
                c.group
                    .as_deref()
                    .is_none_or(|g| self.filter_groups.iter().any(|x| x == g)),
                "Channel {id} belongs to an unknown filter group"
            );
            let instrument = score["instruments"].get(id);
            ensure!(
                instrument.is_some() != self.samplers.contains_key(id),
                "Channel {id} needs one instrument or Sampler"
            );
            if let Some(spec) = instrument {
                ensure!(
                    plays_notes(spec),
                    "Channel {id} needs an instrument that plays notes"
                );
                let routes = tracks
                    .into_iter()
                    .flatten()
                    .filter(|(_, t)| {
                        t["instruments"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|i| i == id.as_str())
                    })
                    .count();
                ensure!(routes == 1, "Send channel {id} to one insert or to Master");
            }
        }
        for (id, s) in &self.samplers {
            ensure!(
                self.channels.contains_key(id),
                "Sampler {id} needs a channel"
            );
            ensure!(
                s.track == "backing" || tracks.is_some_and(|rows| rows.contains_key(&s.track)),
                "Sampler {id} plays through an unknown insert {}",
                s.track
            );
            match &s.take {
                Some(take) => {
                    ensure!(
                        score["takes"][take].is_string() && s.frames > 0,
                        "Sampler {id} needs a take and its length"
                    );
                    ensure!(
                        s.rate.is_none_or(|r| (1..=384_000).contains(&r)),
                        "Sampler {id} has an invalid sample rate"
                    );
                    ensure!(s.start < s.frames, "Sampler {id} start past end");
                    if let Some(len) = s.length {
                        ensure!(
                            len > 0 && s.start.checked_add(len).is_some_and(|e| e <= s.frames),
                            "Sampler {id} length outside take"
                        );
                    }
                }
                None => ensure!(
                    s.frames == 0 && s.rate.is_none() && s.start == 0 && s.length.is_none(),
                    "Empty Sampler {id} has no length"
                ),
            }
            ensure!(
                (-4800..=4800).contains(&s.pitch_cents)
                    && (1..=48).contains(&s.pitch_range)
                    && s.normalize_gain.is_finite()
                    && (0.0..=1000.0).contains(&s.normalize_gain)
                    && s.normalize_gain > 0.0,
                "Sampler {id} has out-of-range pitch or normalize gain"
            );
        }
        for (id, p) in &self.patterns {
            ensure!(
                valid_id(id) && !generated(id) && !p.name.trim().is_empty(),
                "Pattern {id} needs a name"
            );
            ensure!(
                p.color.as_deref().is_none_or(valid_color),
                "Pattern {id} color must be #RRGGBB"
            );
            ensure!(
                p.length_steps
                    .is_none_or(|n| (1..=MAX_PATTERN_STEPS).contains(&n)),
                "Pattern {id} length must be between 1 and {MAX_PATTERN_STEPS} steps"
            );
            for (key, note) in &p.events {
                ensure!(
                    valid_id(key) && self.channels.contains_key(&note.channel),
                    "Note {key} in {id} plays an unknown channel"
                );
                ensure!(
                    note.pitch <= 127
                        && (-100..=100).contains(&note.pan)
                        && (1..=127).contains(&note.velocity)
                        && (-1200..=1200).contains(&note.fine_pitch)
                        && note.release <= 127
                        && note.color <= 15
                        && note.duration > 0
                        && note.tick.checked_add(note.duration).is_some(),
                    "Invalid note {key} in {id}"
                );
            }
        }
        for (id, place) in &self.placements {
            ensure!(
                valid_id(id) && self.patterns.contains_key(&place.pattern),
                "Pattern clip {id} plays an unknown pattern"
            );
            ensure!(
                (1..=TRACKS).contains(&place.track),
                "Pattern clip {id} needs a Playlist track from 1 to {TRACKS}"
            );
            ensure!(
                place.length.is_none_or(|l| l > 0),
                "Pattern clip {id} length must be positive"
            );
            ensure!(
                place.group.as_deref().is_none_or(|g| !g.trim().is_empty()),
                "Pattern clip {id} group cannot be empty"
            );
        }
        for (key, t) in &self.tracks {
            ensure!(
                track_number(key).is_some()
                    && t.name.as_ref().is_none_or(|n| !n.trim().is_empty())
                    && t.color.as_deref().is_none_or(valid_color)
                    && t.lock_to_content
                        .as_deref()
                        .is_none_or(|pid| self.patterns.contains_key(pid)),
                "Invalid Playlist track {key}"
            );
        }
        for label in self.markers.keys() {
            ensure!(!label.trim().is_empty(), "Invalid marker {label}");
        }
        Ok(())
    }
}

pub fn occurrence_id(placement: &str, event: &str) -> String {
    format!("{PREFIX}{placement}/{event}")
}

/// Expand every pattern clip on a playing Playlist track into note and
/// Sampler rows. Returns the audio clips on muted Playlist tracks, which
/// stay in the score but are silent.
pub(crate) fn expand(raw: &mut Value, clock: &Clock, frames: u64) -> Result<BTreeSet<String>> {
    if raw.get("playlist").is_none() {
        return Ok(BTreeSet::new());
    }
    for kind in ["notes", "clips"] {
        ensure!(
            crate::arrange::rows(raw, kind)?.all(|(key, _)| !generated(key)),
            "Reserved pattern event ID in {kind}"
        );
    }
    let list = Playlist::read(raw)?;
    list.validate(raw)?;
    let bar = Meter::read(raw)?.bar();
    let muted = crate::arrange::rows(raw, "clips")?
        .filter(|(_, clip)| clip["mute"] == true || list.muted(clip["lane"].as_u64().unwrap_or(1)))
        .map(|(id, _)| id.clone())
        .collect();
    let position = |tick| clock.position(&json!({"beat":beat(tick)}));
    let mut remaining = LIMIT;
    let has_cuts = list
        .channels
        .values()
        .any(|c| c.cut_self.is_some() || c.cut_by.is_some());
    let mut emitted: Vec<(u64, String, &'static str, String)> = Vec::new();
    for (key, place) in &list.placements {
        let p = &list.patterns[&place.pattern];
        let at = |delta: u64| {
            position(
                place
                    .tick
                    .checked_add(delta)
                    .context("Pattern position overflow")?,
            )
        };
        let length = place.span_ticks(p, bar);
        ensure!(
            valid_id(key) && at(0)? < at(length)? && at(length)? <= frames,
            "Pattern clip {key} outside playlist"
        );
        if place.mute || list.muted(place.track.into()) {
            continue;
        }
        let win_start = place.offset;
        let win_end = place.offset.saturating_add(length);
        remaining = remaining
            .checked_sub(p.events.len())
            .context("Too many placed pattern events")?;
        for (event, n) in &p.events {
            if n.mute {
                continue;
            }
            let chan = &list.channels[&n.channel];
            let swung = channel_swing_tick(n.tick, list.swing, chan.swing_mix);
            if swung < win_start || swung >= win_end {
                continue;
            }
            let rel_start = swung - win_start;
            let id = occurrence_id(key, event);
            let a = at(rel_start)?;
            ensure!(a < frames, "Event outside song in pattern clip {key}");
            let kind = if let Some(s) = list.samplers.get(&n.channel) {
                // Like FL's empty Sampler, one without a sample is silent.
                let Some(take) = &s.take else {
                    continue;
                };
                let (region_start, region_len) = s.region();
                if region_len == 0 {
                    continue;
                }
                // Steps have no note-off. The trimmed take plays to its end (or until cut).
                let spd = speed_cents(n.pitch, s.pitch_cents + i32::from(n.fine_pitch));
                let signed = if s.reverse { -spd } else { spd };
                let offset = if s.reverse {
                    region_start + region_len - 1
                } else {
                    region_start
                };
                let gain = (f64::from(n.velocity) / 127.)
                    * if s.normalize { s.normalize_gain } else { 1.0 };
                let b = a
                    .saturating_add(sampler_frames_at(
                        region_len,
                        spd,
                        s.sample_rate(clock.rate()),
                        clock.rate(),
                    ))
                    .min(frames);
                if b <= a {
                    continue;
                }
                let mut row = json!({"track":s.track,"channel":n.channel,"take":take,
                    "span":[a,b],"speed":signed,"gain":gain});
                if offset != 0 {
                    row["offset"] = json!(offset);
                }
                raw["clips"][&id] = row;
                "clips"
            } else {
                let rel_end = swung.saturating_add(n.duration).min(win_end) - win_start;
                if rel_end <= rel_start {
                    continue;
                }
                let b = at(rel_end)?.min(frames);
                if a >= b {
                    continue;
                }
                let mut row = json!({"instrument":n.channel,"pitch":n.pitch,
                    "velocity":n.velocity,"span":[a,b]});
                if n.fine_pitch != 0 {
                    row["fine_pitch"] = json!(n.fine_pitch);
                }
                if n.release != DEFAULT_RELEASE {
                    row["release"] = json!(n.release);
                }
                if n.color != 0 {
                    row["channel"] = json!(n.color);
                }
                raw["notes"][&id] = row;
                "notes"
            };
            if n.pan != 0 {
                raw[kind][&id]["pan"] = json!(f64::from(n.pan) / 100.);
            }
            if has_cuts {
                emitted.push((a, id, kind, n.channel.clone()));
            }
        }
    }
    if has_cuts {
        emitted.sort();
        // Group -> active hits whose channel has `cut_by == Some(group)`.
        let mut active_by_group: BTreeMap<u8, Vec<(u64, String, &'static str)>> = BTreeMap::new();
        for (start, id, kind, ch) in emitted {
            let c = &list.channels[&ch];
            if let Some(g) = c.cut_self {
                if let Some(prevs) = active_by_group.get_mut(&g) {
                    prevs.retain(|(p_start, p_id, p_kind)| {
                        if *p_start < start {
                            if let Some(end) = raw[*p_kind][p_id]["span"][1].as_u64() {
                                if end > start {
                                    raw[*p_kind][p_id]["span"][1] = json!(start);
                                }
                            }
                            false
                        } else {
                            true
                        }
                    });
                }
            }
            if let Some(g) = c.cut_by {
                active_by_group
                    .entry(g)
                    .or_default()
                    .push((start, id, kind));
            }
        }
    }
    Ok(muted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::Score;

    fn channel(name: &str, position: u64) -> Value {
        json!(Channel::new(name, position))
    }

    /// Glass on insert 1, Sub straight into Master and a Kick Sampler on
    /// insert 2. Riff plays twice on Playlist track 1, Beat once on 2.
    fn studio() -> Value {
        json!({
            "tracks":{
                "1":{"name":"Glass","instruments":["glass"]},
                "2":{"name":"Drums"},
                "backing":{"instruments":["sub"]}
            },
            "instruments":{
                "glass":{"op":"stock","params":{"wave":"sine"}},
                "sub":{"op":"stock","params":{"wave":"square"}}
            },
            "takes":{"Kick":"kick.wav"},
            "playlist":{
                "channels":{"kick":channel("Kick", 0),"glass":channel("Glass", 1),"sub":channel("Sub", 2)},
                "samplers":{"kick":{"track":"2","take":"Kick","frames":12000}},
                "patterns":{
                    "riff":{"name":"Riff","events":{
                        "a":{"channel":"glass","tick":0,"duration":240,"pitch":60,"velocity":100},
                        "b":{"channel":"sub","tick":480,"duration":240,"pitch":36,"velocity":90,"pan":-50}}},
                    "beat":{"name":"Beat","events":{
                        "k":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":127}}}
                },
                "placements":{
                    "one":{"pattern":"riff","tick":0,"track":1},
                    "two":{"pattern":"riff","tick":3840,"track":1},
                    "hit":{"pattern":"beat","tick":0,"track":2}
                },
                "markers":{}
            }
        })
    }

    fn load(score: &Value) -> Result<Score> {
        let frames = crate::length::end(score, 48000, 1)?;
        Score::load(
            json!({"score":score,"output":"out","rate":48000,"frames":frames,"layout":{"tracks":{}}}),
        )
    }

    fn apply(score: &Value, edits: &[Value]) -> Result<Value> {
        crate::workspace::project_edits(score, edits)
    }

    #[test]
    fn expansion_preserves_absent_score_maps() -> Result<()> {
        for sampler in [false, true] {
            let mut score = json!({
                "tracks":{"1":{}},
                "playlist":{
                    "channels":{"kit":channel("Kit", 0)},
                    "patterns":{"beat":{"name":"Pulse","events":{
                        "one":{"channel":"kit","tick":0,"duration":240,"pitch":36,"velocity":110}}}},
                    "placements":{"first":{"pattern":"beat","tick":0,"track":1}}
                }
            });
            if sampler {
                score["takes"] = json!({"Kick":"kick.wav"});
                score["playlist"]["samplers"] =
                    json!({"kit":{"track":"1","take":"Kick","frames":12000}});
            } else {
                score["instruments"] = json!({"kit":{"op":"stock"}});
                score["tracks"]["1"]["instruments"] = json!(["kit"]);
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
    fn each_note_becomes_a_row_for_its_channel() -> Result<()> {
        let live = load(&studio())?;
        // Every clip of Riff plays its notes on Glass and Sub.
        for (copy, start) in [("one", 0), ("two", 96000)] {
            let glass = &live.raw["notes"][format!("@pattern/{copy}/a")];
            assert_eq!(
                (glass["instrument"].clone(), glass["span"].clone()),
                (json!("glass"), json!([start, start + 6000]))
            );
            let sub = &live.raw["notes"][format!("@pattern/{copy}/b")];
            assert_eq!(sub["instrument"], "sub");
            assert_eq!(sub["pan"].as_f64(), Some(-0.5));
        }
        // The Kick Sampler's note is a clip on its insert, as loud as its
        // velocity, and as long as the take at C5.
        let kick = &live.raw["clips"]["@pattern/hit/k"];
        assert_eq!(
            (
                kick["track"].clone(),
                kick["channel"].clone(),
                kick["take"].clone(),
                kick["span"].clone()
            ),
            (json!("2"), json!("kick"), json!("Kick"), json!([0, 12000]))
        );
        assert_eq!(kick["speed"].as_f64(), Some(1.));
        assert_eq!(kick["gain"].as_f64(), Some(1.));
        Ok(())
    }

    #[test]
    fn a_sampler_note_repitches_its_sample_from_c5() -> Result<()> {
        let mut score = studio();
        let events = &mut score["playlist"]["patterns"]["beat"]["events"];
        events["low"] =
            json!({"channel":"kick","tick":960,"duration":240,"pitch":48,"velocity":127});
        events["high"] =
            json!({"channel":"kick","tick":1920,"duration":240,"pitch":72,"velocity":127});
        events["soft"] =
            json!({"channel":"kick","tick":2880,"duration":240,"pitch":61,"velocity":64});
        let live = load(&score)?;
        let row = |event: &str| live.raw["clips"][format!("@pattern/hit/{event}")].clone();
        // An octave down plays at half speed, twice as long. An octave up
        // plays at double speed, half as long. The note's length is ignored.
        let low = row("low");
        assert_eq!(low["speed"].as_f64(), Some(0.5));
        assert_eq!(low["span"], json!([24000, 48000]));
        let high = row("high");
        assert_eq!(high["speed"].as_f64(), Some(2.));
        assert_eq!(high["span"], json!([48000, 54000]));
        // A semitone up is 2^(1/12) and rounds its length up to a frame.
        let soft = row("soft");
        assert!((soft["speed"].as_f64().unwrap() - 2f64.powf(1. / 12.)).abs() < 1e-15);
        assert_eq!(soft["span"], json!([72000, 72000 + 11327]));
        assert_eq!(soft["gain"].as_f64(), Some(64. / 127.));
        // An empty Sampler plays nothing, like FL's.
        score["playlist"]["samplers"]["kick"] = json!({"track":"2"});
        let silent = load(&score)?;
        assert!(silent.raw["clips"]
            .as_object()
            .is_none_or(|clips| clips.is_empty()));
        Ok(())
    }

    #[test]
    fn semitone_ratios_are_correctly_rounded() {
        use num_bigint::BigInt;
        use num_rational::BigRational as Q;
        let exact = |x: f64| Q::from_float(x).unwrap();
        let power = |x: &Q| (0..12).fold(Q::from_integer(1.into()), |acc, _| acc * x);
        let half = |a: f64, b: f64| (exact(a) + exact(b)) / Q::from_integer(2.into());
        // The double nearest 2^(step/12): the root of x^12 = 2^step lies
        // between the midpoints to its neighbors.
        let nearest = |step: u32| {
            let target = Q::from_integer(BigInt::from(1u32 << step));
            let mut x = 2f64.powf(f64::from(step) / 12.);
            loop {
                if power(&half(x, x.next_up())) < target {
                    x = x.next_up();
                } else if power(&half(x, x.next_down())) > target {
                    x = x.next_down();
                } else {
                    return x;
                }
            }
        };
        let expected: Vec<f64> = (0..12).map(nearest).collect();
        let actual: Vec<f64> = (0..12).map(|step| speed(ROOT + step)).collect();
        assert_eq!(actual, expected);
        // Octaves are exact powers of two, down to C-1 and up to G9.
        assert_eq!(speed(0), 1. / 32.);
        assert_eq!(speed(48), 0.5);
        assert_eq!(speed(60), 1.);
        assert_eq!(speed(72), 2.);
        assert_eq!(speed(127), 32. * speed(67));
    }

    #[test]
    fn a_pattern_is_as_long_as_the_bars_its_notes_reach() -> Result<()> {
        let list = Playlist::read(&studio())?;
        let four = Meter::default();
        let waltz = Meter::try_from([3, 4])?;
        // A one-beat riff takes one bar, in 4/4 or 3/4.
        assert_eq!(list.pattern_length("riff", four)?, 3840);
        assert_eq!(list.pattern_length("riff", waltz)?, 2880);
        let mut p = list.patterns["riff"].clone();
        let note = |tick, duration| Note {
            channel: "glass".into(),
            tick,
            duration,
            pitch: 60,
            velocity: 100,
            pan: 0,
            ..Default::default()
        };
        // A note that ends on the bar line stays in its bar.
        p.events.insert("c".into(), note(3600, 240));
        assert_eq!(p.length(3840), 3840);
        // One that holds into bar 2 takes it too.
        p.events.insert("d".into(), note(3600, 241));
        assert_eq!(p.length(3840), 7680);
        assert_eq!(p.length(2880), 5760);
        // An empty pattern is one bar.
        p.events.clear();
        assert_eq!(p.length(3840), 3840);
        assert!(list.pattern_length("gone", four).is_err());
        Ok(())
    }

    #[test]
    fn a_muted_playlist_track_silences_its_clips() -> Result<()> {
        let mut score = studio();
        score["takes"]["Loop"] = json!("loop.wav");
        score["clips"] = json!({
            "bed":{"take":"Loop","span":[0,48000],"lane":3},
            "lead":{"take":"Loop","span":[0,48000],"track":"1"}
        });
        score["playlist"]["tracks"] = json!({"1":{"name":"Keys","mute":true},"3":{"mute":true}});
        let live = load(&score)?;
        // Riff on track 1 makes no rows. Beat on track 2 still plays.
        assert!(live.raw["notes"]
            .as_object()
            .is_none_or(|notes| notes.is_empty()));
        assert!(live.raw["clips"]["@pattern/hit/k"].is_object());
        // The audio clip on track 3 stays in the song, silent. The one on
        // the default track 1 is muted with it.
        assert_eq!(
            live.muted_clips,
            BTreeSet::from(["bed".to_owned(), "lead".to_owned()])
        );
        assert_eq!(live.authored(), score);
        let list = Playlist::read(&score)?;
        assert_eq!(
            (list.track_name(1), list.track_name(2)),
            ("Keys".into(), "Track 2".into())
        );
        Ok(())
    }

    #[test]
    fn validation_checks_every_reference() -> Result<()> {
        let score = studio();
        load(&score)?;
        let broken = |edit: Value, reason: &str| {
            let mut bad = score.clone();
            let mut at = &mut bad;
            let path = edit["path"].as_array().unwrap();
            for key in &path[..path.len() - 1] {
                at = &mut at[key.as_str().unwrap()];
            }
            let key = path.last().unwrap().as_str().unwrap();
            match edit.get("value") {
                Some(v) => at[key] = v.clone(),
                None => {
                    at.as_object_mut().unwrap().remove(key);
                }
            }
            let error = format!("{:#}", load(&bad).err().expect(reason));
            assert!(error.contains(reason), "{error}");
        };
        // A channel is one instrument that plays notes or one Sampler.
        broken(
            json!({"path":["playlist","channels","ghost"],"value":channel("Ghost", 3)}),
            "needs one instrument or Sampler",
        );
        broken(
            json!({"path":["instruments","kick"],"value":{"op":"stock"}}),
            "needs one instrument or Sampler",
        );
        broken(
            json!({"path":["playlist","channels","glass"]}),
            "Instrument glass needs a channel",
        );
        broken(
            json!({"path":["playlist","channels","kick"]}),
            "Sampler kick needs a channel",
        );
        // An instrument that plays no notes, such as a drone patch, is a
        // source on its insert and no channel.
        let mut drone = score.clone();
        drone["instruments"]["pad"] = json!({"op":"patch","graph":{
            "nodes":{"z":{"op":"control","value":0}},"outputs":["z","z"]}});
        drone["tracks"]["2"]["instruments"] = json!(["pad"]);
        load(&drone)?;
        // Each instrument channel plays through exactly one insert.
        broken(
            json!({"path":["tracks","1","instruments"],"value":[]}),
            "Send channel glass to one insert",
        );
        broken(
            json!({"path":["tracks","2","instruments"],"value":["glass"]}),
            "Send channel glass to one insert",
        );
        // Knob ranges, a note's channel, a clip's pattern and track, a
        // Sampler's insert and take.
        broken(
            json!({"path":["playlist","channels","glass","volume"],"value":2.0}),
            &format!("volume from 0 to {MAX_VOLUME}"),
        );
        broken(
            json!({"path":["playlist","channels","glass","pan"],"value":-1.5}),
            "pan from -1 to 1",
        );
        broken(
            json!({"path":["playlist","patterns","riff","events","a","channel"],"value":"gone"}),
            "plays an unknown channel",
        );
        broken(
            json!({"path":["playlist","placements","one","pattern"],"value":"gone"}),
            "plays an unknown pattern",
        );
        broken(
            json!({"path":["playlist","placements","one","track"],"value":501}),
            "Playlist track from 1 to 500",
        );
        broken(
            json!({"path":["playlist","placements","one","track"],"value":0}),
            "Playlist track from 1 to 500",
        );
        broken(
            json!({"path":["playlist","samplers","kick","track"],"value":"9"}),
            "unknown insert 9",
        );
        broken(
            json!({"path":["playlist","samplers","kick","take"],"value":"Gone"}),
            "needs a take and its length",
        );
        broken(
            json!({"path":["playlist","samplers","kick","frames"]}),
            "needs a take and its length",
        );
        broken(
            json!({"path":["playlist","tracks","07"],"value":{"mute":true}}),
            "Invalid Playlist track 07",
        );
        broken(
            json!({"path":["playlist","tracks","501"],"value":{}}),
            "Invalid Playlist track 501",
        );
        broken(
            json!({"path":["playlist","patterns","riff","name"],"value":" "}),
            "Pattern riff needs a name",
        );
        broken(
            json!({"path":["playlist","markers"," "],"value":0}),
            "Invalid marker",
        );
        broken(
            json!({"path":["playlist","markers","Before"],"value":-1}),
            "Invalid playlist",
        );
        broken(
            json!({"path":["playlist","patterns","riff","events","a","velocity"],"value":0}),
            "Invalid note a in riff",
        );
        Ok(())
    }

    #[test]
    fn earlier_playlists_are_rejected_with_a_reason() {
        for old in [
            // Display lanes apart from the sounding track.
            json!({"playlist":{"placements":{"a":{"pattern":"p","tick":0,"lane":1}}}}),
            json!({"playlist":{"lanes":{"clip":3}}}),
            // A pattern tied to one instrument.
            json!({"playlist":{"patterns":{"p":{"name":"P","instrument":"kit","length":1,"events":{}}}}}),
            // Each copy of a MIDI clip on its own track.
            json!({"playlist":{"placements":{"a":{"pattern":"p","tick":0,"track":"keys"}}}}),
            // Each MIDI clip on one track, with its length, copies and pads.
            json!({"playlist":{"patterns":{"p":{"name":"P","track":"keys","length":3840,"events":{}}}}}),
            json!({"playlist":{"patterns":{"p":{"name":"P","length":3840,"events":{}}}}}),
            json!({"playlist":{"placements":{"a":{"pattern":"p","tick":0}}}}),
            json!({"playlist":{"patterns":{"p":{"name":"P","events":{
                "n":{"tick":0,"duration":240,"pitch":36,"velocity":100}}}}}}),
            json!({"playlist":{"patterns":{"p":{"name":"P","variation_of":"q","events":{}}}}}),
            json!({"playlist":{"patterns":{"p":{"name":"P","local_events":[],"events":{}}}}}),
            json!({"playlist":{"samplers":{"kit":{"track":"drums","pads":{}}}}}),
            // Rendered tracks and their printed recipes.
            json!({"playlist":{"renders":{}}}),
            json!({"playlist":{"recipes":{}}}),
        ] {
            let error = Playlist::read(&old).unwrap_err().to_string();
            assert_eq!(error, EARLIER, "{old}");
        }
        // FL's empty project opens.
        assert_eq!(
            Playlist::read(&json!({"playlist":{}})).unwrap(),
            Playlist::default()
        );
    }

    #[test]
    fn the_rack_lists_channels_in_order_with_their_insert() -> Result<()> {
        let mut score = studio();
        score["playlist"]["channels"]["sub"]["position"] = json!(0);
        let list = Playlist::read(&score)?;
        let rack: Vec<_> = list
            .rack(&score)
            .into_iter()
            .map(|c| (c.id, c.insert, c.sampler))
            .collect();
        assert_eq!(
            rack,
            [
                ("kick".into(), "2".into(), true),
                ("sub".into(), "backing".into(), false),
                ("glass".into(), "1".into(), false),
            ]
        );
        Ok(())
    }

    #[test]
    fn steps_show_when_notes_sit_on_sixteenths() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        // One 16th long on the grid: steps. Kick has one, Glass one.
        assert!(list.steps("beat", "kick") && list.steps("riff", "glass"));
        // A channel with no notes in the pattern shows empty steps.
        assert!(list.steps("beat", "glass"));
        for (case, note, steps) in [
            ("off the grid", json!({"tick":120,"duration":240}), false),
            (
                "longer than a step",
                json!({"tick":240,"duration":480}),
                false,
            ),
            ("a chord", json!({"tick":0,"duration":240}), false),
            ("another step", json!({"tick":3600,"duration":240}), true),
        ] {
            let mut row = json!({"channel":"kick","pitch":64,"velocity":100});
            row["tick"] = note["tick"].clone();
            row["duration"] = note["duration"].clone();
            let mut one = score.clone();
            one["playlist"]["patterns"]["beat"]["events"]["x"] = row;
            let list = Playlist::read(&one)?;
            assert_eq!(list.steps("beat", "kick"), steps, "{case}");
        }
        Ok(())
    }

    #[test]
    fn new_names_and_inserts_take_the_first_free_number() -> Result<()> {
        let mut score = studio();
        let list = Playlist::read(&score)?;
        assert_eq!(list.next_pattern_name(), "Pattern 1");
        assert_eq!(next_insert(&score).as_deref(), Some("3"));
        score["playlist"]["patterns"]["p1"] = json!({"name":"Pattern 1","events":{}});
        score["playlist"]["patterns"]["p3"] = json!({"name":"Pattern 3","events":{}});
        score["tracks"]["3"] = json!({});
        let list = Playlist::read(&score)?;
        assert_eq!(list.next_pattern_name(), "Pattern 2");
        assert_eq!(next_insert(&score).as_deref(), Some("4"));
        assert_eq!(list.clone_name("Pattern 1"), "Pattern 1 #2");
        score["playlist"]["patterns"]["p4"] = json!({"name":"Pattern 1 #2","events":{}});
        let list = Playlist::read(&score)?;
        assert_eq!(list.clone_name("Pattern 1"), "Pattern 1 #3");
        assert_eq!(list.clone_name("Pattern 1 #2"), "Pattern 1 #3");
        for n in 1..=INSERTS {
            score["tracks"][n.to_string()] = json!({});
        }
        assert_eq!(next_insert(&score), None);
        assert_eq!(insert_key("master")?, "backing");
        assert_eq!(insert_key("500")?, "500");
        for bad in ["0", "501", "01", "Drums"] {
            assert!(insert_key(bad).is_err(), "{bad}");
        }
        Ok(())
    }

    #[test]
    fn make_unique_gives_one_clip_its_own_pattern() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        let unique = apply(&score, &list.make_unique_edits("two", "riff2")?)?;
        let next = Playlist::read(&unique)?;
        // Clip two now plays its own copy. Clip one still plays Riff.
        assert_eq!(next.placements["two"].pattern, "riff2");
        assert_eq!(next.placements["one"].pattern, "riff");
        assert_eq!(next.patterns["riff2"].name, "Riff #2");
        assert_eq!(next.patterns["riff2"].events, list.patterns["riff"].events);
        // A note added to the copy plays only in clip two.
        let note = Note {
            channel: "glass".into(),
            tick: 960,
            duration: 240,
            pitch: 67,
            velocity: 90,
            pan: 0,
            ..Default::default()
        };
        let added = apply(
            &unique,
            &next.note_edits("riff2", &BTreeMap::from([("c".into(), note)]), &[])?,
        )?;
        let live = load(&added)?;
        assert!(live.raw["notes"]["@pattern/two/c"].is_object());
        assert!(live.raw["notes"].get("@pattern/one/c").is_none());
        // Clone makes a copy that no clip plays yet.
        let cloned = apply(&score, &list.clone_pattern_edits("riff", "copy")?)?;
        let next = Playlist::read(&cloned)?;
        assert_eq!(next.patterns["copy"].name, "Riff #2");
        assert!(next.placements.values().all(|p| p.pattern != "copy"));
        // A used or reserved ID is refused.
        for id in ["riff", "one", "", "a/b"] {
            assert!(list.make_unique_edits("two", id).is_err(), "{id}");
        }
        Ok(())
    }

    #[test]
    fn clips_are_placed_moved_and_deleted() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        let placed = apply(&score, &list.place_edits("three", "beat", 5, 7680)?)?;
        let live = load(&placed)?;
        assert_eq!(live.raw["clips"]["@pattern/three/k"]["span"][0], 192000);
        let list = Playlist::read(&placed)?;
        assert!(list.place_edits("four", "beat", 501, 0).is_err());
        assert!(list.place_edits("four", "gone", 1, 0).is_err());
        // Move in time, to another track, or both.
        assert_eq!(
            list.move_edits("three", Some(3840), None)?,
            vec![json!({"path":["playlist","placements","three"],
                "value":{"pattern":"beat","tick":3840,"track":5}})]
        );
        assert_eq!(
            list.move_edits("three", None, Some(2))?,
            vec![json!({"path":["playlist","placements","three"],
                "value":{"pattern":"beat","tick":7680,"track":2}})]
        );
        assert!(list.move_edits("three", Some(7680), Some(5))?.is_empty());
        assert!(list.move_edits("three", None, Some(0)).is_err());
        let gone = apply(&placed, &list.delete_clip_edits("three")?)?;
        assert_eq!(gone, score);
        Ok(())
    }

    #[test]
    fn deleting_a_pattern_removes_every_clip_of_it() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        let deleted = apply(&score, &list.delete_edits("riff")?)?;
        let next = Playlist::read(&deleted)?;
        assert!(!next.patterns.contains_key("riff"));
        assert_eq!(next.placements.keys().collect::<Vec<_>>(), ["hit"]);
        let live = load(&deleted)?;
        assert!(live.raw["notes"].get("@pattern/one/a").is_none());
        assert_eq!(live.raw["clips"]["@pattern/hit/k"]["track"], "2");
        let error = list.delete_edits("gone").unwrap_err().to_string();
        assert!(error.contains("Unknown pattern"), "{error}");
        Ok(())
    }

    #[test]
    fn notes_change_as_one_edit_for_every_clip() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        let note = |tick| Note {
            channel: "glass".into(),
            tick,
            duration: 240,
            pitch: 64,
            velocity: 90,
            pan: 0,
            ..Default::default()
        };
        let set = BTreeMap::from([("c".to_owned(), note(960)), ("d".to_owned(), note(1920))]);
        let edits = list.note_edits("riff", &set, &["b".into()])?;
        assert_eq!(edits.len(), 3);
        let next = apply(&score, &edits)?;
        let live = load(&next)?;
        for copy in ["one", "two"] {
            assert!(live.raw["notes"][format!("@pattern/{copy}/d")].is_object());
            assert!(live.raw["notes"]
                .get(format!("@pattern/{copy}/b"))
                .is_none());
        }
        // An unchanged note makes no edit. A missing note or channel fails.
        let same = BTreeMap::from([("a".to_owned(), list.patterns["riff"].events["a"].clone())]);
        assert!(list.note_edits("riff", &same, &[])?.is_empty());
        assert!(list
            .note_edits("riff", &BTreeMap::new(), &["x".into()])
            .is_err());
        let stray = BTreeMap::from([(
            "e".to_owned(),
            Note {
                channel: "gone".into(),
                ..note(0)
            },
        )]);
        assert!(list.note_edits("riff", &stray, &[]).is_err());
        Ok(())
    }

    #[test]
    fn channels_are_added_routed_changed_and_deleted() -> Result<()> {
        let score = studio();
        let list = Playlist::read(&score)?;
        // A new instrument and an empty Sampler join the rack on Master.
        let spec = json!({"op":"stock","params":{"wave":"saw"}});
        let mut edits =
            list.add_channel_edits(&score, "lead", "Lead", NewChannel::Instrument(spec.clone()))?;
        let added = apply(&score, &edits)?;
        edits = Playlist::read(&added)?.add_channel_edits(
            &added,
            "snare",
            "Sampler",
            NewChannel::Sampler {
                take: None,
                frames: 0,
                rate: None,
            },
        )?;
        let added = apply(&added, &edits)?;
        load(&added)?;
        let list = Playlist::read(&added)?;
        assert_eq!(
            added["tracks"]["backing"]["instruments"],
            json!(["sub", "lead"])
        );
        assert_eq!(list.channels["lead"].position, 3);
        assert_eq!(list.channels["snare"].position, 4);
        assert_eq!(list.insert_of(&added, "snare").as_deref(), Some("backing"));
        assert!(list
            .add_channel_edits(&added, "glass", "Again", NewChannel::Instrument(spec))
            .is_err());
        // Loading a sample makes the Sampler play.
        let mut loaded = added.clone();
        loaded["takes"]["Snare"] = json!("snare.wav");
        let loaded = apply(&loaded, &list.sample_edits("snare", "Snare", 9600, None)?)?;
        load(&loaded)?;
        assert!(list.sample_edits("lead", "Snare", 9600, None).is_err());
        // Route the instrument to a new insert 3 and the Sampler to insert 1.
        let mut edits = list.route_edits(&loaded, "lead", "3")?;
        edits.extend(list.route_edits(&loaded, "snare", "1")?);
        let routed = apply(&loaded, &edits)?;
        load(&routed)?;
        let list = Playlist::read(&routed)?;
        assert_eq!(routed["tracks"]["3"]["instruments"], json!(["lead"]));
        assert_eq!(routed["tracks"]["backing"]["instruments"], json!(["sub"]));
        assert_eq!(list.insert_of(&routed, "snare").as_deref(), Some("1"));
        assert!(list.route_edits(&routed, "lead", "3")?.is_empty());
        assert!(list.route_edits(&routed, "lead", "501").is_err());
        // Back to Master.
        let home = apply(&routed, &list.route_edits(&routed, "lead", "master")?)?;
        assert_eq!(
            home["tracks"]["backing"]["instruments"],
            json!(["sub", "lead"])
        );
        // Knobs and lights change one field each.
        let change = ChannelChange {
            volume: Some(0.5),
            mute: Some(true),
            pan: Some(0.),
            ..Default::default()
        };
        assert_eq!(
            list.channel_edits("glass", &change)?,
            vec![
                json!({"path":["playlist","channels","glass","volume"],"value":0.5}),
                json!({"path":["playlist","channels","glass","mute"],"value":true}),
            ]
        );
        let loud = ChannelChange {
            volume: Some(2.0),
            ..Default::default()
        };
        assert!(list.channel_edits("glass", &loud).is_err());
        // Deleting Glass removes its notes from every pattern.
        let deleted = apply(&routed, &list.delete_channel_edits(&routed, "glass")?)?;
        load(&deleted)?;
        let list = Playlist::read(&deleted)?;
        assert!(!list.patterns["riff"].events.contains_key("a"));
        assert!(list.patterns["riff"].events.contains_key("b"));
        assert!(deleted["instruments"].get("glass").is_none());
        assert_eq!(deleted["tracks"]["1"]["instruments"], json!([]));
        let deleted = apply(&deleted, &list.delete_channel_edits(&deleted, "kick")?)?;
        load(&deleted)?;
        assert!(Playlist::read(&deleted)?.patterns["beat"].events.is_empty());
        Ok(())
    }
}
