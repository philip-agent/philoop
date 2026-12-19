//! The Piano roll (F7), FL Studio's note editor for the selected channel in
//! the current pattern. A keyboard runs down the left and the pattern's own
//! bars along the top, from its bar 1. Each note shows its name, color group
//! and a velocity bar, the other channels' notes in the pattern show dimmed
//! behind them as ghost notes (optionally editable), and the resizable
//! `Control ▸` lane sits underneath for velocity, pan, fine pitch and release.
//! The title bar has FL Studio's snap menu, Tools wrench menu, Draw, Paint,
//! Paint drums, Delete, Mute, Slice, Select, Zoom and Playback tools, the
//! 16-color note group swatch and the channel menu. Each gesture or accepted
//! score tool is one `notes` edit, so one Undo reverses it, and Esc cancels.
use super::*;
use egui_phosphor::regular as ph;
use philoop_music::playlist::{beat, Note, Pattern, DEFAULT_RELEASE, PPQ, STEP};
use philoop_music::Meter;
use std::collections::{BTreeMap, BTreeSet};

/// The keyboard's width.
const KEYS: f32 = 72.;
/// The bar ruler's height.
const RULER: f32 = 22.;
/// One key's row at default vertical zoom, about as tall as FL Studio's.
const ROW: f32 = 16.;
/// Default, compact, minimum and maximum Control lane heights.
const LANE_DEFAULT: f32 = 148.;
const LANE_COMPACT: f32 = 64.;
const LANE_MIN: f32 = 56.;
const LANE_MAX: f32 = 260.;
/// Points per sixteenth at the zoom a Piano roll opens with.
const CELL: f32 = 16.;
/// Bars shown after the pattern's end. A note there makes the pattern
/// longer, as in FL Studio.
const ROOM: u64 = 4;
/// FL Studio's notes (color group 1): pale mint green with a darker rim.
const NOTE: Color32 = rgb(0xbcedc5);
const RIM: Color32 = rgb(0x709475);
/// Selected notes turn red, as in FL Studio.
const PICKED: Color32 = rgb(0xe08a8c);
/// A key the mouse holds down lights up orange, as in FL Studio.
const LIT: [Color32; 2] = [rgb(0xda5c01), rgb(0xfd7f24)];
/// How far the black keys reach across the keyboard, as in FL Studio.
const BLACK: f32 = 0.65;
/// FL Studio's keys darken toward their left ends, and each C is darker.
const IVORY: [Color32; 2] = [rgb(0xbdc1c8), rgb(0xedf1f8)];
const OCTAVE: [Color32; 2] = [rgb(0x9da1a8), rgb(0xccd0d7)];
const EBONY: [Color32; 2] = [rgb(0x292a2c), rgb(0x4f5052)];
/// How loud a new note is until a note is touched, FL Studio's default.
const LOUD: u8 = 100;
/// The part of each end of a note that resizes it instead of moving it.
const EDGE: f32 = 6.;
const WHITE_ROW: Color32 = rgb(0x2a2c33);
const BLACK_ROW: Color32 = rgb(0x222328);
const SCALE_ROOT_ROW: Color32 = rgb(0x343844);
const SCALE_IN_WHITE: Color32 = rgb(0x2f323b);
const SCALE_IN_BLACK: Color32 = rgb(0x292c34);
const SCALE_OUT_ROW: Color32 = rgb(0x1d1e23);
const GROUND: Color32 = rgb(0x1c1d22);

/// FL Studio's 16 note color groups (fill, rim). Group 1 (`0`) stays FL mint.
const NOTE_COLORS: [(Color32, Color32); 16] = [
    (NOTE, RIM),
    (rgb(0x8ce0c8), rgb(0x4d8f7d)),
    (rgb(0x8ad4eb), rgb(0x4b8599)),
    (rgb(0x8fb6f0), rgb(0x4f6e9e)),
    (rgb(0xa59ef2), rgb(0x605a9e)),
    (rgb(0xc99ef0), rgb(0x7c599c)),
    (rgb(0xeb9ed8), rgb(0x965987)),
    (rgb(0xf09eb2), rgb(0x995a6a)),
    (rgb(0xf2a48a), rgb(0x9c5f4b)),
    (rgb(0xf2bd88), rgb(0x9c7349)),
    (rgb(0xf0d884), rgb(0x998647)),
    (rgb(0xd4e685), rgb(0x819147)),
    (rgb(0x9ed49e), rgb(0x5b855b)),
    (rgb(0x6ec2b8), rgb(0x3e7871)),
    (rgb(0x7a9bd6), rgb(0x455d87)),
    (rgb(0xc9a8b8), rgb(0x7d6470)),
];

const ROOT_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

fn note_color(index: u8) -> (Color32, Color32) {
    NOTE_COLORS[usize::from(index.min(15))]
}

/// FL Studio's Piano roll tools, in its order.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Tool {
    #[default]
    Draw,
    Paint,
    PaintDrums,
    Delete,
    Mute,
    Slice,
    Select,
    Zoom,
    Playback,
}

impl Tool {
    const ALL: [Self; 9] = [
        Self::Draw,
        Self::Paint,
        Self::PaintDrums,
        Self::Delete,
        Self::Mute,
        Self::Slice,
        Self::Select,
        Self::Zoom,
        Self::Playback,
    ];
    fn glyph(self) -> &'static str {
        match self {
            Self::Draw => ph::PENCIL_SIMPLE,
            Self::Paint => ph::PAINT_BRUSH,
            Self::PaintDrums => ph::PAINT_BRUSH_BROAD,
            Self::Delete => ph::PROHIBIT,
            Self::Mute => ph::SPEAKER_SLASH,
            Self::Slice => ph::SCISSORS,
            Self::Select => ph::SELECTION,
            Self::Zoom => ph::MAGNIFYING_GLASS,
            Self::Playback => ph::SPEAKER_HIGH,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Draw => "Draw",
            Self::Paint => "Paint",
            Self::PaintDrums => "Paint drums",
            Self::Delete => "Delete",
            Self::Mute => "Mute",
            Self::Slice => "Slice",
            Self::Select => "Select",
            Self::Zoom => "Zoom",
            Self::Playback => "Playback",
        }
    }
    fn probe_key(self) -> &'static str {
        match self {
            Self::Draw => "draw",
            Self::Paint => "paint",
            Self::PaintDrums => "paint-drums",
            Self::Delete => "delete",
            Self::Mute => "mute",
            Self::Slice => "slice",
            Self::Select => "select",
            Self::Zoom => "zoom",
            Self::Playback => "playback",
        }
    }
    /// FL Studio's key for the tool.
    fn key(self) -> Key {
        match self {
            Self::Draw => Key::P,
            Self::Paint => Key::B,
            Self::PaintDrums => Key::N,
            Self::Delete => Key::D,
            Self::Mute => Key::T,
            Self::Slice => Key::C,
            Self::Select => Key::E,
            Self::Zoom => Key::Z,
            Self::Playback => Key::Y,
        }
    }
}

/// FL Studio's snap choices. Main follows the toolbar's global snap; Line
/// follows the finest grid line on screen.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Snap {
    #[default]
    Main,
    Line,
    Off,
    Quarter,
    Half,
    Step,
    Beat,
    Bar,
}

impl Snap {
    const ALL: [Self; 8] = [
        Self::Main,
        Self::Line,
        Self::Off,
        Self::Quarter,
        Self::Half,
        Self::Step,
        Self::Beat,
        Self::Bar,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Main => "(main)",
            Self::Line => "Line",
            Self::Off => "(none)",
            Self::Quarter => "1/4 step",
            Self::Half => "1/2 step",
            Self::Step => "Step",
            Self::Beat => "Beat",
            Self::Bar => "Bar",
        }
    }
    /// Where tests find its item in the snap menu.
    fn key(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Line => "line",
            Self::Off => "none",
            Self::Quarter => "quarter",
            Self::Half => "half",
            Self::Step => "step",
            Self::Beat => "beat",
            Self::Bar => "bar",
        }
    }
    /// Ticks between snap points at this zoom (for non-Main choices).
    #[cfg(test)]
    fn ticks(self, cell: f32, meter: Meter) -> u64 {
        self.ticks_with_global(cell, meter, 0)
    }
    /// Ticks between snap points, resolving `Main` via `global_snap`.
    fn ticks_with_global(self, cell: f32, meter: Meter, global: usize) -> u64 {
        match self {
            Self::Main => match global {
                0 | 1 => lines(cell, meter)[0],
                2 => 1,
                3 => STEP,
                4 => (meter.pulse() / 2).max(1),
                5 => meter.pulse(),
                6 => meter.bar(),
                _ => lines(cell, meter)[0],
            },
            Self::Line => lines(cell, meter)[0],
            Self::Off => 1,
            Self::Quarter => STEP / 4,
            Self::Half => STEP / 2,
            Self::Step => STEP,
            Self::Beat => meter.pulse(),
            Self::Bar => meter.bar(),
        }
    }
}

/// What the bottom `Control ▸` lane edits.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum ControlTarget {
    #[default]
    Velocity,
    Pan,
    FinePitch,
    Release,
}

impl ControlTarget {
    const ALL: [Self; 4] = [Self::Velocity, Self::Pan, Self::FinePitch, Self::Release];
    fn name(self) -> &'static str {
        match self {
            Self::Velocity => "Note velocity",
            Self::Pan => "Note pan",
            Self::FinePitch => "Note fine pitch",
            Self::Release => "Note release",
        }
    }
    fn short(self) -> &'static str {
        match self {
            Self::Velocity => "Velocity",
            Self::Pan => "Pan",
            Self::FinePitch => "Fine pitch",
            Self::Release => "Release",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Velocity => "velocity",
            Self::Pan => "pan",
            Self::FinePitch => "fine-pitch",
            Self::Release => "release",
        }
    }
    fn bipolar(self) -> bool {
        matches!(self, Self::Pan | Self::FinePitch)
    }
    fn read(self, n: &Hit) -> i32 {
        match self {
            Self::Velocity => i32::from(n.velocity),
            Self::Pan => i32::from(n.pan),
            Self::FinePitch => i32::from(n.fine_pitch),
            Self::Release => i32::from(n.release),
        }
    }
    fn write(self, n: &mut Hit, v: i32) {
        match self {
            Self::Velocity => n.velocity = v.clamp(1, 127) as u8,
            Self::Pan => n.pan = v.clamp(-100, 100) as i8,
            Self::FinePitch => n.fine_pitch = v.clamp(-1200, 1200) as i16,
            Self::Release => n.release = v.clamp(0, 127) as u8,
        }
    }
    fn default_val(self) -> i32 {
        match self {
            Self::Velocity => i32::from(LOUD),
            Self::Pan => 0,
            Self::FinePitch => 0,
            Self::Release => i32::from(DEFAULT_RELEASE),
        }
    }
    fn min_max(self) -> (i32, i32) {
        match self {
            Self::Velocity => (1, 127),
            Self::Pan => (-100, 100),
            Self::FinePitch => (-1200, 1200),
            Self::Release => (0, 127),
        }
    }
    fn format(self, v: i32) -> String {
        match self {
            Self::Velocity => format!("{v}"),
            Self::Pan => {
                if v == 0 {
                    "0%".into()
                } else if v < 0 {
                    format!("{}% L", -v)
                } else {
                    format!("{v}% R")
                }
            }
            Self::FinePitch => format!("{v:+} ct"),
            Self::Release => format!("{v}"),
        }
    }
    /// Normalized 0..=1 (bottom to top) for drawing and picking.
    fn norm(self, v: i32) -> f32 {
        match self {
            Self::Velocity => (v as f32 / 127.).clamp(0., 1.),
            Self::Pan => ((v as f32 + 100.) / 200.).clamp(0., 1.),
            Self::FinePitch => ((v as f32 + 1200.) / 2400.).clamp(0., 1.),
            Self::Release => (v as f32 / 127.).clamp(0., 1.),
        }
    }
    fn value_at(self, t: f32) -> i32 {
        let t = t.clamp(0., 1.);
        match self {
            Self::Velocity => (t * 127.).round().clamp(1., 127.) as i32,
            Self::Pan => (t * 200. - 100.).round().clamp(-100., 100.) as i32,
            Self::FinePitch => (t * 2400. - 1200.).round().clamp(-1200., 1200.) as i32,
            Self::Release => (t * 127.).round().clamp(0., 127.) as i32,
        }
    }
}

/// FL Studio's scale highlighting presets.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum ScaleKind {
    #[default]
    Major,
    MinorNatural,
    HarmonicMinor,
    PentatonicMajor,
    PentatonicMinor,
    Blues,
    Dorian,
    Mixolydian,
    Chromatic,
}

impl ScaleKind {
    const ALL: [Self; 9] = [
        Self::Major,
        Self::MinorNatural,
        Self::HarmonicMinor,
        Self::PentatonicMajor,
        Self::PentatonicMinor,
        Self::Blues,
        Self::Dorian,
        Self::Mixolydian,
        Self::Chromatic,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Major => "Major",
            Self::MinorNatural => "Minor (Natural)",
            Self::HarmonicMinor => "Harmonic Minor",
            Self::PentatonicMajor => "Pentatonic Major",
            Self::PentatonicMinor => "Pentatonic Minor",
            Self::Blues => "Blues",
            Self::Dorian => "Dorian",
            Self::Mixolydian => "Mixolydian",
            Self::Chromatic => "Chromatic",
        }
    }
    fn intervals(self) -> &'static [u8] {
        match self {
            Self::Major => &[0, 2, 4, 5, 7, 9, 11],
            Self::MinorNatural => &[0, 2, 3, 5, 7, 8, 10],
            Self::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            Self::PentatonicMajor => &[0, 2, 4, 7, 9],
            Self::PentatonicMinor => &[0, 3, 5, 7, 10],
            Self::Blues => &[0, 3, 5, 6, 7, 10],
            Self::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Self::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            Self::Chromatic => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        }
    }
}

fn in_scale(pitch: u8, root: u8, scale: ScaleKind) -> bool {
    let rel = (pitch + 12 - (root % 12)) % 12;
    scale.intervals().contains(&rel)
}

fn snap_to_scale(pitch: u8, root: u8, scale: ScaleKind) -> u8 {
    if in_scale(pitch, root, scale) {
        return pitch;
    }
    for d in 1..=12u8 {
        if let Some(up) = pitch.checked_add(d).filter(|&p| p <= 127) {
            if in_scale(up, root, scale) {
                return up;
            }
        }
        if let Some(down) = pitch.checked_sub(d) {
            if in_scale(down, root, scale) {
                return down;
            }
        }
    }
    pitch
}

/// The grid lines at this zoom, finest first. Quarter and half steps, steps,
/// beats and bars each show once they are far enough apart to aim at.
fn lines(cell: f32, meter: Meter) -> Vec<u64> {
    let wide: Vec<u64> = [STEP / 4, STEP / 2, STEP, meter.pulse(), meter.bar()]
        .into_iter()
        .filter(|t| *t as f32 * cell / STEP as f32 >= 14.)
        .collect();
    if wide.is_empty() {
        vec![meter.bar()]
    } else {
        wide
    }
}

/// The nearest multiple of a snap.
fn nearest(ticks: f64, unit: u64) -> i64 {
    ((ticks / unit as f64).round() * unit as f64) as i64
}

fn tick_to_frame(d: &Pages, tick: u64) -> u64 {
    d.clock
        .position(&json!({ "beat": beat(tick) }))
        .unwrap_or(u64::MAX)
}

fn frame_to_tick(d: &Pages, frame: u64) -> f64 {
    d.clock.display_beat(frame).unwrap_or(0.) * PPQ as f64
}

/// A note's complete musical fields, without its channel, for gestures and
/// live score-tool previews. Preserves mute, fine pitch, release and color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hit {
    tick: u64,
    duration: u64,
    pitch: u8,
    velocity: u8,
    pan: i8,
    mute: bool,
    fine_pitch: i16,
    release: u8,
    color: u8,
}

impl Hit {
    fn of(n: &Note) -> Self {
        Self {
            tick: n.tick,
            duration: n.duration.max(1),
            pitch: n.pitch.min(127),
            velocity: n.velocity.clamp(1, 127),
            pan: n.pan.clamp(-100, 100),
            mute: n.mute,
            fine_pitch: n.fine_pitch.clamp(-1200, 1200),
            release: n.release.min(127),
            color: n.color.min(15),
        }
    }
    fn note(self, channel: &str) -> Note {
        Note {
            channel: channel.into(),
            tick: self.tick,
            duration: self.duration.max(1),
            pitch: self.pitch.min(127),
            velocity: self.velocity.clamp(1, 127),
            pan: self.pan.clamp(-100, 100),
            mute: self.mute,
            fine_pitch: self.fine_pitch.clamp(-1200, 1200),
            release: self.release.min(127),
            color: self.color.min(15),
        }
    }
    fn fresh_default(color: u8) -> Self {
        Self {
            tick: 0,
            duration: STEP,
            pitch: 60,
            velocity: LOUD,
            pan: 0,
            mute: false,
            fine_pitch: 0,
            release: DEFAULT_RELEASE,
            color: color.min(15),
        }
    }
    fn end(&self) -> u64 {
        self.tick.saturating_add(self.duration)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone {
    Body,
    Start,
    End,
}

/// Which part of a note a press grabbed: either end resizes it, as in FL
/// Studio, unless left-edge resizing is disabled or the note is too short.
fn zone(r: Rect, at: Pos2, allow_left: bool) -> Zone {
    if r.width() < 10. {
        return Zone::Body;
    }
    let edge = EDGE.min(r.width() / 4.);
    if at.x >= r.right() - edge {
        Zone::End
    } else if allow_left && at.x <= r.left() + edge {
        Zone::Start
    } else {
        Zone::Body
    }
}

/// Where ticks and pitches sit on screen.
#[derive(Clone, Copy)]
struct Roll {
    x: f32,
    y: f32,
    cell: f32,
    row: f32,
}

impl Roll {
    fn at(&self, tick: u64) -> f32 {
        self.x + tick as f32 * self.cell / STEP as f32
    }
    fn tick(&self, x: f32) -> f64 {
        f64::from((x - self.x) / self.cell) * STEP as f64
    }
    fn ticks(&self, dx: f32) -> f64 {
        f64::from(dx / self.cell) * STEP as f64
    }
    fn top(&self, pitch: u8) -> f32 {
        self.y + f32::from(127 - pitch) * self.row
    }
    fn pitch(&self, y: f32) -> u8 {
        (127. - ((y - self.y) / self.row).floor()).clamp(0., 127.) as u8
    }
    fn note(&self, n: &Hit) -> Rect {
        let left = self.at(n.tick);
        Rect::from_min_max(
            pos2(left, self.top(n.pitch) + 1.),
            pos2(
                (self.at(n.end()) - 1.).max(left + 5.),
                self.top(n.pitch) + self.row - 1.,
            ),
        )
    }
}

/// Where a slice cut segment crosses a note rectangle horizontally, if at all.
fn seg_cut_x(a: Pos2, b: Pos2, r: Rect) -> Option<f32> {
    let min_y = a.y.min(b.y);
    let max_y = a.y.max(b.y);
    if max_y < r.top() || min_y > r.bottom() {
        return None;
    }
    if (b.y - a.y).abs() < 0.5 {
        let min_x = a.x.min(b.x);
        let max_x = a.x.max(b.x);
        if max_x < r.left() || min_x > r.right() {
            return None;
        }
        return Some(b.x.clamp(r.left(), r.right()));
    }
    let y_lo = min_y.max(r.top());
    let y_hi = max_y.min(r.bottom());
    let x_at = |y: f32| a.x + (b.x - a.x) * ((y - a.y) / (b.y - a.y));
    let x0 = x_at(y_lo);
    let x1 = x_at(y_hi);
    if x0.max(x1) < r.left() || x0.min(x1) > r.right() {
        return None;
    }
    let y_mid = r.center().y.clamp(y_lo, y_hi);
    Some(x_at(y_mid))
}

/// Notes a right-drag, or the Delete tool, has crossed.
struct Swipe {
    crossed: BTreeSet<String>,
    last: Option<Pos2>,
    button: PointerButton,
}

/// Notes the Mute tool has toggled/painted while held.
struct MuteSwipe {
    target: Option<bool>,
    touched: BTreeMap<String, (String, Hit)>,
    last: Option<Pos2>,
}

/// A cut line dragged by the Slice tool (`C`).
struct SliceDrag {
    from: Pos2,
    to: Pos2,
    button: PointerButton,
}

/// Scrub audition via Playback tool (`Y`) or `Alt+right-click`.
struct Scrub {
    tick: f64,
    sounding: BTreeSet<String>,
    button: PointerButton,
}

/// A drag across the bottom `Control ▸` lane.
struct LaneDrag {
    target: ControlTarget,
    values: BTreeMap<String, i32>,
    last: Option<Pos2>,
}

/// An editable ghost note being moved or resized directly in its own channel.
struct GhostDrag {
    key: String,
    channel: String,
    orig: Hit,
    zone: Zone,
    press: Pos2,
    now: Pos2,
}

/// A line of notes the Paint or Paint drums tool lays as it is dragged.
struct Paint {
    start: u64,
    length: u64,
    pitch: u8,
    cells: BTreeMap<i64, u8>,
    last: Pos2,
    mono: bool,
}

impl Paint {
    /// The place along the line under a point.
    fn cell(&self, g: &Roll, at: Pos2) -> i64 {
        ((g.tick(at.x) - self.start as f64) / self.length as f64).floor() as i64
    }
    /// The notes laid so far. None starts before the pattern.
    fn notes(&self, base: Hit) -> Vec<Hit> {
        self.cells
            .iter()
            .filter_map(|(&k, &pitch)| {
                let tick = u64::try_from(self.start as i64 + k * self.length as i64).ok()?;
                Some(Hit {
                    tick,
                    duration: self.length,
                    pitch,
                    mute: false,
                    ..base
                })
            })
            .collect()
    }
}

/// Note properties dialog (`TPRNOTEPROPFORM`), opened by double-clicking a note.
struct NotePropDialog {
    pattern: String,
    key: String,
    channel: String,
    draft: Hit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum QuantizeGrid {
    Sixteenth,
    Eighth,
    Quarter,
    Triplet,
}

impl QuantizeGrid {
    const ALL: [Self; 4] = [Self::Sixteenth, Self::Eighth, Self::Quarter, Self::Triplet];
    fn name(self) -> &'static str {
        match self {
            Self::Sixteenth => "1/16",
            Self::Eighth => "1/8",
            Self::Quarter => "1/4",
            Self::Triplet => "1/3 triplet",
        }
    }
    fn ticks(self) -> u64 {
        match self {
            Self::Sixteenth => STEP,
            Self::Eighth => 2 * STEP,
            Self::Quarter => PPQ,
            Self::Triplet => PPQ / 3,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChopMul {
    Half,
    One,
    Two,
    Four,
}

impl ChopMul {
    const ALL: [Self; 4] = [Self::Half, Self::One, Self::Two, Self::Four];
    fn name(self) -> &'static str {
        match self {
            Self::Half => "1/2 (1/32)",
            Self::One => "1 (Step)",
            Self::Two => "2 (1/8)",
            Self::Four => "4 (Beat)",
        }
    }
    fn ticks(self) -> u64 {
        match self {
            Self::Half => STEP / 2,
            Self::One => STEP,
            Self::Two => 2 * STEP,
            Self::Four => PPQ,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ArpPattern {
    Up,
    Down,
    UpDown,
    Alternate,
}

impl ArpPattern {
    const ALL: [Self; 4] = [Self::Up, Self::Down, Self::UpDown, Self::Alternate];
    fn name(self) -> &'static str {
        match self {
            Self::Up => "Up",
            Self::Down => "Down",
            Self::UpDown => "Up-Down",
            Self::Alternate => "Alternate",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ArpRate {
    Step,
    Eighth,
    Triplet,
}

impl ArpRate {
    const ALL: [Self; 3] = [Self::Step, Self::Eighth, Self::Triplet];
    fn name(self) -> &'static str {
        match self {
            Self::Step => "Step (1/16)",
            Self::Eighth => "Eighth (1/8)",
            Self::Triplet => "Triplet (1/12)",
        }
    }
    fn ticks(self) -> u64 {
        match self {
            Self::Step => STEP,
            Self::Eighth => 2 * STEP,
            Self::Triplet => PPQ / 3,
        }
    }
}

/// FL Studio's 10 interactive Piano roll score tool dialogs.
#[derive(Clone, Debug, PartialEq)]
enum ScoreTool {
    Quantize {
        grid: QuantizeGrid,
        start_strength: f32,
        duration_strength: f32,
        sensitivity: f32,
    },
    Articulate {
        multiply: f32,
        gap: i32,
        trim_overlaps: bool,
    },
    Chop {
        time_mul: ChopMul,
    },
    Flip {
        horizontal: bool,
        vertical: bool,
        preserve_starts: bool,
    },
    Randomize {
        seed: u32,
        pitch_range: u8,
        scale_quantized: bool,
        vel_var: u8,
        pan_var: u8,
        rel_var: u8,
    },
    Strum {
        time_offset: i32,
        tension: f32,
        vel_slope: i32,
        preserve_end: bool,
    },
    Arpeggiate {
        pattern: ArpPattern,
        time_mul: ArpRate,
        range_octaves: u8,
        gate: f32,
    },
    Flam {
        time_offset: u32,
        vel_ratio: f32,
    },
    Limit {
        min_pitch: u8,
        max_pitch: u8,
        wrap: bool,
        scale_snap: bool,
    },
    ScaleLevels {
        target: ControlTarget,
        multiply: f32,
        offset: i32,
        center: i32,
    },
}

impl ScoreTool {
    fn quantize() -> Self {
        Self::Quantize {
            grid: QuantizeGrid::Sixteenth,
            start_strength: 1.0,
            duration_strength: 0.0,
            sensitivity: 1.0,
        }
    }
    fn articulate() -> Self {
        Self::Articulate {
            multiply: 1.0,
            gap: 0,
            trim_overlaps: true,
        }
    }
    fn chop() -> Self {
        Self::Chop {
            time_mul: ChopMul::One,
        }
    }
    fn flip() -> Self {
        Self::Flip {
            horizontal: true,
            vertical: false,
            preserve_starts: false,
        }
    }
    fn randomize() -> Self {
        Self::Randomize {
            seed: 1,
            pitch_range: 0,
            scale_quantized: true,
            vel_var: 20,
            pan_var: 0,
            rel_var: 0,
        }
    }
    fn strum() -> Self {
        Self::Strum {
            time_offset: 40,
            tension: 0.0,
            vel_slope: 0,
            preserve_end: true,
        }
    }
    fn arpeggiate() -> Self {
        Self::Arpeggiate {
            pattern: ArpPattern::Up,
            time_mul: ArpRate::Step,
            range_octaves: 1,
            gate: 0.85,
        }
    }
    fn flam() -> Self {
        Self::Flam {
            time_offset: 40,
            vel_ratio: 0.6,
        }
    }
    fn limit() -> Self {
        Self::Limit {
            min_pitch: 48,
            max_pitch: 84,
            wrap: true,
            scale_snap: false,
        }
    }
    fn scale_levels(target: ControlTarget) -> Self {
        Self::ScaleLevels {
            target,
            multiply: 1.0,
            offset: 0,
            center: target.default_val(),
        }
    }
    fn title(&self) -> &'static str {
        match self {
            Self::Quantize { .. } => "Piano roll - Quantize",
            Self::Articulate { .. } => "Piano roll - Articulate",
            Self::Chop { .. } => "Piano roll - Chop",
            Self::Flip { .. } => "Piano roll - Flip",
            Self::Randomize { .. } => "Piano roll - Randomize",
            Self::Strum { .. } => "Piano roll - Strum",
            Self::Arpeggiate { .. } => "Piano roll - Arpeggiate",
            Self::Flam { .. } => "Piano roll - Flam",
            Self::Limit { .. } => "Piano roll - Limit",
            Self::ScaleLevels { .. } => "Piano roll - Scale levels",
        }
    }
    fn reset(&mut self) {
        *self = match self {
            Self::Quantize { .. } => Self::quantize(),
            Self::Articulate { .. } => Self::articulate(),
            Self::Chop { .. } => Self::chop(),
            Self::Flip { .. } => Self::flip(),
            Self::Randomize { .. } => Self::randomize(),
            Self::Strum { .. } => Self::strum(),
            Self::Arpeggiate { .. } => Self::arpeggiate(),
            Self::Flam { .. } => Self::flam(),
            Self::Limit { .. } => Self::limit(),
            Self::ScaleLevels { target, .. } => Self::scale_levels(*target),
        };
    }
}

struct ScoreToolState {
    pattern: String,
    channel: String,
    targets: Vec<String>,
    tool: ScoreTool,
}

#[derive(Default)]
struct ToolPreview {
    changed: BTreeMap<String, Option<Hit>>,
    added: Vec<Hit>,
}

/// Actions chosen from the Tools wrench menu or window menu.
enum RollAction {
    OpenTool(ScoreTool),
    QuickQuantize { end: bool },
    QuickLegato,
    Glue,
    QuickChop,
    DiscardLengths,
    Duplicate,
    MuteSelected(bool),
    RecolorSelected,
    SelectByColor,
    InvertSelection,
    AddMarker,
}

/// What a finished gesture writes, as one `notes` edit.
enum Commit {
    None,
    Add(Hit),
    Change(BTreeMap<String, Option<Hit>>),
    SetNotes(BTreeMap<String, Option<Note>>),
    Copy(Vec<Hit>),
    Paint(Vec<Hit>, BTreeSet<String>),
}

/// What the Piano roll keeps between frames.
pub(crate) struct State {
    tool: Tool,
    snap: Snap,
    /// Horizontal zoom, as a power of two.
    zoom: f32,
    /// Vertical zoom, as a power of two (`0.0` => `ROW = 16 pt`).
    vzoom: f32,
    /// Active note color group (`0..=15`, displayed as `1..=16`).
    active_color: u8,
    /// Ghost channels visible (`Alt+V`, default ON).
    show_ghosts: bool,
    /// Editable ghost notes (`Ctrl+Alt+V`, default OFF).
    editable_ghosts: bool,
    /// Scale / note grid highlighting (`Alt+B`, default OFF).
    scale_highlight: bool,
    /// Scale root (`0..12`, `0` = C).
    scale_root: u8,
    scale_kind: ScaleKind,
    /// Resizable bottom `Control ▸` lane state.
    lane_height: f32,
    lane_compact: bool,
    lane_target: ControlTarget,
    /// The pattern and channel shown, which the selection belongs to.
    shown: (String, String),
    /// The selected notes of the channel, by event ID.
    picked: BTreeSet<String>,
    /// A gesture chose the selection this frame, for the agent's focus.
    chose: bool,
    /// The last note touched. A new note copies its length and velocity,
    /// as in FL Studio.
    template: Option<Hit>,
    /// Modifier keys held at the last press, so a gesture keeps its meaning.
    press: Modifiers,
    /// Gestures under way end, under new widget IDs, on Esc and while a
    /// new revision of the song arrives.
    epoch: u64,
    stopped: bool,
    swipe: Option<Swipe>,
    mute_swipe: Option<MuteSwipe>,
    slice: Option<SliceDrag>,
    zoom_box: Option<(Pos2, Pos2)>,
    scrub: Option<Scrub>,
    lane: Option<LaneDrag>,
    paint: Option<Paint>,
    ghost_drag: Option<GhostDrag>,
    ruler_drag: Option<(u64, u64)>,
    middle_pan: Option<Pos2>,
    note_prop: Option<NotePropDialog>,
    score_tool: Option<ScoreToolState>,
    /// The key the mouse holds down, lit as in FL Studio.
    held: Option<u8>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tool: Tool::Draw,
            snap: Snap::Main,
            zoom: 0.,
            vzoom: 0.,
            active_color: 0,
            show_ghosts: true,
            editable_ghosts: false,
            scale_highlight: false,
            scale_root: 0,
            scale_kind: ScaleKind::Major,
            lane_height: LANE_DEFAULT,
            lane_compact: false,
            lane_target: ControlTarget::Velocity,
            shown: (String::new(), String::new()),
            picked: BTreeSet::new(),
            chose: false,
            template: None,
            press: Modifiers::NONE,
            epoch: 0,
            stopped: false,
            swipe: None,
            mute_swipe: None,
            slice: None,
            zoom_box: None,
            scrub: None,
            lane: None,
            paint: None,
            ghost_drag: None,
            ruler_drag: None,
            middle_pan: None,
            note_prop: None,
            score_tool: None,
            held: None,
        }
    }
}

impl State {
    /// Selects exactly these notes.
    fn pick(&mut self, keys: impl IntoIterator<Item = String>) {
        self.picked = keys.into_iter().collect();
        self.chose = true;
    }
    /// Adds a note to the selection, or takes it out.
    fn toggle(&mut self, key: &str) {
        if !self.picked.remove(key) {
            self.picked.insert(key.into());
        }
        self.chose = true;
    }
    /// Ends every gesture under way.
    fn cancel(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.swipe = None;
        self.mute_swipe = None;
        self.slice = None;
        self.zoom_box = None;
        self.scrub = None;
        self.lane = None;
        self.paint = None;
        self.ghost_drag = None;
        self.ruler_drag = None;
        self.middle_pan = None;
        self.held = None;
    }
    fn has_dialog(&self) -> bool {
        self.note_prop.is_some() || self.score_tool.is_some()
    }
}

fn fresh_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Group notes into chords whose start ticks fall within `window` ticks of
/// each chord's earliest note.
fn group_chords(
    own: &BTreeMap<String, Hit>,
    targets: &[String],
    window: u64,
) -> Vec<Vec<(String, Hit)>> {
    let mut list: Vec<(String, Hit)> = targets
        .iter()
        .filter_map(|k| own.get(k).map(|&h| (k.clone(), h)))
        .collect();
    list.sort_by(|a, b| a.1.tick.cmp(&b.1.tick).then(a.1.pitch.cmp(&b.1.pitch)));
    let mut groups: Vec<Vec<(String, Hit)>> = Vec::new();
    for item in list {
        if let Some(last) = groups.last_mut() {
            let base = last[0].1.tick;
            if item.1.tick.saturating_sub(base) <= window {
                last.push(item);
                continue;
            }
        }
        groups.push(vec![item]);
    }
    groups
}

/// Pure deterministic preview for all 10 FL Studio Piano roll score tools.
fn preview_score_tool(
    tool: &ScoreTool,
    own: &BTreeMap<String, Hit>,
    targets: &[String],
    scale_root: u8,
    scale_kind: ScaleKind,
) -> ToolPreview {
    let mut out = ToolPreview::default();
    let notes: Vec<(String, Hit)> = targets
        .iter()
        .filter_map(|k| own.get(k).map(|&h| (k.clone(), h)))
        .collect();
    if notes.is_empty() {
        return out;
    }
    match *tool {
        ScoreTool::Quantize {
            grid,
            start_strength,
            duration_strength,
            sensitivity,
        } => {
            let q = grid.ticks();
            let max_dist = (q as f64 / 2.) * f64::from(sensitivity) + 0.5;
            for (k, n) in notes {
                let q_tick = nearest(n.tick as f64, q).max(0) as u64;
                let dist = (q_tick as f64 - n.tick as f64).abs();
                if dist > max_dist {
                    continue;
                }
                let new_tick = (n.tick as f64
                    + (q_tick as f64 - n.tick as f64) * f64::from(start_strength))
                .round()
                .max(0.) as u64;
                let q_end = nearest(n.end() as f64, q).max(new_tick as i64 + q as i64) as u64;
                let target_dur = q_end.saturating_sub(new_tick).max(1);
                let new_dur = (n.duration as f64
                    + (target_dur as f64 - n.duration as f64) * f64::from(duration_strength))
                .round()
                .max(1.) as u64;
                out.changed.insert(
                    k,
                    Some(Hit {
                        tick: new_tick,
                        duration: new_dur,
                        ..n
                    }),
                );
            }
        }
        ScoreTool::Articulate {
            multiply,
            gap,
            trim_overlaps,
        } => {
            let mut sorted = notes;
            sorted.sort_by(|a, b| a.1.tick.cmp(&b.1.tick).then(a.1.pitch.cmp(&b.1.pitch)));
            for (i, (k, n)) in sorted.iter().enumerate() {
                let mut dur = ((n.duration as f64 * f64::from(multiply)).round() as i64
                    - i64::from(gap))
                .max(1) as u64;
                if trim_overlaps {
                    if let Some(next_start) = sorted[i + 1..]
                        .iter()
                        .filter(|(_, m)| m.pitch == n.pitch && m.tick > n.tick)
                        .map(|(_, m)| m.tick)
                        .min()
                    {
                        dur = dur.min(next_start - n.tick).max(1);
                    }
                }
                out.changed.insert(
                    k.clone(),
                    Some(Hit {
                        duration: dur,
                        ..*n
                    }),
                );
            }
        }
        ScoreTool::Chop { time_mul } => {
            let step = time_mul.ticks().max(1);
            for (k, n) in notes {
                if n.duration <= step {
                    continue;
                }
                let first_dur = step.min(n.duration);
                out.changed.insert(
                    k,
                    Some(Hit {
                        duration: first_dur,
                        ..n
                    }),
                );
                let mut t = n.tick + first_dur;
                let end = n.end();
                while t < end {
                    let dur = (end - t).min(step);
                    out.added.push(Hit {
                        tick: t,
                        duration: dur,
                        ..n
                    });
                    t += dur;
                }
            }
        }
        ScoreTool::Flip {
            horizontal,
            vertical,
            preserve_starts,
        } => {
            let min_tick = notes.iter().map(|(_, n)| n.tick).min().unwrap_or(0);
            let max_end = notes.iter().map(|(_, n)| n.end()).max().unwrap_or(0);
            let min_pitch = notes.iter().map(|(_, n)| n.pitch).min().unwrap_or(60);
            let max_pitch = notes.iter().map(|(_, n)| n.pitch).max().unwrap_or(60);
            let mut work = notes;
            if horizontal && preserve_starts {
                work.sort_by(|a, b| a.1.tick.cmp(&b.1.tick).then(a.1.pitch.cmp(&b.1.pitch)));
                let ticks: Vec<u64> = work.iter().map(|(_, n)| n.tick).collect();
                for ((k, _), (&tick, (_, src))) in
                    work.iter().zip(ticks.iter().zip(work.iter().rev()))
                {
                    let mut m = Hit { tick, ..*src };
                    if vertical {
                        m.pitch = (i32::from(min_pitch) + i32::from(max_pitch) - i32::from(m.pitch))
                            .clamp(0, 127) as u8;
                    }
                    out.changed.insert(k.clone(), Some(m));
                }
            } else {
                for (k, mut m) in work {
                    if horizontal {
                        m.tick = min_tick.saturating_add(max_end.saturating_sub(m.end()));
                    }
                    if vertical {
                        m.pitch = (i32::from(min_pitch) + i32::from(max_pitch) - i32::from(m.pitch))
                            .clamp(0, 127) as u8;
                    }
                    out.changed.insert(k, Some(m));
                }
            }
        }
        ScoreTool::Randomize {
            seed,
            pitch_range,
            scale_quantized,
            vel_var,
            pan_var,
            rel_var,
        } => {
            let mut rng =
                (u64::from(seed).wrapping_mul(0x9e37_79b9_7f4a_7c15)) ^ 0xa076_1d64_78bd_642f;
            let mut next_signed = || -> f64 {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                ((rng >> 11) as f64 / ((1u64 << 53) as f64)) * 2. - 1.
            };
            let mut sorted = notes;
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            for (k, mut m) in sorted {
                if pitch_range > 0 {
                    let dp = (next_signed() * f64::from(pitch_range)).round() as i32;
                    let mut p = (i32::from(m.pitch) + dp).clamp(0, 127) as u8;
                    if scale_quantized {
                        p = snap_to_scale(p, scale_root, scale_kind);
                    }
                    m.pitch = p;
                }
                if vel_var > 0 {
                    let dv = (next_signed() * f64::from(vel_var)).round() as i32;
                    m.velocity = (i32::from(m.velocity) + dv).clamp(1, 127) as u8;
                }
                if pan_var > 0 {
                    let dp = (next_signed() * f64::from(pan_var)).round() as i32;
                    m.pan = (i32::from(m.pan) + dp).clamp(-100, 100) as i8;
                }
                if rel_var > 0 {
                    let dr = (next_signed() * f64::from(rel_var)).round() as i32;
                    m.release = (i32::from(m.release) + dr).clamp(0, 127) as u8;
                }
                out.changed.insert(k, Some(m));
            }
        }
        ScoreTool::Strum {
            time_offset,
            tension,
            vel_slope,
            preserve_end,
        } => {
            for mut chord in group_chords(own, targets, STEP / 4) {
                if chord.len() < 2 {
                    continue;
                }
                chord.sort_by_key(|a| a.1.pitch);
                if time_offset < 0 {
                    chord.reverse();
                }
                let anchor = chord.iter().map(|(_, n)| n.tick).min().unwrap_or(0);
                let count = chord.len();
                let exp = 2.0_f64.powf(f64::from(tension) * 2.0);
                for (idx, (k, n)) in chord.into_iter().enumerate() {
                    let t = idx as f64 / (count - 1) as f64;
                    let curved = t.powf(exp);
                    let delay =
                        (curved * f64::from(time_offset.abs()) * (count - 1) as f64).round() as u64;
                    let tick = anchor.saturating_add(delay);
                    let duration = if preserve_end {
                        n.end().saturating_sub(tick).max(1)
                    } else {
                        n.duration
                    };
                    let dv = (t * f64::from(vel_slope)).round() as i32;
                    let velocity = (i32::from(n.velocity) + dv).clamp(1, 127) as u8;
                    out.changed.insert(
                        k,
                        Some(Hit {
                            tick,
                            duration,
                            velocity,
                            ..n
                        }),
                    );
                }
            }
        }
        ScoreTool::Arpeggiate {
            pattern,
            time_mul,
            range_octaves,
            gate,
        } => {
            let step = time_mul.ticks().max(1);
            let octaves = range_octaves.clamp(1, 4);
            for mut chord in group_chords(own, targets, STEP / 4) {
                chord.sort_by_key(|a| a.1.pitch);
                let chord_start = chord.iter().map(|(_, n)| n.tick).min().unwrap_or(0);
                let chord_end = chord
                    .iter()
                    .map(|(_, n)| n.end())
                    .max()
                    .unwrap_or(chord_start);
                if chord_end <= chord_start {
                    continue;
                }
                let mut voices: Vec<Hit> = Vec::new();
                for oct in 0..octaves {
                    for (_, n) in &chord {
                        if let Some(p) = n.pitch.checked_add(oct * 12).filter(|&p| p <= 127) {
                            voices.push(Hit { pitch: p, ..*n });
                        }
                    }
                }
                if voices.is_empty() {
                    continue;
                }
                let seq: Vec<Hit> = match pattern {
                    ArpPattern::Up => voices,
                    ArpPattern::Down => voices.into_iter().rev().collect(),
                    ArpPattern::UpDown => {
                        let mut s = voices.clone();
                        if voices.len() > 2 {
                            s.extend(voices[1..voices.len() - 1].iter().rev().copied());
                        }
                        s
                    }
                    ArpPattern::Alternate => {
                        let mut s = Vec::with_capacity(voices.len());
                        let (mut lo, mut hi) = (0usize, voices.len() - 1);
                        while lo <= hi {
                            s.push(voices[lo]);
                            if lo < hi {
                                s.push(voices[hi]);
                            }
                            lo += 1;
                            if hi == 0 {
                                break;
                            }
                            hi -= 1;
                        }
                        s
                    }
                };
                for (k, _) in chord {
                    out.changed.insert(k, None);
                }
                let mut t = chord_start;
                let mut i = 0usize;
                while t < chord_end {
                    let voice = seq[i % seq.len()];
                    let dur = ((step as f64 * f64::from(gate)).round() as u64)
                        .max(1)
                        .min(chord_end - t);
                    out.added.push(Hit {
                        tick: t,
                        duration: dur,
                        ..voice
                    });
                    t = t.saturating_add(step);
                    i += 1;
                }
            }
        }
        ScoreTool::Flam {
            time_offset,
            vel_ratio,
        } => {
            let off = u64::from(time_offset.max(1));
            for (k, n) in notes {
                let grace_vel = (f32::from(n.velocity) * vel_ratio).round().clamp(1., 127.) as u8;
                let grace_dur = off.min(n.duration).max(1);
                let main_tick = n.tick.saturating_add(off);
                let main_dur = n.duration.saturating_sub(off).max(1);
                out.changed.insert(
                    k,
                    Some(Hit {
                        tick: main_tick,
                        duration: main_dur,
                        ..n
                    }),
                );
                out.added.push(Hit {
                    tick: n.tick,
                    duration: grace_dur,
                    velocity: grace_vel,
                    ..n
                });
            }
        }
        ScoreTool::Limit {
            min_pitch,
            max_pitch,
            wrap,
            scale_snap,
        } => {
            let lo = min_pitch.min(max_pitch).min(127);
            let hi = min_pitch.max(max_pitch).min(127);
            for (k, n) in notes {
                let mut p = i32::from(n.pitch);
                if wrap {
                    while p < i32::from(lo) && p + 12 <= i32::from(hi) {
                        p += 12;
                    }
                    while p > i32::from(hi) && p - 12 >= i32::from(lo) {
                        p -= 12;
                    }
                }
                let mut p = p.clamp(i32::from(lo), i32::from(hi)) as u8;
                if scale_snap {
                    let snapped = snap_to_scale(p, scale_root, scale_kind);
                    p = if (lo..=hi).contains(&snapped) {
                        snapped
                    } else {
                        (lo..=hi)
                            .filter(|&cand| in_scale(cand, scale_root, scale_kind))
                            .min_by_key(|&cand| cand.abs_diff(p))
                            .unwrap_or(p)
                    };
                }
                out.changed.insert(k, Some(Hit { pitch: p, ..n }));
            }
        }
        ScoreTool::ScaleLevels {
            target,
            multiply,
            offset,
            center,
        } => {
            let off = if target == ControlTarget::FinePitch {
                offset * 12
            } else {
                offset
            };
            for (k, mut m) in notes {
                let cur = target.read(&m);
                let next = (f64::from(center)
                    + f64::from(cur - center) * f64::from(multiply)
                    + f64::from(off))
                .round() as i32;
                target.write(&mut m, next);
                out.changed.insert(k, Some(m));
            }
        }
    }
    out
}

/// Quick quantize (`Ctrl+Q` start & end, `Shift+Q` start only).
fn quick_quantize(
    own: &BTreeMap<String, Hit>,
    targets: &[String],
    q: u64,
    quantize_end: bool,
) -> BTreeMap<String, Option<Hit>> {
    let q = q.max(1);
    let mut out = BTreeMap::new();
    for k in targets {
        let Some(&n) = own.get(k) else {
            continue;
        };
        let tick = nearest(n.tick as f64, q).max(0) as u64;
        let duration = if quantize_end {
            let end = nearest(n.end() as f64, q).max(tick as i64 + q as i64) as u64;
            end - tick
        } else {
            n.duration
        };
        out.insert(
            k.clone(),
            Some(Hit {
                tick,
                duration,
                ..n
            }),
        );
    }
    out
}

/// Quick legato (`Ctrl+L`): extend/trim each note to meet the next note's start.
fn quick_legato(own: &BTreeMap<String, Hit>, targets: &[String]) -> BTreeMap<String, Option<Hit>> {
    let mut list: Vec<(&String, Hit)> = targets
        .iter()
        .filter_map(|k| own.get(k).map(|&n| (k, n)))
        .collect();
    list.sort_by(|a, b| a.1.tick.cmp(&b.1.tick).then(a.1.pitch.cmp(&b.1.pitch)));
    let mut out = BTreeMap::new();
    for (i, &(k, n)) in list.iter().enumerate() {
        if let Some(next_tick) = list[i + 1..]
            .iter()
            .find(|(_, m)| m.tick > n.tick)
            .map(|(_, m)| m.tick)
        {
            out.insert(
                k.clone(),
                Some(Hit {
                    duration: next_tick - n.tick,
                    ..n
                }),
            );
        }
    }
    out
}

/// Glue (`Ctrl+G`): merge touching/overlapping notes of the same pitch.
fn quick_glue(own: &BTreeMap<String, Hit>, targets: &[String]) -> BTreeMap<String, Option<Hit>> {
    let mut by_pitch: BTreeMap<u8, Vec<(String, Hit)>> = BTreeMap::new();
    for k in targets {
        if let Some(&n) = own.get(k) {
            by_pitch.entry(n.pitch).or_default().push((k.clone(), n));
        }
    }
    let mut out = BTreeMap::new();
    for (_, mut row) in by_pitch {
        row.sort_by(|a, b| a.1.tick.cmp(&b.1.tick).then(a.0.cmp(&b.0)));
        let mut iter = row.into_iter();
        let Some((mut cur_key, mut cur)) = iter.next() else {
            continue;
        };
        let mut merged = false;
        for (k, next) in iter {
            if next.tick <= cur.end() {
                cur.duration = cur.end().max(next.end()) - cur.tick;
                out.insert(k, None);
                merged = true;
            } else {
                if merged {
                    out.insert(cur_key, Some(cur));
                }
                cur_key = k;
                cur = next;
                merged = false;
            }
        }
        if merged {
            out.insert(cur_key, Some(cur));
        }
    }
    out
}

/// Quick chop (`Ctrl+U`): slice target notes at every snap grid line inside them.
fn quick_chop(
    own: &BTreeMap<String, Hit>,
    targets: &[String],
    q: u64,
    channel: &str,
) -> BTreeMap<String, Option<Note>> {
    let q = q.max(1);
    let mut out = BTreeMap::new();
    for k in targets {
        let Some(&n) = own.get(k) else {
            continue;
        };
        let end = n.end();
        let first_cut = (n.tick / q + 1).saturating_mul(q);
        if first_cut >= end {
            continue;
        }
        out.insert(
            k.clone(),
            Some(
                Hit {
                    duration: first_cut - n.tick,
                    ..n
                }
                .note(channel),
            ),
        );
        let mut t = first_cut;
        while t < end {
            let stop = (t + q).min(end);
            out.insert(
                fresh_id(),
                Some(
                    Hit {
                        tick: t,
                        duration: stop - t,
                        ..n
                    }
                    .note(channel),
                ),
            );
            t = stop;
        }
    }
    out
}

/// Rotate selected notes horizontally within their bounding span (`Ctrl+Shift+Left/Right`).
fn rotate_notes(
    own: &BTreeMap<String, Hit>,
    targets: &[String],
    dir: i64,
    step: u64,
) -> BTreeMap<String, Option<Hit>> {
    let notes: Vec<(&String, Hit)> = targets
        .iter()
        .filter_map(|k| own.get(k).map(|&n| (k, n)))
        .collect();
    if notes.is_empty() {
        return BTreeMap::new();
    }
    let min_tick = notes.iter().map(|(_, n)| n.tick).min().unwrap_or(0);
    let max_end = notes.iter().map(|(_, n)| n.end()).max().unwrap_or(0);
    let span = max_end.saturating_sub(min_tick);
    if span == 0 {
        return BTreeMap::new();
    }
    let delta = dir * step.max(1) as i64;
    let mut out = BTreeMap::new();
    for (k, n) in notes {
        let rel = (n.tick - min_tick) as i64;
        let next_rel = (rel + delta).rem_euclid(span as i64) as u64;
        out.insert(
            k.clone(),
            Some(Hit {
                tick: min_tick + next_rel,
                ..n
            }),
        );
    }
    out
}

/// egui's drag delta is per frame and zero on release. Keep the press
/// position until the release frame, including the last bit of motion.
fn displacement(hit: &Response) -> Vec2 {
    let key = hit.id.with("press");
    if hit.drag_started() {
        if let Some(origin) = hit.ctx.input(|i| i.pointer.press_origin()) {
            hit.ctx.data_mut(|d| d.insert_temp(key, origin));
        }
    }
    let origin = hit.ctx.data_mut(|d| {
        let start = d.get_temp::<Pos2>(key);
        if hit.drag_stopped() {
            d.remove::<Pos2>(key);
        }
        start
    });
    origin
        .zip(hit.ctx.input(|i| i.pointer.latest_pos()))
        .map_or(Vec2::ZERO, |(a, b)| b - a)
}

/// FL Studio draws a note with its name, color group tint, mute dimming and a
/// velocity bar along its bottom.
fn paint_note(p: &Painter, r: Rect, n: &Hit, fill: Color32, outline: Color32) {
    let (fill, outline) = if n.mute {
        (blend(fill, GROUND, 0.58), blend(outline, GROUND, 0.45))
    } else {
        (fill, outline)
    };
    p.block(r, 2, fill);
    p.outline(r, 2, outline);
    let ink = if n.mute {
        blend(fill, WHITE, 0.35)
    } else {
        blend(fill, DARK, 0.78)
    };
    if r.width() >= 26. {
        p.with_clip_rect(r.intersect(p.clip_rect())).label(
            r.left_top() + vec2(3., 0.5),
            Align2::LEFT_TOP,
            &style::note_name(i32::from(n.pitch)),
            10.,
            ink,
        );
    }
    if r.width() >= 9. {
        let w = (r.width() - 4.) * f32::from(n.velocity) / 127.;
        p.block(
            Rect::from_min_size(pos2(r.left() + 2., r.bottom() - 3.5), vec2(w, 2.)),
            0,
            blend(fill, DARK, 0.5),
        );
    }
    if n.mute {
        let mid = r.center().y;
        p.line_segment(
            [pos2(r.left() + 2., mid), pos2(r.right() - 2., mid)],
            Stroke::new(1_f32, blend(fill, WHITE, 0.45)),
        );
    }
}

fn black(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

/// Where a white key's wide end reaches, top and bottom. As on a piano, it
/// runs halfway into each black key beside it.
fn reach(g: &Roll, pitch: u8) -> (f32, f32) {
    let top = g.top(pitch);
    let up = if pitch < 127 && black(pitch + 1) {
        top - g.row / 2.
    } else {
        top
    };
    let down = if pitch > 0 && black(pitch - 1) {
        top + g.row * 1.5
    } else {
        top + g.row
    };
    (up, down)
}

/// The key at a point on the keyboard. Past the black keys' ends, each
/// white key widens around them, so a press there plays the white key.
fn key_at(g: &Roll, keys: Rect, at: Pos2) -> u8 {
    let pitch = g.pitch(at.y);
    if !black(pitch) || at.x < keys.left() + keys.width() * BLACK {
        pitch
    } else if at.y < g.top(pitch) + g.row / 2. {
        pitch + 1
    } else {
        pitch - 1
    }
}

/// A rectangle shaded between the colors at its corners, top then bottom.
fn shade(p: &Painter, r: Rect, [top, bottom]: [[Color32; 2]; 2]) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(r.left_top(), top[0]);
    mesh.colored_vertex(r.right_top(), top[1]);
    mesh.colored_vertex(r.left_bottom(), bottom[0]);
    mesh.colored_vertex(r.right_bottom(), bottom[1]);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    p.add(Shape::mesh(mesh));
}

/// FL Studio's piano keyboard. Each white key is notched around the black
/// keys beside it, and the key the mouse holds down lights up in its whole
/// shape.
fn paint_keys(p: &Painter, g: &Roll, keys: Rect, held: Option<u8>) {
    p.block(keys, 0, PANEL);
    let hi = g.pitch(keys.top());
    let lo = g.pitch(keys.bottom() - 0.5);
    let notch = keys.left() + keys.width() * BLACK;
    let across =
        |[left, right]: [Color32; 2], x: f32| blend(left, right, (x - keys.left()) / keys.width());
    for pitch in lo.saturating_sub(1)..=hi.saturating_add(1).min(127) {
        if black(pitch) {
            continue;
        }
        let colors = if held == Some(pitch) {
            LIT
        } else if pitch % 12 == 0 {
            OCTAVE
        } else {
            IVORY
        };
        let top = g.top(pitch);
        let narrow = [colors[0], across(colors, notch)];
        let row = Rect::from_min_max(pos2(keys.left(), top), pos2(notch, top + g.row));
        shade(p, row, [narrow, narrow]);
        let (up, down) = reach(g, pitch);
        let middle = (up + down) / 2.;
        let wide = [across(colors, notch), colors[1]];
        let rim = wide.map(|c| blend(c, Color32::BLACK, 0.03));
        let upper = Rect::from_min_max(pos2(notch, up), pos2(keys.right(), middle));
        let lower = Rect::from_min_max(pos2(notch, middle), pos2(keys.right(), down));
        shade(p, upper, [rim, wide]);
        shade(p, lower, [wide, rim]);
        if matches!(pitch % 12, 0 | 5) {
            let line = if pitch % 12 == 0 {
                rgb(0x9c9fa5)
            } else {
                rgb(0xb7bbc0)
            };
            let y = top + g.row;
            p.rule(pos2(keys.left(), y), pos2(keys.right(), y), line);
        }
        if pitch % 12 == 0 {
            p.label(
                pos2(keys.right() - 4., middle),
                Align2::RIGHT_CENTER,
                &style::note_name(i32::from(pitch)),
                10.,
                rgb(0x34415b),
            );
        }
    }
    for pitch in (lo..=hi).filter(|p| black(*p)) {
        let colors = if held == Some(pitch) { LIT } else { EBONY };
        let top = g.top(pitch);
        let key = Rect::from_min_max(pos2(keys.left(), top), pos2(notch, top + g.row));
        shade(p, key, [colors, colors]);
    }
    p.rule(
        keys.right_top() - vec2(1., 0.),
        keys.right_bottom() - vec2(1., 0.),
        rgb(0x7b7f86),
    );
    p.rule(keys.right_top(), keys.right_bottom(), DARK);
}

/// A title bar menu's rows, as short as the window menu's.
fn menu_rows(ui: &mut Ui) {
    let s = ui.spacing_mut();
    s.interact_size.y = 22.;
    s.item_spacing.y = 0.;
    s.button_padding = vec2(8., 2.);
    ui.set_min_width(160.);
}

impl Studio {
    /// Draws the Piano roll window: its title, tools, menus, body and dialogs.
    pub(super) fn roll(&mut self, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages) {
        let channel = d.view.rack.iter().find(|c| c.id == self.fl.channel);
        let title = channel.map_or_else(
            || "Piano roll".to_owned(),
            |c| format!("Piano roll - {}", c.name),
        );
        bar.title(title.clone());
        let menu_action = self.roll_window_menu(bar);
        let (after_tools, tool_action) = self.roll_tools(ui, bar);
        if let Some((title_x, center_y)) = after_tools {
            self.roll_channels(ui, bar, d, title_x, center_y, &title);
        }
        let pattern = self.fl.pattern.clone();
        let channel = channel.map(|c| c.id.clone());
        let st = &mut self.fl.roll;
        // A new pattern or channel lets go of the selection and open dialogs.
        let shown = (pattern.clone(), self.fl.channel.clone());
        if st.shown != shown {
            st.shown = shown;
            st.picked.clear();
            st.chose = true;
            st.note_prop = None;
            st.score_tool = None;
            st.cancel();
        }
        // Esc, and a new revision of the song, end the gesture under way.
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        let stop = escape || self.suppressed || self.reloading || self.pages.needs_refresh;
        if escape {
            st.note_prop = None;
            st.score_tool = None;
        }
        if stop && !st.stopped {
            st.cancel();
        }
        st.stopped = stop;
        let before = st.picked.clone();
        match (d.playlist.patterns.get(&pattern), channel) {
            (Some(p), Some(c)) if !bar.minimized() => {
                if let Some(action) = menu_action.or(tool_action) {
                    let cell = (CELL * self.fl.roll.zoom.exp2()).clamp(2., 512.);
                    let unit =
                        self.fl
                            .roll
                            .snap
                            .ticks_with_global(cell, s.meter, self.fl.global_snap);
                    let own: BTreeMap<String, Hit> = p
                        .events
                        .iter()
                        .filter(|(_, n)| n.channel == c)
                        .map(|(k, n)| (k.clone(), Hit::of(n)))
                        .collect();
                    self.roll_run_action(action, d, &pattern, p, &c, &own, unit, s.meter);
                }
                self.piano_roll(ui, bar.focused(), s, d, &pattern, p, &c);
            }
            (p, _) if !bar.minimized() => {
                let why = if p.is_none() {
                    "Add a pattern to write notes in."
                } else {
                    "Add a channel to play the notes."
                };
                ui.painter().label(
                    ui.max_rect().center(),
                    Align2::CENTER_CENTER,
                    why,
                    13.,
                    QUIET,
                );
            }
            _ => {}
        }
        self.roll_focus(&pattern, &before);
    }

    /// Window `▸` menu: ghost channels, editable ghosts, scale highlighting &
    /// scale selector, left-edge resize toggle and time marker.
    fn roll_window_menu(&mut self, bar: &mut TitleBar) -> Option<RollAction> {
        let mut action = None;
        bar.menu(|ui| {
            let mut ghosts = self.fl.roll.show_ghosts;
            let g_resp = ui.checkbox(&mut ghosts, "Ghost channels   Alt+V");
            self.pages.probe("roll-menu-ghosts", g_resp.rect.center());
            if g_resp.clicked() {
                self.fl.roll.show_ghosts = ghosts;
            }
            let mut editable = self.fl.roll.editable_ghosts;
            let e_resp = ui.checkbox(&mut editable, "Editable ghosts   Ctrl+Alt+V");
            self.pages
                .probe("roll-menu-editable-ghosts", e_resp.rect.center());
            if e_resp.clicked() {
                self.fl.roll.editable_ghosts = editable;
            }
            let mut scale_on = self.fl.roll.scale_highlight;
            let s_resp = ui.checkbox(&mut scale_on, "Scale highlighting   Alt+B");
            self.pages.probe("roll-menu-scale", s_resp.rect.center());
            if s_resp.clicked() {
                self.fl.roll.scale_highlight = scale_on;
            }
            ui.menu_button(
                format!(
                    "Scale: {} {}",
                    ROOT_NAMES[usize::from(self.fl.roll.scale_root % 12)],
                    self.fl.roll.scale_kind.name()
                ),
                |ui| {
                    ui.label("Root note");
                    Grid::new("roll-scale-roots")
                        .spacing(vec2(2., 2.))
                        .show(ui, |ui| {
                            for (i, &name) in ROOT_NAMES.iter().enumerate() {
                                let sel = self.fl.roll.scale_root == i as u8;
                                let r = ui.selectable_label(sel, name);
                                self.pages
                                    .probe(&format!("roll-scale-root-{name}"), r.rect.center());
                                if r.clicked() {
                                    self.fl.roll.scale_root = i as u8;
                                    self.fl.roll.scale_highlight = true;
                                }
                                if (i + 1) % 6 == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                    ui.separator();
                    ui.label("Scale");
                    for kind in ScaleKind::ALL {
                        let sel = self.fl.roll.scale_kind == kind;
                        let r = ui.selectable_label(sel, kind.name());
                        self.pages
                            .probe(&format!("roll-scale-{}", kind.name()), r.rect.center());
                        if r.clicked() {
                            self.fl.roll.scale_kind = kind;
                            self.fl.roll.scale_highlight = true;
                        }
                    }
                },
            );
            let mut allow_left = self.fl.allow_left_resize;
            if ui
                .checkbox(&mut allow_left, "Allow resizing from left")
                .clicked()
            {
                self.fl.allow_left_resize = allow_left;
            }
            ui.separator();
            if ui
                .add(Button::new("Add time marker").shortcut_text("Alt+T"))
                .clicked()
            {
                action = Some(RollAction::AddMarker);
                ui.close_menu();
            }
        });
        action
    }

    /// Selected notes are what a request to the agent is about. Letting go
    /// of them lets go of that focus, unless another window has taken it.
    fn roll_focus(&mut self, pattern: &str, before: &BTreeSet<String>) {
        let st = &mut self.fl.roll;
        if !std::mem::take(&mut st.chose) && st.picked == *before {
            return;
        }
        if st.picked.is_empty() {
            if matches!(self.fl.focus, Focus::Notes { .. }) {
                self.focus(Focus::None);
            }
        } else {
            let events = st.picked.iter().cloned().collect();
            self.focus(Focus::Notes {
                pattern: pattern.into(),
                events,
            });
        }
    }

    /// The snap menu, Tools wrench menu, all 9 FL Studio tools and the
    /// 16-color note group swatch in the title bar. Returns the title's
    /// starting `(x, center_y)` and any action chosen from the Tools menu.
    fn roll_tools(
        &mut self,
        ui: &mut Ui,
        bar: &mut TitleBar,
    ) -> (Option<(f32, f32)>, Option<RollAction>) {
        let snap = self.fl.roll.snap;
        let magnet = bar.tool(ph::MAGNET, &format!("Snap: {}", snap.name()), false);
        self.pages.probe("roll-snap", magnet.rect.center());
        if magnet.hovered() {
            self.hint(format!("Snap to grid   {}", snap.name()));
        }
        let menu = Id::new("roll-snap-menu");
        if magnet.clicked() {
            ui.memory_mut(|m| m.toggle_popup(menu));
        }
        popup_below_widget(ui, menu, &magnet, PopupCloseBehavior::CloseOnClick, |ui| {
            menu_rows(ui);
            for choice in Snap::ALL {
                let item = ui.selectable_label(snap == choice, choice.name());
                self.pages
                    .probe(&format!("roll-snap-{}", choice.key()), item.rect.center());
                if item.clicked() {
                    self.fl.roll.snap = choice;
                }
            }
        });

        let mut action = None;
        let wrench = bar.tool(ph::WRENCH, "Tools", self.fl.roll.score_tool.is_some());
        self.pages.probe("roll-tools", wrench.rect.center());
        if wrench.hovered() {
            self.hint("Tools   Quantize, Flip, Strum, Arpeggiate, Scale levels…");
        }
        let tools_menu = Id::new("roll-tools-menu");
        if wrench.clicked() {
            ui.memory_mut(|m| m.toggle_popup(tools_menu));
        }
        let lane_target = self.fl.roll.lane_target;
        popup_below_widget(
            ui,
            tools_menu,
            &wrench,
            PopupCloseBehavior::CloseOnClick,
            |ui| {
                menu_rows(ui);
                let mut item = |ui: &mut Ui, key: &str, label: &str, shortcut: &str| {
                    let b = ui.add(Button::new(label).shortcut_text(shortcut));
                    self.pages
                        .probe(&format!("roll-tool-{key}"), b.rect.center());
                    b.clicked()
                };
                if item(ui, "quantize", "Quantize…", "Alt+Q") {
                    action = Some(RollAction::OpenTool(ScoreTool::quantize()));
                }
                if item(ui, "articulate", "Articulate…", "Alt+L") {
                    action = Some(RollAction::OpenTool(ScoreTool::articulate()));
                }
                if item(ui, "chop", "Chop…", "Alt+U") {
                    action = Some(RollAction::OpenTool(ScoreTool::chop()));
                }
                if item(ui, "flip", "Flip…", "Alt+Y") {
                    action = Some(RollAction::OpenTool(ScoreTool::flip()));
                }
                if item(ui, "randomize", "Randomize…", "Alt+R") {
                    action = Some(RollAction::OpenTool(ScoreTool::randomize()));
                }
                if item(ui, "strum", "Strum…", "Alt+S") {
                    action = Some(RollAction::OpenTool(ScoreTool::strum()));
                }
                if item(ui, "arpeggiate", "Arpeggiate…", "Alt+A") {
                    action = Some(RollAction::OpenTool(ScoreTool::arpeggiate()));
                }
                if item(ui, "flam", "Flam…", "Alt+F") {
                    action = Some(RollAction::OpenTool(ScoreTool::flam()));
                }
                if item(ui, "limit", "Limit…", "Alt+K") {
                    action = Some(RollAction::OpenTool(ScoreTool::limit()));
                }
                if item(ui, "scale-levels", "Scale levels…", "Alt+X") {
                    action = Some(RollAction::OpenTool(ScoreTool::scale_levels(lane_target)));
                }
                ui.separator();
                if item(ui, "quick-quantize", "Quick quantize", "Ctrl+Q") {
                    action = Some(RollAction::QuickQuantize { end: true });
                }
                if item(
                    ui,
                    "quick-quantize-start",
                    "Quick quantize start",
                    "Shift+Q",
                ) {
                    action = Some(RollAction::QuickQuantize { end: false });
                }
                if item(ui, "quick-legato", "Quick legato", "Ctrl+L") {
                    action = Some(RollAction::QuickLegato);
                }
                if item(ui, "glue", "Glue", "Ctrl+G") {
                    action = Some(RollAction::Glue);
                }
                if item(ui, "quick-chop", "Quick chop", "Ctrl+U") {
                    action = Some(RollAction::QuickChop);
                }
                if item(ui, "discard-lengths", "Discard lengths", "Shift+D") {
                    action = Some(RollAction::DiscardLengths);
                }
                if item(ui, "duplicate", "Duplicate", "Ctrl+B") {
                    action = Some(RollAction::Duplicate);
                }
                if item(ui, "mute-selected", "Mute selected", "Alt+M") {
                    action = Some(RollAction::MuteSelected(true));
                }
                if item(ui, "unmute-selected", "Unmute selected", "Shift+Alt+M") {
                    action = Some(RollAction::MuteSelected(false));
                }
                if item(ui, "recolor", "Change color to active", "Alt+C") {
                    action = Some(RollAction::RecolorSelected);
                }
                if item(ui, "select-color", "Select by active color", "Shift+C") {
                    action = Some(RollAction::SelectByColor);
                }
                if item(ui, "invert", "Invert selection", "Shift+I") {
                    action = Some(RollAction::InvertSelection);
                }
            },
        );

        let mut last = wrench;
        for tool in Tool::ALL {
            let tip = format!("{}   {}", tool.name(), tool.key().name());
            let response = bar.tool(tool.glyph(), &tip, self.fl.roll.tool == tool);
            self.pages.probe(
                &format!("roll-{}", tool.probe_key()),
                response.rect.center(),
            );
            if response.hovered() {
                self.hint(tip);
            }
            if response.clicked() {
                self.fl.roll.tool = tool;
            }
            last = response;
        }

        let mut after = last
            .rect
            .is_positive()
            .then(|| (last.rect.right() + 6., last.rect.center().y));

        let active_color = self.fl.roll.active_color.min(15);
        if let Some(swatch) = bar.custom(20., |ui, r| {
            let resp = ui
                .interact(r, Id::new("roll-color-swatch"), Sense::click())
                .on_hover_text(format!("Note color group {} (1–16)", active_color + 1));
            let (fill, rim) = note_color(active_color);
            let box_r = r.shrink(1.);
            ui.painter().block(box_r, 3, fill);
            ui.painter()
                .outline(box_r, 3, if resp.hovered() { WHITE } else { rim });
            ui.painter().bold(
                box_r.center(),
                Align2::CENTER_CENTER,
                &format!("{}", active_color + 1),
                10.,
                blend(fill, DARK, 0.8),
            );
            resp
        }) {
            self.pages.probe("roll-color", swatch.rect.center());
            if swatch.hovered() {
                self.hint(format!(
                    "Note color group {}   click to pick, wheel to cycle",
                    active_color + 1
                ));
                let wheel = ui.input(|i| i.raw_scroll_delta.y);
                if wheel != 0. {
                    self.fl.roll.active_color = if wheel > 0. {
                        (active_color + 15) % 16
                    } else {
                        (active_color + 1) % 16
                    };
                    ui.input_mut(|i| {
                        i.raw_scroll_delta = Vec2::ZERO;
                        i.smooth_scroll_delta = Vec2::ZERO;
                    });
                }
            }
            if swatch.secondary_clicked() {
                self.fl.roll.active_color = (active_color + 1) % 16;
            }
            let cmenu = Id::new("roll-color-menu");
            if swatch.clicked() {
                ui.memory_mut(|m| m.toggle_popup(cmenu));
            }
            popup_below_widget(ui, cmenu, &swatch, PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(116.);
                Grid::new("roll-color-grid")
                    .spacing(vec2(4., 4.))
                    .show(ui, |ui| {
                        for i in 0u8..16 {
                            let (fill, rim) = note_color(i);
                            let (r, resp) = ui.allocate_exact_size(vec2(24., 20.), Sense::click());
                            ui.painter().block(r, 3, fill);
                            ui.painter().outline(
                                r,
                                3,
                                if i == self.fl.roll.active_color {
                                    WHITE
                                } else {
                                    rim
                                },
                            );
                            ui.painter().bold(
                                r.center(),
                                Align2::CENTER_CENTER,
                                &format!("{}", i + 1),
                                10.5,
                                blend(fill, DARK, 0.8),
                            );
                            self.pages
                                .probe(&format!("roll-color-{}", i + 1), r.center());
                            if resp.clicked() {
                                self.fl.roll.active_color = i;
                            }
                            if (i + 1) % 4 == 0 {
                                ui.end_row();
                            }
                        }
                    });
            });
            after = Some((swatch.rect.right() + 8., swatch.rect.center().y));
        }

        (after, action)
    }

    /// The channel's name in the title opens FL Studio's channel menu, which
    /// ticks the channels with notes in the pattern. Mouse wheel over the
    /// title cycles channels in the rack.
    #[allow(clippy::too_many_arguments)]
    fn roll_channels(
        &mut self,
        ui: &mut Ui,
        bar: &TitleBar,
        d: &Pages,
        x: f32,
        y: f32,
        title: &str,
    ) {
        let body = ui.max_rect();
        let width = ui.fonts(|f| {
            f.layout_no_wrap(title.to_owned(), FontId::proportional(13.), WHITE)
                .size()
                .x
        });
        let room = Rect::from_min_max(pos2(x, y - 13.), pos2(body.right() - 84., y + 13.));
        let target = Rect::from_min_max(pos2(x, y - 13.), pos2(x + width + 14., y + 13.))
            .intersect(room)
            .intersect(Rect::from_x_y_ranges(
                ui.clip_rect().x_range(),
                room.y_range(),
            ));
        if !target.is_positive() {
            return;
        }
        let arrow = pos2(x + width + 8., y);
        if target.contains(arrow) {
            let ink = if bar.focused() { WHITE } else { QUIET };
            Painter::new(ui.ctx().clone(), ui.layer_id(), target).add(Shape::convex_polygon(
                vec![
                    arrow + vec2(-2., -4.),
                    arrow + vec2(3., 0.),
                    arrow + vec2(-2., 4.),
                ],
                ink,
                Stroke::NONE,
            ));
        }
        let mut top = ui.new_child(UiBuilder::new().id_salt("roll-title").max_rect(target));
        top.set_clip_rect(target);
        let response = top.interact(target, Id::new("roll-channel"), Sense::click());
        self.pages.probe("roll-channel", target.center());
        if response.hovered() {
            self.hint("Channel   click for menu, wheel to switch");
            let wheel = ui.input(|i| i.raw_scroll_delta.y);
            if wheel != 0. && d.view.rack.len() > 1 {
                if let Some(pos) = d.view.rack.iter().position(|c| c.id == self.fl.channel) {
                    let next = if wheel > 0. {
                        pos.saturating_sub(1)
                    } else {
                        (pos + 1).min(d.view.rack.len() - 1)
                    };
                    if next != pos {
                        let id = d.view.rack[next].id.clone();
                        self.select_channel(&id);
                    }
                }
                ui.input_mut(|i| {
                    i.raw_scroll_delta = Vec2::ZERO;
                    i.smooth_scroll_delta = Vec2::ZERO;
                });
            }
        }
        let menu = Id::new("roll-channel-menu");
        if response.clicked() {
            ui.memory_mut(|m| m.toggle_popup(menu));
        }
        let used: &[String] = d
            .view
            .patterns
            .iter()
            .find(|p| p.id == self.fl.pattern)
            .map_or(&[][..], |p| p.channels.as_slice());
        let mut chosen = None;
        popup_below_widget(
            ui,
            menu,
            &response,
            PopupCloseBehavior::CloseOnClick,
            |ui| {
                menu_rows(ui);
                for c in &d.view.rack {
                    let item =
                        ui.selectable_label(c.id == self.fl.channel, format!("      {}", c.name));
                    self.pages
                        .probe(&format!("roll-channel-{}", c.id), item.rect.center());
                    if used.contains(&c.id) {
                        let at = pos2(item.rect.left() + 12., item.rect.center().y);
                        ui.painter().label(
                            at,
                            Align2::CENTER_CENTER,
                            ph::CHECK,
                            13.,
                            controls::GREEN,
                        );
                        self.pages.probe(&format!("roll-tick-{}", c.id), at);
                    }
                    if item.clicked() {
                        chosen = Some(c.id.clone());
                    }
                }
            },
        );
        if let Some(id) = chosen {
            self.select_channel(&id);
        }
    }

    /// Executes an action from the Tools wrench menu, window menu or shortcut.
    #[allow(clippy::too_many_arguments)]
    fn roll_run_action(
        &mut self,
        action: RollAction,
        d: &Pages,
        pattern_id: &str,
        pattern: &Pattern,
        channel: &str,
        own: &BTreeMap<String, Hit>,
        unit: u64,
        meter: Meter,
    ) {
        let targets: Vec<String> = if self.fl.roll.picked.is_empty() {
            own.keys().cloned().collect()
        } else {
            self.fl.roll.picked.iter().cloned().collect()
        };
        let q = if unit > 1 { unit } else { STEP };
        match action {
            RollAction::OpenTool(tool) => {
                if !targets.is_empty() {
                    self.fl.roll.note_prop = None;
                    self.fl.roll.score_tool = Some(ScoreToolState {
                        pattern: pattern_id.to_owned(),
                        channel: channel.to_owned(),
                        targets,
                        tool,
                    });
                }
            }
            RollAction::QuickQuantize { end } => {
                let changed = quick_quantize(own, &targets, q, end);
                self.roll_commit(pattern_id, pattern, channel, Commit::Change(changed));
            }
            RollAction::QuickLegato => {
                let changed = quick_legato(own, &targets);
                self.roll_commit(pattern_id, pattern, channel, Commit::Change(changed));
            }
            RollAction::Glue => {
                let changed = quick_glue(own, &targets);
                self.roll_commit(pattern_id, pattern, channel, Commit::Change(changed));
            }
            RollAction::QuickChop => {
                let edits = quick_chop(own, &targets, q, channel);
                self.roll_commit(pattern_id, pattern, channel, Commit::SetNotes(edits));
            }
            RollAction::DiscardLengths => {
                let mut changed = BTreeMap::new();
                for k in &targets {
                    if let Some(&n) = own.get(k) {
                        changed.insert(k.clone(), Some(Hit { duration: q, ..n }));
                    }
                }
                self.roll_commit(pattern_id, pattern, channel, Commit::Change(changed));
            }
            RollAction::Duplicate => {
                let notes: Vec<Hit> = targets.iter().filter_map(|k| own.get(k).copied()).collect();
                if notes.is_empty() {
                    return;
                }
                let min_tick = notes.iter().map(|n| n.tick).min().unwrap_or(0);
                let max_end = notes.iter().map(|n| n.end()).max().unwrap_or(0);
                let bar = meter.bar();
                let shift = if self.fl.roll.picked.is_empty() {
                    let start_bar = (min_tick / bar) * bar;
                    let end_bar = max_end.div_ceil(bar).max(start_bar / bar + 1) * bar;
                    end_bar - start_bar
                } else {
                    (max_end - min_tick).max(q)
                };
                let copies: Vec<Hit> = notes
                    .into_iter()
                    .map(|n| Hit {
                        tick: n.tick.saturating_add(shift),
                        ..n
                    })
                    .collect();
                self.roll_commit(pattern_id, pattern, channel, Commit::Copy(copies));
            }
            RollAction::MuteSelected(mute) => {
                let mut changed = BTreeMap::new();
                for k in &targets {
                    if let Some(&n) = own.get(k) {
                        if n.mute != mute {
                            changed.insert(k.clone(), Some(Hit { mute, ..n }));
                        }
                    }
                }
                self.roll_commit(pattern_id, pattern, channel, Commit::Change(changed));
            }
            RollAction::RecolorSelected => {
                let color = self.fl.roll.active_color.min(15);
                let mut changed = BTreeMap::new();
                for k in &self.fl.roll.picked {
                    if let Some(&n) = own.get(k) {
                        if n.color != color {
                            changed.insert(k.clone(), Some(Hit { color, ..n }));
                        }
                    }
                }
                self.roll_commit(pattern_id, pattern, channel, Commit::Change(changed));
            }
            RollAction::SelectByColor => {
                let color = self.fl.roll.active_color.min(15);
                let matching = own
                    .iter()
                    .filter(|(_, n)| n.color == color)
                    .map(|(k, _)| k.clone());
                self.fl.roll.pick(matching);
            }
            RollAction::InvertSelection => {
                let inverted: Vec<String> = own
                    .keys()
                    .filter(|k| !self.fl.roll.picked.contains(*k))
                    .cloned()
                    .collect();
                self.fl.roll.pick(inverted);
            }
            RollAction::AddMarker => self.roll_add_marker(d, pattern_id),
        }
    }

    /// FL Studio's Piano roll for a channel's notes in a pattern, with the
    /// other channels' notes as ghost notes.
    #[allow(clippy::too_many_arguments)]
    fn piano_roll(
        &mut self,
        ui: &mut Ui,
        focused: bool,
        s: &Song,
        d: &Pages,
        id: &str,
        pattern: &Pattern,
        channel: &str,
    ) {
        let meter = s.meter;
        let length = pattern.length(meter.bar());
        let own: BTreeMap<String, Hit> = pattern
            .events
            .iter()
            .filter(|(_, n)| n.channel == channel)
            .map(|(k, n)| (k.clone(), Hit::of(n)))
            .collect();
        let ghosts: Vec<(&String, &String, Hit)> = pattern
            .events
            .iter()
            .filter(|(_, n)| n.channel != channel)
            .map(|(k, n)| (k, &n.channel, Hit::of(n)))
            .collect();
        // The selection holds this channel's notes that remain.
        self.fl.roll.picked.retain(|k| own.contains_key(k));
        // Drop stale dialogs if their note/pattern disappeared.
        if self
            .fl
            .roll
            .note_prop
            .as_ref()
            .is_some_and(|np| np.pattern != id || !pattern.events.contains_key(&np.key))
        {
            self.fl.roll.note_prop = None;
        }
        if self
            .fl
            .roll
            .score_tool
            .as_ref()
            .is_some_and(|st| st.pattern != id || st.channel != channel)
        {
            self.fl.roll.score_tool = None;
        }

        // A gesture keeps the meaning of the keys held when it began.
        let area = ui.max_rect();
        ui.input(|i| {
            for event in &i.events {
                if let eframe::egui::Event::PointerButton {
                    pos,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    if area.contains(*pos) {
                        self.fl.roll.press = *modifiers;
                    }
                }
            }
        });
        let cell = (CELL * self.fl.roll.zoom.exp2()).clamp(2., 512.);
        let row = (ROW * self.fl.roll.vzoom.exp2()).clamp(8., 40.);
        let grid = lines(cell, meter);
        // Hold Alt to place freely, as in FL Studio.
        let snap_unit = self
            .fl
            .roll
            .snap
            .ticks_with_global(cell, meter, self.fl.global_snap);
        let unit = if ui.input(|i| i.modifiers.alt) {
            1
        } else {
            snap_unit
        };
        let ep = self.fl.roll.epoch;
        let active_color = self.fl.roll.active_color.min(15);
        let base = match self.fl.roll.template {
            Some(t) => Hit {
                mute: false,
                color: active_color,
                ..t
            },
            None => Hit::fresh_default(active_color),
        };
        let full = ui.available_height();
        if full < RULER + 2. * row {
            return;
        }
        let desired_lane = if self.fl.roll.lane_compact {
            LANE_COMPACT
        } else {
            self.fl.roll.lane_height.clamp(LANE_MIN, LANE_MAX)
        };
        let max_lane = (full - RULER - 162.).max(0.);
        let lane_h = if max_lane >= LANE_MIN {
            desired_lane.min(max_lane)
        } else {
            0.
        };
        let view_h = full - RULER - lane_h;
        // The pattern and some bars after it, and at least the view.
        let wide = (f64::from((ui.available_width() - KEYS).max(0.) / cell) * STEP as f64) as u64;
        let room = (length + ROOM * meter.bar()).max(wide.div_ceil(meter.bar()) * meter.bar());
        let steps = room.div_ceil(STEP);
        let salt = ("roll", id, channel);
        let mut scroll = ScrollArea::both()
            .id_salt(salt)
            .auto_shrink([false, false])
            .drag_to_scroll(false);
        // A pattern opens on the keys that show the most of the channel's
        // notes, centered on them, or on C5 without notes. Until you
        // scroll, the view follows the window's size.
        let visited = ui.id().with(("roll-visited", id, channel));
        let opened = ui.data(|m| m.get_temp::<(f32, f32)>(visited));
        let scrolled_id = ui.make_persistent_id(Id::new(salt));
        let scrolled = opened.is_some_and(|(_, at)| {
            scroll_area::State::load(ui.ctx(), scrolled_id)
                .is_some_and(|s| (s.offset.y - at).abs() > 0.5)
        });
        if !scrolled && opened.is_none_or(|(size, _)| (size - view_h).abs() >= row) {
            let rows = (view_h / row).floor().max(1.) as u8;
            let pitches: Vec<u8> = own.values().map(|n| n.pitch).collect();
            let center = pitches
                .iter()
                .map(|&low| {
                    let inside = || {
                        pitches
                            .iter()
                            .filter(move |p| (low..low.saturating_add(rows)).contains(*p))
                    };
                    let high = inside().max().copied().unwrap_or(low);
                    (
                        inside().count(),
                        f32::from(low) + f32::from(high - low) / 2.,
                    )
                })
                .max_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)))
                .map_or(60., |(_, center)| center);
            let at = ((127. - center) * row + row / 2. - view_h / 2.).max(0.);
            scroll = scroll.vertical_scroll_offset(at);
            ui.data_mut(|m| m.insert_temp(visited, (view_h, at)));
        }
        // Ctrl+wheel / zoom-box / fit-view scroll anchor applied as the next frame starts.
        let anchor = ui.id().with(("roll-anchor", id, channel));
        if let Some((ox, oy)) = ui.data_mut(|m| m.remove_temp::<(Option<f32>, Option<f32>)>(anchor))
        {
            if let Some(x) = ox {
                scroll = scroll.horizontal_scroll_offset(x.max(0.));
            }
            if let Some(y) = oy {
                scroll = scroll.vertical_scroll_offset(y.max(0.));
            }
        }

        // Precompute live preview for any open Score tool or Note properties dialog.
        let tool_preview = self.fl.roll.score_tool.as_ref().map(|st| {
            preview_score_tool(
                &st.tool,
                &own,
                &st.targets,
                self.fl.roll.scale_root,
                self.fl.roll.scale_kind,
            )
        });
        let prop_preview = self
            .fl
            .roll
            .note_prop
            .as_ref()
            .map(|np| (np.key.clone(), np.draft));

        let mut pan_delta = Vec2::ZERO;
        let mut next_scroll: Option<(Option<f32>, Option<f32>)> = None;
        let mut view_left_tick = 0u64;

        // Capture and consume Alt+wheel BEFORE `ScrollArea::show` runs so the
        // grid never scrolls when adjusting note velocity with Alt+wheel.
        let line_speed = ui.ctx().options(|o| o.line_scroll_speed).max(1.);
        let intercepted = std::mem::take(&mut self.fl.roll_alt_wheel);
        let roll_rect = ui.available_rect_before_wrap();
        let alt_wheel_y = if intercepted != 0. {
            intercepted
        } else if ui.input(|i| {
            i.pointer
                .latest_pos()
                .is_some_and(|at| roll_rect.contains(at))
        }) {
            let (alt, ev_y, raw_y) = ui.input(|i| {
                let mut alt = i.modifiers.alt;
                let mut sum = 0.0_f32;
                for e in &i.events {
                    if let eframe::egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                    } = e
                    {
                        if modifiers.alt || i.modifiers.alt {
                            alt = true;
                            let scale = match unit {
                                eframe::egui::MouseWheelUnit::Point => 1.0,
                                eframe::egui::MouseWheelUnit::Line => line_speed,
                                eframe::egui::MouseWheelUnit::Page => line_speed * 3.0,
                            };
                            sum += delta.y * scale;
                        }
                    }
                }
                (alt, sum, i.raw_scroll_delta.y)
            });
            let y = if alt {
                if ev_y != 0. {
                    ev_y
                } else {
                    raw_y
                }
            } else {
                0.0
            };
            if y != 0. {
                ui.input_mut(|i| {
                    i.raw_scroll_delta = Vec2::ZERO;
                    i.smooth_scroll_delta = Vec2::ZERO;
                });
            }
            y
        } else {
            0.0
        };

        let out = scroll.show(ui, |ui| {
            let (area, _) = ui.allocate_exact_size(
                vec2(
                    KEYS + steps as f32 * cell + 12.,
                    RULER + 128. * row + lane_h,
                ),
                Sense::hover(),
            );
            let view = ui.clip_rect();
            let g = Roll {
                x: area.left() + KEYS,
                y: area.top() + RULER,
                cell,
                row,
            };
            let left = area.left().max(view.left());
            let top = area.top().max(view.top());
            let bottom = view.bottom() - lane_h;
            let body =
                Rect::from_min_max(pos2(left + KEYS, top + RULER), pos2(view.right(), bottom));
            let keys = Rect::from_min_max(pos2(left, top + RULER), pos2(left + KEYS, bottom));
            let ruler = Rect::from_min_max(pos2(left + KEYS, top), pos2(view.right(), top + RULER));
            let lane = Rect::from_min_max(pos2(left + KEYS, bottom), view.right_bottom());
            view_left_tick = g.tick(body.left()).max(0.) as u64;
            let pointer = ui.input(|i| i.pointer.latest_pos());
            let zoom = ui.input(|i| i.zoom_delta());
            if zoom != 1. && ui.rect_contains_pointer(body) {
                if let Some(at) = pointer {
                    let steps_in = (at.x - g.x) / cell;
                    let st = &mut self.fl.roll;
                    st.zoom = (st.zoom + zoom.log2()).clamp(-3., 5.);
                    let next = (CELL * st.zoom.exp2()).clamp(2., 512.);
                    let x = (view.left() + KEYS + steps_in * next - at.x).max(0.);
                    ui.data_mut(|m| m.insert_temp(anchor, (Some(x), None::<f32>)));
                }
            }

            // Middle-click drag pans X/Y smoothly.
            let middle_down = ui.input(|i| i.pointer.button_down(PointerButton::Middle));
            if middle_down {
                if let Some(now) = pointer {
                    if let Some(last) = self.fl.roll.middle_pan {
                        pan_delta -= now - last;
                        self.fl.roll.middle_pan = Some(now);
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    } else if body.contains(now) {
                        self.fl.roll.middle_pan = Some(now);
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    }
                }
            } else {
                self.fl.roll.middle_pan = None;
            }

            // The grid: scale highlighting or black/white rows, then snap/step/beat/bar lines.
            let p = ui.painter().with_clip_rect(body);
            p.block(body, 0, GROUND);
            let hi = g.pitch(body.top());
            let lo = g.pitch(body.bottom() - 0.5);
            let scale_on = self.fl.roll.scale_highlight;
            let scale_root = self.fl.roll.scale_root;
            let scale_kind = self.fl.roll.scale_kind;
            for pitch in lo..=hi {
                let y = g.top(pitch);
                let fill = if scale_on {
                    if pitch % 12 == scale_root % 12 {
                        SCALE_ROOT_ROW
                    } else if in_scale(pitch, scale_root, scale_kind) {
                        if black(pitch) {
                            SCALE_IN_BLACK
                        } else {
                            SCALE_IN_WHITE
                        }
                    } else {
                        SCALE_OUT_ROW
                    }
                } else if black(pitch) {
                    BLACK_ROW
                } else {
                    WHITE_ROW
                };
                p.block(
                    Rect::from_min_max(pos2(body.left(), y), pos2(body.right(), y + row)),
                    0,
                    fill,
                );
                p.rule(
                    pos2(body.left(), y + row),
                    pos2(body.right(), y + row),
                    if pitch % 12 == 0 { DARK } else { rgb(0x1f2025) },
                );
            }
            let fine = grid[0];
            let first = g.tick(body.left()).max(0.) as u64 / fine * fine;
            let last = g.tick(body.right()).max(0.) as u64;
            for t in (first..=last).step_by(fine as usize) {
                let x = g.at(t);
                let line = if t % meter.bar() == 0 {
                    rgb(0x5d606c)
                } else if t % meter.pulse() == 0 {
                    rgb(0x454852)
                } else if t % STEP == 0 {
                    rgb(0x373942)
                } else {
                    rgb(0x30323a)
                };
                p.rule(pos2(x, body.top()), pos2(x, body.bottom()), line);
            }

            // Everything the pointer can grab, bottom to top:
            // blank -> editable ghost hits (when enabled) -> own note hits -> keyboard -> ruler -> lane -> divider -> Control ▸.
            let allow_left = self.fl.allow_left_resize;
            let show_ghosts = self.fl.roll.show_ghosts;
            let editable_ghosts = show_ghosts && self.fl.roll.editable_ghosts;
            let blank = ui.interact(
                body,
                ui.id().with(("roll-blank", id, channel, ep)),
                Sense::click_and_drag(),
            );
            self.pages.probe("roll", body.center());
            let tool = self.fl.roll.tool;

            // Interactive ghost notes when editable ghosts (`Ctrl+Alt+V`) is ON.
            let mut ghost_hits: Vec<(&str, &str, Hit, Rect, Response)> = Vec::new();
            if editable_ghosts {
                for &(key, g_chan, n) in &ghosts {
                    let r = g.note(&n);
                    let target = r.intersect(body);
                    if !target.is_positive() {
                        continue;
                    }
                    let resp = ui.interact(
                        target,
                        ui.id().with(("roll-ghost", id, key, ep)),
                        Sense::click_and_drag(),
                    );
                    if let Some(at) = resp.hover_pos() {
                        if matches!(
                            tool,
                            Tool::Draw | Tool::Paint | Tool::PaintDrums | Tool::Select
                        ) && zone(r, at, allow_left) != Zone::Body
                        {
                            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        }
                        self.hint(format!(
                            "Ghost ({g_chan}) {}   Velocity {}",
                            style::note_name(i32::from(n.pitch)),
                            n.velocity
                        ));
                    }
                    ghost_hits.push((key.as_str(), g_chan.as_str(), n, r, resp));
                }
            }

            let mut hits: Vec<(&str, Hit, Rect, Response)> = Vec::new();
            for (key, n) in &own {
                let r = g.note(n);
                let target = r.intersect(body);
                if !target.is_positive() {
                    continue;
                }
                let hit = ui.interact(
                    target,
                    ui.id().with(("roll-note", id, key, ep)),
                    Sense::click_and_drag(),
                );
                self.pages.probe(&format!("hit-{key}"), target.center());
                self.pages
                    .probe(&format!("end-{key}"), pos2(r.right() - 2., r.center().y));
                self.pages
                    .probe(&format!("start-{key}"), pos2(r.left() + 2., r.center().y));
                if let Some(at) = hit.hover_pos() {
                    if matches!(
                        tool,
                        Tool::Draw | Tool::Paint | Tool::PaintDrums | Tool::Select
                    ) && zone(r, at, allow_left) != Zone::Body
                    {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    }
                    self.hint(format!(
                        "{}   Velocity {}   Group {}",
                        style::note_name(i32::from(n.pitch)),
                        n.velocity,
                        n.color + 1
                    ));
                }
                hits.push((key.as_str(), *n, r, hit));
            }
            let piano = ui.interact(
                keys,
                ui.id().with(("roll-keys", id, channel, ep)),
                Sense::click_and_drag(),
            );
            if cfg!(test) {
                for pitch in g.pitch(keys.bottom() - 0.5)..=g.pitch(keys.top()) {
                    let at = pos2(keys.left() + 10., g.top(pitch) + row / 2.);
                    self.pages.probe(&format!("key-{pitch}"), at);
                }
            }
            let ruler_resp = ui.interact(
                ruler,
                ui.id().with(("roll-ruler", id, channel, ep)),
                Sense::click_and_drag(),
            );
            self.pages.probe("roll-ruler", ruler.center());
            let velocity = (lane_h > 0.).then(|| {
                let r = ui.interact(
                    lane,
                    ui.id().with(("roll-lane", id, channel, ep)),
                    Sense::click_and_drag(),
                );
                self.pages.probe("lane", lane.center());
                r
            });
            // Resizable divider between the piano grid and the Control lane.
            if lane_h > 0. {
                let div_rect =
                    Rect::from_min_max(pos2(left, bottom - 3.), pos2(view.right(), bottom + 3.));
                let divider = ui
                    .interact(
                        div_rect,
                        Id::new("roll-lane-divider"),
                        Sense::click_and_drag(),
                    )
                    .on_hover_cursor(CursorIcon::ResizeVertical);
                self.pages.probe("roll-lane-divider", div_rect.center());
                if divider.hovered() || divider.dragged() {
                    self.hint(
                        "Drag to resize Control lane (double-click or Shift+Enter for compact)",
                    );
                }
                if divider.double_clicked() {
                    self.fl.roll.lane_compact = !self.fl.roll.lane_compact;
                } else if divider.dragged_by(PointerButton::Primary) {
                    let dy = divider.drag_delta().y;
                    if dy != 0. {
                        self.fl.roll.lane_compact = false;
                        self.fl.roll.lane_height =
                            (self.fl.roll.lane_height - dy).clamp(LANE_MIN, LANE_MAX);
                    }
                }
            }

            let mods = self.fl.roll.press;
            let picks = self.fl.roll.picked.clone();
            let mut shown: BTreeMap<String, Option<Hit>> = BTreeMap::new();
            let mut ghost_shown: BTreeMap<String, Option<Hit>> = BTreeMap::new();
            let mut added: Vec<Hit> = Vec::new();
            let mut copying = false;
            let mut boxed: Option<(Rect, BTreeSet<String>)> = None;
            let mut commit = Commit::None;
            let mut holding: Option<(String, Hit)> = None;
            let mut fit_view = false;
            let mut active_drag_for_autoscroll = false;

            // Apply live score-tool or note-properties preview before gesture overlays.
            if let Some(prev) = &tool_preview {
                shown.extend(prev.changed.iter().map(|(k, v)| (k.clone(), *v)));
                added.extend(prev.added.iter().copied());
            }
            if let Some((ref k, draft)) = prop_preview {
                if own.contains_key(k) {
                    shown.insert(k.clone(), Some(draft));
                } else {
                    ghost_shown.insert(k.clone(), Some(draft));
                }
            }

            // Alt+wheel over a note (or selected notes) adjusts velocity by ±4 per notch.
            if alt_wheel_y != 0. && pointer.is_some_and(|at| body.contains(at)) {
                let hovered_note = hits
                    .iter()
                    .find(|h| h.3.hovered() || pointer.is_some_and(|at| h.2.contains(at)))
                    .map(|h| h.0.to_owned());
                let targets: Vec<String> = match hovered_note {
                    Some(k) if picks.contains(&k) => picks.iter().cloned().collect(),
                    Some(k) => vec![k],
                    None if !picks.is_empty() => picks.iter().cloned().collect(),
                    None => vec![],
                };
                if !targets.is_empty() {
                    let notches = (alt_wheel_y / line_speed).abs().round().max(1.) as i32
                        * if alt_wheel_y > 0. { 1 } else { -1 };
                    let dv = notches * 4;
                    let mut changed = BTreeMap::new();
                    for k in targets {
                        if let Some(&n) = own.get(&k) {
                            let v = (i32::from(n.velocity) + dv).clamp(1, 127) as u8;
                            if v != n.velocity {
                                changed.insert(k, Some(Hit { velocity: v, ..n }));
                            }
                        }
                    }
                    if !changed.is_empty() {
                        commit = Commit::Change(changed);
                    }
                }
            }

            let draw = |from: Pos2, now: Pos2, stretch: bool| {
                let start = nearest(g.tick(from.x), unit).max(0) as u64;
                if stretch {
                    let end = nearest(g.tick(now.x), unit).max(start as i64 + 1) as u64;
                    Hit {
                        tick: start,
                        duration: (end - start).max(unit),
                        pitch: g.pitch(from.y),
                        ..base
                    }
                } else {
                    let shift = nearest(g.ticks(now.x - from.x), unit);
                    Hit {
                        tick: (start as i64 + shift).max(0) as u64,
                        duration: base.duration.max(1),
                        pitch: g.pitch(now.y),
                        ..base
                    }
                }
            };

            let note_edit_tool = matches!(
                tool,
                Tool::Draw | Tool::Paint | Tool::PaintDrums | Tool::Select
            );
            let special_secondary =
                mods.alt || tool == Tool::Slice || tool == Tool::Zoom || mods.command;

            // Note clicks, double-clicks (Note properties), right-clicks and drag starts.
            for (key, n, r, hit) in &hits {
                if hit.double_clicked_by(PointerButton::Primary)
                    && !mods.command
                    && !mods.alt
                    && !mods.shift
                    && note_edit_tool
                {
                    self.fl.roll.score_tool = None;
                    self.fl.roll.note_prop = Some(NotePropDialog {
                        pattern: id.to_owned(),
                        key: (*key).to_owned(),
                        channel: channel.to_owned(),
                        draft: *n,
                    });
                }
                if hit.drag_started_by(PointerButton::Primary) && !mods.command && note_edit_tool {
                    let grabbed = ui
                        .input(|i| i.pointer.press_origin())
                        .map_or(Zone::Body, |at| zone(*r, at, allow_left));
                    ui.data_mut(|m| m.insert_temp(hit.id.with("zone"), grabbed));
                    self.fl.roll.template = Some(*n);
                    if !self.fl.roll.picked.contains(*key) {
                        self.fl.roll.pick([key.to_string()]);
                    }
                }
                if hit.clicked() && (note_edit_tool || mods.command) {
                    self.fl.roll.template = Some(*n);
                    if mods.command || mods.shift {
                        self.fl.roll.toggle(key);
                    } else {
                        self.fl.roll.pick([key.to_string()]);
                    }
                }
                if hit.secondary_clicked() && !special_secondary {
                    commit = Commit::Change([(key.to_string(), None)].into());
                }
            }

            // Editable ghost note double-click, drag start, and double right-click channel switch.
            for (key, g_chan, n, r, resp) in &ghost_hits {
                if resp.double_clicked_by(PointerButton::Secondary) {
                    self.select_channel(g_chan);
                }
                if resp.double_clicked_by(PointerButton::Primary)
                    && !mods.command
                    && !mods.alt
                    && !mods.shift
                    && note_edit_tool
                {
                    self.fl.roll.score_tool = None;
                    self.fl.roll.note_prop = Some(NotePropDialog {
                        pattern: id.to_owned(),
                        key: (*key).to_owned(),
                        channel: (*g_chan).to_owned(),
                        draft: *n,
                    });
                }
                if resp.drag_started_by(PointerButton::Primary) && !mods.command && note_edit_tool {
                    let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(r.center());
                    let grabbed = zone(*r, origin, allow_left);
                    self.fl.roll.ghost_drag = Some(GhostDrag {
                        key: (*key).to_owned(),
                        channel: (*g_chan).to_owned(),
                        orig: *n,
                        zone: grabbed,
                        press: origin,
                        now: origin,
                    });
                }
            }
            if let Some(mut gd) = self.fl.roll.ghost_drag.take() {
                let down = ui.input(|i| i.pointer.primary_down());
                if let Some(now) = pointer {
                    gd.now = now;
                }
                let moved = gd.now - gd.press;
                let dt = g.ticks(moved.x);
                let least = unit.max(1);
                let mut m = gd.orig;
                match gd.zone {
                    Zone::Body => {
                        let early = -((m.tick / unit * unit) as i64);
                        let dt = nearest(dt, unit).max(early);
                        let dp = (-(moved.y / row).round() as i64)
                            .clamp(-i64::from(m.pitch), 127 - i64::from(m.pitch));
                        m.tick = (m.tick as i64 + dt) as u64;
                        m.pitch = (i64::from(m.pitch) + dp) as u8;
                    }
                    Zone::End => {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        let old = m.end() as i64;
                        let new = nearest(old as f64 + dt, unit)
                            .max((m.tick + least.min(m.duration)) as i64);
                        m.duration = (new - m.tick as i64).max(1) as u64;
                    }
                    Zone::Start => {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                        let stop = m.end();
                        let tick = nearest(m.tick as f64 + dt, unit)
                            .clamp(0, stop.saturating_sub(least.min(m.duration)) as i64)
                            as u64;
                        m.duration = stop - tick;
                        m.tick = tick;
                    }
                }
                if down {
                    active_drag_for_autoscroll = true;
                    holding = Some((gd.channel.clone(), m));
                    ghost_shown.insert(gd.key.clone(), Some(m));
                    self.fl.roll.ghost_drag = Some(gd);
                } else if m != gd.orig {
                    commit = Commit::SetNotes([(gd.key, Some(m.note(&gd.channel)))].into());
                }
            }

            // Paint (`B`) and Paint drums (`N`) tools.
            let drum_step = if unit > 1 { unit } else { grid[0].max(1) };
            if matches!(tool, Tool::Paint | Tool::PaintDrums)
                && !mods.command
                && blank.drag_started_by(PointerButton::Primary)
            {
                if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                    let start = nearest(g.tick(origin.x), unit).max(0) as u64;
                    let pitch = g.pitch(origin.y);
                    let length = if tool == Tool::PaintDrums {
                        drum_step
                    } else {
                        base.duration.max(1)
                    };
                    self.fl.roll.paint = Some(Paint {
                        start,
                        length,
                        pitch,
                        cells: [(0, pitch)].into(),
                        last: origin,
                        mono: tool == Tool::Paint && mods.shift,
                    });
                }
            }

            // Zoom tool (`Z`): drag rectangle zooms X/Y; right-click fits view.
            if tool == Tool::Zoom && !mods.command {
                if (blank.drag_started_by(PointerButton::Primary)
                    || hits
                        .iter()
                        .any(|h| h.3.drag_started_by(PointerButton::Primary)))
                    && self.fl.roll.zoom_box.is_none()
                {
                    if let Some(origin) = ui.input(|i| i.pointer.press_origin()).or(pointer) {
                        self.fl.roll.zoom_box = Some((origin, origin));
                    }
                }
                if let Some((from, mut to)) = self.fl.roll.zoom_box.take() {
                    let down = ui.input(|i| i.pointer.primary_down());
                    if let Some(now) = pointer {
                        to = now;
                    }
                    if down {
                        self.fl.roll.zoom_box = Some((from, to));
                    } else {
                        let rect = Rect::from_two_pos(from, to);
                        if rect.width() > 8. || rect.height() > 8. {
                            let t0 = g.tick(rect.left()).max(0.);
                            let t1 = g.tick(rect.right()).max(t0 + STEP as f64 / 4.);
                            let steps_span = ((t1 - t0) / STEP as f64).max(0.25) as f32;
                            let next_cell = (body.width() / steps_span).clamp(2., 512.);
                            self.fl.roll.zoom = (next_cell / CELL).log2().clamp(-3., 5.);
                            let actual_cell = (CELL * self.fl.roll.zoom.exp2()).clamp(2., 512.);

                            let p_hi = g.pitch(rect.top());
                            let p_lo = g.pitch(rect.bottom());
                            let rows_span = f32::from(p_hi.saturating_sub(p_lo) + 1).max(2.);
                            let next_row = (body.height() / rows_span).clamp(8., 40.);
                            self.fl.roll.vzoom = (next_row / ROW).log2().clamp(-1., 1.35);
                            let actual_row = (ROW * self.fl.roll.vzoom.exp2()).clamp(8., 40.);

                            let sx = (t0 as f32 / STEP as f32 * actual_cell).max(0.);
                            let sy = (f32::from(127 - p_hi) * actual_row).max(0.);
                            next_scroll = Some((Some(sx), Some(sy)));
                            ui.data_mut(|m| m.insert_temp(visited, (view_h, -1.)));
                        }
                    }
                }
                if blank.secondary_clicked() || hits.iter().any(|h| h.3.secondary_clicked()) {
                    fit_view = true;
                }
            }

            // Playback tool (`Y`) OR Alt+right-click scrub audition.
            let pressed = ui.input(|i| i.pointer.primary_pressed());
            let sec_pressed = ui.input(|i| i.pointer.secondary_pressed());
            let in_body = pointer.is_some_and(|at| body.contains(at));
            if self.fl.roll.scrub.is_none() && in_body {
                let start_scrub = if tool == Tool::Playback && !mods.command && pressed {
                    Some(PointerButton::Primary)
                } else if mods.alt && sec_pressed {
                    Some(PointerButton::Secondary)
                } else {
                    None
                };
                if let Some(button) = start_scrub {
                    let at = pointer.unwrap();
                    let cur_tick = g.tick(at.x).max(0.);
                    let mut sounding = BTreeSet::new();
                    for (k, n) in &own {
                        if !n.mute && (n.tick as f64) <= cur_tick && cur_tick < n.end() as f64 {
                            self.audition_note(n.note(channel));
                            sounding.insert(k.clone());
                            self.fl.roll.held = Some(n.pitch);
                        }
                    }
                    self.fl.roll.scrub = Some(Scrub {
                        tick: cur_tick,
                        sounding,
                        button,
                    });
                }
            }
            let mut scrub_x: Option<f32> = None;
            if let Some(mut sc) = self.fl.roll.scrub.take() {
                if ui.input(|i| i.pointer.button_down(sc.button)) {
                    if let Some(now) = pointer {
                        let cur = g.tick(now.x).max(0.);
                        let prev = sc.tick;
                        let (lo_t, hi_t) = (prev.min(cur), prev.max(cur));
                        let mut now_sounding = BTreeSet::new();
                        let mut to_play: Vec<Hit> = Vec::new();
                        for (k, n) in &own {
                            if n.mute {
                                continue;
                            }
                            let covers = (n.tick as f64) <= cur && cur < n.end() as f64;
                            let crossed = (n.tick as f64) > lo_t && (n.tick as f64) <= hi_t;
                            if covers {
                                now_sounding.insert(k.clone());
                            }
                            if (covers && !sc.sounding.contains(k)) || crossed {
                                to_play.push(*n);
                            }
                        }
                        sc.tick = cur;
                        sc.sounding = now_sounding;
                        scrub_x = Some(now.x.clamp(body.left(), body.right()));
                        for n in to_play {
                            self.audition_note(n.note(channel));
                            self.fl.roll.held = Some(n.pitch);
                        }
                        self.hint(format!(
                            "Scrub audition   beat {:.2}",
                            cur / PPQ as f64 + 1.
                        ));
                    }
                    self.fl.roll.scrub = Some(sc);
                } else {
                    self.fl.roll.held = None;
                }
            }

            // Mute tool (`T`): click or swipe toggles/paints `note.mute`.
            if tool == Tool::Mute
                && !mods.command
                && pressed
                && in_body
                && self.fl.roll.mute_swipe.is_none()
            {
                let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
                let mut target = None;
                let mut touched = BTreeMap::new();
                if let Some(at) = origin {
                    if let Some(h) = hits.iter().find(|h| h.2.contains(at)) {
                        target = Some(!h.1.mute);
                        touched.insert(h.0.to_owned(), (channel.to_owned(), h.1));
                    } else if let Some(gh) = ghost_hits.iter().find(|gh| gh.3.contains(at)) {
                        target = Some(!gh.2.mute);
                        touched.insert(gh.0.to_owned(), (gh.1.to_owned(), gh.2));
                    }
                }
                self.fl.roll.mute_swipe = Some(MuteSwipe {
                    target,
                    touched,
                    last: origin,
                });
            }
            if let Some(mut ms) = self.fl.roll.mute_swipe.take() {
                if ui.input(|i| i.pointer.primary_down()) {
                    if let Some(now) = pointer {
                        let from = ms.last.unwrap_or(now);
                        let samples = ((now - from).length() / 3.).ceil().max(1.) as usize;
                        for i in 0..=samples {
                            let at = from + (now - from) * (i as f32 / samples as f32);
                            for h in &hits {
                                if h.2.contains(at) && !ms.touched.contains_key(h.0) {
                                    ms.target.get_or_insert(!h.1.mute);
                                    ms.touched.insert(h.0.to_owned(), (channel.to_owned(), h.1));
                                }
                            }
                            for gh in &ghost_hits {
                                if gh.3.contains(at) && !ms.touched.contains_key(gh.0) {
                                    ms.target.get_or_insert(!gh.2.mute);
                                    ms.touched.insert(gh.0.to_owned(), (gh.1.to_owned(), gh.2));
                                }
                            }
                        }
                        ms.last = Some(now);
                    }
                    let val = ms.target.unwrap_or(true);
                    for (k, (ch, orig)) in &ms.touched {
                        let m = Hit { mute: val, ..*orig };
                        if ch == channel {
                            shown.insert(k.clone(), Some(m));
                        } else {
                            ghost_shown.insert(k.clone(), Some(m));
                        }
                    }
                    self.fl.roll.mute_swipe = Some(ms);
                } else if let Some(val) = ms.target {
                    let mut edits = BTreeMap::new();
                    for (k, (ch, orig)) in ms.touched {
                        if orig.mute != val {
                            edits.insert(k, Some(Hit { mute: val, ..orig }.note(&ch)));
                        }
                    }
                    if !edits.is_empty() {
                        commit = Commit::SetNotes(edits);
                    }
                }
            }

            // Slice tool (`C`): drag cut line (Shift vertical snap, Alt unsnap);
            // right-drag slices and deletes shorter piece.
            if tool == Tool::Slice && !mods.command && self.fl.roll.slice.is_none() {
                let started_pri = blank.drag_started_by(PointerButton::Primary)
                    || hits
                        .iter()
                        .any(|h| h.3.drag_started_by(PointerButton::Primary))
                    || ghost_hits
                        .iter()
                        .any(|gh| gh.4.drag_started_by(PointerButton::Primary));
                let started_sec = !mods.alt
                    && (blank.drag_started_by(PointerButton::Secondary)
                        || hits
                            .iter()
                            .any(|h| h.3.drag_started_by(PointerButton::Secondary))
                        || ghost_hits
                            .iter()
                            .any(|gh| gh.4.drag_started_by(PointerButton::Secondary)));
                if started_pri || started_sec {
                    if let Some(origin) = ui.input(|i| i.pointer.press_origin()).or(pointer) {
                        self.fl.roll.slice = Some(SliceDrag {
                            from: origin,
                            to: origin,
                            button: if started_sec {
                                PointerButton::Secondary
                            } else {
                                PointerButton::Primary
                            },
                        });
                    }
                }
            }
            let mut slice_line: Option<(Pos2, Pos2, Vec<Pos2>)> = None;
            if let Some(mut sl) = self.fl.roll.slice.take() {
                let down = ui.input(|i| i.pointer.button_down(sl.button));
                let shift_now = ui.input(|i| i.modifiers.shift) || mods.shift;
                let alt_now = ui.input(|i| i.modifiers.alt) || mods.alt;
                if let Some(now) = pointer {
                    sl.to = now;
                }
                let eff_to = if shift_now {
                    pos2(sl.from.x, sl.to.y)
                } else {
                    sl.to
                };
                let slice_unit = if alt_now { 1 } else { snap_unit };
                let mut cuts: Vec<(String, String, Hit, u64, Pos2)> = Vec::new();
                for (k, n) in &own {
                    let r = g.note(n);
                    if let Some(cx) = seg_cut_x(sl.from, eff_to, r) {
                        let cut_tick = nearest(g.tick(cx), slice_unit).max(0) as u64;
                        if cut_tick > n.tick && cut_tick < n.end() {
                            cuts.push((
                                k.clone(),
                                channel.to_owned(),
                                *n,
                                cut_tick,
                                pos2(g.at(cut_tick), r.center().y),
                            ));
                        }
                    }
                }
                if editable_ghosts {
                    for &(k, g_chan, n) in &ghosts {
                        let r = g.note(&n);
                        if let Some(cx) = seg_cut_x(sl.from, eff_to, r) {
                            let cut_tick = nearest(g.tick(cx), slice_unit).max(0) as u64;
                            if cut_tick > n.tick && cut_tick < n.end() {
                                cuts.push((
                                    k.clone(),
                                    g_chan.clone(),
                                    n,
                                    cut_tick,
                                    pos2(g.at(cut_tick), r.center().y),
                                ));
                            }
                        }
                    }
                }
                if down {
                    active_drag_for_autoscroll = true;
                    let dots = cuts.iter().map(|c| c.4).collect();
                    slice_line = Some((sl.from, eff_to, dots));
                    self.fl.roll.slice = Some(sl);
                } else {
                    let delete_shorter = sl.button == PointerButton::Secondary;
                    let mut edits = BTreeMap::new();
                    for (k, ch, n, cut_tick, _) in cuts {
                        let left = Hit {
                            duration: cut_tick - n.tick,
                            ..n
                        };
                        let right = Hit {
                            tick: cut_tick,
                            duration: n.end() - cut_tick,
                            ..n
                        };
                        if delete_shorter {
                            let keep = if left.duration < right.duration {
                                right
                            } else {
                                left
                            };
                            edits.insert(k, Some(keep.note(&ch)));
                        } else {
                            edits.insert(k, Some(left.note(&ch)));
                            edits.insert(fresh_id(), Some(right.note(&ch)));
                        }
                    }
                    if !edits.is_empty() {
                        commit = Commit::SetNotes(edits);
                    }
                }
            }

            // Primary drag on blank or own notes (Draw, Move, Resize, Copy, Select box).
            let held = std::iter::once((None, &blank))
                .chain(hits.iter().enumerate().map(|(i, h)| (Some(i), &h.3)))
                .find(|(_, r)| {
                    r.dragged_by(PointerButton::Primary)
                        || r.drag_stopped_by(PointerButton::Primary)
                });
            if let Some((which, response)) = held {
                let moved = displacement(response);
                let now = pointer.unwrap_or_default();
                let from = now - moved;
                let done = response.drag_stopped_by(PointerButton::Primary);
                if mods.command || (tool == Tool::Select && which.is_none()) {
                    active_drag_for_autoscroll = !done;
                    let area = Rect::from_two_pos(from, now);
                    let mut inside: BTreeSet<String> = hits
                        .iter()
                        .filter(|h| h.2.intersects(area))
                        .map(|h| h.0.to_owned())
                        .collect();
                    if mods.shift {
                        inside.extend(picks.iter().cloned());
                    }
                    if done {
                        self.fl.roll.pick(inside.iter().cloned());
                    }
                    boxed = Some((area, inside));
                } else if let (Some(i), true) = (which, note_edit_tool) {
                    active_drag_for_autoscroll = !done;
                    let (_, n, _, hit) = &hits[i];
                    let grabbed = ui
                        .data(|m| m.get_temp::<Zone>(hit.id.with("zone")))
                        .unwrap_or(Zone::Body);
                    let keys: Vec<String> = self.fl.roll.picked.iter().cloned().collect();
                    let dt = g.ticks(moved.x);
                    let least = unit.max(1);
                    let mut notes = BTreeMap::new();
                    match grabbed {
                        Zone::Body => {
                            let mut early = i64::MIN;
                            let (mut low, mut high) = (i64::MIN, i64::MAX);
                            for k in &keys {
                                let m = own[k];
                                early = early.max(-((m.tick / unit * unit) as i64));
                                low = low.max(-i64::from(m.pitch));
                                high = high.min(127 - i64::from(m.pitch));
                            }
                            let dt = nearest(dt, unit).max(early);
                            let dp = (-(moved.y / row).round() as i64).clamp(low, high.max(low));
                            holding = Some((
                                channel.to_owned(),
                                Hit {
                                    pitch: (i64::from(n.pitch) + dp) as u8,
                                    ..*n
                                },
                            ));
                            for k in &keys {
                                let mut m = own[k];
                                m.tick = (m.tick as i64 + dt) as u64;
                                m.pitch = (i64::from(m.pitch) + dp) as u8;
                                notes.insert(k.clone(), m);
                            }
                            if mods.shift {
                                copying = true;
                                added.extend(notes.values().copied());
                                if done && (dt != 0 || dp != 0) {
                                    let copies = std::mem::take(&mut notes).into_values();
                                    commit = Commit::Copy(copies.collect());
                                }
                            } else {
                                shown.extend(notes.iter().map(|(k, m)| (k.clone(), Some(*m))));
                                if done && (dt != 0 || dp != 0) {
                                    let moves = std::mem::take(&mut notes).into_iter();
                                    commit =
                                        Commit::Change(moves.map(|(k, m)| (k, Some(m))).collect());
                                }
                            }
                        }
                        Zone::End => {
                            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                            let old = n.end() as i64;
                            let new = nearest(old as f64 + dt, unit)
                                .max((n.tick + least.min(n.duration)) as i64);
                            for k in &keys {
                                let mut m = own[k];
                                m.duration = (m.duration as i64 + new - old)
                                    .max(least.min(m.duration) as i64)
                                    as u64;
                                notes.insert(k.clone(), m);
                            }
                        }
                        Zone::Start => {
                            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                            let end = n.end();
                            let new = nearest(n.tick as f64 + dt, unit)
                                .clamp(0, end.saturating_sub(least.min(n.duration)) as i64);
                            for k in &keys {
                                let mut m = own[k];
                                let stop = m.end();
                                let tick = (m.tick as i64 + new - n.tick as i64)
                                    .clamp(0, stop.saturating_sub(least.min(m.duration)) as i64)
                                    as u64;
                                m.duration = stop - tick;
                                m.tick = tick;
                                notes.insert(k.clone(), m);
                            }
                        }
                    }
                    if grabbed != Zone::Body {
                        holding = Some((channel.to_owned(), *n));
                        shown.extend(notes.iter().map(|(k, m)| (k.clone(), Some(*m))));
                        if done {
                            if let Some(m) = notes.get(hits[i].0) {
                                self.fl.roll.template = Some(*m);
                            }
                            commit = Commit::Change(
                                notes.into_iter().map(|(k, m)| (k, Some(m))).collect(),
                            );
                        }
                    }
                } else if which.is_none() && tool == Tool::Draw {
                    active_drag_for_autoscroll = !done;
                    let note = draw(from, now, mods.shift);
                    added.push(note);
                    holding = Some((channel.to_owned(), note));
                    if done {
                        commit = Commit::Add(note);
                    }
                }
            } else if blank.is_pointer_button_down_on()
                && ui.input(|i| i.pointer.primary_down())
                && !mods.command
                && matches!(tool, Tool::Draw | Tool::Paint | Tool::PaintDrums)
                && self.fl.roll.paint.is_none()
            {
                if let Some(now) = pointer {
                    let mut note = draw(now, now, false);
                    if tool == Tool::PaintDrums {
                        note.duration = drum_step;
                    }
                    added.push(note);
                    holding = Some((channel.to_owned(), note));
                }
            }

            if blank.is_pointer_button_down_on()
                && pressed
                && !mods.command
                && note_edit_tool
                && !(tool == Tool::Select && mods.shift)
            {
                self.fl.roll.pick([]);
            }
            if blank.clicked() {
                if mods.command {
                    self.fl.roll.pick([]);
                } else if let (Some(at), Tool::Draw | Tool::Paint | Tool::PaintDrums) =
                    (blank.interact_pointer_pos(), tool)
                {
                    let mut note = draw(at, at, false);
                    if tool == Tool::PaintDrums {
                        note.duration = drum_step;
                    }
                    holding = holding.or_else(|| Some((channel.to_owned(), note)));
                    commit = Commit::Add(note);
                }
            }
            if blank.secondary_clicked() {
                if mods.command {
                    fit_view = true;
                } else if !special_secondary {
                    self.fl.roll.pick([]);
                }
            }

            if let Some(line) = &mut self.fl.roll.paint {
                let down = ui.input(|i| i.pointer.primary_down());
                if let (true, Some(now)) = (down, pointer) {
                    active_drag_for_autoscroll = true;
                    let (a, b) = (line.cell(&g, line.last), line.cell(&g, now));
                    let (from, to) = (g.pitch(line.last.y), g.pitch(now.y));
                    for k in a.min(b)..=a.max(b) {
                        let pitch = if !line.mono {
                            line.pitch
                        } else if a == b {
                            to
                        } else {
                            let share = (k - a) as f32 / (b - a) as f32;
                            (f32::from(from) + (f32::from(to) - f32::from(from)) * share).round()
                                as u8
                        };
                        if line.mono {
                            line.cells.insert(k, pitch);
                        } else {
                            line.cells.entry(k).or_insert(pitch);
                        }
                    }
                    line.last = now;
                }
                let laid = line.notes(base);
                let covered: BTreeSet<String> = if line.mono {
                    own.iter()
                        .filter(|(_, m)| laid.iter().any(|n| n.tick < m.end() && m.tick < n.end()))
                        .map(|(k, _)| k.clone())
                        .collect()
                } else {
                    BTreeSet::new()
                };
                if down {
                    holding = laid
                        .iter()
                        .max_by_key(|n| n.tick)
                        .map(|n| (channel.to_owned(), *n));
                    added.extend(laid);
                    shown.extend(covered.into_iter().map(|k| (k, None)));
                } else {
                    let fresh = laid
                        .into_iter()
                        .filter(|n| {
                            !own.iter().any(|(k, m)| {
                                !covered.contains(k) && m.tick == n.tick && m.pitch == n.pitch
                            })
                        })
                        .collect();
                    commit = Commit::Paint(fresh, covered);
                    self.fl.roll.paint = None;
                }
            }

            // Right-drag erase (when not Slice/Zoom/Alt-scrub/Ctrl) or Delete tool (`D`).
            let right = !special_secondary
                && (blank.drag_started_by(PointerButton::Secondary)
                    || hits
                        .iter()
                        .any(|h| h.3.drag_started_by(PointerButton::Secondary)));
            let erase = tool == Tool::Delete
                && !mods.command
                && pressed
                && (blank.is_pointer_button_down_on()
                    || hits.iter().any(|h| h.3.is_pointer_button_down_on())
                    || ghost_hits.iter().any(|gh| gh.4.is_pointer_button_down_on()));
            if right || erase {
                let origin = ui.input(|i| i.pointer.press_origin());
                let mut crossed: BTreeSet<String> = origin.map_or_else(BTreeSet::new, |at| {
                    hits.iter()
                        .filter(|h| h.2.contains(at))
                        .map(|h| h.0.to_owned())
                        .collect()
                });
                if erase && editable_ghosts {
                    if let Some(at) = origin {
                        crossed.extend(
                            ghost_hits
                                .iter()
                                .filter(|gh| gh.3.contains(at))
                                .map(|gh| gh.0.to_owned()),
                        );
                    }
                }
                self.fl.roll.swipe = Some(Swipe {
                    crossed,
                    last: origin,
                    button: if right {
                        PointerButton::Secondary
                    } else {
                        PointerButton::Primary
                    },
                });
            }
            if let Some(w) = &mut self.fl.roll.swipe {
                if ui.input(|i| i.pointer.button_down(w.button)) {
                    if let Some(now) = pointer {
                        let from = w.last.unwrap_or(now);
                        let samples = ((now - from).length() / 3.).ceil().max(1.) as usize;
                        for i in 0..=samples {
                            let at = from + (now - from) * (i as f32 / samples as f32);
                            w.crossed.extend(
                                hits.iter()
                                    .filter(|h| h.2.contains(at))
                                    .map(|h| h.0.to_owned()),
                            );
                            if w.button == PointerButton::Primary && editable_ghosts {
                                w.crossed.extend(
                                    ghost_hits
                                        .iter()
                                        .filter(|gh| gh.3.contains(at))
                                        .map(|gh| gh.0.to_owned()),
                                );
                            }
                        }
                        w.last = Some(now);
                    }
                    for k in &w.crossed {
                        if own.contains_key(k) {
                            shown.insert(k.clone(), None);
                        } else {
                            ghost_shown.insert(k.clone(), None);
                        }
                    }
                } else {
                    let gone: BTreeMap<String, Option<Note>> =
                        w.crossed.iter().map(|k| (k.clone(), None)).collect();
                    self.fl.roll.swipe = None;
                    if !gone.is_empty() {
                        commit = Commit::SetNotes(gone);
                    }
                }
            }

            // Edge auto-scroll during active drags / box selections when pointer nears grid edges.
            if active_drag_for_autoscroll {
                if let Some(now) = pointer {
                    const MARGIN: f32 = 24.;
                    let dx = if now.x < body.left() + MARGIN {
                        -((body.left() + MARGIN - now.x) * 0.45).clamp(2., 16.)
                    } else if now.x > body.right() - MARGIN {
                        ((now.x - (body.right() - MARGIN)) * 0.45).clamp(2., 16.)
                    } else {
                        0.
                    };
                    let dy = if now.y < body.top() + MARGIN {
                        -((body.top() + MARGIN - now.y) * 0.45).clamp(2., 16.)
                    } else if now.y > body.bottom() - MARGIN {
                        ((now.y - (body.bottom() - MARGIN)) * 0.45).clamp(2., 16.)
                    } else {
                        0.
                    };
                    pan_delta += vec2(dx, dy);
                }
            }

            // Fit view (`Tool::Zoom` right-click or `Ctrl+right-click` on empty grid).
            if fit_view {
                if own.is_empty() {
                    self.fl.roll.zoom = 0.;
                    self.fl.roll.vzoom = 0.;
                    next_scroll =
                        Some((Some(0.), Some(((127. - 60.) * ROW - view_h / 2.).max(0.))));
                } else {
                    let min_t = own.values().map(|n| n.tick).min().unwrap_or(0);
                    let max_t = own.values().map(|n| n.end()).max().unwrap_or(meter.bar());
                    let span_steps =
                        ((max_t.saturating_sub(min_t)).max(STEP * 4) as f32 / STEP as f32) * 1.15;
                    let want_cell = (body.width() / span_steps).clamp(2., 128.);
                    self.fl.roll.zoom = (want_cell / CELL).log2().clamp(-3., 3.);
                    let actual_cell = (CELL * self.fl.roll.zoom.exp2()).clamp(2., 512.);

                    let min_p = own.values().map(|n| n.pitch).min().unwrap_or(60);
                    let max_p = own.values().map(|n| n.pitch).max().unwrap_or(60);
                    let rows_span = f32::from(max_p.saturating_sub(min_p) + 5).max(12.);
                    let want_row = (body.height() / rows_span).clamp(10., 28.);
                    self.fl.roll.vzoom = (want_row / ROW).log2().clamp(-0.68, 0.8);
                    let actual_row = (ROW * self.fl.roll.vzoom.exp2()).clamp(8., 40.);

                    let center_p = f32::from(min_p) + f32::from(max_p - min_p) / 2.;
                    let sx = (min_t as f32 / STEP as f32 * actual_cell - 12.).max(0.);
                    let sy =
                        ((127. - center_p) * actual_row + actual_row / 2. - view_h / 2.).max(0.);
                    next_scroll = Some((Some(sx), Some(sy)));
                }
                ui.data_mut(|m| m.insert_temp(visited, (view_h, -1.)));
            }

            // Like FL Studio, pressing a note or key plays it and lights its
            // key until you let go, and a drag to another pitch plays that one.
            let down = ui.input(|i| i.pointer.primary_down());
            let held_on = |r: &Response| (r.is_pointer_button_down_on() && down) || r.clicked();
            if self.fl.roll.scrub.is_none() {
                if holding.is_none() && !mods.command {
                    if note_edit_tool {
                        holding = hits
                            .iter()
                            .find(|h| held_on(&h.3))
                            .map(|h| (channel.to_owned(), h.1));
                    }
                    if holding.is_none() && held_on(&piano) {
                        holding = pointer.map(|at| {
                            (
                                channel.to_owned(),
                                Hit {
                                    tick: 0,
                                    pitch: key_at(&g, keys, at),
                                    ..base
                                },
                            )
                        });
                    }
                }
                if self.fl.roll.stopped {
                    holding = None;
                }
                let sounding = holding.as_ref().map(|(_, n)| n.pitch);
                if sounding != self.fl.roll.held || (pressed && sounding.is_some()) {
                    if let Some((ref ch, n)) = holding {
                        self.audition(ch, n.pitch);
                    }
                    self.fl.roll.held = sounding;
                }
            }

            // Ctrl+click a key to select every note of that pitch.
            let hover = piano.hover_pos().map(|at| key_at(&g, keys, at));
            if let Some(pitch) = hover {
                self.hint(style::note_name(i32::from(pitch)));
            }
            if piano.clicked() && mods.command {
                if let Some(pitch) = hover {
                    let same = own
                        .iter()
                        .filter(|(_, n)| n.pitch == pitch)
                        .map(|(k, _)| k.clone());
                    if mods.shift {
                        let all: Vec<String> = picks.iter().cloned().chain(same).collect();
                        self.fl.roll.pick(all);
                    } else {
                        self.fl.roll.pick(same);
                    }
                }
            }

            // Ruler interactions:
            // - Ctrl+drag sets time selection (`set_range`).
            // - Right-click clears range if set, else seeks playhead in SONG mode.
            // - Plain left-click leaves song position & mode alone.
            if ruler_resp.drag_started_by(PointerButton::Primary) && mods.command {
                if let Some(origin) = ui.input(|i| i.pointer.press_origin()).or(pointer) {
                    let t = nearest(g.tick(origin.x).max(0.), unit).max(0) as u64;
                    self.fl.roll.ruler_drag = Some((t, t));
                }
            }
            if let Some((from_t, mut to_t)) = self.fl.roll.ruler_drag.take() {
                let down = ui.input(|i| i.pointer.primary_down());
                if let Some(now) = pointer {
                    to_t = nearest(g.tick(now.x).max(0.), unit).max(0) as u64;
                }
                if down {
                    self.fl.roll.ruler_drag = Some((from_t, to_t));
                } else {
                    let (lo_t, hi_t) = (from_t.min(to_t), from_t.max(to_t));
                    if hi_t > lo_t {
                        let base_t = self.roll_clip_origin(d, id).unwrap_or(0);
                        let fa = tick_to_frame(d, base_t + lo_t);
                        let fb = tick_to_frame(d, base_t + hi_t);
                        if fb > fa {
                            self.set_range(Some([fa, fb]));
                        }
                    } else {
                        self.set_range(None);
                    }
                }
            }
            if ruler_resp.secondary_clicked() {
                if self.range.is_some() {
                    self.set_range(None);
                } else if self.fl.mode == Mode::Song {
                    if let Some(at) = ruler_resp.interact_pointer_pos() {
                        let tick = nearest(g.tick(at.x).max(0.), unit).max(0) as u64;
                        let base_t = self.roll_clip_origin(d, id).unwrap_or(0);
                        self.song_position(tick_to_frame(d, base_t + tick));
                    }
                }
            }

            // Bottom `Control ▸` lane: velocity, pan, fine pitch or release.
            let target = self.fl.roll.lane_target;
            let top_pad = (lane.height() * 0.15).clamp(10., 22.);
            let bot_pad = 6.0_f32;
            let y_top = lane.top() + top_pad;
            let y_bot = lane.bottom() - bot_pad;
            let lane_span = (y_bot - y_top).max(1.);
            let y_of = |t: ControlTarget, v: i32| y_bot - lane_span * t.norm(v);
            let val_of = |t: ControlTarget, y: f32| t.value_at((y_bot - y) / lane_span);

            let mut level = None;
            if let Some(response) = &velocity {
                let pool: Vec<(&String, Hit)> = own
                    .iter()
                    .filter(|(k, _)| picks.is_empty() || picks.contains(*k))
                    .map(|(k, n)| (k, shown.get(k).copied().flatten().unwrap_or(*n)))
                    .collect();
                let down =
                    response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
                if down && self.fl.roll.lane.is_none() {
                    self.fl.roll.lane = Some(LaneDrag {
                        target,
                        values: BTreeMap::new(),
                        last: None,
                    });
                }
                if let (Some(ld), Some(now)) = (&mut self.fl.roll.lane, pointer) {
                    if down {
                        let v = if mods.alt {
                            ld.target.default_val()
                        } else {
                            val_of(ld.target, now.y)
                        };
                        let from = ld.last.unwrap_or(now);
                        let (a, b) = (from.x.min(now.x) - 3., from.x.max(now.x) + 3.);
                        let mut crossed: Vec<&String> = pool
                            .iter()
                            .filter(|(_, m)| (a..=b).contains(&g.at(m.tick)))
                            .map(|(k, _)| *k)
                            .collect();
                        if crossed.is_empty() && ld.last.is_none() {
                            let t = g.tick(now.x);
                            let under = pool
                                .iter()
                                .filter(|(_, m)| (m.tick as f64) <= t && t < m.end() as f64)
                                .map(|(_, m)| m.tick)
                                .max();
                            crossed = pool
                                .iter()
                                .filter(|(_, m)| Some(m.tick) == under)
                                .map(|(k, _)| *k)
                                .collect();
                        }
                        for k in crossed {
                            ld.values.insert(k.clone(), v);
                        }
                        if mods.shift {
                            ld.values.values_mut().for_each(|x| *x = v);
                        }
                        ld.last = Some(now);
                        level = Some((now, ld.target, v));
                    }
                }
                if let Some((_, t, v)) = level {
                    self.hint(format!("{} {}", t.short(), t.format(v)));
                }
                if !down {
                    if let Some(ld) = self.fl.roll.lane.take() {
                        let notes: BTreeMap<String, Option<Hit>> = ld
                            .values
                            .iter()
                            .filter_map(|(k, &v)| {
                                let mut n = *own.get(k)?;
                                if ld.target.read(&n) == v {
                                    return None;
                                }
                                ld.target.write(&mut n, v);
                                Some((k.clone(), Some(n)))
                            })
                            .collect();
                        if let Some(&v) = ld.values.values().last() {
                            let mut tmpl = base;
                            ld.target.write(&mut tmpl, v);
                            self.fl.roll.template = Some(tmpl);
                        }
                        if !notes.is_empty() {
                            commit = Commit::Change(notes);
                        }
                    }
                }
            }
            let painted_lane = self
                .fl
                .roll
                .lane
                .as_ref()
                .map(|ld| (ld.target, ld.values.clone()));

            // Double right-click on a ghost note switches to its channel.
            if show_ghosts && blank.double_clicked_by(PointerButton::Secondary) {
                let at = blank.interact_pointer_pos();
                let ghost = ghosts
                    .iter()
                    .rev()
                    .find(|(_, _, n)| at.is_some_and(|at| g.note(n).contains(at)))
                    .map(|(_, ch, _)| (*ch).clone());
                if let Some(other) = ghost {
                    self.select_channel(&other);
                }
            }

            // Other channels' notes in the pattern, dimmed behind the channel's own.
            if show_ghosts {
                for &(key, _, n) in &ghosts {
                    let m = match ghost_shown.get(key) {
                        Some(Some(m)) => *m,
                        Some(None) => continue,
                        None => n,
                    };
                    let r = g.note(&m);
                    if !r.intersects(body) {
                        continue;
                    }
                    let (fill_alpha, rim_alpha) = if editable_ghosts { (56, 92) } else { (34, 52) };
                    let (base_c, _) = note_color(m.color);
                    let fill = if m.mute {
                        Color32::from_rgba_unmultiplied(120, 125, 130, fill_alpha / 2)
                    } else {
                        Color32::from_rgba_unmultiplied(
                            base_c.r(),
                            base_c.g(),
                            base_c.b(),
                            fill_alpha,
                        )
                    };
                    let rim = Color32::from_rgba_unmultiplied(
                        base_c.r(),
                        base_c.g(),
                        base_c.b(),
                        rim_alpha,
                    );
                    p.block(r, 2, fill);
                    p.outline(r, 2, rim);
                    self.pages
                        .probe(&format!("ghost-{key}"), r.intersect(body).center());
                }
            }

            // The channel's notes as the gesture leaves them, selected ones on top.
            let hovered: BTreeSet<&str> =
                hits.iter().filter(|h| h.3.hovered()).map(|h| h.0).collect();
            let chosen: BTreeSet<String> = match &boxed {
                Some((_, set)) => set.clone(),
                None => self.fl.roll.picked.clone(),
            };
            let current: Vec<(&String, Hit)> = own
                .iter()
                .filter_map(|(k, n)| {
                    let mut m = match shown.get(k) {
                        Some(Some(m)) => *m,
                        Some(None) => return None,
                        None => *n,
                    };
                    if let Some((t, vals)) = &painted_lane {
                        if let Some(&v) = vals.get(k) {
                            t.write(&mut m, v);
                        }
                    }
                    Some((k, m))
                })
                .collect();
            for selected in [false, true] {
                for (key, m) in current
                    .iter()
                    .filter(|(k, _)| chosen.contains(*k) == selected)
                {
                    let r = g.note(m);
                    if !r.intersects(body) {
                        continue;
                    }
                    let (base_fill, base_rim) = note_color(m.color);
                    let fill = if selected { PICKED } else { base_fill };
                    let fill = if hovered.contains(key.as_str()) {
                        blend(fill, WHITE, 0.25)
                    } else {
                        fill
                    };
                    let outline = if selected {
                        blend(PICKED, DARK, 0.45)
                    } else {
                        base_rim
                    };
                    paint_note(&p, r, m, fill, outline);
                }
            }
            for m in &added {
                let (base_fill, _) = note_color(m.color);
                let fill = if copying { PICKED } else { base_fill };
                paint_note(&p, g.note(m), m, fill, WHITE);
            }
            if let Some((area, _)) = &boxed {
                p.block(*area, 0, Color32::from_rgba_unmultiplied(224, 138, 140, 28));
                p.outline(*area, 0, PICKED);
            }
            if let Some((a, b)) = self.fl.roll.zoom_box {
                let zr = Rect::from_two_pos(a, b);
                p.block(zr, 0, Color32::from_rgba_unmultiplied(115, 183, 250, 32));
                p.outline(zr, 0, rgb(0x73b7fa));
            }
            if let Some((a, b, dots)) = slice_line {
                p.line_segment([a, b], Stroke::new(1.5_f32, ACCENT));
                for dot in dots {
                    p.circle_filled(dot, 3.5, WHITE);
                    p.circle_stroke(dot, 3.5, Stroke::new(1_f32, ACCENT));
                }
            }
            if let Some(sx) = scrub_x {
                p.line_segment(
                    [pos2(sx, body.top()), pos2(sx, body.bottom())],
                    Stroke::new(2_f32, controls::GREEN),
                );
                self.pages.probe("roll-scrub", pos2(sx, body.center().y));
            }

            // The keyboard, the ruler and the lane sit above the notes.
            let kp = ui.painter().with_clip_rect(keys);
            paint_keys(&kp, &g, keys, self.fl.roll.held);

            let rp = ui.painter().with_clip_rect(ruler);
            rp.block(ruler, 0, HEADER);
            // Active time selection highlight on ruler.
            let range_ticks = if let Some((a, b)) = self.fl.roll.ruler_drag {
                (a != b).then_some((a.min(b) as f64, a.max(b) as f64))
            } else if let Some([fa, fb]) = self.range {
                let base_t = self.roll_clip_origin(d, id).unwrap_or(0) as f64;
                let ta = frame_to_tick(d, fa) - base_t;
                let tb = frame_to_tick(d, fb) - base_t;
                (tb > 0. && tb > ta).then_some((ta.max(0.), tb))
            } else {
                None
            };
            if let Some((ta, tb)) = range_ticks {
                let xa = g.x + (ta / STEP as f64) as f32 * cell;
                let xb = g.x + (tb / STEP as f64) as f32 * cell;
                let hl = Rect::from_min_max(
                    pos2(xa.max(ruler.left()), ruler.top()),
                    pos2(xb.min(ruler.right()), ruler.bottom()),
                );
                if hl.is_positive() {
                    rp.block(hl, 0, Color32::from_rgba_unmultiplied(224, 96, 96, 75));
                    rp.rule(
                        pos2(hl.left(), ruler.top() + 1.),
                        pos2(hl.right(), ruler.top() + 1.),
                        PICKED,
                    );
                }
            }

            let bar = meter.bar();
            let first = g.tick(ruler.left()).max(0.) as u64 / meter.pulse() * meter.pulse();
            let last = g.tick(ruler.right()).max(0.) as u64;
            for t in (first..=last).step_by(meter.pulse() as usize) {
                let x = g.at(t);
                if t % bar == 0 {
                    rp.rule(pos2(x, ruler.top() + 4.), pos2(x, ruler.bottom()), QUIET);
                    let number = t / bar + 1;
                    self.pages
                        .probe(&format!("roll-bar-{number}"), pos2(x, ruler.center().y));
                    rp.bold(
                        pos2(x + 4., ruler.center().y),
                        Align2::LEFT_CENTER,
                        &number.to_string(),
                        12.,
                        WHITE,
                    );
                } else {
                    rp.rule(pos2(x, ruler.bottom() - 6.), pos2(x, ruler.bottom()), QUIET);
                }
            }
            let corner = Rect::from_min_max(pos2(left, top), pos2(left + KEYS, top + RULER));
            ui.painter().with_clip_rect(corner).block(corner, 0, HEADER);

            if lane_h > 0. {
                let lp = ui.painter().with_clip_rect(lane);
                lp.block(lane, 0, rgb(0x1a1b20));
                lp.rule(lane.left_top(), lane.right_top(), rgb(0x454852));
                let mid_y = (y_top + y_bot) / 2.;
                for share in [0., 0.25, 0.5, 0.75, 1.] {
                    let y = y_bot - lane_span * share;
                    let col = if target.bipolar() && (share - 0.5).abs() < 0.01 {
                        rgb(0x464a56)
                    } else {
                        rgb(0x24252b)
                    };
                    lp.rule(pos2(lane.left(), y), pos2(lane.right(), y), col);
                }
                lp.label(
                    lane.left_top() + vec2(8., 10.),
                    Align2::LEFT_CENTER,
                    target.short(),
                    11.5,
                    rgb(0x6d707c),
                );
                let base_y = if target.bipolar() {
                    mid_y
                } else {
                    lane.bottom()
                };
                for selected in [false, true] {
                    for (key, m) in current
                        .iter()
                        .filter(|(k, _)| chosen.contains(*k) == selected)
                    {
                        let x = g.at(m.tick);
                        if x < lane.left() - 4. || x > lane.right() + 4. {
                            continue;
                        }
                        let v = target.read(m);
                        let y = y_of(target, v);
                        let (base_fill, _) = note_color(m.color);
                        let ink = if selected {
                            PICKED
                        } else if m.mute {
                            blend(base_fill, GROUND, 0.55)
                        } else {
                            base_fill
                        };
                        let tail = g.note(m).right().max(x + 4.);
                        lp.rule(pos2(x + 3., y), pos2(tail, y), blend(ink, DARK, 0.4));
                        lp.line_segment([pos2(x, base_y), pos2(x, y)], Stroke::new(2_f32, ink));
                        lp.circle_filled(pos2(x, y), 3., rgb(0x1a1b20));
                        lp.circle_stroke(pos2(x, y), 3., Stroke::new(1.5_f32, ink));
                        self.pages.probe(&format!("stem-{key}"), pos2(x, y));
                    }
                }
                if let Some((at, t, v)) = level {
                    lp.bold(
                        pos2(at.x + 8., (at.y - 8.).max(lane.top() + 8.)),
                        Align2::LEFT_CENTER,
                        &t.format(v),
                        12.,
                        WHITE,
                    );
                }
                // Clickable `Control ▸` selector on the left of the event lane.
                let label =
                    Rect::from_min_max(pos2(left, bottom), pos2(left + KEYS, view.bottom()));
                let ctrl_btn = ui.interact(
                    label,
                    ui.id().with(("roll-control-btn", id, channel)),
                    Sense::click(),
                );
                self.pages.probe("roll-control", label.center());
                if ctrl_btn.hovered() {
                    self.hint(format!(
                        "Control target: {}   click to switch",
                        target.name()
                    ));
                }
                let tp = ui.painter().with_clip_rect(label);
                tp.block(
                    label,
                    0,
                    if ctrl_btn.hovered() {
                        rgb(0x292b31)
                    } else {
                        PANEL
                    },
                );
                tp.rule(label.left_top(), label.right_top(), rgb(0x454852));
                tp.label(
                    pos2(label.right() - 14., label.top() + 14.),
                    Align2::RIGHT_CENTER,
                    "Control",
                    12.,
                    WHITE,
                );
                let c = pos2(label.right() - 7., label.top() + 14.);
                tp.add(Shape::convex_polygon(
                    vec![c + vec2(-2., -4.), c + vec2(3., 0.), c + vec2(-2., 4.)],
                    QUIET,
                    Stroke::NONE,
                ));
                tp.label(
                    pos2(label.right() - 8., label.top() + 30.),
                    Align2::RIGHT_CENTER,
                    target.short(),
                    10.5,
                    QUIET,
                );
                let cmenu = Id::new("roll-control-menu");
                if ctrl_btn.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(cmenu));
                }
                popup_below_widget(
                    ui,
                    cmenu,
                    &ctrl_btn,
                    PopupCloseBehavior::CloseOnClick,
                    |ui| {
                        menu_rows(ui);
                        for choice in ControlTarget::ALL {
                            let item = ui.selectable_label(target == choice, choice.name());
                            self.pages.probe(
                                &format!("roll-control-{}", choice.key()),
                                item.rect.center(),
                            );
                            if item.clicked() {
                                self.fl.roll.lane_target = choice;
                            }
                        }
                    },
                );
            }

            // The playhead, while the pattern plays: in PAT, and in SONG
            // while a clip of it plays.
            if let Some(t) = self.roll_playhead(d, id) {
                let x = g.x + (t / STEP as f64) as f32 * cell;
                self.pages.probe("roll-cursor", pos2(x, top));
                let pp = ui
                    .painter()
                    .with_clip_rect(Rect::from_min_max(pos2(left + KEYS, top), view.max));
                pp.rule(pos2(x, top + RULER), pos2(x, view.bottom()), ACCENT);
                pp.add(Shape::convex_polygon(
                    vec![
                        pos2(x - 5., top + RULER - 8.),
                        pos2(x + 5., top + RULER - 8.),
                        pos2(x, top + RULER),
                    ],
                    ACCENT,
                    Stroke::NONE,
                ));
            }

            self.roll_commit(id, pattern, channel, commit);
        });

        // Apply scroll updates outside `ScrollArea::show` so `ScrollArea::end` never overwrites them.
        if let Some((ox, oy)) = next_scroll {
            let mut state = out.state;
            if let Some(x) = ox {
                state.offset.x = x.max(0.);
            }
            if let Some(y) = oy {
                state.offset.y = y.max(0.);
            }
            state.store(ui.ctx(), out.id);
            ui.data_mut(|m| m.insert_temp(anchor, (ox, oy)));
            ui.ctx().request_repaint();
        } else if pan_delta != Vec2::ZERO {
            let mut state = out.state;
            state.offset = (state.offset + pan_delta).max(Vec2::ZERO);
            state.store(ui.ctx(), out.id);
            ui.ctx().request_repaint();
        }

        // Foreground dialogs (Note properties and Score tools).
        self.roll_note_prop_dialog(ui.ctx(), id, pattern, channel);
        self.roll_score_tool_dialog(ui.ctx(), id, pattern, channel, &own);

        if focused && !ui.ctx().wants_keyboard_input() && !self.fl.roll.has_dialog() {
            self.roll_keys(
                ui,
                d,
                id,
                pattern,
                channel,
                &own,
                unit,
                meter,
                length,
                view_left_tick,
            );
        }
    }

    /// Note properties dialog (`TPRNOTEPROPFORM`), opened by double-clicking a note.
    fn roll_note_prop_dialog(
        &mut self,
        ctx: &Context,
        pattern_id: &str,
        pattern: &Pattern,
        channel: &str,
    ) {
        let Some(mut dialog) = self.fl.roll.note_prop.take() else {
            return;
        };
        let mut accept = false;
        let mut close = false;
        Window::new(format!(
            "Note properties — {}",
            style::note_name(i32::from(dialog.draft.pitch))
        ))
        .id(Id::new("roll-note-prop"))
        .order(Order::Foreground)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_min_width(290.);
            Grid::new("note-prop-grid")
                .num_columns(2)
                .spacing(vec2(10., 6.))
                .show(ui, |ui| {
                    ui.label("Velocity");
                    let r = ui.add(Slider::new(&mut dialog.draft.velocity, 1..=127));
                    self.pages.probe("note-prop-velocity", r.rect.center());
                    ui.end_row();

                    ui.label("Pan");
                    let r = ui.add(Slider::new(&mut dialog.draft.pan, -100..=100).suffix("%"));
                    self.pages.probe("note-prop-pan", r.rect.center());
                    ui.end_row();

                    ui.label("Fine pitch");
                    let r = ui
                        .add(Slider::new(&mut dialog.draft.fine_pitch, -1200..=1200).suffix(" ct"));
                    self.pages.probe("note-prop-fine-pitch", r.rect.center());
                    ui.end_row();

                    ui.label("Release");
                    let r = ui.add(Slider::new(&mut dialog.draft.release, 0..=127));
                    self.pages.probe("note-prop-release", r.rect.center());
                    ui.end_row();

                    ui.label("Start tick");
                    let r = ui.add(DragValue::new(&mut dialog.draft.tick).speed(10.0));
                    self.pages.probe("note-prop-tick", r.rect.center());
                    ui.end_row();

                    ui.label("Duration");
                    let r = ui.add(
                        DragValue::new(&mut dialog.draft.duration)
                            .range(1..=u64::MAX)
                            .speed(10.0),
                    );
                    self.pages.probe("note-prop-duration", r.rect.center());
                    ui.end_row();

                    ui.label("Color group");
                    ui.horizontal(|ui| {
                        Grid::new("note-prop-colors")
                            .spacing(vec2(3., 3.))
                            .show(ui, |ui| {
                                for i in 0u8..16 {
                                    let (fill, rim) = note_color(i);
                                    let (rect, resp) =
                                        ui.allocate_exact_size(vec2(20., 18.), Sense::click());
                                    ui.painter().block(rect, 2, fill);
                                    ui.painter().outline(
                                        rect,
                                        2,
                                        if dialog.draft.color == i { WHITE } else { rim },
                                    );
                                    ui.painter().bold(
                                        rect.center(),
                                        Align2::CENTER_CENTER,
                                        &format!("{}", i + 1),
                                        9.5,
                                        blend(fill, DARK, 0.8),
                                    );
                                    self.pages.probe(
                                        &format!("note-prop-color-{}", i + 1),
                                        rect.center(),
                                    );
                                    if resp.clicked() {
                                        dialog.draft.color = i;
                                    }
                                    if (i + 1) % 8 == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
                    ui.end_row();

                    ui.label("Mute");
                    let r = ui.checkbox(&mut dialog.draft.mute, "Muted");
                    self.pages.probe("note-prop-mute", r.rect.center());
                    ui.end_row();
                });

            ui.add_space(8.);
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
            if !ctx.wants_keyboard_input() && ui.input(|i| i.key_pressed(Key::Enter)) {
                accept = true;
                close = true;
            }
            ui.horizontal(|ui| {
                let reset = ui.button("Reset");
                self.pages.probe("note-prop-reset", reset.rect.center());
                if reset.clicked() {
                    dialog.draft.velocity = LOUD;
                    dialog.draft.pan = 0;
                    dialog.draft.fine_pitch = 0;
                    dialog.draft.release = DEFAULT_RELEASE;
                    dialog.draft.mute = false;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let cancel = ui.button("Cancel");
                    self.pages.probe("note-prop-cancel", cancel.rect.center());
                    if cancel.clicked() {
                        close = true;
                    }
                    let ok = ui.button("Accept");
                    self.pages.probe("note-prop-accept", ok.rect.center());
                    if ok.clicked() {
                        accept = true;
                        close = true;
                    }
                });
            });
        });
        if accept {
            let note = dialog.draft.note(&dialog.channel);
            self.roll_commit(
                pattern_id,
                pattern,
                channel,
                Commit::SetNotes([(dialog.key, Some(note))].into()),
            );
        } else if !close {
            self.fl.roll.note_prop = Some(dialog);
        }
    }

    /// Live-preview Score tool dialogs (`Alt+Q/L/U/Y/R/S/A/F/K/X`).
    fn roll_score_tool_dialog(
        &mut self,
        ctx: &Context,
        pattern_id: &str,
        pattern: &Pattern,
        channel: &str,
        own: &BTreeMap<String, Hit>,
    ) {
        let Some(mut state) = self.fl.roll.score_tool.take() else {
            return;
        };
        let mut accept = false;
        let mut close = false;
        Window::new(state.tool.title())
            .id(Id::new("roll-score-tool"))
            .order(Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::RIGHT_TOP, vec2(-24., 96.))
            .show(ctx, |ui| {
                ui.set_min_width(280.);
                match &mut state.tool {
                    ScoreTool::Quantize {
                        grid,
                        start_strength,
                        duration_strength,
                        sensitivity,
                    } => {
                        ui.horizontal(|ui| {
                            ui.label("Grid:");
                            for g in QuantizeGrid::ALL {
                                let r = ui.selectable_label(*grid == g, g.name());
                                self.pages
                                    .probe(&format!("score-tool-q-{}", g.name()), r.rect.center());
                                if r.clicked() {
                                    *grid = g;
                                }
                            }
                        });
                        let mut start_pct = (*start_strength * 100.).round() as i32;
                        let r = ui.add(
                            Slider::new(&mut start_pct, 0..=100)
                                .text("Start time")
                                .suffix("%"),
                        );
                        self.pages.probe("score-tool-q-start", r.rect.center());
                        *start_strength = start_pct as f32 / 100.;

                        let mut dur_pct = (*duration_strength * 100.).round() as i32;
                        let r = ui.add(
                            Slider::new(&mut dur_pct, 0..=100)
                                .text("Duration")
                                .suffix("%"),
                        );
                        self.pages.probe("score-tool-q-dur", r.rect.center());
                        *duration_strength = dur_pct as f32 / 100.;

                        let mut sens_pct = (*sensitivity * 100.).round() as i32;
                        ui.add(
                            Slider::new(&mut sens_pct, 0..=100)
                                .text("Sensitivity")
                                .suffix("%"),
                        );
                        *sensitivity = sens_pct as f32 / 100.;
                    }
                    ScoreTool::Articulate {
                        multiply,
                        gap,
                        trim_overlaps,
                    } => {
                        let mut mul_pct = (*multiply * 100.).round() as i32;
                        ui.add(
                            Slider::new(&mut mul_pct, 10..=200)
                                .text("Multiply length")
                                .suffix("%"),
                        );
                        *multiply = mul_pct as f32 / 100.;
                        ui.add(Slider::new(gap, -240..=240).text("Gap").suffix(" ticks"));
                        ui.checkbox(trim_overlaps, "Trim overlaps");
                    }
                    ScoreTool::Chop { time_mul } => {
                        ui.label("Time multiplier:");
                        ui.horizontal(|ui| {
                            for m in ChopMul::ALL {
                                let r = ui.selectable_label(*time_mul == m, m.name());
                                self.pages.probe(
                                    &format!("score-tool-chop-{}", m.name()),
                                    r.rect.center(),
                                );
                                if r.clicked() {
                                    *time_mul = m;
                                }
                            }
                        });
                    }
                    ScoreTool::Flip {
                        horizontal,
                        vertical,
                        preserve_starts,
                    } => {
                        let r = ui.checkbox(horizontal, "Flip horizontally");
                        self.pages.probe("score-tool-flip-h", r.rect.center());
                        let r = ui.checkbox(vertical, "Flip vertically");
                        self.pages.probe("score-tool-flip-v", r.rect.center());
                        let r = ui.checkbox(preserve_starts, "Preserve start times");
                        self.pages
                            .probe("score-tool-flip-preserve", r.rect.center());
                    }
                    ScoreTool::Randomize {
                        seed,
                        pitch_range,
                        scale_quantized,
                        vel_var,
                        pan_var,
                        rel_var,
                    } => {
                        ui.horizontal(|ui| {
                            ui.label("Seed:");
                            ui.add(DragValue::new(seed).speed(1.));
                            if ui.button("Next").clicked() {
                                *seed = seed.wrapping_add(1);
                            }
                        });
                        ui.add(Slider::new(pitch_range, 0..=24).text("Pitch range"));
                        ui.checkbox(scale_quantized, "Quantize to active scale");
                        ui.add(Slider::new(vel_var, 0..=64).text("Velocity"));
                        ui.add(Slider::new(pan_var, 0..=100).text("Pan"));
                        ui.add(Slider::new(rel_var, 0..=64).text("Release"));
                    }
                    ScoreTool::Strum {
                        time_offset,
                        tension,
                        vel_slope,
                        preserve_end,
                    } => {
                        let r = ui.add(
                            Slider::new(time_offset, -240..=240)
                                .text("Time offset")
                                .suffix(" ticks"),
                        );
                        self.pages.probe("score-tool-strum-time", r.rect.center());
                        ui.add(Slider::new(tension, -1.0..=1.0).text("Tension"));
                        ui.add(Slider::new(vel_slope, -64..=64).text("Velocity slope"));
                        let r = ui.checkbox(preserve_end, "Preserve end");
                        self.pages.probe("score-tool-strum-end", r.rect.center());
                    }
                    ScoreTool::Arpeggiate {
                        pattern,
                        time_mul,
                        range_octaves,
                        gate,
                    } => {
                        ui.horizontal(|ui| {
                            ui.label("Pattern:");
                            for p in ArpPattern::ALL {
                                let r = ui.selectable_label(*pattern == p, p.name());
                                self.pages.probe(
                                    &format!("score-tool-arp-{}", p.name()),
                                    r.rect.center(),
                                );
                                if r.clicked() {
                                    *pattern = p;
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Rate:");
                            for rate in ArpRate::ALL {
                                let r = ui.selectable_label(*time_mul == rate, rate.name());
                                self.pages.probe(
                                    &format!("score-tool-arp-rate-{}", rate.name()),
                                    r.rect.center(),
                                );
                                if r.clicked() {
                                    *time_mul = rate;
                                }
                            }
                        });
                        ui.add(Slider::new(range_octaves, 1..=4).text("Range (octaves)"));
                        let mut gate_pct = (*gate * 100.).round() as i32;
                        ui.add(
                            Slider::new(&mut gate_pct, 10..=100)
                                .text("Gate")
                                .suffix("%"),
                        );
                        *gate = gate_pct as f32 / 100.;
                    }
                    ScoreTool::Flam {
                        time_offset,
                        vel_ratio,
                    } => {
                        ui.add(
                            Slider::new(time_offset, 10..=240)
                                .text("Time offset")
                                .suffix(" ticks"),
                        );
                        let mut ratio_pct = (*vel_ratio * 100.).round() as i32;
                        ui.add(
                            Slider::new(&mut ratio_pct, 10..=100)
                                .text("Grace velocity")
                                .suffix("%"),
                        );
                        *vel_ratio = ratio_pct as f32 / 100.;
                    }
                    ScoreTool::Limit {
                        min_pitch,
                        max_pitch,
                        wrap,
                        scale_snap,
                    } => {
                        let min_lbl = format!("Min ({})", style::note_name(i32::from(*min_pitch)));
                        let max_lbl = format!("Max ({})", style::note_name(i32::from(*max_pitch)));
                        ui.add(Slider::new(min_pitch, 0..=127).text(min_lbl));
                        ui.add(Slider::new(max_pitch, 0..=127).text(max_lbl));
                        ui.horizontal(|ui| {
                            ui.label("Mode:");
                            if ui.selectable_label(*wrap, "Wrap").clicked() {
                                *wrap = true;
                            }
                            if ui.selectable_label(!*wrap, "Clamp").clicked() {
                                *wrap = false;
                            }
                        });
                        ui.checkbox(scale_snap, "Snap to active scale");
                    }
                    ScoreTool::ScaleLevels {
                        target,
                        multiply,
                        offset,
                        center,
                    } => {
                        ui.horizontal(|ui| {
                            ui.label("Target:");
                            for t in ControlTarget::ALL {
                                let r = ui.selectable_label(*target == t, t.short());
                                self.pages.probe(
                                    &format!("score-tool-scale-{}", t.key()),
                                    r.rect.center(),
                                );
                                if r.clicked() && *target != t {
                                    *target = t;
                                    *center = t.default_val();
                                }
                            }
                        });
                        let mut mul_pct = (*multiply * 100.).round() as i32;
                        let r = ui.add(
                            Slider::new(&mut mul_pct, 0..=200)
                                .text("Multiply")
                                .suffix("%"),
                        );
                        self.pages.probe("score-tool-scale-mul", r.rect.center());
                        *multiply = mul_pct as f32 / 100.;

                        let r = ui.add(Slider::new(offset, -100..=100).text("Offset"));
                        self.pages.probe("score-tool-scale-off", r.rect.center());

                        let (lo, hi) = target.min_max();
                        ui.add(Slider::new(center, lo..=hi).text("Center"));
                    }
                }
                ui.add_space(8.);
                if ui.input(|i| i.key_pressed(Key::Escape)) {
                    close = true;
                }
                if !ctx.wants_keyboard_input() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    accept = true;
                    close = true;
                }
                ui.horizontal(|ui| {
                    let reset = ui.button("Reset");
                    self.pages.probe("score-tool-reset", reset.rect.center());
                    if reset.clicked() {
                        state.tool.reset();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let cancel = ui.button("Cancel");
                        self.pages.probe("score-tool-cancel", cancel.rect.center());
                        if cancel.clicked() {
                            close = true;
                        }
                        let ok = ui.button("Accept");
                        self.pages.probe("score-tool-accept", ok.rect.center());
                        if ok.clicked() {
                            accept = true;
                            close = true;
                        }
                    });
                });
            });
        if accept {
            let preview = preview_score_tool(
                &state.tool,
                own,
                &state.targets,
                self.fl.roll.scale_root,
                self.fl.roll.scale_kind,
            );
            let mut edits: BTreeMap<String, Option<Note>> = preview
                .changed
                .into_iter()
                .map(|(k, opt)| (k, opt.map(|h| h.note(channel))))
                .collect();
            for h in preview.added {
                edits.insert(fresh_id(), Some(h.note(channel)));
            }
            self.roll_commit(pattern_id, pattern, channel, Commit::SetNotes(edits));
        } else if !close {
            self.fl.roll.score_tool = Some(state);
        }
    }

    /// Writes a finished gesture as one `notes` edit, with only the notes it
    /// changes. Preserves every `Note` field and each note's own channel.
    fn roll_commit(&mut self, pattern_id: &str, pattern: &Pattern, channel: &str, commit: Commit) {
        let (set, remove): (BTreeMap<String, Note>, BTreeSet<String>) = match commit {
            Commit::None => return,
            Commit::Add(note) => {
                self.fl.roll.template = Some(note);
                ([(fresh_id(), note.note(channel))].into(), BTreeSet::new())
            }
            Commit::Change(notes) => {
                let mut set = BTreeMap::new();
                let mut remove = BTreeSet::new();
                for (k, n) in notes {
                    match n {
                        Some(n) => {
                            let ch = pattern
                                .events
                                .get(&k)
                                .map_or(channel, |e| e.channel.as_str());
                            set.insert(k, n.note(ch));
                        }
                        None => {
                            remove.insert(k);
                        }
                    }
                }
                (set, remove)
            }
            Commit::SetNotes(notes) => {
                let mut set = BTreeMap::new();
                let mut remove = BTreeSet::new();
                for (k, n) in notes {
                    match n {
                        Some(n) => {
                            set.insert(k, n);
                        }
                        None => {
                            remove.insert(k);
                        }
                    }
                }
                (set, remove)
            }
            Commit::Copy(notes) => {
                let copies: BTreeMap<String, Note> = notes
                    .into_iter()
                    .map(|n| (fresh_id(), n.note(channel)))
                    .collect();
                self.fl.roll.pick(copies.keys().cloned());
                (copies, BTreeSet::new())
            }
            Commit::Paint(notes, covered) => (
                notes
                    .into_iter()
                    .map(|n| (fresh_id(), n.note(channel)))
                    .collect(),
                covered,
            ),
        };
        let set: BTreeMap<String, Note> = set
            .into_iter()
            .filter(|(k, n)| pattern.events.get(k) != Some(n))
            .collect();
        let remove: Vec<String> = remove
            .into_iter()
            .filter(|k| pattern.events.contains_key(k))
            .collect();
        if set.is_empty() && remove.is_empty() {
            return;
        }
        let mut op = json!({"op":"notes","pattern":pattern_id});
        if !set.is_empty() {
            op["set"] = json!(set);
        }
        if !remove.is_empty() {
            op["remove"] = json!(remove);
        }
        self.fl_edit(op);
    }

    /// FL Studio's Piano roll keyboard shortcuts while the window has focus.
    #[allow(clippy::too_many_arguments)]
    fn roll_keys(
        &mut self,
        ui: &Ui,
        d: &Pages,
        pattern_id: &str,
        pattern: &Pattern,
        channel: &str,
        own: &BTreeMap<String, Hit>,
        unit: u64,
        meter: Meter,
        length: u64,
        view_left_tick: u64,
    ) {
        let mut tool = None;
        let mut all = false;
        let mut none = false;
        let mut delete = false;
        let mut dt: i64 = 0;
        let mut dp: i64 = 0;
        let mut rotate: i64 = 0;
        let mut zoom_steps: i32 = 0;
        let mut copy = false;
        let mut cut = false;
        let mut paste = false;
        let mut select_time = false;
        let mut toggle_compact = false;
        let mut toggle_ghosts = false;
        let mut toggle_editable_ghosts = false;
        let mut toggle_scale = false;
        let mut action: Option<RollAction> = None;
        let lane_target = self.fl.roll.lane_target;

        ui.input_mut(|i| {
            i.events.retain(|event| match event {
                eframe::egui::Event::Copy => {
                    copy = true;
                    false
                }
                eframe::egui::Event::Cut => {
                    cut = true;
                    false
                }
                eframe::egui::Event::Paste(_) => {
                    paste = true;
                    false
                }
                eframe::egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let cmd = modifiers.command || modifiers.ctrl;
                    let shift = modifiers.shift;
                    let alt = modifiers.alt;
                    match (cmd, shift, alt, *key) {
                        // Plain tool keys, Delete/Backspace, PageUp/PageDown.
                        (false, false, false, k) => {
                            if let Some(t) = Tool::ALL.iter().find(|t| t.key() == k) {
                                tool = Some(*t);
                                false
                            } else if matches!(k, Key::Delete | Key::Backspace) {
                                delete = true;
                                false
                            } else if k == Key::PageUp {
                                zoom_steps += 1;
                                false
                            } else if k == Key::PageDown {
                                zoom_steps -= 1;
                                false
                            } else {
                                true
                            }
                        }
                        // Ctrl shortcuts.
                        (true, false, false, Key::A) => {
                            all = true;
                            false
                        }
                        (true, false, false, Key::D) => {
                            none = true;
                            false
                        }
                        (true, false, false, Key::B) => {
                            action = Some(RollAction::Duplicate);
                            false
                        }
                        (true, false, false, Key::C) => {
                            copy = true;
                            false
                        }
                        (true, false, false, Key::X) => {
                            cut = true;
                            false
                        }
                        (true, false, false, Key::V) => {
                            paste = true;
                            false
                        }
                        (true, false, false, Key::Q) => {
                            action = Some(RollAction::QuickQuantize { end: true });
                            false
                        }
                        (true, false, false, Key::L) => {
                            action = Some(RollAction::QuickLegato);
                            false
                        }
                        (true, false, false, Key::G) => {
                            action = Some(RollAction::Glue);
                            false
                        }
                        (true, false, false, Key::U) => {
                            action = Some(RollAction::QuickChop);
                            false
                        }
                        (true, false, false, Key::Enter) => {
                            select_time = true;
                            false
                        }
                        (true, false, false, Key::ArrowUp) => {
                            dp += 12;
                            false
                        }
                        (true, false, false, Key::ArrowDown) => {
                            dp -= 12;
                            false
                        }
                        // Shift shortcuts.
                        (false, true, false, Key::I) => {
                            action = Some(RollAction::InvertSelection);
                            false
                        }
                        (false, true, false, Key::D) => {
                            action = Some(RollAction::DiscardLengths);
                            false
                        }
                        (false, true, false, Key::Q) => {
                            action = Some(RollAction::QuickQuantize { end: false });
                            false
                        }
                        (false, true, false, Key::C) => {
                            action = Some(RollAction::SelectByColor);
                            false
                        }
                        (false, true, false, Key::Enter) => {
                            toggle_compact = true;
                            false
                        }
                        (false, true, false, Key::ArrowUp) => {
                            dp += 1;
                            false
                        }
                        (false, true, false, Key::ArrowDown) => {
                            dp -= 1;
                            false
                        }
                        (false, true, false, Key::ArrowRight) => {
                            dt += 1;
                            false
                        }
                        (false, true, false, Key::ArrowLeft) => {
                            dt -= 1;
                            false
                        }
                        // Ctrl+Shift shortcuts.
                        (true, true, false, Key::ArrowRight) => {
                            rotate += 1;
                            false
                        }
                        (true, true, false, Key::ArrowLeft) => {
                            rotate -= 1;
                            false
                        }
                        // Ctrl+Alt shortcuts.
                        (true, false, true, Key::V) => {
                            toggle_editable_ghosts = true;
                            false
                        }
                        // Shift+Alt shortcuts.
                        (false, true, true, Key::M) => {
                            action = Some(RollAction::MuteSelected(false));
                            false
                        }
                        // Alt shortcuts: view toggles, markers, recolor, mute, score tools.
                        (false, false, true, Key::V) => {
                            toggle_ghosts = true;
                            false
                        }
                        (false, false, true, Key::B) => {
                            toggle_scale = true;
                            false
                        }
                        (false, false, true, Key::C) => {
                            action = Some(RollAction::RecolorSelected);
                            false
                        }
                        (false, false, true, Key::M) => {
                            action = Some(RollAction::MuteSelected(true));
                            false
                        }
                        (false, false, true, Key::T) => {
                            action = Some(RollAction::AddMarker);
                            false
                        }
                        (false, false, true, Key::Q) => {
                            action = Some(RollAction::OpenTool(ScoreTool::quantize()));
                            false
                        }
                        (false, false, true, Key::L) => {
                            action = Some(RollAction::OpenTool(ScoreTool::articulate()));
                            false
                        }
                        (false, false, true, Key::U) => {
                            action = Some(RollAction::OpenTool(ScoreTool::chop()));
                            false
                        }
                        (false, false, true, Key::Y) => {
                            action = Some(RollAction::OpenTool(ScoreTool::flip()));
                            false
                        }
                        (false, false, true, Key::R) => {
                            action = Some(RollAction::OpenTool(ScoreTool::randomize()));
                            false
                        }
                        (false, false, true, Key::S) => {
                            action = Some(RollAction::OpenTool(ScoreTool::strum()));
                            false
                        }
                        (false, false, true, Key::A) => {
                            action = Some(RollAction::OpenTool(ScoreTool::arpeggiate()));
                            false
                        }
                        (false, false, true, Key::F) => {
                            action = Some(RollAction::OpenTool(ScoreTool::flam()));
                            false
                        }
                        (false, false, true, Key::K) => {
                            action = Some(RollAction::OpenTool(ScoreTool::limit()));
                            false
                        }
                        (false, false, true, Key::X) => {
                            action =
                                Some(RollAction::OpenTool(ScoreTool::scale_levels(lane_target)));
                            false
                        }
                        _ => true,
                    }
                }
                _ => true,
            });
        });

        if let Some(tool) = tool {
            self.fl.roll.tool = tool;
        }
        if zoom_steps != 0 {
            self.fl.roll.zoom = (self.fl.roll.zoom + zoom_steps as f32 * 0.5).clamp(-3., 5.);
        }
        if toggle_compact {
            self.fl.roll.lane_compact = !self.fl.roll.lane_compact;
        }
        if toggle_ghosts {
            self.fl.roll.show_ghosts = !self.fl.roll.show_ghosts;
        }
        if toggle_editable_ghosts {
            self.fl.roll.editable_ghosts = !self.fl.roll.editable_ghosts;
        }
        if toggle_scale {
            self.fl.roll.scale_highlight = !self.fl.roll.scale_highlight;
        }
        if all {
            self.fl.roll.pick(own.keys().cloned());
        }
        if none {
            self.fl.roll.pick([]);
        }
        if select_time {
            let targets: Vec<&Hit> = if self.fl.roll.picked.is_empty() {
                own.values().collect()
            } else {
                self.fl
                    .roll
                    .picked
                    .iter()
                    .filter_map(|k| own.get(k))
                    .collect()
            };
            let (a, b) = if targets.is_empty() {
                (0, length)
            } else {
                let lo = targets.iter().map(|n| n.tick).min().unwrap_or(0);
                let hi = targets.iter().map(|n| n.end()).max().unwrap_or(length);
                if hi > lo {
                    (lo, hi)
                } else {
                    (0, length)
                }
            };
            let base_t = self.roll_clip_origin(d, pattern_id).unwrap_or(0);
            let fa = tick_to_frame(d, base_t + a);
            let fb = tick_to_frame(d, base_t + b);
            if fb > fa {
                self.set_range(Some([fa, fb]));
            }
        }
        if copy || cut {
            let keys: Vec<String> = if self.fl.roll.picked.is_empty() {
                own.keys().cloned().collect()
            } else {
                self.fl.roll.picked.iter().cloned().collect()
            };
            let mut copied: Vec<Note> = keys
                .iter()
                .filter_map(|k| own.get(k).map(|h| h.note(channel)))
                .collect();
            copied.sort_by(|a, b| a.tick.cmp(&b.tick).then(a.pitch.cmp(&b.pitch)));
            if !copied.is_empty() {
                self.fl.clipboard.notes = copied;
                if cut {
                    let gone = keys.into_iter().map(|k| (k, None)).collect();
                    self.fl.roll.pick([]);
                    self.roll_commit(pattern_id, pattern, channel, Commit::Change(gone));
                    return;
                }
            }
        }
        if paste && !self.fl.clipboard.notes.is_empty() {
            let bar = meter.bar();
            let min_tick = self
                .fl
                .clipboard
                .notes
                .iter()
                .map(|n| n.tick)
                .min()
                .unwrap_or(0);
            let min_bar = (min_tick / bar) * bar;
            let paste_bar = (view_left_tick / bar) * bar;
            let delta = paste_bar as i64 - min_bar as i64;
            let pasted: Vec<Hit> = self
                .fl
                .clipboard
                .notes
                .iter()
                .map(|n| {
                    let mut h = Hit::of(n);
                    h.tick = (h.tick as i64 + delta).max(0) as u64;
                    h
                })
                .collect();
            self.roll_commit(pattern_id, pattern, channel, Commit::Copy(pasted));
            return;
        }
        if let Some(act) = action {
            self.roll_run_action(act, d, pattern_id, pattern, channel, own, unit, meter);
            return;
        }
        if rotate != 0 {
            let targets: Vec<String> = if self.fl.roll.picked.is_empty() {
                own.keys().cloned().collect()
            } else {
                self.fl.roll.picked.iter().cloned().collect()
            };
            let step = if unit > 1 { unit } else { STEP };
            let changed = rotate_notes(own, &targets, rotate, step);
            self.roll_commit(pattern_id, pattern, channel, Commit::Change(changed));
            return;
        }
        let picks: Vec<String> = self.fl.roll.picked.iter().cloned().collect();
        if picks.is_empty() {
            return;
        }
        if delete {
            let gone = picks.into_iter().map(|k| (k, None)).collect();
            self.roll_commit(pattern_id, pattern, channel, Commit::Change(gone));
            return;
        }
        if dt == 0 && dp == 0 {
            return;
        }
        let dt = dt * unit as i64;
        let mut notes = BTreeMap::new();
        for k in picks {
            let Some(&n) = own.get(&k) else {
                continue;
            };
            let (Ok(tick), Ok(pitch)) = (
                u64::try_from(n.tick as i64 + dt),
                u8::try_from(i64::from(n.pitch) + dp),
            ) else {
                return;
            };
            if pitch > 127 {
                return;
            }
            notes.insert(k, Some(Hit { tick, pitch, ..n }));
        }
        self.roll_commit(pattern_id, pattern, channel, Commit::Change(notes));
    }

    /// Adds a Playlist marker at the current playhead / song position (`Alt+T`).
    fn roll_add_marker(&mut self, d: &Pages, pattern_id: &str) {
        let tick = if let Some(t) = self.roll_playhead(d, pattern_id) {
            let base = self.roll_clip_origin(d, pattern_id).unwrap_or(0);
            base + t.round().max(0.) as u64
        } else {
            frame_to_tick(d, self.position).round().max(0.) as u64
        };
        let name = (1..)
            .map(|n| format!("Marker {n}"))
            .find(|n| !d.playlist.markers.contains_key(n))
            .unwrap();
        self.fl_edit(
            json!({"op":"arrange","edits":[{"path":["playlist","markers",name],"value":tick}]}),
        );
    }

    /// Start tick in the song of the active clip of `pattern` under the song
    /// position (used in SONG mode for ruler range & seek).
    fn roll_clip_origin(&self, d: &Pages, pattern: &str) -> Option<u64> {
        if self.fl.mode != Mode::Song || self.looping.is_some() {
            return None;
        }
        d.view
            .clips
            .iter()
            .filter(|c| c.pattern == pattern && !d.playlist.muted(u64::from(c.track)))
            .filter_map(|c| {
                let &[a, b] = d.view.bounds.get(&c.id)?;
                (a..b).contains(&self.position).then_some((a, c.tick))
            })
            .max_by_key(|(a, _)| *a)
            .map(|(_, tick)| tick)
    }

    /// How far into the pattern the playhead is, in ticks, while the
    /// pattern plays: looping in PAT, or in SONG through the clip of it
    /// under the song position.
    fn roll_playhead(&self, d: &Pages, pattern: &str) -> Option<f64> {
        if !self.playing || self.playing_file {
            return None;
        }
        let ticks = |frame| d.clock.display_beat(frame).map(|beat| beat * PPQ as f64);
        if let Some(looping) = &self.looping {
            return (looping == pattern)
                .then(|| ticks(self.loop_frame))
                .flatten();
        }
        let (start, tick) = d
            .view
            .clips
            .iter()
            .filter(|c| c.pattern == pattern && !d.playlist.muted(u64::from(c.track)))
            .filter_map(|c| {
                let &[a, b] = d.view.bounds.get(&c.id)?;
                (a..b).contains(&self.position).then_some((a, c.tick))
            })
            .max_by_key(|(a, _)| *a)?;
        if self.position == start {
            return Some(0.);
        }
        Some((ticks(self.position)? - tick as f64).max(0.))
    }
}

/// For the rehearsals: what the Piano roll lights, selects and configures.
#[cfg(test)]
impl Studio {
    /// The key the mouse holds down, lit orange.
    pub(crate) fn roll_held(&self) -> Option<u8> {
        self.fl.roll.held
    }
    /// The selected notes, in order.
    pub(crate) fn roll_picked(&self) -> Vec<String> {
        self.fl.roll.picked.iter().cloned().collect()
    }
    pub(crate) fn roll_tool_name(&self) -> &'static str {
        self.fl.roll.tool.name()
    }
    pub(crate) fn roll_lane_height(&self) -> f32 {
        if self.fl.roll.lane_compact {
            LANE_COMPACT
        } else {
            self.fl.roll.lane_height
        }
    }
    pub(crate) fn roll_lane_target(&self) -> &'static str {
        self.fl.roll.lane_target.key()
    }
    pub(crate) fn roll_show_ghosts(&self) -> bool {
        self.fl.roll.show_ghosts
    }
    pub(crate) fn roll_editable_ghosts(&self) -> bool {
        self.fl.roll.editable_ghosts
    }
    pub(crate) fn roll_scale_highlight(&self) -> bool {
        self.fl.roll.scale_highlight
    }
    pub(crate) fn roll_active_color(&self) -> u8 {
        self.fl.roll.active_color
    }
    pub(crate) fn roll_zoom(&self) -> (f32, f32) {
        (self.fl.roll.zoom, self.fl.roll.vzoom)
    }
    pub(crate) fn roll_has_note_prop(&self) -> bool {
        self.fl.roll.note_prop.is_some()
    }
    pub(crate) fn roll_has_score_tool(&self) -> bool {
        self.fl.roll.score_tool.is_some()
    }
    /// Sets Note properties dialog fields directly for precise rehearsal checks.
    pub(crate) fn roll_set_note_prop(
        &mut self,
        velocity: u8,
        pan: i8,
        fine_pitch: i16,
        release: u8,
        color: u8,
        mute: bool,
    ) {
        if let Some(np) = &mut self.fl.roll.note_prop {
            np.draft.velocity = velocity;
            np.draft.pan = pan;
            np.draft.fine_pitch = fine_pitch;
            np.draft.release = release;
            np.draft.color = color;
            np.draft.mute = mute;
        }
    }
    /// Adjusts Scale levels dialog parameters for precise rehearsal checks.
    pub(crate) fn roll_set_scale_levels(&mut self, multiply: f32, offset: i32) {
        if let Some(st) = &mut self.fl.roll.score_tool {
            if let ScoreTool::ScaleLevels {
                multiply: m,
                offset: o,
                ..
            } = &mut st.tool
            {
                *m = multiply;
                *o = offset;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_snap_follows_the_zoom() {
        let meter = Meter::default();
        assert_eq!(Snap::Line.ticks(CELL, meter), STEP);
        assert_eq!(Snap::Line.ticks(CELL * 2., meter), STEP / 2);
        assert_eq!(Snap::Line.ticks(CELL * 4., meter), STEP / 4);
        assert_eq!(Snap::Line.ticks(CELL / 2., meter), meter.pulse());
        assert_eq!(Snap::Line.ticks(1., meter), meter.bar());
        assert_eq!(Snap::Off.ticks(CELL, meter), 1);
        assert_eq!(Snap::Bar.ticks(CELL, meter), 4 * PPQ);
        assert_eq!(nearest(359., STEP), 240);
        assert_eq!(nearest(361., STEP), 480);
    }

    #[test]
    fn either_end_of_a_note_resizes_it_and_a_short_one_only_moves() {
        let r = Rect::from_min_size(pos2(100., 0.), vec2(64., 14.));
        assert_eq!(zone(r, pos2(102., 7.), true), Zone::Start);
        assert_eq!(zone(r, pos2(102., 7.), false), Zone::Body);
        assert_eq!(zone(r, pos2(162., 7.), true), Zone::End);
        assert_eq!(zone(r, pos2(162., 7.), false), Zone::End);
        assert_eq!(zone(r, pos2(130., 7.), true), Zone::Body);
        let short = Rect::from_min_size(pos2(100., 0.), vec2(8., 14.));
        assert_eq!(zone(short, pos2(107., 7.), true), Zone::Body);
    }

    #[test]
    fn past_a_black_key_the_white_keys_widen() {
        let g = Roll {
            x: 72.,
            y: 0.,
            cell: CELL,
            row: ROW,
        };
        let keys = Rect::from_min_max(pos2(0., 0.), pos2(KEYS, 128. * ROW));
        let row = g.top(61);
        assert_eq!(key_at(&g, keys, pos2(10., row + 4.)), 61);
        assert_eq!(key_at(&g, keys, pos2(60., row + 4.)), 62);
        assert_eq!(key_at(&g, keys, pos2(60., row + 12.)), 60);
        assert_eq!(key_at(&g, keys, pos2(60., g.top(64) + 4.)), 64);
    }

    #[test]
    fn scale_highlighting_and_snapping_match_intervals() {
        assert!(in_scale(60, 0, ScaleKind::Major));
        assert!(!in_scale(61, 0, ScaleKind::Major));
        assert!(in_scale(62, 0, ScaleKind::Major));
        assert!(in_scale(63, 0, ScaleKind::MinorNatural));
        assert_eq!(snap_to_scale(61, 0, ScaleKind::Major), 62);
        assert_eq!(snap_to_scale(60, 0, ScaleKind::Major), 60);
    }

    #[test]
    fn quick_glue_legato_and_rotate_preserve_all_note_fields() {
        let h = |tick, duration, pitch| Hit {
            tick,
            duration,
            pitch,
            velocity: 90,
            pan: -25,
            mute: false,
            fine_pitch: 50,
            release: 80,
            color: 3,
        };
        let own: BTreeMap<String, Hit> = [
            ("a".into(), h(0, 240, 60)),
            ("b".into(), h(240, 240, 60)),
            ("c".into(), h(720, 240, 64)),
        ]
        .into();
        let keys: Vec<String> = own.keys().cloned().collect();
        let glued = quick_glue(&own, &keys);
        assert_eq!(glued.get("a").copied().flatten().unwrap().duration, 480);
        assert_eq!(glued.get("a").copied().flatten().unwrap().fine_pitch, 50);
        assert_eq!(glued.get("b"), Some(&None));

        let leg = quick_legato(&own, &keys);
        assert_eq!(leg["b"].unwrap().duration, 480);
        assert_eq!(leg["b"].unwrap().color, 3);

        let rot = rotate_notes(&own, &keys, 1, 240);
        assert_eq!(rot["a"].unwrap().tick, 240);
        assert_eq!(rot["c"].unwrap().tick, 0);
    }

    #[test]
    fn score_tool_previews_compute_expected_transforms() {
        let base = |tick, duration, pitch| Hit {
            tick,
            duration,
            pitch,
            velocity: 80,
            pan: 0,
            mute: false,
            fine_pitch: 0,
            release: 64,
            color: 0,
        };
        let own: BTreeMap<String, Hit> = [
            ("a".into(), base(0, 960, 60)),
            ("b".into(), base(0, 960, 64)),
            ("c".into(), base(0, 960, 67)),
        ]
        .into();
        let keys: Vec<String> = own.keys().cloned().collect();

        // Flip vertical mirrors 60..67 -> 67, 63, 60.
        let flip = preview_score_tool(
            &ScoreTool::Flip {
                horizontal: false,
                vertical: true,
                preserve_starts: false,
            },
            &own,
            &keys,
            0,
            ScaleKind::Major,
        );
        assert_eq!(flip.changed["a"].unwrap().pitch, 67);
        assert_eq!(flip.changed["b"].unwrap().pitch, 63);
        assert_eq!(flip.changed["c"].unwrap().pitch, 60);

        // Strum offsets chord notes ascending.
        let strum = preview_score_tool(&ScoreTool::strum(), &own, &keys, 0, ScaleKind::Major);
        assert_eq!(strum.changed["a"].unwrap().tick, 0);
        assert_eq!(strum.changed["b"].unwrap().tick, 40);
        assert_eq!(strum.changed["c"].unwrap().tick, 80);

        // Arpeggiate replaces 3 chord notes across 960 ticks at step 240 with 4 notes.
        let arp = preview_score_tool(&ScoreTool::arpeggiate(), &own, &keys, 0, ScaleKind::Major);
        assert!(arp.changed.values().all(Option::is_none));
        assert_eq!(arp.added.len(), 4);
        assert_eq!(
            arp.added.iter().map(|n| n.pitch).collect::<Vec<_>>(),
            vec![60, 64, 67, 60]
        );
    }
}
