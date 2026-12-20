//! The Channel rack (F6), FL Studio's channels with their steps. Each row
//! has, from the left, the mute light, the pan and volume knobs, the mixer
//! track selector ("---" for Master), the channel button and the selector,
//! then the current pattern's steps, or a small Piano roll in their place
//! when the channel's notes there are not all steps. A click on a channel
//! button opens or closes the channel's settings window, Ctrl+click plays
//! its C5, middle-click opens Rename & color and a right click opens its
//! menu. The title bar holds Pattern play/stop, Filter groups (All,
//! Unsorted, custom groups; PageUp/PageDown cycles, Alt+G groups selected),
//! Graph editor (Ctrl+K), Piano roll overview, Main swing knob and Pattern
//! length. The footer's + adds a channel. WAVs dropped on a Sampler's row
//! load into it, and anywhere else become new Samplers. Each gesture is one
//! edit, and Esc cancels a drag.
use super::*;
use crate::controls::{self, Knob, Light, Number, StepEdit, Steps, GREEN, ORANGE};
use egui_phosphor::regular as ph;
use philoop::RackRow;
use philoop_music::mixer::default_channel_volume;
use philoop_music::playlist::{
    Note, Playlist, DEFAULT_RELEASE, INSERTS, MAX_PATTERN_STEPS, ROOT, STEP,
};
use std::collections::{BTreeMap, BTreeSet};

/// A row's controls are as tall as FL Studio's channel buttons, and the
/// rows follow one another at FL's spacing.
const ROW: f32 = 20.;
const PITCH: f32 = 26.;
/// From one step to the next, as FL Studio spaces them.
const STEP_X: f32 = 13.;
/// Where the steps begin, from the window's left edge.
const STEPS_X: f32 = 179.;
/// The footer with + and the steps' scroll bar.
const FOOTER: f32 = 24.;
/// The inline Graph editor drawer's height when open.
const GRAPH_H: f32 = 128.;
/// The rows' inset in the window, and in their panel.
const INSET: f32 = 4.;
const MARGIN: f32 = 8.;
/// A click on a scroll arrow moves the steps a beat.
const BEAT: f32 = 4. * STEP_X;

// FL Studio's Channel rack colors.
const BACK: Color32 = rgb(0x434c51);
const RACK: Color32 = rgb(0x5f686d);
const BAND: Color32 = rgb(0x323b40);
const EDGE: Color32 = rgb(0x2d363b);
const SLOT: Color32 = rgb(0x4d565b);
const INK: Color32 = rgb(0xdde3e6);
const NOTE: Color32 = rgb(0xd6f3a8);
const MISSING: Color32 = rgb(0xb83838);
const GRAPH_BG: Color32 = rgb(0x252c30);
const GRAPH_BAR: Color32 = rgb(0x95c97a);
const GRAPH_BAR_NEG: Color32 = rgb(0x6eb5e5);
const GRAPH_BAR_DIM: Color32 = rgb(0x4a555b);

/// Digit keys 1..=9, 0 mapped to Channel rack rows 0..=9.
const DIGITS: [Key; 10] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
    Key::Num0,
];

/// FL Studio's Channel rack filter group view: `All`, `Unsorted`, or a custom group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum RackFilter {
    #[default]
    All,
    Unsorted,
    Group(String),
}

impl RackFilter {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::All => "All",
            Self::Unsorted => "Unsorted",
            Self::Group(name) => name.as_str(),
        }
    }

    pub(crate) fn custom_group(&self) -> Option<&str> {
        match self {
            Self::Group(name) => Some(name.as_str()),
            _ => None,
        }
    }

    fn matches(&self, c: &RackRow) -> bool {
        match self {
            Self::All => true,
            Self::Unsorted => c.group.is_none(),
            Self::Group(name) => c.group.as_deref() == Some(name.as_str()),
        }
    }
}

/// What the Channel rack keeps between frames.
#[derive(Default)]
pub(crate) struct State {
    /// How far the rows scroll down and the steps across, in points.
    scroll: Vec2,
    /// The rows' panel's height as last drawn.
    room: f32,
    /// Each visible row as last drawn `(rack_index, channel_id, rect)`, to place a drop.
    rows: Vec<(usize, String, Rect)>,
    /// Multi-selected channel IDs. When empty, `self.fl.channel` alone is
    /// selected.
    selected: BTreeSet<String>,
    /// Anchor channel for Shift+click range selection.
    anchor: Option<String>,
    /// Whether all visible channels were selected right before a plain click on
    /// a selector, so a double-click toggles cleanly back to a single channel.
    was_all_on_click: bool,
    /// Channels a gesture added, selected as they arrive, as FL Studio
    /// selects a new channel.
    arriving: Vec<String>,
    /// A scroll bar held by the pointer: its offset and the pointer when
    /// pressed.
    held: Option<(Bar, f32, f32)>,
    /// Whether the inline Graph editor drawer is open (`Ctrl+K`).
    graph_open: bool,
    /// Which note parameter the Graph editor edits.
    graph_param: GraphParam,
    /// Active pointer drag inside the Graph editor.
    graph_drag: Option<GraphDrag>,
    /// Show the mini Piano roll overview for every channel instead of auto.
    overview: bool,
    /// Active Channel rack filter view (`All`, `Unsorted`, or a custom group).
    pub(crate) filter: RackFilter,
    /// Filter to activate once a newly created or renamed group lands in the view.
    pub(crate) pending_filter: Option<RackFilter>,
    /// Last (visible channel count, graph open) auto-height applied, so manual
    /// resizes stay intact.
    last_auto: Option<(usize, bool)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bar {
    Steps,
    Rows,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum GraphParam {
    #[default]
    Velocity,
    Pan,
    Pitch,
    FinePitch,
    Release,
}

impl GraphParam {
    const ALL: [Self; 5] = [
        Self::Velocity,
        Self::Pan,
        Self::Pitch,
        Self::FinePitch,
        Self::Release,
    ];
    fn label(self) -> &'static str {
        match self {
            Self::Velocity => "Velocity",
            Self::Pan => "Pan",
            Self::Pitch => "Pitch",
            Self::FinePitch => "Fine pitch",
            Self::Release => "Release",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Velocity => "velocity",
            Self::Pan => "pan",
            Self::Pitch => "pitch",
            Self::FinePitch => "fine-pitch",
            Self::Release => "release",
        }
    }
    fn bipolar(self) -> bool {
        matches!(self, Self::Pan | Self::FinePitch)
    }
    fn axis(self) -> [&'static str; 3] {
        match self {
            Self::Velocity => ["127", "64", "1"],
            Self::Pan => ["R", "C", "L"],
            Self::Pitch => ["G10", "C5", "C0"],
            Self::FinePitch => ["+1200", "0", "-1200"],
            Self::Release => ["127", "64", "0"],
        }
    }
    fn norm(self, n: &Note) -> f32 {
        match self {
            Self::Velocity => (f32::from(n.velocity) - 1.) / 126.,
            Self::Pan => (f32::from(n.pan) + 100.) / 200.,
            Self::Pitch => f32::from(n.pitch) / 127.,
            Self::FinePitch => (f32::from(n.fine_pitch) + 1200.) / 2400.,
            Self::Release => f32::from(n.release) / 127.,
        }
        .clamp(0., 1.)
    }
    fn apply_norm(self, n: &mut Note, frac: f32) {
        let f = frac.clamp(0., 1.);
        match self {
            Self::Velocity => n.velocity = (1. + f * 126.).round().clamp(1., 127.) as u8,
            Self::Pan => n.pan = ((f * 2. - 1.) * 100.).round().clamp(-100., 100.) as i8,
            Self::Pitch => n.pitch = (f * 127.).round().clamp(0., 127.) as u8,
            Self::FinePitch => {
                n.fine_pitch = ((f * 2. - 1.) * 1200.).round().clamp(-1200., 1200.) as i16;
            }
            Self::Release => n.release = (f * 127.).round().clamp(0., 127.) as u8,
        }
    }
    fn reset(self, n: &mut Note) {
        match self {
            Self::Velocity => n.velocity = 100,
            Self::Pan => n.pan = 0,
            Self::Pitch => n.pitch = ROOT,
            Self::FinePitch => n.fine_pitch = 0,
            Self::Release => n.release = DEFAULT_RELEASE,
        }
    }
    fn describe(self, n: &Note) -> String {
        match self {
            Self::Velocity => format!("Velocity {}", n.velocity),
            Self::Pan => format!("Pan {}", controls::pan_text(f64::from(n.pan) / 100.)),
            Self::Pitch => format!("Pitch {}", note_name(i32::from(n.pitch))),
            Self::FinePitch => format!("Fine pitch {:+} cents", n.fine_pitch),
            Self::Release => format!("Release {}", n.release),
        }
    }
}

struct GraphDrag {
    pattern: String,
    channel: String,
    param: GraphParam,
    last: Option<(usize, f32)>,
    edits: BTreeMap<usize, (Option<String>, Note)>,
    cancelled: bool,
}

/// Where a row's parts sit, at FL Studio's spacing from the window's left.
struct Parts {
    light: Rect,
    pan: Rect,
    volume: Rect,
    track: Rect,
    button: Rect,
    select: Rect,
}

fn parts(left: f32, top: f32) -> Parts {
    let y = top + ROW / 2.;
    let at = |x: f32, w: f32| Rect::from_min_size(pos2(left + x, top), vec2(w, ROW));
    Parts {
        light: Rect::from_center_size(pos2(left + 15., y), vec2(9., 9.)),
        pan: Rect::from_center_size(pos2(left + 31., y), vec2(16., 16.)),
        volume: Rect::from_center_size(pos2(left + 48., y), vec2(16., 16.)),
        track: at(58., 30.),
        button: at(94., 64.),
        select: at(165., 6.),
    }
}

/// Whether a channel sounds, as its light shows: unmuted, and soloed when
/// any legacy solo flag is set.
fn plays(c: &RackRow, soloing: bool) -> bool {
    !c.mute && (!soloing || c.solo)
}

/// The mixer track selector's number: 0 for Master.
fn track_number(insert: &str) -> u32 {
    insert.parse().unwrap_or(0)
}

/// The lowest cut group `1..=255` not yet used by any channel in the rack.
pub(super) fn free_cut_group(d: &Pages) -> u8 {
    (1u8..=255)
        .find(|&g| {
            d.view
                .rack
                .iter()
                .all(|r| r.cut_self != Some(g) && r.cut_by != Some(g))
        })
        .unwrap_or(1)
}

/// Consumes a single pressed key event whose modifiers match `mods` exactly.
pub(super) fn consume_exact(i: &mut InputState, mods: Modifiers, key: Key) -> bool {
    let mut hit = false;
    i.events.retain(|ev| {
        if !hit {
            if let eframe::egui::Event::Key {
                key: k,
                pressed: true,
                modifiers,
                ..
            } = ev
            {
                if *k == key && modifiers.matches_exact(mods) {
                    hit = true;
                    return false;
                }
            }
        }
        true
    });
    hit
}

/// FL Studio's step: a C5 one step long at velocity 100.
pub(super) fn step_note(channel: &str, step: u64) -> Note {
    Note {
        channel: channel.into(),
        tick: step * STEP,
        duration: STEP,
        pitch: ROOT,
        velocity: 100,
        pan: 0,
        ..Default::default()
    }
}

/// A note ID for a channel's step, as the demo names them, "kick-4", unless
/// one is taken.
fn event_id(taken: &mut BTreeSet<String>, channel: &str, step: u64) -> String {
    let mut end = channel.len().min(80);
    while !channel.is_char_boundary(end) {
        end -= 1;
    }
    let base = format!("{}-{step}", &channel[..end]);
    let id = (1..)
        .map(|n| match n {
            1 => base.clone(),
            n => format!("{base}-{n}"),
        })
        .find(|id| !taken.contains(id))
        .unwrap();
    taken.insert(id.clone());
    id
}

/// A free channel ID for a name, as Philoop's operations make them: its
/// letters and digits in lower case, words joined by hyphens, then "-2".
pub(super) fn channel_id(d: &Pages, name: &str, also: &[String]) -> String {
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
        "" => "channel",
        s => s,
    };
    let list = &d.playlist;
    let taken = |id: &str| {
        list.channels.contains_key(id)
            || list.samplers.contains_key(id)
            || list.panels.contains_key(id)
            || d.score["instruments"].get(id).is_some()
            || also.iter().any(|a| a == id)
    };
    (1..)
        .map(|n| match n {
            1 => slug.to_owned(),
            n => format!("{slug}-{n}"),
        })
        .find(|id| !taken(id))
        .unwrap()
}

/// FL Studio's channel button, tinted by its color or red when missing.
fn paint_button(
    p: &Painter,
    r: Rect,
    name: &str,
    hot: bool,
    color: Option<Color32>,
    missing: bool,
) {
    let base = if missing {
        MISSING
    } else if let Some(tint) = color {
        blend(rgb(0x545d62), tint, 0.55)
    } else {
        rgb(0x545d62)
    };
    let fill = if hot { blend(base, WHITE, 0.14) } else { base };
    p.block(r, 2, fill);
    p.rule(
        pos2(r.left() + 2., r.top() + 1.5),
        pos2(r.right() - 2., r.top() + 1.5),
        blend(fill, WHITE, 0.14),
    );
    p.outline(r, 2, EDGE);
    let ink = if missing { WHITE } else { INK };
    p.with_clip_rect(r.shrink2(vec2(3., 0.)).intersect(p.clip_rect()))
        .text(
            r.center(),
            Align2::CENTER_CENTER,
            name,
            FontId::proportional(12.),
            ink,
        );
}

impl Studio {
    /// Draws the Channel rack window: its title, title bar tools, menu and body.
    pub(super) fn rack(&mut self, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages) {
        bar.title("Channel rack");
        self.rack_arrivals(d);
        self.reconcile_rack_filter(d);
        self.prune_rack_selection(d);
        let rack = &d.view.rack;
        let pattern = d.playlist.patterns.get(&self.fl.pattern);
        let explicit_steps = pattern.and_then(|p| p.length_steps);
        let length = d
            .view
            .patterns
            .iter()
            .find(|p| p.id == self.fl.pattern)
            .map_or(0, |p| p.length);
        let pattern_steps = explicit_steps
            .map(|n| n as usize)
            .unwrap_or_else(|| ((length / STEP) as usize).max(16));
        self.rack_title_controls(bar, s, d);
        let selected = rack.iter().find(|c| c.id == self.fl.channel).cloned();
        bar.menu(|ui| self.rack_menu(ui, d, selected.as_ref(), pattern_steps));

        let visible: Vec<(usize, &RackRow)> = rack
            .iter()
            .enumerate()
            .filter(|(_, c)| self.fl.rack.filter.matches(c))
            .collect();

        // Auto-size height whenever visible channel count or Graph editor visibility changes.
        let graph_open = self.fl.rack.graph_open;
        let rows_needed = (visible.len().max(1) as f32 * PITCH - (PITCH - ROW)).max(ROW);
        let desired = (rows_needed
            + 2. * MARGIN
            + 2. * INSET
            + FOOTER
            + if graph_open { GRAPH_H } else { 0. })
        .min(540.);
        let auto_key = (visible.len(), graph_open);
        if self.fl.rack.last_auto != Some(auto_key) {
            self.fl.rack.last_auto = Some(auto_key);
            self.fl.pending_rack_height = Some(desired);
        }

        let body = ui.max_rect();
        let p = ui.painter().clone();
        p.block(body, 0, BACK);
        let graph_h = if graph_open {
            GRAPH_H.min((body.height() - FOOTER - 56.).max(0.))
        } else {
            0.
        };
        let panel = Rect::from_min_max(
            body.min + vec2(INSET, INSET),
            pos2(
                body.right() - INSET,
                (body.bottom() - FOOTER - graph_h).max(body.top() + INSET + 1.),
            ),
        );
        p.block(panel, 2, RACK);
        let soloing = rack.iter().any(|c| c.solo);
        let column = Rect::from_min_max(
            pos2(body.left() + STEPS_X, panel.top()),
            pos2(
                (panel.right() - MARGIN).max(body.left() + STEPS_X),
                panel.bottom(),
            ),
        );
        // Widening the rack dynamically shows more steps when pattern length is Auto.
        let fit_steps =
            ((column.width() / STEP_X).floor() as usize).clamp(16, MAX_PATTERN_STEPS as usize);
        let count = match explicit_steps {
            Some(n) => (n as usize).clamp(1, MAX_PATTERN_STEPS as usize),
            None => pattern_steps.max(fit_steps),
        };
        let wide = count as f32 * STEP_X;
        let rows_tall = (visible.len() as f32 * PITCH - (PITCH - ROW)).max(0.);
        let tall = rows_tall + 2. * MARGIN;
        let scroll = &mut self.fl.rack.scroll;
        scroll.x = scroll.x.clamp(0., (wide - column.width()).max(0.));
        scroll.y = scroll.y.clamp(0., (tall - panel.height()).max(0.));
        let scroll = *scroll;
        // Rows that fit sit in the middle, as in FL Studio. More scroll.
        let first = if tall <= panel.height() {
            panel.center().y - rows_tall / 2.
        } else {
            panel.top() + MARGIN - scroll.y
        };
        let clip = panel.intersect(ui.clip_rect());
        if visible.is_empty() {
            let msg = match &self.fl.rack.filter {
                RackFilter::Group(name) => {
                    format!("No channels in \"{name}\"   Alt+G groups selected channels")
                }
                RackFilter::Unsorted => "No unsorted channels".into(),
                RackFilter::All => "No channels".into(),
            };
            p.with_clip_rect(clip).text(
                panel.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(11.5),
                QUIET,
            );
        }
        let mut rows = ui.new_child(UiBuilder::new().id_salt("rack-rows").max_rect(panel));
        rows.set_clip_rect(clip);
        let mut steps = ui.new_child(UiBuilder::new().id_salt("rack-steps").max_rect(column));
        steps.set_clip_rect(column.intersect(clip));
        // Without a pattern there is nothing for a step to go in.
        if pattern.is_none() {
            steps.disable();
        }
        self.fl.rack.room = panel.height();
        let (ctrl, shift) =
            ui.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
        let open_pass = ui.ctx().cumulative_pass_nr_for(ViewportId::ROOT);
        let mut drawn = vec![];
        for (vis_i, &(rack_i, c)) in visible.iter().enumerate() {
            let top = first + vis_i as f32 * PITCH;
            let row = Rect::from_min_max(
                pos2(panel.left(), top - (PITCH - ROW) / 2.),
                pos2(panel.right(), top + ROW + (PITCH - ROW) / 2.),
            );
            if !row.intersects(panel) {
                continue;
            }
            drawn.push((rack_i, c.id.clone(), row.intersect(panel)));
            let at = parts(body.left(), top);
            let id = c.id.as_str();
            // The mute light: click toggles mute, right-click/Ctrl+click
            // solos by muting, Shift+click locks mute state.
            let key = format!("rack-light-{id}");
            let light = Light::new(plays(c, soloing))
                .locked(c.locked)
                .probe(&key)
                .show(&mut rows, Id::new(("rack-light", id)), at.light);
            if light.response.hovered() {
                self.hint(format!(
                    "{}   Click mutes, right-click or Ctrl+click solos, Shift+click locks",
                    c.name
                ));
            }
            if light.toggle || light.solo || light.lock {
                self.channel_light(d, id, light.solo, light.lock);
            }
            // The pan and volume knobs, heard as they turn, with FL's right-click menu.
            let (name, key) = (format!("{} pan", c.name), format!("rack-pan-{id}"));
            let live = Knob::pan(&name, c.pan).probe(&key).show(
                &mut rows,
                Id::new(("rack-pan", id)),
                at.pan,
            );
            self.fl_control_menu(
                &mut rows,
                &["playlist", "channels", id, "pan"],
                &name,
                &live,
                0.0,
                -1.0,
                1.0,
                true,
            );
            let (name, key) = (format!("{} volume", c.name), format!("rack-volume-{id}"));
            let live = Knob::fl_volume(&name, c.volume).probe(&key).show(
                &mut rows,
                Id::new(("rack-volume", id)),
                at.volume,
            );
            self.fl_control_menu(
                &mut rows,
                &["playlist", "channels", id, "volume"],
                &name,
                &live,
                default_channel_volume(),
                0.0,
                1.0,
                true,
            );
            // The mixer track it plays through: "---" is Master.
            self.track_selector(&mut rows, c, at.track, &format!("rack-track-{id}"));
            // The channel button.
            let button = rows.interact(at.button, Id::new(("rack-button", id)), Sense::click());
            self.pages
                .probe(&format!("rack-button-{id}"), at.button.center());
            let tint = c.color.as_deref().and_then(parse_hex_color);
            paint_button(
                rows.painter(),
                at.button,
                &c.name,
                button.hovered(),
                tint,
                c.missing,
            );
            if button.hovered() {
                let extra = if c.missing { " (missing file)" } else { "" };
                self.hint(format!(
                    "{}{extra}   Click for settings, Ctrl+click plays C5, middle-click renames, right-click for menu",
                    c.name
                ));
            }
            if button.middle_clicked() {
                self.pick_channel(id);
                self.open_rename_color(
                    RenameTarget::Channel(id.into()),
                    c.name.clone(),
                    c.color.clone(),
                );
            } else if button.clicked() {
                if ctrl {
                    self.audition(id, ROOT);
                } else {
                    self.pick_channel(id);
                    let win = Win::Channel(id.into());
                    if self.channel_open(id, open_pass) {
                        self.close_window(win);
                    } else {
                        self.open_window(win);
                    }
                }
            }
            button.context_menu(|ui| self.channel_menu(ui, d, c, pattern_steps));
            // The selector: lit green while selected, its middle lit while
            // the channel plays. Supports Shift range, Ctrl toggle, and
            // double-click select all / deselect to single.
            let select = rows.interact(
                at.select.expand2(vec2(3., 0.)),
                Id::new(("rack-select", id)),
                Sense::click(),
            );
            self.pages
                .probe(&format!("rack-select-{id}"), at.select.center());
            self.paint_selector(&rows, c, at.select, select.hovered());
            if select.hovered() {
                self.hint(format!(
                    "Select {}   Shift/Ctrl multi-select, double-click selects all",
                    c.name
                ));
            }
            if select.double_clicked() {
                if self.fl.rack.was_all_on_click {
                    self.fl.rack.was_all_on_click = false;
                    self.pick_channel(id);
                } else {
                    self.fl.rack.selected = visible.iter().map(|(_, r)| r.id.clone()).collect();
                    self.fl.rack.anchor = Some(id.into());
                    self.select_channel(id);
                    self.focus(Focus::Channel(id.into()));
                }
            } else if select.clicked() {
                if shift {
                    self.fl.rack.was_all_on_click = false;
                    let anchor_id = self.fl.rack.anchor.as_deref().unwrap_or(&self.fl.channel);
                    let anchor_i = visible
                        .iter()
                        .position(|(_, r)| r.id == anchor_id)
                        .unwrap_or(0);
                    let (lo, hi) = (anchor_i.min(vis_i), anchor_i.max(vis_i));
                    if !ctrl {
                        self.fl.rack.selected.clear();
                    }
                    for (_, r) in &visible[lo..=hi] {
                        self.fl.rack.selected.insert(r.id.clone());
                    }
                    self.select_channel(id);
                    self.focus(Focus::Channel(id.into()));
                } else if ctrl {
                    self.fl.rack.was_all_on_click = false;
                    if self.fl.rack.selected.is_empty() && !self.fl.channel.is_empty() {
                        self.fl.rack.selected.insert(self.fl.channel.clone());
                    }
                    if self.fl.rack.selected.contains(id) {
                        if self.fl.rack.selected.len() > 1 {
                            self.fl.rack.selected.remove(id);
                            if self.fl.channel == id {
                                if let Some((_, first_sel)) = visible
                                    .iter()
                                    .find(|(_, r)| self.fl.rack.selected.contains(&r.id))
                                {
                                    let next = first_sel.id.clone();
                                    self.select_channel(&next);
                                    self.focus(Focus::Channel(next));
                                }
                            }
                        }
                    } else {
                        self.fl.rack.selected.insert(id.into());
                        self.fl.rack.anchor = Some(id.into());
                        self.select_channel(id);
                        self.focus(Focus::Channel(id.into()));
                    }
                } else {
                    let all_now = visible.len() > 1
                        && visible
                            .iter()
                            .all(|(_, r)| self.fl.rack.selected.contains(&r.id));
                    self.fl.rack.was_all_on_click = all_now;
                    self.pick_channel(id);
                }
            }
            // The steps, or a small Piano roll for notes that are not (or when overview is on).
            let lane = Rect::from_min_size(pos2(column.left() - scroll.x, top), vec2(wide, ROW));
            let notes: Vec<(&String, &Note)> = pattern
                .into_iter()
                .flat_map(|p| p.events.iter())
                .filter(|(_, n)| n.channel == id)
                .collect();
            if !self.fl.rack.overview && d.playlist.steps(&self.fl.pattern, id) {
                let lit: BTreeSet<u64> = notes.iter().map(|(_, n)| n.tick).collect();
                let key = format!("steps-{id}");
                let stroke = Steps::new(count).probe(&key).show(
                    &mut steps,
                    Id::new(("rack-steps", id)),
                    lane,
                    |i| lit.contains(&(i as u64 * STEP)),
                );
                if let Some(q) = steps.ctx().pointer_hover_pos().filter(|q| {
                    lane.contains(*q) && column.contains(*q) && steps.rect_contains_pointer(lane)
                }) {
                    let n = ((q.x - lane.left()) / STEP_X) as usize + 1;
                    self.hint(format!(
                        "{} step {n}   Click lights it, right-click clears it",
                        c.name
                    ));
                }
                if let Some(stroke) = stroke {
                    self.paint_steps(d, id, stroke);
                }
            } else {
                let preview = steps.interact(lane, Id::new(("rack-preview", id)), Sense::click());
                self.pages.probe(
                    &format!("rack-preview-{id}"),
                    lane.intersect(column).center(),
                );
                self.paint_preview(&steps, id, lane, &notes, s.meter.bar(), count);
                if preview.hovered() {
                    self.hint(format!("{} notes   Click opens the Piano roll", c.name));
                }
                if preview.clicked() {
                    self.pick_channel(id);
                    self.open_window(Win::PianoRoll);
                }
            }
        }
        self.fl.rack.rows = drawn;
        // FL Studio's DropPosIndicator while OS files hover over the Channel rack:
        // highlights a Sampler button when replacing, or draws a horizontal bar in
        // the gap between rows (or above/below) where new Samplers will insert.
        if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
            let hover_at = crate::drop_point(ui.ctx()).or_else(|| ui.ctx().pointer_latest_pos());
            if let Some(at) = hover_at.filter(|p| panel.contains(*p)) {
                let overlay = ui.painter().with_clip_rect(clip);
                match rack_drop_target(&self.fl.rack.rows, d, Some(at)) {
                    RackDropTarget::Replace { rect, .. } => {
                        let btn = parts(body.left(), rect.top() + (PITCH - ROW) / 2.).button;
                        overlay.rect_stroke(
                            btn.expand(1.),
                            2.,
                            Stroke::new(2.0_f32, GREEN),
                            StrokeKind::Outside,
                        );
                    }
                    RackDropTarget::Insert { y, .. } => {
                        let y = y.clamp(panel.top() + 2., panel.bottom() - 2.);
                        let x0 = body.left() + 92.;
                        let x1 = body.left() + 160.;
                        overlay
                            .line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(2.5_f32, GREEN));
                        overlay.circle_filled(pos2(x0, y), 2.5, GREEN);
                        overlay.circle_filled(pos2(x1, y), 2.5, GREEN);
                    }
                }
            }
        }
        if graph_h > 28. {
            let drawer = Rect::from_min_max(
                pos2(body.left() + INSET, panel.bottom() + 2.),
                pos2(body.right() - INSET, body.bottom() - FOOTER - 2.),
            );
            self.rack_graph_editor(ui, d, drawer, column, scroll.x, count, wide);
        }
        self.rack_scroll(ui, panel, column, vec2(wide, tall));
        self.rack_footer(ui, d, body, column, wide);
        self.rack_keys(ui, bar, d, pattern_steps);
    }

    /// Keeps the active Channel rack filter synced with `d.view.filter_groups`:
    /// activates a newly created or renamed group once it appears, canonicalizes
    /// casing, and falls back to `All` when a custom group is deleted or undone.
    fn reconcile_rack_filter(&mut self, d: &Pages) {
        if let Some(pending) = self.fl.rack.pending_filter.clone() {
            match &pending {
                RackFilter::All | RackFilter::Unsorted => {
                    self.fl.rack.filter = pending;
                    self.fl.rack.pending_filter = None;
                }
                RackFilter::Group(name) => {
                    if let Some(canon) = d
                        .view
                        .filter_groups
                        .iter()
                        .find(|g| g.eq_ignore_ascii_case(name))
                    {
                        self.fl.rack.filter = RackFilter::Group(canon.clone());
                        self.fl.rack.pending_filter = None;
                    } else if !self.pending() && !self.reloading {
                        self.fl.rack.pending_filter = None;
                    }
                }
            }
        }
        if let RackFilter::Group(ref active) = self.fl.rack.filter {
            if let Some(canon) = d
                .view
                .filter_groups
                .iter()
                .find(|g| g.eq_ignore_ascii_case(active))
            {
                if canon != active {
                    self.fl.rack.filter = RackFilter::Group(canon.clone());
                }
            } else {
                self.fl.rack.filter = RackFilter::All;
            }
        }
    }

    /// Cycles the active filter view (`All`, `Unsorted`, custom groups) with
    /// wraparound, matching FL Studio's `PageUp` / `PageDown` in the rack.
    fn cycle_rack_filter(&mut self, d: &Pages, delta: isize) {
        let mut list = vec![RackFilter::All, RackFilter::Unsorted];
        for g in &d.view.filter_groups {
            list.push(RackFilter::Group(g.clone()));
        }
        let idx = list
            .iter()
            .position(|f| f == &self.fl.rack.filter)
            .unwrap_or(0);
        let next = (idx as isize + delta).rem_euclid(list.len() as isize) as usize;
        self.fl.rack.filter = list[next].clone();
        self.fl.rack.pending_filter = None;
    }

    /// Title bar controls matching FL Studio's Channel rack: Pattern play/stop,
    /// Filter groups, Graph editor, Step/Piano roll overview, Main swing knob
    /// and Pattern length.
    fn rack_title_controls(&mut self, bar: &mut TitleBar, s: &Song, d: &Pages) {
        let pat_playing = self.playing && self.looping.is_some();
        let play_resp = bar.tool(
            if pat_playing { ph::STOP } else { ph::PLAY },
            "Play or stop pattern   PAT",
            pat_playing,
        );
        self.pages.probe("rack-play", play_resp.rect.center());
        if play_resp.hovered() {
            self.hint("Play or stop current pattern");
        }
        if play_resp.clicked() {
            if pat_playing {
                self.play();
            } else {
                self.fl.mode = Mode::Pattern;
                if !self.playing {
                    self.play();
                }
            }
        }
        // Filter group dropdown: left-click picks group, right-click adds/renames/deletes,
        // middle-click renames the active custom group, PageUp/PageDown cycles.
        bar.custom(78., |ui, r| {
            let box_r = r.shrink2(vec2(0., 1.));
            let resp = ui.interact(box_r, Id::new("rack-filter"), Sense::click());
            self.pages.probe("rack-filter", box_r.center());
            let label = self.fl.rack.filter.label().to_owned();
            let custom = self.fl.rack.filter.custom_group().map(str::to_owned);
            let p = ui.painter();
            p.block(box_r, 3, rgb(0x1e2326));
            p.outline(
                box_r,
                3,
                if resp.hovered() {
                    rgb(0x6e767c)
                } else {
                    rgb(0x3a4348)
                },
            );
            let text_r = Rect::from_min_max(
                pos2(box_r.left() + 5., box_r.top()),
                pos2(box_r.right() - 14., box_r.bottom()),
            );
            p.with_clip_rect(text_r.intersect(ui.clip_rect())).text(
                pos2(text_r.left(), text_r.center().y),
                Align2::LEFT_CENTER,
                &label,
                FontId::proportional(11.),
                INK,
            );
            p.label(
                pos2(box_r.right() - 7., box_r.center().y),
                Align2::CENTER_CENTER,
                ph::CARET_DOWN,
                10.,
                rgb(0x95a0a6),
            );
            if resp.hovered() {
                self.hint(format!(
                    "Filter group: {label}   Click to switch, right-click to add/rename/delete, middle-click renames, PageUp/PageDown cycles"
                ));
            }
            let select_popup = Id::new("rack-filter-select");
            let action_popup = Id::new("rack-filter-actions");
            if resp.middle_clicked() {
                if let Some(name) = custom.clone() {
                    self.open_filter_group_prompt(FilterGroupAction::Rename(name.clone()), name);
                }
            } else if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(select_popup));
            } else if resp.secondary_clicked() {
                ui.memory_mut(|m| m.open_popup(action_popup));
            }
            let mut next_filter = None;
            popup_below_widget(
                ui,
                select_popup,
                &resp,
                PopupCloseBehavior::CloseOnClick,
                |ui| {
                    ui.set_min_width(136.);
                    let sp = ui.spacing_mut();
                    sp.interact_size.y = 22.;
                    sp.item_spacing.y = 0.;
                    sp.button_padding = vec2(8., 2.);
                    let all_btn = ui.selectable_label(self.fl.rack.filter == RackFilter::All, "All");
                    self.pages.probe("rack-filter-all", all_btn.rect.center());
                    if all_btn.clicked() {
                        next_filter = Some(RackFilter::All);
                    }
                    ui.separator();
                    let uns_btn = ui.selectable_label(
                        self.fl.rack.filter == RackFilter::Unsorted,
                        "Unsorted",
                    );
                    self.pages
                        .probe("rack-filter-unsorted", uns_btn.rect.center());
                    if uns_btn.clicked() {
                        next_filter = Some(RackFilter::Unsorted);
                    }
                    for g in &d.view.filter_groups {
                        let active = self.fl.rack.filter == RackFilter::Group(g.clone());
                        let btn = ui.selectable_label(active, g);
                        self.pages
                            .probe(&format!("rack-filter-group-{g}"), btn.rect.center());
                        if btn.clicked() {
                            next_filter = Some(RackFilter::Group(g.clone()));
                        }
                    }
                },
            );
            if let Some(f) = next_filter {
                self.fl.rack.filter = f;
                self.fl.rack.pending_filter = None;
            }
            let mut do_add = false;
            let mut do_rename = false;
            let mut do_delete = false;
            popup_below_widget(
                ui,
                action_popup,
                &resp,
                PopupCloseBehavior::CloseOnClick,
                |ui| {
                    ui.set_min_width(156.);
                    let sp = ui.spacing_mut();
                    sp.interact_size.y = 22.;
                    sp.item_spacing.y = 0.;
                    sp.button_padding = vec2(8., 2.);
                    let add_btn = ui.button("Add filter group…");
                    self.pages.probe("rack-filter-add", add_btn.rect.center());
                    if add_btn.clicked() {
                        do_add = true;
                    }
                    let ren_btn =
                        ui.add_enabled(custom.is_some(), Button::new("Rename filter group…"));
                    self.pages
                        .probe("rack-filter-rename", ren_btn.rect.center());
                    if ren_btn.clicked() {
                        do_rename = true;
                    }
                    let del_btn =
                        ui.add_enabled(custom.is_some(), Button::new("Delete filter group"));
                    self.pages
                        .probe("rack-filter-delete", del_btn.rect.center());
                    if del_btn.clicked() {
                        do_delete = true;
                    }
                },
            );
            if do_add {
                self.open_filter_group_prompt(FilterGroupAction::Add, String::new());
            } else if do_rename {
                if let Some(name) = custom {
                    self.open_filter_group_prompt(FilterGroupAction::Rename(name.clone()), name);
                }
            } else if do_delete {
                if let Some(name) = custom {
                    self.fl.rack.filter = RackFilter::All;
                    self.fl.rack.pending_filter = None;
                    self.fl_edit(json!({"op":"delete_filter_group","name":name}));
                }
            }
        });
        let graph_resp = bar.tool(
            ph::CHART_BAR,
            "Graph editor   Ctrl+K",
            self.fl.rack.graph_open,
        );
        self.pages
            .probe("rack-graph-toggle", graph_resp.rect.center());
        if graph_resp.hovered() {
            self.hint("Graph editor   Ctrl+K");
        }
        if graph_resp.clicked() {
            self.fl.rack.graph_open = !self.fl.rack.graph_open;
            self.fl.rack.graph_drag = None;
        }
        let ov_resp = bar.tool(
            ph::PIANO_KEYS,
            "Toggle Piano roll overview",
            self.fl.rack.overview,
        );
        self.pages
            .probe("rack-overview-toggle", ov_resp.rect.center());
        if ov_resp.hovered() {
            self.hint("Toggle step sequencer / Piano roll overview");
        }
        if ov_resp.clicked() {
            self.fl.rack.overview = !self.fl.rack.overview;
        }
        // Main swing rotary knob (0..100%), with FL Studio's right-click value menu.
        bar.custom(20., |ui, r| {
            let knob = Rect::from_center_size(r.center(), vec2(18., 18.));
            let live = Knob::level("Main swing", d.view.swing, 0.0..=1.0, 0.0)
                .arc_color(ORANGE)
                .probe("rack-swing")
                .show(ui, Id::new("rack-swing"), knob);
            self.fl_direct_control_menu(
                ui,
                &["playlist", "swing"],
                "Main swing",
                &live,
                0.0,
                0.0,
                1.0,
                true,
            );
        });
        // Pattern length box: "--" (Auto) or 1..=512 steps, right-click menu.
        let cur_len = d
            .playlist
            .patterns
            .get(&self.fl.pattern)
            .and_then(|p| p.length_steps);
        let has_pat = d.playlist.patterns.contains_key(&self.fl.pattern);
        let bar_steps = (s.meter.bar() / STEP).max(1);
        bar.custom(38., |ui, r| {
            let live = Number::new(
                "Pattern length",
                cur_len.unwrap_or(0) as f64,
                0.0..=MAX_PATTERN_STEPS as f64,
            )
            .format(|v| match v.round() as u64 {
                0 => "--".into(),
                n => n.to_string(),
            })
            .parse(|t| match t.trim() {
                "" | "--" | "-" => Some(0.),
                t if t.eq_ignore_ascii_case("auto") => Some(0.),
                t => t.parse().ok().filter(|v: &f64| v.is_finite()),
            })
            .probe("rack-pattern-length")
            .show(ui, Id::new("rack-pattern-length"), r);
            if let Some(hint) = live.hint {
                self.hint(hint);
            }
            if live.commit && has_pat {
                let to = live.value.round() as u64;
                let next = (to > 0).then_some(to.min(MAX_PATTERN_STEPS));
                if next != cur_len {
                    self.fl_edit(
                        json!({"op":"pattern","pattern":self.fl.pattern,"length_steps":next}),
                    );
                }
            }
            let popup = Id::new("rack-pattern-length-menu");
            if live.menu && has_pat {
                ui.memory_mut(|m| m.open_popup(popup));
            }
            let mut picked: Option<Option<u64>> = None;
            popup_below_widget(
                ui,
                popup,
                &live.response,
                PopupCloseBehavior::CloseOnClick,
                |ui| {
                    ui.set_min_width(110.);
                    let sp = ui.spacing_mut();
                    sp.interact_size.y = 22.;
                    sp.item_spacing.y = 0.;
                    sp.button_padding = vec2(8., 2.);
                    let auto_btn = ui.selectable_label(cur_len.is_none(), "Auto");
                    self.pages.probe("rack-patlen-auto", auto_btn.rect.center());
                    if auto_btn.clicked() {
                        picked = Some(None);
                    }
                    for bars in [1u64, 2, 4, 8, 16, 32] {
                        let steps = (bars * bar_steps).min(MAX_PATTERN_STEPS);
                        let label = if bars == 1 {
                            "1 bar".to_owned()
                        } else {
                            format!("{bars} bars")
                        };
                        let btn = ui.selectable_label(cur_len == Some(steps), &label);
                        self.pages
                            .probe(&format!("rack-patlen-{bars}"), btn.rect.center());
                        if btn.clicked() {
                            picked = Some(Some(steps));
                        }
                    }
                },
            );
            if let Some(next) = picked.filter(|n| *n != cur_len) {
                self.fl_edit(json!({"op":"pattern","pattern":self.fl.pattern,"length_steps":next}));
            }
        });
    }

    /// Inline Graph editor drawer (`Ctrl+K`) for the selected channel's steps
    /// in the current pattern: Velocity, Pan, Pitch, Fine pitch and Release.
    #[allow(clippy::too_many_arguments)]
    fn rack_graph_editor(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        drawer: Rect,
        column: Rect,
        scroll_x: f32,
        count: usize,
        wide: f32,
    ) {
        let p = ui.painter().clone();
        p.block(drawer, 2, GRAPH_BG);
        p.outline(drawer, 2, EDGE);
        let header = Rect::from_min_size(drawer.min, vec2(drawer.width(), 22.));
        p.block(header, 2, BAND);
        p.rule(header.left_bottom(), header.right_bottom(), EDGE);

        let param = self.fl.rack.graph_param;
        let mut tx = header.left() + 4.;
        for tab in GraphParam::ALL {
            let w = p
                .layout_no_wrap(tab.label().into(), FontId::proportional(11.), WHITE)
                .size()
                .x
                + 10.;
            let r = Rect::from_min_size(pos2(tx, header.top() + 2.), vec2(w, header.height() - 4.));
            tx = r.right() + 2.;
            let active = tab == param;
            let resp = target(ui, r, ("graph-tab", tab.key()));
            self.pages
                .probe(&format!("graph-tab-{}", tab.key()), r.center());
            if active {
                p.block(r, 2, rgb(0x4a555b));
            } else if resp.hovered() {
                p.block(r, 2, rgb(0x3a4348));
            }
            p.text(
                r.center(),
                Align2::CENTER_CENTER,
                tab.label(),
                FontId::proportional(11.),
                if active { GREEN } else { INK },
            );
            if resp.clicked() && !active {
                self.fl.rack.graph_param = tab;
                self.fl.rack.graph_drag = None;
            }
        }
        let sel_row = d.view.rack.iter().find(|c| c.id == self.fl.channel);
        let sel_name = sel_row.map_or("", |c| c.name.as_str());
        if tx + 24. < header.right() - 4. && !sel_name.is_empty() {
            let name_rect = Rect::from_min_max(
                pos2(tx + 4., header.top()),
                pos2(header.right() - 6., header.bottom()),
            );
            p.with_clip_rect(name_rect.intersect(ui.clip_rect())).text(
                pos2(name_rect.right(), name_rect.center().y),
                Align2::RIGHT_CENTER,
                sel_name,
                FontId::proportional(11.),
                QUIET,
            );
        }

        let bars = Rect::from_min_max(pos2(drawer.left(), header.bottom() + 1.), drawer.max);
        let view = Rect::from_min_max(
            pos2(column.left(), bars.top() + 4.),
            pos2(column.right(), bars.bottom() - 4.),
        );
        if view.width() <= 4. || view.height() <= 8. {
            return;
        }
        // Value scale labels at the left of the bars.
        let [top_lbl, mid_lbl, bot_lbl] = param.axis();
        let axis_x = (view.left() - 6.).max(drawer.left() + 4.);
        for (y, lbl) in [
            (view.top() + 5., top_lbl),
            (view.center().y, mid_lbl),
            (view.bottom() - 5., bot_lbl),
        ] {
            p.text(
                pos2(axis_x, y),
                Align2::RIGHT_CENTER,
                lbl,
                FontId::proportional(9.),
                rgb(0x95a0a6),
            );
        }

        let Some(pat) = d.playlist.patterns.get(&self.fl.pattern) else {
            return;
        };
        let channel = self.fl.channel.clone();
        if channel.is_empty() || sel_row.is_none() {
            return;
        }
        let mut existing: BTreeMap<usize, (String, Note)> = BTreeMap::new();
        for (eid, n) in &pat.events {
            if n.channel == channel && n.tick.is_multiple_of(STEP) {
                let st = (n.tick / STEP) as usize;
                if st < count {
                    existing
                        .entry(st)
                        .or_insert_with(|| (eid.clone(), n.clone()));
                }
            }
        }

        let lane = Rect::from_min_size(
            pos2(view.left() - scroll_x, view.top()),
            vec2(wide, view.height()),
        );
        let resp = ui.interact(view, Id::new("rack-graph-bars"), Sense::CLICK | Sense::DRAG);
        let (pos, left_pressed, left_down, esc) = ui.ctx().input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_down(PointerButton::Primary),
                i.key_pressed(Key::Escape),
            )
        });
        let step_at =
            |x: f32| (((x - lane.left()) / STEP_X).floor().max(0.) as usize).min(count - 1);
        let frac_at = |y: f32| ((view.bottom() - y) / view.height().max(1.)).clamp(0., 1.);

        // Right-click resets that step's parameter back to FL's default.
        if resp.secondary_clicked() && self.fl.rack.graph_drag.is_none() {
            if let Some(q) = resp.interact_pointer_pos().or(pos) {
                let st = step_at(q.x);
                if let Some((eid, orig)) = existing.get(&st) {
                    let mut next = orig.clone();
                    param.reset(&mut next);
                    if next != *orig {
                        self.fl_edit(
                            json!({"op":"notes","pattern":self.fl.pattern,"set":{eid: next},"remove":[]}),
                        );
                    }
                }
            }
        }

        let pressed_in = ui.is_enabled()
            && ((resp.is_pointer_button_down_on() && left_pressed) || resp.clicked());
        if self.fl.rack.graph_drag.is_none() && pressed_in {
            self.fl.rack.graph_drag = Some(GraphDrag {
                pattern: self.fl.pattern.clone(),
                channel: channel.clone(),
                param,
                last: None,
                edits: BTreeMap::new(),
                cancelled: false,
            });
        }
        if let Some(drag) = &mut self.fl.rack.graph_drag {
            if esc || !ui.is_enabled() {
                drag.cancelled = true;
            }
            if let Some(q) = resp
                .interact_pointer_pos()
                .or(pos)
                .filter(|_| !drag.cancelled)
            {
                let st = step_at(q.x);
                let fr = frac_at(q.y);
                let (prev_st, prev_fr) = drag.last.unwrap_or((st, fr));
                let span = prev_st.abs_diff(st);
                for k in 0..=span {
                    let t = if span == 0 {
                        1.
                    } else {
                        k as f32 / span as f32
                    };
                    let s_idx = if st >= prev_st {
                        prev_st + k
                    } else {
                        prev_st - k
                    };
                    let f_val = prev_fr + (fr - prev_fr) * t;
                    let entry =
                        drag.edits
                            .entry(s_idx)
                            .or_insert_with(|| match existing.get(&s_idx) {
                                Some((eid, n)) => (Some(eid.clone()), n.clone()),
                                None => (None, step_note(&drag.channel, s_idx as u64)),
                            });
                    drag.param.apply_norm(&mut entry.1, f_val);
                }
                drag.last = Some((st, fr));
            }
        }
        if !left_down {
            if let Some(drag) = self.fl.rack.graph_drag.take() {
                if !drag.cancelled && !drag.edits.is_empty() {
                    if let Some(pat) = d.playlist.patterns.get(&drag.pattern) {
                        let mut taken: BTreeSet<String> = pat.events.keys().cloned().collect();
                        let mut set = serde_json::Map::new();
                        for (s_idx, (eid, note)) in drag.edits {
                            match eid {
                                Some(id) => {
                                    if pat.events.get(&id) != Some(&note) {
                                        set.insert(id, json!(note));
                                    }
                                }
                                None => {
                                    let id = event_id(&mut taken, &drag.channel, s_idx as u64);
                                    set.insert(id, json!(note));
                                }
                            }
                        }
                        if !set.is_empty() {
                            self.fl_edit(
                                json!({"op":"notes","pattern":drag.pattern,"set":set,"remove":[]}),
                            );
                        }
                    }
                }
            }
        }

        // Paint alternating 4-step backgrounds, reference line and vertical bars.
        let clipped = p.with_clip_rect(view.intersect(ui.clip_rect()));
        for g in 0..count.div_ceil(4) {
            let x0 = lane.left() + (g * 4) as f32 * STEP_X;
            let x1 = (lane.left() + ((g + 1) * 4).min(count) as f32 * STEP_X).min(lane.right());
            let bg = if g % 2 == 1 {
                rgb(0x2d282b)
            } else {
                rgb(0x22282c)
            };
            clipped.block(
                Rect::from_min_max(pos2(x0, view.top()), pos2(x1, view.bottom())),
                0,
                bg,
            );
        }
        let ref_y = match param {
            GraphParam::Pan | GraphParam::FinePitch => view.center().y,
            GraphParam::Velocity => view.bottom() - (99. / 126.) * view.height(),
            GraphParam::Pitch => view.bottom() - (f32::from(ROOT) / 127.) * view.height(),
            GraphParam::Release => {
                view.bottom() - (f32::from(DEFAULT_RELEASE) / 127.) * view.height()
            }
        };
        clipped.rule(
            pos2(view.left(), ref_y),
            pos2(view.right(), ref_y),
            rgb(0x3a4348),
        );

        let active_drag =
            self.fl.rack.graph_drag.as_ref().filter(|dr| {
                !dr.cancelled && dr.pattern == self.fl.pattern && dr.channel == channel
            });
        for i in 0..count {
            let x0 = lane.left() + i as f32 * STEP_X + 1.5;
            let x1 = lane.left() + (i + 1) as f32 * STEP_X - 1.5;
            let cell = Rect::from_min_max(pos2(x0, view.top()), pos2(x1, view.bottom()));
            if cell.intersects(view) {
                self.pages
                    .probe(&format!("graph-bar-{i}"), cell.intersect(view).center());
            }
            let note = active_drag
                .and_then(|dr| dr.edits.get(&i).map(|(_, n)| n))
                .or_else(|| existing.get(&i).map(|(_, n)| n));
            if let Some(n) = note {
                let frac = param.norm(n);
                let y = view.bottom() - frac * view.height();
                if param.bipolar() {
                    let mid = view.center().y;
                    let (top, bot) = (y.min(mid), y.max(mid));
                    let col = if y < mid { ORANGE } else { GRAPH_BAR_NEG };
                    clipped.block(
                        Rect::from_min_max(pos2(x0, top), pos2(x1, bot.max(top + 2.))),
                        1,
                        col,
                    );
                } else {
                    let bar_rect = Rect::from_min_max(
                        pos2(x0, y.min(view.bottom() - 2.)),
                        pos2(x1, view.bottom()),
                    );
                    clipped.block(bar_rect, 1, GRAPH_BAR);
                    clipped.rule(
                        pos2(x0, bar_rect.top()),
                        pos2(x1, bar_rect.top()),
                        blend(GRAPH_BAR, WHITE, 0.35),
                    );
                }
            } else {
                let base_y = if param.bipolar() {
                    view.center().y
                } else {
                    view.bottom() - 1.5
                };
                clipped.rule(pos2(x0, base_y), pos2(x1, base_y), GRAPH_BAR_DIM);
            }
        }
        p.outline(view, 1, EDGE);

        if let Some(q) = pos
            .filter(|q| view.contains(*q) && (resp.hovered() || self.fl.rack.graph_drag.is_some()))
        {
            let st = step_at(q.x);
            let desc = self
                .fl
                .rack
                .graph_drag
                .as_ref()
                .filter(|dr| !dr.cancelled)
                .and_then(|dr| dr.edits.get(&st).map(|(_, n)| n))
                .or_else(|| existing.get(&st).map(|(_, n)| n))
                .map(|n| param.describe(n));
            let text = match desc {
                Some(d) => format!("{sel_name} step {}   {d}   Right-click resets", st + 1),
                None => format!(
                    "{sel_name} step {}   Click or drag to set {}",
                    st + 1,
                    param.label()
                ),
            };
            self.hint(text);
        }
    }

    /// Drops deleted channels from the multi-selection.
    fn prune_rack_selection(&mut self, d: &Pages) {
        self.fl
            .rack
            .selected
            .retain(|id| d.view.rack.iter().any(|r| r.id == *id));
        if self.fl.rack.selected.is_empty() && !self.fl.channel.is_empty() {
            self.fl.rack.selected.insert(self.fl.channel.clone());
        }
    }

    /// Whether a channel is in the current Channel rack selection.
    fn is_channel_selected(&self, id: &str) -> bool {
        if self.fl.rack.selected.is_empty() {
            id == self.fl.channel
        } else {
            self.fl.rack.selected.contains(id)
        }
    }

    /// All currently selected channels in rack order (always at least the
    /// primary channel when the rack is non-empty).
    fn selected_channels(&self, d: &Pages) -> Vec<String> {
        let many: Vec<String> = d
            .view
            .rack
            .iter()
            .filter(|r| self.is_channel_selected(&r.id))
            .map(|r| r.id.clone())
            .collect();
        if !many.is_empty() {
            many
        } else if d.view.rack.iter().any(|r| r.id == self.fl.channel) {
            vec![self.fl.channel.clone()]
        } else {
            vec![]
        }
    }

    /// Whether a channel's settings window showed in the last frame, as
    /// its window module draws it.
    fn channel_open(&self, id: &str, pass: u64) -> bool {
        self.fl
            .channels
            .drawn
            .get(id)
            .is_some_and(|&last| last + 1 >= pass)
    }

    /// Selects a channel the musician picked, which a request to the agent
    /// is about.
    pub(super) fn pick_channel(&mut self, id: &str) {
        self.select_channel(id);
        self.focus(Focus::Channel(id.into()));
        self.fl.rack.selected.clear();
        self.fl.rack.selected.insert(id.into());
        self.fl.rack.anchor = Some(id.into());
    }

    /// Selects a channel a gesture added once it arrives.
    fn rack_arrivals(&mut self, d: &Pages) {
        if self.fl.rack.arriving.is_empty() {
            return;
        }
        let here: Vec<String> = std::mem::take(&mut self.fl.rack.arriving)
            .into_iter()
            .filter(|id| {
                let arrived = d.view.rack.iter().any(|c| c.id == *id);
                if arrived {
                    self.pick_channel(id);
                }
                !arrived
            })
            .collect();
        // One that never arrives, as when its file was refused, is let go.
        let waiting = !self.fl.later.is_empty() || self.pending() || self.reloading;
        if waiting {
            self.fl.rack.arriving = here;
        }
    }

    /// The selector, FL Studio's slot after the channel button: a green
    /// outline while selected and, inside, a light while the channel plays.
    fn paint_selector(&mut self, ui: &Ui, c: &RackRow, r: Rect, hot: bool) {
        let p = ui.painter();
        p.block(r, 1, if hot { rgb(0x5a646a) } else { SLOT });
        let [l, right] = self.fl_level_channel(&c.id);
        let level = controls::meter_fraction(l.max(right));
        if level > 0. {
            p.block(
                r.shrink(1.5),
                1,
                blend(SLOT, rgb(0xe4ffc0), (0.35 + 0.65 * level).min(1.)),
            );
            self.pages
                .probe(&format!("rack-active-{}", c.id), r.center());
        }
        if self.is_channel_selected(&c.id) {
            p.rect_stroke(
                r.expand(1.),
                2,
                Stroke::new(2_f32, GREEN),
                StrokeKind::Middle,
            );
        } else {
            p.outline(r, 1, EDGE);
        }
    }

    /// FL Studio's mixer track selector for a channel: drag it up or down,
    /// turn the wheel or type a number. It saves one edit when it lets go,
    /// and Esc puts it back. "---" is Master.
    pub(super) fn track_selector(&mut self, ui: &mut Ui, c: &RackRow, r: Rect, key: &str) {
        let now = track_number(&c.insert);
        let name = format!("{} mixer track", c.name);
        let live = Number::new(&name, now as f64, 0.0..=INSERTS as f64)
            .format(|v| match v.round() as u32 {
                0 => "---".into(),
                n => n.to_string(),
            })
            .parse(|t| match t.trim() {
                "" | "---" => Some(0.),
                t if t.eq_ignore_ascii_case("master") => Some(0.),
                t => t.parse().ok().filter(|v: &f64| v.is_finite()),
            })
            .probe(key)
            .show(ui, Id::new(("track", key)), r);
        if let Some(hint) = live.hint {
            self.hint(hint);
        }
        let to = live.value.round() as u32;
        if live.commit && to != now {
            let insert = match to {
                0 => json!("master"),
                n => json!(n),
            };
            self.fl_edit(json!({"op":"channel","channel":c.id,"insert":insert}));
        }
    }

    /// FL Studio's mute light: click toggles mute, right-click or Ctrl+click
    /// calls `solo_channel` (solo-by-muting with saved mute mask), and
    /// Shift+click toggles mute lock.
    pub(super) fn channel_light(&mut self, d: &Pages, id: &str, solo: bool, lock: bool) {
        let Some(c) = d.view.rack.iter().find(|c| c.id == id) else {
            return;
        };
        if lock {
            self.fl_edit(json!({"op":"channel","channel":id,"locked":!c.locked}));
        } else if solo {
            self.fl_edit(json!({"op":"solo_channel","channel":id}));
        } else {
            let soloing = d.view.rack.iter().any(|r| r.solo);
            if soloing && !c.solo {
                self.fl_edit(json!({"op":"channel","channel":id,"mute":false,"solo":true}));
            } else {
                self.fl_edit(json!({"op":"channel","channel":id,"mute":!c.mute}));
            }
        }
    }

    /// Routes one or more channels to target inserts as a single undoable edit.
    fn route_channels(&mut self, d: &Pages, pairs: &[(String, String)]) {
        if pairs.is_empty() {
            return;
        }
        if pairs.len() == 1 {
            let (ch, to) = &pairs[0];
            let insert = if to == "backing" {
                json!("master")
            } else {
                json!(to)
            };
            self.fl_edit(json!({"op":"channel","channel":ch,"insert":insert}));
            return;
        }
        let mut sim = d.score.clone();
        let mut edits = vec![];
        for (ch, to) in pairs {
            let Ok(list) = Playlist::read(&sim) else {
                return;
            };
            match list.route_edits(&sim, ch, to) {
                Ok(step) if !step.is_empty() => {
                    let Ok(next) = philoop_music::project_edits(&sim, &step) else {
                        return;
                    };
                    sim = next;
                    edits.extend(step);
                }
                Ok(_) => {}
                Err(e) => {
                    self.status = format!("{e:#}");
                    return;
                }
            }
        }
        if !edits.is_empty() {
            self.fl_edit(json!({"op":"arrange","edits":edits}));
        }
    }

    /// Unmutes every unlocked channel in one undoable edit (`` Ctrl+` ``).
    fn unmute_all_unlocked(&mut self, d: &Pages) {
        let mut edits = vec![];
        for c in &d.view.rack {
            if c.locked {
                continue;
            }
            if c.mute {
                edits.push(json!({"path":["playlist","channels",c.id,"mute"],"value":false}));
            }
            if c.solo {
                edits.push(json!({"path":["playlist","channels",c.id,"solo"],"value":false}));
            }
        }
        if !d.playlist.solo_channels.is_empty() {
            edits.push(json!({"path":["playlist","solo_channels"]}));
        }
        if !edits.is_empty() {
            self.fl_edit(json!({"op":"arrange","edits":edits}));
        }
    }

    /// One stroke of steps as one edit: each step it lit gets a C5, and
    /// each it put out loses its note.
    fn paint_steps(&mut self, d: &Pages, channel: &str, stroke: StepEdit) {
        let Some(p) = d.playlist.patterns.get(&self.fl.pattern) else {
            return;
        };
        let mut set = serde_json::Map::new();
        let mut remove = vec![];
        if stroke.on {
            let mut taken: BTreeSet<String> = p.events.keys().cloned().collect();
            for step in stroke.steps {
                let id = event_id(&mut taken, channel, step as u64);
                set.insert(id, json!(step_note(channel, step as u64)));
            }
        } else {
            for step in stroke.steps {
                let tick = step as u64 * STEP;
                remove.extend(
                    p.events
                        .iter()
                        .filter(|(_, n)| n.channel == channel && n.tick == tick)
                        .map(|(id, _)| id.clone()),
                );
            }
        }
        if !set.is_empty() || !remove.is_empty() {
            self.fl_edit(json!({"op":"notes","pattern":self.fl.pattern,"set":set,"remove":remove}));
        }
    }

    /// FL Studio's Fill each 2, 4 or 8 steps: those steps light and every
    /// other note of the channel in the pattern goes, as one edit.
    fn fill_steps(&mut self, d: &Pages, channel: &str, every: u64, count: usize) {
        let Some(p) = d.playlist.patterns.get(&self.fl.pattern) else {
            return;
        };
        let mut kept = BTreeSet::new();
        let mut remove = vec![];
        for (id, n) in &p.events {
            if n.channel != channel {
                continue;
            }
            let step = n.tick / STEP;
            let fills = n.tick.is_multiple_of(STEP)
                && n.duration == STEP
                && step < count as u64
                && step.is_multiple_of(every)
                && kept.insert(step);
            if !fills {
                remove.push(id.clone());
            }
        }
        let mut taken: BTreeSet<String> = p.events.keys().cloned().collect();
        let mut set = serde_json::Map::new();
        for step in (0..count as u64).step_by(every as usize) {
            if !kept.contains(&step) {
                let id = event_id(&mut taken, channel, step);
                set.insert(id, json!(step_note(channel, step)));
            }
        }
        if !set.is_empty() || !remove.is_empty() {
            self.fl_edit(json!({"op":"notes","pattern":self.fl.pattern,"set":set,"remove":remove}));
        }
    }

    /// Copies a channel's notes in the current pattern into `clipboard.steps`.
    fn copy_steps(&mut self, d: &Pages, channel: &str) {
        let Some(p) = d.playlist.patterns.get(&self.fl.pattern) else {
            return;
        };
        let mut notes: Vec<Note> = p
            .events
            .values()
            .filter(|n| n.channel == channel)
            .cloned()
            .collect();
        notes.sort_by_key(|n| (n.tick, n.pitch));
        self.fl.clipboard.steps = notes;
    }

    /// Cuts a channel's notes in the current pattern into `clipboard.steps`.
    fn cut_steps(&mut self, d: &Pages, channel: &str) {
        self.copy_steps(d, channel);
        let Some(p) = d.playlist.patterns.get(&self.fl.pattern) else {
            return;
        };
        let remove: Vec<String> = p
            .events
            .iter()
            .filter(|(_, n)| n.channel == channel)
            .map(|(id, _)| id.clone())
            .collect();
        if !remove.is_empty() {
            self.fl_edit(json!({"op":"notes","pattern":self.fl.pattern,"set":{},"remove":remove}));
        }
    }

    /// Replaces a channel's notes in the current pattern with `clipboard.steps`.
    fn paste_steps(&mut self, d: &Pages, channel: &str) {
        if self.fl.clipboard.steps.is_empty() {
            return;
        }
        let Some(p) = d.playlist.patterns.get(&self.fl.pattern) else {
            return;
        };
        let remove: Vec<String> = p
            .events
            .iter()
            .filter(|(_, n)| n.channel == channel)
            .map(|(id, _)| id.clone())
            .collect();
        let mut taken: BTreeSet<String> = p.events.keys().cloned().collect();
        let mut set = serde_json::Map::new();
        for orig in &self.fl.clipboard.steps {
            let mut note = orig.clone();
            note.channel = channel.into();
            let id = event_id(&mut taken, channel, note.tick / STEP);
            set.insert(id, json!(note));
        }
        if !set.is_empty() || !remove.is_empty() {
            self.fl_edit(json!({"op":"notes","pattern":self.fl.pattern,"set":set,"remove":remove}));
        }
    }

    /// Rotates a channel's notes in the current pattern by ±1 step, wrapping
    /// within the pattern's length.
    fn shift_steps(&mut self, d: &Pages, channel: &str, right: bool, pattern_steps: usize) {
        let Some(p) = d.playlist.patterns.get(&self.fl.pattern) else {
            return;
        };
        let wrap = (pattern_steps.max(1) as u64) * STEP;
        let mut set = serde_json::Map::new();
        for (id, n) in &p.events {
            if n.channel != channel {
                continue;
            }
            let mut next = n.clone();
            if next.tick < wrap {
                next.tick = if right {
                    (next.tick + STEP) % wrap
                } else {
                    (next.tick + wrap - STEP) % wrap
                };
            }
            if next != *n {
                set.insert(id.clone(), json!(next));
            }
        }
        if !set.is_empty() {
            self.fl_edit(json!({"op":"notes","pattern":self.fl.pattern,"set":set,"remove":[]}));
        }
    }

    /// Toggles Cut itself (`cut_self == cut_by`) on a channel.
    fn toggle_cut_itself(&mut self, d: &Pages, c: &RackRow) {
        let on = c.cut_self.is_some() && c.cut_self == c.cut_by;
        if on {
            self.fl_edit(json!({"op":"channel","channel":c.id,"cut_self":null,"cut_by":null}));
        } else {
            let g = free_cut_group(d);
            self.fl_edit(json!({"op":"channel","channel":c.id,"cut_self":g,"cut_by":g}));
        }
    }

    /// The small Piano roll FL Studio shows for notes that are not steps:
    /// a block for each bar, with every note of the channel in it.
    fn paint_preview(
        &mut self,
        ui: &Ui,
        channel: &str,
        lane: Rect,
        notes: &[(&String, &Note)],
        bar: u64,
        count: usize,
    ) {
        let p = ui.painter();
        let bar_steps = (bar / STEP).max(1) as usize;
        let x = |tick: u64| lane.left() + tick as f32 / STEP as f32 * STEP_X;
        for b in 0..count.div_ceil(bar_steps) {
            let from = x(b as u64 * bar);
            let to = x(((b + 1) * bar_steps).min(count) as u64 * STEP);
            let block =
                Rect::from_min_max(pos2(from + 1., lane.top()), pos2(to - 1., lane.bottom()));
            p.block(block, 2, rgb(0x3c4449));
            p.outline(block, 2, EDGE);
        }
        let low = notes.iter().map(|(_, n)| n.pitch).min().unwrap_or(ROOT);
        let high = notes.iter().map(|(_, n)| n.pitch).max().unwrap_or(ROOT);
        let span = f32::from((high - low).max(12));
        let mid = (f32::from(low) + f32::from(high)) / 2.;
        let inner = lane.shrink2(vec2(0., 3.));
        for (id, n) in notes {
            let y = inner.center().y - (f32::from(n.pitch) - mid) / span * (inner.height() - 2.);
            let from = x(n.tick);
            let to = x(n.tick.saturating_add(n.duration)).max(from + 2.);
            let r = Rect::from_min_max(pos2(from + 1., y - 1.), pos2(to - 1., y + 1.));
            p.block(r, 0, NOTE);
            self.pages
                .probe(&format!("rack-note-{channel}-{id}"), r.left_center());
        }
    }

    /// The wheel scrolls the rows, and with Shift the steps. The scroll
    /// bars drag.
    fn rack_scroll(&mut self, ui: &mut Ui, panel: Rect, column: Rect, content: Vec2) {
        let room = vec2(column.width(), panel.height());
        let most = (content - room).max(Vec2::ZERO);
        if ui.rect_contains_pointer(panel) {
            let delta = ui.input(|i| i.raw_scroll_delta);
            if delta != Vec2::ZERO {
                let scroll = &mut self.fl.rack.scroll;
                *scroll = (*scroll - delta).clamp(Vec2::ZERO, most);
                ui.input_mut(|i| {
                    i.raw_scroll_delta = Vec2::ZERO;
                    i.smooth_scroll_delta = Vec2::ZERO;
                });
            }
        }
        // The rows' bar at the right, when they overflow.
        if most.y > 0. {
            let track = Rect::from_min_max(
                pos2(panel.right() - 5., panel.top() + 2.),
                pos2(panel.right() - 2., panel.bottom() - 2.),
            );
            self.scroll_bar(ui, Bar::Rows, track, content.y, room.y, most.y);
        }
    }

    /// A scroll bar along `track`: its thumb shows the part in view and
    /// drags it.
    fn scroll_bar(
        &mut self,
        ui: &mut Ui,
        which: Bar,
        track: Rect,
        content: f32,
        room: f32,
        most: f32,
    ) {
        let across = which == Bar::Steps;
        let length = if across {
            track.width()
        } else {
            track.height()
        };
        let share = (room / content).clamp(0.05, 1.);
        let size = (length * share).max(12.).min(length);
        let offset = if across {
            self.fl.rack.scroll.x
        } else {
            self.fl.rack.scroll.y
        };
        let at = if most > 0. {
            (length - size) * offset / most
        } else {
            0.
        };
        let thumb = if across {
            Rect::from_min_size(
                pos2(track.left() + at, track.top()),
                vec2(size, track.height()),
            )
        } else {
            Rect::from_min_size(
                pos2(track.left(), track.top() + at),
                vec2(track.width(), size),
            )
        };
        let p = ui.painter();
        p.block(track, 1, BAND);
        let id = Id::new(("rack-scroll", across));
        let grip = ui.interact(thumb.expand(2.), id, Sense::drag());
        p.block(
            thumb,
            1,
            if grip.hovered() || grip.dragged() {
                rgb(0x8a959b)
            } else {
                rgb(0x6c767c)
            },
        );
        let along = |q: Pos2| if across { q.x } else { q.y };
        if grip.drag_started() {
            let press = ui.input(|i| i.pointer.press_origin()).map_or(0., along);
            self.fl.rack.held = Some((which, offset, press));
        }
        let pointer = grip.interact_pointer_pos().map(along);
        if let (Some((held, from, press)), Some(now)) = (self.fl.rack.held, pointer) {
            if held == which && grip.dragged() && length > size {
                let to = (from + (now - press) / (length - size) * most).clamp(0., most);
                if across {
                    self.fl.rack.scroll.x = to;
                } else {
                    self.fl.rack.scroll.y = to;
                }
            }
        }
        if grip.drag_stopped() {
            self.fl.rack.held = None;
        }
    }

    /// The footer: + for a new channel, under the channel buttons as in FL
    /// Studio, and the steps' scroll bar with its arrows.
    fn rack_footer(&mut self, ui: &mut Ui, d: &Pages, body: Rect, column: Rect, wide: f32) {
        let foot = Rect::from_min_max(pos2(body.left(), body.bottom() - FOOTER), body.max);
        let y = foot.center().y;
        let plus = Rect::from_center_size(pos2(body.left() + 126., y), vec2(26., 18.));
        let add = target(ui, plus, "rack-add");
        self.pages.probe("rack-add", plus.center());
        let p = ui.painter().clone();
        if add.hovered() {
            p.block(plus, 3, rgb(0x55606a));
            self.hint("Add a channel");
        }
        p.label(
            plus.center(),
            Align2::CENTER_CENTER,
            ph::PLUS,
            15.,
            rgb(0xc1c7cb),
        );
        let popup = Id::new("rack-add-menu");
        if add.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        popup_below_widget(ui, popup, &add, PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(150.);
            let s = ui.spacing_mut();
            s.interact_size.y = 22.;
            s.item_spacing.y = 0.;
            s.button_padding = vec2(8., 2.);
            self.add_items(ui, d, "rack-add");
        });
        // The steps' scroll bar, arrows at each end.
        let most = (wide - column.width()).max(0.);
        if column.width() > 40. {
            let left = Rect::from_center_size(pos2(column.left() + 6., y), vec2(12., 16.));
            let right = Rect::from_center_size(pos2(column.right() - 6., y), vec2(12., 16.));
            let track = Rect::from_min_max(
                pos2(left.right() + 4., y - 1.5),
                pos2(right.left() - 4., y + 1.5),
            );
            self.scroll_bar(ui, Bar::Steps, track, wide, column.width(), most);
            for (r, glyph, by, key) in [
                (left, ph::CARET_LEFT, -BEAT, "rack-scroll-left"),
                (right, ph::CARET_RIGHT, BEAT, "rack-scroll-right"),
            ] {
                let arrow = target(ui, r, key);
                self.pages.probe(key, r.center());
                p.label(
                    r.center(),
                    Align2::CENTER_CENTER,
                    glyph,
                    12.,
                    if arrow.hovered() {
                        WHITE
                    } else {
                        rgb(0xa9b2b7)
                    },
                );
                if arrow.clicked() {
                    let x = &mut self.fl.rack.scroll.x;
                    *x = (*x + by).clamp(0., most);
                }
            }
        }
    }

    /// The channels FL Studio's Add menu makes, at the end of the rack:
    /// an empty Sampler or a portable `.pact` instrument bundle.
    pub(super) fn add_items(&mut self, ui: &mut Ui, d: &Pages, prefix: &str) {
        let item = ui.button("Sampler");
        self.pages
            .probe(&format!("{prefix}-Sampler"), item.rect.center());
        if item.clicked() {
            let id = channel_id(d, "Sampler", &self.fl.rack.arriving);
            let mut cmd = json!({"op":"add_channel","id":id});
            if let Some(group) = self.fl.rack.filter.custom_group() {
                cmd["group"] = json!(group);
            }
            self.fl_edit_later(cmd);
            self.fl.rack.arriving.push(id);
            ui.close_menu();
        }
        let pact = ui.button("Load PACT plugin…");
        self.pages
            .probe(&format!("{prefix}-pact"), pact.rect.center());
        if pact.clicked() {
            #[cfg(not(test))]
            let picked = rfd::FileDialog::new()
                .set_title("Load PACT instrument")
                .add_filter("PACT plugins", &["pact"])
                .pick_file();
            #[cfg(test)]
            let picked = self.probes.wav_path.take();
            if let Some(file) = picked {
                let mut cmd = json!({"op":"add_channel","pact_file":file});
                if let Some(group) = self.fl.rack.filter.custom_group() {
                    cmd["group"] = json!(group);
                }
                self.fl_edit_later(cmd);
            }
            ui.close_menu();
        }
    }

    /// The window menu: the channels to add, filter group actions, and actions for the selected channel.
    fn rack_menu(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        selected: Option<&RackRow>,
        pattern_steps: usize,
    ) {
        ui.label(RichText::new("Add channel").size(12.).color(QUIET));
        self.add_items(ui, d, "rack-menu-add");
        ui.separator();
        ui.label(RichText::new("Filter group").size(12.).color(QUIET));
        let custom = self.fl.rack.filter.custom_group().map(str::to_owned);
        let add_fg = ui.button("Add filter group…");
        self.pages
            .probe("rack-menu-filter-add", add_fg.rect.center());
        if add_fg.clicked() {
            ui.close_menu();
            self.open_filter_group_prompt(FilterGroupAction::Add, String::new());
        }
        let ren_fg = ui.add_enabled(custom.is_some(), Button::new("Rename filter group…"));
        self.pages
            .probe("rack-menu-filter-rename", ren_fg.rect.center());
        if ren_fg.clicked() {
            ui.close_menu();
            if let Some(name) = custom.clone() {
                self.open_filter_group_prompt(FilterGroupAction::Rename(name.clone()), name);
            }
        }
        let del_fg = ui.add_enabled(custom.is_some(), Button::new("Delete filter group"));
        self.pages
            .probe("rack-menu-filter-delete", del_fg.rect.center());
        if del_fg.clicked() {
            ui.close_menu();
            if let Some(name) = custom {
                self.fl.rack.filter = RackFilter::All;
                self.fl.rack.pending_filter = None;
                self.fl_edit(json!({"op":"delete_filter_group","name":name}));
            }
        }
        let sel_ids = self.selected_channels(d);
        let grp_sel = ui.add_enabled(
            !sel_ids.is_empty(),
            Button::new("Group selected…").shortcut_text("Alt+G"),
        );
        self.pages
            .probe("rack-menu-group-selected", grp_sel.rect.center());
        if grp_sel.clicked() {
            ui.close_menu();
            self.open_filter_group_prompt(FilterGroupAction::GroupSelected(sel_ids), String::new());
        }
        let grouped_sel: Vec<String> = self
            .selected_channels(d)
            .into_iter()
            .filter(|id| {
                d.view
                    .rack
                    .iter()
                    .find(|r| r.id == *id)
                    .is_some_and(|r| r.group.is_some())
            })
            .collect();
        let ungrp = ui.add_enabled(!grouped_sel.is_empty(), Button::new("Ungroup selected"));
        self.pages
            .probe("rack-menu-ungroup-selected", ungrp.rect.center());
        if ungrp.clicked() {
            ui.close_menu();
            self.fl_edit(json!({"op":"group_channels","channels":grouped_sel,"group":null}));
        }
        let Some(c) = selected else {
            return;
        };
        ui.separator();
        self.channel_items(ui, d, c, false, pattern_steps);
    }

    /// A channel button's right-click menu.
    fn channel_menu(&mut self, ui: &mut Ui, d: &Pages, c: &RackRow, pattern_steps: usize) {
        ui.set_min_width(196.);
        let s = ui.spacing_mut();
        s.interact_size.y = 22.;
        s.item_spacing.y = 0.;
        s.button_padding = vec2(8., 2.);
        self.channel_items(ui, d, c, true, pattern_steps);
    }

    fn channel_items(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        c: &RackRow,
        full: bool,
        pattern_steps: usize,
    ) {
        let id = c.id.as_str();
        let item = |this: &mut Self,
                    ui: &mut Ui,
                    key: &str,
                    label: &str,
                    shortcut: &str,
                    enabled: bool| {
            let btn = if shortcut.is_empty() {
                Button::new(label)
            } else {
                Button::new(label).shortcut_text(shortcut)
            };
            let response = ui.add_enabled(enabled, btn);
            this.pages
                .probe(&format!("rack-menu-{key}"), response.rect.center());
            let clicked = response.clicked();
            if clicked {
                ui.close_menu();
            }
            clicked
        };
        if full {
            if item(self, ui, "piano-roll", "Piano roll", "", true) {
                self.pick_channel(id);
                self.open_window(Win::PianoRoll);
            }
            ui.separator();
        }
        if item(self, ui, "rename", "Rename, color…", "F2", true) {
            self.pick_channel(id);
            self.open_rename_color(
                RenameTarget::Channel(id.into()),
                c.name.clone(),
                c.color.clone(),
            );
        }
        if item(self, ui, "clone", "Clone", "Alt+C", true) {
            self.clone_channel(d, id);
        }
        let is_pact = d.score["instruments"]
            .get(id)
            .is_some_and(|spec| spec["op"] == "pact");
        if is_pact && item(self, ui, "save-library", "Save to Library…", "", true) {
            self.open_save_plugin_prompt(SavePluginTarget::Channel(id.into()), c.name.clone());
        }
        if item(self, ui, "delete", "Delete", "Del", true) {
            self.fl_edit(json!({"op":"delete_channel","channel":id}));
        }
        if full && item(self, ui, "group-selected", "Group selected…", "Alt+G", true) {
            let channels = if self.is_channel_selected(id) {
                self.selected_channels(d)
            } else {
                vec![id.to_owned()]
            };
            self.open_filter_group_prompt(
                FilterGroupAction::GroupSelected(channels),
                String::new(),
            );
        }
        let mut cut_self_on = c.cut_self.is_some() && c.cut_self == c.cut_by;
        let cut_resp = ui.checkbox(&mut cut_self_on, "Cut itself");
        self.pages
            .probe("rack-menu-cut-itself", cut_resp.rect.center());
        if cut_resp.clicked() {
            ui.close_menu();
            self.toggle_cut_itself(d, c);
        }
        if full {
            let has_pat = d.playlist.patterns.contains_key(&self.fl.pattern);
            ui.separator();
            for every in [2, 4, 8] {
                let key = format!("fill-{every}");
                let label = format!("Fill each {every} steps");
                if item(self, ui, &key, &label, "", has_pat) {
                    self.fill_steps(d, id, every, pattern_steps);
                }
            }
            ui.separator();
            if item(self, ui, "copy-steps", "Copy steps", "Ctrl+C", has_pat) {
                self.copy_steps(d, id);
            }
            if item(self, ui, "cut-steps", "Cut steps", "Ctrl+X", has_pat) {
                self.cut_steps(d, id);
            }
            let can_paste = has_pat && !self.fl.clipboard.steps.is_empty();
            if item(self, ui, "paste-steps", "Paste steps", "Ctrl+V", can_paste) {
                self.paste_steps(d, id);
            }
            if item(
                self,
                ui,
                "shift-left",
                "Shift steps left",
                "Shift+Left",
                has_pat,
            ) {
                self.shift_steps(d, id, false, pattern_steps);
            }
            if item(
                self,
                ui,
                "shift-right",
                "Shift steps right",
                "Shift+Right",
                has_pat,
            ) {
                self.shift_steps(d, id, true, pattern_steps);
            }
        }
    }

    /// FL Studio's Clone (`Alt+C`): duplicates a Sampler or instrument
    /// channel right after the original, as one edit, and selects it.
    fn clone_channel(&mut self, d: &Pages, id: &str) {
        let mut cmd = json!({"op":"clone_channel","channel":id});
        if let Ok(Some(new_id)) =
            philoop::ArrangementEdit::plan(&d.score, &d.clock, &cmd).map(|p| p.id)
        {
            cmd["id"] = json!(new_id);
            self.fl.rack.arriving.push(new_id);
        }
        self.fl_edit(cmd);
    }

    /// Scrolls a channel's row into view among currently visible channels.
    fn rack_reveal(&mut self, d: &Pages, id: &str) {
        let Some(i) = d
            .view
            .rack
            .iter()
            .filter(|c| self.fl.rack.filter.matches(c))
            .position(|c| c.id == id)
        else {
            return;
        };
        // Where the row sits in the scrolled rows, and the part in view.
        let top = MARGIN + i as f32 * PITCH;
        let room = self.fl.rack.room;
        let scroll = &mut self.fl.rack.scroll.y;
        if top < *scroll + MARGIN {
            *scroll = (top - MARGIN).max(0.);
        } else if top + ROW > *scroll + room - MARGIN {
            *scroll = top + ROW + MARGIN - room;
        }
    }

    /// Keyboard shortcuts while the Channel rack has focus.
    fn rack_keys(&mut self, ui: &mut Ui, bar: &TitleBar, d: &Pages, pattern_steps: usize) {
        if !bar.focused()
            || self.editing_paused()
            || ui.ctx().wants_keyboard_input()
            || self.fl.filter_group_prompt.is_some()
            || self.fl.save_plugin_prompt.is_some()
            || self.fl.rename.target.is_some()
            || !self.fl.type_value.path.is_empty()
        {
            return;
        }
        struct RackKeys {
            graph_toggle: bool,
            home: bool,
            page_up: bool,
            page_down: bool,
            alt_g: bool,
            alt_up: bool,
            alt_down: bool,
            up: bool,
            down: bool,
            route_seq: bool,
            route_same: bool,
            alt_c: bool,
            cut: bool,
            copy: bool,
            paste: bool,
            shift_left: bool,
            shift_right: bool,
            unmute_all: bool,
            delete: bool,
            ctrl_digit: Option<usize>,
            plain_digit: Option<usize>,
        }
        let keys = ui.input_mut(|i| {
            fn take_ev(i: &mut InputState, pred: fn(&eframe::egui::Event) -> bool) -> bool {
                let mut hit = false;
                i.events.retain(|ev| {
                    if !hit && pred(ev) {
                        hit = true;
                        false
                    } else {
                        true
                    }
                });
                hit
            }
            let graph_toggle = consume_exact(i, Modifiers::COMMAND, Key::K);
            let home = consume_exact(i, Modifiers::NONE, Key::Home);
            let page_up = consume_exact(i, Modifiers::NONE, Key::PageUp);
            let page_down = consume_exact(i, Modifiers::NONE, Key::PageDown);
            let alt_g = consume_exact(i, Modifiers::ALT, Key::G);
            let alt_up = consume_exact(i, Modifiers::ALT, Key::ArrowUp);
            let alt_down = consume_exact(i, Modifiers::ALT, Key::ArrowDown);
            let up = consume_exact(i, Modifiers::NONE, Key::ArrowUp);
            let down = consume_exact(i, Modifiers::NONE, Key::ArrowDown);
            let route_seq = consume_exact(i, Modifiers::COMMAND | Modifiers::SHIFT, Key::L);
            let route_same = consume_exact(i, Modifiers::COMMAND, Key::L);
            let alt_c = consume_exact(i, Modifiers::ALT, Key::C);
            let cut = consume_exact(i, Modifiers::COMMAND, Key::X)
                || take_ev(i, |e| matches!(e, eframe::egui::Event::Cut));
            let copy = consume_exact(i, Modifiers::COMMAND, Key::C)
                || take_ev(i, |e| matches!(e, eframe::egui::Event::Copy));
            let paste = consume_exact(i, Modifiers::COMMAND, Key::V)
                || take_ev(i, |e| matches!(e, eframe::egui::Event::Paste(_)));
            let shift_left = consume_exact(i, Modifiers::SHIFT, Key::ArrowLeft);
            let shift_right = consume_exact(i, Modifiers::SHIFT, Key::ArrowRight);
            let unmute_all = consume_exact(i, Modifiers::COMMAND, Key::Backtick);
            let delete = consume_exact(i, Modifiers::NONE, Key::Delete);
            let mut ctrl_digit = None;
            let mut plain_digit = None;
            for (idx, key) in DIGITS.into_iter().enumerate() {
                if ctrl_digit.is_none() && consume_exact(i, Modifiers::COMMAND, key) {
                    ctrl_digit = Some(idx);
                } else if plain_digit.is_none() && consume_exact(i, Modifiers::NONE, key) {
                    plain_digit = Some(idx);
                }
            }
            RackKeys {
                graph_toggle,
                home,
                page_up,
                page_down,
                alt_g,
                alt_up,
                alt_down,
                up,
                down,
                route_seq,
                route_same,
                alt_c,
                cut,
                copy,
                paste,
                shift_left,
                shift_right,
                unmute_all,
                delete,
                ctrl_digit,
                plain_digit,
            }
        });

        if keys.graph_toggle {
            self.fl.rack.graph_open = !self.fl.rack.graph_open;
            self.fl.rack.graph_drag = None;
        }
        if keys.home {
            self.fl.rack.scroll.x = 0.;
        }
        if keys.page_up != keys.page_down {
            self.cycle_rack_filter(d, if keys.page_up { -1 } else { 1 });
            return;
        }
        let rack = &d.view.rack;
        if rack.is_empty() {
            return;
        }
        let visible: Vec<&RackRow> = rack
            .iter()
            .filter(|c| self.fl.rack.filter.matches(c))
            .collect();
        if keys.alt_g {
            let mut chans: Vec<String> = visible
                .iter()
                .filter(|r| self.is_channel_selected(&r.id))
                .map(|r| r.id.clone())
                .collect();
            if chans.is_empty() {
                chans = self.selected_channels(d);
            }
            if !chans.is_empty() {
                self.open_filter_group_prompt(
                    FilterGroupAction::GroupSelected(chans),
                    String::new(),
                );
            }
            return;
        }
        if visible.is_empty() {
            return;
        }
        if keys.alt_up != keys.alt_down {
            let mut order: Vec<String> = rack.iter().map(|r| r.id.clone()).collect();
            let orig = order.clone();
            let sel: BTreeSet<String> = self.selected_channels(d).into_iter().collect();
            if keys.alt_up {
                for i in 1..order.len() {
                    if sel.contains(&order[i]) && !sel.contains(&order[i - 1]) {
                        order.swap(i, i - 1);
                    }
                }
            } else {
                for i in (0..order.len() - 1).rev() {
                    if sel.contains(&order[i]) && !sel.contains(&order[i + 1]) {
                        order.swap(i, i + 1);
                    }
                }
            }
            if order != orig {
                self.fl_edit(json!({"op":"reorder_channels","channels":order}));
            }
            let cur = self.fl.channel.clone();
            self.rack_reveal(d, &cur);
            return;
        }
        if keys.up != keys.down {
            let now = visible.iter().position(|c| c.id == self.fl.channel);
            let next = match (now, keys.up) {
                (Some(i), true) => i.saturating_sub(1),
                (Some(i), false) => (i + 1).min(visible.len() - 1),
                (None, _) => 0,
            };
            let id = visible[next].id.clone();
            self.pick_channel(&id);
            self.rack_reveal(d, &id);
            return;
        }
        if keys.route_seq {
            let start = self.fl.insert.parse::<u32>().unwrap_or(0).max(1);
            let pairs: Vec<(String, String)> = self
                .selected_channels(d)
                .into_iter()
                .enumerate()
                .map(|(idx, ch)| (ch, (start + idx as u32).min(INSERTS).to_string()))
                .collect();
            self.route_channels(d, &pairs);
            return;
        }
        if keys.route_same {
            let dst = self.fl.insert.clone();
            let pairs: Vec<(String, String)> = self
                .selected_channels(d)
                .into_iter()
                .map(|ch| (ch, dst.clone()))
                .collect();
            self.route_channels(d, &pairs);
            return;
        }
        let cur = self.fl.channel.clone();
        let has_cur = rack.iter().any(|c| c.id == cur);
        if keys.alt_c && has_cur {
            self.clone_channel(d, &cur);
            return;
        }
        if keys.cut && has_cur {
            self.cut_steps(d, &cur);
            return;
        }
        if keys.copy && has_cur {
            self.copy_steps(d, &cur);
            return;
        }
        if keys.paste && has_cur {
            self.paste_steps(d, &cur);
            return;
        }
        if keys.shift_left != keys.shift_right && has_cur {
            self.shift_steps(d, &cur, keys.shift_right, pattern_steps);
            return;
        }
        if keys.unmute_all {
            self.unmute_all_unlocked(d);
            return;
        }
        if let Some(c) = keys.ctrl_digit.and_then(|idx| visible.get(idx)) {
            let id = c.id.clone();
            self.channel_light(d, &id, true, false);
            return;
        }
        if let Some(c) = keys.plain_digit.and_then(|idx| visible.get(idx)) {
            let id = c.id.clone();
            self.channel_light(d, &id, false, false);
            return;
        }
        if keys.delete && has_cur {
            self.fl_edit(json!({"op":"delete_channel","channel":cur}));
        }
    }

    /// Audio files dropped on the Channel rack, matching FL Studio's
    /// `TStepSeqForm`: dropping on the middle of a Sampler row loads the first
    /// file into it and inserts any remaining files right after it; dropping
    /// in the gap between rows, above row 0, below all rows, or on an
    /// instrument inserts new Samplers at that exact position.
    pub(super) fn rack_drop(
        &mut self,
        _s: &Song,
        d: &Pages,
        files: Vec<PathBuf>,
        at: Option<Pos2>,
    ) {
        let is_pact = |p: &std::path::Path| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pact"))
        };
        let target = rack_drop_target(&self.fl.rack.rows, d, at);
        let rack_len = d.view.rack.len();
        let mut files = files.into_iter().peekable();
        let insert_start = match target {
            RackDropTarget::Replace { id, index, .. }
                if files.peek().is_some_and(|f| !is_pact(f)) =>
            {
                if let Some(file) = files.next() {
                    self.fl_edit_later(json!({"op":"load_sample","channel":id,"file":file}));
                }
                index + 1
            }
            RackDropTarget::Replace { index, .. } => index + 1,
            RackDropTarget::Insert { index, .. } => index,
        };
        let append = insert_start >= rack_len;
        let active_group = self.fl.rack.filter.custom_group().map(str::to_owned);
        for (offset, file) in files.enumerate() {
            let mut cmd = if is_pact(&file) {
                json!({"op":"add_channel","pact_file":file})
            } else {
                let name = file
                    .file_stem()
                    .map_or_else(|| "Sampler".into(), |n| n.to_string_lossy().into_owned());
                let id = channel_id(d, &name, &self.fl.rack.arriving);
                self.fl.rack.arriving.push(id.clone());
                json!({"op":"add_channel","file":file,"id":id})
            };
            if !append {
                cmd["at"] = json!(insert_start + offset);
            }
            if let Some(ref group) = active_group {
                cmd["group"] = json!(group);
            }
            self.fl_edit_later(cmd);
        }
    }

    /// Where a channel dropped on the rack at `at` goes, as a rack index: in
    /// the gap nearest the drop, or after the row it lands on.
    pub(super) fn rack_drop_index(&self, d: &Pages, at: Pos2) -> usize {
        match rack_drop_target(&self.fl.rack.rows, d, Some(at)) {
            RackDropTarget::Replace { index, .. } => index + 1,
            RackDropTarget::Insert { index, .. } => index,
        }
    }

    /// The filter group a channel added now joins: the custom group the
    /// rack shows, if any.
    pub(super) fn rack_group(&self) -> Option<String> {
        self.fl.rack.filter.custom_group().map(str::to_owned)
    }
}

/// FL Studio's Channel rack drop target: either replace a Sampler's sample
/// (middle of its row) or insert new Sampler(s) at `index` (edge gap / empty).
enum RackDropTarget {
    Replace {
        id: String,
        index: usize,
        rect: Rect,
    },
    Insert {
        index: usize,
        y: f32,
    },
}

fn rack_drop_target(rows: &[(usize, String, Rect)], d: &Pages, at: Option<Pos2>) -> RackDropTarget {
    const EDGE_GAP: f32 = 5.0;
    let rack_len = d.view.rack.len();
    let Some(at) = at else {
        return RackDropTarget::Insert {
            index: rack_len,
            y: rows.last().map_or(0., |(_, _, r)| r.bottom()),
        };
    };
    if rows.is_empty() {
        return RackDropTarget::Insert {
            index: rack_len,
            y: at.y,
        };
    }
    for &(idx, ref id, r) in rows {
        if at.y < r.top() + EDGE_GAP {
            return RackDropTarget::Insert {
                index: idx,
                y: r.top(),
            };
        }
        if at.y <= r.bottom() - EDGE_GAP {
            if d.playlist.samplers.contains_key(id) {
                return RackDropTarget::Replace {
                    id: id.clone(),
                    index: idx,
                    rect: r,
                };
            }
            return RackDropTarget::Insert {
                index: idx + 1,
                y: r.bottom(),
            };
        }
        if at.y < r.bottom() {
            return RackDropTarget::Insert {
                index: idx + 1,
                y: r.bottom(),
            };
        }
    }
    RackDropTarget::Insert {
        index: rack_len,
        y: rows.last().map_or(at.y, |(_, _, r)| r.bottom()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_names_its_note_after_the_channel_and_step() {
        let mut taken = BTreeSet::from(["kick-4".to_owned()]);
        assert_eq!(event_id(&mut taken, "kick", 0), "kick-0");
        assert_eq!(event_id(&mut taken, "kick", 4), "kick-4-2");
        assert_eq!(event_id(&mut taken, "kick", 4), "kick-4-3");
        let long = "é".repeat(60);
        assert!(event_id(&mut taken, &long, 15).len() <= 96);
        let note = step_note("kick", 3);
        assert_eq!(
            (note.tick, note.duration, note.pitch, note.velocity),
            (720, 240, 60, 100)
        );
    }
}
