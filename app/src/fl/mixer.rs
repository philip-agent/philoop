//! The Mixer (F9), matching FL Studio 2026: on the left (or right, toggleable
//! with Ctrl+Enter) sits the track inspector with Input, 25 fixed FX slots (10
//! visible at once with per-slot wet/dry mix knob, enable light, Replace,
//! drag-and-drop and Shift+wheel reordering), an interactive 3-band Track EQ
//! with frequency-response curve, and Output. Beside it sit the Current (`C`)
//! tall stereo peak meter with FL Studio's exact 3 dB scale, Master (`M`),
//! Left-docked inserts, a scrollable Middle lane (up to 500 persistent inserts
//! with `+` and visual separators), and Right-docked inserts. Each strip offers
//! mute/solo-by-muting/Alt-solo/Shift-lock, pan, stereo separation, polarity
//! reverse, stereo swap, master FX enable, track delay compensation, FL's exact
//! +5.6 dB volume fader, and interactive DAG routing cables and send knobs.
use super::*;
use crate::controls::{self, Fader, Knob, Light, Meter, GREEN, ORANGE, RED};
use philoop_music::playlist::{
    commit_slots_edits, has_custom_sends, insert_sends, resolve_slots, would_cycle, Dock, EqBand,
    Playlist, DEFAULT_EQ_HZ, DEFAULT_EQ_WIDTH, EQ_MAX_DB, EQ_MAX_HZ, EQ_MIN_HZ, FX_SLOTS, INSERTS,
    MAX_DELAY_SAMPLES, MAX_VOLUME, MAX_VOLUME_NORM,
};
use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::FRAC_PI_2;

/// The track inspector's width.
const INSPECTOR: f32 = 212.;
/// The `C` (Current) tall meter column's width.
const CURRENT: f32 = 54.;
/// A strip's width in compact and wide layouts.
const STRIP_COMPACT: f32 = 48.;
const STRIP_WIDE: f32 = 62.;
/// The divider between docked sections.
const DOCK_BAR: f32 = 6.;
/// Visual separator gap bar before an insert with `separator == true`.
const SEP_BAR: f32 = 8.;
/// The **+** after the last insert.
const PLUS: f32 = 30.;
/// The scroll bar under the middle inserts.
const BAR: f32 = 9.;
/// A strip's number header height.
const HEAD: f32 = 18.;
/// The routing & send-knob foot height.
const FOOT: f32 = 44.;
/// Number of FX slots visible simultaneously without scrolling.
const VISIBLE_SLOTS: usize = 10;
/// Built-in effects an FX slot can hold.
pub(super) const EFFECTS: [(&str, &str); 2] = [("gain", "Gain"), ("lowpass", "Lowpass")];
/// FL Studio's exact 3 dB scale ticks on the Current (`C`) column meter.
const DB_TICKS: [i32; 18] = [
    3, 0, -3, -6, -9, -12, -15, -18, -21, -24, -27, -30, -33, -36, -39, -42, -45, -48,
];
const EQ_BAND_NAMES: [&str; 3] = ["Low", "Mid", "High"];
const EQ_BAND_SHORT: [&str; 3] = ["L", "M", "H"];

/// What the Mixer keeps between frames.
#[derive(Default)]
pub(crate) struct State {
    /// The song the rest is for.
    song: PathBuf,
    /// How far the middle inserts are scrolled, in points.
    scroll: f32,
    /// The scroll bar's thumb while dragged: pointer x and start scroll.
    thumb: Option<(f32, f32)>,
    /// Whether the track inspector is hidden (`Ctrl+Enter`).
    inspector_hidden: bool,
    /// Whether the track inspector sits on the right side instead of the left.
    inspector_right: bool,
    /// Compact (`false`) vs wide/tall meter layout (`true`, `Shift+Enter`).
    wide: bool,
    /// Multi-selected insert keys (always synchronized with `self.fl.insert`).
    selected: BTreeSet<String>,
    /// Anchor key for `Ctrl+Shift+click` contiguous range selection.
    anchor: Option<String>,
    /// Last primary insert observed so external selection changes resync `selected`.
    last_primary: String,
    /// Active drag of a filled FX slot `(insert_key, 0-based slot index)`.
    slot_drag: Option<(String, usize)>,
    /// Custom track delay samples popup `(insert_key, text, needs_focus)`.
    delay_dialog: Option<(String, String, bool)>,
    /// Insert key to scroll into view on the next strip layout pass.
    reveal: Option<String>,
    /// Where an effect dragged from the browser can land, as last drawn:
    /// each strip's visible rect with its insert, and each FX slot's with
    /// its insert and 0-based slot.
    pub(super) drops: Vec<(Rect, String, Option<usize>)>,
}

/// One fixed FX slot entry resolved for display.
#[derive(Clone, Debug, PartialEq)]
struct Slot {
    id: String,
    enabled: bool,
    mix: f64,
}

/// What a slot's `▸` or right-click menu asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SlotAct {
    Add(&'static str),
    AddPact,
    Replace(&'static str),
    ReplacePact,
    SaveLibrary,
    Delete,
    Up,
    Down,
}

/// What a strip's right-click menu asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum StripAct {
    Rename,
    Dock(Dock),
    Separator,
    AddOne,
    InsertOne,
    AddTen,
    Delete,
    Trim,
    Submix,
    Reset,
}

/// What a route arrow's right-click menu asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RouteAct {
    Send,
    Only,
    Sidechain,
    SidechainOnly,
    Remove,
    Reset,
    UnrouteIncoming,
}

/// What Master or an insert shows: its saved settings or FL Studio's defaults.
struct Row {
    name: String,
    gain: f64,
    pan: f64,
    mute: bool,
    solo: bool,
    locked: bool,
    color: Option<String>,
    dock: Dock,
    separator: bool,
    fx_enabled: bool,
    stereo_sep: f64,
    swap_stereo: bool,
    invert_phase: bool,
    delay_samples: u32,
    eq: [EqBand; 3],
    sends: BTreeMap<String, f64>,
    slots: Vec<Option<Slot>>,
}

fn row(d: &Pages, key: &str) -> Row {
    match d.view.mixer.iter().find(|m| m.key == key) {
        Some(m) => {
            let mut slots: Vec<Option<Slot>> = m
                .slots
                .iter()
                .map(|s| {
                    s.as_ref().map(|fx| Slot {
                        id: fx.id.clone(),
                        enabled: fx.enabled,
                        mix: fx.mix,
                    })
                })
                .collect();
            slots.resize(FX_SLOTS, None);
            Row {
                name: m.name.clone(),
                gain: m.gain,
                pan: m.pan,
                mute: m.mute,
                solo: m.solo,
                locked: m.locked,
                color: m.color.clone(),
                dock: m.dock,
                separator: m.separator,
                fx_enabled: m.fx_enabled,
                stereo_sep: m.stereo_sep,
                swap_stereo: m.swap_stereo,
                invert_phase: m.invert_phase,
                delay_samples: m.delay_samples,
                eq: m.eq,
                sends: m.sends.clone(),
                slots,
            }
        }
        None => Row {
            name: if key == "backing" {
                "Master".into()
            } else {
                format!("Insert {key}")
            },
            gain: 1.,
            pan: 0.,
            mute: false,
            solo: false,
            locked: false,
            color: None,
            dock: Dock::Middle,
            separator: false,
            fx_enabled: true,
            stereo_sep: 0.,
            swap_stereo: false,
            invert_phase: false,
            delay_samples: 0,
            eq: EqBand::defaults(),
            sends: if key == "backing" {
                BTreeMap::new()
            } else {
                BTreeMap::from([("backing".into(), 1.0)])
            },
            slots: vec![None; FX_SLOTS],
        },
    }
}

/// Active drag state for a vertical 3-band EQ dB slider.
#[derive(Clone, Copy, Debug)]
struct EqHold {
    start: f64,
    now: f64,
    y: f32,
    moved: bool,
    cancelled: bool,
}

/// Active drag state directly on the 3-band EQ frequency-response curve.
#[derive(Clone, Copy, Debug)]
struct EqCurveHold {
    band: usize,
    start_db: f64,
    now_db: f64,
    moved: bool,
    cancelled: bool,
}

/// Visual grouping of visible inserts into docked sections and full left-to-right order.
struct Lanes {
    left: Vec<String>,
    middle: Vec<String>,
    right: Vec<String>,
    order: Vec<String>,
}

fn build_lanes(d: &Pages, count: u32) -> Lanes {
    let mut left = vec![];
    let mut middle = vec![];
    let mut right = vec![];
    for n in 1..=count {
        let key = n.to_string();
        let dock = d
            .view
            .mixer
            .iter()
            .find(|m| m.key == key)
            .map_or(Dock::Middle, |m| m.dock);
        match dock {
            Dock::Left => left.push(key),
            Dock::Middle => middle.push(key),
            Dock::Right => right.push(key),
        }
    }
    let mut order = Vec::with_capacity(1 + count as usize);
    order.push("backing".into());
    order.extend(left.iter().cloned());
    order.extend(middle.iter().cloned());
    order.extend(right.iter().cloned());
    Lanes {
        left,
        middle,
        right,
        order,
    }
}

/// Combined magnitude response (in dB) of the 3 RBJ biquad bands at frequency `hz`.
fn eq_response_db(bands: &[EqBand; 3], hz: f64, sr: f64) -> f64 {
    if sr <= 0.0 || hz <= 0.0 || hz >= sr * 0.499 {
        return 0.0;
    }
    let w = std::f64::consts::TAU * hz / sr;
    let (s1, c1) = w.sin_cos();
    let (s2, c2) = (2.0 * w).sin_cos();
    let mut total_db = 0.0;
    for (i, b) in bands.iter().enumerate() {
        if b.db.abs() < 1e-6 {
            continue;
        }
        let f0 = b.hz.clamp(EQ_MIN_HZ, (sr * 0.49).min(EQ_MAX_HZ));
        let w0 = std::f64::consts::TAU * f0 / sr;
        let (sin_w0, cos_w0) = w0.sin_cos();
        let a = 10.0_f64.powf(b.db / 40.0);
        let q_or_s = EqBand::q_or_slope(b.width, i != 1);
        let (b0, b1, b2, a0, a1, a2) = match i {
            0 => {
                let rad = ((a + 1.0 / a) * (1.0 / q_or_s - 1.0) + 2.0).max(0.0);
                let alpha = 0.5 * sin_w0 * rad.sqrt();
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 + k),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                    a * ((a + 1.0) - (a - 1.0) * cos_w0 - k),
                    (a + 1.0) + (a - 1.0) * cos_w0 + k,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                    (a + 1.0) + (a - 1.0) * cos_w0 - k,
                )
            }
            1 => {
                let alpha = sin_w0 / (2.0 * q_or_s.max(0.05));
                (
                    1.0 + alpha * a,
                    -2.0 * cos_w0,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos_w0,
                    1.0 - alpha / a,
                )
            }
            _ => {
                let rad = ((a + 1.0 / a) * (1.0 / q_or_s - 1.0) + 2.0).max(0.0);
                let alpha = 0.5 * sin_w0 * rad.sqrt();
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 + k),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                    a * ((a + 1.0) + (a - 1.0) * cos_w0 - k),
                    (a + 1.0) - (a - 1.0) * cos_w0 + k,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                    (a + 1.0) - (a - 1.0) * cos_w0 - k,
                )
            }
        };
        let nr = b0 + b1 * c1 + b2 * c2;
        let ni = -(b1 * s1 + b2 * s2);
        let dr = a0 + a1 * c1 + a2 * c2;
        let di = -(a1 * s1 + a2 * s2);
        let num = nr * nr + ni * ni;
        let den = (dr * dr + di * di).max(1e-30);
        total_db += 10.0 * (num / den).max(1e-30).log10();
    }
    total_db
}

/// Computes the new 1-based positions after `reorder_inserts_edits` moves `indices` by `delta`.
fn reordered_positions(count: u16, indices: &[u16], delta: i32) -> BTreeMap<u16, u16> {
    let sel: BTreeSet<u16> = indices
        .iter()
        .copied()
        .filter(|&n| (1..=count).contains(&n))
        .collect();
    let mut order: Vec<u16> = (1..=count).collect();
    if delta < 0 {
        for i in 1..order.len() {
            if sel.contains(&order[i]) && !sel.contains(&order[i - 1]) {
                order.swap(i - 1, i);
            }
        }
    } else if delta > 0 {
        for i in (0..order.len().saturating_sub(1)).rev() {
            if sel.contains(&order[i]) && !sel.contains(&order[i + 1]) {
                order.swap(i, i + 1);
            }
        }
    }
    order
        .into_iter()
        .enumerate()
        .map(|(i, old)| (old, i as u16 + 1))
        .collect()
}

/// Summary of outgoing sends for an insert's Output box or route hint.
fn sends_summary(d: &Pages, key: &str, sends: &BTreeMap<String, f64>) -> String {
    if key == "backing" {
        return "Out 1 - Out 2".into();
    }
    if sends.is_empty() {
        return "(none)".into();
    }
    if sends.len() == 1 && sends.get("backing").is_some_and(|&g| g > 0.0) {
        return "→ Master".into();
    }
    let parts: Vec<String> = sends
        .iter()
        .map(|(dst, &gain)| {
            let name = if dst == "backing" {
                "Master".to_owned()
            } else {
                d.view
                    .mixer
                    .iter()
                    .find(|m| m.key == *dst)
                    .map_or_else(|| dst.clone(), |m| m.name.clone())
            };
            if gain <= 0.0 {
                format!("{name} (SC)")
            } else {
                name
            }
        })
        .collect();
    format!("→ {}", parts.join(", "))
}

/// A slot's `▸` / right-click menu. Returns the chosen action and item probes.
fn slot_menu(
    ui: &mut Ui,
    filled: bool,
    is_pact: bool,
    up: bool,
    down: bool,
) -> (Option<SlotAct>, Vec<(String, Pos2)>) {
    let s = ui.spacing_mut();
    s.interact_size.y = 22.;
    s.item_spacing.y = 0.;
    s.button_padding = vec2(8., 2.);
    ui.set_min_width(148.);
    let mut act = None;
    let mut probes = vec![];
    if filled {
        let rep = ui.menu_button("Replace", |ui| {
            let sp = ui.spacing_mut();
            sp.interact_size.y = 22.;
            sp.item_spacing.y = 0.;
            sp.button_padding = vec2(8., 2.);
            for (kind, label) in EFFECTS {
                let b = ui.button(label);
                probes.push((format!("mixer-item-replace-{kind}"), b.rect.center()));
                if b.clicked() {
                    act = Some(SlotAct::Replace(kind));
                    ui.close_menu();
                    ui.memory_mut(|m| m.close_popup());
                }
            }
            let pact_btn = ui.button("Load PACT plugin…");
            probes.push(("mixer-item-replace-pact".into(), pact_btn.rect.center()));
            if pact_btn.clicked() {
                act = Some(SlotAct::ReplacePact);
                ui.close_menu();
                ui.memory_mut(|m| m.close_popup());
            }
        });
        probes.push(("mixer-item-replace".into(), rep.response.rect.center()));
    }
    let mut item = |ui: &mut Ui, key: &str, label: &str, enabled: bool, choice: SlotAct| {
        let b = ui.add_enabled(enabled, Button::new(label));
        probes.push((format!("mixer-item-{key}"), b.rect.center()));
        if b.clicked() {
            act = Some(choice);
            ui.memory_mut(|m| m.close_popup());
        }
    };
    if filled {
        if is_pact {
            item(
                ui,
                "save-library",
                "Save to Library…",
                true,
                SlotAct::SaveLibrary,
            );
            ui.separator();
        }
        item(ui, "delete", "Delete", true, SlotAct::Delete);
        item(ui, "up", "Move up", up, SlotAct::Up);
        item(ui, "down", "Move down", down, SlotAct::Down);
    } else {
        for (kind, label) in EFFECTS {
            item(ui, kind, label, true, SlotAct::Add(kind));
        }
        item(ui, "pact", "Load PACT plugin…", true, SlotAct::AddPact);
    }
    (act, probes)
}

/// Text in italics, as FL Studio writes an empty slot.
fn italic(ui: &Ui, text: &str, size: f32, color: Color32) -> Arc<Galley> {
    let job = text::LayoutJob::single_section(
        text.into(),
        TextFormat {
            font_id: FontId::proportional(size),
            color,
            italics: true,
            ..Default::default()
        },
    );
    ui.fonts(|f| f.layout_job(job))
}

/// A field of the inspector (Input / Output): an icon, then text in a dark box.
fn field(p: &Painter, r: Rect, glyph: &str, text: &str, quiet: bool) {
    p.label(
        pos2(r.left() + 9., r.center().y),
        Align2::CENTER_CENTER,
        glyph,
        14.,
        QUIET,
    );
    let f = Rect::from_min_max(pos2(r.left() + 22., r.top()), r.max);
    p.block(f, 3, rgb(0x151619));
    p.outline(f, 3, rgb(0x3a3c43));
    p.with_clip_rect(f.shrink(3.)).label(
        pos2(f.left() + 7., f.center().y),
        Align2::LEFT_CENTER,
        text,
        12.5,
        if quiet { QUIET } else { WHITE },
    );
}

/// An arrow with a stem, as FL Studio's routes at the foot of a strip.
fn arrow(p: &Painter, c: Pos2, up: bool, size: f32, color: Color32) {
    let (w, h) = (size * 0.5, size * 0.45);
    let head = if up {
        vec![c + vec2(-w, 0.), c + vec2(0., -h), c + vec2(w, 0.)]
    } else {
        vec![c + vec2(w, 0.), c + vec2(0., h), c + vec2(-w, 0.)]
    };
    p.add(Shape::convex_polygon(head, color, Stroke::NONE));
    let tail = if up { h } else { -h };
    p.block(
        Rect::from_two_pos(c + vec2(-w * 0.4, 0.), c + vec2(w * 0.4, tail)),
        0,
        color,
    );
}

/// Paints a dashed horizontal segment between two points.
fn dashed_line(p: &Painter, a: Pos2, b: Pos2, dash: f32, gap: f32, stroke: Stroke) {
    let diff = b - a;
    let len = diff.length();
    if len <= 0.5 {
        return;
    }
    let dir = diff / len;
    let mut t = 0.;
    while t < len {
        let end = (t + dash).min(len);
        p.line_segment([a + dir * t, a + dir * end], stroke);
        t += dash + gap;
    }
}

/// Paints a crisp visual separator gap bar before a strip.
fn paint_separator(p: &Painter, r: Rect) {
    p.block(r, 0, rgb(0x0d0e11));
    let x = r.center().x.round() + 0.5;
    p.rule(
        pos2(x, r.top() + 3.),
        pos2(x, r.bottom() - 3.),
        rgb(0x3a3c43),
    );
}

/// Whether the primary button went down on a control this frame.
fn pressed(ui: &Ui, response: &Response) -> bool {
    response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed())
}

/// Draws a single vertical 3-band EQ dB slider (`-18..=+18 dB`, reset `0 dB`).
fn eq_slider(
    ui: &mut Ui,
    id: Id,
    r: Rect,
    name: &str,
    value: f64,
    accent: Color32,
) -> (Live, Pos2) {
    let response = ui
        .interact(r, id, Sense::CLICK | Sense::DRAG)
        .on_hover_cursor(CursorIcon::ResizeVertical);
    let ctx = ui.ctx().clone();
    let on = ui.is_enabled();
    let (fine, alt, esc, y, primary_pressed, down, middle, wheel) = ctx.input(|i| {
        (
            i.modifiers.ctrl || i.modifiers.command,
            i.modifiers.alt,
            i.key_pressed(Key::Escape),
            i.pointer.latest_pos().map(|q| q.y),
            i.pointer.button_pressed(PointerButton::Primary),
            i.pointer.button_down(PointerButton::Primary),
            i.pointer.button_pressed(PointerButton::Middle),
            i.raw_scroll_delta.y,
        )
    });
    let on_it = on && response.is_pointer_button_down_on();
    let hovered = response.hovered();
    let span = (r.height() - 10.).max(1.) as f64;
    let mut live = Live {
        response,
        value,
        changed: false,
        commit: false,
        cancel: false,
        menu: false,
        hint: None,
    };
    live.menu = on && live.response.secondary_clicked();
    let mut hold = ctx.data(|d| d.get_temp::<EqHold>(id));
    if hold.is_none() && on_it && primary_pressed && !alt {
        hold = Some(EqHold {
            start: value,
            now: value,
            y: y.unwrap_or_default(),
            moved: false,
            cancelled: false,
        });
    }
    if let Some(mut h) = hold {
        if (esc || !on) && !h.cancelled {
            h.cancelled = true;
            h.now = h.start;
            live.cancel = true;
        }
        if let Some(py) = y.filter(|_| !h.cancelled) {
            let up = (h.y - py) as f64;
            h.y = py;
            if up != 0. {
                let scale = if fine { 0.1 } else { 1.0 };
                let to =
                    (h.now + up / span * (2.0 * EQ_MAX_DB) * scale).clamp(-EQ_MAX_DB, EQ_MAX_DB);
                if (to - h.now).abs() > 1e-9 {
                    h.now = to;
                    h.moved = true;
                    live.changed = true;
                }
            }
        }
        live.value = h.now;
        hold = if down {
            Some(h)
        } else {
            live.commit = h.moved && !h.cancelled;
            None
        };
    }
    if hold.is_none() && on {
        let do_reset =
            (on_it && ((primary_pressed && alt) || middle)) || live.response.double_clicked();
        if do_reset && live.value != 0.0 {
            live.value = 0.0;
            live.changed = true;
            live.commit = true;
        } else if hovered && wheel != 0. {
            let notches = (wheel / ctx.options(|o| o.line_scroll_speed)) as f64;
            let step = if fine { 0.1 } else { 0.5 };
            let to = (live.value + notches * step).clamp(-EQ_MAX_DB, EQ_MAX_DB);
            if (to - live.value).abs() > 1e-9 {
                live.value = to;
                live.changed = true;
                live.commit = true;
            }
        }
    }
    if on && hovered {
        ctx.input_mut(|i| {
            i.raw_scroll_delta = Vec2::ZERO;
            i.smooth_scroll_delta = Vec2::ZERO;
        });
    }
    if hovered || hold.is_some() {
        live.hint = Some(format!("{name} {}", controls::eq_db_text(live.value)));
    }
    ctx.data_mut(|d| match hold {
        Some(h) => d.insert_temp(id, h),
        None => d.remove::<EqHold>(id),
    });

    // Paint groove, 0 dB tick, fill from 0 dB, and cap.
    let p = ui.painter();
    let cx = r.center().x;
    let top = r.top() + 5.;
    let bot = r.bottom() - 5.;
    let mid = (top + bot) * 0.5;
    let frac = ((live.value + EQ_MAX_DB) / (2.0 * EQ_MAX_DB)).clamp(0., 1.) as f32;
    let cap_y = bot - frac * (bot - top);
    p.block(
        Rect::from_x_y_ranges(cx - 2.0..=cx + 2.0, top..=bot),
        2,
        rgb(0x111215),
    );
    p.rule(
        pos2(r.left() + 1., mid.round() + 0.5),
        pos2(r.right() - 1., mid.round() + 0.5),
        rgb(0x525661),
    );
    if (cap_y - mid).abs() > 0.5 {
        let (ya, yb) = (cap_y.min(mid), cap_y.max(mid));
        p.block(
            Rect::from_x_y_ranges(cx - 1.5..=cx + 1.5, ya..=yb),
            1,
            accent,
        );
    }
    let cap = Rect::from_center_size(pos2(cx, cap_y), vec2(r.width().min(12.), 7.));
    let cap_fill = if live.response.hovered() || hold.is_some() {
        rgb(0xd8dce4)
    } else {
        rgb(0xa8adb8)
    };
    p.block(cap, 2, cap_fill);
    p.outline(cap, 2, rgb(0x141518));
    (live, cap.center())
}

/// Cable endpoints collected across Left, Middle, and Right strips.
struct Cables {
    src: Option<Pos2>,
    /// `(dst_pos, audible)` where `audible == false` is a 0% sidechain.
    dsts: Vec<(Pos2, bool)>,
}

impl Studio {
    /// Draws the Mixer window: title bar tools, menu, inspector, `C` column,
    /// Master, docked inserts, scrollable middle lane, and routing cables.
    pub(super) fn mixer(&mut self, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages) {
        if self.fl.mixer.song != s.workspace {
            self.fl.mixer = State {
                song: s.workspace.clone(),
                ..Default::default()
            };
        }
        self.fl.mixer.drops.clear();
        let count = self.inserts_shown(d);
        self.sync_mixer_selection(count);
        let lanes = build_lanes(d, count);
        bar.title(format!("Mixer - {}", insert_label(d, &self.fl.insert)));

        // Title bar tools: Insert track (+), Track inspector toggle, Layout aspect.
        let add_tool = bar.tool(ph::PLUS, "Insert track after selected", false);
        self.pages
            .probe("mixer-tool-insert", add_tool.rect.center());
        if add_tool.hovered() {
            self.hint("Insert one mixer track after the selected track");
        }
        if add_tool.clicked() {
            let at = self
                .fl
                .insert
                .parse::<u16>()
                .map_or(1, |n| n.saturating_add(1));
            self.insert_tracks(count, at, 1);
        }

        let insp_tool = bar.tool(
            ph::SLIDERS_HORIZONTAL,
            "Toggle track inspector   Ctrl+Enter (right-click swaps side)",
            !self.fl.mixer.inspector_hidden,
        );
        self.pages
            .probe("mixer-tool-inspector", insp_tool.rect.center());
        if insp_tool.hovered() {
            self.hint("Toggle track inspector   Ctrl+Enter");
        }
        if insp_tool.clicked() {
            self.fl.mixer.inspector_hidden = !self.fl.mixer.inspector_hidden;
        } else if insp_tool.secondary_clicked() {
            self.fl.mixer.inspector_right = !self.fl.mixer.inspector_right;
            self.fl.mixer.inspector_hidden = false;
        }

        let wide_tool = bar.tool(
            ph::ROWS,
            "Toggle compact / wide layout   Shift+Enter",
            self.fl.mixer.wide,
        );
        self.pages
            .probe("mixer-tool-aspect", wide_tool.rect.center());
        if wide_tool.hovered() {
            self.hint("Toggle compact / wide mixer layout   Shift+Enter");
        }
        if wide_tool.clicked() {
            self.fl.mixer.wide = !self.fl.mixer.wide;
        }

        // Window menu.
        let key = self.fl.insert.clone();
        let mut menu_act = None;
        bar.menu(|ui| {
            let rename_btn = ui.add_enabled(key != "backing", Button::new("Rename, color…"));
            self.pages
                .probe("mixer-menu-rename", rename_btn.rect.center());
            if rename_btn.clicked() {
                menu_act = Some(0);
                ui.close_menu();
            }
            ui.separator();
            let mut vis = !self.fl.mixer.inspector_hidden;
            if ui
                .checkbox(&mut vis, "Track inspector (Ctrl+Enter)")
                .clicked()
            {
                self.fl.mixer.inspector_hidden = !vis;
                ui.close_menu();
            }
            let mut right = self.fl.mixer.inspector_right;
            if ui.checkbox(&mut right, "Inspector on right").clicked() {
                self.fl.mixer.inspector_right = right;
                ui.close_menu();
            }
            let mut wide = self.fl.mixer.wide;
            if ui
                .checkbox(&mut wide, "Wide layout (Shift+Enter)")
                .clicked()
            {
                self.fl.mixer.wide = wide;
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Insert track").clicked() {
                menu_act = Some(1);
                ui.close_menu();
            }
            if ui.button("Add 10 tracks").clicked() {
                menu_act = Some(2);
                ui.close_menu();
            }
            if ui.button("Trim unused tracks").clicked() {
                menu_act = Some(3);
                ui.close_menu();
            }
            if ui.button("Reset selected track(s) to default").clicked() {
                menu_act = Some(4);
                ui.close_menu();
            }
        });
        match menu_act {
            Some(0) => {
                let r = row(d, &key);
                self.open_rename_color(RenameTarget::Insert(key.clone()), r.name, r.color);
            }
            Some(1) => {
                let at = key.parse::<u16>().map_or(1, |n| n.saturating_add(1));
                self.insert_tracks(count, at, 1);
            }
            Some(2) => self.insert_tracks(count, count as u16 + 1, 10),
            Some(3) => self.fl_edit(json!({"op":"trim_inserts"})),
            Some(4) => self.reset_inserts(&self.action_targets(&key)),
            _ => {}
        }

        // Keyboard shortcuts when Mixer has focus and no text field is active.
        if bar.focused() {
            self.mixer_keys(ui, d, count, &lanes);
        }

        let r = ui.max_rect();
        if r.height() < 2. * (HEAD + 26.) || r.width() < 2. * STRIP_COMPACT {
            return;
        }
        ui.painter().block(r, 0, rgb(0x1b1c20));

        let show_insp = !self.fl.mixer.inspector_hidden;
        let insp_w = if show_insp {
            INSPECTOR.min(r.width() * 0.4)
        } else {
            0.
        };
        let (inspector_rect, strips_rect) = if !show_insp {
            (
                Rect::NOTHING,
                Rect::from_min_max(pos2(r.left() + 2., r.top() + 3.), r.max),
            )
        } else if self.fl.mixer.inspector_right {
            let insp = Rect::from_min_max(pos2(r.right() - insp_w, r.top()), r.max);
            let strips = Rect::from_min_max(
                pos2(r.left() + 2., r.top() + 3.),
                pos2(insp.left() - 4., r.bottom()),
            );
            (insp, strips)
        } else {
            let insp = Rect::from_min_max(r.min, pos2(r.left() + insp_w, r.bottom()));
            let strips = Rect::from_min_max(pos2(insp.right() + 4., r.top() + 3.), r.max);
            (insp, strips)
        };

        if show_insp {
            self.inspector(ui, s, d, inspector_rect);
        }
        self.strips(ui, s, d, strips_rect, count, &lanes);
        self.show_delay_dialog(ui.ctx());
    }

    /// Synchronizes multi-select state with `self.fl.insert` and visible count.
    fn sync_mixer_selection(&mut self, count: u32) {
        if let Ok(n) = self.fl.insert.parse::<u32>() {
            if n > count {
                let fallback = count.to_string();
                self.select_insert(&fallback);
            }
        }
        self.fl
            .mixer
            .selected
            .retain(|k| k == "backing" || k.parse::<u32>().is_ok_and(|n| (1..=count).contains(&n)));
        if self.fl.insert != self.fl.mixer.last_primary || self.fl.mixer.selected.is_empty() {
            self.fl.mixer.selected.clear();
            self.fl.mixer.selected.insert(self.fl.insert.clone());
            self.fl.mixer.anchor = Some(self.fl.insert.clone());
            self.fl.mixer.last_primary = self.fl.insert.clone();
        }
    }

    /// Selects a single insert cleanly (clearing any multi-selection).
    fn select_only(&mut self, key: &str) {
        self.select_insert(key);
        self.fl.mixer.selected.clear();
        self.fl.mixer.selected.insert(key.to_owned());
        self.fl.mixer.anchor = Some(key.to_owned());
        self.fl.mixer.last_primary = key.to_owned();
    }

    /// Returns the insert keys targeted by a context action on `key`.
    fn action_targets(&self, key: &str) -> Vec<String> {
        if self.fl.mixer.selected.contains(key) {
            self.fl.mixer.selected.iter().cloned().collect()
        } else {
            vec![key.to_owned()]
        }
    }

    /// How many inserts show: persistent `d.view.inserts`, any used insert, and
    /// the selected insert, clamped to `1..=500`.
    fn inserts_shown(&self, d: &Pages) -> u32 {
        let base = u32::from(d.view.inserts);
        let used = d.view.mixer.iter().map(|m| m.number).max().unwrap_or(0);
        let selected = self.fl.insert.parse::<u32>().unwrap_or(0);
        base.max(used).max(selected).clamp(1, INSERTS)
    }

    /// Inserts `add` mixer tracks at 1-based position `at` (clamped to 500 max).
    fn insert_tracks(&mut self, count: u32, at: u16, add: u16) {
        let room = (INSERTS as u16).saturating_sub(count as u16);
        let add = add.min(room);
        if add == 0 {
            self.status = format!("Maximum {INSERTS} mixer inserts reached.");
            return;
        }
        let at = at.clamp(1, count as u16 + 1);
        self.fl_edit(json!({"op":"insert_mixer_tracks","at":at,"count":add}));
        let key = at.to_string();
        self.select_only(&key);
        self.fl.mixer.reveal = Some(key);
    }

    /// Deletes the specified numeric inserts and updates selection.
    fn delete_tracks(&mut self, count: u32, targets: &[String]) {
        let mut indices: Vec<u16> = targets
            .iter()
            .filter_map(|k| k.parse::<u16>().ok())
            .filter(|&n| (1..=count as u16).contains(&n))
            .collect();
        indices.sort_unstable();
        indices.dedup();
        if indices.is_empty() {
            return;
        }
        let min_del = indices[0];
        let remaining = (count as usize).saturating_sub(indices.len()).max(1) as u16;
        self.fl_edit(json!({"op":"delete_mixer_tracks","inserts":indices}));
        let next = min_del.min(remaining).to_string();
        self.select_only(&next);
        self.fl.mixer.reveal = Some(next);
    }

    /// Reorders selected numeric inserts by `delta` (-1 left, +1 right) and
    /// moves the selection along with them.
    fn reorder_selected(&mut self, count: u32, delta: i32) {
        let indices: Vec<u16> = self
            .fl
            .mixer
            .selected
            .iter()
            .filter_map(|k| k.parse::<u16>().ok())
            .filter(|&n| (1..=count as u16).contains(&n))
            .collect();
        if indices.is_empty() {
            return;
        }
        let map = reordered_positions(count as u16, &indices, delta);
        if map.iter().all(|(a, b)| a == b) {
            return;
        }
        self.fl_edit(json!({"op":"reorder_inserts","inserts":indices,"delta":delta}));
        let mut next_sel = BTreeSet::new();
        for k in &self.fl.mixer.selected {
            if let Ok(n) = k.parse::<u16>() {
                if let Some(&to) = map.get(&n) {
                    next_sel.insert(to.to_string());
                    continue;
                }
            }
            next_sel.insert(k.clone());
        }
        if let Ok(n) = self.fl.insert.parse::<u16>() {
            if let Some(&to) = map.get(&n) {
                let to_key = to.to_string();
                self.select_insert(&to_key);
                self.fl.mixer.last_primary = to_key.clone();
                self.fl.mixer.reveal = Some(to_key);
            }
        }
        self.fl.mixer.selected = next_sel;
    }

    /// Resets one or more inserts back to FL Studio defaults.
    fn reset_inserts(&mut self, targets: &[String]) {
        for key in targets {
            self.fl_edit(json!({"op":"insert","insert":key,"reset":true}));
        }
    }

    /// Routes the given non-master inserts exclusively to the next free insert.
    fn create_submix(&mut self, d: &Pages, targets: &[String]) {
        let sources: Vec<String> = targets
            .iter()
            .filter(|k| k.as_str() != "backing")
            .cloned()
            .collect();
        if sources.is_empty() {
            return;
        }
        let is_used = |n: u32| -> bool {
            let k = n.to_string();
            d.score["tracks"].get(&k).is_some()
                || d.view.rack.iter().any(|c| c.insert == k)
                || d.view.audio.iter().any(|a| a.insert == k)
                || sources.contains(&k)
        };
        let Some(dst_num) = (1..=INSERTS).find(|&n| !is_used(n)) else {
            self.status = "No free mixer insert available for submix.".into();
            return;
        };
        let dst = dst_num.to_string();
        if sources.iter().any(|src| would_cycle(&d.score, src, &dst)) {
            self.status = "Cannot create submix: routing cycle.".into();
            return;
        }
        let name = (1..)
            .map(|n| {
                if n == 1 {
                    "Submix".to_owned()
                } else {
                    format!("Submix {n}")
                }
            })
            .find(|cand| !d.view.mixer.iter().any(|m| m.name == *cand))
            .unwrap();
        let mut edits = vec![json!({"path":["tracks",dst],"value":{"name":name}})];
        let sends = BTreeMap::from([(dst.clone(), 1.0)]);
        for src in &sources {
            if d.score["tracks"].get(src).is_some() {
                edits.push(json!({"path":["tracks",src,"sends"],"value":sends}));
            } else {
                edits.push(json!({"path":["tracks",src],"value":{"sends":sends}}));
            }
        }
        if dst_num > u32::from(d.view.inserts) {
            edits.push(json!({"path":["playlist","inserts"],"value":dst_num}));
        }
        self.fl_edit(json!({"op":"arrange","edits":edits}));
        self.select_only(&dst);
        self.fl.mixer.reveal = Some(dst);
    }

    /// Handles Mixer keyboard shortcuts while the Mixer window has focus.
    fn mixer_keys(&mut self, ui: &Ui, d: &Pages, count: u32, lanes: &Lanes) {
        if self.editing_paused()
            || ui.ctx().wants_keyboard_input()
            || self.fl.rename.target.is_some()
            || self.fl.filter_group_prompt.is_some()
            || self.fl.save_plugin_prompt.is_some()
            || !self.fl.type_value.path.is_empty()
            || self.fl.mixer.delay_dialog.is_some()
        {
            return;
        }
        let events = ui.input(|i| i.events.clone());
        for ev in events {
            let eframe::egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = ev
            else {
                continue;
            };
            let ctrl = modifiers.ctrl || modifiers.command;
            let shift = modifiers.shift;
            let alt = modifiers.alt;

            // Layout & inspector toggles.
            if key == Key::Enter && !repeat {
                if ctrl && !shift && !alt {
                    self.fl.mixer.inspector_hidden = !self.fl.mixer.inspector_hidden;
                    continue;
                }
                if shift && !ctrl && !alt {
                    self.fl.mixer.wide = !self.fl.mixer.wide;
                    continue;
                }
            }

            // Reorder selected inserts left/right: Alt+Left / Alt+Right.
            if alt && !ctrl && !shift && matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                let delta = if key == Key::ArrowLeft { -1 } else { 1 };
                self.reorder_selected(count, delta);
                continue;
            }

            // Navigation: Left/Right (±1), Up/Down (±4), Home (Master).
            if !ctrl && !alt && !shift {
                match key {
                    Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
                        let step: isize = match key {
                            Key::ArrowLeft => -1,
                            Key::ArrowRight => 1,
                            Key::ArrowUp => -4,
                            _ => 4,
                        };
                        let cur = lanes
                            .order
                            .iter()
                            .position(|k| *k == self.fl.insert)
                            .unwrap_or(0);
                        let max_idx = lanes.order.len().saturating_sub(1);
                        let next_idx = (cur as isize + step).clamp(0, max_idx as isize) as usize;
                        if let Some(next_key) = lanes.order.get(next_idx) {
                            let next_key = next_key.clone();
                            self.select_only(&next_key);
                            self.fl.mixer.reveal = Some(next_key);
                        }
                        continue;
                    }
                    Key::Home if !repeat => {
                        self.select_only("backing");
                        self.fl.mixer.scroll = 0.;
                        continue;
                    }
                    Key::Delete if !repeat => {
                        let targets: Vec<String> = self.fl.mixer.selected.iter().cloned().collect();
                        self.delete_tracks(count, &targets);
                        continue;
                    }
                    Key::S if !repeat => {
                        self.trigger_solo_selected(false);
                        continue;
                    }
                    _ => {}
                }
            }

            // Alt+S: Alt-solo selected insert(s) keeping upstream sources.
            if key == Key::S && alt && !ctrl && !shift && !repeat {
                self.trigger_solo_selected(true);
                continue;
            }

            // Ctrl+A: select all visible inserts.
            if key == Key::A && ctrl && !shift && !alt && !repeat {
                self.fl.mixer.selected.clear();
                for n in 1..=count {
                    self.fl.mixer.selected.insert(n.to_string());
                }
                if self.fl.insert == "backing" && count >= 1 {
                    self.select_insert("1");
                    self.fl.mixer.last_primary = "1".into();
                }
                self.fl.mixer.anchor = Some(self.fl.insert.clone());
                continue;
            }

            // Channel <-> Mixer routing shortcuts: Ctrl+L, Ctrl+Shift+L, Alt+L, Ctrl+Alt+L.
            if key == Key::L && !repeat {
                if ctrl && !shift && !alt {
                    if d.view.rack.iter().any(|c| c.id == self.fl.channel) {
                        self.fl_edit(json!({
                            "op": "channel",
                            "channel": self.fl.channel,
                            "insert": self.fl.insert
                        }));
                    }
                    continue;
                }
                if ctrl && shift && !alt {
                    self.route_channels_sequential(d);
                    continue;
                }
                if alt && !ctrl && !shift {
                    let matching: Vec<&str> = d
                        .view
                        .rack
                        .iter()
                        .filter(|c| c.insert == self.fl.insert)
                        .map(|c| c.id.as_str())
                        .collect();
                    if !matching.is_empty() {
                        let next_ch = matching
                            .iter()
                            .position(|&id| id == self.fl.channel)
                            .map_or(0, |i| (i + 1) % matching.len());
                        self.fl.channel = matching[next_ch].to_owned();
                    }
                    continue;
                }
                if ctrl && alt && !shift {
                    let target = self.fl.insert.clone();
                    let sources: Vec<String> = (1..=count)
                        .map(|n| n.to_string())
                        .filter(|k| *k != target && insert_sends(&d.score, k).contains_key(&target))
                        .collect();
                    if let Some(first) = sources.first().cloned() {
                        self.fl.mixer.selected = sources.into_iter().collect();
                        self.select_insert(&first);
                        self.fl.mixer.last_primary = first.clone();
                        self.fl.mixer.anchor = Some(first.clone());
                        self.fl.mixer.reveal = Some(first);
                    } else {
                        self.status =
                            format!("No mixer tracks routed into {}.", insert_label(d, &target));
                    }
                    continue;
                }
            }

            // FX slot quick keys: 1..=0 toggle, Ctrl+1..=0 solo slot, Ctrl+` enable all 10.
            if !repeat && !alt && !shift {
                if key == Key::Backtick && ctrl {
                    self.enable_all_fx_slots(d);
                    continue;
                }
                let slot_num = match key {
                    Key::Num1 => Some(1),
                    Key::Num2 => Some(2),
                    Key::Num3 => Some(3),
                    Key::Num4 => Some(4),
                    Key::Num5 => Some(5),
                    Key::Num6 => Some(6),
                    Key::Num7 => Some(7),
                    Key::Num8 => Some(8),
                    Key::Num9 => Some(9),
                    Key::Num0 => Some(10),
                    _ => None,
                };
                if let Some(n) = slot_num {
                    if ctrl {
                        self.solo_fx_slot(d, n - 1);
                    } else {
                        let sel = self.fl.insert.clone();
                        let r = row(d, &sel);
                        if let Some(Some(fx)) = r.slots.get(n - 1) {
                            self.fl_edit(json!({
                                "op": "route_effect",
                                "track": sel,
                                "slot": n,
                                "connected": !fx.enabled
                            }));
                        }
                    }
                }
            }
        }
    }

    /// Solos all currently selected inserts (or the primary insert).
    fn trigger_solo_selected(&mut self, alt: bool) {
        if self.fl.mixer.selected.len() > 1 {
            let list: Vec<String> = self.fl.mixer.selected.iter().cloned().collect();
            self.fl_edit(json!({"op":"solo_insert","inserts":list,"alt":alt}));
        } else {
            self.fl_edit(json!({"op":"solo_insert","insert":self.fl.insert,"alt":alt}));
        }
    }

    /// Routes Channel rack channels sequentially starting at the selected insert (`Ctrl+Shift+L`).
    fn route_channels_sequential(&mut self, d: &Pages) {
        if d.view.rack.is_empty() {
            return;
        }
        let start_idx = d
            .view
            .rack
            .iter()
            .position(|c| c.id == self.fl.channel)
            .unwrap_or(0);
        let start_insert = self.fl.insert.parse::<u32>().unwrap_or(1);
        let mut tmp = d.score.clone();
        let mut edits = vec![];
        let mut highest = d.view.inserts;
        for (offset, ch) in d.view.rack[start_idx..].iter().enumerate() {
            let n = start_insert + offset as u32;
            if n > INSERTS {
                break;
            }
            let dst = n.to_string();
            let Ok(pl) = Playlist::read(&tmp) else {
                break;
            };
            if let Ok(step) = pl.route_edits(&tmp, &ch.id, &dst) {
                if !step.is_empty() {
                    if let Ok(next) = philoop_music::project_edits(&tmp, &step) {
                        tmp = next;
                        edits.extend(step);
                        highest = highest.max(n as u16);
                    }
                }
            }
        }
        if highest > d.view.inserts {
            edits.push(json!({"path":["playlist","inserts"],"value":highest}));
        }
        if !edits.is_empty() {
            self.fl_edit(json!({"op":"arrange","edits":edits}));
        }
    }

    /// Solos occupied FX slot `idx` (`0..10`) on the selected insert in one undoable edit.
    fn solo_fx_slot(&mut self, d: &Pages, idx: usize) {
        let key = self.fl.insert.clone();
        let mut slots = resolve_slots(&d.score, &d.playlist.bypassed, &d.playlist.fx, &key);
        if slots.get(idx).and_then(Option::as_ref).is_none() {
            return;
        }
        let already = slots[idx].as_ref().is_some_and(|(_, on, _)| *on)
            && slots
                .iter()
                .take(VISIBLE_SLOTS)
                .enumerate()
                .all(|(i, s)| i == idx || s.as_ref().is_none_or(|(_, on, _)| !*on));
        for (i, entry) in slots.iter_mut().take(VISIBLE_SLOTS).enumerate() {
            if let Some((_, on, _)) = entry {
                *on = already || i == idx;
            }
        }
        let edits = commit_slots_edits(&key, &slots, &d.playlist.bypassed, &d.playlist.fx);
        if !edits.is_empty() {
            self.fl_edit(json!({"op":"arrange","edits":edits}));
        }
    }

    /// Enables all occupied FX slots in `1..=10` on the selected insert (`Ctrl+\``).
    fn enable_all_fx_slots(&mut self, d: &Pages) {
        let key = self.fl.insert.clone();
        let mut slots = resolve_slots(&d.score, &d.playlist.bypassed, &d.playlist.fx, &key);
        let mut changed = false;
        for (_, on, _) in slots.iter_mut().take(VISIBLE_SLOTS).flatten() {
            if !*on {
                *on = true;
                changed = true;
            }
        }
        if changed {
            let edits = commit_slots_edits(&key, &slots, &d.playlist.bypassed, &d.playlist.fx);
            if !edits.is_empty() {
                self.fl_edit(json!({"op":"arrange","edits":edits}));
            }
        }
    }

    /// Handles a knob, fader, or slider with no-op return cancellation and FL's
    /// right-click value menu. When `route_fallback` is `Some((src, dst))`,
    /// commits directly via `route_insert` (used before a custom send DAG exists).
    #[allow(clippy::too_many_arguments)]
    fn mixer_control_menu(
        &mut self,
        ui: &mut Ui,
        path: &[&str],
        label: &str,
        from: f64,
        mut live: Live,
        default: f64,
        min: f64,
        max: f64,
        percent: bool,
        route_fallback: Option<(&str, &str)>,
    ) {
        if live.commit && (live.value - from).abs() < 1e-9 {
            live.commit = false;
            live.cancel = true;
        }
        if let Some((src, dst)) = route_fallback {
            let make_op = |v: f64| {
                json!({
                    "op": "route_insert",
                    "insert": src,
                    "mode": "send",
                    "target": dst,
                    "gain": v
                })
            };
            if let Some(hint) = &live.hint {
                self.hint(hint.clone());
            }
            if live.commit {
                self.fl_edit(make_op(live.value));
            }
            let popup = live.response.id.with("val-menu");
            if live.menu {
                ui.memory_mut(|m| m.open_popup(popup));
            }
            let mut commit = None;
            let copied = self.fl.clipboard.value;
            popup_below_widget(
                ui,
                popup,
                &live.response,
                PopupCloseBehavior::CloseOnClick,
                |ui| {
                    ui.set_min_width(136.);
                    if ui.button("Reset").clicked() {
                        commit = Some(default);
                    }
                    if ui.button("Copy value").clicked() {
                        self.fl.clipboard.value = Some(live.value);
                    }
                    if ui
                        .add_enabled(copied.is_some(), Button::new("Paste value"))
                        .clicked()
                    {
                        if let Some(v) = copied {
                            commit = Some(v.clamp(min, max));
                        }
                    }
                },
            );
            if let Some(v) = commit {
                self.fl_edit(make_op(v));
            }
            return;
        }
        self.fl_control_menu(ui, path, label, &live, default, min, max, percent);
    }

    /// The track inspector: Input, 25 fixed FX slots (10 visible in scroll area),
    /// 3-band Track EQ with live curve preview, and Output.
    fn inspector(&mut self, ui: &mut Ui, s: &Song, d: &Pages, r: Rect) {
        let key = self.fl.insert.clone();
        let track = row(d, &key);
        let p = ui.painter().clone();
        p.block(r, 0, rgb(0x232428));
        if self.fl.mixer.inspector_right {
            p.rule(r.left_top(), r.left_bottom(), rgb(0x111214));
        } else {
            p.rule(r.right_top(), r.right_bottom(), rgb(0x111214));
        }

        let inner = r.shrink2(vec2(6., 5.));
        let input = Rect::from_min_size(inner.min, vec2(inner.width(), 22.));
        let output = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 22.), inner.max);

        // Input: channels and audio clips routed into this insert.
        let mut sources: Vec<String> = d
            .view
            .rack
            .iter()
            .filter(|c| c.insert == key)
            .map(|c| c.name.clone())
            .collect();
        for a in d.view.audio.iter().filter(|a| a.insert == key) {
            if !sources.contains(&a.take) {
                sources.push(a.take.clone());
            }
        }
        let in_text = if sources.is_empty() {
            "(none)".to_owned()
        } else {
            sources.join(", ")
        };
        field(&p, input, ph::SIGN_IN, &in_text, sources.is_empty());
        self.pages.probe("mixer-input", input.center());
        if ui
            .interact(input, Id::new("mixer-input"), Sense::hover())
            .hovered()
        {
            self.hint(format!("Input: {in_text}"));
        }

        // Output: outgoing send target summary or Out 1 - Out 2 on Master.
        let out_text = sends_summary(d, &key, &track.sends);
        let out_quiet = out_text == "(none)";
        field(&p, output, ph::SIGN_OUT, &out_text, out_quiet);
        self.pages.probe("mixer-output", output.center());
        if ui
            .interact(output, Id::new("mixer-output"), Sense::hover())
            .hovered()
        {
            self.hint(format!("Output: {out_text}"));
        }

        // Split middle space between 25 fixed FX slots (showing 10 at once) and 3-band EQ.
        let mid_top = input.bottom() + 5.;
        let mid_bot = output.top() - 5.;
        let avail = (mid_bot - mid_top).max(40.);
        let eq_h = if avail >= 280. {
            136.
        } else if avail >= 190. {
            (avail * 0.38).clamp(80., 136.)
        } else {
            0.
        };
        let slots_h = (avail - if eq_h > 0. { eq_h + 6. } else { 0. }).max(40.);
        let slots_rect =
            Rect::from_min_size(pos2(inner.left(), mid_top), vec2(inner.width(), slots_h));

        // 25 fixed FX slots inside a vertical ScrollArea (10 visible at once).
        let slot_gap = 2.;
        let slot_h = ((slots_rect.height() - (VISIBLE_SLOTS as f32 - 1.) * slot_gap)
            / VISIBLE_SLOTS as f32)
            .clamp(14., 22.);
        let mut slot_rects: Vec<(usize, Rect)> = Vec::with_capacity(FX_SLOTS);
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt("mixer-slots-area")
                .max_rect(slots_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        child.set_clip_rect(ui.clip_rect().intersect(slots_rect));
        // Reserve a non-floating scrollbar strip so it never covers slot lights.
        child.spacing_mut().scroll.floating = false;
        child.spacing_mut().scroll.bar_width = 6.;
        child.spacing_mut().scroll.bar_inner_margin = 3.;
        child.spacing_mut().scroll.bar_outer_margin = 1.;
        ScrollArea::vertical()
            .id_salt("mixer-slots-scroll")
            .max_height(slots_rect.height())
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(&mut child, |ui| {
                ui.spacing_mut().item_spacing.y = slot_gap;
                let w = (ui.available_width() - 2.).max(40.);
                for (i, slot) in track.slots.iter().enumerate().take(FX_SLOTS) {
                    let (at, _) = ui.allocate_exact_size(vec2(w, slot_h), Sense::hover());
                    slot_rects.push((i, at));
                    let shown = at.intersect(ui.clip_rect());
                    if shown.is_positive() {
                        self.fl.mixer.drops.push((shown, key.clone(), Some(i)));
                    }
                    self.slot(ui, d, &key, slot.as_ref(), i, at);
                }
            });

        // Finish any FX slot drag-and-drop gesture.
        if let Some((drag_key, from)) = self.fl.mixer.slot_drag.clone() {
            if drag_key != key || ui.input(|i| i.key_pressed(Key::Escape)) {
                self.fl.mixer.slot_drag = None;
            } else if !ui.input(|i| i.pointer.primary_down()) {
                self.fl.mixer.slot_drag = None;
                if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
                    if let Some((to, _)) = slot_rects.iter().find(|(_, rect)| rect.contains(pos)) {
                        if *to != from {
                            self.fl_edit(json!({
                                "op": "move_effect",
                                "insert": key,
                                "from": from + 1,
                                "to": *to + 1
                            }));
                        }
                    }
                }
            }
        }

        // 3-band Track EQ below slots, above Output.
        if eq_h > 0. {
            let eq_rect = Rect::from_min_max(
                pos2(inner.left(), slots_rect.bottom() + 6.),
                pos2(inner.right(), mid_bot),
            );
            self.track_eq_panel(ui, s, &key, &track.eq, eq_rect);
        }
    }

    /// One fixed FX slot (`0..25`): `▸` menu, effect name or italic `"Slot N"`,
    /// per-slot wet/dry mix knob, enable light, drag-and-drop & `Shift+wheel`.
    fn slot(&mut self, ui: &mut Ui, d: &Pages, key: &str, slot: Option<&Slot>, i: usize, r: Rect) {
        let n = i + 1;
        let id = Id::new(("mixer-slot", key, i));
        let row = ui.interact(r, id, Sense::click_and_drag());
        let opener = Rect::from_min_size(r.min, vec2(16., r.height()));
        let open = ui.interact(opener, id.with("menu"), Sense::click());
        let light_rect = Rect::from_center_size(pos2(r.right() - 8., r.center().y), vec2(11., 11.));
        let mix_sz = (r.height() - 2.).clamp(12., 16.);
        let mix_rect = Rect::from_center_size(
            pos2(light_rect.left() - mix_sz * 0.5 - 3., r.center().y),
            vec2(mix_sz, mix_sz),
        );
        let name_rect = Rect::from_min_max(
            pos2(opener.right() + 2., r.top()),
            pos2(mix_rect.left() - 3., r.bottom()),
        );

        let dragging_here = self
            .fl
            .mixer
            .slot_drag
            .as_ref()
            .is_some_and(|(k, from)| k == key && *from != i)
            && ui.rect_contains_pointer(r);
        let hot = row.hovered() || open.hovered();
        if hot {
            self.hint(match slot {
                Some(fx) if fx.enabled => {
                    format!(
                        "Slot {n}: {} · Click to open, light to bypass, Shift+wheel or drag to move",
                        fx.id
                    )
                }
                Some(fx) => {
                    format!(
                        "Slot {n}: {} (bypassed) · Click to open, light to enable",
                        fx.id
                    )
                }
                None => format!("Slot {n}: empty · Click ▸ to choose an effect"),
            });
        }

        let p = ui.painter().clone();
        let fill = match (slot.is_some(), hot) {
            (true, false) => rgb(0x2e3035),
            (true, true) => rgb(0x383a40),
            (false, false) => rgb(0x28292e),
            (false, true) => rgb(0x313338),
        };
        p.block(r, 2, fill);
        p.outline(r, 2, if dragging_here { GREEN } else { rgb(0x18191c) });

        // `▸` opener triangle.
        let c = opener.center();
        p.add(Shape::convex_polygon(
            vec![c + vec2(-2., -3.5), c + vec2(3., 0.), c + vec2(-2., 3.5)],
            if open.hovered() { WHITE } else { QUIET },
            Stroke::NONE,
        ));

        // Slot name or italic "Slot N".
        let ink = p.with_clip_rect(name_rect.intersect(ui.clip_rect()));
        match slot {
            Some(fx) => ink.label(
                pos2(name_rect.left(), name_rect.center().y),
                Align2::LEFT_CENTER,
                &fx.id,
                12.,
                if fx.enabled { WHITE } else { QUIET },
            ),
            None => {
                let g = italic(ui, &format!("Slot {n}"), 12., rgb(0x7d8188));
                ink.galley(
                    pos2(name_rect.left(), name_rect.center().y - g.size().y / 2.),
                    g,
                    QUIET,
                );
            }
        }
        self.pages
            .probe(&format!("mixer-slot-{n}"), name_rect.center());
        self.pages
            .probe(&format!("mixer-slot-menu-{n}"), opener.center());

        // Per-slot wet/dry mix knob.
        let mix_probe = format!("mixer-slot-mix-{n}");
        match slot {
            Some(fx) => {
                let title = format!("Slot {n}: {} mix", fx.id);
                let live =
                    Knob::mix(&title, fx.mix)
                        .probe(&mix_probe)
                        .show(ui, id.with("mix"), mix_rect);
                self.mixer_control_menu(
                    ui,
                    &["playlist", "fx", &fx.id, "mix"],
                    &title,
                    fx.mix,
                    live,
                    1.0,
                    0.0,
                    1.0,
                    true,
                    None,
                );
            }
            None => {
                let _ = Knob::mix(&format!("Slot {n} mix"), 1.0)
                    .enabled(false)
                    .probe(&mix_probe)
                    .show(ui, id.with("mix"), mix_rect);
            }
        }

        // Enable light: empty slots show FL Studio's lit green light; filled slots toggle bypass.
        let light_probe = format!("mixer-slot-light-{n}");
        let on = slot.is_none_or(|fx| fx.enabled);
        let lit = Light::new(on)
            .probe(&light_probe)
            .show(ui, id.with("light"), light_rect);
        if let (Some(fx), true) = (slot, lit.response.hovered()) {
            self.hint(format!(
                "Slot {n}: {} · {}",
                fx.id,
                if fx.enabled { "Bypass" } else { "Enable" }
            ));
        }
        if let (Some(fx), true) = (slot, lit.toggle) {
            self.fl_edit(json!({
                "op": "route_effect",
                "track": key,
                "slot": n,
                "connected": !fx.enabled
            }));
        }

        // Shift+wheel over a filled slot reorders it up/down without scrolling the list.
        if slot.is_some() && ui.rect_contains_pointer(r) && !ui.rect_contains_pointer(mix_rect) {
            let (shift, wheel) = ui.input(|inp| {
                (
                    inp.modifiers.shift,
                    inp.raw_scroll_delta.y + inp.raw_scroll_delta.x,
                )
            });
            if shift && wheel != 0. {
                ui.input_mut(|inp| {
                    inp.raw_scroll_delta = Vec2::ZERO;
                    inp.smooth_scroll_delta = Vec2::ZERO;
                });
                let to = if wheel > 0. {
                    i.saturating_sub(1)
                } else {
                    (i + 1).min(FX_SLOTS - 1)
                };
                if to != i {
                    self.fl_edit(json!({
                        "op": "move_effect",
                        "insert": key,
                        "from": n,
                        "to": to + 1
                    }));
                }
            }
        }

        // Drag-and-drop reorder start on a filled slot, or primary click on its name to open its window.
        if let Some(fx) = slot {
            if row.drag_started() {
                self.fl.mixer.slot_drag = Some((key.to_owned(), i));
            }
            if row.clicked()
                && !open.clicked()
                && row
                    .interact_pointer_pos()
                    .is_some_and(|pt| name_rect.contains(pt))
            {
                self.toggle_window(Win::Effect(fx.id.clone()));
            }
        }

        // Slot `▸` or right-click menu.
        let popup = id.with("popup");
        if open.clicked() || row.secondary_clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let is_pact = slot
            .as_ref()
            .is_some_and(|fx| d.score["effects"][&fx.id]["op"] == "pact");
        let shown = popup_below_widget(
            ui,
            popup,
            &row,
            PopupCloseBehavior::CloseOnClickOutside,
            |ui| slot_menu(ui, slot.is_some(), is_pact, i > 0, i + 1 < FX_SLOTS),
        );
        let Some((act, probes)) = shown else {
            return;
        };
        for (probe, at) in probes {
            self.pages.probe(&probe, at);
        }
        match act {
            Some(SlotAct::Add(kind)) => {
                self.fl_edit_later(json!({
                    "op": "add_effect",
                    "insert": key,
                    "kind": kind,
                    "slot": n
                }));
            }
            Some(SlotAct::AddPact) => {
                #[cfg(not(test))]
                let picked = rfd::FileDialog::new()
                    .set_title("Load PACT effect")
                    .add_filter("PACT plugins", &["pact"])
                    .pick_file();
                #[cfg(test)]
                let picked = self.probes.wav_path.take();
                if let Some(file) = picked {
                    self.fl_edit_later(json!({
                        "op": "add_effect",
                        "insert": key,
                        "pact_file": file,
                        "slot": n
                    }));
                }
            }
            Some(SlotAct::Replace(kind)) => {
                self.fl_edit_later(json!({
                    "op": "replace_effect",
                    "insert": key,
                    "slot": n,
                    "kind": kind
                }));
            }
            Some(SlotAct::ReplacePact) => {
                #[cfg(not(test))]
                let picked = rfd::FileDialog::new()
                    .set_title("Replace with PACT effect")
                    .add_filter("PACT plugins", &["pact"])
                    .pick_file();
                #[cfg(test)]
                let picked = self.probes.wav_path.take();
                if let Some(file) = picked {
                    self.fl_edit_later(json!({
                        "op": "replace_effect",
                        "insert": key,
                        "slot": n,
                        "pact_file": file
                    }));
                }
            }
            Some(SlotAct::SaveLibrary) => {
                if let Some(fx) = slot {
                    let default_name = self
                        .song
                        .as_ref()
                        .and_then(|s| s.workspace.parent())
                        .zip(d.score["effects"][&fx.id]["files"]["bundle"].as_str())
                        .and_then(|(root, rel)| self.fl.plugins.display_name(root, rel))
                        .unwrap_or_else(|| fx.id.clone());
                    self.open_save_plugin_prompt(
                        SavePluginTarget::Effect(fx.id.clone()),
                        default_name,
                    );
                }
            }
            Some(SlotAct::Up) if i > 0 => {
                self.fl_edit(json!({
                    "op": "move_effect",
                    "insert": key,
                    "from": n,
                    "to": n - 1
                }));
            }
            Some(SlotAct::Down) if i + 1 < FX_SLOTS => {
                self.fl_edit(json!({
                    "op": "move_effect",
                    "insert": key,
                    "from": n,
                    "to": n + 1
                }));
            }
            Some(SlotAct::Delete) if slot.is_some() => {
                self.fl_edit(json!({
                    "op": "remove_effect",
                    "insert": key,
                    "slot": n
                }));
            }
            _ => {}
        }
    }

    /// 3-band Track EQ panel: frequency-response curve, 3 dB sliders, 3 Hz knobs,
    /// 3 bandwidth knobs, and right-click `Reset EQ`.
    fn track_eq_panel(&mut self, ui: &mut Ui, s: &Song, key: &str, bands: &[EqBand; 3], r: Rect) {
        let p = ui.painter().clone();
        p.block(r, 3, rgb(0x1b1c20));
        p.outline(r, 3, rgb(0x2f3138));
        let eq_bg = ui.interact(r, Id::new(("mixer-eq-bg", key)), Sense::click());
        let inner = r.shrink(4.);
        let curve_h = (inner.height() * 0.42).clamp(32., 54.);
        let curve_rect = Rect::from_min_size(inner.min, vec2(inner.width(), curve_h));
        let ctrl_rect = Rect::from_min_max(pos2(inner.left(), curve_rect.bottom() + 4.), inner.max);

        // Run sliders and knobs first so the curve reflects live dragged values immediately.
        let mut live_bands = *bands;
        let band_colors = [rgb(0x5bb2e6), GREEN, ORANGE];
        let col_w = ctrl_rect.width() / 3.;
        for i in 0..3 {
            let bx = ctrl_rect.left() + i as f32 * col_w;
            let band_r = Rect::from_min_size(
                pos2(bx, ctrl_rect.top()),
                vec2(col_w - 2., ctrl_rect.height()),
            );
            let idx_str = i.to_string();
            let b_name = EQ_BAND_NAMES[i];

            // Vertical dB slider on the left of each band column.
            let slider_w = (band_r.width() * 0.30).clamp(14., 18.);
            let slider_r = Rect::from_min_max(
                pos2(band_r.left() + 1., band_r.top()),
                pos2(band_r.left() + 1. + slider_w, band_r.bottom() - 11.),
            );
            let db_label = format!("EQ {b_name} gain");
            let (db_live, cap_pos) = eq_slider(
                ui,
                Id::new(("mixer-eq-db", key, i)),
                slider_r,
                &db_label,
                bands[i].db,
                band_colors[i],
            );
            self.pages.probe(&format!("mixer-eq-db-{i}"), cap_pos);
            live_bands[i].db = db_live.value;
            self.mixer_control_menu(
                ui,
                &["tracks", key, "eq", &idx_str, "db"],
                &db_label,
                bands[i].db,
                db_live,
                0.0,
                -EQ_MAX_DB,
                EQ_MAX_DB,
                false,
                None,
            );
            p.label(
                pos2(slider_r.center().x, band_r.bottom() - 5.),
                Align2::CENTER_CENTER,
                EQ_BAND_SHORT[i],
                9.,
                QUIET,
            );

            // Frequency knob (top) and Width knob (bottom) on the right of each band column.
            let right_cx = (slider_r.right() + band_r.right()) * 0.5 + 1.;
            let half_h = band_r.height() * 0.5;
            let knob_sz = (half_h - 4.)
                .min(band_r.right() - slider_r.right() - 4.)
                .clamp(16., 24.);
            let hz_rect = Rect::from_center_size(
                pos2(right_cx, band_r.top() + half_h * 0.5),
                vec2(knob_sz, knob_sz),
            );
            let hz_label = format!("EQ {b_name} frequency");
            let hz_probe = format!("mixer-eq-hz-{i}");
            let hz_live = Knob::eq_freq(&hz_label, bands[i].hz, DEFAULT_EQ_HZ[i])
                .probe(&hz_probe)
                .show(ui, Id::new(("mixer-eq-hz", key, i)), hz_rect);
            live_bands[i].hz = hz_live.value;
            self.mixer_control_menu(
                ui,
                &["tracks", key, "eq", &idx_str, "hz"],
                &hz_label,
                bands[i].hz,
                hz_live,
                DEFAULT_EQ_HZ[i],
                EQ_MIN_HZ,
                EQ_MAX_HZ,
                false,
                None,
            );

            let bw_rect = Rect::from_center_size(
                pos2(right_cx, band_r.top() + half_h * 1.5),
                vec2(knob_sz, knob_sz),
            );
            let bw_label = format!("EQ {b_name} bandwidth");
            let bw_probe = format!("mixer-eq-width-{i}");
            let bw_live = Knob::level(&bw_label, bands[i].width, 0.0..=1.0, DEFAULT_EQ_WIDTH)
                .arc_color(band_colors[i])
                .probe(&bw_probe)
                .show(ui, Id::new(("mixer-eq-width", key, i)), bw_rect);
            live_bands[i].width = bw_live.value;
            self.mixer_control_menu(
                ui,
                &["tracks", key, "eq", &idx_str, "width"],
                &bw_label,
                bands[i].width,
                bw_live,
                DEFAULT_EQ_WIDTH,
                0.0,
                1.0,
                true,
                None,
            );
        }

        // Interactive frequency-response curve preview (log 20 Hz..20 kHz, -18..+18 dB).
        let curve_id = Id::new(("mixer-eq-curve", key));
        let curve_resp = ui.interact(curve_rect, curve_id, Sense::click_and_drag());
        self.pages.probe("mixer-eq-curve", curve_rect.center());
        let plot = curve_rect.shrink(2.);
        let db_to_y = |db: f64| -> f32 {
            let t = ((db + EQ_MAX_DB) / (2.0 * EQ_MAX_DB)).clamp(0., 1.) as f32;
            plot.bottom() - t * plot.height()
        };
        let hz_to_x = |hz: f64| -> f32 {
            let t = ((hz.clamp(20.0, 20_000.0) / 20.0).ln() / (20_000.0_f64 / 20.0).ln()) as f32;
            plot.left() + t * plot.width()
        };

        // Direct drag on the curve edits the nearest band's gain live; double-click resets EQ.
        let ctx = ui.ctx().clone();
        let (ptr_pos, primary_pressed, primary_down, esc) = ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_down(PointerButton::Primary),
                i.key_pressed(Key::Escape),
            )
        });
        let mut curve_hold = ctx.data(|data| data.get_temp::<EqCurveHold>(curve_id));
        if curve_hold.is_none()
            && ui.is_enabled()
            && curve_resp.is_pointer_button_down_on()
            && primary_pressed
        {
            if let Some(pos) = ptr_pos {
                let nearest = (0..3)
                    .min_by(|&a, &b| {
                        (hz_to_x(bands[a].hz) - pos.x)
                            .abs()
                            .total_cmp(&(hz_to_x(bands[b].hz) - pos.x).abs())
                    })
                    .unwrap_or(1);
                curve_hold = Some(EqCurveHold {
                    band: nearest,
                    start_db: bands[nearest].db,
                    now_db: bands[nearest].db,
                    moved: false,
                    cancelled: false,
                });
            }
        }
        if let Some(mut h) = curve_hold {
            let idx_str = h.band.to_string();
            if (esc || !ui.is_enabled()) && !h.cancelled {
                h.cancelled = true;
                h.now_db = h.start_db;
                self.fl_ride_cancel();
            } else if let Some(pos) = ptr_pos.filter(|_| !h.cancelled) {
                let norm = f64::from((plot.bottom() - pos.y) / plot.height().max(1.));
                let db = ((norm * 2.0 - 1.0) * EQ_MAX_DB).clamp(-EQ_MAX_DB, EQ_MAX_DB);
                if (db - h.now_db).abs() > 1e-4 {
                    h.now_db = db;
                    h.moved = true;
                    self.fl_ride(&["tracks", key, "eq", &idx_str, "db"], db);
                }
            }
            live_bands[h.band].db = h.now_db;
            self.hint(format!(
                "EQ {} gain {}",
                EQ_BAND_NAMES[h.band],
                controls::eq_db_text(h.now_db)
            ));
            if !primary_down {
                if h.moved && !h.cancelled && (h.now_db - h.start_db).abs() > 1e-6 {
                    self.fl_ride_commit(&["tracks", key, "eq", &idx_str, "db"], h.now_db);
                } else if h.moved && !h.cancelled {
                    self.fl_ride_cancel();
                }
                curve_hold = None;
            } else {
                curve_hold = Some(h);
            }
        } else if curve_resp.hovered() {
            self.hint("3-band Track EQ · Drag curve to shape, right-click to Reset EQ");
        }
        ctx.data_mut(|data| match curve_hold {
            Some(h) => data.insert_temp(curve_id, h),
            None => data.remove::<EqCurveHold>(curve_id),
        });

        p.block(curve_rect, 2, rgb(0x131417));
        p.outline(curve_rect, 2, rgb(0x2f3138));
        for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
            let y = db_to_y(db).round() + 0.5;
            p.rule(
                pos2(plot.left(), y),
                pos2(plot.right(), y),
                if db == 0.0 {
                    rgb(0x42454f)
                } else {
                    rgb(0x212329)
                },
            );
        }
        for hz in [100.0, 1_000.0, 10_000.0] {
            let x = hz_to_x(hz).round() + 0.5;
            p.rule(pos2(x, plot.top()), pos2(x, plot.bottom()), rgb(0x212329));
        }
        let samples = 64usize;
        let sr = s.rate.max(8000) as f64;
        let mut pts = Vec::with_capacity(samples + 1);
        for k in 0..=samples {
            let frac = k as f64 / samples as f64;
            let hz = 20.0 * (20_000.0_f64 / 20.0).powf(frac);
            let resp_db = eq_response_db(&live_bands, hz, sr);
            pts.push(pos2(
                plot.left() + frac as f32 * plot.width(),
                db_to_y(resp_db),
            ));
        }
        let clipped = p.with_clip_rect(plot.intersect(ui.clip_rect()));
        clipped.add(Shape::line(pts, Stroke::new(1.5_f32, GREEN)));
        for (i, b) in live_bands.iter().enumerate() {
            let pt = pos2(hz_to_x(b.hz), db_to_y(b.db));
            clipped.circle_filled(pt, 2.5, band_colors[i]);
        }

        // Right-click EQ area or curve -> Reset EQ; double-click curve also resets EQ.
        let mut reset = curve_resp.double_clicked();
        let show_eq_menu = |ui: &mut Ui, pages: &mut pages::Editor, do_reset: &mut bool| {
            let sp = ui.spacing_mut();
            sp.interact_size.y = 22.;
            sp.button_padding = vec2(8., 2.);
            let btn = ui.button("Reset EQ");
            pages.probe("mixer-item-reset-eq", btn.rect.center());
            if btn.clicked() {
                *do_reset = true;
                ui.close_menu();
            }
        };
        curve_resp.context_menu(|ui| show_eq_menu(ui, &mut self.pages, &mut reset));
        eq_bg.context_menu(|ui| show_eq_menu(ui, &mut self.pages, &mut reset));
        if reset {
            self.fl_edit(json!({"op":"insert_eq","insert":key,"reset":true}));
        }
    }

    /// `C` (Current) column, Master (`M`), Left-docked inserts, scrollable
    /// Middle inserts with `+`, Right-docked inserts, and interactive cables.
    fn strips(&mut self, ui: &mut Ui, s: &Song, d: &Pages, area: Rect, count: u32, lanes: &Lanes) {
        let strip_w = if self.fl.mixer.wide {
            STRIP_WIDE
        } else {
            STRIP_COMPACT
        };
        let height = area.height() - BAR;
        let p = ui.painter().clone();
        let mut cables = Cables {
            src: None,
            dsts: vec![],
        };

        // 1. `C` (Current) column.
        let mut x = area.left();
        let current_rect = Rect::from_min_size(pos2(x, area.top()), vec2(CURRENT, height));
        self.current_column(ui, d, current_rect);
        x = current_rect.right() + 2.;

        // 2. Master (`M`) strip.
        let master_rect = Rect::from_min_size(pos2(x, area.top()), vec2(strip_w, height));
        self.strip(ui, s, d, "backing", master_rect, count, lanes, &mut cables);
        x = master_rect.right();

        // 3. Left-docked inserts.
        for key in &lanes.left {
            let r_row = row(d, key);
            if r_row.separator {
                let sep = Rect::from_min_size(pos2(x, area.top()), vec2(SEP_BAR, height));
                paint_separator(&p, sep);
                x = sep.right();
            }
            let r = Rect::from_min_size(pos2(x, area.top()), vec2(strip_w, height));
            self.strip(ui, s, d, key, r, count, lanes, &mut cables);
            x = r.right();
        }

        // Left dock divider.
        p.block(
            Rect::from_min_size(pos2(x + 1., area.top()), vec2(DOCK_BAR - 2., area.height())),
            0,
            rgb(0x0e0f11),
        );
        let lane_left = x + DOCK_BAR;

        // Measure Right-docked section width.
        let right_w: f32 = lanes
            .right
            .iter()
            .map(|k| strip_w + if row(d, k).separator { SEP_BAR } else { 0. })
            .sum();
        let has_right = !lanes.right.is_empty();
        let lane_right = if has_right {
            (area.right() - right_w - DOCK_BAR).max(lane_left + strip_w)
        } else {
            area.right()
        };

        // 4. Scrollable Middle lane with separator offsets.
        let lane = Rect::from_min_max(pos2(lane_left, area.top()), pos2(lane_right, area.bottom()));
        let mut offsets: Vec<(String, f32, bool)> = Vec::with_capacity(lanes.middle.len());
        let mut cursor = 0f32;
        for key in &lanes.middle {
            let sep = row(d, key).separator;
            if sep {
                cursor += SEP_BAR;
            }
            offsets.push((key.clone(), cursor, sep));
            cursor += strip_w;
        }
        let total_w = cursor + if count < INSERTS { PLUS } else { 0. };
        let max_scroll = (total_w - lane.width()).max(0.);

        // Honor any pending scroll-into-view request.
        if let Some(target) = self.fl.mixer.reveal.take() {
            if let Some((_, off, _)) = offsets.iter().find(|(k, _, _)| *k == target) {
                if *off < self.fl.mixer.scroll {
                    self.fl.mixer.scroll = *off;
                } else if *off + strip_w > self.fl.mixer.scroll + lane.width() {
                    self.fl.mixer.scroll = *off + strip_w - lane.width();
                }
            }
        }
        self.fl.mixer.scroll = self.fl.mixer.scroll.clamp(0., max_scroll);
        let scroll = self.fl.mixer.scroll;

        let mut inner = ui.new_child(UiBuilder::new().max_rect(lane));
        inner.set_clip_rect(ui.clip_rect().intersect(lane));
        for (key, off, has_sep) in &offsets {
            let sx = lane.left() + *off - scroll;
            if *has_sep {
                let sep_r =
                    Rect::from_min_size(pos2(sx - SEP_BAR, lane.top()), vec2(SEP_BAR, height));
                if sep_r.right() >= lane.left() && sep_r.left() <= lane.right() {
                    paint_separator(inner.painter(), sep_r);
                }
            }
            if sx + strip_w < lane.left() || sx > lane.right() {
                continue;
            }
            let r = Rect::from_min_size(pos2(sx, lane.top()), vec2(strip_w, height));
            self.strip(&mut inner, s, d, key, r, count, lanes, &mut cables);
        }

        // `+` button after the last insert: persists `count + 1` via `set_inserts` up to 500.
        let plus_x = lane.left() + cursor - scroll;
        let plus = Rect::from_min_size(pos2(plus_x + 3., lane.top()), vec2(PLUS - 6., HEAD));
        if count < INSERTS && plus.right() > lane.left() && plus.left() < lane.right() {
            let add = inner
                .interact(plus, Id::new("mixer-add"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let ip = inner.painter();
            ip.block(
                plus,
                3,
                if add.hovered() {
                    rgb(0x41444c)
                } else {
                    rgb(0x2c2d32)
                },
            );
            ip.label(plus.center(), Align2::CENTER_CENTER, ph::PLUS, 13., WHITE);
            self.pages.probe("mixer-add", plus.center());
            if add.hovered() {
                self.hint("Add an insert (up to 500)");
            }
            if add.clicked() {
                let next = count + 1;
                self.fl_edit(json!({"op":"set_inserts","count":next}));
                let next_key = next.to_string();
                self.select_only(&next_key);
                self.fl.mixer.reveal = Some(next_key);
                self.fl.mixer.scroll = ((cursor + strip_w + PLUS) - lane.width()).max(0.);
            }
        }

        // Horizontal scroll bar under the middle inserts.
        if max_scroll > 0. {
            let track = Rect::from_min_max(
                pos2(lane.left() + 2., lane.bottom() - BAR + 2.),
                pos2(lane.right() - 2., lane.bottom() - 1.),
            );
            let w = (track.width() * lane.width() / total_w).max(24.);
            let at = track.left() + (track.width() - w) * scroll / max_scroll;
            let thumb = Rect::from_min_size(pos2(at, track.top()), vec2(w, track.height()));
            let grip = ui.interact(thumb, Id::new("mixer-scroll"), Sense::drag());
            self.pages.probe("mixer-scroll", thumb.center());
            p.block(track, 3, rgb(0x141518));
            p.block(
                thumb,
                3,
                if grip.hovered() || grip.dragged() {
                    rgb(0x63666e)
                } else {
                    rgb(0x4a4d54)
                },
            );
            let px = ui.input(|i| i.pointer.latest_pos()).map_or(0., |q| q.x);
            if grip.drag_started() {
                self.fl.mixer.thumb = Some((px, scroll));
            }
            if let (true, Some((from, start))) = (grip.dragged(), self.fl.mixer.thumb) {
                let room = (track.width() - w).max(1.);
                self.fl.mixer.scroll =
                    (start + (px - from) * max_scroll / room).clamp(0., max_scroll);
            }
            if grip.drag_stopped() {
                self.fl.mixer.thumb = None;
            }
        }

        // Wheel over the middle lane scrolls horizontally.
        if ui.rect_contains_pointer(lane) {
            let delta = ui.input(|i| i.raw_scroll_delta);
            if delta != Vec2::ZERO {
                self.fl.mixer.scroll =
                    (self.fl.mixer.scroll - delta.x - delta.y).clamp(0., max_scroll);
                ui.input_mut(|i| {
                    i.raw_scroll_delta = Vec2::ZERO;
                    i.smooth_scroll_delta = Vec2::ZERO;
                });
            }
        }

        // 5. Right-docked section.
        if has_right {
            let mut rx = lane.right();
            p.block(
                Rect::from_min_size(
                    pos2(rx + 1., area.top()),
                    vec2(DOCK_BAR - 2., area.height()),
                ),
                0,
                rgb(0x0e0f11),
            );
            rx += DOCK_BAR;
            for key in &lanes.right {
                if row(d, key).separator {
                    let sep = Rect::from_min_size(pos2(rx, area.top()), vec2(SEP_BAR, height));
                    paint_separator(&p, sep);
                    rx = sep.right();
                }
                let r = Rect::from_min_size(pos2(rx, area.top()), vec2(strip_w, height));
                self.strip(ui, s, d, key, r, count, lanes, &mut cables);
                rx = r.right();
            }
        }

        // 6. Routing cables along the foot rail.
        if !cables.dsts.is_empty() {
            let rail_y = (area.top() + height - 3.).round() + 0.5;
            let src_pt = cables.src.unwrap_or_else(|| {
                // If selected middle strip is scrolled off-screen, anchor wire at lane edge.
                let off_left = offsets
                    .iter()
                    .find(|(k, _, _)| *k == self.fl.insert)
                    .is_some_and(|(_, off, _)| lane.left() + *off - scroll < lane.left());
                pos2(if off_left { lane.left() } else { lane.right() }, rail_y)
            });
            let cable_p = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
            for (dst_pt, audible) in cables.dsts {
                let s_bot = pos2(src_pt.x, rail_y);
                let d_bot = pos2(dst_pt.x, rail_y);
                if audible {
                    let stroke = Stroke::new(1.6_f32, GREEN);
                    if cables.src.is_some() {
                        cable_p.line_segment([src_pt + vec2(0., 4.), s_bot], stroke);
                    }
                    cable_p.line_segment([s_bot, d_bot], stroke);
                    cable_p.line_segment([d_bot, dst_pt + vec2(0., 4.)], stroke);
                } else {
                    let stroke = Stroke::new(1.2_f32, rgb(0x69a8b8));
                    if cables.src.is_some() {
                        cable_p.line_segment([src_pt + vec2(0., 4.), s_bot], stroke);
                    }
                    dashed_line(&cable_p, s_bot, d_bot, 4., 3., stroke);
                    cable_p.line_segment([d_bot, dst_pt + vec2(0., 4.)], stroke);
                }
            }
        }
    }

    /// The `C` (Current) column: live tall stereo meter of the selected insert
    /// beside FL Studio's exact 3 dB scale ticks (`3, 0, 3, 6, ..., 48`).
    fn current_column(&mut self, ui: &mut Ui, d: &Pages, r: Rect) {
        let p = ui.painter().clone();
        p.block(r, 2, rgb(0x1f2024));
        p.outline(r, 2, rgb(0x141518));
        let head = Rect::from_min_size(r.min, vec2(r.width(), HEAD));
        p.block(head, 2, rgb(0x363940));
        p.bold(head.center(), Align2::CENTER_CENTER, "C", 12., WHITE);
        self.pages.probe("mixer-current", head.center());
        if ui
            .interact(head, Id::new("mixer-current-head"), Sense::hover())
            .hovered()
        {
            self.hint(format!(
                "Current meter ({})",
                insert_label(d, &self.fl.insert)
            ));
        }

        let meter_rect = Rect::from_min_max(
            pos2(r.right() - 26., head.bottom() + 6.),
            pos2(
                r.right() - 4.,
                (r.bottom() - FOOT + 14.).max(head.bottom() + 40.),
            ),
        );
        let reading = Meter::new(self.fl_level_insert(&self.fl.insert))
            .probe("mixer-meter-current")
            .show(ui, Id::new("mixer-current-meter"), meter_rect);
        if let Some(level) = reading.hint {
            self.hint(format!(
                "Current ({}) - {level}",
                insert_label(d, &self.fl.insert)
            ));
        }

        // Exact 3 dB scale ticks along the left of the tall meter.
        let inner = meter_rect.shrink(1.);
        for &tick_db in &DB_TICKS {
            let y = inner.bottom()
                - inner.height() * (tick_db as f32 - controls::FLOOR)
                    / (controls::TOP - controls::FLOOR);
            if !(inner.top() + 3.0..=inner.bottom() - 3.0).contains(&y) {
                continue;
            }
            let color = if tick_db > 0 {
                RED
            } else if tick_db == 0 {
                ORANGE
            } else {
                QUIET
            };
            p.rule(
                pos2(meter_rect.left() - 3., y.round() + 0.5),
                pos2(meter_rect.left(), y.round() + 0.5),
                color,
            );
            p.label(
                pos2(meter_rect.left() - 5., y),
                Align2::RIGHT_CENTER,
                &tick_db.abs().to_string(),
                8.5,
                color,
            );
        }

        let short = if self.fl.insert == "backing" {
            "M"
        } else {
            self.fl.insert.as_str()
        };
        p.label(
            pos2(r.center().x, r.bottom() - 12.),
            Align2::CENTER_CENTER,
            short,
            10.,
            QUIET,
        );
    }

    /// One mixer strip: header, name + peak meter, mute/solo/lock light, pan &
    /// stereo separation knobs, DSP mini-toggles, volume fader, send knob & route.
    #[allow(clippy::too_many_arguments)]
    fn strip(
        &mut self,
        ui: &mut Ui,
        s: &Song,
        d: &Pages,
        key: &str,
        r: Rect,
        count: u32,
        lanes: &Lanes,
        cables: &mut Cables,
    ) {
        let row = row(d, key);
        let master = key == "backing";
        let selected = self.fl.insert == key;
        let multi = self.fl.mixer.selected.contains(key);
        let label = insert_label(d, key);
        let any_legacy_solo = d.view.mixer.iter().any(|m| m.key != "backing" && m.solo);
        let heard = !row.mute && (master || !any_legacy_solo || row.solo);
        let tint = row.color.as_deref().and_then(parse_hex_color);

        let b = r.shrink2(vec2(1., 0.));
        let shown = b.intersect(ui.clip_rect());
        if shown.is_positive() {
            self.fl.mixer.drops.push((shown, key.to_owned(), None));
        }
        let id = Id::new(("mixer-strip", key));
        let back = ui.interact(b, id, Sense::click());
        if back.hovered() {
            self.hint(label.clone());
        }

        let p = ui.painter().clone();
        let base_bg = match (selected, multi, back.hovered()) {
            (true, _, _) => rgb(0x2c2e34),
            (false, true, _) => rgb(0x282b31),
            (false, false, true) => rgb(0x26272c),
            (false, false, false) => rgb(0x222327),
        };
        let bg = tint.map_or(base_bg, |c| blend(base_bg, c, 0.16));
        p.block(b, 2, bg);

        let head = Rect::from_min_size(b.min, vec2(b.width(), HEAD));
        let head_base = if selected {
            rgb(0x41444c)
        } else if multi {
            rgb(0x363a42)
        } else {
            rgb(0x2c2d32)
        };
        let head_bg = tint.map_or(head_base, |c| blend(head_base, c, 0.42));
        p.block(head, 2, head_bg);
        if let Some(c) = tint {
            p.block(Rect::from_min_size(head.min, vec2(head.width(), 2.)), 1, c);
        }
        p.bold(
            head.center(),
            Align2::CENTER_CENTER,
            if master { "M" } else { key },
            12.,
            if selected || multi { WHITE } else { QUIET },
        );
        self.pages.probe(&format!("mixer-{key}"), head.center());

        if selected {
            p.outline(b, 2, GREEN);
        } else if multi {
            p.outline(b, 2, GREEN.gamma_multiply(0.6));
        }

        // Layout regions inside strip.
        let wide = self.fl.mixer.wide;
        let foot = Rect::from_min_max(pos2(b.left(), b.bottom() - FOOT), b.max);
        let room = (foot.top() - head.bottom()).max(80.);
        let meter_frac = if wide { 0.38 } else { 0.27 };
        let meter_h = (room * meter_frac).clamp(40., 200.);
        let meter = Rect::from_min_size(
            pos2(b.right() - if wide { 18. } else { 15. }, head.bottom() + 4.),
            vec2(if wide { 14. } else { 12. }, meter_h),
        );

        // Upward track name beside the peak meter.
        let column = Rect::from_min_max(
            pos2(b.left() + 2., meter.top()),
            pos2(meter.left() - 1., meter.bottom()),
        );
        let ink = if selected || multi {
            WHITE
        } else {
            rgb(0xc8ccd2)
        };
        let g = p.layout_no_wrap(row.name.clone(), FontId::proportional(11.5), ink);
        let at = pos2(column.center().x - g.size().y / 2., column.bottom());
        p.with_clip_rect(column.intersect(ui.clip_rect()))
            .add(epaint::TextShape::new(at, g, ink).with_angle(-FRAC_PI_2));

        let reading = Meter::new(self.fl_level_insert(key))
            .probe(&format!("mixer-meter-{key}"))
            .show(ui, id.with("meter"), meter);
        if selected {
            p.outline(meter.expand(1.), 1, GREEN);
        }
        if let Some(level) = reading.hint {
            self.hint(format!("{label} - {level}"));
        }

        // Mute / Solo-by-muting / Alt-solo / Shift-lock light.
        let mute_probe = format!("mixer-mute-{key}");
        let light =
            Rect::from_center_size(pos2(b.center().x, meter.bottom() + 10.), vec2(12., 12.));
        let lit = Light::new(heard)
            .locked(row.locked)
            .probe(&mute_probe)
            .show(ui, id.with("mute"), light);
        if lit.response.hovered() {
            let is_solo_owner = row.solo || d.playlist.solo_insert_owners.contains(key);
            let silenced_by_solo =
                (row.mute && !d.playlist.solo_insert_owners.is_empty() && !is_solo_owner)
                    || (!row.mute && !heard);
            let state = if silenced_by_solo {
                "Silenced by a solo"
            } else if row.mute {
                "Muted"
            } else if is_solo_owner {
                "Soloed"
            } else {
                "On"
            };
            let lock_tag = if row.locked { " (locked)" } else { "" };
            self.hint(format!(
                "{label} - {state}{lock_tag} · Click to mute, right-click or Ctrl+click to solo"
            ));
        }
        if lit.lock {
            self.fl_edit(json!({"op":"insert","insert":key,"locked":!row.locked}));
        } else if lit.alt_solo {
            self.fl_edit(json!({"op":"solo_insert","insert":key,"alt":true}));
        } else if lit.solo {
            self.fl_edit(json!({"op":"solo_insert","insert":key,"alt":false}));
        } else if lit.toggle {
            self.fl_edit(json!({"op":"insert","insert":key,"mute":!row.mute}));
        }

        // Pan knob & Stereo separation knob.
        let (pan_rect, sep_rect, knobs_bottom) = if wide {
            let cy = light.bottom() + 15.;
            let pan_r = Rect::from_center_size(pos2(b.center().x - 14., cy), vec2(24., 24.));
            let sep_r = Rect::from_center_size(pos2(b.center().x + 14., cy), vec2(22., 22.));
            (pan_r, sep_r, pan_r.bottom())
        } else {
            let pan_r =
                Rect::from_center_size(pos2(b.center().x, light.bottom() + 15.), vec2(24., 24.));
            let sep_r =
                Rect::from_center_size(pos2(b.center().x, pan_r.bottom() + 12.), vec2(20., 20.));
            (pan_r, sep_r, sep_r.bottom())
        };

        let pan_probe = format!("mixer-pan-{key}");
        let mut pan_live =
            Knob::pan("Pan", row.pan)
                .probe(&pan_probe)
                .show(ui, id.with("pan"), pan_rect);
        if pressed(ui, &pan_live.response) {
            self.select_if_needed(key);
        }
        pan_live.hint = pan_live.hint.map(|h| format!("{label} - {h}"));
        self.mixer_control_menu(
            ui,
            &["tracks", key, "pan"],
            &format!("{label} Pan"),
            row.pan,
            pan_live,
            0.0,
            -1.0,
            1.0,
            true,
            None,
        );

        let sep_probe = format!("mixer-sep-{key}");
        let mut sep_live = Knob::stereo_sep("Stereo separation", row.stereo_sep)
            .probe(&sep_probe)
            .show(ui, id.with("sep"), sep_rect);
        if pressed(ui, &sep_live.response) {
            self.select_if_needed(key);
        }
        sep_live.hint = sep_live.hint.map(|h| format!("{label} - {h}"));
        self.mixer_control_menu(
            ui,
            &["tracks", key, "stereo_sep"],
            &format!("{label} Stereo separation"),
            row.stereo_sep,
            sep_live,
            0.0,
            -1.0,
            1.0,
            true,
            None,
        );

        // Strip DSP mini-toggles: Reverse polarity, Swap L/R, Master FX enable, Delay clock.
        let toggles_top = knobs_bottom + 3.;
        let toggles_h = if wide { 15. } else { 30. };
        let show_toggles = foot.top() - (toggles_top + toggles_h) >= 62.;
        let fader_top = if show_toggles {
            let toggle_area = Rect::from_min_size(
                pos2(b.left() + 2., toggles_top),
                vec2(b.width() - 4., toggles_h),
            );
            self.strip_dsp_toggles(ui, s, key, &row, &label, toggle_area, wide);
            toggle_area.bottom() + 4.
        } else {
            knobs_bottom + 4.
        };

        // Volume fader with exact FL Studio +5.6 dB / 0.0 dB @ 80% curve.
        let fader_rect = Rect::from_min_max(
            pos2(b.center().x - 10., fader_top),
            pos2(b.center().x + 10., (foot.top() - 2.).max(fader_top + 36.)),
        );
        let fader_probe = format!("mixer-fader-{key}");
        let mut vol_live = Fader::volume(row.gain)
            .selected(selected)
            .probe(&fader_probe)
            .show(ui, id.with("fader"), fader_rect);
        if pressed(ui, &vol_live.response) {
            self.select_if_needed(key);
        }
        vol_live.hint = vol_live.hint.map(|h| format!("{label} - {h}"));
        self.mixer_control_menu(
            ui,
            &["tracks", key, "gain"],
            &format!("{label} Volume"),
            row.gain,
            vol_live,
            1.0,
            0.0,
            MAX_VOLUME,
            false,
            None,
        );

        // Routing foot: send-level knob (when routed from selected) + interactive route arrow.
        self.strip_routing_foot(ui, d, key, &label, master, selected, foot, cables);

        // Strip click / Ctrl+click / Ctrl+Shift+click selection.
        if back.clicked() {
            let (ctrl, shift) =
                ui.input(|i| (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift));
            if ctrl && shift {
                let anchor = self
                    .fl
                    .mixer
                    .anchor
                    .clone()
                    .unwrap_or_else(|| self.fl.insert.clone());
                if let (Some(a), Some(z)) = (
                    lanes.order.iter().position(|k| *k == anchor),
                    lanes.order.iter().position(|k| *k == key),
                ) {
                    let (lo, hi) = (a.min(z), a.max(z));
                    for item in &lanes.order[lo..=hi] {
                        self.fl.mixer.selected.insert(item.clone());
                    }
                    self.select_insert(key);
                    self.fl.mixer.last_primary = key.to_owned();
                } else {
                    self.select_only(key);
                }
            } else if ctrl {
                if self.fl.mixer.selected.contains(key) {
                    if self.fl.mixer.selected.len() > 1 {
                        self.fl.mixer.selected.remove(key);
                        if self.fl.insert == key {
                            if let Some(next) = self.fl.mixer.selected.iter().next().cloned() {
                                self.select_insert(&next);
                                self.fl.mixer.last_primary = next;
                            }
                        }
                    }
                } else {
                    self.fl.mixer.selected.insert(key.to_owned());
                    self.select_insert(key);
                    self.fl.mixer.last_primary = key.to_owned();
                    self.fl.mixer.anchor = Some(key.to_owned());
                }
            } else {
                self.select_only(key);
            }
        }

        // Middle-click opens FL Studio Rename & color dialog (Master stays Master).
        if !master && back.middle_clicked() {
            self.open_rename_color(
                RenameTarget::Insert(key.into()),
                row.name.clone(),
                row.color.clone(),
            );
        }

        // Right-click strip context menu.
        let mut strip_act = None;
        let cur_dock = row.dock;
        let cur_sep = row.separator;
        back.context_menu(|ui| {
            let sp = ui.spacing_mut();
            sp.interact_size.y = 22.;
            sp.item_spacing.y = 0.;
            sp.button_padding = vec2(8., 2.);
            ui.set_min_width(180.);
            if !master {
                let ren = ui.button("Rename, color…");
                self.pages.probe("mixer-item-rename", ren.rect.center());
                if ren.clicked() {
                    strip_act = Some(StripAct::Rename);
                    ui.close_menu();
                }
                let dock_btn = ui.menu_button("Dock to", |ui| {
                    for (dk, name, pkey) in [
                        (Dock::Left, "Left", "left"),
                        (Dock::Middle, "Middle", "middle"),
                        (Dock::Right, "Right", "right"),
                    ] {
                        let btn = ui.selectable_label(cur_dock == dk, name);
                        self.pages
                            .probe(&format!("mixer-item-dock-{pkey}"), btn.rect.center());
                        if btn.clicked() {
                            strip_act = Some(StripAct::Dock(dk));
                            ui.close_menu();
                        }
                    }
                });
                self.pages
                    .probe("mixer-item-dock", dock_btn.response.rect.center());
                let mut sep_on = cur_sep;
                let sep_btn = ui.checkbox(&mut sep_on, "Separator");
                self.pages
                    .probe("mixer-item-separator", sep_btn.rect.center());
                if sep_btn.clicked() {
                    strip_act = Some(StripAct::Separator);
                    ui.close_menu();
                }
                ui.separator();
                for (pkey, text, act) in [
                    ("add-one", "Add one", StripAct::AddOne),
                    ("insert-one", "Insert one", StripAct::InsertOne),
                    ("add-ten", "Add 10 tracks", StripAct::AddTen),
                    ("delete-track", "Delete", StripAct::Delete),
                    ("trim", "Trim unused tracks", StripAct::Trim),
                ] {
                    let btn = ui.button(text);
                    self.pages
                        .probe(&format!("mixer-item-{pkey}"), btn.rect.center());
                    if btn.clicked() {
                        strip_act = Some(act);
                        ui.close_menu();
                    }
                }
                ui.separator();
                let sub = ui.button("Create submix…");
                self.pages.probe("mixer-item-submix", sub.rect.center());
                if sub.clicked() {
                    strip_act = Some(StripAct::Submix);
                    ui.close_menu();
                }
                ui.separator();
            }
            let rst = ui.button("Reset selected track(s) to default");
            self.pages.probe("mixer-item-reset", rst.rect.center());
            if rst.clicked() {
                strip_act = Some(StripAct::Reset);
                ui.close_menu();
            }
        });

        let targets = self.action_targets(key);
        let num = key.parse::<u16>().unwrap_or(1);
        match strip_act {
            Some(StripAct::Rename) if !master => {
                self.open_rename_color(RenameTarget::Insert(key.into()), row.name, row.color);
            }
            Some(StripAct::Dock(dk)) => {
                for t in targets.into_iter().filter(|k| k != "backing") {
                    self.fl_edit(json!({"op":"insert","insert":t,"dock":dk}));
                }
            }
            Some(StripAct::Separator) => {
                self.fl_edit(json!({"op":"insert","insert":key,"separator":!cur_sep}));
            }
            Some(StripAct::AddOne) => self.insert_tracks(count, num.saturating_add(1), 1),
            Some(StripAct::InsertOne) => self.insert_tracks(count, num, 1),
            Some(StripAct::AddTen) => self.insert_tracks(count, count as u16 + 1, 10),
            Some(StripAct::Delete) => self.delete_tracks(count, &targets),
            Some(StripAct::Trim) => self.fl_edit(json!({"op":"trim_inserts"})),
            Some(StripAct::Submix) => self.create_submix(d, &targets),
            Some(StripAct::Reset) => self.reset_inserts(&targets),
            _ => {}
        }
    }

    /// Selects `key` when pressing a control on an unselected strip, preserving
    /// multi-select if `key` is already in the selection.
    fn select_if_needed(&mut self, key: &str) {
        if !self.fl.mixer.selected.contains(key) {
            self.select_only(key);
        } else if self.fl.insert != key {
            self.select_insert(key);
            self.fl.mixer.last_primary = key.to_owned();
        }
    }

    /// Draws the 4 strip DSP mini-toggles: Reverse polarity, Swap stereo,
    /// Master FX enable lightbulb, and Track delay clock menu.
    #[allow(clippy::too_many_arguments)]
    fn strip_dsp_toggles(
        &mut self,
        ui: &mut Ui,
        s: &Song,
        key: &str,
        row: &Row,
        label: &str,
        area: Rect,
        wide: bool,
    ) {
        let cells: [Rect; 4] = if wide {
            let w = (area.width() - 3.) / 4.;
            std::array::from_fn(|i| {
                Rect::from_min_size(
                    pos2(area.left() + i as f32 * (w + 1.), area.top()),
                    vec2(w, area.height()),
                )
            })
        } else {
            let w = (area.width() - 2.) / 2.;
            let h = (area.height() - 2.) / 2.;
            [
                Rect::from_min_size(area.min, vec2(w, h)),
                Rect::from_min_size(pos2(area.left() + w + 2., area.top()), vec2(w, h)),
                Rect::from_min_size(pos2(area.left(), area.top() + h + 2.), vec2(w, h)),
                Rect::from_min_size(pos2(area.left() + w + 2., area.top() + h + 2.), vec2(w, h)),
            ]
        };

        let p = ui.painter().clone();
        let draw_mini = |ui: &mut Ui,
                         r: Rect,
                         id: Id,
                         glyph: &str,
                         size: f32,
                         active: bool,
                         tint: Color32|
         -> Response {
            let resp = ui
                .interact(r, id, Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let bg = if active {
                blend(rgb(0x2a2c32), tint, 0.25)
            } else if resp.hovered() {
                rgb(0x32353d)
            } else {
                rgb(0x1b1c20)
            };
            p.block(r, 2, bg);
            p.outline(
                r,
                2,
                if active {
                    tint.gamma_multiply(0.7)
                } else {
                    rgb(0x2c2e35)
                },
            );
            p.label(
                r.center(),
                Align2::CENTER_CENTER,
                glyph,
                size,
                if active { tint } else { QUIET },
            );
            resp
        };

        // 0: Reverse polarity (↕).
        let inv = draw_mini(
            ui,
            cells[0],
            Id::new(("mixer-invert", key)),
            "↕",
            10.,
            row.invert_phase,
            ORANGE,
        );
        self.pages
            .probe(&format!("mixer-invert-{key}"), cells[0].center());
        if inv.hovered() {
            self.hint(format!(
                "{label} - Reverse polarity ({})",
                if row.invert_phase { "on" } else { "off" }
            ));
        }
        if inv.clicked() {
            self.fl_edit(json!({"op":"insert","insert":key,"invert_phase":!row.invert_phase}));
        }

        // 1: Swap stereo L/R.
        let swp = draw_mini(
            ui,
            cells[1],
            Id::new(("mixer-swap", key)),
            ph::SWAP,
            10.,
            row.swap_stereo,
            ORANGE,
        );
        self.pages
            .probe(&format!("mixer-swap-{key}"), cells[1].center());
        if swp.hovered() {
            self.hint(format!(
                "{label} - Swap left & right ({})",
                if row.swap_stereo { "on" } else { "off" }
            ));
        }
        if swp.clicked() {
            self.fl_edit(json!({"op":"insert","insert":key,"swap_stereo":!row.swap_stereo}));
        }

        // 2: Master FX enable lightbulb.
        let has_fx = row.slots.iter().any(Option::is_some);
        let fx_tint = if has_fx { ORANGE } else { GREEN };
        let fx_btn = draw_mini(
            ui,
            cells[2],
            Id::new(("mixer-fx-en", key)),
            "FX",
            8.,
            row.fx_enabled,
            fx_tint,
        );
        self.pages
            .probe(&format!("mixer-fx-enable-{key}"), cells[2].center());
        if fx_btn.hovered() {
            self.hint(format!(
                "{label} - Enable effect slots ({})",
                if row.fx_enabled { "on" } else { "bypassed" }
            ));
        }
        if fx_btn.clicked() {
            self.fl_edit(json!({"op":"insert","insert":key,"fx_enabled":!row.fx_enabled}));
        }

        // 3: Track delay clock popup.
        let delay_on = row.delay_samples > 0;
        let dly = draw_mini(
            ui,
            cells[3],
            Id::new(("mixer-delay", key)),
            ph::TIMER,
            10.,
            delay_on,
            ORANGE,
        );
        self.pages
            .probe(&format!("mixer-delay-{key}"), cells[3].center());
        if dly.hovered() {
            let ms = f64::from(row.delay_samples) * 1000.0 / s.rate.max(1) as f64;
            self.hint(format!(
                "{label} - Track delay: {} samples ({ms:.1} ms)",
                row.delay_samples
            ));
        }
        let popup = Id::new(("mixer-delay-popup", key));
        if dly.clicked() || dly.secondary_clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let mut set_delay: Option<u32> = None;
        let mut open_custom = false;
        let rate = s.rate.max(1);
        popup_below_widget(ui, popup, &dly, PopupCloseBehavior::CloseOnClick, |ui| {
            let sp = ui.spacing_mut();
            sp.interact_size.y = 22.;
            sp.item_spacing.y = 0.;
            sp.button_padding = vec2(8., 2.);
            ui.set_min_width(142.);
            for (pkey, text, samples) in [
                ("0", "None (0)", 0u32),
                ("1ms", "1 ms", (rate / 1000) as u32),
                ("5ms", "5 ms", (rate * 5 / 1000) as u32),
                ("10ms", "10 ms", (rate * 10 / 1000) as u32),
                ("20ms", "20 ms", (rate * 20 / 1000) as u32),
                ("50ms", "50 ms", (rate * 50 / 1000) as u32),
            ] {
                let btn = ui.selectable_label(row.delay_samples == samples, text);
                self.pages
                    .probe(&format!("mixer-delay-{pkey}"), btn.rect.center());
                if btn.clicked() {
                    set_delay = Some(samples.min(MAX_DELAY_SAMPLES));
                }
            }
            ui.separator();
            let cust = ui.button("Custom samples…");
            self.pages.probe("mixer-delay-custom", cust.rect.center());
            if cust.clicked() {
                open_custom = true;
            }
            let rst = ui.button("Reset");
            self.pages.probe("mixer-delay-reset", rst.rect.center());
            if rst.clicked() {
                set_delay = Some(0);
            }
        });
        if let Some(samples) = set_delay {
            self.fl_edit(json!({"op":"insert","insert":key,"delay_samples":samples}));
        }
        if open_custom {
            self.fl.mixer.delay_dialog =
                Some((key.to_owned(), row.delay_samples.to_string(), true));
        }
    }

    /// Popup window for typing an exact manual track delay (`0..=96_000` samples).
    fn show_delay_dialog(&mut self, ctx: &Context) {
        let Some((key, mut text, mut focus)) = self.fl.mixer.delay_dialog.take() else {
            return;
        };
        let mut open = true;
        let mut commit: Option<u32> = None;
        let modal =
            crate::modal::Modal::new(Id::new("mixer-delay-dialog"), "Track delay (samples)")
                .min_width(240.)
                .show(ctx, |ui| {
                    let resp = ui.add(
                        TextEdit::singleline(&mut text)
                            .desired_width(180.)
                            .hint_text("0..96000"),
                    );
                    if focus {
                        resp.request_focus();
                        focus = false;
                    }
                    let enter = ui.input(|i| i.key_pressed(Key::Enter));
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        if ui.button("OK").clicked() || enter {
                            if let Ok(n) = text.trim().parse::<u32>() {
                                commit = Some(n.min(MAX_DELAY_SAMPLES));
                            }
                            open = false;
                        }
                        if ui.button("Cancel").clicked() {
                            open = false;
                        }
                    });
                });
        if modal.dismissed {
            open = false;
        }
        if let Some(samples) = commit {
            self.fl_edit(json!({"op":"insert","insert":key,"delay_samples":samples}));
        } else if open {
            self.fl.mixer.delay_dialog = Some((key, text, focus));
        }
    }

    /// Draws the routing foot at the bottom of strip `key`: send-level knob
    /// (when `sel` routes to `key`), interactive route arrow, and right-click
    /// routing menu. Records cable endpoints into `cables`.
    #[allow(clippy::too_many_arguments)]
    fn strip_routing_foot(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        key: &str,
        label: &str,
        master: bool,
        selected: bool,
        foot: Rect,
        cables: &mut Cables,
    ) {
        let sel = self.fl.insert.clone();
        let sel_sends = insert_sends(&d.score, &sel);
        let p = ui.painter().clone();
        let id = Id::new(("mixer-foot", key));

        // Upper half: send-level knob when `sel` sends/sidechains to `key`.
        let knob_rect =
            Rect::from_center_size(pos2(foot.center().x, foot.top() + 10.), vec2(18., 18.));
        let arrow_rect = Rect::from_min_max(pos2(foot.left(), foot.top() + 21.), foot.max);
        let send_entry = (sel != "backing" && key != sel)
            .then(|| sel_sends.get(key).copied())
            .flatten();

        if let Some(send_gain) = send_entry {
            let send_probe = format!("mixer-send-{key}");
            let send_label = format!("{} → {label} send", insert_label(d, &sel));
            let mut live = Knob::level(&send_label, send_gain, 0.0..=MAX_VOLUME_NORM, 1.0)
                .arc_color(if send_gain <= 0.0 {
                    rgb(0x69a8b8)
                } else {
                    GREEN
                })
                .probe(&send_probe)
                .show(ui, id.with("send"), knob_rect);
            if live.hint.is_some() {
                live.hint = Some(if live.value <= 0.0 {
                    format!("{send_label} (sidechain 0%)")
                } else {
                    format!("{send_label} {:.0}%", live.value * 100.)
                });
            }
            let fallback = (!has_custom_sends(&d.score)).then_some((sel.as_str(), key));
            self.mixer_control_menu(
                ui,
                &["tracks", &sel, "sends", key],
                &send_label,
                send_gain,
                live,
                1.0,
                0.0,
                MAX_VOLUME_NORM,
                true,
                fallback,
            );
        } else if master {
            // Subtle output indicator above Master's arrow when no send knob is shown.
            arrow(&p, pos2(foot.center().x, foot.top() + 12.), true, 7., QUIET);
        }

        // Lower half: interactive route arrow.
        let c = arrow_rect.center();
        let route_sense = if sel != "backing" {
            Sense::click()
        } else {
            Sense::hover()
        };
        let route_resp = ui.interact(arrow_rect, id.with("route"), route_sense);
        self.pages.probe(&format!("mixer-route-{key}"), c);

        if selected {
            if master {
                arrow(&p, c, true, 12., GREEN);
            } else {
                arrow(&p, c, false, 12., GREEN);
                cables.src = Some(c);
            }
        } else if let Some(gain) = send_entry {
            let audible = gain > 0.0;
            let col = if audible { GREEN } else { rgb(0x69a8b8) };
            arrow(&p, c, true, 12., col);
            cables.dsts.push((c, audible));
        } else {
            let col = if route_resp.hovered() && sel != "backing" {
                rgb(0x9a9fa8)
            } else {
                rgb(0x55585f)
            };
            arrow(&p, c, true, 10., col);
        }

        // Hover hint.
        if route_resp.hovered() {
            if selected {
                if master {
                    self.hint("Master → Out 1 - Out 2");
                } else {
                    self.hint(format!("{label} {}", sends_summary(d, key, &sel_sends)));
                }
            } else if sel == "backing" {
                let s_map = insert_sends(&d.score, key);
                self.hint(format!("{label} {}", sends_summary(d, key, &s_map)));
            } else if let Some(gain) = send_entry {
                if gain > 0.0 {
                    self.hint(format!(
                        "{} → {label} ({:.0}%) · Click to disconnect, right-click for routing",
                        insert_label(d, &sel),
                        gain * 100.
                    ));
                } else {
                    self.hint(format!(
                        "{} → {label} (sidechain) · Click to disconnect, right-click for routing",
                        insert_label(d, &sel)
                    ));
                }
            } else {
                self.hint(format!(
                    "Click to route {} → {label}, right-click for routing options",
                    insert_label(d, &sel)
                ));
            }
        }

        if sel == "backing" {
            return;
        }

        // Left-click route arrow on another strip toggles send (with cycle rejection).
        if !selected && route_resp.clicked() {
            if send_entry.is_some() {
                self.fl_edit(json!({
                    "op": "route_insert",
                    "insert": sel,
                    "mode": "remove",
                    "target": key
                }));
            } else if would_cycle(&d.score, &sel, key) {
                let msg = format!(
                    "Cannot route {} to {label}: routing cycle.",
                    insert_label(d, &sel)
                );
                self.status = msg.clone();
                self.hint(msg);
            } else {
                self.fl_edit(json!({
                    "op": "route_insert",
                    "insert": sel,
                    "mode": "send",
                    "target": key,
                    "gain": 1.0
                }));
            }
        }

        // Right-click routing menu.
        let mut route_act = None;
        route_resp.context_menu(|ui| {
            let sp = ui.spacing_mut();
            sp.interact_size.y = 22.;
            sp.item_spacing.y = 0.;
            sp.button_padding = vec2(8., 2.);
            ui.set_min_width(185.);
            if !selected {
                for (pkey, text, act) in [
                    ("send", "Route to this track", RouteAct::Send),
                    ("only", "Route to this track only", RouteAct::Only),
                    ("sidechain", "Sidechain to this track", RouteAct::Sidechain),
                    (
                        "sidechain-only",
                        "Sidechain to this track only",
                        RouteAct::SidechainOnly,
                    ),
                ] {
                    let btn = ui.button(text);
                    self.pages
                        .probe(&format!("mixer-route-{pkey}"), btn.rect.center());
                    if btn.clicked() {
                        route_act = Some(act);
                        ui.close_menu();
                    }
                }
                let disc = ui.add_enabled(send_entry.is_some(), Button::new("Disconnect"));
                self.pages.probe("mixer-route-remove", disc.rect.center());
                if disc.clicked() {
                    route_act = Some(RouteAct::Remove);
                    ui.close_menu();
                }
                ui.separator();
            }
            let rst = ui.button("Reset routing");
            self.pages.probe("mixer-route-reset", rst.rect.center());
            if rst.clicked() {
                route_act = Some(RouteAct::Reset);
                ui.close_menu();
            }
            let unin = ui.button("Unroute tracks routed to selected");
            self.pages
                .probe("mixer-route-unroute-in", unin.rect.center());
            if unin.clicked() {
                route_act = Some(RouteAct::UnrouteIncoming);
                ui.close_menu();
            }
        });

        let wants_route = matches!(
            route_act,
            Some(RouteAct::Send | RouteAct::Only | RouteAct::Sidechain | RouteAct::SidechainOnly)
        );
        if wants_route && would_cycle(&d.score, &sel, key) {
            let msg = format!(
                "Cannot route {} to {label}: routing cycle.",
                insert_label(d, &sel)
            );
            self.status = msg.clone();
            self.hint(msg);
            return;
        }
        match route_act {
            Some(RouteAct::Send) => {
                self.fl_edit(
                    json!({"op":"route_insert","insert":sel,"mode":"send","target":key,"gain":1.0}),
                );
            }
            Some(RouteAct::Only) => {
                self.fl_edit(
                    json!({"op":"route_insert","insert":sel,"mode":"only","target":key,"gain":1.0}),
                );
            }
            Some(RouteAct::Sidechain) => {
                self.fl_edit(
                    json!({"op":"route_insert","insert":sel,"mode":"sidechain","target":key}),
                );
            }
            Some(RouteAct::SidechainOnly) => {
                self.fl_edit(
                    json!({"op":"route_insert","insert":sel,"mode":"sidechain_only","target":key}),
                );
            }
            Some(RouteAct::Remove) => {
                self.fl_edit(
                    json!({"op":"route_insert","insert":sel,"mode":"remove","target":key}),
                );
            }
            Some(RouteAct::Reset) => {
                self.fl_edit(json!({"op":"route_insert","insert":sel,"mode":"reset"}));
            }
            Some(RouteAct::UnrouteIncoming) => {
                self.fl_edit(json!({"op":"route_insert","insert":sel,"mode":"unroute_incoming"}));
            }
            None => {}
        }
    }

    /// `.pact` effect bundles dropped onto the Mixer: loads into the hovered
    /// insert or FX slot, or the selected insert's first empty slot.
    pub(super) fn mixer_drop(&mut self, d: &Pages, files: Vec<PathBuf>, at: Option<Pos2>) {
        let spot = at.and_then(|pt| {
            self.fl
                .mixer
                .drops
                .iter()
                .find(|(r, ..)| r.contains(pt))
                .map(|(_, insert, slot)| (insert.clone(), *slot))
        });
        let (insert, slot) = spot.unwrap_or_else(|| (self.fl.insert.clone(), None));
        let slots = d
            .view
            .mixer
            .iter()
            .find(|m| m.key == insert)
            .map(|m| m.slots.clone())
            .unwrap_or_default();
        let filled = |i: usize| slots.get(i).is_some_and(Option::is_some);
        let mut next_slot = slot;
        for file in files {
            let is_pact = file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pact"));
            if !is_pact {
                continue;
            }
            let chosen = next_slot
                .take()
                .or_else(|| (0..FX_SLOTS).find(|i| !filled(*i)));
            match chosen {
                Some(i) if filled(i) => self.fl_edit_later(json!({
                    "op": "replace_effect",
                    "insert": insert,
                    "slot": i + 1,
                    "pact_file": file,
                })),
                Some(i) => self.fl_edit_later(json!({
                    "op": "add_effect",
                    "insert": insert,
                    "slot": i + 1,
                    "pact_file": file,
                })),
                None => {
                    self.status = format!("{} has no empty effect slot", insert_label(d, &insert));
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_response_matches_peak_and_shelf_targets() {
        let flat = EqBand::defaults();
        assert!(eq_response_db(&flat, 1000.0, 48_000.0).abs() < 1e-9);

        let mut peak = EqBand::defaults();
        peak[1].db = 6.0;
        peak[1].hz = 1500.0;
        assert!((eq_response_db(&peak, 1500.0, 48_000.0) - 6.0).abs() < 0.05);
        assert!(eq_response_db(&peak, 40.0, 48_000.0).abs() < 0.5);

        let mut low = EqBand::defaults();
        low[0].db = -9.0;
        low[0].hz = 120.0;
        assert!((eq_response_db(&low, 20.0, 48_000.0) - (-9.0)).abs() < 0.5);
        assert!(eq_response_db(&low, 12_000.0, 48_000.0).abs() < 0.2);

        let mut high = EqBand::defaults();
        high[2].db = 8.0;
        high[2].hz = 6000.0;
        assert!((eq_response_db(&high, 18_000.0, 48_000.0) - 8.0).abs() < 0.8);
        assert!(eq_response_db(&high, 60.0, 48_000.0).abs() < 0.2);
    }

    #[test]
    fn reordered_positions_follow_left_and_right_moves() {
        let left = reordered_positions(6, &[3, 5], -1);
        assert_eq!(left[&3], 2);
        assert_eq!(left[&5], 4);
        assert_eq!(left[&2], 3);
        let clamped = reordered_positions(6, &[1], -1);
        assert_eq!(clamped[&1], 1);
        let right = reordered_positions(6, &[2, 4], 1);
        assert_eq!(right[&2], 3);
        assert_eq!(right[&4], 5);
    }
}
