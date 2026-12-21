//! The docked Playlist. Each track also owns its Mixer strip. MIDI clips
//! play the instrument named in their header, audio clips play on audio
//! tracks, and buses only receive routed audio. Each gesture is one edit.
//!
//! Time runs evenly in ticks across the window, as FL Studio's bars stay
//! even when the tempo changes. The song position, the range and audio
//! clips sit at frames, which the tempo map places on the ruler.
use super::*;
use crate::controls::Light;
use egui_phosphor::regular as ph;
use philoop_music::playlist::{beat, Kind, Pattern, PPQ, STEP};
use philoop_music::Meter;
use std::collections::{BTreeMap, BTreeSet};

const HEADS: f32 = 160.;
const FOLD: f32 = 20.;
/// The scroll bars' thickness.
const BAR: f32 = 9.;
/// The ruler under the scroll bar: the markers, then the bar numbers.
const MARKS: f32 = 14.;
const NUMBERS: f32 = 18.;
const RULER: f32 = BAR + MARKS + NUMBERS;
/// Track height and the name strip along the top of a clip.
const TRACK: f32 = 54.;
const TRACK_MIN: f32 = 40.;
const TRACK_MAX: f32 = 140.;
const HEAD: f32 = 13.;
/// The part of each clip end that resizes instead of moving.
const EDGE: f32 = 6.;
/// Grid lines closer than this give way to coarser ones. Line snap snaps
/// to the lines that show.
const GAP: f64 = 8.;
/// FL Studio's zoom, in points per quarter note, and how far it goes.
const ZOOM: f64 = 12.;
const ZOOM_MIN: f64 = 0.25;
const ZOOM_MAX: f64 = 800.;
/// A clip dragged less than this sideways keeps its time, so a drag to
/// another track never nudges it.
const STILL: f32 = 3.;
/// Pointer margin near grid edges that triggers auto-scrolling during drags.
const AUTO_SCROLL_MARGIN: f32 = 12.;
/// Exact 1-semitone pitch ratio (`2^(1/12)`).
const SEMITONE: f64 = 1.059_463_094_359_295_3;

const GRID: Color32 = rgb(0x1d2025);
const ROW_LINE: Color32 = rgb(0x2a2d33);
const BAR_LINE: Color32 = rgb(0x3d414a);
const BEAT_LINE: Color32 = rgb(0x2e3138);
const STEP_LINE: Color32 = rgb(0x25282e);
const HEAD_FILL: Color32 = rgb(0x2b2d33);
const MARKER: Color32 = COLORS[4];

/// FL Studio's Playlist tools, in FL's order, with their keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tool {
    #[default]
    Draw,
    Paint,
    Delete,
    Mute,
    Slip,
    Slice,
    Select,
    Zoom,
    Playback,
}

impl Tool {
    const ALL: [Self; 9] = [
        Self::Draw,
        Self::Paint,
        Self::Delete,
        Self::Mute,
        Self::Slip,
        Self::Slice,
        Self::Select,
        Self::Zoom,
        Self::Playback,
    ];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Draw => "Draw",
            Self::Paint => "Paint",
            Self::Delete => "Delete",
            Self::Mute => "Mute",
            Self::Slip => "Slip",
            Self::Slice => "Slice",
            Self::Select => "Select",
            Self::Zoom => "Zoom",
            Self::Playback => "Playback",
        }
    }
    fn key(self) -> Key {
        match self {
            Self::Draw => Key::P,
            Self::Paint => Key::B,
            Self::Delete => Key::D,
            Self::Mute => Key::T,
            Self::Slip => Key::S,
            Self::Slice => Key::C,
            Self::Select => Key::E,
            Self::Zoom => Key::Z,
            Self::Playback => Key::Y,
        }
    }
    fn letter(self) -> &'static str {
        match self {
            Self::Draw => "P",
            Self::Paint => "B",
            Self::Delete => "D",
            Self::Mute => "T",
            Self::Slip => "S",
            Self::Slice => "C",
            Self::Select => "E",
            Self::Zoom => "Z",
            Self::Playback => "Y",
        }
    }
    fn glyph(self) -> &'static str {
        match self {
            Self::Draw => ph::PENCIL_SIMPLE,
            Self::Paint => ph::PAINT_BRUSH,
            Self::Delete => ph::PROHIBIT,
            Self::Mute => ph::SPEAKER_SLASH,
            Self::Slip => ph::ARROWS_LEFT_RIGHT,
            Self::Slice => ph::SCISSORS,
            Self::Select => ph::SELECTION,
            Self::Zoom => ph::MAGNIFYING_GLASS,
            Self::Playback => ph::SPEAKER_HIGH,
        }
    }
}

/// FL Studio's snap: Main (global toolbar snap), Line (visible grid lines),
/// Bar, Beat, Step, or nothing. Alt snaps to nothing while held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Snap {
    Main,
    #[default]
    Line,
    Bar,
    Beat,
    Step,
    None,
}

impl Snap {
    const ALL: [Self; 6] = [
        Self::Main,
        Self::Line,
        Self::Bar,
        Self::Beat,
        Self::Step,
        Self::None,
    ];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Main => "(main)",
            Self::Line => "Line",
            Self::Bar => "Bar",
            Self::Beat => "Beat",
            Self::Step => "Step",
            Self::None => "(none)",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Line => "line",
            Self::Bar => "bar",
            Self::Beat => "beat",
            Self::Step => "step",
            Self::None => "none",
        }
    }
    /// The ticks between the lines it snaps to, with `line` the grid's and
    /// `global_snap` the toolbar's snap index.
    fn unit(self, meter: Meter, line: u64, global_snap: usize) -> Option<u64> {
        match self {
            Self::Main => match global_snap {
                2 => None,
                3 => Some(STEP),
                4 => Some(2 * STEP),
                5 => Some(meter.pulse()),
                6 => Some(meter.bar()),
                _ => Some(line),
            },
            Self::Line => Some(line),
            Self::Bar => Some(meter.bar()),
            Self::Beat => Some(meter.pulse()),
            Self::Step => Some(STEP),
            Self::None => None,
        }
    }
}

/// Which horizontal edge of a clip is being trimmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipEdge {
    Left,
    Right,
}

/// A clip on the Playlist: a MIDI clip or an audio clip, by ID.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Pick {
    Midi(String),
    Audio(String),
}

/// A drag in progress. Esc or a lost pointer drops it, and nothing saves.
enum Drag {
    /// Draw previews an empty bar until release.
    Place { track: u16, tick: u64 },
    /// Clips moving, or with Shift their copies, as far as the pointer
    /// went from the press.
    Move {
        picks: Vec<Pick>,
        anchor: Pick,
        press: Pos2,
        at: Pos2,
        copy: bool,
    },
    /// Clips trimmed from their left or right edge.
    Resize {
        picks: Vec<Pick>,
        anchor: Pick,
        edge: ClipEdge,
        press: Pos2,
        at: Pos2,
    },
    /// Clips whose internal offset is slipping horizontally.
    Slip {
        picks: Vec<Pick>,
        press: Pos2,
        at: Pos2,
    },
    /// One empty clip per bar crossed.
    Paint { track: u16, start: u64, to: f64 },
    /// The clips the Delete tool or a right drag crossed, and where the
    /// pointer last was.
    Erase { hit: BTreeSet<Pick>, last: Pos2 },
    /// The clips the Mute tool crossed, and the mute state being painted.
    Mute {
        target: bool,
        hit: BTreeSet<Pick>,
        last: Pos2,
    },
    /// A cut line from `from` to `to`; right-drag deletes the shorter side.
    Slice {
        from: Pos2,
        to: Pos2,
        delete_shorter: bool,
    },
    /// A zoom marquee rectangle.
    Zoom { from: Pos2, to: Pos2 },
    /// Live playback audition from the pointer (Playback tool or Alt+right-drag).
    Audition {
        button: PointerButton,
        last_frame: u64,
    },
    /// Middle-click pan across time and tracks.
    Pan { last: Pos2 },
    /// A box of clips to select, from the press to the pointer, in ticks
    /// and points down the tracks.
    Lasso {
        from: [f64; 2],
        to: [f64; 2],
        add: bool,
    },
    /// The ruler moving the song position, or with Ctrl selecting a range,
    /// in frames, and the position before the drag. `live` while the song
    /// plays and follows the marker.
    Ruler {
        range: bool,
        from: u64,
        to: u64,
        before: u64,
        live: bool,
    },
    /// A marker moving along the ruler from its tick, held at a point.
    Marker {
        name: String,
        tick: u64,
        from: u64,
        press: f32,
    },
}

/// What a text field in the Playlist renames.
#[derive(Clone, Debug)]
enum Named {
    Marker(String),
    Clip(String),
}

/// A name being typed where its marker or clip is.
struct Rename {
    what: Named,
    text: String,
    at: Pos2,
    focus: bool,
}

/// What a clip's menu asked for.
enum Menu {
    Edit(String),
    Properties(String),
    Rename(String, Pos2),
    Color(String),
    Duplicate(Pick, bool),
    Unlink(String),
    ToggleMute(Pick),
    ReverseAudio(String),
    Delete(Pick),
}

/// Modal clip properties dialog modeled on FL Studio's `TPLCLIPPROPFORM`.
#[derive(Clone, Debug)]
struct ClipProps {
    id: String,
    take: String,
    gain_db: f64,
    pan_pct: f64,
    pitch_semi: i32,
    pitch_cents: i32,
    reverse: bool,
    orig_reverse: bool,
    mute: bool,
    start_beats: f64,
    dur_beats: f64,
    orig_start_beats: f64,
    orig_dur_beats: f64,
    color: Option<String>,
    track: String,
}

/// Where the Playlist's parts were drawn, and how the grid maps time and
/// tracks to points.
#[derive(Clone, Copy, Debug)]
struct View {
    body: Rect,
    heads: Rect,
    indent: f32,
    ruler: Rect,
    grid: Rect,
    hbar: Rect,
    vbar: Rect,
    /// The tick at the grid's left edge, and points per tick.
    scroll: f64,
    ppt: f64,
    /// How far down the tracks are scrolled, in points.
    top: f32,
    /// Height of one Playlist track row in points.
    track_h: f32,
    /// The ticks between the finest grid lines that show.
    line: u64,
}

impl Default for View {
    fn default() -> Self {
        Self {
            body: Rect::NOTHING,
            heads: Rect::NOTHING,
            indent: 0.,
            ruler: Rect::NOTHING,
            grid: Rect::NOTHING,
            hbar: Rect::NOTHING,
            vbar: Rect::NOTHING,
            scroll: 0.,
            ppt: ZOOM / PPQ as f64,
            top: 0.,
            track_h: TRACK,
            line: STEP,
        }
    }
}

impl View {
    fn x(&self, tick: f64) -> f32 {
        self.grid.left() + ((tick - self.scroll) * self.ppt) as f32
    }
    fn tick(&self, x: f32) -> f64 {
        (self.scroll + f64::from(x - self.grid.left()) / self.ppt).max(0.)
    }
    fn y(&self, track: u16) -> f32 {
        self.grid.top() - self.top + f32::from(track.max(1) - 1) * self.track_h
    }
    /// A one-based grid row. Anything past the last track is the drop area.
    fn track(&self, y: f32) -> u16 {
        let n = ((y - self.grid.top() + self.top) / self.track_h).floor() as i64 + 1;
        n.clamp(1, i64::from(u16::MAX)) as u16
    }
    /// Points down the tracks, which scrolling leaves in place.
    fn down(&self, y: f32) -> f64 {
        f64::from(y - self.grid.top() + self.top)
    }
    fn tracks(&self) -> std::ops::RangeInclusive<u16> {
        self.track(self.grid.top())..=self.track(self.grid.bottom())
    }
    /// A clip's rect: its ticks on its track, a point in from the lines.
    fn clip(&self, track: u16, span: [f64; 2]) -> Rect {
        let y = self.y(track);
        let left = self.x(span[0]);
        Rect::from_min_max(
            pos2(left, y + 1.),
            pos2(self.x(span[1]).max(left + 3.), y + self.track_h - 1.),
        )
    }
}

/// A clip as the Playlist draws it: what it is, its track and its ticks.
#[derive(Clone, Debug)]
struct Item {
    pick: Pick,
    track: u16,
    span: [f64; 2],
}

/// What the Playlist keeps between frames.
pub(crate) struct State {
    tool: Tool,
    snap: Snap,
    /// Points per quarter note, FL Studio's horizontal zoom.
    zoom: f64,
    /// The leftmost tick and the vertical scroll offset.
    scroll: f64,
    top: f32,
    track_h: f32,
    /// Cut can remove the last copy from the song.
    copied_notes: BTreeMap<String, Pattern>,
    /// Select-tool double-click on an empty lane opens the new clip after projection.
    pending_open: Option<String>,
    /// The release frame still shows the old score. Resolve the new
    /// clips' track and focus when their projected rows arrive.
    pending_selection: Option<BTreeSet<Pick>>,
    last_click: Option<Pos2>,
    refusal: Option<(&'static str, std::time::Instant)>,
    /// Whether selecting/editing a grouped clip acts on its whole group (`Shift+Alt+G`).
    groups_enabled: bool,
    /// The clips picked with Ctrl, a box or the Select tool.
    selected: BTreeSet<Pick>,
    drag: Option<Drag>,
    rename: Option<Rename>,
    props: Option<ClipProps>,
    /// Context menu opened by right-clicking a clip in Select tool.
    clip_menu: Option<(Pick, Pos2, bool)>,
    /// Where a right click on the ruler asked for a marker.
    marker_at: Option<u64>,
    rows: Rows,
    header_drag: Option<String>,
    /// The window as last drawn, for drops and rehearsals.
    view: View,
    /// The workspace of the song these belong to.
    song: PathBuf,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tool: Tool::default(),
            snap: Snap::default(),
            zoom: 0.,
            scroll: 0.,
            top: 0.,
            track_h: TRACK,
            copied_notes: BTreeMap::new(),
            pending_open: None,
            pending_selection: None,
            last_click: None,
            refusal: None,
            groups_enabled: true,
            selected: BTreeSet::new(),
            drag: None,
            rename: None,
            props: None,
            clip_menu: None,
            marker_at: None,
            view: View::default(),
            rows: Rows::default(),
            header_drag: None,
            song: PathBuf::new(),
        }
    }
}

/// The default color of a MIDI or audio clip.
fn tint(id: &str) -> Color32 {
    COLORS[id.bytes().map(usize::from).sum::<usize>() % COLORS.len()]
}

/// A MIDI clip's explicit color, falling back to its deterministic tint.
fn pattern_color(d: &Pages, id: &str) -> Color32 {
    d.playlist
        .patterns
        .get(id)
        .and_then(|p| p.color.as_deref())
        .and_then(parse_hex_color)
        .unwrap_or_else(|| tint(id))
}

/// An audio clip's explicit color, falling back to its take's tint.
fn audio_color(a: &philoop::AudioClip) -> Color32 {
    a.color
        .as_deref()
        .and_then(parse_hex_color)
        .unwrap_or_else(|| tint(&a.take))
}

/// A frame's place in ticks, through the tempo map.
fn tick_of(d: &Pages, frame: u64) -> f64 {
    d.clock.display_beat(frame).unwrap_or_default() * PPQ as f64
}

/// A tick's frame, through the tempo map.
fn frame_of(d: &Pages, tick: u64) -> u64 {
    d.clock
        .position(&json!({ "beat": beat(tick) }))
        .unwrap_or(u64::MAX)
}

/// The snap line at or before a tick, as FL Studio puts a clip in the cell
/// you click, or the tick itself without snap.
fn floor(tick: f64, unit: Option<u64>) -> u64 {
    let tick = tick.max(0.);
    match unit {
        // Half a tick of slack, so a point drawn on a line stays on it.
        Some(u) => ((tick + 0.5) / u as f64).floor() as u64 * u,
        None => tick.round() as u64,
    }
}

/// The nearest snap line, or the tick itself without snap.
fn nearest(tick: f64, unit: Option<u64>) -> u64 {
    let tick = tick.max(0.);
    match unit {
        Some(u) => (tick / u as f64).round() as u64 * u,
        None => tick.round() as u64,
    }
}

/// The grid's spacings in ticks, finest first: halvings of a beat down to
/// a step, doublings of the beat within a bar, then bars, doubling.
fn spacings(meter: Meter) -> Vec<u64> {
    let (bar, pulse) = (meter.bar(), meter.pulse());
    let doubled = |n: u64| std::iter::successors(Some(n), |n| n.checked_mul(2));
    doubled(STEP)
        .take_while(|&n| n < pulse && pulse.is_multiple_of(n))
        .chain(doubled(pulse).take_while(|&n| n < bar && bar.is_multiple_of(n)))
        .chain(doubled(bar).take_while(|&n| n <= bar << 24))
        .collect()
}

/// The finest spacing with lines at least `gap` points apart.
fn spacing(meter: Meter, ppt: f64, gap: f64) -> u64 {
    let all = spacings(meter);
    all.iter()
        .copied()
        .find(|&n| n as f64 * ppt >= gap)
        .unwrap_or(*all.last().unwrap_or(&meter.bar()))
}

/// One bar at a time, including both bars touched by the pointer.
fn painted(start: u64, length: u64, to: f64) -> Vec<u64> {
    let length = length.max(1);
    if to >= start as f64 {
        let n = ((to - start as f64) / length as f64).floor() as u64;
        (0..=n.min(4096)).map(|k| start + k * length).collect()
    } else {
        let n = ((start as f64 - to) / length as f64).ceil() as u64;
        (0..=n.min(4096))
            .map_while(|k| start.checked_sub(k * length))
            .collect()
    }
}

/// Which edge of a clip rectangle `at` falls on, if any.
fn clip_edge(r: Rect, at: Pos2, allow_left: bool) -> Option<ClipEdge> {
    if r.width() < 12. {
        return None;
    }
    let edge = EDGE.min(r.width() / 4.);
    if at.x >= r.right() - edge {
        Some(ClipEdge::Right)
    } else if allow_left && at.x <= r.left() + edge {
        Some(ClipEdge::Left)
    } else {
        None
    }
}

/// Where segment `a..=b` crosses `r`: returns the midpoint X of the clipped
/// segment inside `r`, or `None` when the segment misses `r`.
fn segment_rect_x(a: Pos2, b: Pos2, r: Rect) -> Option<f32> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let mut t0 = 0.0_f32;
    let mut t1 = 1.0_f32;
    for (p, q) in [
        (-dx, a.x - r.left()),
        (dx, r.right() - a.x),
        (-dy, a.y - r.top()),
        (dy, r.bottom() - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return None;
                }
                if t > t0 {
                    t0 = t;
                }
            } else {
                if t < t0 {
                    return None;
                }
                if t < t1 {
                    t1 = t;
                }
            }
        }
    }
    let tm = 0.5 * (t0 + t1);
    Some(a.x + dx * tm)
}

/// The grid counts visible rows from one. A move counts the whole tree
/// from zero, including folded members. Both directions use this same map.
#[derive(Default)]
struct Rows {
    indices: Vec<usize>,
    number: BTreeMap<String, u16>,
}

impl Rows {
    fn track<'a>(&self, d: &'a Pages, n: u16) -> Option<&'a philoop::TrackView> {
        d.view
            .tracks
            .get(*self.indices.get(usize::from(n.checked_sub(1)?))?)
    }

    fn instrument_at<'a>(&self, d: &'a Pages, n: u16) -> Option<&'a str> {
        self.track(d, n)
            .filter(|t| t.kind == Kind::Instrument)
            .map(|t| t.id.as_str())
    }

    fn drop_area(&self) -> u16 {
        self.indices.len() as u16 + 1
    }

    fn contains(&self, d: &Pages, pick: &Pick) -> bool {
        match pick {
            Pick::Midi(id) => d
                .playlist
                .placements
                .get(id)
                .is_some_and(|c| self.number.contains_key(&c.track)),
            Pick::Audio(id) => d
                .view
                .audio
                .iter()
                .any(|a| a.id == *id && self.number.contains_key(&a.track)),
        }
    }
}

/// First row past a track and all its descendants, folded or open.
fn block_end(d: &Pages, t: &philoop::TrackView) -> usize {
    t.index
        + 1
        + d.view.tracks[t.index + 1..]
            .iter()
            .take_while(|r| r.depth > t.depth)
            .count()
}

fn track_color(track: &philoop::TrackView) -> Color32 {
    track
        .strip
        .color
        .as_deref()
        .and_then(parse_hex_color)
        .unwrap_or_else(|| tint(&track.id))
}

/// An audio clip's waveform, peaks across its body.
fn wave(p: &Painter, r: Rect, peaks: &[f32], color: Color32) {
    if peaks.is_empty() || !r.is_positive() {
        return;
    }
    let width = (r.width() as usize).clamp(1, 4096);
    for i in 0..width {
        let a = i * peaks.len() / width;
        let b = ((i + 1) * peaks.len() / width).max(a + 1).min(peaks.len());
        let h = peaks[a..b].iter().copied().fold(0., f32::max) * r.height() * 0.48;
        let at = pos2(r.left() + i as f32 * r.width() / width as f32, r.center().y);
        p.rule(at - vec2(0., h), at + vec2(0., h.max(0.5)), color);
    }
}

/// Several operations as one edit, each planned on the score the ones
/// before it leave, so a gesture over many clips undoes at once. None when
/// nothing would change.
fn combine(d: &Pages, ops: &[Value]) -> anyhow::Result<Option<Value>> {
    let mut score = d.score.clone();
    let mut edits = vec![];
    for op in ops {
        let plan = philoop::ArrangementEdit::plan(&score, &d.clock, op)?;
        score = philoop_music::project_edits(&score, &plan.edits)?;
        edits.extend(plan.edits);
    }
    Ok((!edits.is_empty()).then(|| json!({"op":"arrange","edits":edits})))
}

/// The bar, beat and step of a tick, counted from 1 as FL Studio shows them.
fn when(meter: Meter, tick: f64) -> String {
    let tick = tick.max(0.) as u64;
    let bar = tick / meter.bar();
    let beat = tick % meter.bar() / meter.pulse();
    let step = tick % meter.pulse() / STEP;
    format!("{}:{}:{:02}", bar + 1, beat + 1, step + 1)
}

/// Whether an individual clip is muted (independent of track mute).
fn is_clip_muted(d: &Pages, pick: &Pick) -> bool {
    match pick {
        Pick::Midi(id) => d.playlist.placements.get(id).is_some_and(|p| p.mute),
        Pick::Audio(id) => d
            .view
            .audio
            .iter()
            .find(|a| a.id == *id)
            .is_some_and(|a| a.mute),
    }
}

/// The group ID a clip belongs to, if any.
fn group_of<'a>(d: &'a Pages, pick: &Pick) -> Option<&'a str> {
    match pick {
        Pick::Midi(id) => d
            .playlist
            .placements
            .get(id)
            .and_then(|p| p.group.as_deref()),
        Pick::Audio(id) => d
            .view
            .audio
            .iter()
            .find(|a| a.id == *id)
            .and_then(|a| a.group.as_deref()),
    }
}

/// First unused clip group ID.
fn fresh_group_id(d: &Pages) -> String {
    let used: BTreeSet<&str> = d
        .playlist
        .placements
        .values()
        .filter_map(|p| p.group.as_deref())
        .chain(d.view.audio.iter().filter_map(|a| a.group.as_deref()))
        .collect();
    (1..)
        .map(|n| format!("group-{n}"))
        .find(|g| !used.contains(g.as_str()))
        .unwrap()
}

/// Reserve a clip ID in a multi-clip gesture before any of it is saved.
fn fresh_placement_id(d: &Pages, track: &str, taken: &mut BTreeSet<String>) -> String {
    let mut end = track.len().min(80);
    while !track.is_char_boundary(end) {
        end -= 1;
    }
    let base = &track[..end];
    let id = (1..)
        .map(|n| format!("{base}.{n}"))
        .find(|k| {
            !d.playlist.placements.contains_key(k)
                && !d.playlist.patterns.contains_key(k)
                && !taken.contains(k)
        })
        .unwrap();
    taken.insert(id.clone());
    id
}

/// First unused audio clip ID derived from `base`, avoiding `taken`.
fn fresh_audio_id(d: &Pages, base: &str, taken: &mut BTreeSet<String>) -> String {
    let clips = d.score["clips"].as_object();
    let id = (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|k| !clips.is_some_and(|m| m.contains_key(k)) && !taken.contains(k))
        .unwrap();
    taken.insert(id.clone());
    id
}

/// Source frames advanced per song frame for an audio clip (signed), matching
/// `SampleClock` (`speed * source_rate / song_rate`).
fn audio_src_rate(d: &Pages, a: &philoop::AudioClip) -> f64 {
    let song_rate = d.clock.rate().max(1);
    let src_rate = if a.source_rate > 0 {
        a.source_rate
    } else {
        song_rate
    };
    a.speed * (src_rate as f64 / song_rate as f64)
}

/// Known source length in frames for an audio clip, falling back to sibling
/// clips of the same take or the clip's own span.
fn audio_source_frames(d: &Pages, a: &philoop::AudioClip) -> u64 {
    if a.source_frames > 0 {
        return a.source_frames;
    }
    if let Some(other) = d
        .view
        .audio
        .iter()
        .find(|o| o.take == a.take && o.source_frames > 0)
    {
        return other.source_frames;
    }
    let span_src = ((a.end.saturating_sub(a.start)) as f64 * audio_src_rate(d, a).abs().max(1e-6))
        .round() as u64;
    a.offset.saturating_add(span_src).max(1)
}

/// Emits `arrange` edits to mute/unmute an audio clip (omitting no-ops).
fn audio_mute_op(d: &Pages, id: &str, mute: bool) -> Option<Value> {
    let raw = d.score["clips"].get(id)?;
    let is_muted = raw["mute"] == true;
    if is_muted == mute {
        return None;
    }
    let edit = if mute {
        json!({"path":["clips",id,"mute"],"value":true})
    } else if raw.get("mute").is_some() {
        json!({"path":["clips",id,"mute"]})
    } else {
        return None;
    };
    Some(json!({"op":"arrange","edits":[edit]}))
}

/// Emits `arrange` edits to toggle reverse on an audio clip, mirroring its
/// source offset using `source_frames`.
fn audio_reverse_op(d: &Pages, id: &str) -> Option<Value> {
    let a = d.view.audio.iter().find(|a| a.id == id)?;
    let raw = d.score["clips"].get(id)?;
    let is_rev = a.reverse || a.speed < 0.0;
    let want_rev = !is_rev;
    let mag = a.speed.abs().max(1e-6);
    let new_speed = if want_rev { -mag } else { mag };
    let src_len = audio_source_frames(d, a);
    let span_src = ((a.end.saturating_sub(a.start)) as f64 * audio_src_rate(d, a).abs().max(1e-6))
        .round() as u64;
    let new_offset = if want_rev {
        a.offset
            .saturating_add(span_src.saturating_sub(1))
            .min(src_len.saturating_sub(1))
    } else {
        a.offset.saturating_sub(span_src.saturating_sub(1))
    };
    let mut edits = vec![];
    if (new_speed - 1.0).abs() < 1e-9 {
        if raw.get("speed").is_some() {
            edits.push(json!({"path":["clips",id,"speed"]}));
        }
    } else {
        edits.push(json!({"path":["clips",id,"speed"],"value":new_speed}));
    }
    if want_rev {
        edits.push(json!({"path":["clips",id,"reverse"],"value":true}));
    } else if raw.get("reverse").is_some() {
        edits.push(json!({"path":["clips",id,"reverse"]}));
    }
    if new_offset != a.offset {
        if new_offset == 0 {
            if raw.get("offset").is_some() {
                edits.push(json!({"path":["clips",id,"offset"]}));
            }
        } else {
            edits.push(json!({"path":["clips",id,"offset"],"value":new_offset}));
        }
    }
    (!edits.is_empty()).then(|| json!({"op":"arrange","edits":edits}))
}

/// Emits `arrange` edits to pitch an audio clip by `semitones` (`+1` or `-1`).
fn audio_pitch_op(d: &Pages, id: &str, semitones: i32) -> Option<Value> {
    let a = d.view.audio.iter().find(|a| a.id == id)?;
    let raw = d.score["clips"].get(id)?;
    let sign = if a.speed < 0.0 { -1.0 } else { 1.0 };
    let factor = if semitones >= 0 {
        SEMITONE.powi(semitones)
    } else {
        1.0 / SEMITONE.powi(-semitones)
    };
    let mut mag = (a.speed.abs().max(1e-6) * factor).clamp(0.125, 8.0);
    if (mag - 1.0).abs() < 1e-9 {
        mag = 1.0;
    }
    let new_speed = sign * mag;
    if (new_speed - a.speed).abs() < 1e-12 {
        return None;
    }
    let edit = if (new_speed - 1.0).abs() < 1e-9 {
        if raw.get("speed").is_some() {
            json!({"path":["clips",id,"speed"]})
        } else {
            return None;
        }
    } else {
        json!({"path":["clips",id,"speed"],"value":new_speed})
    };
    Some(json!({"op":"arrange","edits":[edit]}))
}

/// Clamps `fade_in` and `fade_out` edits if an audio clip shrinks below them.
fn clamp_audio_fades(raw: &Value, id: &str, len: u64, edits: &mut Vec<Value>) {
    let fi = raw["fade_in"].as_u64().unwrap_or(0);
    let fo = raw["fade_out"].as_u64().unwrap_or(0);
    if fi.saturating_add(fo) <= len {
        return;
    }
    let new_fi = fi.min(len);
    let new_fi = if new_fi == 1 { 0 } else { new_fi };
    let new_fo = fo.min(len.saturating_sub(new_fi));
    let new_fo = if new_fo == 1 { 0 } else { new_fo };
    if new_fi != fi {
        if new_fi == 0 {
            edits.push(json!({"path":["clips",id,"fade_in"]}));
        } else {
            edits.push(json!({"path":["clips",id,"fade_in"],"value":new_fi}));
        }
    }
    if new_fo != fo {
        if new_fo == 0 {
            edits.push(json!({"path":["clips",id,"fade_out"]}));
        } else {
            edits.push(json!({"path":["clips",id,"fade_out"],"value":new_fo}));
        }
    }
}

impl Studio {
    /// Draws the Playlist pane: its title with the snap menu and the
    /// tools, the ruler and the tracks with their clips.
    pub(super) fn playlist(&mut self, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages) {
        self.playlist_song(s, d);
        if let Some(picks) = self.fl.playlist.pending_selection.take() {
            self.playlist_select(d, picks);
        }
        if let Some(id) = self.fl.playlist.pending_open.take() {
            self.open_clip(&id);
        }
        self.playlist_bar(ui, bar, d);
        let v = self.playlist_layout(ui.max_rect(), s, d);
        self.fl.playlist.view = v;
        if !v.grid.is_positive() {
            self.playlist_cancel();
            return;
        }
        // Esc, a score reload or a pointer the window lost drops a drag where
        // it began, and one the window never saw end goes too.
        let ended = self.suppressed
            || self.reloading
            || self.pages.needs_refresh
            || ui.input(|i| {
                i.key_pressed(Key::Escape)
                    || !i.focused
                    || i.events
                        .iter()
                        .any(|e| matches!(e, eframe::egui::Event::PointerGone))
                    || (!i.pointer.any_down() && !i.pointer.any_released())
            });
        if ended {
            self.playlist_cancel();
        }
        let items = self.playlist_items(d);
        self.playlist_grid(ui, s, d, &v, &items);
        self.playlist_heads(ui, d, &v);
        self.playlist_ruler(ui, s, d, &v);

        self.playlist_scrollbars(ui, s, d, &v);
        self.playlist_wheel(ui, s, d, &v);
        self.playlist_keys(ui, bar, s, d, &v);
        self.playlist_clip_context_menu(ui, d);
        self.playlist_clip_props(ui, d);
        self.playlist_rename(ui, d);
        if let Some((hint, when)) = self.fl.playlist.refusal {
            if when.elapsed().as_secs_f32() < 2. {
                self.hint(hint);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(2));
            } else {
                self.fl.playlist.refusal = None;
            }
        }
    }

    /// A song that opened in place of another starts the Playlist afresh,
    /// keeping the tool, snap, zoom and group setting. Picked clips the song
    /// lost go.
    fn playlist_song(&mut self, s: &Song, d: &Pages) {
        if self.fl.playlist.song != s.workspace {
            if !self.fl.playlist.song.as_os_str().is_empty() {
                self.fl.clipboard.clips.clear();
                self.fl.clipboard.audio_clips.clear();
            }
            let st = &mut self.fl.playlist;
            *st = State {
                tool: st.tool,
                snap: st.snap,
                zoom: st.zoom,
                track_h: st.track_h,

                groups_enabled: st.groups_enabled,
                song: s.workspace.clone(),
                ..Default::default()
            };
        }
        let mut folded: Option<&philoop::TrackView> = None;
        let mut follow = None;
        let rows = &mut self.fl.playlist.rows;
        rows.indices.clear();
        rows.number.clear();
        for t in &d.view.tracks {
            if let Some(bus) = folded.filter(|bus| t.depth > bus.depth) {
                self.fl.tracks.remove(&t.id);
                if self.fl.track == t.id {
                    follow = Some(&bus.id);
                }
                continue;
            }
            folded = t.folded.then_some(t);
            rows.indices.push(t.index);
            rows.number.insert(t.id.clone(), rows.indices.len() as u16);
        }
        if let Some(bus) = follow {
            self.fl.track.clone_from(bus);
            self.fl.tracks.insert(bus.clone());
            if matches!(self.fl.focus, Focus::Track(_)) {
                self.focus(Focus::Track(bus.clone()));
            }
        }
        let st = &mut self.fl.playlist;
        let exists = |pick: &Pick| st.rows.contains(d, pick);
        st.selected.retain(|pick| {
            if exists(pick) {
                return true;
            }
            // Don't leave a request aimed at a picked clip that's now hidden.
            if matches!((&self.fl.focus, pick),
                (Focus::Clip(a), Pick::Midi(b)) | (Focus::Audio(a), Pick::Audio(b)) if a == b)
            {
                self.fl.focus = Focus::Track(self.fl.track.clone());
            }
            false
        });
        if st
            .clip_menu
            .as_ref()
            .is_some_and(|(pick, ..)| !exists(pick))
        {
            st.clip_menu = None;
        }
        if st.rename.as_ref().is_some_and(|r| match &r.what {
            Named::Clip(id) => !d.playlist.placements.contains_key(id),
            Named::Marker(name) => !d.playlist.markers.contains_key(name),
        }) {
            st.rename = None;
        }
        if let Some(props) = &mut st.props {
            if let Some(a) = d.view.audio.iter().find(|a| a.id == props.id) {
                if !d
                    .view
                    .tracks
                    .iter()
                    .any(|t| t.id == props.track && t.kind == Kind::Audio)
                {
                    props.track = a.track.clone();
                }
            } else {
                st.props = None;
            }
        }
    }

    /// Drops a drag where it began. A drag on the ruler gives the song
    /// position back; an audition drag stops playback.
    fn playlist_cancel(&mut self) {
        self.fl.playlist.header_drag = None;
        match self.fl.playlist.drag.take() {
            Some(Drag::Ruler {
                range: false,
                before,
                ..
            }) => {
                if !self.playing {
                    self.position = before;
                }
            }
            Some(Drag::Audition { .. }) if self.playing => {
                self.stop();
            }
            _ => {}
        }
    }

    /// Expands a set of picks to include every member of any clip group they
    /// belong to when **Enable groups** (`Shift+Alt+G`) is active.
    fn expand_groups(&self, d: &Pages, picks: impl IntoIterator<Item = Pick>) -> BTreeSet<Pick> {
        let mut set: BTreeSet<Pick> = picks.into_iter().collect();
        if !self.fl.playlist.groups_enabled {
            return set;
        }
        let groups: BTreeSet<&str> = set.iter().filter_map(|p| group_of(d, p)).collect();
        if groups.is_empty() {
            return set;
        }
        for c in &d.view.clips {
            if c.group.as_deref().is_some_and(|g| groups.contains(g)) {
                set.insert(Pick::Midi(c.id.clone()));
            }
        }
        for a in &d.view.audio {
            if a.group.as_deref().is_some_and(|g| groups.contains(g)) {
                set.insert(Pick::Audio(a.id.clone()));
            }
        }
        set
    }

    /// The clips acted upon when dragging/slipping/resizing `anchor`.
    fn drag_picks(&self, d: &Pages, anchor: &Pick) -> Vec<Pick> {
        if self.fl.playlist.selected.contains(anchor) {
            self.expand_groups(d, self.fl.playlist.selected.iter().cloned())
                .into_iter()
                .collect()
        } else {
            self.expand_groups(d, [anchor.clone()])
                .into_iter()
                .collect()
        }
    }

    /// The tools, snap settings and pane menu.
    fn playlist_bar(&mut self, ui: &Ui, bar: &mut TitleBar, d: &Pages) {
        bar.title("Playlist - Arrangement");
        let snap = self.fl.playlist.snap;
        let magnet = bar.tool(ph::MAGNET, &format!("Snap   {}", snap.name()), false);
        self.pages.probe("playlist-snap", magnet.rect.center());
        if magnet.hovered() {
            self.hint(format!("Snap   {}   Alt bypasses it", snap.name()));
        }
        let popup = ui.id().with("playlist-snap-menu");
        if magnet.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let mut chosen = None;
        popup_below_widget(ui, popup, &magnet, PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(110.);
            let sp = ui.spacing_mut();
            sp.interact_size.y = 22.;
            sp.item_spacing.y = 0.;
            for choice in Snap::ALL {
                let item = ui.selectable_label(choice == snap, choice.name());
                self.pages.probe(
                    &format!("playlist-snap-{}", choice.key()),
                    item.rect.center(),
                );
                if item.clicked() {
                    chosen = Some(choice);
                }
            }
        });
        let tool = self.fl.playlist.tool;
        for t in Tool::ALL {
            let tip = format!("{}   {}", t.name(), t.letter());
            let response = bar.tool(t.glyph(), &tip, t == tool);
            self.pages.probe(
                &format!("playlist-{}", t.name().to_lowercase()),
                response.rect.center(),
            );
            if response.hovered() {
                self.hint(tip);
            }
            if response.clicked() {
                self.fl.playlist.tool = t;
            }
        }
        let mut picked = None;
        let mut marker = false;
        let mut toggle_groups = false;
        let mut toggle_left_resize = false;
        let mut edit_cmd: Option<&'static str> = None;
        let groups_on = self.fl.playlist.groups_enabled;
        let left_resize = self.fl.allow_left_resize;
        let has_sel = !self.fl.playlist.selected.is_empty();
        let has_range = self.range.is_some();
        bar.menu(|ui| {
            for t in Tool::ALL {
                let item = ui.add(
                    Button::new(t.name())
                        .selected(t == tool)
                        .shortcut_text(t.letter()),
                );
                if item.clicked() {
                    picked = Some(t);
                    ui.close_menu();
                }
            }
            ui.separator();
            ui.menu_button("Snap", |ui| {
                for choice in Snap::ALL {
                    if ui.selectable_label(choice == snap, choice.name()).clicked() {
                        chosen = Some(choice);
                        ui.close_menu();
                    }
                }
            });
            let mut g = groups_on;
            let gb = ui.checkbox(&mut g, "Enable groups (Shift+Alt+G)");
            self.pages.probe("playlist-enable-groups", gb.rect.center());
            if gb.clicked() {
                toggle_groups = true;
                ui.close_menu();
            }
            let mut lr = left_resize;
            if ui
                .checkbox(&mut lr, "Allow resizing from left (Ctrl+Alt+Home)")
                .clicked()
            {
                toggle_left_resize = true;
                ui.close_menu();
            }
            ui.separator();
            ui.menu_button("Edit", |ui| {
                for (key, label, sc, enabled) in [
                    ("duplicate", "Duplicate", "Ctrl+D", has_sel),
                    ("linked", "Duplicate linked", "Ctrl+Alt+D", has_sel),
                    ("copy", "Copy", "Ctrl+C", has_sel),
                    ("cut", "Cut", "Ctrl+X", has_sel),
                    ("paste", "Paste", "Ctrl+V", true),
                    ("group", "Group", "Shift+G", has_sel),
                    ("ungroup", "Ungroup", "Alt+G", has_sel),
                    ("merge", "Merge clips", "Ctrl+J", has_sel),
                    ("unlink", "Unlink", "Ctrl+Shift+V", has_sel),
                    ("mute", "Mute", "Alt+M", has_sel),
                    ("unmute", "Unmute", "Shift+Alt+M", has_sel),
                    ("insert_space", "Insert space", "Ctrl+Ins", has_range),
                    (
                        "slice_insert_space",
                        "Slice and insert space",
                        "Ctrl+Alt+Ins",
                        has_range,
                    ),
                    ("delete_space", "Delete space", "Ctrl+Del", has_range),
                ] {
                    if ui
                        .add_enabled(enabled, Button::new(label).shortcut_text(sc))
                        .clicked()
                    {
                        edit_cmd = Some(key);
                        ui.close_menu();
                    }
                }
            });
            ui.separator();
            let add = ui.add(Button::new("Add marker").shortcut_text("Alt+T"));
            self.pages.probe("playlist-add-marker", add.rect.center());
            if add.clicked() {
                marker = true;
                ui.close_menu();
            }
        });
        if let Some(choice) = chosen {
            self.fl.playlist.snap = choice;
        }
        if let Some(t) = picked {
            self.fl.playlist.tool = t;
        }
        if toggle_groups {
            self.fl.playlist.groups_enabled = !self.fl.playlist.groups_enabled;
            self.status = if self.fl.playlist.groups_enabled {
                "Clip groups enabled".into()
            } else {
                "Clip groups disabled".into()
            };
        }
        if toggle_left_resize {
            self.fl.allow_left_resize = !self.fl.allow_left_resize;
        }
        if let Some(cmd) = edit_cmd {
            match cmd {
                "duplicate" => self.playlist_duplicate(d, false),
                "linked" => self.playlist_duplicate(d, true),
                "copy" => self.playlist_copy(d),
                "cut" => self.playlist_cut(d),
                "paste" => self.playlist_paste(d),
                "group" => self.playlist_group(d, true),
                "ungroup" => self.playlist_group(d, false),
                "merge" => self.playlist_merge(d),
                "unlink" => self.playlist_unlink(d),
                "mute" => self.playlist_mute_selected(d, true),
                "unmute" => self.playlist_mute_selected(d, false),
                "insert_space" => {
                    if let Some([a, b]) = self.range {
                        self.playlist_insert_space(d, a, b, false);
                    }
                }
                "slice_insert_space" => {
                    if let Some([a, b]) = self.range {
                        self.playlist_insert_space(d, a, b, true);
                    }
                }
                "delete_space" => {
                    if let Some([a, b]) = self.range {
                        self.playlist_delete_space(d, a, b);
                    }
                }
                _ => {}
            }
        }
        if marker {
            let tick = self.range.map_or_else(
                || self.position_tick(d),
                |[a, _]| tick_of(d, a).round() as u64,
            );
            self.playlist_marker(d, tick);
        }
    }

    /// The Playlist's parts in the window's body, with the scroll held to
    /// the song and the last drop area.
    fn playlist_layout(&mut self, body: Rect, s: &Song, d: &Pages) -> View {
        let st = &mut self.fl.playlist;
        if st.zoom <= 0. {
            st.zoom = ZOOM;
        }
        if st.track_h <= 0. {
            st.track_h = TRACK;
        }
        st.track_h = st.track_h.clamp(TRACK_MIN, TRACK_MAX);
        let ppt = st.zoom / PPQ as f64;
        let left = body.left();
        // Keep the name and controls usable and the timeline still when folding.
        let levels = d.view.tracks.iter().map(|t| t.depth).max().unwrap_or(0) as f32;
        let indent = if levels > 0. {
            FOLD.min(body.width() * 0.25 / levels)
        } else {
            0.
        };
        let width = HEADS
            + if levels > 0. {
                FOLD + levels * indent
            } else {
                0.
            };
        let right = (body.right() - BAR).max(left + width);
        let heads = Rect::from_min_max(
            pos2(left, (body.top() + RULER).min(body.bottom())),
            pos2(left + width, body.bottom()),
        );
        let hbar = Rect::from_min_max(
            pos2(heads.right(), body.top()),
            pos2(right, body.top() + BAR),
        );
        let ruler = Rect::from_min_max(
            pos2(heads.right(), body.top() + BAR),
            pos2(right, (body.top() + RULER).min(body.bottom())),
        );
        let grid = Rect::from_min_max(
            pos2(heads.right(), ruler.bottom()),
            pos2(right, body.bottom()),
        );
        let vbar = Rect::from_min_max(pos2(right, grid.top()), body.max);
        let horizon = tick_of(d, s.horizon);
        let shown = f64::from(grid.width().max(0.)) / ppt;
        st.scroll = st.scroll.clamp(0., (horizon - shown).max(0.));
        let tracks = f32::from(st.rows.drop_area()) * st.track_h;
        st.top = st.top.clamp(0., (tracks - grid.height()).max(0.));
        View {
            body,
            heads,
            indent,
            ruler,
            grid,
            hbar,
            vbar,
            scroll: st.scroll,
            ppt,
            top: st.top,
            track_h: st.track_h,
            line: spacing(s.meter, ppt, GAP),
        }
    }

    /// The clips in the order they draw: later ones over earlier ones, and
    /// picked ones over the rest, as FL Studio brings the clip in focus to
    /// the top.
    fn playlist_items(&self, d: &Pages) -> Vec<Item> {
        let rows = &self.fl.playlist.rows.number;
        let mut items: Vec<Item> = d
            .view
            .clips
            .iter()
            .filter_map(|c| {
                Some(Item {
                    pick: Pick::Midi(c.id.clone()),
                    track: *rows.get(&c.track)?,
                    span: [c.tick as f64, (c.tick + c.length) as f64],
                })
            })
            .collect();
        items.extend(d.view.audio.iter().filter_map(|a| {
            Some(Item {
                pick: Pick::Audio(a.id.clone()),
                track: *rows.get(&a.track)?,
                span: [tick_of(d, a.start), tick_of(d, a.end)],
            })
        }));
        let picked = |i: &Item| self.fl.playlist.selected.contains(&i.pick);
        items.sort_by(|a, b| {
            picked(a)
                .cmp(&picked(b))
                .then(a.span[0].total_cmp(&b.span[0]))
                .then_with(|| a.pick.cmp(&b.pick))
        });
        items
    }

    /// The snap unit, or none while Alt is held.
    fn playlist_unit(&self, s: &Song, v: &View, alt: bool) -> Option<u64> {
        if alt {
            None
        } else {
            self.fl
                .playlist
                .snap
                .unit(s.meter, v.line, self.fl.global_snap)
        }
    }

    /// The song position in ticks, as a marker or a clip there would take.
    fn position_tick(&self, d: &Pages) -> u64 {
        tick_of(d, self.position).round().max(0.) as u64
    }

    /// Zooms the horizontal view to fit the active range (when `selection` and
    /// a range exists) or the full song.
    fn playlist_zoom_fit(&mut self, s: &Song, d: &Pages, v: &View, selection: bool) {
        if v.grid.width() <= 0. {
            return;
        }
        let (t0, t1) = if selection {
            match self.range {
                Some([a, b]) if a < b => (tick_of(d, a), tick_of(d, b)),
                _ => (0., tick_of(d, s.frames)),
            }
        } else {
            (0., tick_of(d, s.frames))
        };
        let span = (t1 - t0).max(s.meter.bar() as f64);
        let ppt = f64::from(v.grid.width()) / span;
        self.fl.playlist.zoom = (ppt * PPQ as f64).clamp(ZOOM_MIN, ZOOM_MAX);
        self.fl.playlist.scroll = t0.max(0.);
        self.fl.playlist.track_h = TRACK;
        self.fl.playlist.top = 0.;
    }

    /// Zooms horizontally around the center of the visible grid.
    fn playlist_zoom_center(&mut self, v: &View, factor: f64) {
        if v.grid.width() <= 0. {
            return;
        }
        let center_x = v.grid.center().x;
        let tick = v.tick(center_x);
        let st = &mut self.fl.playlist;
        st.zoom = (st.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let ppt = st.zoom / PPQ as f64;
        st.scroll = (tick - f64::from(center_x - v.grid.left()) / ppt).max(0.);
    }

    /// The tracks with their clips: FL Studio's tools, the playhead and
    /// whatever a drag is doing.
    fn playlist_grid(&mut self, ui: &mut Ui, s: &Song, d: &Pages, v: &View, items: &[Item]) {
        let response = ui.interact(
            v.grid,
            ui.id().with("playlist-grid"),
            Sense::click_and_drag(),
        );
        self.pages.probe("playlist-grid", v.grid.center());
        let p = ui.painter().with_clip_rect(v.grid);
        p.block(v.grid, 0, GRID);
        let tracks = v.tracks();
        for n in tracks.clone() {
            let y = v.y(n);
            let Some(track) = self.fl.playlist.rows.track(d, n) else {
                break;
            };
            if track.strip.mute || !track.heard || track.kind == Kind::Bus {
                p.block(
                    Rect::from_min_max(pos2(v.grid.left(), y), pos2(v.grid.right(), y + v.track_h)),
                    0,
                    Color32::from_black_alpha(40),
                );
            }
            p.rule(
                pos2(v.grid.left(), y + v.track_h - 0.5),
                pos2(v.grid.right(), y + v.track_h - 0.5),
                ROW_LINE,
            );
        }
        self.playlist_lines(&p, s, v, v.grid.top(), v.grid.bottom());
        for m in &d.view.markers {
            let x = v.x(m.tick as f64);
            p.rule(
                pos2(x, v.grid.top()),
                pos2(x, v.grid.bottom()),
                MARKER.gamma_multiply(0.25),
            );
        }
        let range = match &self.fl.playlist.drag {
            Some(Drag::Ruler {
                range: true,
                from,
                to,
                ..
            }) if from != to => Some([*from.min(to), *from.max(to)]),
            _ => self.range,
        };
        if let Some([a, b]) = range {
            let (a, b) = (v.x(tick_of(d, a)), v.x(tick_of(d, b)));
            p.block(
                Rect::from_min_max(pos2(a, v.grid.top()), pos2(b, v.grid.bottom())),
                0,
                Color32::from_white_alpha(12),
            );
        }
        // Keep the drop position visible below the last track too.
        let bottom = v.y(self.fl.playlist.rows.drop_area());
        if bottom < v.grid.bottom() {
            p.block(
                Rect::from_min_max(pos2(v.grid.left(), bottom), v.grid.max),
                0,
                rgb(0x191c21),
            );
        }
        // The clips, with what a drag does to them.
        let mut erased = BTreeSet::new();
        let mut moving = BTreeSet::new();
        let mut mute_preview: Option<(bool, BTreeSet<Pick>)> = None;
        match &self.fl.playlist.drag {
            Some(Drag::Erase { hit, .. }) => erased = hit.clone(),
            Some(Drag::Move {
                picks, copy: false, ..
            })
            | Some(Drag::Resize { picks, .. }) => moving = picks.iter().cloned().collect(),
            Some(Drag::Mute { target, hit, .. }) => mute_preview = Some((*target, hit.clone())),
            _ => {}
        }
        let mut menus = vec![];
        for item in items {
            if !tracks.contains(&item.track) {
                continue;
            }
            let r = v.clip(item.track, item.span);
            if r.right() < v.grid.left() || r.left() > v.grid.right() {
                continue;
            }
            let clip_muted = match &mute_preview {
                Some((target, hit)) if hit.contains(&item.pick) => *target,
                _ => is_clip_muted(d, &item.pick),
            };
            let mut alpha = if erased.contains(&item.pick) {
                0.15
            } else if moving.contains(&item.pick) {
                0.4
            } else {
                1.
            };
            if self
                .fl
                .playlist
                .rows
                .track(d, item.track)
                .is_some_and(|t| t.strip.mute || !t.heard)
                || clip_muted
            {
                alpha *= 0.4;
            }
            if let Some(menu) = self.playlist_clip(ui, &p, s, d, v, item, r, alpha, clip_muted) {
                menus.push(menu);
            }
        }
        self.playlist_gestures(ui, &response, s, d, v, items);
        self.playlist_ghosts(ui, &p, s, d, v, items);
        // Visual drop target while OS audio files hover over the Playlist grid.
        if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
            let hover_at = crate::drop_point(ui.ctx()).or_else(|| ui.ctx().pointer_latest_pos());
            if let Some(at) = hover_at.filter(|q| v.grid.contains(*q)) {
                let alt = ui.ctx().input(|i| i.modifiers.alt);
                let unit = self.playlist_unit(s, v, alt);
                let track = v.track(at.y).min(self.fl.playlist.rows.drop_area());
                let tick = floor(v.tick(at.x), unit);
                let x = v.x(tick as f64);
                let top = v.y(track);
                let bot = v.y(track + 1);
                let band = Rect::from_min_max(pos2(x, top), pos2(v.grid.right(), bot));
                p.rect_filled(band, 0., Color32::from_rgba_unmultiplied(120, 210, 120, 28));
                p.line_segment(
                    [pos2(x, top), pos2(x, bot)],
                    Stroke::new(2.0_f32, rgb(0x8be27d)),
                );
            }
        }
        for menu in menus {
            self.apply_clip_menu(d, menu);
        }
        // Song position on the Playlist ruler.
        let x = v.x(tick_of(d, self.position));
        p.rule(pos2(x, v.grid.top()), pos2(x, v.grid.bottom()), ACCENT);
    }

    fn apply_clip_menu(&mut self, d: &Pages, menu: Menu) {
        match menu {
            Menu::Edit(id) => self.open_clip(&id),
            Menu::Properties(id) => self.open_audio_props(d, &id),
            Menu::Rename(id, at) => {
                self.fl.playlist.rename = Some(Rename {
                    text: clip_name(d, &id),
                    what: Named::Clip(id),
                    at,
                    focus: true,
                })
            }
            Menu::Color(id) => {
                if let Some(c) = d.view.clips.iter().find(|c| c.id == id) {
                    self.open_rename_color(RenameTarget::Clip(id), c.name.clone(), c.color.clone());
                }
            }
            Menu::Duplicate(pick, linked) => {
                self.playlist_select(d, [pick].into());
                self.playlist_duplicate(d, linked);
            }
            Menu::Unlink(id) => {
                self.playlist_send(d, vec![json!({"op":"unlink_clip","clip":id})]);
            }
            Menu::ToggleMute(pick) => {
                let target = !is_clip_muted(d, &pick);
                let picks = self.expand_groups(d, [pick]);
                self.playlist_mute_picks(d, picks, target);
            }
            Menu::ReverseAudio(id) => {
                if let Some(op) = audio_reverse_op(d, &id) {
                    self.playlist_send(d, vec![op]);
                }
            }
            Menu::Delete(pick) => {
                let picks = self.expand_groups(d, [pick]);
                self.playlist_delete(d, picks);
            }
        }
    }

    /// The grid lines in a band: bars, beats and steps, as many as fit.
    fn playlist_lines(&self, p: &Painter, s: &Song, v: &View, top: f32, bottom: f32) {
        let (bar, pulse) = (s.meter.bar(), s.meter.pulse());
        let first = (v.tick(v.grid.left()) / v.line as f64).floor() as u64;
        let last = (v.tick(v.grid.right()) / v.line as f64).ceil() as u64 + 1;
        for i in first..=last {
            let tick = i * v.line;
            let x = v.x(tick as f64);
            let color = if tick.is_multiple_of(bar) {
                BAR_LINE
            } else if tick.is_multiple_of(pulse) {
                BEAT_LINE
            } else {
                STEP_LINE
            };
            p.rule(pos2(x, top), pos2(x, bottom), color);
        }
    }

    /// Draws a clip with its name in its color over a miniature of
    /// its notes, or its sample's name over the waveform, see-through as
    /// FL Studio draws overlapping clips. The menu icon at the top left
    /// opens the clip's menu.
    #[allow(clippy::too_many_arguments)]
    fn playlist_clip(
        &mut self,
        ui: &mut Ui,
        p: &Painter,
        s: &Song,
        d: &Pages,
        v: &View,
        item: &Item,
        r: Rect,
        alpha: f32,
        clip_muted: bool,
    ) -> Option<Menu> {
        let picked = self.fl.playlist.selected.contains(&item.pick);
        let group = group_of(d, &item.pick);
        let (key, name, color) = match &item.pick {
            Pick::Midi(id) => {
                let place = d.playlist.placements.get(id)?;
                (
                    id.clone(),
                    clip_name(d, id),
                    pattern_color(d, &place.pattern),
                )
            }
            Pick::Audio(id) => {
                let a = d.view.audio.iter().find(|a| a.id == *id)?;
                (id.clone(), a.take.clone(), audio_color(a))
            }
        };
        let fade = |c: Color32, amount: f32| c.gamma_multiply(amount * alpha);
        p.rect_filled(r, 2, fade(color, 0.2));
        let head = Rect::from_min_max(r.min, pos2(r.right(), (r.top() + HEAD).min(r.bottom())));
        p.rect_filled(
            head,
            CornerRadius {
                nw: 2,
                ne: 2,
                sw: 0,
                se: 0,
            },
            fade(color, 0.9),
        );
        let mut badge_right = r.right() - 2.;
        if clip_muted && r.width() > 26. {
            p.with_clip_rect(head).label(
                pos2(badge_right - 5., head.center().y),
                Align2::CENTER_CENTER,
                ph::SPEAKER_SLASH,
                9.,
                fade(DARK, 1.),
            );
            badge_right -= 11.;
        }
        if let Pick::Midi(id) = &item.pick {
            if r.width() > 21. && d.view.clips.iter().any(|c| c.id == *id && c.linked) {
                let at = pos2(badge_right - 5., head.center().y);
                p.with_clip_rect(head).label(
                    at,
                    Align2::CENTER_CENTER,
                    ph::LINK,
                    10.,
                    fade(DARK, 1.),
                );
                self.pages.probe(&format!("clip-linked-{id}"), at);
                badge_right -= 11.;
            }
        }
        if group.is_some() && badge_right - r.left() > 35. {
            let link_alpha = if self.fl.playlist.groups_enabled {
                1.
            } else {
                0.45
            };
            p.with_clip_rect(head).label(
                pos2(badge_right - 5., head.center().y),
                Align2::CENTER_CENTER,
                ph::SQUARES_FOUR,
                9.,
                fade(DARK, link_alpha),
            );
            badge_right -= 11.;
        }
        let ink = p.with_clip_rect(Rect::from_min_max(
            pos2(r.left() + 1., head.top()),
            pos2(badge_right.max(r.left() + 14.), head.bottom()),
        ));
        ink.text(
            pos2(r.left() + 3., head.center().y),
            Align2::LEFT_CENTER,
            ph::LIST,
            FontId::proportional(9.),
            fade(DARK, 1.),
        );
        ink.text(
            pos2(r.left() + 14., head.center().y),
            Align2::LEFT_CENTER,
            &name,
            FontId::proportional(11.),
            fade(DARK, 1.),
        );
        let body = Rect::from_min_max(pos2(r.left(), head.bottom()), r.max).shrink2(vec2(1., 2.));
        let notes = p.with_clip_rect(r);
        let slip_delta = self.live_slip_delta(s, v, &item.pick, ui.input(|i| i.modifiers.alt));
        match &item.pick {
            Pick::Midi(id) => {
                let place = &d.playlist.placements[id];
                let clip_len = d
                    .view
                    .clips
                    .iter()
                    .find(|c| c.id == *id)
                    .map_or(s.meter.bar(), |c| c.length);
                let eff_offset = if slip_delta >= 0 {
                    place.offset.saturating_add(slip_delta as u64)
                } else {
                    place.offset.saturating_sub(slip_delta.unsigned_abs())
                };
                let win_end = eff_offset.saturating_add(clip_len);
                if let Some(pattern) = d.playlist.patterns.get(&place.pattern) {
                    let mut rows: Vec<u8> = pattern.events.values().map(|n| n.pitch).collect();
                    rows.sort_unstable_by(|a, b| b.cmp(a));
                    rows.dedup();
                    let h = body.height() / rows.len().max(1) as f32;
                    let thick = (h - 1.).clamp(1., 4.);
                    for (event, n) in &pattern.events {
                        if n.mute {
                            continue;
                        }
                        let note_end = n.tick.saturating_add(n.duration);
                        if n.tick >= win_end || note_end <= eff_offset {
                            continue;
                        }
                        let row = rows.iter().position(|&k| k == n.pitch).unwrap_or(0);
                        let rel_start = n.tick.saturating_sub(eff_offset);
                        let rel_end = note_end.min(win_end).saturating_sub(eff_offset);
                        let start = (place.tick + rel_start) as f64;
                        let end = ((place.tick + rel_end) as f64).min(item.span[1]);
                        let a = v.x(start);
                        let y = body.top() + h * row as f32 + (h - thick) / 2.;
                        let note = Rect::from_min_size(
                            pos2(a, y),
                            vec2((v.x(end) - a - 1.).max(1.5), thick),
                        );
                        self.mini_probe(id, event, note.left_center());
                        notes.rect_filled(note, 0, fade(color, 1.));
                    }
                }
            }
            Pick::Audio(id) => {
                if let Some(clip) = s.tracks.iter().flat_map(|t| &t.clips).find(|c| c.id == *id) {
                    wave(&notes, body, &clip.wave, fade(color, 0.9));
                }
            }
        }
        let shown = r.intersect(v.grid);
        let probe = match &item.pick {
            Pick::Midi(id) => format!("clip-{id}"),
            Pick::Audio(id) => format!("audio-{id}"),
        };
        self.pages.probe(&probe, shown.center());
        if picked {
            p.rect_stroke(r, 2, Stroke::new(1.5_f32, WHITE), StrokeKind::Inside);
        } else if group.is_some() {
            p.rect_stroke(
                r,
                2,
                Stroke::new(1.2_f32, fade(blend(color, WHITE, 0.35), 0.9)),
                StrokeKind::Inside,
            );
        } else {
            p.outline(r, 2, fade(color, 0.6));
        }
        // The clip's menu, from its icon, as in FL Studio.
        let icon = Rect::from_min_size(r.min, vec2(13., HEAD)).intersect(v.grid);
        if icon.width() < 6. || icon.height() < 6. {
            return None;
        }
        let opener = ui.interact(
            icon,
            ui.id().with(("playlist-clip-menu", &key)),
            Sense::click(),
        );
        self.pages.probe(&format!("clip-menu-{key}"), icon.center());
        if opener.hovered() {
            self.hint(format!("{name}   clip menu"));
        }
        let popup = ui.id().with(("playlist-clip-popup", &key));
        if opener.clicked() || opener.secondary_clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let mut chosen = None;
        popup_below_widget(ui, popup, &opener, PopupCloseBehavior::CloseOnClick, |ui| {
            chosen = self.draw_clip_menu_items(ui, d, &item.pick, r.left_top());
        });
        chosen
    }

    fn draw_clip_menu_items(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        pick: &Pick,
        rename_pos: Pos2,
    ) -> Option<Menu> {
        ui.set_min_width(155.);
        let sp = ui.spacing_mut();
        sp.interact_size.y = 22.;
        sp.item_spacing.y = 0.;
        let mut chosen = None;
        let mut item_at = |ui: &mut Ui, probe: &str, label: &str| {
            let b = ui.add(Button::new(label));
            self.pages.probe(probe, b.rect.center());
            b.clicked()
        };
        let muted = is_clip_muted(d, pick);
        match pick {
            Pick::Midi(id) => {
                if item_at(ui, "clip-menu-edit", "Open in Piano roll") {
                    chosen = Some(Menu::Edit(id.clone()));
                }
                if item_at(ui, "clip-menu-rename", "Rename…") {
                    chosen = Some(Menu::Rename(id.clone(), rename_pos));
                }
                if item_at(ui, "clip-menu-color", "Color") {
                    chosen = Some(Menu::Color(id.clone()));
                }
                if item_at(ui, "clip-menu-duplicate", "Duplicate") {
                    chosen = Some(Menu::Duplicate(pick.clone(), false));
                }
                if item_at(ui, "clip-menu-linked", "Duplicate linked") {
                    chosen = Some(Menu::Duplicate(pick.clone(), true));
                }
                if d.playlist.linked(id) && item_at(ui, "clip-menu-unlink", "Unlink") {
                    chosen = Some(Menu::Unlink(id.clone()));
                }
                if item_at(ui, "clip-menu-mute", if muted { "Unmute" } else { "Mute" }) {
                    chosen = Some(Menu::ToggleMute(pick.clone()));
                }
                if item_at(ui, "clip-menu-delete", "Delete") {
                    chosen = Some(Menu::Delete(pick.clone()));
                }
            }
            Pick::Audio(id) => {
                if item_at(ui, "clip-menu-properties", "Properties…") {
                    chosen = Some(Menu::Properties(id.clone()));
                }
                if item_at(ui, "clip-menu-duplicate", "Duplicate") {
                    chosen = Some(Menu::Duplicate(pick.clone(), false));
                }
                if item_at(ui, "clip-menu-mute", if muted { "Unmute" } else { "Mute" }) {
                    chosen = Some(Menu::ToggleMute(pick.clone()));
                }
                if item_at(ui, "clip-menu-reverse", "Reverse") {
                    chosen = Some(Menu::ReverseAudio(id.clone()));
                }
                if item_at(ui, "clip-menu-delete", "Delete") {
                    chosen = Some(Menu::Delete(pick.clone()));
                }
            }
        }
        chosen
    }

    /// Floating context menu opened by right-clicking a clip in Select tool.
    fn playlist_clip_context_menu(&mut self, ui: &Ui, d: &Pages) {
        let Some((pick, at, just_opened)) = self.fl.playlist.clip_menu.clone() else {
            return;
        };
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            self.fl.playlist.clip_menu = None;
            return;
        }
        let mut chosen = None;
        let area = Area::new(ui.id().with("playlist-select-clip-menu"))
            .order(Order::Foreground)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                Frame::popup(ui.style()).show(ui, |ui| {
                    chosen = self.draw_clip_menu_items(ui, d, &pick, at);
                });
            });
        if let Some(menu) = chosen {
            self.fl.playlist.clip_menu = None;
            self.apply_clip_menu(d, menu);
        } else if !just_opened && area.response.clicked_elsewhere() {
            self.fl.playlist.clip_menu = None;
        } else if just_opened {
            self.fl.playlist.clip_menu = Some((pick, at, false));
        }
    }

    /// Live slip delta in ticks during a `Drag::Slip` (0 when not slipping `pick`).
    fn live_slip_delta(&self, s: &Song, v: &View, pick: &Pick, alt: bool) -> i64 {
        let Some(Drag::Slip {
            picks, press, at, ..
        }) = &self.fl.playlist.drag
        else {
            return 0;
        };
        if !picks.contains(pick) {
            return 0;
        }
        // Dragging right slides content right (earlier content enters -> offset decreases);
        // dragging left slides content left (later content enters -> offset increases).
        let raw = v.tick(press.x) - v.tick(at.x);
        match self.playlist_unit(s, v, alt) {
            Some(u) => (raw / u as f64).round() as i64 * u as i64,
            None => raw.round() as i64,
        }
    }

    /// Auto-scrolls the grid when a drag nears or crosses its edges.
    fn playlist_autoscroll(&mut self, ui: &Ui, v: &View, at: Pos2) {
        let st = &mut self.fl.playlist;
        let mut scrolled = false;
        if at.x > v.grid.right() - AUTO_SCROLL_MARGIN {
            let over = (at.x - (v.grid.right() - AUTO_SCROLL_MARGIN)).clamp(1., 40.);
            st.scroll += f64::from(over * 0.4) / v.ppt;
            scrolled = true;
        } else if at.x < v.grid.left() + AUTO_SCROLL_MARGIN && st.scroll > 0. {
            let over = ((v.grid.left() + AUTO_SCROLL_MARGIN) - at.x).clamp(1., 40.);
            st.scroll = (st.scroll - f64::from(over * 0.4) / v.ppt).max(0.);
            scrolled = true;
        }
        if at.y > v.grid.bottom() - AUTO_SCROLL_MARGIN {
            let over = (at.y - (v.grid.bottom() - AUTO_SCROLL_MARGIN)).clamp(1., 40.);
            st.top += over * 0.4;
            scrolled = true;
        } else if at.y < v.grid.top() + AUTO_SCROLL_MARGIN && st.top > 0. {
            let over = ((v.grid.top() + AUTO_SCROLL_MARGIN) - at.y).clamp(1., 40.);
            st.top = (st.top - over * 0.4).max(0.);
            scrolled = true;
        }
        if scrolled {
            ui.ctx().request_repaint();
        }
    }

    /// What a press, click or drag on the tracks does, by FL Studio's tool.
    fn playlist_gestures(
        &mut self,
        ui: &Ui,
        response: &Response,
        s: &Song,
        d: &Pages,
        v: &View,
        items: &[Item],
    ) {
        let (
            mods,
            pointer,
            press,
            primary_pressed,
            secondary_pressed,
            secondary,
            middle_pressed,
            middle_down,
        ) = ui.input(|i| {
            (
                i.modifiers,
                i.pointer.interact_pos(),
                i.pointer.press_origin(),
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_pressed(PointerButton::Secondary),
                i.pointer.button_down(PointerButton::Secondary)
                    || i.pointer.button_released(PointerButton::Secondary),
                i.pointer.button_pressed(PointerButton::Middle),
                i.pointer.button_down(PointerButton::Middle),
            )
        });
        let tool = self.fl.playlist.tool;
        // Immediate press handling for Playback tool (`Y`) and Alt+right-click audition.
        if self.fl.playlist.drag.is_none()
            && (response.hovered() || response.is_pointer_button_down_on())
        {
            let audition_btn = if tool == Tool::Playback && primary_pressed {
                Some(PointerButton::Primary)
            } else if matches!(tool, Tool::Draw | Tool::Paint | Tool::Select)
                && mods.alt
                && secondary_pressed
            {
                Some(PointerButton::Secondary)
            } else {
                None
            };
            if let (Some(button), Some(at)) =
                (audition_btn, pointer.filter(|p| v.grid.contains(*p)))
            {
                let frame =
                    frame_of(d, v.tick(at.x).round() as u64).min(s.horizon.saturating_sub(1));
                self.fl.playlist.drag = Some(Drag::Audition {
                    button,
                    last_frame: frame,
                });
                self.song_position(frame);
                if !self.playing {
                    self.play();
                }
                return;
            }
        }
        if let Some(Drag::Audition { button, last_frame }) = &self.fl.playlist.drag {
            let (button, last_frame) = (*button, *last_frame);
            let down = ui.input(|i| i.pointer.button_down(button));
            if down {
                if let Some(at) = pointer {
                    let frame =
                        frame_of(d, v.tick(at.x).round() as u64).min(s.horizon.saturating_sub(1));
                    if frame.abs_diff(last_frame) > 64 {
                        self.fl.playlist.drag = Some(Drag::Audition {
                            button,
                            last_frame: frame,
                        });
                        self.song_position(frame);
                        self.position = frame;
                    }
                }
            } else {
                self.fl.playlist.drag = None;
                if self.playing {
                    self.stop();
                }
            }
            return;
        }
        // Middle-click pan across time and tracks.
        if self.fl.playlist.drag.is_none() && middle_pressed {
            if let Some(at) = pointer.filter(|p| v.grid.contains(*p)) {
                self.fl.playlist.drag = Some(Drag::Pan { last: at });
            }
        }
        if let Some(Drag::Pan { last }) = &self.fl.playlist.drag {
            let last = *last;
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if middle_down {
                if let Some(at) = pointer {
                    let delta = at - last;
                    let st = &mut self.fl.playlist;
                    st.scroll = (st.scroll - f64::from(delta.x) / v.ppt).max(0.);
                    st.top = (st.top - delta.y).max(0.);
                    st.drag = Some(Drag::Pan { last: at });
                }
            } else {
                self.fl.playlist.drag = None;
            }
            return;
        }

        let hit = |at: Pos2| -> Option<&Item> {
            if !v.grid.contains(at) {
                return None;
            }
            let (track, tick) = (v.track(at.y), v.tick(at.x));
            items
                .iter()
                .rev()
                .find(|i| i.track == track && i.span[0] <= tick && tick < i.span[1])
        };
        if let Some(at) = response.hover_pos() {
            let tick = v.tick(at.x);
            let track = self
                .fl
                .playlist
                .rows
                .track(d, v.track(at.y))
                .map_or("Drop an instrument or sample here", |t| t.name.as_str());
            let under = hit(at);
            let resize_edge = under.and_then(|item| {
                (matches!(tool, Tool::Draw | Tool::Paint) && !mods.command && !mods.shift)
                    .then(|| {
                        clip_edge(v.clip(item.track, item.span), at, self.fl.allow_left_resize)
                    })
                    .flatten()
            });
            if resize_edge.is_some() || (tool == Tool::Slip && under.is_some()) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            } else if tool == Tool::Slice {
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            } else if tool == Tool::Zoom {
                ui.ctx().set_cursor_icon(CursorIcon::ZoomIn);
            }
            self.hint(match (under, resize_edge) {
                (Some(item), Some(edge)) => format!(
                    "{}   resize {} edge",
                    self.pick_name(d, &item.pick),
                    if edge == ClipEdge::Left {
                        "left"
                    } else {
                        "right"
                    }
                ),
                (Some(item), None) => format!(
                    "{}   {track}   {}",
                    self.pick_name(d, &item.pick),
                    when(s.meter, item.span[0])
                ),
                (None, _) => format!("{track}   {}   {}", when(s.meter, tick), tool.name()),
            });
        }
        // The grid is one widget. Two rapid clicks in different cells
        // should still draw two clips.
        let double = (response.double_clicked() || response.triple_clicked())
            && matches!(tool, Tool::Draw | Tool::Paint | Tool::Select)
            && !(mods.command || mods.ctrl)
            && self
                .fl
                .playlist
                .last_click
                .zip(pointer)
                .is_some_and(|(a, b)| a.distance(b) < 6.);
        if response.clicked() {
            self.fl.playlist.last_click = if double { None } else { pointer };
        }
        if double {
            if let Some(at) = pointer {
                match hit(at).map(|item| &item.pick) {
                    Some(Pick::Midi(id)) => self.open_clip(id),
                    Some(Pick::Audio(id)) => self.open_audio_props(d, id),
                    None => {
                        let tick = floor(v.tick(at.x), self.playlist_unit(s, v, mods.alt));
                        self.playlist_draw(d, v.track(at.y), tick, true);
                    }
                }
            }
        } else if response.clicked() {
            self.fl.playlist.clip_menu = None;
            let at = response.interact_pointer_pos().or(pointer);
            let under = at.and_then(hit).map(|i| i.pick.clone());
            if mods.command
                || mods.ctrl
                || tool == Tool::Select
                || (matches!(tool, Tool::Draw | Tool::Paint) && under.is_some())
            {
                // A click picks a clip (and its group), Shift adds or removes
                // it, and a click on empty space lets go of every clip.
                let mut picked = if mods.shift {
                    self.fl.playlist.selected.clone()
                } else {
                    BTreeSet::new()
                };
                if let Some(pick) = under {
                    let group_picks = self.expand_groups(d, [pick.clone()]);
                    if mods.shift && picked.contains(&pick) {
                        for p in &group_picks {
                            picked.remove(p);
                        }
                    } else {
                        picked.extend(group_picks);
                    }
                }
                self.playlist_select(d, picked);
            } else if tool == Tool::Delete {
                if let Some(pick) = under {
                    let picks = self.expand_groups(d, [pick]);
                    self.playlist_delete(d, picks);
                }
            } else if tool == Tool::Mute {
                if let Some(pick) = under {
                    let target = !is_clip_muted(d, &pick);
                    let picks = self.expand_groups(d, [pick]);
                    self.playlist_mute_picks(d, picks, target);
                }
            } else if tool == Tool::Slice {
                if let (Some(at), Some(pick)) = (at, under) {
                    let unit = self.playlist_unit(s, v, mods.alt);
                    let cut_tick = nearest(v.tick(at.x), unit);
                    self.playlist_slice_one(d, &pick, cut_tick, false);
                }
            } else if tool == Tool::Zoom {
                if let Some(at) = at {
                    let tick = v.tick(at.x);
                    let st = &mut self.fl.playlist;
                    st.zoom = (st.zoom * 2.0).clamp(ZOOM_MIN, ZOOM_MAX);
                    let ppt = st.zoom / PPQ as f64;
                    st.scroll = (tick - f64::from(at.x - v.grid.left()) / ppt).max(0.);
                }
            } else if matches!(tool, Tool::Draw | Tool::Paint) {
                self.playlist_select(d, BTreeSet::new());
                if let Some(at) = at {
                    let unit = if tool == Tool::Paint {
                        Some(s.meter.bar())
                    } else {
                        self.playlist_unit(s, v, mods.alt)
                    };
                    self.playlist_draw(d, v.track(at.y), floor(v.tick(at.x), unit), false);
                }
            }
        }
        if response.secondary_clicked() && !mods.alt {
            let at = response.interact_pointer_pos().or(pointer);
            let under = at.and_then(hit);
            if tool == Tool::Zoom || (mods.command && under.is_none()) {
                self.playlist_zoom_fit(s, d, v, self.range.is_some());
            } else {
                match (tool, under) {
                    (Tool::Select, Some(item)) => {
                        if let Some(at) = at {
                            self.fl.playlist.clip_menu = Some((item.pick.clone(), at, true));
                        }
                    }
                    (Tool::Mute, Some(item)) => {
                        let picks = self.expand_groups(d, [item.pick.clone()]);
                        self.playlist_mute_picks(d, picks, false);
                    }
                    (Tool::Slice, Some(item)) => {
                        if let Some(at) = at {
                            let unit = self.playlist_unit(s, v, mods.alt);
                            let cut_tick = nearest(v.tick(at.x), unit);
                            self.playlist_slice_one(d, &item.pick, cut_tick, true);
                        }
                    }
                    (_, Some(item)) if !matches!(tool, Tool::Playback) => {
                        let picks = self.expand_groups(d, [item.pick.clone()]);
                        self.playlist_delete(d, picks);
                    }
                    // FL Studio lets go of every clip on a right click in empty space.
                    (_, None) => self.playlist_select(d, BTreeSet::new()),
                    _ => {}
                }
            }
        }
        if response.drag_started() && self.fl.playlist.drag.is_none() {
            self.fl.playlist.clip_menu = None;
            let from = press.or(pointer).unwrap_or(v.grid.center());
            let under = hit(from).cloned();
            let unit = self.playlist_unit(s, v, mods.alt);
            self.fl.playlist.drag = if secondary {
                match tool {
                    Tool::Slice => Some(Drag::Slice {
                        from,
                        to: from,
                        delete_shorter: true,
                    }),
                    Tool::Mute => {
                        let hit = under
                            .map(|i| self.expand_groups(d, [i.pick]))
                            .unwrap_or_default();
                        Some(Drag::Mute {
                            target: false,
                            hit,
                            last: from,
                        })
                    }
                    Tool::Draw | Tool::Paint | Tool::Delete => {
                        let hit = under
                            .map(|i| self.expand_groups(d, [i.pick]))
                            .unwrap_or_default();
                        Some(Drag::Erase { hit, last: from })
                    }
                    _ => None,
                }
            } else if mods.command || tool == Tool::Select {
                let at = [v.tick(from.x), v.down(from.y)];
                Some(Drag::Lasso {
                    from: at,
                    to: at,
                    add: mods.shift,
                })
            } else if tool == Tool::Delete {
                let hit = under
                    .map(|i| self.expand_groups(d, [i.pick]))
                    .unwrap_or_default();
                Some(Drag::Erase { hit, last: from })
            } else if tool == Tool::Mute {
                let target = under
                    .as_ref()
                    .map_or(!mods.shift, |i| !is_clip_muted(d, &i.pick));
                let hit = under
                    .map(|i| self.expand_groups(d, [i.pick]))
                    .unwrap_or_default();
                Some(Drag::Mute {
                    target,
                    hit,
                    last: from,
                })
            } else if tool == Tool::Slice {
                Some(Drag::Slice {
                    from,
                    to: from,
                    delete_shorter: false,
                })
            } else if tool == Tool::Zoom {
                Some(Drag::Zoom { from, to: from })
            } else if tool == Tool::Slip {
                under.map(|item| Drag::Slip {
                    picks: self.drag_picks(d, &item.pick),
                    press: from,
                    at: from,
                })
            } else if let Some(item) = under {
                let edge = (!mods.shift)
                    .then(|| {
                        clip_edge(
                            v.clip(item.track, item.span),
                            from,
                            self.fl.allow_left_resize,
                        )
                    })
                    .flatten();
                let picks = self.drag_picks(d, &item.pick);
                match edge {
                    Some(edge) => Some(Drag::Resize {
                        picks,
                        anchor: item.pick,
                        edge,
                        press: from,
                        at: from,
                    }),
                    None => Some(Drag::Move {
                        picks,
                        anchor: item.pick,
                        press: from,
                        at: from,
                        copy: mods.shift,
                    }),
                }
            } else {
                let track = v.track(from.y);
                self.fl.playlist.rows.instrument_at(d, track).map(|_| {
                    if tool == Tool::Paint || mods.shift {
                        let start = floor(v.tick(from.x), Some(s.meter.bar()));
                        Drag::Paint {
                            track,
                            start,
                            to: start as f64,
                        }
                    } else {
                        Drag::Place {
                            track,
                            tick: floor(v.tick(from.x), unit),
                        }
                    }
                })
            };
        }
        if response.dragged() || response.drag_stopped() {
            if let Some(at) = pointer {
                if response.dragged() {
                    self.playlist_autoscroll(ui, v, at);
                }
                self.playlist_drag_to(s, d, v, items, at, mods.alt);
            }
        }
        if response.drag_stopped() {
            if let Some(drag) = self.fl.playlist.drag.take() {
                self.playlist_drop_drag(s, d, v, items, drag, mods);
            }
        }
    }

    fn playlist_draw(&mut self, d: &Pages, n: u16, tick: u64, open: bool) {
        let Some(track) = self.fl.playlist.rows.instrument_at(d, n) else {
            return;
        };
        self.select_track(track);
        if self.playlist_send(d, vec![json!({"op":"add_clip","track":track,"tick":tick})]) && open {
            self.fl.playlist.pending_open = Some(d.playlist.clip_id(track));
        }
    }

    /// Follows the pointer with the drag on the tracks.
    fn playlist_drag_to(
        &mut self,
        s: &Song,
        d: &Pages,
        v: &View,
        items: &[Item],
        at: Pos2,
        alt: bool,
    ) {
        let unit = self.playlist_unit(s, v, alt);
        let groups_on = self.fl.playlist.groups_enabled;
        match &mut self.fl.playlist.drag {
            Some(Drag::Place { track, tick }) => {
                *track = v.track(at.y);
                *tick = floor(v.tick(at.x), unit);
            }
            Some(Drag::Move { at: to, .. })
            | Some(Drag::Resize { at: to, .. })
            | Some(Drag::Slip { at: to, .. }) => *to = at,
            Some(Drag::Paint { to, .. }) => *to = v.tick(at.x),
            Some(Drag::Slice { to, .. }) | Some(Drag::Zoom { to, .. }) => *to = at,
            Some(Drag::Erase { hit, last }) | Some(Drag::Mute { hit, last, .. }) => {
                // Every clip on the way, however fast the pointer went.
                let from = *last;
                let steps = ((at - from).length() / 3.).ceil().max(1.) as usize;
                let mut touched = vec![];
                for k in 0..=steps {
                    let q = from + (at - from) * (k as f32 / steps as f32);
                    if !v.grid.contains(q) {
                        continue;
                    }
                    let (track, tick) = (v.track(q.y), v.tick(q.x));
                    if let Some(item) = items
                        .iter()
                        .rev()
                        .find(|i| i.track == track && i.span[0] <= tick && tick < i.span[1])
                    {
                        touched.push(item.pick.clone());
                    }
                }
                for pick in touched {
                    if groups_on {
                        if let Some(g) = group_of(d, &pick) {
                            for c in &d.view.clips {
                                if c.group.as_deref() == Some(g) {
                                    hit.insert(Pick::Midi(c.id.clone()));
                                }
                            }
                            for a in &d.view.audio {
                                if a.group.as_deref() == Some(g) {
                                    hit.insert(Pick::Audio(a.id.clone()));
                                }
                            }
                        }
                    }
                    hit.insert(pick);
                }
                *last = at;
            }
            Some(Drag::Lasso { to, .. }) => *to = [v.tick(at.x), v.down(at.y)],
            _ => {}
        }
    }

    /// Where the clips of a move or copy land, with the pointer at `at`:
    /// each clip's track and start in ticks. The clip under the press snaps
    /// and the others keep their distance from it.
    #[allow(clippy::too_many_arguments)]
    fn playlist_landing(
        &self,
        s: &Song,
        v: &View,
        items: &[Item],
        picks: &[Pick],
        anchor: &Pick,
        press: Pos2,
        at: Pos2,
        alt: bool,
    ) -> Vec<(Item, u16, f64)> {
        let moving: Vec<&Item> = items.iter().filter(|i| picks.contains(&i.pick)).collect();
        let Some(first) = items.iter().find(|i| i.pick == *anchor) else {
            return vec![];
        };
        let low = moving.iter().map(|i| i.track).min().unwrap_or(1);
        let high = moving.iter().map(|i| i.track).max().unwrap_or(1);
        let tracks = (i64::from(v.track(at.y)) - i64::from(v.track(press.y)))
            .clamp(1 - i64::from(low), i64::from(u16::MAX) - i64::from(high));
        let mut shift = 0.;
        if (at.x - press.x).abs() >= STILL {
            let unit = self.playlist_unit(s, v, alt);
            let target = first.span[0] + (v.tick(at.x) - v.tick(press.x));
            shift = nearest(target, unit) as f64 - first.span[0];
        }
        let earliest = moving.iter().map(|i| i.span[0]).fold(f64::MAX, f64::min);
        shift = shift.max(-earliest);
        moving
            .into_iter()
            .map(|i| {
                (
                    i.clone(),
                    (i64::from(i.track) + tracks) as u16,
                    i.span[0] + shift,
                )
            })
            .collect()
    }

    /// Computes resized spans for a `Drag::Resize` (returns `(item, new_start_tick, new_end_tick)`).
    #[allow(clippy::too_many_arguments)]
    fn playlist_resized(
        &self,
        s: &Song,
        d: &Pages,
        v: &View,
        items: &[Item],
        picks: &[Pick],
        anchor: &Pick,
        edge: ClipEdge,
        press: Pos2,
        at: Pos2,
        alt: bool,
    ) -> Vec<(Item, f64, f64)> {
        let Some(first) = items.iter().find(|i| i.pick == *anchor) else {
            return vec![];
        };
        let unit = self.playlist_unit(s, v, alt);
        let min_len = unit.unwrap_or(1).max(1) as f64;
        let dx_ticks = v.tick(at.x) - v.tick(press.x);
        let delta = match edge {
            ClipEdge::Right => nearest(first.span[1] + dx_ticks, unit) as f64 - first.span[1],
            ClipEdge::Left => nearest(first.span[0] + dx_ticks, unit) as f64 - first.span[0],
        };
        items
            .iter()
            .filter(|i| picks.contains(&i.pick))
            .map(|i| match edge {
                ClipEdge::Right => {
                    let end = (i.span[1] + delta).max(i.span[0] + min_len);
                    (i.clone(), i.span[0], end)
                }
                ClipEdge::Left => {
                    let max_left_pull = match &i.pick {
                        Pick::Midi(id) => d
                            .playlist
                            .placements
                            .get(id)
                            .map_or(0., |p| p.offset.min(p.tick) as f64),
                        Pick::Audio(id) => {
                            d.view.audio.iter().find(|a| a.id == *id).map_or(0., |a| {
                                let rate = audio_src_rate(d, a);
                                if rate >= 0. {
                                    let max_f = (a.offset as f64 / rate.max(1e-6)).floor() as u64;
                                    tick_of(d, a.start) - tick_of(d, a.start.saturating_sub(max_f))
                                } else {
                                    let src = audio_source_frames(d, a);
                                    let room = src.saturating_sub(1).saturating_sub(a.offset);
                                    let max_f = (room as f64 / rate.abs().max(1e-6)).floor() as u64;
                                    tick_of(d, a.start) - tick_of(d, a.start.saturating_sub(max_f))
                                }
                            })
                        }
                    };
                    let min_start = (i.span[0] - max_left_pull).max(0.);
                    let max_start = (i.span[1] - min_len).max(min_start);
                    let start = (i.span[0] + delta).clamp(min_start, max_start);
                    (i.clone(), start, i.span[1])
                }
            })
            .collect()
    }

    /// Computes every clip crossed by a slice drag and its snapped cut tick.
    fn slice_targets(
        &self,
        s: &Song,
        v: &View,
        items: &[Item],
        from: Pos2,
        to: Pos2,
        mods: Modifiers,
    ) -> Vec<(Item, u64)> {
        let b = if mods.shift { pos2(from.x, to.y) } else { to };
        let unit = self.playlist_unit(s, v, mods.alt);
        let mut out = vec![];
        for item in items {
            let r = v.clip(item.track, item.span);
            if let Some(hit_x) = segment_rect_x(from, b, r) {
                let cut_tick = nearest(v.tick(hit_x), unit);
                if (cut_tick as f64) > item.span[0] + 0.5 && (cut_tick as f64) < item.span[1] - 0.5
                {
                    out.push((item.clone(), cut_tick));
                }
            }
        }
        out
    }

    /// The edit a drag on the tracks makes when the button comes up.
    fn playlist_drop_drag(
        &mut self,
        s: &Song,
        d: &Pages,
        v: &View,
        items: &[Item],
        drag: Drag,
        mods: Modifiers,
    ) {
        let alt = mods.alt;
        match drag {
            Drag::Place { track, tick } => {
                self.playlist_select(d, BTreeSet::new());
                self.playlist_draw(d, track, tick, false);
            }
            Drag::Paint { track, start, to } => {
                let Some(id) = self.fl.playlist.rows.instrument_at(d, track) else {
                    return;
                };
                self.playlist_select(d, BTreeSet::new());
                self.select_track(id);
                let ops = painted(start, s.meter.bar(), to)
                    .into_iter()
                    .map(|tick| json!({"op":"add_clip","track":id,"tick":tick}))
                    .collect();
                self.playlist_send(d, ops);
            }
            Drag::Erase { hit, .. } => self.playlist_delete(d, hit),
            Drag::Mute { target, hit, .. } => self.playlist_mute_picks(d, hit, target),
            Drag::Lasso { from, to, add } => {
                let [a, b] = [from[0].min(to[0]), from[0].max(to[0])];
                let top = ((from[1].min(to[1]) / f64::from(v.track_h)).floor() as i64 + 1).max(1);
                let bottom = (to[1].max(from[1]) / f64::from(v.track_h)).floor() as i64 + 1;
                let mut picked = if add {
                    self.fl.playlist.selected.clone()
                } else {
                    BTreeSet::new()
                };
                let boxed = items.iter().filter(|i| {
                    (top..=bottom).contains(&i64::from(i.track)) && i.span[0] <= b && i.span[1] >= a
                });
                picked.extend(self.expand_groups(d, boxed.map(|i| i.pick.clone())));
                self.playlist_select(d, picked);
            }
            Drag::Move {
                picks,
                anchor,
                press,
                at,
                copy,
            } => {
                let landing = self.playlist_landing(s, v, items, &picks, &anchor, press, at, alt);
                let mut ops = vec![];
                let mut selection = BTreeSet::new();
                let mut taken_midi = BTreeSet::new();
                let mut taken_aud = BTreeSet::new();
                for (item, n, start) in landing {
                    let moved = start != item.span[0] || n != item.track;
                    let (kind, message) = match &item.pick {
                        Pick::Midi(_) => (Kind::Instrument, "MIDI clips go on instrument tracks"),
                        Pick::Audio(_) => (Kind::Audio, "Audio clips go on audio tracks"),
                    };
                    let Some(target) = self.fl.playlist.rows.track(d, n).filter(|t| t.kind == kind)
                    else {
                        self.playlist_refuse(message);
                        return;
                    };
                    let track = &target.id;
                    if !copy {
                        selection.insert(item.pick.clone());
                    }
                    match &item.pick {
                        Pick::Midi(id) if copy => {
                            let new_id = fresh_placement_id(d, track, &mut taken_midi);
                            ops.push(json!({"op":"duplicate_clip","clip":id,"tick":start.round() as u64,"track":track,"id":new_id}));
                            selection.insert(Pick::Midi(new_id));
                        }
                        Pick::Midi(id) if moved => {
                            ops.push(json!({"op":"move_clip","clip":id,"tick":start.round() as u64,"track":track}));
                        }
                        Pick::Audio(id) if copy => {
                            let frame = if start == item.span[0] {
                                d.view.audio.iter().find(|a| a.id == *id).map(|a| a.start)
                            } else {
                                Some(frame_of(d, start.round() as u64))
                            };
                            if let Some((new_id, op)) = frame
                                .and_then(|f| audio_copy_with_id(d, id, track, f, &mut taken_aud))
                            {
                                selection.insert(Pick::Audio(new_id));
                                ops.push(op);
                            }
                        }
                        Pick::Audio(id) if moved => {
                            let frame =
                                (start != item.span[0]).then(|| frame_of(d, start.round() as u64));
                            if let Some(op) = audio_move(d, id, Some(track), frame) {
                                ops.push(op);
                            }
                        }
                        _ => {}
                    }
                }
                if self.playlist_send(d, ops) {
                    self.fl.playlist.pending_selection = Some(selection);
                }
            }
            Drag::Resize {
                picks,
                anchor,
                edge,
                press,
                at,
            } => {
                let resized =
                    self.playlist_resized(s, d, v, items, &picks, &anchor, edge, press, at, alt);
                let mut ops = vec![];
                for (item, start_f, end_f) in resized {
                    if (start_f - item.span[0]).abs() < 0.5 && (end_f - item.span[1]).abs() < 0.5 {
                        continue;
                    }
                    match &item.pick {
                        Pick::Midi(id) => {
                            let Some(place) = d.playlist.placements.get(id) else {
                                continue;
                            };
                            let pat_len = d.playlist.patterns[&place.pattern].length(s.meter.bar());
                            let new_tick = start_f.round() as u64;
                            let new_end = end_f.round() as u64;
                            let new_len = new_end.saturating_sub(new_tick).max(1);
                            let new_offset = match edge {
                                ClipEdge::Right => place.offset,
                                ClipEdge::Left => {
                                    if new_tick >= place.tick {
                                        place.offset.saturating_add(new_tick - place.tick)
                                    } else {
                                        place.offset.saturating_sub(place.tick - new_tick)
                                    }
                                }
                            };
                            let len_val = if new_offset == 0 && new_len == pat_len {
                                Value::Null
                            } else {
                                json!(new_len)
                            };
                            ops.push(json!({
                                "op": "trim_clip",
                                "clip": id,
                                "tick": new_tick,
                                "offset": new_offset,
                                "length": len_val
                            }));
                        }
                        Pick::Audio(id) => {
                            let Some(a) = d.view.audio.iter().find(|a| a.id == *id) else {
                                continue;
                            };
                            let Some(raw) = d.score["clips"].get(id) else {
                                continue;
                            };
                            let mut edits = vec![];
                            match edge {
                                ClipEdge::Right => {
                                    let new_end =
                                        frame_of(d, end_f.round() as u64).max(a.start + 1);
                                    if new_end != a.end {
                                        edits.push(json!({"path":["clips",id,"span"],"frames":[a.start, new_end]}));
                                        clamp_audio_fades(raw, id, new_end - a.start, &mut edits);
                                    }
                                }
                                ClipEdge::Left => {
                                    let want_start = frame_of(d, start_f.round() as u64)
                                        .min(a.end.saturating_sub(1));
                                    let delta_f = want_start as i64 - a.start as i64;
                                    let new_off_i = a.offset as i64
                                        + (delta_f as f64 * audio_src_rate(d, a)).round() as i64;
                                    let new_off = new_off_i.max(0) as u64;
                                    if want_start != a.start || new_off != a.offset {
                                        edits.push(json!({"path":["clips",id,"span"],"frames":[want_start, a.end]}));
                                        clamp_audio_fades(raw, id, a.end - want_start, &mut edits);
                                        if new_off != a.offset {
                                            if new_off == 0 {
                                                if raw.get("offset").is_some() {
                                                    edits.push(
                                                        json!({"path":["clips",id,"offset"]}),
                                                    );
                                                }
                                            } else {
                                                edits.push(json!({"path":["clips",id,"offset"],"value":new_off}));
                                            }
                                        }
                                    }
                                }
                            }
                            if !edits.is_empty() {
                                ops.push(json!({"op":"arrange","edits":edits}));
                            }
                        }
                    }
                }
                self.playlist_send(d, ops);
            }
            Drag::Slip { picks, press, at } => {
                let raw = v.tick(press.x) - v.tick(at.x);
                let delta_ticks = match self.playlist_unit(s, v, alt) {
                    Some(u) => (raw / u as f64).round() as i64 * u as i64,
                    None => raw.round() as i64,
                };
                if delta_ticks == 0 {
                    return;
                }
                let mut ops = vec![];
                for pick in picks {
                    match pick {
                        Pick::Midi(id) => {
                            ops.push(json!({"op":"slip_clip","clip":id,"delta":delta_ticks}));
                        }
                        Pick::Audio(id) => {
                            let Some(a) = d.view.audio.iter().find(|a| a.id == id) else {
                                continue;
                            };
                            let Some(raw_clip) = d.score["clips"].get(&id) else {
                                continue;
                            };
                            let start_tick = tick_of(d, a.start).round() as u64;
                            let mag_ticks = delta_ticks.unsigned_abs();
                            let mag_frames = frame_of(d, start_tick.saturating_add(mag_ticks))
                                .saturating_sub(frame_of(d, start_tick))
                                as i64;
                            let delta_frames = if delta_ticks >= 0 {
                                mag_frames
                            } else {
                                -mag_frames
                            };
                            let src_delta =
                                (delta_frames as f64 * audio_src_rate(d, a)).round() as i64;
                            let max_off = audio_source_frames(d, a).saturating_sub(1);
                            let new_off =
                                (a.offset as i64 + src_delta).clamp(0, max_off as i64) as u64;
                            if new_off != a.offset {
                                let edit = if new_off == 0 {
                                    if raw_clip.get("offset").is_some() {
                                        json!({"path":["clips",id,"offset"]})
                                    } else {
                                        continue;
                                    }
                                } else {
                                    json!({"path":["clips",id,"offset"],"value":new_off})
                                };
                                ops.push(json!({"op":"arrange","edits":[edit]}));
                            }
                        }
                    }
                }
                self.playlist_send(d, ops);
            }
            Drag::Slice {
                from,
                to,
                delete_shorter,
            } => {
                let targets = self.slice_targets(s, v, items, from, to, mods);
                let mut ops = vec![];
                let mut taken_pat = BTreeSet::new();
                let mut taken_aud = BTreeSet::new();
                for (item, cut_tick) in targets {
                    if let Some(op) = self.build_slice_ops(
                        d,
                        &item.pick,
                        cut_tick,
                        delete_shorter,
                        &mut taken_pat,
                        &mut taken_aud,
                    ) {
                        ops.extend(op);
                    }
                }
                self.playlist_send(d, ops);
            }
            Drag::Zoom { from, to } => {
                let r = Rect::from_two_pos(from, to);
                if r.width() > 8. && v.grid.width() > 0. {
                    let t0 = v.tick(r.left());
                    let t1 = v.tick(r.right());
                    let span = (t1 - t0).max(STEP as f64);
                    let ppt = f64::from(v.grid.width()) / span;
                    let st = &mut self.fl.playlist;
                    st.zoom = (ppt * PPQ as f64).clamp(ZOOM_MIN, ZOOM_MAX);
                    st.scroll = t0.max(0.);
                    if r.height() > 12. && v.grid.height() > 0. {
                        let tracks_in_box = (r.height() / v.track_h).max(1.);
                        let new_h = (v.grid.height() / tracks_in_box).clamp(TRACK_MIN, TRACK_MAX);
                        let top_track_f = v.down(r.top()) as f32 / v.track_h;
                        st.track_h = new_h;
                        st.top = (top_track_f * new_h).max(0.);
                    }
                }
            }
            Drag::Ruler { .. } | Drag::Marker { .. } | Drag::Audition { .. } | Drag::Pan { .. } => {
            }
        }
    }

    /// Builds operations to slice a single clip at `cut_tick` (and delete its
    /// shorter half when `delete_shorter` is true).
    fn build_slice_ops(
        &self,
        d: &Pages,
        pick: &Pick,
        cut_tick: u64,
        delete_shorter: bool,
        taken_pat: &mut BTreeSet<String>,
        taken_aud: &mut BTreeSet<String>,
    ) -> Option<Vec<Value>> {
        match pick {
            Pick::Midi(id) => {
                let c = d.view.clips.iter().find(|c| c.id == *id)?;
                if cut_tick <= c.tick || cut_tick >= c.tick + c.length {
                    return None;
                }
                let left_len = cut_tick - c.tick;
                let right_len = c.length - left_len;
                if !delete_shorter {
                    let right_id = fresh_placement_id(d, &c.track, taken_pat);
                    Some(vec![json!({
                        "op": "slice_clip",
                        "clip": id,
                        "tick": cut_tick,
                        "id": right_id
                    })])
                } else if left_len < right_len {
                    // Delete shorter left half -> trim left edge to cut_tick.
                    let new_len = c.length_override.map(|_| right_len);
                    Some(vec![json!({
                        "op": "trim_clip",
                        "clip": id,
                        "tick": cut_tick,
                        "offset": c.offset.saturating_add(left_len),
                        "length": new_len
                    })])
                } else {
                    // Delete right half -> trim right edge to cut_tick.
                    Some(vec![json!({
                        "op": "trim_clip",
                        "clip": id,
                        "tick": c.tick,
                        "offset": c.offset,
                        "length": left_len
                    })])
                }
            }
            Pick::Audio(id) => {
                let a = d.view.audio.iter().find(|a| a.id == *id)?;
                let raw = d.score["clips"].get(id)?;
                let cut_frame = frame_of(d, cut_tick);
                if cut_frame <= a.start || cut_frame >= a.end {
                    return None;
                }
                let left_frames = cut_frame - a.start;
                let right_frames = a.end - cut_frame;
                let delta_src = (left_frames as f64 * audio_src_rate(d, a)).round() as i64;
                let right_offset = (a.offset as i64 + delta_src).max(0) as u64;
                let mut edits = vec![];
                if !delete_shorter {
                    edits.push(json!({"path":["clips",id,"span"],"frames":[a.start, cut_frame]}));
                    clamp_audio_fades(raw, id, left_frames, &mut edits);
                    let right_id = fresh_audio_id(d, id, taken_aud);
                    let mut right_clip = raw.clone();
                    right_clip["span"] = json!([cut_frame, a.end]);
                    if right_offset == 0 {
                        if let Some(obj) = right_clip.as_object_mut() {
                            obj.remove("offset");
                        }
                    } else {
                        right_clip["offset"] = json!(right_offset);
                    }
                    if let Some(obj) = right_clip.as_object_mut() {
                        obj.remove("fade_in");
                        if let Some(fo) = obj.get("fade_out").and_then(Value::as_u64) {
                            if fo > right_frames || fo == 1 {
                                obj.remove("fade_out");
                            }
                        }
                    }
                    edits.push(json!({"path":["clips",right_id],"value":right_clip}));
                } else if left_frames < right_frames {
                    edits.push(json!({"path":["clips",id,"span"],"frames":[cut_frame, a.end]}));
                    clamp_audio_fades(raw, id, right_frames, &mut edits);
                    if right_offset != a.offset {
                        if right_offset == 0 {
                            if raw.get("offset").is_some() {
                                edits.push(json!({"path":["clips",id,"offset"]}));
                            }
                        } else {
                            edits.push(json!({"path":["clips",id,"offset"],"value":right_offset}));
                        }
                    }
                } else {
                    edits.push(json!({"path":["clips",id,"span"],"frames":[a.start, cut_frame]}));
                    clamp_audio_fades(raw, id, left_frames, &mut edits);
                }
                (!edits.is_empty()).then(|| vec![json!({"op":"arrange","edits":edits})])
            }
        }
    }

    fn playlist_slice_one(&mut self, d: &Pages, pick: &Pick, cut_tick: u64, delete_shorter: bool) {
        let mut tp = BTreeSet::new();
        let mut ta = BTreeSet::new();
        if let Some(ops) = self.build_slice_ops(d, pick, cut_tick, delete_shorter, &mut tp, &mut ta)
        {
            self.playlist_send(d, ops);
        }
    }

    /// Draws what a drag would do: the clips where they would land, the
    /// copies a paint would make, a new clip, resize ghost, slice cut line,
    /// zoom box or lasso.
    fn playlist_ghosts(&self, ui: &Ui, p: &Painter, s: &Song, d: &Pages, v: &View, items: &[Item]) {
        let mods = ui.input(|i| i.modifiers);
        let alt = mods.alt;
        let len = s.meter.bar() as f64;
        let ghost = |track: u16, span: [f64; 2], color: Color32| {
            let r = v.clip(track, span);
            p.rect_filled(r, 2, color.gamma_multiply(0.3));
            p.rect_stroke(r, 2, Stroke::new(1.5_f32, WHITE), StrokeKind::Inside);
        };
        match &self.fl.playlist.drag {
            Some(Drag::Place { track, tick }) => {
                if let Some(t) = self
                    .fl
                    .playlist
                    .rows
                    .track(d, *track)
                    .filter(|t| t.kind == Kind::Instrument)
                {
                    ghost(*track, [*tick as f64, *tick as f64 + len], track_color(t));
                }
            }
            Some(Drag::Paint { track, start, to }) => {
                if let Some(t) = self.fl.playlist.rows.track(d, *track) {
                    for tick in painted(*start, s.meter.bar(), *to) {
                        ghost(*track, [tick as f64, tick as f64 + len], track_color(t));
                    }
                }
            }
            Some(Drag::Move {
                picks,
                anchor,
                press,
                at,
                ..
            }) => {
                for (item, track, start) in
                    self.playlist_landing(s, v, items, picks, anchor, *press, *at, alt)
                {
                    let span = [start, start + item.span[1] - item.span[0]];
                    ghost(track, span, WHITE);
                }
            }
            Some(Drag::Resize {
                picks,
                anchor,
                edge,
                press,
                at,
            }) => {
                for (item, start, end) in
                    self.playlist_resized(s, d, v, items, picks, anchor, *edge, *press, *at, alt)
                {
                    ghost(item.track, [start, end], WHITE);
                }
            }
            Some(Drag::Slice {
                from,
                to,
                delete_shorter,
            }) => {
                let b = if mods.shift { pos2(from.x, to.y) } else { *to };
                let line_col = if *delete_shorter {
                    rgb(0xff5252)
                } else {
                    ACCENT
                };
                p.line_segment([*from, b], Stroke::new(1.5_f32, line_col));
                for (item, cut_tick) in self.slice_targets(s, v, items, *from, *to, mods) {
                    let r = v.clip(item.track, item.span);
                    let cx = v.x(cut_tick as f64);
                    p.line_segment(
                        [pos2(cx, r.top()), pos2(cx, r.bottom())],
                        Stroke::new(2.0_f32, WHITE),
                    );
                    if *delete_shorter {
                        let left_len = cut_tick as f64 - item.span[0];
                        let right_len = item.span[1] - cut_tick as f64;
                        let del = if left_len < right_len {
                            Rect::from_min_max(r.min, pos2(cx, r.bottom()))
                        } else {
                            Rect::from_min_max(pos2(cx, r.top()), r.max)
                        };
                        p.rect_filled(del, 0, rgb(0xff4b3e).gamma_multiply(0.35));
                    }
                }
            }
            Some(Drag::Zoom { from, to }) => {
                let r = Rect::from_two_pos(*from, *to);
                p.rect_filled(r, 0, ACCENT.gamma_multiply(0.18));
                p.rect_stroke(r, 0, Stroke::new(1.5_f32, ACCENT), StrokeKind::Inside);
            }
            Some(Drag::Lasso { from, to, .. }) => {
                let to_y = |down: f64| v.grid.top() - v.top + down as f32;
                let r = Rect::from_two_pos(
                    pos2(v.x(from[0]), to_y(from[1])),
                    pos2(v.x(to[0]), to_y(to[1])),
                );
                p.rect_filled(r, 0, Color32::from_white_alpha(14));
                p.rect_stroke(r, 0, Stroke::new(1_f32, WHITE), StrokeKind::Inside);
            }

            _ => {}
        }
    }

    /// One edit from the operations a gesture asks for: the operation
    /// itself for one, else one arrange of what each would do. Checked
    /// against the shown score first, so a refusal explains itself and
    /// never fails a save. True when it was queued.
    fn playlist_send(&mut self, d: &Pages, ops: Vec<Value>) -> bool {
        let op = match ops.len() {
            0 => return false,
            1 => ops.into_iter().next().unwrap(),
            _ => match combine(d, &ops) {
                Ok(Some(op)) => op,
                Ok(None) => return false,
                Err(e) => {
                    self.status = format!("{e:#}");
                    return false;
                }
            },
        };
        match philoop::ArrangementEdit::plan(&d.score, &d.clock, &op) {
            Ok(plan) if plan.edits.is_empty() => false,
            Ok(_) => {
                let before = self.pages.saves.count();
                self.fl_edit(op);
                self.pages.saves.count() > before
            }
            Err(e) => {
                self.status = format!("{e:#}");
                false
            }
        }
    }

    /// Deletes clips as one edit, and lets go of them.
    fn playlist_delete(&mut self, d: &Pages, picks: impl IntoIterator<Item = Pick>) {
        let picks: Vec<Pick> = picks.into_iter().collect();
        let ops = picks
            .iter()
            .map(|pick| match pick {
                Pick::Midi(id) => json!({"op":"delete_clip","clip":id}),
                Pick::Audio(id) => json!({"op":"arrange","edits":[{"path":["clips",id]}]}),
            })
            .collect();
        if self.playlist_send(d, ops) {
            let st = &mut self.fl.playlist;
            for pick in &picks {
                st.selected.remove(pick);
            }
            let left = st.selected.clone();
            self.playlist_select(d, left);
        }
    }

    /// Mutes or unmutes a set of clips in one edit.
    fn playlist_mute_picks(
        &mut self,
        d: &Pages,
        picks: impl IntoIterator<Item = Pick>,
        mute: bool,
    ) {
        let mut ops = vec![];
        for pick in picks {
            match pick {
                Pick::Midi(id) => {
                    if d.playlist
                        .placements
                        .get(&id)
                        .is_some_and(|p| p.mute != mute)
                    {
                        ops.push(json!({"op":"mute_clip","clip":id,"mute":mute}));
                    }
                }
                Pick::Audio(id) => {
                    if let Some(op) = audio_mute_op(d, &id, mute) {
                        ops.push(op);
                    }
                }
            }
        }
        self.playlist_send(d, ops);
    }

    fn playlist_mute_selected(&mut self, d: &Pages, mute: bool) {
        let picks = self.expand_groups(d, self.fl.playlist.selected.iter().cloned());
        self.playlist_mute_picks(d, picks, mute);
    }

    /// Groups (`group == true`) or ungroups (`group == false`) the selection.
    fn playlist_group(&mut self, d: &Pages, group: bool) {
        let picks = if group {
            self.fl.playlist.selected.clone()
        } else {
            self.expand_groups(d, self.fl.playlist.selected.iter().cloned())
        };
        if picks.is_empty() {
            return;
        }
        let mut placements = vec![];
        let mut audio = vec![];
        for p in picks {
            match p {
                Pick::Midi(id) => placements.push(id),
                Pick::Audio(id) => audio.push(id),
            }
        }
        let val = if group {
            json!(fresh_group_id(d))
        } else {
            Value::Null
        };
        self.playlist_send(
            d,
            vec![json!({
                "op": "group_clips",
                "clips":placements,
                "audio": audio,
                "group": val
            })],
        );
    }

    /// Join selected MIDI clips into one independent clip.
    fn playlist_merge(&mut self, d: &Pages) {
        let pats: Vec<String> = self
            .fl
            .playlist
            .selected
            .iter()
            .filter_map(|p| match p {
                Pick::Midi(id) => Some(id.clone()),
                Pick::Audio(_) => None,
            })
            .collect();
        if pats.len() < 2 {
            return;
        }
        let cmd = json!({"op":"merge_clips","clips":pats});
        let merged_id = philoop::ArrangementEdit::plan(&d.score, &d.clock, &cmd)
            .ok()
            .and_then(|plan| plan.id);
        if self.playlist_send(d, vec![cmd]) {
            if let Some(cid) = merged_id {
                self.fl.playlist.pending_selection = Some([Pick::Midi(cid)].into());
            }
        }
    }

    /// If the entire family is selected, the final clip is independent
    /// already once all of the others have been unlinked.
    fn playlist_unlink(&mut self, d: &Pages) {
        let mut remaining = BTreeMap::new();
        for clip in &d.view.clips {
            *remaining.entry(&clip.pattern).or_insert(0) += 1;
        }
        let mut ops = vec![];
        for clip in &d.view.clips {
            if self
                .fl
                .playlist
                .selected
                .contains(&Pick::Midi(clip.id.clone()))
            {
                let count = remaining.get_mut(&clip.pattern).unwrap();
                if *count > 1 {
                    ops.push(json!({"op":"unlink_clip","clip":clip.id}));
                    *count -= 1;
                }
            }
        }
        self.playlist_send(d, ops);
    }

    /// Duplicate the selected phrase immediately after its end, as one edit.
    fn playlist_duplicate(&mut self, d: &Pages, linked: bool) {
        let picks = self.expand_groups(d, self.fl.playlist.selected.iter().cloned());
        if picks.is_empty() || (linked && picks.iter().any(|p| matches!(p, Pick::Audio(_)))) {
            return;
        }
        let mut min_start = f64::MAX;
        let mut max_end = 0.0_f64;
        for pick in &picks {
            match pick {
                Pick::Midi(id) => {
                    if let Some(c) = d.view.clips.iter().find(|c| c.id == *id) {
                        min_start = min_start.min(c.tick as f64);
                        max_end = max_end.max((c.tick + c.length) as f64);
                    }
                }
                Pick::Audio(id) => {
                    if let Some(a) = d.view.audio.iter().find(|a| a.id == *id) {
                        min_start = min_start.min(tick_of(d, a.start));
                        max_end = max_end.max(tick_of(d, a.end));
                    }
                }
            }
        }
        if min_start >= max_end {
            return;
        }
        let delta = max_end - min_start;
        let mut ops = vec![];
        let mut taken_pat = BTreeSet::new();
        let mut taken_aud = BTreeSet::new();
        let mut created = BTreeSet::new();
        for pick in &picks {
            match pick {
                Pick::Midi(id) => {
                    if let Some(place) = d.playlist.placements.get(id) {
                        let new_tick = (place.tick as f64 + delta).round() as u64;
                        let new_id = fresh_placement_id(d, &place.track, &mut taken_pat);
                        ops.push(json!({"op":"duplicate_clip","clip":id,"tick":new_tick,"linked":linked,"id":new_id}));
                        created.insert(Pick::Midi(new_id));
                    }
                }
                Pick::Audio(id) => {
                    if let Some(a) = d.view.audio.iter().find(|a| a.id == *id) {
                        let new_tick = (tick_of(d, a.start) + delta).round() as u64;
                        let start_frame = frame_of(d, new_tick);
                        if let Some((new_id, op)) =
                            audio_copy_with_id(d, id, &a.track, start_frame, &mut taken_aud)
                        {
                            created.insert(Pick::Audio(new_id));
                            ops.push(op);
                        }
                    }
                }
            }
        }
        if self.playlist_send(d, ops) && !created.is_empty() {
            self.fl.playlist.pending_selection = Some(created);
        }
    }

    /// Copies selected clips into `self.fl.clipboard` (`Ctrl+C`).
    fn playlist_copy(&mut self, d: &Pages) {
        let picks = self.expand_groups(d, self.fl.playlist.selected.iter().cloned());
        if picks.is_empty() {
            return;
        }
        let mut min_start = f64::MAX;
        for pick in &picks {
            match pick {
                Pick::Midi(id) => {
                    if let Some(c) = d.view.clips.iter().find(|c| c.id == *id) {
                        min_start = min_start.min(c.tick as f64);
                    }
                }
                Pick::Audio(id) => {
                    if let Some(a) = d.view.audio.iter().find(|a| a.id == *id) {
                        min_start = min_start.min(tick_of(d, a.start));
                    }
                }
            }
        }
        let base = min_start.max(0.).round() as u64;
        self.fl.clipboard.clips.clear();
        self.fl.playlist.copied_notes.clear();
        self.fl.clipboard.audio_clips.clear();
        for pick in picks {
            match pick {
                Pick::Midi(id) => {
                    if let Some(place) = d.playlist.placements.get(&id) {
                        self.fl.playlist.copied_notes.insert(
                            place.pattern.clone(),
                            d.playlist.patterns[&place.pattern].clone(),
                        );
                        self.fl
                            .clipboard
                            .clips
                            .push((place.clone(), place.tick.saturating_sub(base)));
                    }
                }
                Pick::Audio(id) => {
                    if let (Some(a), Some(raw)) = (
                        d.view.audio.iter().find(|a| a.id == id),
                        d.score["clips"].get(&id),
                    ) {
                        let rel = (tick_of(d, a.start) - base as f64).max(0.);
                        self.fl.clipboard.audio_clips.push(json!({
                            "id": id,
                            "rel_tick": rel,
                            "len_frames": a.end.saturating_sub(a.start),
                            "row": raw
                        }));
                    }
                }
            }
        }
    }

    /// Cuts selected clips (`Ctrl+X`).
    fn playlist_cut(&mut self, d: &Pages) {
        let picks = self.expand_groups(d, self.fl.playlist.selected.iter().cloned());
        if picks.is_empty() {
            return;
        }
        self.playlist_copy(d);
        self.playlist_delete(d, picks);
    }

    /// Pastes clips from `self.fl.clipboard` at the playhead (`Ctrl+V`).
    fn playlist_paste(&mut self, d: &Pages) {
        let clips = self.fl.clipboard.clips.clone();
        let audio = self.fl.clipboard.audio_clips.clone();
        if clips.is_empty() && audio.is_empty() {
            return;
        }
        let paste_tick = self.position_tick(d);
        let fallback_inst = d
            .view
            .tracks
            .iter()
            .find(|t| t.id == self.fl.track && t.kind == Kind::Instrument)
            .map(|t| t.id.as_str());
        let fallback_audio = d
            .view
            .tracks
            .iter()
            .find(|t| t.id == self.fl.track && t.kind == Kind::Audio)
            .map(|t| t.id.as_str());
        let mut ops = vec![];
        let mut taken_pat = BTreeSet::new();
        let mut taken_aud = BTreeSet::new();
        let mut created = BTreeSet::new();
        for (place, rel_tick) in clips {
            let Some(notes) = self.fl.playlist.copied_notes.get(&place.pattern) else {
                continue;
            };
            let track = if d
                .view
                .tracks
                .iter()
                .any(|t| t.id == place.track && t.kind == Kind::Instrument)
            {
                place.track.as_str()
            } else if let Some(track) = fallback_inst {
                track
            } else {
                continue;
            };
            let tick = paste_tick.saturating_add(rel_tick);
            let id = fresh_placement_id(d, track, &mut taken_pat);
            ops.push(json!({"op":"add_clip","id":id,"tick":tick,"track":track,"name":notes.name}));
            if !notes.events.is_empty() {
                ops.push(json!({"op":"notes","clip":id,"set":notes.events}));
            }
            if let Some(color) = &notes.color {
                ops.push(json!({"op":"clip","clip":id,"color":color}));
            }
            if place.offset != 0 || place.length.is_some() {
                ops.push(
                    json!({"op":"trim_clip","clip":id,"offset":place.offset,"length":place.length}),
                );
            }
            if place.mute {
                ops.push(json!({"op":"mute_clip","clip":id,"mute":true}));
            }
            created.insert(Pick::Midi(id));
        }
        for entry in audio {
            if !d.score["clips"].is_object() {
                continue;
            }
            let Some(mut row) = entry.get("row").cloned() else {
                continue;
            };
            let Some(take) = row["take"].as_str() else {
                continue;
            };
            if d.score["takes"].get(take).is_none() {
                continue;
            }
            let track = match row["track"].as_str() {
                Some(track)
                    if d.view
                        .tracks
                        .iter()
                        .any(|t| t.id == track && t.kind == Kind::Audio) =>
                {
                    track.to_owned()
                }
                _ => match fallback_audio {
                    Some(track) => track.to_owned(),
                    None => continue,
                },
            };
            let base_id = entry["id"].as_str().unwrap_or("clip");
            let rel_tick = entry["rel_tick"].as_f64().unwrap_or(0.);
            let len_frames = entry["len_frames"].as_u64().unwrap_or(1).max(1);
            let start = frame_of(d, (paste_tick as f64 + rel_tick).round() as u64);
            let new_id = fresh_audio_id(d, base_id, &mut taken_aud);
            row["span"] = json!([start, start + len_frames]);
            row["track"] = json!(track);
            if let Some(obj) = row.as_object_mut() {
                obj.remove("group");
            }
            created.insert(Pick::Audio(new_id.clone()));
            ops.push(json!({"op":"arrange","edits":[{"path":["clips",new_id],"value":row}]}));
        }
        if self.playlist_send(d, ops) && !created.is_empty() {
            self.fl.playlist.pending_selection = Some(created);
        }
    }

    /// Nudges selected clips left or right by `delta_ticks`.
    fn playlist_nudge(&mut self, d: &Pages, delta_ticks: i64) {
        let picks = self.expand_groups(d, self.fl.playlist.selected.iter().cloned());
        if picks.is_empty() || delta_ticks == 0 {
            return;
        }
        let mut min_start = f64::MAX;
        for pick in &picks {
            match pick {
                Pick::Midi(id) => {
                    if let Some(c) = d.view.clips.iter().find(|c| c.id == *id) {
                        min_start = min_start.min(c.tick as f64);
                    }
                }
                Pick::Audio(id) => {
                    if let Some(a) = d.view.audio.iter().find(|a| a.id == *id) {
                        min_start = min_start.min(tick_of(d, a.start));
                    }
                }
            }
        }
        let shift = (delta_ticks as f64).max(-min_start);
        if shift.abs() < 0.5 {
            return;
        }
        let mut ops = vec![];
        for pick in picks {
            match pick {
                Pick::Midi(id) => {
                    if let Some(c) = d.view.clips.iter().find(|c| c.id == id) {
                        let next = (c.tick as f64 + shift).round().max(0.) as u64;
                        if next != c.tick {
                            ops.push(json!({"op":"move_clip","clip":id,"tick":next}));
                        }
                    }
                }
                Pick::Audio(id) => {
                    if let Some(a) = d.view.audio.iter().find(|a| a.id == id) {
                        let next_tick = (tick_of(d, a.start) + shift).round().max(0.) as u64;
                        let next_frame = frame_of(d, next_tick);
                        if let Some(op) = audio_move(d, &id, None, Some(next_frame)) {
                            ops.push(op);
                        }
                    }
                }
            }
        }
        self.playlist_send(d, ops);
    }

    /// Select clips sharing the selected notes or audio take.
    fn playlist_select_by_source(&mut self, d: &Pages) {
        let mut pats = BTreeSet::new();
        let mut take_set = BTreeSet::new();
        for pick in &self.fl.playlist.selected {
            match pick {
                Pick::Midi(id) => {
                    if let Some(p) = d.playlist.placements.get(id) {
                        pats.insert(p.pattern.clone());
                    }
                }
                Pick::Audio(id) => {
                    if let Some(a) = d.view.audio.iter().find(|a| a.id == *id) {
                        take_set.insert(a.take.clone());
                    }
                }
            }
        }

        let mut picked = BTreeSet::new();
        for c in &d.view.clips {
            if pats.contains(&c.pattern) {
                picked.insert(Pick::Midi(c.id.clone()));
            }
        }
        for a in &d.view.audio {
            if take_set.contains(&a.take) {
                picked.insert(Pick::Audio(a.id.clone()));
            }
        }
        self.playlist_select(d, picked);
    }

    /// Inserts blank timeline space matching `[ra, rb]` (`Ctrl+Ins`, or
    /// `Ctrl+Alt+Ins` when `slice_first` is true).
    fn playlist_insert_space(&mut self, d: &Pages, ra: u64, rb: u64, slice_first: bool) {
        if ra >= rb {
            return;
        }
        let t0 = tick_of(d, ra).round() as u64;
        let t1 = tick_of(d, rb).round() as u64;
        let span = t1.saturating_sub(t0);
        if span == 0 {
            return;
        }
        let mut ops = vec![];
        let mut taken_pat = BTreeSet::new();
        let mut taken_aud = BTreeSet::new();
        for c in &d.view.clips {
            if c.tick >= t0 {
                ops.push(json!({"op":"move_clip","clip":c.id,"tick":c.tick + span}));
            } else if slice_first && c.tick + c.length > t0 {
                let right_id = fresh_placement_id(d, &c.track, &mut taken_pat);
                ops.push(json!({"op":"slice_clip","clip":c.id,"tick":t0,"id":right_id}));
                ops.push(json!({"op":"move_clip","clip":right_id,"tick":t0 + span}));
            }
        }
        for a in &d.view.audio {
            if a.start >= ra {
                let new_tick = tick_of(d, a.start).round() as u64 + span;
                let new_start = frame_of(d, new_tick);
                if let Some(op) = audio_move(d, &a.id, None, Some(new_start)) {
                    ops.push(op);
                }
            } else if slice_first && a.end > ra {
                if let Some(raw) = d.score["clips"].get(&a.id) {
                    let left_frames = ra - a.start;
                    let right_frames = a.end - ra;
                    let delta_src = (left_frames as f64 * audio_src_rate(d, a)).round() as i64;
                    let right_offset = (a.offset as i64 + delta_src).max(0) as u64;
                    let right_start = frame_of(d, t0 + span);
                    let right_id = fresh_audio_id(d, &a.id, &mut taken_aud);
                    let mut edits =
                        vec![json!({"path":["clips",a.id,"span"],"frames":[a.start, ra]})];
                    clamp_audio_fades(raw, &a.id, left_frames, &mut edits);
                    let mut right_clip = raw.clone();
                    right_clip["span"] = json!([right_start, right_start + right_frames]);
                    if right_offset == 0 {
                        if let Some(obj) = right_clip.as_object_mut() {
                            obj.remove("offset");
                        }
                    } else {
                        right_clip["offset"] = json!(right_offset);
                    }
                    if let Some(obj) = right_clip.as_object_mut() {
                        obj.remove("fade_in");
                    }
                    edits.push(json!({"path":["clips",right_id],"value":right_clip}));
                    ops.push(json!({"op":"arrange","edits":edits}));
                }
            }
        }
        let mut marker_edits = vec![];
        for m in &d.view.markers {
            if m.tick >= t0 {
                marker_edits
                    .push(json!({"path":["playlist","markers",m.name],"value":m.tick + span}));
            }
        }
        if !marker_edits.is_empty() {
            ops.push(json!({"op":"arrange","edits":marker_edits}));
        }
        self.playlist_send(d, ops);
    }

    /// Deletes timeline space `[ra, rb]`, slicing/removing clips inside it and
    /// shifting later clips and markers left (`Ctrl+Del`).
    fn playlist_delete_space(&mut self, d: &Pages, ra: u64, rb: u64) {
        if ra >= rb {
            return;
        }
        let t0 = tick_of(d, ra).round() as u64;
        let t1 = tick_of(d, rb).round() as u64;
        let span = t1.saturating_sub(t0);
        if span == 0 {
            return;
        }
        let mut ops = vec![];
        let mut taken_pat = BTreeSet::new();
        let mut taken_aud = BTreeSet::new();
        for c in &d.view.clips {
            let c_end = c.tick + c.length;
            if c.tick >= t1 {
                ops.push(json!({"op":"move_clip","clip":c.id,"tick":c.tick - span}));
            } else if c.tick >= t0 && c_end <= t1 {
                ops.push(json!({"op":"delete_clip","clip":c.id}));
            } else if c.tick < t0 && c_end > t1 {
                let right = fresh_placement_id(d, &c.track, &mut taken_pat);
                ops.push(json!({"op":"slice_clip","clip":c.id,"tick":t1,"id":right}));
                ops.push(json!({"op":"trim_clip","clip":c.id,"length":t0-c.tick}));
                ops.push(json!({"op":"move_clip","clip":right,"tick":t0}));
            } else if c.tick < t0 && c_end > t0 {
                ops.push(json!({
                    "op": "trim_clip",
                    "clip": c.id,
                    "tick": c.tick,
                    "offset": c.offset,
                    "length": t0 - c.tick
                }));
            } else if c.tick >= t0 && c.tick < t1 && c_end > t1 {
                let cut = t1 - c.tick;
                let right_len = c_end - t1;
                ops.push(json!({
                    "op": "trim_clip",
                    "clip": c.id,
                    "tick": t0,
                    "offset": c.offset.saturating_add(cut),
                    "length": c.length_override.map(|_| right_len)
                }));
            }
        }
        for a in &d.view.audio {
            if a.start >= rb {
                let new_tick = (tick_of(d, a.start).round() as u64).saturating_sub(span);
                let new_start = frame_of(d, new_tick);
                if let Some(op) = audio_move(d, &a.id, None, Some(new_start)) {
                    ops.push(op);
                }
            } else if a.start >= ra && a.end <= rb {
                ops.push(json!({"op":"arrange","edits":[{"path":["clips",a.id]}]}));
            } else if a.start < ra && a.end > rb {
                if let Some(raw) = d.score["clips"].get(&a.id) {
                    let left_frames = ra - a.start;
                    let right_frames = a.end - rb;
                    let delta_src = ((rb - a.start) as f64 * audio_src_rate(d, a)).round() as i64;
                    let right_offset = (a.offset as i64 + delta_src).max(0) as u64;
                    let right_id = fresh_audio_id(d, &a.id, &mut taken_aud);
                    let mut edits =
                        vec![json!({"path":["clips",a.id,"span"],"frames":[a.start, ra]})];
                    clamp_audio_fades(raw, &a.id, left_frames, &mut edits);
                    let mut right_clip = raw.clone();
                    right_clip["span"] = json!([ra, ra + right_frames]);
                    if right_offset == 0 {
                        if let Some(obj) = right_clip.as_object_mut() {
                            obj.remove("offset");
                        }
                    } else {
                        right_clip["offset"] = json!(right_offset);
                    }
                    if let Some(obj) = right_clip.as_object_mut() {
                        obj.remove("fade_in");
                    }
                    edits.push(json!({"path":["clips",right_id],"value":right_clip}));
                    ops.push(json!({"op":"arrange","edits":edits}));
                }
            } else if a.start < ra && a.end > ra {
                if let Some(raw) = d.score["clips"].get(&a.id) {
                    let mut edits =
                        vec![json!({"path":["clips",a.id,"span"],"frames":[a.start, ra]})];
                    clamp_audio_fades(raw, &a.id, ra - a.start, &mut edits);
                    ops.push(json!({"op":"arrange","edits":edits}));
                }
            } else if a.start >= ra && a.start < rb && a.end > rb {
                if let Some(raw) = d.score["clips"].get(&a.id) {
                    let right_frames = a.end - rb;
                    let delta_src = ((rb - a.start) as f64 * audio_src_rate(d, a)).round() as i64;
                    let new_off = (a.offset as i64 + delta_src).max(0) as u64;
                    let mut edits = vec![
                        json!({"path":["clips",a.id,"span"],"frames":[ra, ra + right_frames]}),
                    ];
                    clamp_audio_fades(raw, &a.id, right_frames, &mut edits);
                    if new_off != a.offset {
                        if new_off == 0 {
                            if raw.get("offset").is_some() {
                                edits.push(json!({"path":["clips",a.id,"offset"]}));
                            }
                        } else {
                            edits.push(json!({"path":["clips",a.id,"offset"],"value":new_off}));
                        }
                    }
                    ops.push(json!({"op":"arrange","edits":edits}));
                }
            }
        }
        let mut marker_edits = vec![];
        for m in &d.view.markers {
            if m.tick > t0 && m.tick < t1 {
                marker_edits.push(json!({"path":["playlist","markers",m.name]}));
            } else if m.tick >= t1 {
                marker_edits
                    .push(json!({"path":["playlist","markers",m.name],"value":m.tick - span}));
            }
        }
        if !marker_edits.is_empty() {
            ops.push(json!({"op":"arrange","edits":marker_edits}));
        }
        if self.playlist_send(d, ops) {
            self.set_range(None);
        }
    }

    /// Picks clips, and the first of them in time is what a request to the
    /// agent is about. Letting go of them all gives a request back to the
    /// whole song or the range, unless another window's pick has it.
    fn playlist_select(&mut self, d: &Pages, mut picked: BTreeSet<Pick>) {
        picked.retain(|pick| self.fl.playlist.rows.contains(d, pick));
        let first = picked
            .iter()
            .filter_map(|pick| {
                let (start, track) = match pick {
                    Pick::Midi(id) => {
                        let c = d.view.clips.iter().find(|c| c.id == *id)?;
                        (c.tick as f64, &c.track)
                    }
                    Pick::Audio(id) => {
                        let a = d.view.audio.iter().find(|a| a.id == *id)?;
                        (tick_of(d, a.start), &a.track)
                    }
                };
                Some((start, *self.fl.playlist.rows.number.get(track)?, pick))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, _, pick)| pick.clone());
        self.fl.playlist.selected = picked;
        match first {
            Some(Pick::Midi(id)) => {
                self.select_track(&d.playlist.placements[&id].track);
                self.focus(Focus::Clip(id));
            }
            Some(Pick::Audio(id)) => {
                if let Some(a) = d.view.audio.iter().find(|a| a.id == id) {
                    self.select_track(&a.track);
                }
                self.focus(Focus::Audio(id));
            }
            None => {
                if matches!(self.fl.focus, Focus::Clip(_) | Focus::Audio(_)) {
                    self.focus(Focus::None);
                }
            }
        }
    }

    /// Opens the modal Clip Properties dialog for an audio clip.
    fn open_audio_props(&mut self, d: &Pages, id: &str) {
        let Some(a) = d.view.audio.iter().find(|a| a.id == id) else {
            return;
        };
        let gain_db = if a.gain <= 1e-5 {
            -90.0
        } else {
            (20.0 * a.gain.log10()).clamp(-90.0, 36.0)
        };
        let pan_pct = (a.pan * 100.0).clamp(-100.0, 100.0);
        let reverse = a.reverse || a.speed < 0.0;
        let total_cents = (1200.0 * a.speed.abs().max(1e-6).log2()).round() as i32;
        let pitch_semi = (total_cents / 100).clamp(-12, 12);
        let pitch_cents = (total_cents - pitch_semi * 100).clamp(-99, 99);
        let start_beats = tick_of(d, a.start) / PPQ as f64;
        let dur_beats = ((tick_of(d, a.end) - tick_of(d, a.start)) / PPQ as f64).max(0.01);
        self.fl.playlist.props = Some(ClipProps {
            id: a.id.clone(),
            take: a.take.clone(),
            gain_db,
            pan_pct,
            pitch_semi,
            pitch_cents,
            reverse,
            orig_reverse: reverse,
            mute: a.mute,
            start_beats,
            dur_beats,
            orig_start_beats: start_beats,
            orig_dur_beats: dur_beats,
            color: a.color.clone(),
            track: a.track.clone(),
        });
    }

    /// Draws and commits the modal Clip Properties dialog (`TPLCLIPPROPFORM`).
    fn playlist_clip_props(&mut self, ui: &Ui, d: &Pages) {
        let Some(mut props) = self.fl.playlist.props.take() else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let title = format!("Clip properties — {}", props.take);
        let modal = crate::modal::Modal::new(Id::new("playlist-clip-props"), title)
            .min_width(300.)
            .show(ui.ctx(), |ui| {
                let ClipProps {
                    gain_db,
                    pan_pct,
                    pitch_semi,
                    pitch_cents,
                    reverse,
                    mute,
                    start_beats,
                    dur_beats,
                    color,
                    track,
                    ..
                } = &mut props;
                Grid::new("audio-clip-props-grid")
                    .num_columns(2)
                    .spacing(vec2(10., 6.))
                    .show(ui, |ui| {
                        ui.label("Gain");
                        let g = ui.add(
                            Slider::new(gain_db, -90.0..=36.0)
                                .suffix(" dB")
                                .fixed_decimals(1),
                        );
                        self.pages.probe("clip-props-gain", g.rect.center());
                        ui.end_row();

                        ui.label("Pan");
                        let pn = ui.add(
                            Slider::new(pan_pct, -100.0..=100.0)
                                .suffix("%")
                                .fixed_decimals(0),
                        );
                        self.pages.probe("clip-props-pan", pn.rect.center());
                        ui.end_row();

                        ui.label("Pitch");
                        let pt = ui.add(Slider::new(pitch_semi, -12..=12).suffix(" st"));
                        self.pages.probe("clip-props-pitch", pt.rect.center());
                        ui.end_row();

                        ui.label("Fine");
                        let fn_ = ui.add(Slider::new(pitch_cents, -99..=99).suffix(" ct"));
                        self.pages.probe("clip-props-fine", fn_.rect.center());
                        ui.end_row();

                        ui.label("Options");
                        ui.horizontal(|ui| {
                            let rv = ui.checkbox(reverse, "Reverse");
                            self.pages.probe("clip-props-reverse", rv.rect.center());
                            let mt = ui.checkbox(mute, "Mute");
                            self.pages.probe("clip-props-mute", mt.rect.center());
                        });
                        ui.end_row();

                        ui.label("Start (beats)");
                        ui.add(
                            DragValue::new(start_beats)
                                .speed(0.1)
                                .range(0.0..=100_000.0)
                                .fixed_decimals(2),
                        );
                        ui.end_row();

                        ui.label("Duration (beats)");
                        ui.add(
                            DragValue::new(dur_beats)
                                .speed(0.1)
                                .range(0.01..=100_000.0)
                                .fixed_decimals(2),
                        );
                        ui.end_row();

                        ui.label("Audio track");
                        ComboBox::from_id_salt("clip-props-track")
                            .selected_text(track_name(d, track))
                            .show_ui(ui, |ui| {
                                for t in d.view.tracks.iter().filter(|t| t.kind == Kind::Audio) {
                                    ui.selectable_value(track, t.id.clone(), &t.name);
                                }
                            });
                        ui.end_row();
                    });
                ui.add_space(6.);
                ui.label("Color");
                let palette = fl_palette();
                Grid::new("clip-props-palette")
                    .spacing(vec2(3., 3.))
                    .show(ui, |ui| {
                        for (i, c) in palette.iter().enumerate() {
                            let hex = format_hex_color(*c);
                            let sel = color.as_deref() == Some(hex.as_str());
                            let (r, resp) = ui.allocate_exact_size(vec2(16., 16.), Sense::click());
                            ui.painter().rect_filled(r, 2., *c);
                            if sel {
                                ui.painter().rect_stroke(
                                    r,
                                    2.,
                                    Stroke::new(2_f32, WHITE),
                                    StrokeKind::Inside,
                                );
                            }
                            if resp.clicked() {
                                *color = Some(hex);
                            }
                            if (i + 1).is_multiple_of(12) {
                                ui.end_row();
                            }
                        }
                    });
                if ui.button("Default color").clicked() {
                    *color = None;
                }

                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let cancel = ui.button("Cancel");
                        self.pages.probe("clip-props-cancel", cancel.rect.center());
                        if cancel.clicked() {
                            open = false;
                        }
                        let ok = ui.button("OK");
                        self.pages.probe("clip-props-ok", ok.rect.center());
                        if ok.clicked()
                            || (!ui.ctx().wants_keyboard_input()
                                && ui.input(|i| i.key_pressed(Key::Enter)))
                        {
                            save = true;
                            open = false;
                        }
                    });
                });
            });
        if modal.dismissed {
            open = false;
        }
        if save {
            self.commit_clip_props(d, props);
        } else if open {
            self.fl.playlist.props = Some(props);
        }
    }

    fn commit_clip_props(&mut self, d: &Pages, props: ClipProps) {
        let ClipProps {
            id,
            gain_db,
            pan_pct,
            pitch_semi,
            pitch_cents,
            reverse,
            orig_reverse,
            mute,
            start_beats,
            dur_beats,
            orig_start_beats,
            orig_dur_beats,
            color,
            track,
            ..
        } = props;
        let Some(a) = d.view.audio.iter().find(|a| a.id == id) else {
            return;
        };
        let Some(raw) = d.score["clips"].get(&id) else {
            return;
        };
        let mut edits = vec![];
        let new_gain = if gain_db <= -89.99 {
            0.0
        } else {
            10.0_f64.powf(gain_db / 20.0)
        };
        if (new_gain - a.gain).abs() > 1e-6 {
            if (new_gain - 1.0).abs() < 1e-6 {
                if raw.get("gain").is_some() {
                    edits.push(json!({"path":["clips",id,"gain"]}));
                }
            } else {
                edits.push(json!({"path":["clips",id,"gain"],"value":new_gain}));
            }
        }
        let new_pan = (pan_pct / 100.0).clamp(-1.0, 1.0);
        if (new_pan - a.pan).abs() > 1e-6 {
            if new_pan.abs() < 1e-6 {
                if raw.get("pan").is_some() {
                    edits.push(json!({"path":["clips",id,"pan"]}));
                }
            } else {
                edits.push(json!({"path":["clips",id,"pan"],"value":new_pan}));
            }
        }
        let mag_speed = 2.0_f64.powf(f64::from(pitch_semi * 100 + pitch_cents) / 1200.0);
        let new_speed = if reverse { -mag_speed } else { mag_speed };
        if (new_speed - a.speed).abs() > 1e-9 {
            if (new_speed - 1.0).abs() < 1e-9 {
                if raw.get("speed").is_some() {
                    edits.push(json!({"path":["clips",id,"speed"]}));
                }
            } else {
                edits.push(json!({"path":["clips",id,"speed"],"value":new_speed}));
            }
        }
        if reverse != orig_reverse {
            let src_len = audio_source_frames(d, a);
            let span_src = ((a.end.saturating_sub(a.start)) as f64
                * audio_src_rate(d, a).abs().max(1e-6))
            .round() as u64;
            let new_offset = if reverse {
                a.offset
                    .saturating_add(span_src.saturating_sub(1))
                    .min(src_len.saturating_sub(1))
            } else {
                a.offset.saturating_sub(span_src.saturating_sub(1))
            };
            if reverse {
                edits.push(json!({"path":["clips",id,"reverse"],"value":true}));
            } else if raw.get("reverse").is_some() {
                edits.push(json!({"path":["clips",id,"reverse"]}));
            }
            if new_offset != a.offset {
                if new_offset == 0 {
                    if raw.get("offset").is_some() {
                        edits.push(json!({"path":["clips",id,"offset"]}));
                    }
                } else {
                    edits.push(json!({"path":["clips",id,"offset"],"value":new_offset}));
                }
            }
        }
        if mute != a.mute {
            if mute {
                edits.push(json!({"path":["clips",id,"mute"],"value":true}));
            } else if raw.get("mute").is_some() {
                edits.push(json!({"path":["clips",id,"mute"]}));
            }
        }
        if (start_beats - orig_start_beats).abs() > 1e-6
            || (dur_beats - orig_dur_beats).abs() > 1e-6
        {
            let ns = frame_of(d, (start_beats.max(0.0) * PPQ as f64).round() as u64);
            let ne = frame_of(
                d,
                ((start_beats.max(0.0) + dur_beats.max(0.01)) * PPQ as f64).round() as u64,
            )
            .max(ns + 1);
            if ns != a.start || ne != a.end {
                edits.push(json!({"path":["clips",id,"span"],"frames":[ns, ne]}));
                clamp_audio_fades(raw, &id, ne - ns, &mut edits);
            }
        }
        if color != a.color {
            match color {
                Some(hex) => {
                    edits.push(json!({"path":["clips",id,"color"],"value":hex}));
                }
                None => {
                    if raw.get("color").is_some() {
                        edits.push(json!({"path":["clips",id,"color"]}));
                    }
                }
            }
        }
        if track != a.track {
            edits.push(json!({"path":["clips",id,"track"],"value":track}));
        }
        if !edits.is_empty() {
            self.playlist_send(d, vec![json!({"op":"arrange","edits":edits})]);
        }
    }

    /// Where rehearsals find a note of a clip's miniature. Outside tests it
    /// does nothing.
    fn mini_probe(&mut self, _clip: &str, _event: &str, _at: Pos2) {
        #[cfg(test)]
        self.pages.probe(&format!("mini-{_clip}-{_event}"), _at);
    }

    /// The name of a MIDI clip or audio take.
    fn pick_name(&self, d: &Pages, pick: &Pick) -> String {
        match pick {
            Pick::Midi(id) => clip_name(d, id),
            Pick::Audio(id) => d
                .view
                .audio
                .iter()
                .find(|a| a.id == *id)
                .map_or_else(|| id.clone(), |a| a.take.clone()),
        }
    }

    fn playlist_heads(&mut self, ui: &mut Ui, d: &Pages, v: &View) {
        let corner = Rect::from_min_max(v.body.min, v.heads.right_top());
        let p = ui.painter().with_clip_rect(v.heads);
        ui.painter().block(corner, 0, HEADER);
        ui.painter()
            .label(corner.center(), Align2::CENTER_CENTER, "Tracks", 13., QUIET);
        p.block(v.heads, 0, PANEL);
        p.rule(v.heads.right_top(), v.heads.right_bottom(), LINE);
        // Join each member to the parent's arrow. Draw the guides behind
        // the headers, including those that cross the viewport edge.
        let rows = &self.fl.playlist.rows;
        let left = v.heads.left() + 2. + if v.indent > 0. { FOLD } else { 0. };
        let guide = blend(PANEL, QUIET, 0.5);
        let mut drawn = BTreeSet::new();
        for (i, &index) in rows.indices.iter().enumerate().rev() {
            let t = &d.view.tracks[index];
            let Some(parent) = &t.parent else { continue };
            let x = left + t.depth as f32 * v.indent;
            let y = v.y(i as u16 + 1) + v.track_h / 2.;
            let branch = x - v.indent - FOLD / 2.;
            // A single vertical from the last direct child up to the bus.
            if drawn.insert(parent) {
                let top = v.y(rows.number[parent]) + v.track_h / 2.;
                p.rule(pos2(branch, top), pos2(branch, y), guide);
            }
            p.rule(pos2(branch, y), pos2(x, y), guide);
        }
        for n in v.tracks() {
            let Some(t) = self.fl.playlist.rows.track(d, n) else {
                break;
            };
            let id = t.id.as_str();
            let mut r = Rect::from_min_size(
                pos2(v.heads.left() + 2., v.y(n) + 1.),
                vec2(v.heads.width() - 4., v.track_h - 2.),
            );
            let shown = r.intersect(v.heads);
            if !shown.is_positive() {
                continue;
            }
            let head = ui.interact(
                shown,
                ui.id().with(("playlist-head", id)),
                Sense::click_and_drag(),
            );
            r.min.x = left + t.depth as f32 * v.indent;
            let color = track_color(t);
            let selected = self.fl.tracks.contains(id);
            let fill = blend(HEAD_FILL, color, if selected { 0.24 } else { 0.09 });
            p.rect_filled(
                r,
                3,
                if head.hovered() {
                    blend(fill, WHITE, 0.05)
                } else {
                    fill
                },
            );
            p.rect_filled(Rect::from_min_size(r.min, vec2(4., r.height())), 1, color);
            if selected {
                p.outline(r, 3, ACCENT.gamma_multiply(0.8));
            }
            if t.members > 0 {
                let center = pos2(r.left() - FOLD / 2., r.center().y);
                let arrow = Rect::from_center_size(center, Vec2::splat(FOLD - 2.));
                let fold = ui.interact(
                    arrow.intersect(v.heads),
                    ui.id().with(("playlist-fold", id)),
                    Sense::click(),
                );
                self.pages.probe(&format!("track-fold-{id}"), center);
                p.rect_filled(arrow, 3, PANEL);
                p.label(
                    center,
                    Align2::CENTER_CENTER,
                    if t.folded {
                        ph::CARET_RIGHT
                    } else {
                        ph::CARET_DOWN
                    },
                    15.,
                    if fold.hovered() { ACCENT } else { WHITE },
                );
                if fold.hovered() {
                    self.hint(if t.folded {
                        "Show member tracks"
                    } else {
                        "Fold member tracks"
                    });
                }
                if fold.clicked() {
                    self.fl_edit(json!({"op":"track","track":id,"folded":!t.folded}));
                }
                if t.folded {
                    let noun = if t.members == 1 { "track" } else { "tracks" };
                    p.label(
                        pos2(r.left() + 25., r.center().y + 9.),
                        Align2::LEFT_CENTER,
                        &format!("{} {noun}", t.members),
                        11.,
                        QUIET,
                    );
                }
            }
            let text_y = if t.instrument.is_some() || (t.folded && t.members > 0) {
                r.top() + 11.
            } else {
                r.center().y
            };
            let name = pos2(r.left() + 25., text_y);
            self.pages
                .probe(&format!("track-{id}"), name + vec2(24., 0.));
            p.label(
                pos2(r.left() + 15., text_y),
                Align2::CENTER_CENTER,
                browser::track_glyph(t.kind),
                13.,
                color,
            );
            p.with_clip_rect(Rect::from_min_max(r.min, pos2(r.right() - 54., r.bottom())))
                .label(
                    name,
                    Align2::LEFT_CENTER,
                    &t.name,
                    12.,
                    if t.heard { WHITE } else { QUIET },
                );

            if head.hovered() {
                self.hint(format!(
                    "{}   Click to select   Drag to move or drop on a bus   Right-click for menu",
                    t.name
                ));
            }
            if head.drag_started_by(PointerButton::Primary) {
                self.fl.playlist.header_drag = Some(id.into());
                self.playlist_pick_track(d, t, Modifiers::NONE);
            }
            if head.clicked() {
                self.playlist_pick_track(d, t, ui.input(|i| i.modifiers));
            } else if head.secondary_clicked() && !selected {
                self.playlist_pick_track(d, t, Modifiers::NONE);
            }
            head.context_menu(|ui| self.playlist_track_menu(ui, d, t));

            if let Some(inst) = &t.instrument {
                let label = Rect::from_min_max(
                    pos2(r.left() + 8., r.top() + 21.),
                    pos2(r.right() - 54., r.bottom() - 2.),
                )
                .intersect(v.heads);
                if label.is_positive() {
                    let button = ui.interact(
                        label,
                        ui.id().with(("playlist-instrument", id)),
                        Sense::click(),
                    );
                    self.pages
                        .probe(&format!("track-instrument-{id}"), label.center());
                    p.rect_filled(label, 3, Color32::from_black_alpha(54));
                    p.with_clip_rect(label).label(
                        label.left_center() + vec2(5., 0.),
                        Align2::LEFT_CENTER,
                        &inst.label,
                        11.,
                        if button.hovered() || inst.missing {
                            ACCENT
                        } else {
                            WHITE
                        },
                    );
                    if button.hovered() {
                        self.hint(format!("Open {}", inst.label));
                    }
                    if button.clicked() {
                        self.select_track(id);
                        self.open_instrument(id);
                    }
                }
            }
            let light = Rect::from_center_size(pos2(r.right() - 43., r.center().y), vec2(13., 13.));
            if v.heads.contains_rect(light) {
                let heard = !t.strip.mute && t.heard;
                let lit = Light::new(heard).probe(&format!("track-mute-{id}")).show(
                    ui,
                    ui.id().with(("playlist-mute", id)),
                    light,
                );
                if lit.response.hovered() {
                    let state = if t.strip.mute {
                        "Muted"
                    } else if !heard {
                        "Silenced by a solo"
                    } else {
                        "On"
                    };
                    self.hint(format!(
                        "{} - {state} · Click to mute, right-click to solo",
                        t.name
                    ));
                }
                if lit.response.clicked() {
                    self.fl_edit(json!({"op":"track","track":id,"mute":!t.strip.mute}));
                } else if lit.response.secondary_clicked() {
                    self.playlist_solo(d, id, false);
                }
            }
            let solo = Rect::from_center_size(pos2(r.right() - 24., r.center().y), vec2(17., 19.));
            if v.heads.contains_rect(solo) {
                let button = ui.interact(solo, ui.id().with(("playlist-solo", id)), Sense::click());
                self.pages.probe(&format!("track-solo-{id}"), solo.center());
                p.rect_filled(
                    solo,
                    3,
                    if t.solo {
                        ACCENT
                    } else if button.hovered() {
                        LINE
                    } else {
                        PANEL
                    },
                );
                p.label(
                    solo.center(),
                    Align2::CENTER_CENTER,
                    "S",
                    12.,
                    if t.solo { DARK } else { WHITE },
                );
                if button.hovered() {
                    self.hint("Solo   Ctrl+click to add or remove");
                }
                if button.clicked() {
                    self.playlist_solo(
                        d,
                        id,
                        ui.input(|i| i.modifiers.command || i.modifiers.ctrl),
                    );
                }
            }
            let meter =
                Rect::from_min_max(pos2(r.right() - 11., r.top() + 3.), r.max - vec2(3., 3.))
                    .intersect(v.heads);
            if meter.height() > 3. {
                crate::controls::Meter::new(self.fl_level_track(id))
                    .probe(&format!("playlist-meter-{id}"))
                    .show(ui, ui.id().with(("playlist-meter", id)), meter);
            }
        }
        let y = v.y(self.fl.playlist.rows.drop_area());
        if y < v.grid.bottom() {
            let area = Rect::from_min_max(pos2(v.heads.left(), y.max(v.grid.top())), v.grid.max);
            let p = ui.painter().with_clip_rect(area);
            p.block(area.intersect(v.heads), 0, rgb(0x191c21));
            let center = pos2(v.heads.center().x, y + v.track_h / 2.);
            p.label(
                pos2(v.grid.left() + 12., center.y),
                Align2::LEFT_CENTER,
                "Drop an instrument or sample here",
                13.,
                QUIET,
            );
            let plus = Rect::from_center_size(center, vec2(36., 26.));
            if area.contains_rect(plus) {
                ui.scope_builder(UiBuilder::new().max_rect(plus), |ui| {
                    let add = ui.menu_button(RichText::new(ph::PLUS).size(17.), |ui| {
                        self.playlist_add_menu(ui)
                    });
                    self.pages
                        .probe("playlist-add-track", add.response.rect.center());
                    if add.response.hovered() {
                        self.hint("Add track");
                    }
                });
            }
        }
        if self.fl.playlist.header_drag.is_some() {
            self.playlist_header_drag(ui, d, v, &p);
        }
    }

    /// A bus header takes a new last member. A gap lands before the
    /// next visible row, counted in the full tree without the dragged block.
    fn playlist_header_drag(&mut self, ui: &Ui, d: &Pages, v: &View, p: &Painter) {
        let (pointer, released) =
            ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_released()));
        let Some(id) = self.fl.playlist.header_drag.clone() else {
            return;
        };
        if released {
            self.fl.playlist.header_drag = None;
        }
        let Some(at) = pointer.filter(|&at| v.heads.contains(at)) else {
            return;
        };
        let rows = &self.fl.playlist.rows;
        let Some(&source) = rows.number.get(&id) else {
            return;
        };
        let Some(t) = rows.track(d, source) else {
            return;
        };
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        let n = v.track(at.y);
        let y = v.y(n);
        let offset = at.y - y;
        let middle = offset > EDGE && offset < v.track_h - EDGE;
        if n == source && middle {
            return;
        }
        let op = if let Some(bus) = rows.track(d, n).filter(|r| r.kind == Kind::Bus && middle) {
            let target =
                Rect::from_min_size(pos2(v.heads.left(), y), vec2(v.heads.width(), v.track_h));
            p.outline(target.shrink(1.), 3, ACCENT);
            self.hint(format!("Output to {}", bus.name));
            json!({"op":"track","track":id,"output":bus.id})
        } else {
            let gap = v.track(at.y + v.track_h / 2.).min(rows.drop_area());
            let before = rows.track(d, gap).map_or(d.view.tracks.len(), |r| r.index);
            let end = block_end(d, t);
            if (t.index..end).contains(&before) {
                return;
            }
            let to = if before >= end {
                before - (end - t.index)
            } else {
                before
            };
            let y = v.y(gap);
            p.line_segment(
                [pos2(v.heads.left(), y), pos2(v.heads.right(), y)],
                Stroke::new(2_f32, ACCENT),
            );
            self.hint(format!("Move {}", t.name));
            json!({"op":"move_track","track":id,"to":to})
        };
        if released {
            self.playlist_send(d, vec![op]);
        }
    }

    fn playlist_pick_track(&mut self, d: &Pages, t: &philoop::TrackView, mods: Modifiers) {
        self.fl.playlist.selected.clear();
        self.fl.tracks.remove("backing");
        let id = &t.id;
        if mods.shift {
            let rows = &self.fl.playlist.rows;
            let n = rows.number[id];
            let anchor = rows.number.get(&self.fl.track).copied().unwrap_or(n);
            let range = usize::from(anchor.min(n) - 1)..usize::from(anchor.max(n));
            self.fl.tracks.extend(
                rows.indices[range]
                    .iter()
                    .map(|&i| d.view.tracks[i].id.clone()),
            );
            self.fl.track = id.clone();
        } else if mods.command || mods.ctrl {
            if self.fl.tracks.contains(id) && self.fl.tracks.len() > 1 {
                self.fl.tracks.remove(id);
                if self.fl.track == *id {
                    self.fl.track = self.fl.tracks.first().unwrap().clone();
                }
            } else {
                self.fl.tracks.insert(id.clone());
                self.fl.track = id.clone();
            }
        } else {
            self.select_track(id);
            return;
        }
        self.focus(Focus::Track(self.fl.track.clone()));
    }

    fn playlist_solo(&mut self, d: &Pages, id: &str, additive: bool) {
        let sole = d.view.tracks.iter().filter(|t| t.solo).count() == 1
            && d.view.tracks.iter().any(|t| t.id == id && t.solo);
        let tracks: Vec<_> = if additive {
            d.view
                .tracks
                .iter()
                .filter(|t| t.solo != (t.id == id))
                .map(|t| t.id.as_str())
                .collect()
        } else if sole {
            vec![]
        } else {
            vec![id]
        };
        self.fl_edit(json!({"op":"solo","tracks":tracks}));
    }

    fn playlist_group_tracks(&mut self, d: &Pages) {
        let tracks: Vec<_> = d
            .view
            .tracks
            .iter()
            .filter(|t| self.fl.tracks.contains(&t.id))
            .map(|t| &t.id)
            .collect();
        if !tracks.is_empty() {
            self.playlist_send(d, vec![json!({"op":"group_tracks","tracks":tracks})]);
        }
    }

    fn playlist_move_track(&mut self, d: &Pages, t: &philoop::TrackView, down: bool) {
        let to = if down {
            t.index + 1
        } else {
            t.index.saturating_sub(1)
        };
        if to != t.index {
            self.playlist_send(d, vec![json!({"op":"move_track","track":t.id,"to":to})]);
        }
    }

    fn playlist_instrument_menu(&mut self, ui: &mut Ui, track: Option<&str>) {
        let sampler = ui.button("Sampler");
        self.pages
            .probe("track-menu-sampler", sampler.rect.center());
        if sampler.clicked() {
            self.load_track_instrument(track, None);
            ui.close_menu();
        }
        for (name, path) in self.fl.browser.pact_instruments() {
            if ui.button(name).clicked() {
                self.load_track_instrument(track, Some(path));
                ui.close_menu();
            }
        }
    }

    fn playlist_add_menu(&mut self, ui: &mut Ui) {
        ui.menu_button("Instrument track", |ui| {
            self.playlist_instrument_menu(ui, None)
        });
        for (kind, label) in [("audio", "Audio track"), ("bus", "Bus")] {
            let button = ui.button(label);
            self.pages
                .probe(&format!("track-menu-add-{kind}"), button.rect.center());
            if button.clicked() {
                self.fl_edit_later(json!({"op":"add_track","kind":kind}));
                ui.close_menu();
            }
        }
    }

    fn playlist_track_menu(&mut self, ui: &mut Ui, d: &Pages, t: &philoop::TrackView) {
        let id = &t.id;
        let rename = ui.add(Button::new("Rename & color").shortcut_text("F2"));
        self.pages.probe("track-menu-rename", rename.rect.center());
        if rename.clicked() {
            self.open_rename_color(
                RenameTarget::Track(id.clone()),
                t.name.clone(),
                t.strip.color.clone(),
            );
            ui.close_menu();
        }
        if t.kind == Kind::Instrument {
            let inst = ui.menu_button("Instrument", |ui| {
                self.playlist_instrument_menu(ui, Some(id))
            });
            self.pages
                .probe("track-menu-instrument", inst.response.rect.center());
        }
        self.save_instrument_item(ui, t, "track-menu-save-library");
        let output = ui.menu_button("Output", |ui| {
            let routes = philoop_music::mixer::Routes::read(&d.score);
            for (to, name) in std::iter::once(("backing", "Master")).chain(
                d.view
                    .tracks
                    .iter()
                    .filter(|b| b.kind == Kind::Bus)
                    .map(|b| (b.id.as_str(), b.name.as_str())),
            ) {
                let enabled = !routes.would_loop(id, to);
                let item = ui.add_enabled(enabled, Button::new(name).selected(t.output == to));
                self.pages
                    .probe(&format!("track-menu-output-{to}"), item.rect.center());
                if item.clicked() {
                    if t.output != to {
                        self.fl_edit(json!({"op":"track","track":id,"output":to}));
                    }
                    ui.close_menu();
                }
            }
            let new = ui.button("New bus…");
            self.pages.probe("track-menu-output-new", new.rect.center());
            if new.clicked() {
                self.playlist_send(d, vec![json!({"op":"group_tracks","tracks":[id]})]);
                ui.close_menu();
            }
        });
        self.pages
            .probe("track-menu-output", output.response.rect.center());
        let group = ui.add(Button::new("Group selected tracks").shortcut_text("Ctrl+G"));
        self.pages.probe("track-menu-group", group.rect.center());
        if group.clicked() {
            self.playlist_group_tracks(d);
            ui.close_menu();
        }
        ui.separator();
        ui.menu_button("Add track", |ui| self.playlist_add_menu(ui));
        for (key, label, shortcut, enabled) in [
            ("clone", "Clone track", "Ctrl+Shift+B", true),
            ("delete", "Delete track", "", true),
            ("up", "Move up", "Alt+Up", t.index > 0),
            (
                "down",
                "Move down",
                "Alt+Down",
                t.parent.is_some() || block_end(d, t) < d.view.tracks.len(),
            ),
        ] {
            let b = ui.add_enabled(enabled, Button::new(label).shortcut_text(shortcut));
            self.pages
                .probe(&format!("track-menu-{key}"), b.rect.center());
            if b.clicked() {
                match key {
                    "clone" => self.fl_edit(json!({"op":"clone_track","track":id})),
                    "delete" => self.fl_edit(json!({"op":"delete_track","track":id})),
                    _ => self.playlist_move_track(d, t, key == "down"),
                }
                ui.close_menu();
            }
        }
    }

    /// The ruler: bar numbers, the markers, the range and the
    /// song position. A click or a drag moves the song position, Ctrl+drag
    /// selects a range, a double-click or Ctrl+click clears it, and a
    /// right-click moves the playhead without altering the range and offers
    /// marker/space actions.
    fn playlist_ruler(&mut self, ui: &mut Ui, s: &Song, d: &Pages, v: &View) {
        let response = ui.interact(
            v.ruler,
            ui.id().with("playlist-ruler"),
            Sense::click_and_drag(),
        );
        let p = ui.painter().with_clip_rect(v.ruler);
        p.block(v.ruler, 0, HEADER);
        let numbers = Rect::from_min_max(
            pos2(v.ruler.left(), v.ruler.bottom() - NUMBERS),
            v.ruler.max,
        );
        let marks = Rect::from_min_max(v.ruler.min, pos2(v.ruler.right(), numbers.top()));
        p.rule(v.ruler.left_bottom(), v.ruler.right_bottom(), LINE);
        // Bar numbers, as many as fit, bold every four bars as in FL Studio.
        let bar = s.meter.bar();
        let every = spacing(s.meter, v.ppt, 26.).max(bar) / bar;
        let first = (v.tick(v.ruler.left()) / bar as f64).floor() as u64;
        let last = (v.tick(v.ruler.right()) / bar as f64).ceil() as u64 + 1;
        for i in first..=last {
            let x = v.x((i * bar) as f64);
            #[cfg(test)]
            self.pages
                .probe(&format!("bar-{}", i + 1), pos2(x, numbers.center().y));
            let tall = if i.is_multiple_of(every) { 7. } else { 3. };
            p.rule(
                pos2(x, numbers.bottom() - tall),
                pos2(x, numbers.bottom()),
                BAR_LINE,
            );
            if i.is_multiple_of(every) {
                let label = (i + 1).to_string();
                let at = pos2(x + 3., numbers.center().y - 1.);
                if (i + 1) % 4 == 1 && every < 4 {
                    p.bold(at, Align2::LEFT_CENTER, &label, 12., WHITE);
                } else {
                    p.label(at, Align2::LEFT_CENTER, &label, 11., QUIET);
                }
            }
        }
        // The range, during a Ctrl+drag the one it would make.
        let range = match &self.fl.playlist.drag {
            Some(Drag::Ruler {
                range: true,
                from,
                to,
                ..
            }) if from != to => Some([*from.min(to), *from.max(to)]),
            _ => self.range,
        };
        if let Some([a, b]) = range {
            let (a, b) = (v.x(tick_of(d, a)), v.x(tick_of(d, b)));
            p.block(
                Rect::from_min_max(pos2(a, numbers.top() + 2.), pos2(b, numbers.bottom())),
                0,
                ACCENT.gamma_multiply(0.35),
            );
            self.pages
                .probe("playlist-range", pos2((a + b) / 2., numbers.center().y));
        }
        // The markers. A click goes to one, a drag moves it and a right
        // click renames or deletes it.
        let unit = self.playlist_unit(s, v, ui.input(|i| i.modifiers.alt));
        let mut marker_menu = None;
        let press = ui.input(|i| i.pointer.press_origin());
        for m in &d.view.markers {
            let tick = match &self.fl.playlist.drag {
                Some(Drag::Marker { name, tick, .. }) if *name == m.name => *tick,
                _ => m.tick,
            };
            let x = v.x(tick as f64);
            p.rule(
                pos2(x, marks.top()),
                pos2(x, numbers.bottom()),
                MARKER.gamma_multiply(0.7),
            );
            let label = p.text(
                pos2(x + 3., marks.center().y),
                Align2::LEFT_CENTER,
                &m.name,
                FontId::proportional(11.),
                MARKER,
            );
            let area = Rect::from_min_max(
                pos2(x - 3., marks.top()),
                pos2(label.right() + 2., marks.bottom()),
            )
            .intersect(v.ruler);
            if !area.is_positive() {
                continue;
            }
            let r = ui.interact(
                area,
                ui.id().with(("playlist-marker", &m.name)),
                Sense::click_and_drag(),
            );
            self.pages
                .probe(&format!("marker-{}", m.name), area.center());
            if r.hovered() {
                self.hint(format!(
                    "{}   drag to move, right-click to rename or delete",
                    m.name
                ));
            }
            if r.clicked() {
                self.song_position(m.frame);
            }
            if r.drag_started() {
                self.fl.playlist.drag = Some(Drag::Marker {
                    name: m.name.clone(),
                    tick: m.tick,
                    from: m.tick,
                    press: press.map_or(x, |p| p.x),
                });
            }
            if r.dragged() || r.drag_stopped() {
                // It keeps where it was held, and lands on the nearest line.
                if let (
                    Some(Drag::Marker {
                        tick, from, press, ..
                    }),
                    Some(at),
                ) = (&mut self.fl.playlist.drag, r.interact_pointer_pos())
                {
                    let moved = v.tick(at.x) - v.tick(*press);
                    *tick = nearest(*from as f64 + moved, unit);
                }
            }
            if r.drag_stopped() {
                if let Some(Drag::Marker { name, tick, .. }) = self.fl.playlist.drag.take() {
                    if tick != m.tick {
                        self.fl_edit(json!({"op":"arrange","edits":[{"path":["playlist","markers",name],"value":tick}]}));
                    }
                }
            }
            r.context_menu(|ui| {
                let rename = ui.button("Rename…");
                self.pages.probe("marker-rename", rename.rect.center());
                if rename.clicked() {
                    marker_menu = Some((m.name.clone(), true, area.left_bottom()));
                    ui.close_menu();
                }
                let delete = ui.button("Delete");
                self.pages.probe("marker-delete", delete.rect.center());
                if delete.clicked() {
                    marker_menu = Some((m.name.clone(), false, area.left_bottom()));
                    ui.close_menu();
                }
            });
        }
        match marker_menu {
            Some((name, true, at)) => {
                self.fl.playlist.rename = Some(Rename {
                    text: name.clone(),
                    what: Named::Marker(name),
                    at,
                    focus: true,
                })
            }
            Some((name, false, _)) => {
                self.fl_edit(
                    json!({"op":"arrange","edits":[{"path":["playlist","markers",name]}]}),
                );
            }
            None => {}
        }
        // The song position.
        let x = v.x(tick_of(d, self.position));
        p.add(Shape::convex_polygon(
            vec![
                pos2(x - 5., numbers.top() + 3.),
                pos2(x + 5., numbers.top() + 3.),
                pos2(x, numbers.bottom() - 2.),
            ],
            ACCENT,
            Stroke::NONE,
        ));
        self.pages.probe("playhead", pos2(x, numbers.center().y));
        // Where the pointer puts the song position: on the nearest snap
        // line, held to the last frame there can be.
        let (mods, pointer, press) = ui.input(|i| {
            (
                i.modifiers,
                i.pointer.interact_pos(),
                i.pointer.press_origin(),
            )
        });
        let unit = self.playlist_unit(s, v, mods.alt);
        let frame = |x: f32| frame_of(d, nearest(v.tick(x), unit)).min(s.horizon.saturating_sub(1));
        if response.hovered() {
            self.hint("Click or drag to move the song position   Ctrl+drag selects a range   double-click clears it");
        }
        // While the song plays, FL Studio moves the song position as the
        // ruler is pressed, and the song follows the marker as it moves.
        if self.playing
            && !self.playing_file
            && !mods.command
            && self.fl.playlist.drag.is_none()
            && response.hovered()
            && ui.input(|i| i.pointer.primary_pressed())
        {
            if let Some(at) = press.or(pointer) {
                let to = frame(at.x);
                self.fl.playlist.drag = Some(Drag::Ruler {
                    range: false,
                    from: to,
                    to,
                    before: self.position,
                    live: true,
                });
                self.scrub(to);
            }
        }
        // That press already moved it. Its release moves nothing.
        let following = matches!(self.fl.playlist.drag, Some(Drag::Ruler { live: true, .. }));
        if response.double_clicked()
            || response.triple_clicked()
            || (response.clicked() && mods.command)
        {
            self.release_range();
        } else if response.clicked() && !following {
            if let Some(at) = response.interact_pointer_pos() {
                self.song_position(frame(at.x));
            }
        }
        if response.secondary_clicked() {
            if let Some(at) = pointer {
                self.fl.playlist.marker_at = Some(nearest(v.tick(at.x), unit));
                self.song_position(frame(at.x));
            }
        }
        let mut add = false;
        let mut clear_sel = false;
        let mut space_op: Option<&'static str> = None;
        let has_range = self.range.is_some();
        response.context_menu(|ui| {
            let item = ui.add(Button::new("Add marker").shortcut_text("Alt+T"));
            self.pages.probe("ruler-add-marker", item.rect.center());
            if item.clicked() {
                add = true;
                ui.close_menu();
            }
            if has_range {
                ui.separator();
                if ui.button("Clear time selection").clicked() {
                    clear_sel = true;
                    ui.close_menu();
                }
                if ui
                    .add(Button::new("Insert space").shortcut_text("Ctrl+Ins"))
                    .clicked()
                {
                    space_op = Some("ins");
                    ui.close_menu();
                }
                if ui
                    .add(Button::new("Delete space").shortcut_text("Ctrl+Del"))
                    .clicked()
                {
                    space_op = Some("del");
                    ui.close_menu();
                }
            }
        });
        if add {
            let tick = self
                .fl
                .playlist
                .marker_at
                .take()
                .unwrap_or_else(|| self.position_tick(d));
            self.playlist_marker(d, tick);
        }
        if clear_sel {
            self.release_range();
        }
        if let (Some(op), Some([a, b])) = (space_op, self.range) {
            if op == "ins" {
                self.playlist_insert_space(d, a, b, false);
            } else {
                self.playlist_delete_space(d, a, b);
            }
        }
        if following {
            // Each step of the pointer moves the playing song, and letting
            // go leaves it playing from there.
            let down = ui.input(|i| i.pointer.primary_down());
            let mut step = None;
            if let (true, Some(at), Some(Drag::Ruler { to, .. })) =
                (down, pointer, &mut self.fl.playlist.drag)
            {
                let next = frame(at.x);
                if next != *to {
                    *to = next;
                    step = Some(next);
                }
            }
            if let Some(to) = step {
                self.scrub(to);
            }
            if !down {
                self.fl.playlist.drag = None;
            }
            return;
        }
        if response.drag_started() {
            let from = frame(press.or(pointer).map_or(v.ruler.left(), |p| p.x));
            self.fl.playlist.drag = Some(Drag::Ruler {
                range: mods.command,
                from,
                to: from,
                before: self.position,
                live: false,
            });
        }
        if response.dragged() || response.drag_stopped() {
            let to = pointer.map(|at| frame(at.x));
            let live = match (&mut self.fl.playlist.drag, to) {
                (Some(Drag::Ruler { range, to: end, .. }), Some(to)) => {
                    *end = to;
                    (!*range).then_some(to)
                }
                _ => None,
            };
            // While stopped the playhead follows a plain drag.
            if let Some(to) = live.filter(|_| !self.playing) {
                self.position = self.in_range(to);
            }
        }
        if response.drag_stopped() {
            if let Some(Drag::Ruler {
                range, from, to, ..
            }) = self.fl.playlist.drag.take()
            {
                if !range {
                    self.song_position(to);
                } else if from != to {
                    // The range is what a request to the agent is about.
                    self.set_range(Some([from.min(to), from.max(to)]));
                    self.focus(Focus::None);
                }
            }
        }
    }

    /// Moves the playing song to `to` as the ruler is pressed or dragged.
    /// The playhead shows there before the move is heard.
    fn scrub(&mut self, to: u64) {
        let at = self.in_range(to);
        self.song_position(to);
        self.position = at;
    }

    /// Clears the range and plays on through the whole song, as a
    /// double-click on FL Studio's ruler does. Like a click on the ruler,
    /// the new start takes over from one still being prepared.
    fn release_range(&mut self) {
        if !self.playing || self.playing_file {
            return self.set_range(None);
        }
        let had = self.range.is_some() || !self.order.is_empty();
        self.order.clear();
        self.range = None;
        if had {
            self.jump(self.position, true);
        }
    }

    /// A marker named as FL Studio numbers them, at a tick.
    fn playlist_marker(&mut self, d: &Pages, tick: u64) {
        let name = (1..)
            .map(|n| format!("Marker {n}"))
            .find(|n| !d.playlist.markers.contains_key(n))
            .unwrap();
        self.fl_edit(
            json!({"op":"arrange","edits":[{"path":["playlist","markers",name],"value":tick}]}),
        );
    }

    /// FL Studio's scroll bars: time along the top, the tracks down the
    /// right. Scrolling right keeps finding empty bars, up to the last
    /// frame there can be.
    fn playlist_scrollbars(&mut self, ui: &mut Ui, s: &Song, d: &Pages, v: &View) {
        let p = ui.painter();
        let shown = f64::from(v.grid.width()) / v.ppt;
        let extent = tick_of(d, s.room).max(v.scroll + shown * 1.5).max(1.);
        let w = f64::from(v.hbar.width());
        let left = v.hbar.left() + (v.scroll / extent * w) as f32;
        let thumb = Rect::from_min_max(
            pos2(left, v.hbar.top() + 1.),
            pos2(
                (left + (shown / extent * w) as f32)
                    .max(left + 18.)
                    .min(v.hbar.right()),
                v.hbar.bottom() - 1.,
            ),
        );
        p.with_clip_rect(v.hbar).block(v.hbar, 0, rgb(0x17181b));
        let grab = ui.interact(thumb, ui.id().with("playlist-hthumb"), Sense::drag());
        p.with_clip_rect(v.hbar).block(
            thumb,
            3,
            if grab.hovered() || grab.dragged() {
                QUIET
            } else {
                LINE
            },
        );
        if grab.dragged() {
            self.fl.playlist.scroll += f64::from(grab.drag_delta().x) / w * extent;
        }
        let tracks = f32::from(self.fl.playlist.rows.drop_area()) * v.track_h;
        let h = v.vbar.height();
        let top = v.vbar.top() + v.top / tracks * h;
        let thumb = Rect::from_min_max(
            pos2(v.vbar.left() + 1., top),
            pos2(
                v.vbar.right() - 1.,
                (top + v.grid.height() / tracks * h)
                    .max(top + 18.)
                    .min(v.vbar.bottom()),
            ),
        );
        p.with_clip_rect(v.vbar).block(v.vbar, 0, rgb(0x17181b));
        let grab = ui.interact(thumb, ui.id().with("playlist-vthumb"), Sense::drag());
        self.pages.probe("playlist-vthumb", thumb.center());
        p.with_clip_rect(v.vbar).block(
            thumb,
            3,
            if grab.hovered() || grab.dragged() {
                QUIET
            } else {
                LINE
            },
        );
        if grab.dragged() {
            self.fl.playlist.top += grab.drag_delta().y / h * tracks;
        }
    }

    /// The wheel scrolls the tracks, Shift+wheel scrolls time (or reorders
    /// the hovered track over track headers), and Ctrl+wheel zooms time
    /// around the pointer, as in FL Studio.
    fn playlist_wheel(&mut self, ui: &Ui, _s: &Song, d: &Pages, v: &View) {
        let (at, wheel, raw_wheel, zoom, shift) = ui.input(|i| {
            let shift = i.modifiers.shift
                || i.events.iter().any(|e| {
                    matches!(
                        e,
                        eframe::egui::Event::MouseWheel { modifiers, .. } if modifiers.shift
                    )
                });
            (
                i.pointer.hover_pos(),
                i.smooth_scroll_delta,
                i.raw_scroll_delta,
                i.zoom_delta(),
                shift,
            )
        });
        let Some(at) = at else {
            return;
        };
        // Shift+wheel over track header reorders that track up/down.
        if shift && ui.rect_contains_pointer(v.heads) && raw_wheel != Vec2::ZERO {
            let dir = if raw_wheel.y != 0. {
                raw_wheel.y
            } else {
                raw_wheel.x
            };
            if dir != 0. {
                if let Some(t) = self.fl.playlist.rows.track(d, v.track(at.y)) {
                    self.select_track(&t.id);
                    self.playlist_move_track(d, t, dir < 0.);
                }
                return;
            }
        }
        let st = &mut self.fl.playlist;
        let tracks = ui.rect_contains_pointer(v.grid) || ui.rect_contains_pointer(v.heads);
        let time = ui.rect_contains_pointer(v.grid) || ui.rect_contains_pointer(v.ruler);
        if zoom != 1. && time {
            let tick = v.tick(at.x);
            st.zoom = (st.zoom * f64::from(zoom)).clamp(ZOOM_MIN, ZOOM_MAX);
            let ppt = st.zoom / PPQ as f64;
            st.scroll = (tick - f64::from(at.x - v.grid.left()) / ppt).max(0.);
        }
        if tracks {
            st.top -= wheel.y;
        }
        if time {
            st.scroll = (st.scroll - f64::from(wheel.x) / v.ppt).max(0.);
        }
    }

    /// The Playlist's own keys while it has focus: tools, clipboard, groups,
    /// merge, duplicate, nudge, audio pitch/reverse, space insert/delete,
    /// track reorder/clone, zoom presets and markers.
    fn playlist_keys(&mut self, ui: &Ui, bar: &TitleBar, s: &Song, d: &Pages, v: &View) {
        if !bar.focused()
            || self.editing_paused()
            || ui.ctx().wants_keyboard_input()
            || self.fl.playlist.rename.is_some()
            || self.fl.playlist.props.is_some()
            || self.fl.rename.target.is_some()
            || self.fl.save_plugin_prompt.is_some()
        {
            return;
        }
        let pressed = |key: Key, held: fn(Modifiers) -> bool| {
            ui.input(|i| {
                i.events.iter().any(|e| {
                    matches!(e, eframe::egui::Event::Key {
                        key: k,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if *k == key && held(*modifiers))
                })
            })
        };
        let plain: fn(Modifiers) -> bool = |m| !m.command && !m.ctrl && !m.shift && !m.alt;
        let shift_only: fn(Modifiers) -> bool = |m| m.shift && !m.command && !m.ctrl && !m.alt;
        let cmd_only: fn(Modifiers) -> bool = |m| (m.command || m.ctrl) && !m.shift && !m.alt;
        let alt_only: fn(Modifiers) -> bool = |m| m.alt && !m.command && !m.ctrl && !m.shift;
        let cmd_shift: fn(Modifiers) -> bool = |m| (m.command || m.ctrl) && m.shift && !m.alt;
        let cmd_alt: fn(Modifiers) -> bool = |m| (m.command || m.ctrl) && m.alt && !m.shift;
        let shift_alt: fn(Modifiers) -> bool = |m| m.shift && m.alt && !m.command && !m.ctrl;

        // Tool hotkeys (P, B, D, T, S, C, E, Z, Y).
        if let Some(tool) = Tool::ALL.into_iter().find(|t| pressed(t.key(), plain)) {
            self.fl.playlist.tool = tool;
        }
        // Delete selected clips (with groups).
        if pressed(Key::Delete, plain) && !self.fl.playlist.selected.is_empty() {
            let picks = self.expand_groups(d, self.fl.playlist.selected.iter().cloned());
            self.playlist_delete(d, picks);
        }
        // Audio clip quick actions: 9 reverse, 7 pitch -1st, 8 pitch +1st.
        if pressed(Key::Num9, plain) {
            let picks = self.expand_groups(d, self.fl.playlist.selected.iter().cloned());
            let ops: Vec<Value> = picks
                .iter()
                .filter_map(|p| match p {
                    Pick::Audio(id) => audio_reverse_op(d, id),
                    Pick::Midi(_) => None,
                })
                .collect();
            self.playlist_send(d, ops);
        }
        if pressed(Key::Num7, plain) || pressed(Key::Num8, plain) {
            let delta = if pressed(Key::Num8, plain) { 1 } else { -1 };
            let picks = self.expand_groups(d, self.fl.playlist.selected.iter().cloned());
            let ops: Vec<Value> = picks
                .iter()
                .filter_map(|p| match p {
                    Pick::Audio(id) => audio_pitch_op(d, id, delta),
                    Pick::Midi(_) => None,
                })
                .collect();
            self.playlist_send(d, ops);
        }
        // Horizontal zoom: PgUp / PgDn and Shift+1..Shift+5.
        if pressed(Key::PageUp, plain) {
            self.playlist_zoom_center(v, 1.5);
        }
        if pressed(Key::PageDown, plain) {
            self.playlist_zoom_center(v, 1.0 / 1.5);
        }
        if pressed(Key::Num1, shift_only) {
            self.fl.playlist.zoom = 128.;
        } else if pressed(Key::Num2, shift_only) {
            self.fl.playlist.zoom = 48.;
        } else if pressed(Key::Num3, shift_only) {
            self.fl.playlist.zoom = ZOOM;
        } else if pressed(Key::Num4, shift_only) {
            self.playlist_zoom_fit(s, d, v, false);
        } else if pressed(Key::Num5, shift_only) {
            self.playlist_zoom_fit(s, d, v, true);
        }
        // Selection operations: Ctrl+A, Esc, Shift+I, Shift+C.
        if pressed(Key::A, cmd_only) {
            let mut all = BTreeSet::new();
            all.extend(d.view.clips.iter().map(|c| Pick::Midi(c.id.clone())));
            all.extend(d.view.audio.iter().map(|a| Pick::Audio(a.id.clone())));
            self.playlist_select(d, all);
        }
        if pressed(Key::Escape, plain) {
            self.playlist_select(d, BTreeSet::new());
        }
        if pressed(Key::I, shift_only) {
            let cur = &self.fl.playlist.selected;
            let mut inv = BTreeSet::new();
            for c in &d.view.clips {
                let p = Pick::Midi(c.id.clone());
                if !cur.contains(&p) {
                    inv.insert(p);
                }
            }
            for a in &d.view.audio {
                let p = Pick::Audio(a.id.clone());
                if !cur.contains(&p) {
                    inv.insert(p);
                }
            }
            self.playlist_select(d, inv);
        }
        if pressed(Key::C, shift_only) {
            self.playlist_select_by_source(d);
        }
        if pressed(Key::B, cmd_only) || pressed(Key::D, cmd_only) {
            self.playlist_duplicate(d, false);
        }
        if pressed(Key::D, cmd_alt) {
            self.playlist_duplicate(d, true);
        }
        let copy_ev = ui.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, eframe::egui::Event::Copy))
        });
        let cut_ev = ui.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, eframe::egui::Event::Cut))
        });
        let paste_ev = ui.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, eframe::egui::Event::Paste(_)))
        });
        if pressed(Key::C, cmd_only) || copy_ev {
            self.playlist_copy(d);
        }
        if pressed(Key::X, cmd_only) || cut_ev {
            self.playlist_cut(d);
        }
        // Some platforms deliver the clipboard event without a Key event.
        let unlink =
            pressed(Key::V, cmd_shift) || (paste_ev && ui.input(|i| cmd_shift(i.modifiers)));
        if !unlink && (pressed(Key::V, cmd_only) || paste_ev) {
            self.playlist_paste(d);
        }
        // Groups: Shift+G, Alt+G, Shift+Alt+G.
        if pressed(Key::G, shift_only) {
            self.playlist_group(d, true);
        }
        if pressed(Key::G, alt_only) {
            self.playlist_group(d, false);
        }
        if pressed(Key::G, shift_alt) {
            self.fl.playlist.groups_enabled = !self.fl.playlist.groups_enabled;
            self.status = if self.fl.playlist.groups_enabled {
                "Clip groups enabled".into()
            } else {
                "Clip groups disabled".into()
            };
        }
        if pressed(Key::G, cmd_only) {
            self.playlist_group_tracks(d);
        }
        if pressed(Key::J, cmd_only) {
            self.playlist_merge(d);
        }
        if unlink {
            self.playlist_unlink(d);
        }
        // Mute / Unmute selected clips: Alt+M / Shift+Alt+M.
        if pressed(Key::M, alt_only) {
            self.playlist_mute_selected(d, true);
        }
        if pressed(Key::M, shift_alt) {
            self.playlist_mute_selected(d, false);
        }
        // Nudge selected clips by one snap step: Shift+Left / Shift+Right.
        if pressed(Key::ArrowLeft, shift_only) || pressed(Key::ArrowRight, shift_only) {
            let step = self.playlist_unit(s, v, false).unwrap_or(STEP) as i64;
            let delta = if pressed(Key::ArrowRight, shift_only) {
                step
            } else {
                -step
            };
            self.playlist_nudge(d, delta);
        }
        // Loop Selection and Ctrl+Enter both set the ruler range in frames.
        if pressed(Key::L, cmd_only) || pressed(Key::Enter, cmd_only) {
            let mut min_f = u64::MAX;
            let mut max_f = 0u64;
            for pick in &self.fl.playlist.selected {
                match pick {
                    Pick::Midi(id) => {
                        if let Some(&[a, b]) = d.view.bounds.get(id) {
                            min_f = min_f.min(a);
                            max_f = max_f.max(b);
                        }
                    }
                    Pick::Audio(id) => {
                        if let Some(a) = d.view.audio.iter().find(|a| a.id == *id) {
                            min_f = min_f.min(a.start);
                            max_f = max_f.max(a.end);
                        }
                    }
                }
            }
            if min_f < max_f {
                self.set_range(Some([min_f, max_f]));
            }
        }
        // Shift time selection (or seek bar): Ctrl+Left / Ctrl+Right.
        if pressed(Key::ArrowLeft, cmd_only) || pressed(Key::ArrowRight, cmd_only) {
            let forward = pressed(Key::ArrowRight, cmd_only);
            if let Some([a, b]) = self.range {
                let ta = tick_of(d, a);
                let tb = tick_of(d, b);
                let len = (tb - ta).max(STEP as f64);
                let (na, nb) = if forward {
                    (tb, tb + len)
                } else {
                    let s0 = (ta - len).max(0.);
                    (s0, s0 + len)
                };
                let fa = frame_of(d, na.round() as u64).min(s.horizon.saturating_sub(1));
                let fb = frame_of(d, nb.round() as u64).min(s.horizon.saturating_sub(1));
                if fa < fb {
                    self.set_range(Some([fa, fb]));
                }
            } else {
                let cur = self.position_tick(d);
                let bar = s.meter.bar();
                let next_tick = if forward {
                    cur.saturating_add(bar)
                } else {
                    cur.saturating_sub(bar)
                };
                let f = frame_of(d, next_tick).min(s.horizon.saturating_sub(1));
                self.song_position(f);
            }
        }
        // Insert space (Ctrl+Ins), Slice & insert space (Ctrl+Alt+Ins), Delete space (Ctrl+Del).
        if pressed(Key::Insert, cmd_only) {
            if let Some([a, b]) = self.range {
                self.playlist_insert_space(d, a, b, false);
            }
        }
        if pressed(Key::Insert, cmd_alt) {
            if let Some([a, b]) = self.range {
                self.playlist_insert_space(d, a, b, true);
            }
        }
        if pressed(Key::Delete, cmd_only) {
            if let Some([a, b]) = self.range {
                self.playlist_delete_space(d, a, b);
            }
        }
        // Marker at playhead (or time selection start): Alt+T.
        if pressed(Key::T, alt_only) {
            let tick = self.range.map_or_else(
                || self.position_tick(d),
                |[a, _]| tick_of(d, a).round() as u64,
            );
            self.playlist_marker(d, tick);
        }
        // Reorder selected track (Alt+Up / Alt+Down) and Clone track (Ctrl+Shift+B).
        if let Some(t) = d.view.tracks.iter().find(|t| t.id == self.fl.track) {
            if pressed(Key::ArrowUp, alt_only) || pressed(Key::ArrowDown, alt_only) {
                self.playlist_move_track(d, t, pressed(Key::ArrowDown, alt_only));
            }
            if pressed(Key::B, cmd_shift) {
                self.fl_edit(json!({"op":"clone_track","track":t.id}));
            }
        }
    }

    /// The name being typed for a marker or a clip. Enter renames, and
    /// Esc or a click elsewhere leaves the name.
    fn playlist_rename(&mut self, ui: &Ui, d: &Pages) {
        let Some(mut rename) = self.fl.playlist.rename.take() else {
            return;
        };
        let mut done = None;
        Area::new(ui.id().with("playlist-rename"))
            .order(Order::Foreground)
            .fixed_pos(rename.at)
            .show(ui.ctx(), |ui| {
                Frame::popup(ui.style()).show(ui, |ui| {
                    let field = ui.add(TextEdit::singleline(&mut rename.text).desired_width(150.));
                    self.pages.probe("playlist-rename", field.rect.center());
                    if rename.focus {
                        field.request_focus();
                        rename.focus = false;
                    } else if field.lost_focus() {
                        done = Some(ui.input(|i| i.key_pressed(Key::Enter)));
                    }
                });
            });
        match done {
            None => self.fl.playlist.rename = Some(rename),
            Some(false) => {}
            Some(true) => {
                let text = rename.text.trim().to_owned();
                match rename.what {
                    Named::Marker(old) => {
                        let Some(&tick) = d.playlist.markers.get(&old) else {
                            return;
                        };
                        if text.is_empty() || text == old {
                            return;
                        }
                        if d.playlist.markers.contains_key(&text) {
                            self.status = format!("A marker is already named {text}.");
                            return;
                        }
                        self.fl_edit(json!({"op":"arrange","edits":[
                            {"path":["playlist","markers",old]},
                            {"path":["playlist","markers",text],"value":tick}
                        ]}));
                    }
                    Named::Clip(id) => {
                        if !text.is_empty() && text != clip_name(d, &id) {
                            self.fl_edit(json!({"op":"clip","clip":id,"name":text}));
                        }
                    }
                }
            }
        }
    }

    fn playlist_refuse(&mut self, message: &'static str) {
        self.status = message.into();
        self.hint(message);
        self.fl.playlist.refusal = Some((message, std::time::Instant::now()));
    }

    /// A wrong-kind drop still reaches the Playlist to explain the refusal.
    pub(super) fn playlist_accepts_drop(&self, d: &Pages, item: &browser::Item, at: Pos2) -> bool {
        let v = &self.fl.playlist.view;
        match item {
            browser::Item::Effect(_) | browser::Item::PactEffect(_) => {
                v.heads.contains(at) && self.fl.playlist.rows.track(d, v.track(at.y)).is_some()
            }
            _ => v.grid.contains(at) || v.heads.contains(at),
        }
    }

    /// Both the browser and file manager use the same targets, snapping
    /// and replacement rules.
    pub(super) fn playlist_load(&mut self, s: &Song, d: &Pages, item: browser::Item, at: Pos2) {
        use browser::Item as Load;
        let v = self.fl.playlist.view;
        let header = v.heads.contains(at);
        let track = self.fl.playlist.rows.track(d, v.track(at.y));
        match item {
            Load::Sampler | Load::PactInstrument(_) => {
                if track.is_some_and(|t| t.kind != Kind::Instrument) {
                    self.playlist_refuse("Instruments go on instrument tracks");
                    return;
                }
                let path = if let Load::PactInstrument(path) = item {
                    Some(path)
                } else {
                    None
                };
                self.load_track_instrument(track.map(|t| t.id.as_str()), path);
            }
            Load::Sample(path) => {
                if let Some(t) = track.filter(|t| t.kind == Kind::Instrument && header) {
                    self.load_track_sample(d, &t.id, path);
                    return;
                }
                if track.is_some_and(|t| t.kind != Kind::Audio) {
                    self.playlist_refuse("Audio clips go on audio tracks");
                    return;
                }
                let start = if header {
                    self.position
                } else {
                    let unit = self.playlist_unit(s, &v, self.ctx.input(|i| i.modifiers.alt));
                    frame_of(d, floor(v.tick(at.x), unit))
                };
                let mut cmd = json!({"op":"import","path":path,"start":start});
                if let Some(t) = track {
                    cmd["track"] = json!(t.id);
                }
                self.fl_edit_later(cmd);
            }
            fx @ (Load::Effect(_) | Load::PactEffect(_)) => {
                if let Some(t) = track.filter(|_| header) {
                    self.load_track_effect(d, &t.id, None, fx);
                }
            }
            _ => {}
        }
    }

    /// Multiple files start on successive rows. Below the last row each
    /// import creates its own track.
    pub(super) fn playlist_drop(
        &mut self,
        s: &Song,
        d: &Pages,
        files: Vec<PathBuf>,
        at: Option<Pos2>,
    ) {
        let Some(at) = at else { return };
        let v = self.fl.playlist.view;
        if !v.grid.contains(at) && !v.heads.contains(at) {
            return;
        }
        for (index, path) in files.into_iter().enumerate() {
            let Some(item) = browser::Item::from_file(path) else {
                self.playlist_refuse("Drop a WAV, AIFF or PACT file here");
                continue;
            };
            self.playlist_load(s, d, item, at + vec2(0., index as f32 * v.track_h));
        }
    }
}

/// A copy of an audio clip on a Playlist track from a frame, returning the
/// new clip ID and its `arrange` op.
fn audio_copy_with_id(
    d: &Pages,
    id: &str,
    track: &str,
    start: u64,
    taken: &mut BTreeSet<String>,
) -> Option<(String, Value)> {
    let clips = d.score["clips"].as_object()?;
    let a = d.view.audio.iter().find(|a| a.id == id)?;
    let mut clip = clips.get(id)?.clone();
    let copy = fresh_audio_id(d, id, taken);
    clip["span"] = json!([start, start + (a.end - a.start)]);
    if let Some(obj) = clip.as_object_mut() {
        obj.remove("group");
        obj.insert("track".into(), json!(track));
    }
    Some((
        copy.clone(),
        json!({"op":"arrange","edits":[{"path":["clips",copy],"value":clip}]}),
    ))
}

/// An audio clip moved to another Playlist track, to another start frame
/// keeping its length, or both, as `arrange` does it.
fn audio_move(d: &Pages, id: &str, track: Option<&str>, start: Option<u64>) -> Option<Value> {
    let a = d.view.audio.iter().find(|a| a.id == id)?;
    let mut edits = vec![];
    if let Some(start) = start.filter(|f| *f != a.start) {
        edits.push(json!({"path":["clips",id,"span"],"frames":[start, start + (a.end - a.start)]}));
    }
    if let Some(track) = track.filter(|n| *n != a.track) {
        edits.push(json!({"path":["clips",id,"track"],"value":track}));
    }
    (!edits.is_empty()).then(|| json!({"op":"arrange","edits":edits}))
}

#[cfg(test)]
impl Studio {
    /// Where a tick on a Playlist track shows, at the middle of the track,
    /// as last drawn.
    pub(crate) fn playlist_spot(&self, track: u16, tick: f64) -> Pos2 {
        let v = &self.fl.playlist.view;
        pos2(v.x(tick), v.y(track) + v.track_h / 2.)
    }
    /// Where a tick shows on the ruler's bar numbers.
    pub(crate) fn playlist_ruler_spot(&self, tick: f64) -> Pos2 {
        let v = &self.fl.playlist.view;
        pos2(v.x(tick), v.ruler.bottom() - NUMBERS / 2.)
    }
    /// The Playlist's tool and snap, by name.
    pub(crate) fn playlist_mode(&self) -> (&'static str, &'static str) {
        (self.fl.playlist.tool.name(), self.fl.playlist.snap.name())
    }
    /// The picked clips, by ID.
    pub(crate) fn playlist_picked(&self) -> Vec<String> {
        self.fl
            .playlist
            .selected
            .iter()
            .map(|p| match p {
                Pick::Midi(id) | Pick::Audio(id) => id.clone(),
            })
            .collect()
    }
    /// Points per quarter note, and the tick at the grid's left edge.
    pub(crate) fn playlist_zoom(&self) -> (f64, f64) {
        (self.fl.playlist.zoom, self.fl.playlist.scroll)
    }
    /// Whether Clip groups (`Shift+Alt+G`) are currently enabled.
    pub(crate) fn playlist_groups_enabled(&self) -> bool {
        self.fl.playlist.groups_enabled
    }
    /// The text a rename field holds (inline or shared Rename & color dialog),
    /// for a rehearsal to type.
    pub(crate) fn playlist_typing(&mut self) -> Option<&mut String> {
        if let Some(r) = &mut self.fl.playlist.rename {
            Some(&mut r.text)
        } else if self.fl.rename.target.is_some() {
            Some(&mut self.fl.rename.text)
        } else {
            None
        }
    }
    /// Whether the Clip properties dialog is open.
    pub(crate) fn playlist_props_open(&self) -> bool {
        self.fl.playlist.props.is_some()
    }
    /// Sets the numeric fields of an open audio Clip properties dialog for rehearsals.
    pub(crate) fn playlist_set_audio_props(
        &mut self,
        gain_db: f64,
        pan_pct: f64,
        pitch_semi: i32,
        pitch_cents: i32,
    ) {
        if let Some(ClipProps {
            gain_db: g,
            pan_pct: p,
            pitch_semi: s,
            pitch_cents: c,
            ..
        }) = &mut self.fl.playlist.props
        {
            *g = gain_db;
            *p = pan_pct;
            *s = pitch_semi;
            *c = pitch_cents;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_spacings_follow_the_meter() {
        let meter = |b, u| Meter::try_from([b, u]).unwrap();
        assert_eq!(
            &spacings(meter(4, 4))[..6],
            [240, 480, 960, 1920, 3840, 7680]
        );
        assert_eq!(&spacings(meter(3, 4))[..5], [240, 480, 960, 2880, 5760]);
        assert_eq!(&spacings(meter(6, 8))[..5], [240, 480, 1440, 2880, 5760]);
        // Line snap follows the finest lines at least eight points apart.
        assert_eq!(spacing(meter(4, 4), 12. / 960., GAP), 960);
        assert_eq!(spacing(meter(4, 4), 48. / 960., GAP), 240);
        assert_eq!(spacing(meter(4, 4), 1. / 960., GAP), 7680);
    }

    #[test]
    fn a_click_snaps_into_its_cell_and_a_drag_to_the_nearest_line() {
        assert_eq!(floor(1919.4, Some(960)), 960);
        // A point drawn on a line stays on it despite rounding.
        assert_eq!(floor(1919.7, Some(960)), 1920);
        assert_eq!(nearest(1440., Some(960)), 1920);
        assert_eq!(nearest(1439., Some(960)), 960);
        assert_eq!(floor(-3., Some(960)), 0);
        assert_eq!(floor(1234.6, None), 1235);
    }

    #[test]
    fn paint_puts_copies_back_to_back_towards_the_pointer() {
        assert_eq!(painted(3840, 3840, 3839.), [3840, 0]);
        assert_eq!(painted(3840, 3840, 11520.), [3840, 7680, 11520]);
        assert_eq!(painted(7680, 3840, 0.), [7680, 3840, 0]);
        assert_eq!(painted(3840, 3840, 3000.), [3840, 0]);
    }

    #[test]
    fn positions_read_as_bar_beat_and_step() {
        let meter = Meter::default();
        assert_eq!(when(meter, 0.), "1:1:01");
        assert_eq!(when(meter, 3840. + 960. * 2. + 240. * 3.), "2:3:04");
    }

    #[test]
    fn segment_rect_intersection_finds_cut_position() {
        let r = Rect::from_min_max(pos2(100., 50.), pos2(200., 100.));
        assert_eq!(
            segment_rect_x(pos2(140., 10.), pos2(140., 140.), r),
            Some(140.)
        );
        assert_eq!(segment_rect_x(pos2(50., 10.), pos2(50., 140.), r), None);
        assert_eq!(
            segment_rect_x(pos2(100., 50.), pos2(200., 100.), r),
            Some(150.)
        );
    }
}
