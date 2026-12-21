//! Philoop's song model, like a traditional DAW's. Every Playlist track is an
//! instrument, audio or bus track with its own mixer strip, and Master is
//! always there. An instrument track holds exactly one instrument, a Sampler
//! or a voice, and its MIDI clips play it. A MIDI clip owns its notes, a
//! pattern no other clip uses. A linked copy shares its original's pattern
//! until Unlink gives it its own. Audio clips are score clips on audio
//! tracks. Each track outputs to Master or a bus and sends to buses, after
//! its fader or before it. Resolve into transient rows at the common graph
//! and Session boundary.
use crate::{arrange::object, time::Clock, Meter};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub use crate::mixer::*;

pub const PPQ: u64 = 960;
pub const STEP: u64 = PPQ / 4;
pub const BAR: u64 = 4 * PPQ;
/// FL Studio's Playlist has 500 tracks.
pub const TRACKS: usize = 500;
/// Fixed FX slot count per mixer strip (10 shown at once, scrollable to 25).
pub const FX_SLOTS: usize = 25;
/// FL Studio's default MIDI note release velocity (`64` in `0..=127`).
pub const DEFAULT_RELEASE: u8 = 64;
/// A Sampler plays its sample at the original pitch on C5, MIDI 60.
pub const ROOT: u8 = 60;
/// What Master's row can hold in a Playlist song. Master has no kind,
/// position, output, sends or solo.
pub const MASTER_FIELDS: [&str; 11] = [
    "gain",
    "pan",
    "mute",
    "effects",
    "fx_enabled",
    "stereo_sep",
    "swap_stereo",
    "invert_phase",
    "delay_samples",
    "eq",
    "color",
];
const LIMIT: usize = 262_144;
const PREFIX: &str = "@pattern/";
const EARLIER: &str =
    "This song comes from an earlier Playlist. Open it in an earlier build or start a new one.";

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
fn yes() -> bool {
    true
}
fn is_yes(v: &bool) -> bool {
    *v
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
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}
fn zero(n: &u64) -> bool {
    *n == 0
}
fn center(pan: &i8) -> bool {
    *pan == 0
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

/// The Playlist part of a song, `score.playlist`. The tracks themselves are
/// score `tracks` rows, read with [`track_rows`] and [`track_order`].
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Playlist {
    /// Pinned controls of an instrument track's instrument, by the track.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub panels: BTreeMap<String, Panel>,
    /// The Sampler of each Sampler instrument track, by the track.
    pub samplers: BTreeMap<String, Sampler>,
    /// The notes MIDI clips play. A pattern used by one clip is that clip's
    /// own notes; two or more clips on one pattern are linked copies.
    pub patterns: BTreeMap<String, Pattern>,
    /// MIDI clips.
    pub placements: BTreeMap<String, Placement>,
    /// Ticks, so a marker stays on its bar when the tempo changes.
    pub markers: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bypassed: BTreeMap<String, (String, usize)>,
    /// Project panning law (Circular default in FL Studio 2026).
    #[serde(default, skip_serializing_if = "is_default_pan_law")]
    pub pan_law: PanLaw,
    /// Main swing amount (`0.0..=1.0`, delays odd 16th-note steps).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub swing: f64,
    /// Fixed slot index (`0..FX_SLOTS`) and wet/dry mix per effect ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fx: BTreeMap<String, FxMeta>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    pub name: String,
    pub pins: BTreeSet<String>,
}

/// What a Playlist track holds.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// One instrument, a Sampler or a voice, which its MIDI clips play.
    Instrument,
    /// Audio clips.
    Audio,
    /// No clips. It sums the tracks that output or send to it.
    Bus,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Instrument => "instrument",
            Self::Audio => "audio",
            Self::Bus => "bus",
        }
    }
}

/// A Playlist track's row in score `tracks`: its lane, its mixer strip and,
/// on an instrument track, the cut groups and swing mix of its instrument.
/// Absent fields hold their defaults.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Track {
    pub kind: Kind,
    pub name: String,
    /// Its place among the tracks with the same output, its siblings, from
    /// 0. The Playlist and Mixer show the tree the outputs make: see
    /// [`track_tree`]. Ops keep each bus's members, and the tracks on
    /// Master, at `0..n-1`.
    pub position: u64,
    /// Optional `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Linear fader gain from 0 to `MAX_VOLUME`. A new track sits at 0 dB.
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub gain: f64,
    /// From -1, hard left, to 1, hard right, with the project pan law.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub pan: f64,
    /// Silences the track completely, its pre-fader sends included.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub solo: bool,
    /// The bus the track outputs to, which it shows under as a member.
    /// Absent means Master, the top level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The buses it sends to, each at a linear gain from 0 to `MAX_VOLUME`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sends: BTreeMap<String, f64>,
    /// The sends that tap before the fader. The others tap after it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pre_sends: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<String>,
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub fx_enabled: bool,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub stereo_sep: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub swap_stereo: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invert_phase: bool,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub delay_samples: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq: Option<[EqBand; 3]>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub separator: bool,
    /// Buses: the Playlist and Mixer hide its members. It only shows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folded: bool,
    /// Instrument tracks: the cut group this track's notes trigger (`1..=255`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_self: Option<u8>,
    /// Instrument tracks: the cut group that stops this track's notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_by: Option<u8>,
    /// Instrument tracks: how much of the main swing applies (`0..=1`).
    #[serde(default = "one_f64", skip_serializing_if = "is_one_f64")]
    pub swing_mix: f64,
}

impl Track {
    /// A new track at 0 dB, centred, into Master.
    pub fn new(kind: Kind, name: &str, position: u64) -> Self {
        Self {
            kind,
            name: name.into(),
            position,
            color: None,
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            output: None,
            sends: BTreeMap::new(),
            pre_sends: Vec::new(),
            effects: Vec::new(),
            fx_enabled: true,
            stereo_sep: 0.0,
            swap_stereo: false,
            invert_phase: false,
            delay_samples: 0,
            eq: None,
            separator: false,
            folded: false,
            cut_self: None,
            cut_by: None,
            swing_mix: 1.0,
        }
    }
}

/// FL's Sampler in Resample mode: each note plays the take from `start`
/// (or reversed from `start + length - 1`), repitched from C5.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sampler {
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
    /// Pitch offset in cents (`-4800..=4800`).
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
        Self::empty()
    }
}

impl Sampler {
    /// FL's empty Sampler.
    pub fn empty() -> Self {
        Self {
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

/// The notes of a MIDI clip, or of linked copies. Its name and color show
/// on the clip.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pattern {
    pub name: String,
    /// Notes at ticks from the clip's start. They play the clip's track.
    pub events: BTreeMap<String, Note>,
    /// Optional `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl Pattern {
    /// FL's automatic length: to the end of the last bar holding a note, at
    /// least one bar. `bar` counts ticks.
    pub fn length(&self, bar: u64) -> u64 {
        let end = self
            .events
            .values()
            .map(|n| n.tick.saturating_add(n.duration))
            .max()
            .unwrap_or(0);
        end.div_ceil(bar).max(1).saturating_mul(bar)
    }
}

/// A note of a MIDI clip. It plays the instrument of the clip's track.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Note {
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

impl Note {
    /// Whether every field is in range.
    pub fn valid(&self) -> bool {
        self.pitch <= 127
            && (-100..=100).contains(&self.pan)
            && (1..=127).contains(&self.velocity)
            && (-1200..=1200).contains(&self.fine_pitch)
            && self.release <= 127
            && self.color <= 15
            && self.duration > 0
            && self.tick.checked_add(self.duration).is_some()
    }
}

/// A MIDI clip: its pattern at a tick on an instrument track, optionally
/// trimmed by `offset` and `length`, muted or grouped.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub pattern: String,
    pub tick: u64,
    /// The instrument track it plays.
    pub track: String,
    /// Trim start offset into the pattern in ticks.
    #[serde(default, skip_serializing_if = "zero")]
    pub offset: u64,
    /// Explicit length in ticks, or `None` for the rest of the pattern.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
    /// Muted clip (FL Studio Mute tool / Alt+M).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mute: bool,
    /// Optional clip group identifier (`Shift+G` / `Alt+G`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Placement {
    /// Visible and audible clip length in ticks under `bar`: `length` when
    /// set, else to the end of the last bar holding a note, at least one
    /// bar, minus `offset`.
    pub fn span_ticks(&self, p: &Pattern, bar: u64) -> u64 {
        self.length
            .unwrap_or_else(|| p.length(bar).saturating_sub(self.offset).max(1))
    }
}

/// The instrument of an instrument track.
#[derive(Clone, Debug, PartialEq)]
pub enum Instrument {
    /// An instrument declaration: a PACT instrument or native processor that
    /// plays notes (`pact`, `native`), or one that simply plays (`patch`,
    /// `sample`).
    Declaration(Value),
    /// FL's Sampler, empty or holding a take `frames` long at native `rate`
    /// Hz (`None` means the song's rate).
    Sampler {
        take: Option<String>,
        frames: u64,
        rate: Option<u32>,
    },
}

impl Instrument {
    /// FL's empty Sampler.
    pub fn empty_sampler() -> Self {
        Self::Sampler {
            take: None,
            frames: 0,
            rate: None,
        }
    }
}

/// What a new track is.
#[derive(Clone, Debug, PartialEq)]
pub enum NewTrack {
    Instrument(Instrument),
    Audio,
    Bus,
}

impl NewTrack {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Instrument(_) => Kind::Instrument,
            Self::Audio => Kind::Audio,
            Self::Bus => Kind::Bus,
        }
    }
}

/// Track fields to change. Absent fields stay as they are. A `None` inside
/// an optional field clears it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TrackChange {
    pub name: Option<String>,
    #[serde(deserialize_with = "deserialize_some")]
    pub color: Option<Option<String>>,
    pub gain: Option<f64>,
    pub pan: Option<f64>,
    pub mute: Option<bool>,
    pub solo: Option<bool>,
    /// A bus's ID, or `master`/`backing` for Master.
    pub output: Option<String>,
    pub stereo_sep: Option<f64>,
    pub swap_stereo: Option<bool>,
    pub invert_phase: Option<bool>,
    pub delay_samples: Option<u32>,
    pub fx_enabled: Option<bool>,
    pub separator: Option<bool>,
    /// A bus's fold: the Playlist and Mixer hide its members.
    pub folded: Option<bool>,
    #[serde(deserialize_with = "deserialize_some")]
    pub cut_self: Option<Option<u8>>,
    #[serde(deserialize_with = "deserialize_some")]
    pub cut_by: Option<Option<u8>>,
    pub swing_mix: Option<f64>,
}

/// A change to a track's 3-band EQ: every band at once (`eq`), one `band`'s
/// fields, or back to flat (`reset`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct EqChange {
    pub band: Option<usize>,
    pub db: Option<f64>,
    pub hz: Option<f64>,
    pub width: Option<f64>,
    pub eq: Option<[EqBand; 3]>,
    pub reset: bool,
}

/// Expose declared controls even before a value has been written. Merely
/// opening or pinning one must not materialize defaults in the signal path.
pub fn instrument_controls(spec: &Value) -> BTreeMap<String, Value> {
    let mut params = BTreeMap::new();
    if let Some(explicit) = spec["params"].as_object() {
        params.extend(explicit.clone());
    }
    params
}

/// Whether an instrument declaration plays notes. Another instrument on an
/// instrument track simply plays.
pub fn plays_notes(spec: &Value) -> bool {
    matches!(spec["op"].as_str(), Some("native" | "pact"))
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

/// Playback speed for `pitch` plus `cents` (Sampler pitch + note fine pitch).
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

/// Applies FL Studio's main swing (`0.0..=1.0`) scaled by an instrument
/// track's `swing_mix` (`0.0..=1.0`) to a tick: odd 16th-note steps delay by
/// up to 2/3 of a step (50% = exact 2:1 triplet shuffle).
pub fn swing_tick(tick: u64, swing: f64, swing_mix: f64) -> u64 {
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

/// Whether `id` can name a track: an ID, but never Master's `backing` or
/// `master`.
pub fn valid_track_id(id: &str) -> bool {
    valid_id(id) && !generated(id) && !matches!(id, "backing" | "master")
}

/// Master's key, `backing`, for `master` or `backing`. Other IDs as they are.
pub fn master_key(id: &str) -> &str {
    if id == "master" {
        "backing"
    } else {
        id
    }
}

fn truncate_id(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// `base`, or `base-2`, `base-3` and so on, the first that isn't `taken`.
pub fn numbered(base: &str, taken: impl Fn(&str) -> bool) -> String {
    (1..)
        .map(|n| match n {
            1 => base.to_owned(),
            _ => format!("{base}-{n}"),
        })
        .find(|id| !taken(id))
        .unwrap()
}

/// A new ID from a name, in lowercase words like `kick` or `glass-keys`,
/// numbered past the ones `taken` holds. `fallback` names a nameless one.
pub fn slug_id(name: &str, fallback: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(80);
    let slug = match slug.trim_end_matches('-') {
        "" => fallback,
        s => s,
    };
    numbered(slug, taken)
}

/// The name of a copy, as FL names clones: "Name #2", then "#3", past the
/// names in `taken`.
pub fn copy_name<'a>(taken: impl IntoIterator<Item = &'a str>, name: &str) -> String {
    let names: BTreeSet<&str> = taken.into_iter().collect();
    let base = match name.rsplit_once(" #") {
        Some((base, n)) if !base.is_empty() && n.parse::<u32>().is_ok_and(|n| n > 1) => base,
        _ => name,
    };
    (2..)
        .map(|n| format!("{base} #{n}"))
        .find(|name| !names.contains(name.as_str()))
        .unwrap()
}

/// `base` and the first number from 1 that no track's name has yet:
/// "Audio 1", "Bus 2".
pub fn numbered_name(score: &Value, base: &str) -> String {
    let names: BTreeSet<&str> = score["tracks"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, row)| row["name"].as_str())
        .collect();
    (1..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !names.contains(name.as_str()))
        .unwrap()
}

/// Every track of a Playlist song by ID, without Master.
pub fn track_rows(score: &Value) -> Result<BTreeMap<String, Track>> {
    let mut rows = BTreeMap::new();
    for (id, row) in score["tracks"].as_object().into_iter().flatten() {
        if id == "backing" {
            continue;
        }
        let track: Track =
            serde_json::from_value(row.clone()).with_context(|| format!("Invalid track {id}"))?;
        rows.insert(id.clone(), track);
    }
    Ok(rows)
}

/// A track's row in the Playlist and Mixer.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeRow {
    pub id: String,
    pub track: Track,
    /// The bus it outputs to and shows under, `None` on the top level.
    pub parent: Option<String>,
    /// 0 on the top level, one more inside each bus.
    pub depth: usize,
    /// How many tracks output to it directly.
    pub members: usize,
}

/// The tracks top to bottom, the tree their outputs make: the tracks on
/// Master by position, each bus followed by its members, and theirs, by
/// position (ties by ID). Sends make no members. A track whose output isn't
/// a bus shows on the top level, and a loop's tracks, which a song refuses,
/// at the end.
pub fn track_tree(score: &Value) -> Result<Vec<TreeRow>> {
    let rows = track_rows(score)?;
    let parent = |t: &Track| {
        t.output
            .clone()
            .filter(|bus| rows.get(bus).is_some_and(|b| b.kind == Kind::Bus))
    };
    let mut members: BTreeMap<Option<String>, Vec<(u64, &String)>> = BTreeMap::new();
    for (id, t) in &rows {
        members.entry(parent(t)).or_default().push((t.position, id));
    }
    for group in members.values_mut() {
        group.sort();
    }
    let mut tree = Vec::with_capacity(rows.len());
    let mut seen = BTreeSet::new();
    let row = |id: &String, depth: usize, tree: &mut Vec<TreeRow>| {
        let track = rows[id].clone();
        tree.push(TreeRow {
            id: id.clone(),
            parent: parent(&track),
            depth,
            members: members.get(&Some(id.clone())).map_or(0, Vec::len),
            track,
        });
    };
    let mut stack: Vec<(&String, usize)> = members
        .get(&None)
        .into_iter()
        .flatten()
        .rev()
        .map(|(_, id)| (*id, 0))
        .collect();
    while let Some((id, depth)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        row(id, depth, &mut tree);
        for (_, member) in members.get(&Some(id.clone())).into_iter().flatten().rev() {
            stack.push((*member, depth + 1));
        }
    }
    let mut lost: Vec<(u64, &String)> = rows
        .iter()
        .filter(|(id, _)| !seen.contains(id))
        .map(|(id, t)| (t.position, id))
        .collect();
    lost.sort();
    for (_, id) in lost {
        row(id, 0, &mut tree);
    }
    Ok(tree)
}

/// The tracks top to bottom on the Playlist, left to right after Master in
/// the Mixer: [`track_tree`]'s order.
pub fn track_order(score: &Value) -> Result<Vec<(String, Track)>> {
    Ok(track_tree(score)?
        .into_iter()
        .map(|row| (row.id, row.track))
        .collect())
}

/// Each bus's members in order, and the tracks on Master under `None`.
type Groups = BTreeMap<Option<String>, Vec<String>>;

fn groups(score: &Value) -> Result<Groups> {
    let mut groups = Groups::new();
    for row in track_tree(score)? {
        groups.entry(row.parent).or_default().push(row.id);
    }
    Ok(groups)
}

/// The output and position edits that give each track of a group that
/// changed its bus and its place there. A track without a row yet is left
/// to the edit that adds it.
fn regroup(score: &Value, before: &Groups, after: &Groups) -> Vec<Value> {
    let mut edits = vec![];
    for (parent, members) in after {
        if before.get(parent) == Some(members) {
            continue;
        }
        for (i, id) in members.iter().enumerate() {
            let row = &score["tracks"][id];
            if !row.is_object() {
                continue;
            }
            if row["output"].as_str() != parent.as_deref() {
                edits.push(put(
                    json!(["tracks", id, "output"]),
                    parent.as_ref().map(|bus| json!(bus)),
                ));
            }
            if row["position"].as_u64() != Some(i as u64) {
                edits.push(json!({"path":["tracks",id,"position"],"value":i as u64}));
            }
        }
    }
    edits
}

/// The track on Master that `id` is under, or `id` on the top level.
fn top_track(score: &Value, id: &str) -> String {
    let mut at = id.to_owned();
    let mut seen = BTreeSet::new();
    while let Some(bus) = score["tracks"][&at]["output"].as_str() {
        if !seen.insert(at.clone()) || !score["tracks"][bus].is_object() {
            break;
        }
        at = bus.to_owned();
    }
    at
}

/// Take `id` out of its group.
fn take(groups: &mut Groups, id: &str) {
    for members in groups.values_mut() {
        members.retain(|k| k != id);
    }
}

/// Put `id` on Master, the top level, right after the block of the
/// top-level track it was under.
fn leave(groups: &mut Groups, score: &Value, id: &str) {
    let top = top_track(score, id);
    take(groups, id);
    let group = groups.entry(None).or_default();
    let at = group
        .iter()
        .position(|k| *k == top)
        .map_or(group.len(), |i| i + 1);
    group.insert(at, id.to_owned());
}

/// The group `id` is in and its place there.
fn locate(groups: &Groups, id: &str) -> Option<(Option<String>, usize)> {
    groups.iter().find_map(|(parent, members)| {
        members
            .iter()
            .position(|k| k == id)
            .map(|i| (parent.clone(), i))
    })
}

/// One track's row. Master is not a track.
pub fn track_row(score: &Value, id: &str) -> Result<Track> {
    let row = score["tracks"]
        .get(id)
        .filter(|_| id != "backing")
        .with_context(|| format!("Unknown track {id}"))?;
    serde_json::from_value(row.clone()).with_context(|| format!("Invalid track {id}"))
}

/// The bus a track would output to: `None` for Master, the bus's ID for a bus.
fn output_key(score: &Value, to: &str) -> Result<Option<String>> {
    let to = master_key(to);
    if to == "backing" {
        return Ok(None);
    }
    ensure!(
        track_row(score, to).is_ok_and(|t| t.kind == Kind::Bus),
        "{to} isn't a bus. Tracks output to Master or a bus."
    );
    Ok(Some(to.to_owned()))
}

/// An edit that sets `path` to `value`, or removes it when `None`.
fn put(path: Value, value: Option<Value>) -> Value {
    let mut e = json!({ "path": path });
    if let Some(v) = value {
        e["value"] = v;
    }
    e
}

/// A whole map or list field, removed when empty.
fn put_map(path: Value, value: Value) -> Value {
    let empty = value.as_object().is_some_and(|m| m.is_empty())
        || value.as_array().is_some_and(|a| a.is_empty());
    put(path, (!empty).then_some(value))
}

/// Every older layout: Channel rack channels and Playlist lanes, mixer
/// inserts and their counts, solo masks, filter groups, notes naming their
/// channel, numbered clip lanes, explicit pattern lengths, audio clips on
/// lanes, track rows without a kind, and the layouts before those.
fn earlier(score: &Value) -> bool {
    fn rows<'a>(v: &'a Value, kind: &str) -> Vec<&'a Value> {
        v[kind]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .collect()
    }
    let raw = &score["playlist"];
    [
        "channels",
        "tracks",
        "inserts",
        "solo_channels",
        "solo_tracks",
        "solo_inserts",
        "solo_insert_owners",
        "filter_groups",
        "lanes",
        "renders",
        "recipes",
    ]
    .iter()
    .any(|k| raw.get(*k).is_some())
        || rows(raw, "patterns").iter().any(|p| {
            [
                "length_steps",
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
                    .any(|(_, n)| n.get("channel").is_some())
        })
        || rows(raw, "placements")
            .iter()
            .any(|p| p.get("lane").is_some() || p["track"].is_number())
        || rows(raw, "samplers")
            .iter()
            .any(|s| s.get("pads").is_some() || s.get("track").is_some())
        || rows(score, "clips").iter().any(|c| c.get("lane").is_some())
        || score["tracks"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(id, row)| id != "backing" && row.get("kind").is_none())
}

pub fn occurrence_id(placement: &str, event: &str) -> String {
    format!("{PREFIX}{placement}/{event}")
}

impl Playlist {
    pub fn read(score: &Value) -> Result<Self> {
        let raw = score.get("playlist").context("Score has no playlist")?;
        ensure!(!earlier(score), EARLIER);
        serde_json::from_value(raw.clone()).context("Invalid playlist")
    }

    pub fn edit(&self) -> Value {
        json!({"path":["playlist"],"value":self})
    }

    fn placement(&self, id: &str) -> Result<&Placement> {
        self.placements.get(id).context("Unknown clip")
    }

    fn pattern(&self, id: &str) -> Result<&Pattern> {
        self.patterns.get(id).context("Unknown clip notes")
    }

    /// A clip's length in ticks under a meter.
    pub fn clip_length(&self, clip: &str, meter: Meter) -> Result<u64> {
        let place = self.placement(clip)?;
        Ok(place.span_ticks(self.pattern(&place.pattern)?, meter.bar()))
    }

    /// The clips that play `pattern`.
    pub fn clips_of<'a>(&'a self, pattern: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.placements
            .iter()
            .filter(move |(_, p)| p.pattern == pattern)
            .map(|(id, _)| id.as_str())
    }

    /// Whether another clip shares this clip's notes: a linked copy.
    pub fn linked(&self, clip: &str) -> bool {
        self.placements
            .get(clip)
            .is_some_and(|p| self.clips_of(&p.pattern).any(|other| other != clip))
    }

    /// The first free `{track}.{n}` from 1: a new clip's ID, which is also
    /// its pattern's.
    pub fn clip_id(&self, track: &str) -> String {
        let base = truncate_id(track, 80);
        (1..)
            .map(|n| format!("{base}.{n}"))
            .find(|k| !self.patterns.contains_key(k) && !self.placements.contains_key(k))
            .unwrap()
    }

    /// Whether a track ID is in use by a track, an instrument, a Sampler or
    /// a panel, or is Master's.
    pub fn track_taken(&self, score: &Value, id: &str) -> bool {
        matches!(id, "backing" | "master")
            || score["tracks"].get(id).is_some()
            || score["instruments"].get(id).is_some()
            || self.samplers.contains_key(id)
            || self.panels.contains_key(id)
    }

    /// A new track's ID from its name: `kick`, `kick-2`, `glass-keys`.
    pub fn track_id(&self, score: &Value, name: &str) -> String {
        slug_id(name, "track", |k| {
            self.track_taken(score, k) || !valid_track_id(k)
        })
    }

    /// A new clip or pattern ID: valid, not generated and not in use.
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

    /// The edits that give instrument track `id` this instrument.
    fn instrument_rows(&self, id: &str, instrument: Instrument) -> Result<Vec<Value>> {
        Ok(match instrument {
            Instrument::Declaration(spec) => {
                ensure!(
                    matches!(
                        spec["op"].as_str(),
                        Some("pact" | "native" | "patch" | "sample")
                    ),
                    "Choose an instrument"
                );
                vec![json!({"path":["instruments",id],"value":spec})]
            }
            Instrument::Sampler { take, frames, rate } => {
                ensure!(
                    take.is_some() == (frames > 0),
                    "A Sampler with a sample needs its length"
                );
                ensure!(
                    rate.is_none_or(|r| take.is_some() && (1..=384_000).contains(&r)),
                    "A Sampler rate must be between 1 and 384000 Hz"
                );
                let sampler = Sampler {
                    take,
                    frames,
                    rate,
                    ..Sampler::empty()
                };
                vec![json!({"path":["playlist","samplers",id],"value":sampler})]
            }
        })
    }

    /// Add a track at 0-based position `at` among the tracks with its
    /// output (the end when `None`), moving them from there down by one. An
    /// instrument track gets its instrument. The new track plays at 0 dB,
    /// centred, into `output` (a bus's ID, or `master`) or Master, so it is
    /// that bus's member. `id` defaults to one made from the name. Add a
    /// Sampler's take to `takes` in the same edit. Returns the track's ID
    /// and the edits.
    pub fn add_track_edits(
        &self,
        score: &Value,
        id: Option<&str>,
        name: &str,
        track: NewTrack,
        at: Option<usize>,
        output: Option<&str>,
    ) -> Result<(String, Vec<Value>)> {
        let id = self.new_track_id(score, id, name)?;
        let output = output.map(|o| output_key(score, o)).transpose()?.flatten();
        let kind = track.kind();
        let mut edits = match track {
            NewTrack::Instrument(instrument) => self.instrument_rows(&id, instrument)?,
            _ => vec![],
        };
        let before = groups(score)?;
        let mut after = before.clone();
        let siblings = after.entry(output.clone()).or_default();
        let at = at.unwrap_or(siblings.len()).min(siblings.len());
        siblings.insert(at, id.clone());
        edits.extend(regroup(score, &before, &after));
        let mut row = Track::new(kind, name, at as u64);
        row.output = output;
        edits.push(json!({"path":["tracks",id],"value":row}));
        Ok((id, edits))
    }

    /// A new track's ID, `id` or one made from `name`, checked along with
    /// the name and the room for another track.
    fn new_track_id(&self, score: &Value, id: Option<&str>, name: &str) -> Result<String> {
        ensure!(!name.trim().is_empty(), "A track needs a name");
        ensure!(
            track_rows(score)?.len() < TRACKS,
            "A song holds at most {TRACKS} tracks"
        );
        let id = id.map_or_else(|| self.track_id(score, name), str::to_owned);
        ensure!(
            valid_track_id(&id) && !self.track_taken(score, &id),
            "Choose a new track ID"
        );
        Ok(id)
    }

    /// Change a track's or Master's (`master`/`backing`) fields as one edit.
    /// `output` takes a bus or `master`, and refuses anything that isn't a
    /// bus and feedback loops. A bus as output makes the track its last
    /// member; Master puts it on the top level right after the block of the
    /// top-level track it was under. `folded` is for buses. A field set back
    /// to its default is removed.
    pub fn track_edits(&self, score: &Value, id: &str, change: &TrackChange) -> Result<Vec<Value>> {
        let key = master_key(id);
        let master = key == "backing";
        let track = if master {
            None
        } else {
            Some(track_row(score, key)?)
        };
        let row = &score["tracks"][key];
        if master {
            ensure!(
                change.name.is_none()
                    && change.solo.is_none()
                    && change.output.is_none()
                    && change.separator.is_none()
                    && change.cut_self.is_none()
                    && change.cut_by.is_none()
                    && change.swing_mix.is_none(),
                "Master has a fader, pan, mute, color, effects and strip settings, but no name, solo, output, separator, cut groups or swing mix"
            );
        }
        if track.as_ref().is_some_and(|t| t.kind != Kind::Instrument) {
            ensure!(
                change.cut_self.is_none() && change.cut_by.is_none() && change.swing_mix.is_none(),
                "Cut groups and swing mix are for instrument tracks"
            );
        }
        ensure!(
            change.folded.is_none() || track.as_ref().is_some_and(|t| t.kind == Kind::Bus),
            "Only a bus folds"
        );
        let mut edits = vec![];
        // Master's row is optional until its first setting.
        if master && !row.is_object() {
            edits.push(json!({"path":["tracks","backing"],"value":{}}));
        }
        let field = |name: &str| json!(["tracks", key, name]);
        if let Some(name) = &change.name {
            ensure!(!name.trim().is_empty(), "A track needs a name");
            if track.as_ref().is_some_and(|t| t.name != *name) {
                edits.push(put(field("name"), Some(json!(name))));
            }
        }
        if let Some(color) = &change.color {
            if let Some(hex) = color {
                ensure!(valid_color(hex), "Color must be #RRGGBB");
            }
            if row["color"].as_str() != color.as_deref() {
                edits.push(put(field("color"), color.as_ref().map(|c| json!(c))));
            }
        }
        for (name, value, default, low, high) in [
            ("gain", change.gain, 1.0, 0.0, MAX_VOLUME),
            ("pan", change.pan, 0.0, -1.0, 1.0),
            ("stereo_sep", change.stereo_sep, 0.0, -1.0, 1.0),
            ("swing_mix", change.swing_mix, 1.0, 0.0, 1.0),
        ] {
            let Some(value) = value else {
                continue;
            };
            ensure!(
                value.is_finite() && (low..=high).contains(&value),
                "Choose a {} from {low} to {high}",
                name.replace('_', " ")
            );
            let old = row[name].as_f64().unwrap_or(default);
            if old != value {
                edits.push(put(field(name), (value != default).then(|| json!(value))));
            }
        }
        for (name, value, default) in [
            ("mute", change.mute, false),
            ("solo", change.solo, false),
            ("swap_stereo", change.swap_stereo, false),
            ("invert_phase", change.invert_phase, false),
            ("separator", change.separator, false),
            ("folded", change.folded, false),
            ("fx_enabled", change.fx_enabled, true),
        ] {
            let Some(value) = value else {
                continue;
            };
            let old = row[name].as_bool().unwrap_or(default);
            if old != value {
                edits.push(put(field(name), (value != default).then(|| json!(value))));
            }
        }
        if let Some(delay) = change.delay_samples {
            ensure!(
                delay <= MAX_DELAY_SAMPLES,
                "Delay cannot exceed {MAX_DELAY_SAMPLES} samples"
            );
            if row["delay_samples"].as_u64().unwrap_or(0) != u64::from(delay) {
                edits.push(put(
                    field("delay_samples"),
                    (delay != 0).then(|| json!(delay)),
                ));
            }
        }
        for (name, value) in [("cut_self", change.cut_self), ("cut_by", change.cut_by)] {
            let Some(value) = value else {
                continue;
            };
            ensure!(
                value.is_none_or(|g| g >= 1),
                "Cut group must be between 1 and 255"
            );
            if row[name].as_u64() != value.map(u64::from) {
                edits.push(put(field(name), value.map(|g| json!(g))));
            }
        }
        if let (Some(to), Some(track)) = (&change.output, &track) {
            let target = output_key(score, to)?;
            if let Some(bus) = &target {
                ensure!(bus != key, "A track can't output to itself");
                ensure!(
                    !Routes::read(score).would_loop(key, bus),
                    "Routing {} to {} would make a feedback loop",
                    track.name,
                    score["tracks"][bus]["name"].as_str().unwrap_or(bus)
                );
            }
            if track.output != target {
                let before = groups(score)?;
                let mut after = before.clone();
                match &target {
                    Some(bus) => {
                        take(&mut after, key);
                        after.entry(Some(bus.clone())).or_default().push(key.into());
                    }
                    None => leave(&mut after, score, key),
                }
                edits.extend(regroup(score, &before, &after));
            }
        }
        if edits.len() == 1 && edits[0]["path"] == json!(["tracks", "backing"]) {
            edits.clear();
        }
        Ok(edits)
    }

    /// Put a track's or Master's strip back as a new track has it: no
    /// effects, 0 dB, centred, unmuted, unsoloed, flat EQ, no strip DSP,
    /// into Master with no sends. Its kind, name, position, color,
    /// separator, fold, cut groups and swing mix stay. A bus's member goes
    /// to Master as a new output puts it there, right after its group.
    pub fn track_reset_edits(&self, score: &Value, id: &str) -> Result<Vec<Value>> {
        let key = master_key(id);
        if key != "backing" {
            track_row(score, key)?;
        }
        let Some(row) = score["tracks"].get(key).and_then(Value::as_object) else {
            return Ok(vec![]);
        };
        let mut edits = vec![];
        let mut dropped: BTreeSet<String> = row
            .get("effects")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        dropped.extend(
            self.bypassed
                .iter()
                .filter(|(_, (t, _))| t == key)
                .map(|(fx, _)| fx.clone()),
        );
        for fx in &dropped {
            edits.push(json!({"path":["effects",fx]}));
        }
        edits.extend(self.forget_effects(&dropped));
        let keep = [
            "kind",
            "name",
            "position",
            "color",
            "separator",
            "folded",
            "cut_self",
            "cut_by",
            "swing_mix",
        ];
        let mut next: serde_json::Map<String, Value> = row
            .iter()
            .filter(|(k, _)| keep.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if key != "backing" && row.contains_key("output") {
            let before = groups(score)?;
            let mut after = before.clone();
            leave(&mut after, score, key);
            if let Some((_, at)) = locate(&after, key) {
                next.insert("position".into(), json!(at as u64));
            }
            edits.extend(
                regroup(score, &before, &after)
                    .into_iter()
                    .filter(|e| e["path"][1] != key),
            );
        }
        if next != *row {
            edits.push(json!({"path":["tracks",key],"value":next}));
        }
        Ok(edits)
    }

    /// The edits that drop these effects' slot and bypass metadata.
    fn forget_effects(&self, dropped: &BTreeSet<String>) -> Vec<Value> {
        let mut edits = vec![];
        let mut meta = self.fx.clone();
        meta.retain(|k, _| !dropped.contains(k));
        if meta != self.fx {
            edits.push(put_map(json!(["playlist", "fx"]), json!(meta)));
        }
        let mut parked = self.bypassed.clone();
        parked.retain(|k, _| !dropped.contains(k));
        if parked != self.bypassed {
            edits.push(put_map(json!(["playlist", "bypassed"]), json!(parked)));
        }
        edits
    }

    /// Delete a track with its clips (and their notes unless a clip
    /// elsewhere still plays them), its instrument, Sampler, pins and
    /// effects. Sends to it go. A bus's members take its output and its
    /// place, in their order, so they stay inside any group around it.
    /// Takes stay in the song.
    pub fn delete_track_edits(&self, score: &Value, id: &str) -> Result<Vec<Value>> {
        ensure!(master_key(id) != "backing", "Master is always there");
        let order = track_order(score)?;
        ensure!(order.iter().any(|(k, _)| k == id), "Unknown track {id}");
        let mut edits = vec![];
        let gone: BTreeSet<&str> = self
            .placements
            .iter()
            .filter(|(_, p)| p.track == id)
            .map(|(k, _)| k.as_str())
            .collect();
        for clip in &gone {
            edits.push(json!({"path":["playlist","placements",clip]}));
        }
        let patterns: BTreeSet<&str> = gone
            .iter()
            .map(|c| self.placements[*c].pattern.as_str())
            .collect();
        for pattern in patterns {
            if self.clips_of(pattern).all(|c| gone.contains(c)) {
                edits.push(json!({"path":["playlist","patterns",pattern]}));
            }
        }
        for (clip, row) in crate::arrange::rows(score, "clips")? {
            if !generated(clip) && row["track"] == id {
                edits.push(json!({"path":["clips",clip]}));
            }
        }
        if score["instruments"].get(id).is_some() {
            edits.push(json!({"path":["instruments",id]}));
        }
        if self.samplers.contains_key(id) {
            edits.push(json!({"path":["playlist","samplers",id]}));
        }
        if self.panels.contains_key(id) {
            edits.push(json!({"path":["playlist","panels",id]}));
        }
        let track = &order.iter().find(|(k, _)| k == id).unwrap().1;
        let mut dropped: BTreeSet<String> = track.effects.iter().cloned().collect();
        dropped.extend(
            self.bypassed
                .iter()
                .filter(|(_, (t, _))| t == id)
                .map(|(fx, _)| fx.clone()),
        );
        for fx in &dropped {
            edits.push(json!({"path":["effects",fx]}));
        }
        edits.extend(self.forget_effects(&dropped));
        for (other, t) in &order {
            if other != id && t.sends.contains_key(id) {
                let mut sends = t.sends.clone();
                sends.remove(id);
                edits.push(put_map(json!(["tracks", other, "sends"]), json!(sends)));
                if t.pre_sends.iter().any(|p| p == id) {
                    let pre: Vec<&String> = t.pre_sends.iter().filter(|p| *p != id).collect();
                    edits.push(put_map(json!(["tracks", other, "pre_sends"]), json!(pre)));
                }
            }
        }
        let before = groups(score)?;
        let mut after = before.clone();
        let members = after.remove(&Some(id.to_owned())).unwrap_or_default();
        if let Some((parent, at)) = locate(&after, id) {
            if let Some(group) = after.get_mut(&parent) {
                group.splice(at..=at, members);
            }
        }
        edits.extend(regroup(score, &before, &after));
        edits.push(json!({"path":["tracks",id]}));
        Ok(edits)
    }

    /// Copy a track right after it among its siblings, as "Name #2" unless
    /// named: its instrument, effects (under new IDs), mixer settings,
    /// output and sends, and its MIDI and audio clips as independent copies.
    /// A bus's copy has no members, so it isn't folded. Returns the copy's
    /// ID and the edits.
    pub fn clone_track_edits(
        &self,
        score: &Value,
        id: &str,
        new_id: Option<&str>,
        name: Option<&str>,
    ) -> Result<(String, Vec<Value>)> {
        ensure!(master_key(id) != "backing", "Master is always there");
        let order = track_order(score)?;
        let index = order
            .iter()
            .position(|(k, _)| k == id)
            .with_context(|| format!("Unknown track {id}"))?;
        ensure!(order.len() < TRACKS, "A song holds at most {TRACKS} tracks");
        let original = &order[index].1;
        let name = name.map_or_else(
            || copy_name(order.iter().map(|(_, t)| t.name.as_str()), &original.name),
            str::to_owned,
        );
        ensure!(!name.trim().is_empty(), "A track needs a name");
        let new_id = new_id.map_or_else(|| self.track_id(score, &name), str::to_owned);
        ensure!(
            valid_track_id(&new_id) && !self.track_taken(score, &new_id),
            "Choose a new track ID"
        );
        let mut edits = vec![];
        if let Some(spec) = score["instruments"].get(id) {
            edits.push(json!({"path":["instruments",new_id],"value":spec}));
        }
        if let Some(s) = self.samplers.get(id) {
            edits.push(json!({"path":["playlist","samplers",new_id],"value":s}));
        }
        if let Some(panel) = self.panels.get(id) {
            edits.push(json!({"path":["playlist","panels",new_id],"value":panel}));
        }
        // Its effects, playing and bypassed, under new IDs.
        let mut taken: BTreeSet<String> = score["effects"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .chain(self.fx.keys().cloned())
            .collect();
        let mut renamed = BTreeMap::new();
        let parked: Vec<String> = self
            .bypassed
            .iter()
            .filter(|(_, (t, _))| t == id)
            .map(|(fx, _)| fx.clone())
            .collect();
        for fx in original.effects.iter().chain(&parked) {
            let copy = numbered(truncate_id(fx, 80), |k| taken.contains(k));
            taken.insert(copy.clone());
            edits.push(json!({"path":["effects",copy],"value":score["effects"][fx]}));
            renamed.insert(fx.clone(), copy);
        }
        let mut meta = self.fx.clone();
        let mut bypassed = self.bypassed.clone();
        for (fx, copy) in &renamed {
            if let Some(m) = self.fx.get(fx) {
                meta.insert(copy.clone(), *m);
            }
            if let Some((_, at)) = self.bypassed.get(fx) {
                bypassed.insert(copy.clone(), (new_id.clone(), *at));
            }
        }
        if meta != self.fx {
            edits.push(json!({"path":["playlist","fx"],"value":meta}));
        }
        if bypassed != self.bypassed {
            edits.push(json!({"path":["playlist","bypassed"],"value":bypassed}));
        }
        // Its MIDI clips, each with notes of its own.
        let mut clips: Vec<(&String, &Placement)> = self
            .placements
            .iter()
            .filter(|(_, p)| p.track == id)
            .collect();
        clips.sort_by_key(|(k, p)| (p.tick, k.as_str()));
        let mut used: BTreeSet<String> = self
            .patterns
            .keys()
            .chain(self.placements.keys())
            .cloned()
            .collect();
        for (_, place) in clips {
            let copy = (1..)
                .map(|n| format!("{}.{n}", truncate_id(&new_id, 80)))
                .find(|k| !used.contains(k))
                .unwrap();
            used.insert(copy.clone());
            edits.push(
                json!({"path":["playlist","patterns",copy],"value":self.patterns[&place.pattern]}),
            );
            let mut moved = place.clone();
            moved.pattern = copy.clone();
            moved.track = new_id.clone();
            edits.push(json!({"path":["playlist","placements",copy],"value":moved}));
        }
        // Its audio clips.
        let audio: Vec<(&String, &Value)> = crate::arrange::rows(score, "clips")?
            .filter(|(k, row)| !generated(k) && row["track"] == id)
            .collect();
        let mut names: BTreeSet<String> = score["clips"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect();
        for (clip, row) in audio {
            let copy = numbered(truncate_id(clip, 80), |k| names.contains(k));
            names.insert(copy.clone());
            let mut row = row.clone();
            row["track"] = json!(new_id);
            edits.push(json!({"path":["clips",copy],"value":row}));
        }
        // The strip, right after the original among its siblings.
        let before = groups(score)?;
        let mut after = before.clone();
        let (parent, at) = locate(&after, id).with_context(|| format!("Unknown track {id}"))?;
        after
            .entry(parent)
            .or_default()
            .insert(at + 1, new_id.clone());
        let mut row = score["tracks"][id].clone();
        row["name"] = json!(name);
        row["position"] = json!(at as u64 + 1);
        if let Some(fields) = row.as_object_mut() {
            fields.remove("folded");
        }
        if !original.effects.is_empty() {
            row["effects"] = json!(original
                .effects
                .iter()
                .map(|fx| &renamed[fx])
                .collect::<Vec<_>>());
        }
        edits.extend(regroup(score, &before, &after));
        edits.push(json!({"path":["tracks",new_id],"value":row}));
        Ok((new_id, edits))
    }

    /// Group (Ctrl+G): a new bus where the topmost selected track was, among
    /// that track's siblings, holding the selected tracks as its members in
    /// their order top to bottom. The bus outputs where that first track
    /// did, or to Master if that would loop, then right after the block of
    /// the top-level track the first track was under. `name` defaults to
    /// "Bus N". Returns the bus's ID and the edits.
    pub fn group_tracks_edits(
        &self,
        score: &Value,
        tracks: &[String],
        id: Option<&str>,
        name: Option<&str>,
    ) -> Result<(String, Vec<Value>)> {
        ensure!(!tracks.is_empty(), "Select the tracks to group");
        let tree = track_tree(score)?;
        let chosen: BTreeSet<&str> = tracks.iter().map(String::as_str).collect();
        for t in &chosen {
            ensure!(
                tree.iter().any(|row| row.id == *t),
                "Unknown track {t}. Master can't join a group."
            );
        }
        let members: Vec<String> = tree
            .iter()
            .filter(|row| chosen.contains(row.id.as_str()))
            .map(|row| row.id.clone())
            .collect();
        let first = tree.iter().find(|row| row.id == members[0]).unwrap();
        let name = name.map_or_else(|| numbered_name(score, "Bus"), str::to_owned);
        let bus = self.new_track_id(score, id, &name)?;
        let before = groups(score)?;
        let mut after = before.clone();
        // The bus's place: where the first track was, among the siblings
        // that stay.
        let at = before[&first.parent]
            .iter()
            .take_while(|k| **k != first.id)
            .filter(|k| !chosen.contains(k.as_str()))
            .count();
        for group in after.values_mut() {
            group.retain(|k| !chosen.contains(k.as_str()));
        }
        // Its way out, unless that would loop.
        let mut next = score.clone();
        for t in &members {
            next["tracks"][t]["output"] = json!(bus);
        }
        next["tracks"][&bus] = json!({"kind":"bus","name":name,"position":0});
        let mut output = first.parent.clone();
        if let Some(out) = &output {
            next["tracks"][&bus]["output"] = json!(out);
            if Routes::read(&next).order().is_err() {
                output = None;
            }
        }
        if output == first.parent {
            after
                .entry(output.clone())
                .or_default()
                .insert(at, bus.clone());
        } else {
            let top = top_track(score, &first.id);
            let group = after.entry(None).or_default();
            let i = group
                .iter()
                .position(|k| *k == top)
                .map_or(group.len(), |i| i + 1);
            group.insert(i, bus.clone());
        }
        after.insert(Some(bus.clone()), members);
        let mut edits = regroup(score, &before, &after);
        let (_, position) = locate(&after, &bus).unwrap();
        let mut row = Track::new(Kind::Bus, &name, position as u64);
        row.output = output;
        edits.push(json!({"path":["tracks",bus],"value":row}));
        Ok((bus, edits))
    }

    /// Replace an instrument track's instrument. Its clips, mixer and
    /// effects stay, and its old pins go.
    pub fn instrument_edits(
        &self,
        score: &Value,
        track: &str,
        instrument: Instrument,
    ) -> Result<Vec<Value>> {
        let t = track_row(score, track)?;
        ensure!(
            t.kind == Kind::Instrument,
            "Instruments go on instrument tracks"
        );
        let sampler = matches!(instrument, Instrument::Sampler { .. });
        let new = self.instrument_rows(track, instrument)?;
        let old_spec = score["instruments"].get(track);
        let old_sampler = self.samplers.get(track).map(|s| json!(s));
        if (sampler && old_sampler.as_ref() == Some(&new[0]["value"]))
            || (!sampler && old_spec == Some(&new[0]["value"]))
        {
            return Ok(vec![]);
        }
        let mut edits = vec![];
        if sampler && old_spec.is_some() {
            edits.push(json!({"path":["instruments",track]}));
        }
        if !sampler && old_sampler.is_some() {
            edits.push(json!({"path":["playlist","samplers",track]}));
        }
        if self.panels.contains_key(track) {
            edits.push(json!({"path":["playlist","panels",track]}));
        }
        edits.extend(new);
        Ok(edits)
    }

    /// Load a take into a Sampler track's Sampler. Add the take itself in the
    /// same edit.
    pub fn sample_edits(
        &self,
        track: &str,
        take: &str,
        frames: u64,
        rate: Option<u32>,
    ) -> Result<Vec<Value>> {
        let s = self.samplers.get(track).context("Choose a Sampler track")?;
        ensure!(frames > 0 && !take.is_empty(), "A sample needs a length");
        ensure!(
            rate.is_none_or(|r| (1..=384_000).contains(&r)),
            "A sample rate must be between 1 and 384000 Hz"
        );
        let field = |name: &str| json!(["playlist", "samplers", track, name]);
        let mut edits = vec![];
        if s.take.as_deref() != Some(take) {
            edits.push(put(field("take"), Some(json!(take))));
        }
        if s.frames != frames {
            edits.push(put(field("frames"), Some(json!(frames))));
        }
        if s.rate != rate {
            edits.push(put(field("rate"), rate.map(|r| json!(r))));
        }
        if s.start != 0 {
            edits.push(put(field("start"), None));
        }
        if s.length.is_some() {
            edits.push(put(field("length"), None));
        }
        if s.normalize_gain != 1.0 {
            edits.push(put(field("normalize_gain"), None));
        }
        Ok(edits)
    }

    /// Set a Sampler track's Sampler settings (trim, pitch, reverse,
    /// normalize, swap, polarity) as one edit.
    pub fn sampler_edits(&self, track: &str, next: &Sampler) -> Result<Vec<Value>> {
        let old = self.samplers.get(track).context("Choose a Sampler track")?;
        Ok(if next == old {
            vec![]
        } else {
            vec![json!({"path":["playlist","samplers",track],"value":next})]
        })
    }

    /// A new empty MIDI clip on an instrument track, with notes of its own
    /// (a pattern under the clip's ID). Without a `length` it is one bar
    /// long and grows with its notes. `name` defaults to the track's name.
    /// Returns the clip's ID and the edits.
    pub fn add_clip_edits(
        &self,
        score: &Value,
        id: Option<&str>,
        track: &str,
        tick: u64,
        length: Option<u64>,
        name: Option<&str>,
    ) -> Result<(String, Vec<Value>)> {
        let t = track_row(score, track)?;
        ensure!(
            t.kind == Kind::Instrument,
            "MIDI clips go on instrument tracks"
        );
        ensure!(length.is_none_or(|l| l > 0), "A clip needs a length");
        let id = id.map_or_else(|| self.clip_id(track), str::to_owned);
        self.fresh(&id)?;
        let name = name.unwrap_or(&t.name);
        ensure!(!name.trim().is_empty(), "A clip needs a name");
        let pattern = Pattern {
            name: name.into(),
            events: BTreeMap::new(),
            color: None,
        };
        let place = Placement {
            pattern: id.clone(),
            tick,
            track: track.into(),
            length,
            ..Default::default()
        };
        Ok((
            id.clone(),
            vec![
                json!({"path":["playlist","patterns",id],"value":pattern}),
                json!({"path":["playlist","placements",id],"value":place}),
            ],
        ))
    }

    /// Add, change and remove notes of a clip as one edit. Its linked
    /// copies play them too.
    pub fn note_edits(
        &self,
        clip: &str,
        set: &BTreeMap<String, Note>,
        remove: &[String],
    ) -> Result<Vec<Value>> {
        let pattern = &self.placement(clip)?.pattern;
        let p = self.pattern(pattern)?;
        let mut edits = vec![];
        for (event, note) in set {
            ensure!(
                valid_id(event) && !remove.contains(event),
                "Invalid note ID {event}"
            );
            ensure!(note.valid(), "Invalid note {event}");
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

    /// Rename or recolor a clip. Its linked copies show the same.
    pub fn clip_edits(
        &self,
        clip: &str,
        name: Option<&str>,
        color: Option<Option<&str>>,
    ) -> Result<Vec<Value>> {
        let pattern = &self.placement(clip)?.pattern;
        let p = self.pattern(pattern)?;
        let mut edits = vec![];
        if let Some(name) = name {
            ensure!(!name.trim().is_empty(), "A clip needs a name");
            if p.name != name {
                edits.push(json!({"path":["playlist","patterns",pattern,"name"],"value":name}));
            }
        }
        if let Some(color) = color {
            if let Some(hex) = color {
                ensure!(valid_color(hex), "Color must be #RRGGBB");
            }
            if p.color.as_deref() != color {
                edits.push(put(
                    json!(["playlist", "patterns", pattern, "color"]),
                    color.map(|c| json!(c)),
                ));
            }
        }
        Ok(edits)
    }

    /// A copy of a clip at `tick` (default right after its end) on `track`
    /// (default the same; an instrument track). Independent with notes of
    /// its own, or a linked copy sharing them when `linked`. Returns the
    /// copy's ID and the edits.
    #[allow(clippy::too_many_arguments)]
    pub fn duplicate_clip_edits(
        &self,
        score: &Value,
        clip: &str,
        id: Option<&str>,
        tick: Option<u64>,
        track: Option<&str>,
        linked: bool,
        bar: u64,
    ) -> Result<(String, Vec<Value>)> {
        let place = self.placement(clip)?;
        let p = self.pattern(&place.pattern)?;
        let track = track.unwrap_or(&place.track);
        ensure!(
            track_row(score, track).is_ok_and(|t| t.kind == Kind::Instrument),
            "MIDI clips go on instrument tracks"
        );
        let tick = match tick {
            Some(tick) => tick,
            None => place
                .tick
                .checked_add(place.span_ticks(p, bar))
                .context("That clip ends past the song")?,
        };
        let id = id.map_or_else(|| self.clip_id(track), str::to_owned);
        self.fresh(&id)?;
        let mut copy = place.clone();
        copy.tick = tick;
        copy.track = track.into();
        let mut edits = vec![];
        if !linked {
            edits.push(json!({"path":["playlist","patterns",id],"value":p}));
            copy.pattern = id.clone();
        }
        edits.push(json!({"path":["playlist","placements",id],"value":copy}));
        Ok((id, edits))
    }

    /// Unlink: a linked clip gets its own copy of its notes, under `id`
    /// (default the clip's ID when free, else numbered from it). Refuses a
    /// clip that isn't linked. Returns the new pattern's ID and the edits.
    pub fn unlink_clip_edits(&self, clip: &str, id: Option<&str>) -> Result<(String, Vec<Value>)> {
        let place = self.placement(clip)?;
        ensure!(self.linked(clip), "This clip isn't linked");
        let id = id.map_or_else(
            || {
                let taken = |k: &str| {
                    self.patterns.contains_key(k) || (k != clip && self.placements.contains_key(k))
                };
                if !taken(clip) {
                    clip.to_owned()
                } else {
                    numbered(truncate_id(clip, 80), taken)
                }
            },
            str::to_owned,
        );
        ensure!(
            valid_id(&id)
                && !generated(&id)
                && !self.patterns.contains_key(&id)
                && (id == clip || !self.placements.contains_key(&id)),
            "Choose a new ID"
        );
        let copy = self.pattern(&place.pattern)?;
        Ok((
            id.clone(),
            vec![
                json!({"path":["playlist","patterns",id],"value":copy}),
                json!({"path":["playlist","placements",clip,"pattern"],"value":id}),
            ],
        ))
    }

    /// Move a clip in time, to another instrument track, or both.
    pub fn move_clip_edits(
        &self,
        score: &Value,
        clip: &str,
        tick: Option<u64>,
        track: Option<&str>,
    ) -> Result<Vec<Value>> {
        let place = self.placement(clip)?;
        let mut moved = place.clone();
        if let Some(tick) = tick {
            moved.tick = tick;
        }
        if let Some(track) = track {
            ensure!(
                track_row(score, track).is_ok_and(|t| t.kind == Kind::Instrument),
                "MIDI clips go on instrument tracks"
            );
            moved.track = track.into();
        }
        Ok(if moved == *place {
            vec![]
        } else {
            vec![json!({"path":["playlist","placements",clip],"value":moved})]
        })
    }

    /// Delete a clip, and its notes unless a linked copy still plays them.
    pub fn delete_clip_edits(&self, clip: &str) -> Result<Vec<Value>> {
        let place = self.placement(clip)?;
        let mut edits = vec![json!({"path":["playlist","placements",clip]})];
        if !self.linked(clip) {
            edits.push(json!({"path":["playlist","patterns",place.pattern]}));
        }
        Ok(edits)
    }

    /// Trims a clip's `tick`, `offset`, and optional `length`.
    pub fn trim_clip_edits(
        &self,
        clip: &str,
        tick: u64,
        offset: u64,
        length: Option<u64>,
    ) -> Result<Vec<Value>> {
        let place = self.placement(clip)?;
        ensure!(length.is_none_or(|l| l > 0), "Clip length must be positive");
        let mut next = place.clone();
        next.tick = tick;
        next.offset = offset;
        next.length = length;
        Ok(if next == *place {
            vec![]
        } else {
            vec![json!({"path":["playlist","placements",clip],"value":next})]
        })
    }

    /// Slice a clip at absolute tick `at` into two independent clips: the
    /// left keeps the clip, the right is a new clip `right` (default
    /// `{track}.{n}`) with its own copy of the notes. Returns the right
    /// clip's ID and the edits.
    pub fn slice_clip_edits(
        &self,
        clip: &str,
        bar: u64,
        at: u64,
        right: Option<&str>,
    ) -> Result<(String, Vec<Value>)> {
        let place = self.placement(clip)?;
        let p = self.pattern(&place.pattern)?;
        let span = place.span_ticks(p, bar);
        ensure!(
            at > place.tick && at < place.tick.saturating_add(span),
            "Slice point must lie inside the clip"
        );
        let right_id = right.map_or_else(|| self.clip_id(&place.track), str::to_owned);
        self.fresh(&right_id)?;
        let left_len = at - place.tick;
        let right_len = span - left_len;
        let mut left = place.clone();
        left.length = Some(left_len);
        let right = Placement {
            pattern: right_id.clone(),
            tick: at,
            track: place.track.clone(),
            offset: place.offset.saturating_add(left_len),
            length: Some(right_len),
            mute: place.mute,
            group: place.group.clone(),
        };
        Ok((
            right_id.clone(),
            vec![
                json!({"path":["playlist","placements",clip],"value":left}),
                json!({"path":["playlist","patterns",right_id],"value":p}),
                json!({"path":["playlist","placements",right_id],"value":right}),
            ],
        ))
    }

    /// Mutes or unmutes a single clip.
    pub fn mute_clip_edits(&self, clip: &str, mute: bool) -> Result<Vec<Value>> {
        let place = self.placement(clip)?;
        if place.mute == mute {
            return Ok(vec![]);
        }
        Ok(vec![put(
            json!(["playlist", "placements", clip, "mute"]),
            mute.then_some(json!(true)),
        )])
    }

    /// Slips a clip's internal `offset` by `delta_ticks` while keeping its
    /// Playlist position and length fixed.
    pub fn slip_clip_edits(&self, clip: &str, bar: u64, delta_ticks: i64) -> Result<Vec<Value>> {
        let place = self.placement(clip)?;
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
            vec![json!({"path":["playlist","placements",clip],"value":next})]
        })
    }

    /// Put MIDI clips and audio clips in a clip group, or out of every
    /// group when `group` is `None`.
    pub fn group_clips_edits(
        &self,
        score: &Value,
        clips: &[String],
        audio: &[String],
        group: Option<&str>,
    ) -> Result<Vec<Value>> {
        ensure!(
            !clips.is_empty() || !audio.is_empty(),
            "Choose clips to group or ungroup"
        );
        if let Some(g) = group {
            ensure!(!g.trim().is_empty(), "A group needs a name");
        }
        let mut edits = vec![];
        for id in clips {
            let place = self.placement(id)?;
            if place.group.as_deref() != group {
                edits.push(put(
                    json!(["playlist", "placements", id, "group"]),
                    group.map(|g| json!(g)),
                ));
            }
        }
        for id in audio {
            let clip = score["clips"]
                .get(id)
                .filter(|_| !generated(id))
                .context("Unknown audio clip")?;
            if clip["group"].as_str() != group {
                edits.push(put(json!(["clips", id, "group"]), group.map(|g| json!(g))));
            }
        }
        Ok(edits)
    }

    /// Merge (Ctrl+J) clips on one track into one new independent clip
    /// spanning them, named after the first. Muted clips add no notes.
    /// Merged clips go, and their notes unless a clip elsewhere still plays
    /// them. Returns the new clip's ID and the edits.
    pub fn merge_clips_edits(
        &self,
        clips: &[String],
        bar: u64,
        id: Option<&str>,
    ) -> Result<(String, Vec<Value>)> {
        ensure!(!clips.is_empty(), "Select clips to merge");
        let chosen: BTreeSet<&str> = clips.iter().map(String::as_str).collect();
        let mut items = chosen
            .iter()
            .map(|id| {
                let place = self.placement(id)?;
                Ok((*id, place, self.pattern(&place.pattern)?))
            })
            .collect::<Result<Vec<_>>>()?;
        let track = items[0].1.track.clone();
        ensure!(
            items.iter().all(|(_, place, _)| place.track == track),
            "Choose clips on one track to merge"
        );
        items.sort_by_key(|(id, place, _)| (place.tick, *id));
        let id = id.map_or_else(|| self.clip_id(&track), str::to_owned);
        self.fresh(&id)?;
        let start = items[0].1.tick;
        let end = items
            .iter()
            .map(|(_, place, p)| place.tick.saturating_add(place.span_ticks(p, bar)))
            .max()
            .unwrap();
        let total = end.saturating_sub(start).max(1);
        let mut events = BTreeMap::new();
        for (_, place, p) in &items {
            if place.mute {
                continue;
            }
            let span = place.span_ticks(p, bar);
            let window = place.offset.saturating_add(span);
            let shift = place.tick - start;
            for n in p.events.values() {
                if n.tick < place.offset || n.tick >= window {
                    continue;
                }
                let mut copy = n.clone();
                copy.tick = shift.saturating_add(n.tick - place.offset);
                copy.duration = n.duration.min(window - n.tick);
                events.insert(format!("n{}", events.len()), copy);
            }
        }
        let first = items[0].2;
        let merged = Pattern {
            name: first.name.clone(),
            events,
            color: first.color.clone(),
        };
        let auto = merged.length(bar);
        let place = Placement {
            pattern: id.clone(),
            tick: start,
            track,
            length: (total != auto).then_some(total),
            ..Default::default()
        };
        let mut edits: Vec<Value> = items
            .iter()
            .map(|(clip, _, _)| json!({"path":["playlist","placements",clip]}))
            .collect();
        let patterns: BTreeSet<&str> = items
            .iter()
            .map(|(_, place, _)| place.pattern.as_str())
            .collect();
        for pattern in patterns {
            if self.clips_of(pattern).all(|c| chosen.contains(c)) {
                edits.push(json!({"path":["playlist","patterns",pattern]}));
            }
        }
        edits.push(json!({"path":["playlist","patterns",id],"value":merged}));
        edits.push(json!({"path":["playlist","placements",id],"value":place}));
        Ok((id, edits))
    }

    /// An audio clip of `take` on audio track `track` over `span` (frames or
    /// beats, as score spans). Add the take in the same edit.
    pub fn audio_clip_edits(
        &self,
        score: &Value,
        id: &str,
        track: &str,
        take: &str,
        span: Value,
    ) -> Result<Vec<Value>> {
        ensure!(
            track_row(score, track).is_ok_and(|t| t.kind == Kind::Audio),
            "Audio clips go on audio tracks"
        );
        ensure!(
            valid_id(id) && !generated(id) && score["clips"].get(id).is_none(),
            "Choose a new clip ID"
        );
        Ok(vec![
            json!({"path":["clips",id],"value":{"take":take,"span":span,"track":track}}),
        ])
    }

    /// Return a bypassed effect to its old slot on the same track.
    /// Connecting elsewhere is an explicit move to the end of the chain.
    pub fn route_effect(
        &self,
        track: &str,
        effects: &[String],
        id: &str,
        connected: bool,
    ) -> Result<Vec<Value>> {
        let track = master_key(track);
        let mut order = effects.to_vec();
        let mut slots = self.bypassed.clone();
        let pos = order.iter().position(|e| e == id);
        if connected {
            ensure!(pos.is_none(), "Effect already connected");
            let i = slots
                .remove(id)
                .filter(|(t, _)| t == track)
                .map_or(order.len(), |(_, i)| i.min(order.len()));
            order.insert(i, id.into());
        } else {
            let i = pos.context("Effect is not on this track")?;
            order.remove(i);
            slots.insert(id.into(), (track.into(), i));
        }
        let mut edits = vec![json!({"path":["tracks",track,"effects"],"value":order})];
        if slots != self.bypassed {
            edits.push(put_map(json!(["playlist", "bypassed"]), json!(slots)));
        }
        Ok(edits)
    }

    /// The row an effect goes on: a track's, or Master's, created if absent.
    fn strip(score: &Value, track: &str) -> Result<Vec<Value>> {
        if track == "backing" {
            return Ok(if score["tracks"]["backing"].is_object() {
                vec![]
            } else {
                vec![json!({"path":["tracks","backing"],"value":{}})]
            });
        }
        ensure!(
            score["tracks"].get(track).is_some(),
            "Unknown track {track}"
        );
        Ok(vec![])
    }

    /// Places a new effect `id` with declaration `spec` on a track's or
    /// Master's strip, in an exact fixed slot (`0..FX_SLOTS`) or the first
    /// free slot when `slot` is `None`.
    pub fn place_effect_edits(
        &self,
        score: &Value,
        track: &str,
        id: &str,
        spec: Value,
        slot: Option<usize>,
    ) -> Result<(usize, Vec<Value>)> {
        let track = master_key(track);
        ensure!(
            valid_id(id) && score["effects"].get(id).is_none() && !self.fx.contains_key(id),
            "Choose a new effect ID"
        );
        let mut edits = Self::strip(score, track)?;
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
                .context("All FX slots on this track are full")?,
        };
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
        let track = master_key(track);
        ensure!(slot < FX_SLOTS, "Choose an FX slot from 1 to {FX_SLOTS}");
        ensure!(
            valid_id(new_id)
                && score["effects"].get(new_id).is_none()
                && !self.fx.contains_key(new_id),
            "Choose a new effect ID"
        );
        let mut edits = Self::strip(score, track)?;
        let mut slots = resolve_slots(score, &self.bypassed, &self.fx, track);
        let old = slots[slot].take();
        let (on, mix) = old.as_ref().map_or((true, 1.0), |(_, on, mix)| (*on, *mix));
        edits.push(json!({"path":["effects",new_id],"value":spec}));
        slots[slot] = Some((new_id.to_owned(), on, mix));
        let mut old_fx = self.fx.clone();
        if let Some((old_id, _, _)) = old {
            old_fx.remove(&old_id);
            edits.push(json!({"path":["effects",old_id]}));
        }
        edits.extend(commit_slots_edits(track, &slots, &self.bypassed, &old_fx));
        // Removed effect metadata goes even when the commit kept the map.
        if old_fx != self.fx && !edits.iter().any(|e| e["path"] == json!(["playlist", "fx"])) {
            edits.push(put_map(json!(["playlist", "fx"]), json!(old_fx)));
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
        let track = master_key(track);
        ensure!(
            track == "backing" || score["tracks"].get(track).is_some(),
            "Unknown track {track}"
        );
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
        let track = master_key(track);
        ensure!(
            track == "backing" || score["tracks"].get(track).is_some(),
            "Unknown track {track}"
        );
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
            edits.push(put_map(json!(["playlist", "fx"]), json!(cleaned)));
        }
        edits.push(json!({"path":["effects",old_id]}));
        Ok(edits)
    }

    /// Set an effect's wet/dry mix (`0..=1`, 1 fully wet) wherever it sits,
    /// keeping its slot.
    pub fn effect_mix_edits(&self, score: &Value, effect: &str, mix: f64) -> Result<Vec<Value>> {
        ensure!(
            score["effects"].get(effect).is_some(),
            "Unknown effect {effect}"
        );
        ensure!(
            mix.is_finite() && (0.0..=1.0).contains(&mix),
            "Choose an FX mix from 0 to 1"
        );
        let mut fx = self.fx.clone();
        match fx.get_mut(effect) {
            Some(meta) if meta.mix == mix => return Ok(vec![]),
            Some(meta) => meta.mix = mix,
            None => {
                let slot = score["tracks"]
                    .as_object()
                    .into_iter()
                    .flat_map(|m| m.keys())
                    .map(String::as_str)
                    .chain(["backing"])
                    .find_map(|track| {
                        resolve_slots(score, &self.bypassed, &self.fx, track)
                            .iter()
                            .position(|s| s.as_ref().is_some_and(|(id, _, _)| id == effect))
                    })
                    .with_context(|| format!("Effect {effect} is on no track"))?;
                fx.insert(
                    effect.to_owned(),
                    FxMeta {
                        slot: slot as u8,
                        mix,
                    },
                );
            }
        }
        Ok(vec![json!({"path":["playlist","fx"],"value":fx})])
    }

    /// Toggles bypass on the effect in fixed `slot` (`0..FX_SLOTS`).
    pub fn toggle_effect_slot_edits(
        &self,
        score: &Value,
        track: &str,
        slot: usize,
        enabled: Option<bool>,
    ) -> Result<Vec<Value>> {
        let track = master_key(track);
        ensure!(
            track == "backing" || score["tracks"].get(track).is_some(),
            "Unknown track {track}"
        );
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
        let mut parked_at = BTreeSet::new();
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

    pub(crate) fn validate(&self, score: &Value) -> Result<()> {
        ensure!(
            self.swing.is_finite() && (0.0..=1.0).contains(&self.swing),
            "Main swing must be between 0 and 1"
        );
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
        let tracks = track_rows(score)?;
        ensure!(
            tracks.len() <= TRACKS,
            "A song holds at most {TRACKS} tracks"
        );
        let bus = |id: &str| tracks.get(id).is_some_and(|t| t.kind == Kind::Bus);
        // Each position counts among the tracks with the same output.
        let mut positions = BTreeMap::new();
        for (id, t) in &tracks {
            ensure!(valid_track_id(id), "Choose another track ID than {id}");
            ensure!(!t.name.trim().is_empty(), "Track {id} needs a name");
            if let Some(other) = positions.insert((t.output.as_deref(), t.position), id) {
                bail!("Tracks {other} and {id} share position {}", t.position);
            }
            ensure!(!t.folded || t.kind == Kind::Bus, "Only a bus folds ({id})");
            validate_track_dsp(score, id, &score["tracks"][id])?;
            ensure!(
                t.gain.is_finite()
                    && (0.0..=MAX_VOLUME).contains(&t.gain)
                    && t.pan.is_finite()
                    && t.pan.abs() <= 1.,
                "Track {id} needs a gain from 0 to {MAX_VOLUME} and a pan from -1 to 1"
            );
            ensure!(
                t.cut_self.is_none_or(|g| g >= 1) && t.cut_by.is_none_or(|g| g >= 1),
                "Track {id} cut groups must be between 1 and 255"
            );
            ensure!(
                t.swing_mix.is_finite() && (0.0..=1.0).contains(&t.swing_mix),
                "Track {id} swing mix must be between 0 and 1"
            );
            let instrument = score["instruments"].get(id).is_some();
            let sampler = self.samplers.contains_key(id);
            if t.kind == Kind::Instrument {
                ensure!(
                    instrument != sampler,
                    "Instrument track {id} needs one instrument or Sampler"
                );
            } else {
                ensure!(
                    !instrument
                        && !sampler
                        && t.cut_self.is_none()
                        && t.cut_by.is_none()
                        && score["tracks"][id].get("swing_mix").is_none(),
                    "Only an instrument track has an instrument, cut groups or swing mix ({id})"
                );
            }
            if let Some(out) = &t.output {
                ensure!(out != id, "Track {id} can't output to itself");
                ensure!(bus(out), "Track {id} outputs to {out}, which isn't a bus");
            }
            for (to, gain) in &t.sends {
                ensure!(to != id, "Track {id} can't send to itself");
                ensure!(bus(to), "Track {id} sends to {to}, which isn't a bus");
                ensure!(
                    gain.is_finite() && (0.0..=MAX_VOLUME).contains(gain),
                    "Track {id} needs a send level from 0 to {MAX_VOLUME}"
                );
            }
            let mut pre = BTreeSet::new();
            for to in &t.pre_sends {
                ensure!(
                    t.sends.contains_key(to) && pre.insert(to),
                    "Track {id} has a pre-fader tap on a send to {to} it doesn't have"
                );
            }
        }
        if let Some(row) = score["tracks"].get("backing") {
            for field in object(row)?.keys() {
                ensure!(
                    MASTER_FIELDS.contains(&field.as_str()),
                    "Master has no {field}"
                );
            }
            validate_track_dsp(score, "backing", row)?;
            let number = |k: &str, default: f64| row.get(k).map_or(Some(default), Value::as_f64);
            ensure!(
                number("gain", 1.).is_some_and(|g| g.is_finite() && (0.0..=MAX_VOLUME).contains(&g))
                    && number("pan", 0.).is_some_and(|p| p.is_finite() && p.abs() <= 1.)
                    && row.get("mute").is_none_or(Value::is_boolean),
                "Master needs a gain from 0 to {MAX_VOLUME}, a pan from -1 to 1 and a mute on or off"
            );
        }
        Routes::read(score).order()?;
        let mut active_fx = BTreeSet::new();
        let mut slot_counts: BTreeMap<&str, usize> = BTreeMap::new();
        for (id, t) in &tracks {
            for fx in &t.effects {
                ensure!(
                    score["effects"].get(fx).is_some() && active_fx.insert(fx.as_str()),
                    "Track {id} references unknown or duplicate effect {fx}"
                );
            }
            slot_counts.insert(id.as_str(), t.effects.len());
        }
        if let Some(row) = score["tracks"].get("backing") {
            let mut n = 0usize;
            for fx in crate::arrange::names(row, "effects")? {
                ensure!(
                    score["effects"].get(fx).is_some() && active_fx.insert(fx),
                    "Master references unknown or duplicate effect {fx}"
                );
                n += 1;
            }
            slot_counts.insert("backing", n);
        }
        for (fx, (track, _)) in &self.bypassed {
            ensure!(
                score["effects"].get(fx).is_some(),
                "Bypassed effect {fx} is missing from effects"
            );
            ensure!(
                track == "backing" || tracks.contains_key(track),
                "Bypassed effect {fx} references unknown track {track}"
            );
            ensure!(
                !active_fx.contains(fx.as_str()),
                "Effect {fx} cannot be both active and bypassed"
            );
            *slot_counts.entry(track.as_str()).or_default() += 1;
        }
        for (track, count) in slot_counts {
            ensure!(
                count <= FX_SLOTS,
                "Track {track} holds at most {FX_SLOTS} effects"
            );
        }
        for (id, _) in crate::arrange::rows(score, "instruments")? {
            ensure!(
                tracks.get(id).is_some_and(|t| t.kind == Kind::Instrument),
                "Instrument {id} needs an instrument track of its own"
            );
        }
        for id in self.samplers.keys() {
            ensure!(
                tracks.get(id).is_some_and(|t| t.kind == Kind::Instrument),
                "Sampler {id} needs an instrument track of its own"
            );
        }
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
        for (id, s) in &self.samplers {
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
                "Clip notes {id} need a name"
            );
            ensure!(
                p.color.as_deref().is_none_or(valid_color),
                "Clip {id} color must be #RRGGBB"
            );
            for (key, note) in &p.events {
                ensure!(valid_id(key) && note.valid(), "Invalid note {key} in {id}");
            }
        }
        for (id, place) in &self.placements {
            ensure!(
                valid_id(id) && !generated(id) && self.patterns.contains_key(&place.pattern),
                "Clip {id} plays unknown notes {}",
                place.pattern
            );
            ensure!(
                tracks
                    .get(&place.track)
                    .is_some_and(|t| t.kind == Kind::Instrument),
                "Clip {id} needs an instrument track, not {}",
                place.track
            );
            ensure!(
                place.length.is_none_or(|l| l > 0),
                "Clip {id} length must be positive"
            );
            ensure!(
                place.group.as_deref().is_none_or(|g| !g.trim().is_empty()),
                "Clip {id} group cannot be empty"
            );
        }
        for (id, clip) in crate::arrange::rows(score, "clips")? {
            if generated(id) {
                continue;
            }
            let track = clip["track"].as_str().unwrap_or("");
            ensure!(
                tracks.get(track).is_some_and(|t| t.kind == Kind::Audio),
                "Audio clip {id} needs an audio track"
            );
        }
        for label in self.markers.keys() {
            ensure!(!label.trim().is_empty(), "Invalid marker {label}");
        }
        Ok(())
    }
}

/// Solo exactly `tracks`, clearing every other solo. An empty set clears
/// every solo. Master has no solo.
pub fn solo_edits(score: &Value, tracks: &BTreeSet<String>) -> Result<Vec<Value>> {
    let rows = track_rows(score)?;
    for id in tracks {
        ensure!(master_key(id) != "backing", "Master has no solo");
        ensure!(rows.contains_key(id), "Unknown track {id}");
    }
    Ok(rows
        .iter()
        .filter(|(id, t)| t.solo != tracks.contains(*id))
        .map(|(id, t)| {
            put(
                json!(["tracks", id, "solo"]),
                (!t.solo).then_some(json!(true)),
            )
        })
        .collect())
}

/// Move a track, a bus with all its members, so that it lands on row `to`
/// (0-based, the end past the last) of the other rows top to bottom. It
/// joins the bus of the track it lands before, a place inside that bus's
/// block, and outputs to Master on the top level and at the end. Refuses
/// feedback loops. The siblings it leaves and joins close up or make room.
pub fn move_track_edits(score: &Value, id: &str, to: usize) -> Result<Vec<Value>> {
    let tree = track_tree(score)?;
    let from = tree
        .iter()
        .position(|row| row.id == id)
        .with_context(|| format!("Unknown track {id}"))?;
    let depth = tree[from].depth;
    let end = tree[from + 1..]
        .iter()
        .position(|row| row.depth <= depth)
        .map_or(tree.len(), |n| from + 1 + n);
    let rest: Vec<&TreeRow> = tree[..from].iter().chain(&tree[end..]).collect();
    let next = rest.get(to.min(rest.len()));
    let parent = next.and_then(|row| row.parent.clone());
    if let Some(bus) = &parent {
        ensure!(
            !Routes::read(score).would_loop(id, bus),
            "Moving {} into {} would make a feedback loop",
            tree[from].track.name,
            score["tracks"][bus]["name"].as_str().unwrap_or(bus)
        );
    }
    let before = groups(score)?;
    let mut after = before.clone();
    take(&mut after, id);
    let group = after.entry(parent).or_default();
    let at = next
        .and_then(|row| group.iter().position(|k| *k == row.id))
        .unwrap_or(group.len());
    group.insert(at, id.to_owned());
    Ok(regroup(score, &before, &after))
}

/// Add a send from a track or bus to bus `to` (at 0 dB unless `gain` says),
/// change its level or its pre-fader switch, or `remove` it. Refuses
/// Master, non-buses and feedback loops.
pub fn send_edits(
    score: &Value,
    track: &str,
    to: &str,
    gain: Option<f64>,
    pre: Option<bool>,
    remove: bool,
) -> Result<Vec<Value>> {
    let key = master_key(track);
    ensure!(key != "backing", "Master has no sends");
    let row = track_row(score, key)?;
    let to = master_key(to);
    ensure!(
        to != "backing",
        "Sends go to buses. Master takes every track's output."
    );
    let dst = track_row(score, to)
        .ok()
        .filter(|t| t.kind == Kind::Bus)
        .with_context(|| format!("{to} isn't a bus. Sends go to buses."))?;
    ensure!(to != key, "A track can't send to itself");
    let mut sends = row.sends.clone();
    let mut taps: BTreeSet<String> = row.pre_sends.iter().cloned().collect();
    if remove {
        if sends.remove(to).is_none() {
            return Ok(vec![]);
        }
        taps.remove(to);
    } else {
        if !sends.contains_key(to) {
            ensure!(
                !Routes::read(score).would_loop(key, to),
                "Sending {} to {} would make a feedback loop",
                row.name,
                dst.name
            );
        }
        let gain = gain.unwrap_or_else(|| sends.get(to).copied().unwrap_or(1.0));
        ensure!(
            gain.is_finite() && (0.0..=MAX_VOLUME).contains(&gain),
            "Choose a send level from 0 to {MAX_VOLUME}"
        );
        sends.insert(to.to_owned(), gain);
        match pre {
            Some(true) => {
                taps.insert(to.to_owned());
            }
            Some(false) => {
                taps.remove(to);
            }
            None => {}
        }
    }
    let mut edits = vec![];
    if sends != row.sends {
        edits.push(put_map(json!(["tracks", key, "sends"]), json!(sends)));
    }
    if taps != row.pre_sends.iter().cloned().collect::<BTreeSet<_>>() {
        edits.push(put_map(json!(["tracks", key, "pre_sends"]), json!(taps)));
    }
    Ok(edits)
}

/// Change a track's or Master's 3-band EQ: all bands, one band's fields,
/// or flat again with `reset`. Flat bands remove the `eq` field.
pub fn track_eq_edits(score: &Value, track: &str, change: &EqChange) -> Result<Vec<Value>> {
    let key = master_key(track);
    ensure!(
        key == "backing" || track_row(score, key).is_ok(),
        "Unknown track {track}"
    );
    let row = &score["tracks"][key];
    if change.reset {
        return Ok(if row.get("eq").is_some() {
            vec![json!({"path":["tracks",key,"eq"]})]
        } else {
            vec![]
        });
    }
    let current = track_eq(row)?;
    let mut bands = change.eq.unwrap_or(current);
    match change.band {
        Some(i) => {
            ensure!(i < 3, "Choose EQ band 0, 1 or 2");
            if let Some(db) = change.db {
                bands[i].db = db;
            }
            if let Some(hz) = change.hz {
                bands[i].hz = hz;
            }
            if let Some(width) = change.width {
                bands[i].width = width;
            }
        }
        None => ensure!(
            change.db.is_none() && change.hz.is_none() && change.width.is_none(),
            "Choose an EQ band"
        ),
    }
    ensure!(bands.iter().all(EqBand::valid), "EQ parameter out of range");
    Ok(if bands == current {
        vec![]
    } else if bands == EqBand::defaults() {
        vec![json!({"path":["tracks",key,"eq"]})]
    } else if row.is_object() {
        vec![json!({"path":["tracks",key,"eq"],"value":bands})]
    } else {
        vec![json!({"path":["tracks",key],"value":{"eq":bands}})]
    })
}

/// Expand every unmuted MIDI clip into rows on its instrument track: a
/// Sampler hit clip (`sampler: true`) for a Sampler, or a note for an
/// instrument that plays notes. Returns the muted audio clips, which stay
/// in the score but are silent.
pub(crate) fn expand(raw: &mut Value, clock: &Clock, frames: u64) -> Result<BTreeSet<String>> {
    if raw.get("playlist").is_none() {
        return Ok(BTreeSet::new());
    }
    for kind in ["notes", "clips"] {
        ensure!(
            crate::arrange::rows(raw, kind)?.all(|(key, _)| !generated(key)),
            "Reserved clip event ID in {kind}"
        );
    }
    let list = Playlist::read(raw)?;
    list.validate(raw)?;
    let bar = Meter::read(raw)?.bar();
    let tracks = track_rows(raw)?;
    let muted = crate::arrange::rows(raw, "clips")?
        .filter(|(_, clip)| clip["mute"] == true)
        .map(|(id, _)| id.clone())
        .collect();
    // What each instrument track's notes play: its Sampler, or its
    // instrument when that plays notes.
    let voiced: BTreeSet<String> = tracks
        .keys()
        .filter(|id| plays_notes(&raw["instruments"][id.as_str()]))
        .cloned()
        .collect();
    let position = |tick| clock.position(&json!({"beat":beat(tick)}));
    let mut remaining = LIMIT;
    let has_cuts = tracks
        .values()
        .any(|t| t.cut_self.is_some() || t.cut_by.is_some());
    let mut emitted: Vec<(u64, String, &'static str, String)> = Vec::new();
    for (key, place) in &list.placements {
        let p = &list.patterns[&place.pattern];
        let at = |delta: u64| {
            position(
                place
                    .tick
                    .checked_add(delta)
                    .context("Clip position overflow")?,
            )
        };
        let length = place.span_ticks(p, bar);
        ensure!(
            at(0)? < at(length)? && at(length)? <= frames,
            "Clip {key} outside the song"
        );
        let sampler = list.samplers.get(&place.track);
        if place.mute || (sampler.is_none() && !voiced.contains(&place.track)) {
            continue;
        }
        let track = &tracks[&place.track];
        let win_start = place.offset;
        let win_end = place.offset.saturating_add(length);
        remaining = remaining
            .checked_sub(p.events.len())
            .context("Too many placed clip events")?;
        for (event, n) in &p.events {
            if n.mute {
                continue;
            }
            let swung = swing_tick(n.tick, list.swing, track.swing_mix);
            if swung < win_start || swung >= win_end {
                continue;
            }
            let rel_start = swung - win_start;
            let id = occurrence_id(key, event);
            let a = at(rel_start)?;
            ensure!(a < frames, "Event outside the song in clip {key}");
            let kind = if let Some(s) = sampler {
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
                let mut row = json!({"track":place.track,"sampler":true,"take":take,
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
                let mut row = json!({"instrument":place.track,"pitch":n.pitch,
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
                emitted.push((a, id, kind, place.track.clone()));
            }
        }
    }
    if has_cuts {
        emitted.sort();
        // Group -> active hits whose track has `cut_by == Some(group)`.
        let mut active_by_group: BTreeMap<u8, Vec<(u64, String, &'static str)>> = BTreeMap::new();
        for (start, id, kind, track) in emitted {
            let t = &tracks[&track];
            if let Some(g) = t.cut_self {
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
            if let Some(g) = t.cut_by {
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
mod tests;
