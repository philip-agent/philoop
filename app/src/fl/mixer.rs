//! Mixer (F9). Master and Current stay visible as Playlist tracks scroll.
//! A strip's output and sends are independent. The inspector shows what
//! feeds it, its effect slots and EQ, and its outgoing routes.
use super::*;
use crate::controls::{self, Fader, Knob, Light, Meter, Toggle, GREEN, ORANGE, RED};
use philoop::{FxSlotView, Strip, TrackView};
use philoop_music::playlist::{
    commit_slots_edits, numbered_name, resolve_slots, EqBand, Kind, Routes, DEFAULT_EQ_HZ,
    DEFAULT_EQ_WIDTH, EQ_MAX_DB, EQ_MAX_HZ, EQ_MIN_HZ, FX_SLOTS, MAX_DELAY_SAMPLES, MAX_VOLUME,
};
use std::f32::consts::FRAC_PI_2;

/// The track inspector's width.
const INSPECTOR: f32 = 212.;
/// The `C` (Current) tall meter column's width.
const CURRENT: f32 = 54.;
/// A strip's width in compact and wide layouts.
const STRIP_COMPACT: f32 = 48.;
const STRIP_WIDE: f32 = 62.;
/// Visual separator gap bar before a track with `separator == true`.
const SEP_BAR: f32 = 8.;
/// The scroll bar under the tracks.
const BAR: f32 = 9.;
/// A strip's number header height.
const HEAD: f32 = 18.;
/// Each group gets a guide above its strips. Bound the total for deep trees.
const GROUP_STEP: f32 = 7.;
const GROUP_SPACE: f32 = 42.;
/// Output selector at the foot of each strip.
const FOOT: f32 = 27.;
/// Number of FX slots with keyboard shortcuts.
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
    /// How far the tracks are scrolled, in points.
    scroll: f32,
    /// The scroll bar's thumb while dragged: pointer x and start scroll.
    thumb: Option<(f32, f32)>,
    /// Whether the track inspector is hidden (`Ctrl+Enter`).
    inspector_hidden: bool,
    /// Whether the track inspector sits on the right side instead of the left.
    inspector_right: bool,
    /// Compact (`false`) vs wide/tall meter layout (`true`, `Shift+Enter`).
    wide: bool,
    /// Active drag of a filled FX slot `(track ID, 0-based slot index)`.
    slot_drag: Option<(String, usize)>,
    /// Custom track delay samples popup `(track ID, text, needs_focus)`.
    delay_dialog: Option<(String, String, bool)>,
    /// Scroll to the selection when it changes place, including after a
    /// reroute. Scrolling away by hand then stays put.
    selected_offset: Option<f32>,
    /// Where an effect dragged from the browser can land, as last drawn:
    /// each strip's visible rect with its track, and each FX slot's with
    /// its track and 0-based slot.
    pub(super) drops: Vec<(Rect, String, Option<usize>)>,
    /// The unused area after the last strip takes instrument drops.
    pub(super) empty: Option<Rect>,
}

#[derive(Clone, Copy, PartialEq)]
enum Route {
    Output,
    Send,
}

/// Only a dragged strip header can set Output by landing on a bus header.
struct StripDrag(String);

fn track<'a>(d: &'a Pages, key: &str) -> Option<&'a TrackView> {
    d.view.tracks.iter().find(|t| t.id == key)
}

/// The model supplies preorder, including folded descendants. Keep model
/// indices for edits and strip numbers, but skip entire closed subtrees here.
fn visible_tracks(d: &Pages) -> impl Iterator<Item = &TrackView> {
    let mut folded_depth = None;
    d.view.tracks.iter().filter(move |t| {
        if folded_depth.is_some_and(|depth| t.depth > depth) {
            return false;
        }
        folded_depth = t.folded.then_some(t.depth);
        true
    })
}

fn strip_number(t: Option<&TrackView>) -> String {
    t.map_or_else(|| "M".into(), |t| (t.index + 1).to_string())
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

impl Studio {
    pub(super) fn mixer(&mut self, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages) {
        if self.fl.mixer.song != s.workspace {
            self.fl.mixer = State {
                song: s.workspace.clone(),
                ..Default::default()
            };
        }
        self.fl.mixer.drops.clear();
        self.fl.mixer.empty = None;
        self.mixer_follow_folds(d);
        bar.title(format!("Mixer - {}", track_name(d, &self.fl.track)));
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

        bar.menu(|ui| {
            if let Some(t) = track(d, &self.fl.track) {
                let rename = ui.button("Rename & color…");
                self.pages.probe("mixer-menu-rename", rename.rect.center());
                if rename.clicked() {
                    self.mixer_rename(t);
                    ui.close_menu();
                }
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
        });
        // Keyboard shortcuts when Mixer has focus and no text field is active.
        if bar.focused() {
            self.mixer_keys(ui, d);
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
            Self::mixer_panel(ui, inspector_rect, 332., "inspector", |ui, r| {
                self.inspector(ui, s, d, r)
            });
        }
        let levels = visible_tracks(d).map(|t| t.depth).max().unwrap_or(0) as f32;
        let step = GROUP_STEP.min(GROUP_SPACE / levels.max(1.));
        Self::mixer_panel(ui, strips_rect, 278. + step * levels, "strips", |ui, r| {
            self.strips(ui, s, d, r, step)
        });
        self.show_delay_dialog(ui.ctx(), d);
    }

    /// Small windows scroll instead of overlapping the controls.
    fn mixer_panel(
        ui: &mut Ui,
        area: Rect,
        min_height: f32,
        id: &str,
        draw: impl FnOnce(&mut Ui, Rect),
    ) {
        if area.height() >= min_height {
            draw(ui, area);
            return;
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(area));
        child.set_clip_rect(ui.clip_rect().intersect(area));
        ScrollArea::vertical()
            .id_salt(("mixer-small", id))
            .drag_to_scroll(false)
            .show(&mut child, |ui| {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), min_height), Sense::hover());
                draw(ui, r);
            });
    }

    fn mixer_rename(&mut self, t: &TrackView) {
        self.open_rename_color(
            RenameTarget::Track(t.id.clone()),
            t.name.clone(),
            t.strip.color.clone(),
        );
    }

    fn mixer_group(&mut self) {
        let tracks: Vec<_> = self
            .fl
            .tracks
            .iter()
            .filter(|id| *id != "backing")
            .collect();
        if !tracks.is_empty() {
            self.fl_edit(json!({"op":"group_tracks","tracks":tracks}));
        }
    }

    fn mixer_solo(&mut self, d: &Pages, t: &TrackView, additive: bool) {
        let sole = t.solo && d.view.tracks.iter().filter(|other| other.solo).count() == 1;
        let tracks: Vec<_> = if additive {
            d.view
                .tracks
                .iter()
                .filter(|other| other.solo != (other.id == t.id))
                .map(|other| &other.id)
                .collect()
        } else if sole {
            vec![]
        } else {
            vec![&t.id]
        };
        self.fl_edit(json!({"op":"solo","tracks":tracks}));
    }

    /// A fold, undo or output change can put the inspected track inside a
    /// closed group. Point Current and the inspector at the visible bus.
    fn mixer_follow_folds(&mut self, d: &Pages) {
        for bus in visible_tracks(d).filter(|t| t.folded && t.members > 0) {
            for hidden in d.view.tracks[bus.index + 1..]
                .iter()
                .take_while(|t| t.depth > bus.depth)
            {
                self.fl.tracks.remove(&hidden.id);
                if self.fl.track == hidden.id {
                    self.fl.track.clone_from(&bus.id);
                    self.fl.tracks.insert(bus.id.clone());
                    if matches!(self.fl.focus, Focus::Track(_)) {
                        self.focus(Focus::Track(bus.id.clone()));
                    }
                }
            }
        }
    }

    /// A strip click updates the same selection that the Playlist uses.
    fn mixer_select(&mut self, d: &Pages, key: &str, mods: Modifiers) {
        if mods.shift {
            let position = |id| track(d, id).map_or(0, |t| t.index + 1);
            let a = position(&self.fl.track);
            let b = position(key);
            if a == 0 || b == 0 {
                self.fl.tracks.insert("backing".into());
            }
            let range = a.min(b)..=a.max(b);
            self.fl.tracks.extend(
                visible_tracks(d)
                    .filter(|t| range.contains(&(t.index + 1)))
                    .map(|t| t.id.clone()),
            );
            self.fl.track = key.into();
        } else if mods.ctrl || mods.command {
            if self.fl.tracks.contains(key) {
                if self.fl.tracks.len() > 1 {
                    self.fl.tracks.remove(key);
                    if self.fl.track == key {
                        self.fl.track = self.fl.tracks.first().unwrap().clone();
                    }
                }
            } else {
                self.fl.tracks.insert(key.into());
                self.fl.track = key.into();
            }
        } else {
            self.select_track(key);
            return;
        }
        self.focus(Focus::Track(self.fl.track.clone()));
    }

    fn select_if_needed(&mut self, key: &str) {
        if !self.fl.tracks.contains(key) {
            self.select_track(key);
        } else {
            self.fl.track = key.into();
            self.focus(Focus::Track(key.into()));
        }
    }

    fn mixer_keys(&mut self, ui: &Ui, d: &Pages) {
        if self.editing_paused()
            || ui.ctx().wants_keyboard_input()
            || self.fl.rename.target.is_some()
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

            let current = track(d, &self.fl.track);
            if alt && !ctrl && !shift && matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                if let Some(t) = current {
                    // The landing row counts hidden tracks and excludes the
                    // moved block. A last member can still move out to Master.
                    let to = if key == Key::ArrowLeft {
                        t.index.checked_sub(1)
                    } else if t.parent.is_some()
                        || d.view.tracks[t.index + 1..]
                            .iter()
                            .any(|row| row.depth <= t.depth)
                    {
                        Some(t.index + 1)
                    } else {
                        None
                    };
                    if let Some(to) = to {
                        self.fl_edit(json!({"op":"move_track","track":t.id,"to":to}));
                    }
                }
                continue;
            }
            if !ctrl && !alt && !shift {
                let step = match key {
                    Key::ArrowLeft => -1,
                    Key::ArrowRight => 1,
                    Key::ArrowUp => -4,
                    Key::ArrowDown => 4,
                    _ => 0,
                };
                if step != 0 || key == Key::Home {
                    let order: Vec<_> = std::iter::once("backing")
                        .chain(visible_tracks(d).map(|t| t.id.as_str()))
                        .collect();
                    let index = order
                        .iter()
                        .position(|&id| id == self.fl.track)
                        .unwrap_or(0);
                    let next = if key == Key::Home {
                        0
                    } else {
                        index.saturating_add_signed(step).min(order.len() - 1)
                    };
                    let next_key = order[next];
                    self.select_track(next_key);
                    continue;
                }
                if key == Key::S && !repeat {
                    if let Some(t) = current {
                        self.mixer_solo(d, t, false);
                    }
                    continue;
                }
            }
            if ctrl && !shift && !alt && !repeat {
                if key == Key::G {
                    self.mixer_group();
                    continue;
                }
                if key == Key::A {
                    if let Some(first) = d.view.tracks.first() {
                        if current.is_none() {
                            self.select_track(&first.id);
                        }
                        self.fl.tracks = visible_tracks(d).map(|t| t.id.clone()).collect();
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
                        let sel = self.fl.track.clone();
                        let r = current.map_or(&d.view.master, |t| &t.strip);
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

    /// Solos occupied FX slot `idx` (`0..10`) on the selected track in one undoable edit.
    fn solo_fx_slot(&mut self, d: &Pages, idx: usize) {
        let key = self.fl.track.clone();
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

    /// Enables all occupied FX slots in `1..=10` on the selected track (`Ctrl+\``).
    fn enable_all_fx_slots(&mut self, d: &Pages) {
        let key = self.fl.track.clone();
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

    /// A return to the saved value cancels the temporary ride.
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
    ) {
        if live.commit && (live.value - from).abs() < 1e-9 {
            live.commit = false;
            live.cancel = true;
        }
        self.fl_control_menu(ui, path, label, &live, default, min, max, percent);
    }

    /// The strip, track menu and inspector share the same route choices.
    fn route_menu(&mut self, ui: &mut Ui, d: &Pages, t: &TrackView, route: Route) {
        ui.set_min_width(146.);
        ui.spacing_mut().interact_size.y = 22.;
        let routes = Routes::read(&d.score);
        let mut destination = None;
        ScrollArea::vertical().max_height(310.).show(ui, |ui| {
            let mut entry = |ui: &mut Ui, id: &str, label: &str| {
                let present = match route {
                    Route::Output => t.output == id,
                    Route::Send => t.sends.iter().any(|s| s.bus == id),
                };
                let feedback = routes.would_loop(&t.id, id);
                let b = ui.add_enabled(!feedback && !present, Button::new(label).selected(present));
                self.pages
                    .probe(&format!("mixer-route-{id}"), b.rect.center());
                if feedback {
                    b.on_disabled_hover_text("This route would create a feedback loop.");
                } else if b.clicked() {
                    destination = Some(id.to_owned());
                }
            };
            if route == Route::Output {
                entry(ui, "backing", "Master");
            }
            for bus in d.view.tracks.iter().filter(|b| b.kind == Kind::Bus) {
                entry(ui, &bus.id, &bus.name);
            }
        });
        let new = ui.button("New bus…");
        self.pages.probe("mixer-route-new", new.rect.center());
        if new.clicked() {
            if route == Route::Output {
                // Grouping one track inserts the new bus in its existing path
                // and gives the musician a single Undo.
                self.fl_edit(json!({"op":"group_tracks","tracks":[t.id]}));
            } else {
                // Creating a send return and connecting it are separate edits.
                // Reserve the same ID for both and wait for the filed track.
                let name = numbered_name(&d.score, "Bus");
                let bus = d.playlist.track_id(&d.score, &name);
                self.fl_edit_later(json!({"op":"add_track","kind":"bus","id":bus,"name":name}));
                self.fl_edit_later(json!({"op":"send","track":t.id,"to":bus}));
            }
        } else if let Some(to) = destination {
            match route {
                Route::Output => self.fl_edit(json!({"op":"track","track":t.id,"output":to})),
                Route::Send => self.fl_edit(json!({"op":"send","track":t.id,"to":to})),
            }
        } else {
            return;
        }
        ui.close_menu();
        ui.memory_mut(|m| m.close_popup());
    }

    fn route_button(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        t: &TrackView,
        rect: Rect,
        route: Route,
        probe: &str,
    ) {
        let r = ui
            .interact(rect, Id::new((probe, &t.id)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let popup = r.id.with("routes");
        let (text, hint) = match route {
            Route::Output => (
                t.output_name.as_str(),
                format!("{} output → {}", t.name, t.output_name),
            ),
            Route::Send => ("Add send ▸", format!("Send {} to a bus", t.name)),
        };
        self.pages.probe(probe, rect.center());
        let p = ui.painter();
        p.block(
            rect,
            3,
            if r.hovered() {
                rgb(0x373a42)
            } else {
                rgb(0x151619)
            },
        );
        p.outline(rect, 3, rgb(0x3a3c43));
        p.with_clip_rect(rect.shrink(2.).intersect(ui.clip_rect()))
            .label(rect.center(), Align2::CENTER_CENTER, text, 11., WHITE);
        if r.hovered() {
            self.hint(hint);
        }
        if r.clicked() {
            self.select_if_needed(&t.id);
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        popup_below_widget(
            ui,
            popup,
            &r,
            PopupCloseBehavior::CloseOnClickOutside,
            |ui| self.route_menu(ui, d, t, route),
        );
    }

    fn sends(&mut self, ui: &mut Ui, d: &Pages, t: &TrackView, area: Rect) {
        let add = Rect::from_min_size(pos2(area.right() - 77., area.top()), vec2(77., 20.));
        ui.painter().label(
            area.left_top() + vec2(2., 10.),
            Align2::LEFT_CENTER,
            "Sends",
            12.,
            QUIET,
        );
        self.route_button(ui, d, t, add, Route::Send, "mixer-add-send");
        if t.sends.is_empty() {
            return;
        }
        let list = Rect::from_min_max(pos2(area.left(), add.bottom() + 2.), area.max);
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt(("mixer-sends", &t.id))
                .max_rect(list)
                .layout(Layout::top_down(Align::Min)),
        );
        child.set_clip_rect(ui.clip_rect().intersect(list));
        child.spacing_mut().item_spacing.y = 2.;
        child.spacing_mut().scroll.floating = false;
        child.spacing_mut().scroll.bar_width = 5.;
        ScrollArea::vertical()
            .max_height(list.height())
            .min_scrolled_height(0.)
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(&mut child, |ui| {
                for send in &t.sends {
                    let bus = &send.bus;
                    let id = ui.id().with(bus);
                    let (row, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
                    let remove =
                        Rect::from_center_size(row.right_center() - vec2(11., 0.), vec2(19., 19.));
                    let pre = Rect::from_center_size(
                        remove.left_center() - vec2(18., 0.),
                        vec2(32., 19.),
                    );
                    let knob =
                        Rect::from_center_size(pre.left_center() - vec2(14., 0.), vec2(20., 20.));
                    let name = Rect::from_min_max(row.min, pos2(knob.left() - 2., row.bottom()));
                    let p = ui.painter();
                    p.block(row, 2, rgb(0x2e3035));
                    p.with_clip_rect(name.intersect(ui.clip_rect())).label(
                        name.left_center() + vec2(4., 0.),
                        Align2::LEFT_CENTER,
                        &send.name,
                        12.,
                        WHITE,
                    );
                    if ui.rect_contains_pointer(name) {
                        self.hint(format!("Send to {} · {}", send.name, db(send.gain as f32)));
                    }
                    let label = format!("Send to {}", send.name);
                    let live = Knob::level(&label, send.gain, 0.0..=MAX_VOLUME, 1.)
                        .format(|v| db(v as f32))
                        .probe(&format!("mixer-send-{bus}"))
                        .show(ui, id.with("level"), knob);
                    self.mixer_control_menu(
                        ui,
                        &["tracks", &t.id, "sends", bus],
                        &label,
                        send.gain,
                        live,
                        1.,
                        0.,
                        MAX_VOLUME,
                        false,
                    );
                    let toggle = Toggle::new("Pre", send.pre)
                        .probe(&format!("mixer-pre-{bus}"))
                        .show(ui, id.with("pre"), pre)
                        .on_hover_text("Send before the fader");
                    if toggle.clicked() {
                        self.fl_edit(json!({"op":"send","track":t.id,"to":bus,"pre":!send.pre}));
                    }
                    let cut = Toggle::new("×", false)
                        .probe(&format!("mixer-remove-{bus}"))
                        .show(ui, id.with("remove"), remove)
                        .on_hover_text("Remove send");
                    if cut.clicked() {
                        self.fl_edit(json!({"op":"send","track":t.id,"to":bus,"remove":true}));
                    }
                }
            });
    }

    /// Input, 25 fixed FX slots, 3-band EQ, sends and main output.
    fn inspector(&mut self, ui: &mut Ui, s: &Song, d: &Pages, r: Rect) {
        let key = self.fl.track.clone();
        let selected = track(d, &key);
        let track = selected.map_or(&d.view.master, |t| &t.strip);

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

        let sources: Vec<String> = match selected {
            Some(t) if t.kind == Kind::Audio => d
                .view
                .audio
                .iter()
                .filter(|a| a.track == key)
                .map(|a| a.take.clone())
                .collect(),
            Some(t) if t.kind == Kind::Instrument => {
                t.instrument.iter().map(|i| i.label.clone()).collect()
            }
            _ => track.inputs.iter().map(|id| track_name(d, id)).collect(),
        };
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
        let mid_top = input.bottom() + 5.;
        let mut mid_bot = output.top() - 5.;
        if let Some(t) = selected {
            p.label(
                pos2(output.left() + 9., output.center().y),
                Align2::CENTER_CENTER,
                ph::SIGN_OUT,
                14.,
                QUIET,
            );
            self.route_button(
                ui,
                d,
                t,
                Rect::from_min_max(output.min + vec2(22., 0.), output.max),
                Route::Output,
                "mixer-output",
            );
            let rows = t.sends.len().min(if r.height() >= 440. { 3 } else { 2 });
            let sends = Rect::from_min_max(
                pos2(inner.left(), mid_bot - 22. - 26. * rows as f32),
                pos2(inner.right(), mid_bot),
            );
            self.sends(ui, d, t, sends);
            mid_bot = sends.top() - 5.;
        } else {
            field(&p, output, ph::SIGN_OUT, "Out 1 - Out 2", false);
        }
        let eq_h = ((mid_bot - mid_top) * 0.44).clamp(106., 136.);
        let slots_h = mid_bot - mid_top - eq_h - 6.;
        let slots_rect =
            Rect::from_min_size(pos2(inner.left(), mid_top), vec2(inner.width(), slots_h));

        // All 25 slots remain reachable even in a compact Mixer.
        let slot_gap = 2.;
        let slot_h = ((slots_rect.height() - (VISIBLE_SLOTS as f32 - 1.) * slot_gap)
            / VISIBLE_SLOTS as f32)
            .clamp(16., 22.);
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
            .min_scrolled_height(0.)
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(&mut child, |ui| {
                ui.spacing_mut().item_spacing.y = slot_gap;
                let w = (ui.available_width() - 2.).max(40.);
                for (i, slot) in track.slots.iter().enumerate().take(FX_SLOTS) {
                    let (at, _) = ui.allocate_exact_size(vec2(w, slot_h), Sense::hover());

                    let shown = at.intersect(ui.clip_rect());
                    if shown.is_positive() {
                        slot_rects.push((i, shown));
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
                                "track": key,
                                "from": from + 1,
                                "to": *to + 1
                            }));
                        }
                    }
                }
            }
        }

        let eq_rect = Rect::from_min_max(
            pos2(inner.left(), slots_rect.bottom() + 6.),
            pos2(inner.right(), mid_bot),
        );
        self.track_eq_panel(ui, s, &key, &track.eq, eq_rect);
    }

    /// One fixed FX slot (`0..25`): `▸` menu, effect name or italic `"Slot N"`,
    /// per-slot wet/dry mix knob, enable light, drag-and-drop & `Shift+wheel`.
    fn slot(
        &mut self,
        ui: &mut Ui,
        d: &Pages,
        key: &str,
        slot: Option<&FxSlotView>,
        i: usize,
        r: Rect,
    ) {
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
                        "track": key,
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
        let is_pact = slot.is_some_and(|fx| d.score["effects"][&fx.id]["op"] == "pact");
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
                    "track": key,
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
                        "track": key,
                        "pact_file": file,
                        "slot": n
                    }));
                }
            }
            Some(SlotAct::Replace(kind)) => {
                self.fl_edit_later(json!({
                    "op": "replace_effect",
                    "track": key,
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
                        "track": key,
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
                        .and_then(|(root, rel)| {
                            self.fl.plugins.display_name(
                                root,
                                rel,
                                d.score["effects"][&fx.id]["bundle_pin"].as_str()?,
                            )
                        })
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
                    "track": key,
                    "from": n,
                    "to": n - 1
                }));
            }
            Some(SlotAct::Down) if i + 1 < FX_SLOTS => {
                self.fl_edit(json!({
                    "op": "move_effect",
                    "track": key,
                    "from": n,
                    "to": n + 1
                }));
            }
            Some(SlotAct::Delete) if slot.is_some() => {
                self.fl_edit(json!({
                    "op": "remove_effect",
                    "track": key,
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
            self.fl_edit(json!({"op":"track_eq","track":key,"reset":true}));
        }
    }

    /// Current and Master stay pinned. Only Playlist tracks scroll sideways.
    fn strips(&mut self, ui: &mut Ui, s: &Song, d: &Pages, area: Rect, step: f32) {
        let strip_w = if self.fl.mixer.wide {
            STRIP_WIDE
        } else {
            STRIP_COMPACT
        };
        let height = area.height() - BAR;
        // Nest the headers, keeping pan, mute and fader scales aligned.
        let meter_fraction = if self.fl.mixer.wide { 0.38 } else { 0.27 };
        let meter_bottom =
            area.top() + HEAD + 4. + ((height - HEAD - FOOT) * meter_fraction).clamp(40., 200.);
        let p = ui.painter().clone();
        // 1. `C` (Current) column.
        let mut x = area.left();
        let current_rect = Rect::from_min_size(pos2(x, area.top()), vec2(CURRENT, height));
        self.current_column(ui, d, current_rect);
        x = current_rect.right() + 2.;

        // 2. Master (`M`) strip.
        let master_rect = Rect::from_min_size(pos2(x, area.top()), vec2(strip_w, height));
        self.strip(ui, s, d, None, master_rect, meter_bottom);
        let lane = Rect::from_min_max(pos2(master_rect.right(), area.top()), area.max);
        let mut offsets = Vec::with_capacity(d.view.tracks.len());
        let mut total_w = 0.;
        for t in visible_tracks(d) {
            if t.separator {
                total_w += SEP_BAR;
            }
            offsets.push((t, total_w));
            total_w += strip_w;
        }
        let max_scroll = (total_w - lane.width()).max(0.);

        let selected = offsets
            .iter()
            .find(|(t, _)| t.id == self.fl.track)
            .map(|(_, off)| *off);
        if selected != self.fl.mixer.selected_offset {
            self.fl.mixer.selected_offset = selected;
            if let Some(off) = selected {
                if off < self.fl.mixer.scroll {
                    self.fl.mixer.scroll = off;
                } else if off + strip_w > self.fl.mixer.scroll + lane.width() {
                    self.fl.mixer.scroll = off + strip_w - lane.width();
                }
            }
        }
        self.fl.mixer.scroll = self.fl.mixer.scroll.clamp(0., max_scroll);
        let scroll = self.fl.mixer.scroll;

        let mut inner = ui.new_child(UiBuilder::new().max_rect(lane));
        inner.set_clip_rect(ui.clip_rect().intersect(lane));
        // End each bracket at its last visible descendant. Track the left
        // end even when the bus itself has scrolled out of the viewport.
        let mut groups = Vec::new();
        for (i, &(t, off)) in offsets.iter().enumerate() {
            let sx = lane.left() + off - scroll;
            let top = lane.top() + t.depth as f32 * step;
            if t.members > 0 && !t.folded {
                let color = t
                    .strip
                    .color
                    .as_deref()
                    .and_then(parse_hex_color)
                    .unwrap_or(rgb(0xc19663));
                groups.push((pos2(sx + strip_w - 2., top + step * 0.5), color));
            }
            let next_depth = offsets.get(i + 1).map_or(0, |(next, _)| next.depth);
            while groups.len() > next_depth {
                let (start, color) = groups.pop().unwrap();
                let end = pos2(sx + strip_w - 3., start.y);
                let p = inner.painter();
                p.rule(start, end, color.gamma_multiply(0.75));
                p.rule(end, end + vec2(0., step * 0.5), color);
            }
            if t.separator {
                let sep_r =
                    Rect::from_min_max(pos2(sx - SEP_BAR, top), pos2(sx, lane.top() + height));
                if sep_r.right() >= lane.left() && sep_r.left() <= lane.right() {
                    paint_separator(inner.painter(), sep_r);
                }
            }
            if sx + strip_w < lane.left() || sx > lane.right() {
                continue;
            }
            let r = Rect::from_min_max(pos2(sx, top), pos2(sx + strip_w, lane.top() + height));
            self.strip(&mut inner, s, d, Some(t), r, meter_bottom);
        }
        let empty = Rect::from_min_max(
            pos2(lane.left() + total_w - scroll, lane.top()),
            pos2(lane.right(), lane.bottom() - BAR),
        )
        .intersect(inner.clip_rect());
        if empty.is_positive() {
            self.fl.mixer.empty = Some(empty);
            self.pages.probe("mixer-empty", empty.center());
        }

        // Horizontal scroll bar under the tracks.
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

        // Wheel over the track area scrolls horizontally.
        if max_scroll > 0. && ui.rect_contains_pointer(lane) {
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
    }

    /// The `C` (Current) column: live tall stereo meter of the selected track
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
            self.hint(format!("Current meter ({})", track_name(d, &self.fl.track)));
        }

        let meter_rect = Rect::from_min_max(
            pos2(r.right() - 26., head.bottom() + 6.),
            pos2(r.right() - 4., (r.bottom() - FOOT).max(head.bottom() + 40.)),
        );
        let reading = Meter::new(self.fl_level_track(&self.fl.track))
            .probe("mixer-meter-current")
            .show(ui, Id::new("mixer-current-meter"), meter_rect);
        if let Some(level) = reading.hint {
            self.hint(format!(
                "Current ({}) - {level}",
                track_name(d, &self.fl.track)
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

        let short = strip_number(track(d, &self.fl.track));
        p.label(
            pos2(r.center().x, r.bottom() - 12.),
            Align2::CENTER_CENTER,
            &short,
            10.,
            QUIET,
        );
    }

    fn strip(
        &mut self,
        ui: &mut Ui,
        s: &Song,
        d: &Pages,
        t: Option<&TrackView>,
        r: Rect,
        meter_bottom: f32,
    ) {
        let key = t.map_or("backing", |t| t.id.as_str());
        let row = t.map_or(&d.view.master, |t| &t.strip);
        let selected = self.fl.track == key;
        let multi = self.fl.tracks.contains(key);
        let label = t.map_or("Master", |t| t.name.as_str());
        let heard = !row.mute && t.is_none_or(|t| t.heard);
        let tint = row.color.as_deref().and_then(parse_hex_color).or_else(|| {
            t.map(|t| match t.kind {
                Kind::Instrument => rgb(0x75ad91),
                Kind::Audio => rgb(0x70a4c7),
                Kind::Bus => rgb(0xc19663),
            })
        });

        let b = r.shrink2(vec2(1., 0.));
        let shown = b.intersect(ui.clip_rect());
        if shown.is_positive() {
            self.fl.mixer.drops.push((shown, key.to_owned(), None));
        }
        let id = Id::new(("mixer-strip", key));
        let back = ui.interact(b, id, Sense::click_and_drag());
        if back.hovered() {
            self.hint(label);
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
        let mut number = head;
        if let Some(t) = t.filter(|t| t.members > 0) {
            let arrow = Rect::from_min_size(head.min, vec2(18., HEAD));
            number.min.x = arrow.right();
            let fold = ui
                .interact(arrow, id.with("fold"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            self.pages
                .probe(&format!("mixer-fold-{key}"), arrow.center());
            if fold.hovered() {
                p.block(arrow.shrink(1.), 2, rgb(0x32343b));
                let action = if t.folded { "Show" } else { "Hide" };
                self.hint(format!("{action} members of {} ({})", t.name, t.members));
            }
            p.label(
                arrow.center(),
                Align2::CENTER_CENTER,
                if t.folded {
                    ph::CARET_RIGHT
                } else {
                    ph::CARET_DOWN
                },
                13.,
                WHITE,
            );
            if fold.clicked() {
                self.fl_edit(json!({"op":"track","track":key,"folded":!t.folded}));
            }
        }
        p.bold(
            number.center(),
            Align2::CENTER_CENTER,
            &strip_number(t),
            12.,
            if selected || multi { WHITE } else { QUIET },
        );
        self.pages.probe(&format!("mixer-{key}"), number.center());

        if let Some(t) = t {
            if back.hovered() && ui.rect_contains_pointer(number) {
                self.hint(format!("{label} · Drag onto a bus or Master to set Output"));
            }
            if back.drag_started_by(PointerButton::Primary)
                && ui.input(|i| {
                    i.pointer
                        .press_origin()
                        .is_some_and(|pos| number.contains(pos))
                })
            {
                back.dnd_set_drag_payload(StripDrag(t.id.clone()));
            }
        }
        if t.is_none_or(|t| t.kind == Kind::Bus) && ui.rect_contains_pointer(head) {
            if let Some(source) =
                DragAndDrop::payload::<StripDrag>(ui.ctx()).and_then(|drag| track(d, &drag.0))
            {
                let feedback = Routes::read(&d.score).would_loop(&source.id, key);
                if feedback {
                    self.hint("This route would create a feedback loop.");
                } else if source.output != key {
                    p.outline(head.shrink(1.), 2, GREEN);
                    self.hint(format!("Route {} to {label}", source.name));
                    if ui.input(|i| i.pointer.primary_released()) {
                        self.select_track(&source.id);
                        self.fl_edit(json!({"op":"track","track":source.id,"output":key}));
                    }
                }
            }
        }

        if selected {
            p.outline(b, 2, GREEN);
        } else if multi {
            p.outline(b, 2, GREEN.gamma_multiply(0.6));
        }

        // Layout regions inside strip.
        let wide = self.fl.mixer.wide;
        let foot = Rect::from_min_max(pos2(b.left(), b.bottom() - FOOT), b.max);
        let meter_h = meter_bottom - head.bottom() - 4.;
        let meter = Rect::from_min_size(
            pos2(b.right() - if wide { 18. } else { 15. }, head.bottom() + 4.),
            vec2(if wide { 14. } else { 12. }, meter_h),
        );

        // Upward track name beside the peak meter.
        let mut column = Rect::from_min_max(
            pos2(b.left() + 2., meter.top()),
            pos2(meter.left() - 1., meter.bottom()),
        );
        if let Some(bus) = t.filter(|t| t.folded && t.members > 0) {
            let count = Rect::from_min_size(column.min, vec2(column.width(), 14.));
            p.block(count, 2, head_bg);
            p.bold(
                count.center(),
                Align2::CENTER_CENTER,
                &format!("+{}", bus.members),
                10.,
                WHITE,
            );
            column.min.y = count.bottom() + 2.;
        }
        let ink = if selected || multi {
            WHITE
        } else {
            rgb(0xc8ccd2)
        };
        let g = p.layout_no_wrap(label.to_owned(), FontId::proportional(11.5), ink);
        let at = pos2(column.center().x - g.size().y / 2., column.bottom());
        p.with_clip_rect(column.intersect(ui.clip_rect()))
            .add(epaint::TextShape::new(at, g, ink).with_angle(-FRAC_PI_2));

        let reading = Meter::new(self.fl_level_track(key))
            .probe(&format!("mixer-meter-{key}"))
            .show(ui, id.with("meter"), meter);
        if selected {
            p.outline(meter.expand(1.), 1, GREEN);
        }
        if let Some(level) = reading.hint {
            self.hint(format!("{label} - {level}"));
        }

        let cy = meter.bottom() + 12.;
        let light = Rect::from_center_size(
            pos2(b.center().x - if t.is_some() { 10. } else { 0. }, cy),
            vec2(12., 12.),
        );
        let lit =
            Light::new(heard)
                .probe(&format!("mixer-mute-{key}"))
                .show(ui, id.with("mute"), light);
        if lit.response.hovered() {
            let state = if row.mute {
                "Muted"
            } else if !heard {
                "Silenced by a solo"
            } else {
                "On"
            };
            let action = if t.is_some() {
                "Click to mute, right-click to solo"
            } else {
                "Click to mute"
            };
            self.hint(format!("{label} - {state} · {action}"));
        }
        if lit.response.clicked() {
            self.fl_edit(json!({"op":"track","track":key,"mute":!row.mute}));
        }
        if let Some(t) = t {
            let button = Rect::from_center_size(pos2(b.center().x + 9., cy), vec2(16., 16.));
            let solo = Toggle::new("S", t.solo)
                .probe(&format!("mixer-solo-{key}"))
                .show(ui, id.with("solo"), button);
            if solo.hovered() {
                self.hint(format!("{label} - Solo · Ctrl+click to add or remove"));
            }
            if solo.clicked() || lit.response.secondary_clicked() {
                let additive =
                    solo.clicked() && ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                self.mixer_solo(d, t, additive);
            }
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
            self.strip_dsp_toggles(ui, s, key, row, label, toggle_area, wide);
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
        );

        if let Some(t) = t {
            self.route_button(
                ui,
                d,
                t,
                foot.shrink(3.),
                Route::Output,
                &format!("mixer-output-{key}"),
            );
        } else {
            p.label(
                foot.center(),
                Align2::CENTER_CENTER,
                ph::SIGN_OUT,
                14.,
                QUIET,
            );
        }
        if back.clicked() {
            self.mixer_select(d, key, ui.input(|i| i.modifiers));
        }
        if back.secondary_clicked() {
            self.select_if_needed(key);
        }
        if back.middle_clicked() {
            if let Some(t) = t {
                self.mixer_rename(t);
            }
        }
        back.context_menu(|ui| self.strip_menu(ui, d, t));
    }

    fn strip_menu(&mut self, ui: &mut Ui, d: &Pages, t: Option<&TrackView>) {
        ui.spacing_mut().interact_size.y = 22.;
        ui.spacing_mut().item_spacing.y = 0.;
        ui.set_min_width(184.);
        if let Some(t) = t {
            let rename = ui.button("Rename & color…");
            self.pages.probe("mixer-item-rename", rename.rect.center());
            if rename.clicked() {
                self.mixer_rename(t);
                ui.close_menu();
            }
            self.save_instrument_item(ui, t, "mixer-track-save-library");
            let output = ui.menu_button("Output", |ui| self.route_menu(ui, d, t, Route::Output));
            self.pages
                .probe("mixer-item-output", output.response.rect.center());
            ui.menu_button("Add send", |ui| self.route_menu(ui, d, t, Route::Send));
            let group = ui.add(Button::new("Group selected").shortcut_text("Ctrl+G"));
            self.pages.probe("mixer-item-group", group.rect.center());
            if group.clicked() {
                self.mixer_group();
                ui.close_menu();
            }
        }
        let add = ui.menu_button("Add track", |ui| {
            ui.menu_button("Instrument track", |ui| {
                if ui.button("Sampler").clicked() {
                    self.load_track_instrument(None, None);
                    ui.close_menu();
                }
                for (name, path) in self.fl.browser.pact_instruments() {
                    if ui.button(name).clicked() {
                        self.load_track_instrument(None, Some(path));
                        ui.close_menu();
                    }
                }
            });
            for (kind, label) in [("audio", "Audio track"), ("bus", "Bus")] {
                let b = ui.button(label);
                self.pages
                    .probe(&format!("mixer-add-{kind}"), b.rect.center());
                if b.clicked() {
                    self.fl_edit_later(json!({"op":"add_track","kind":kind}));
                    ui.close_menu();
                }
            }
        });
        self.pages
            .probe("mixer-item-add", add.response.rect.center());
        if let Some(t) = t {
            let delete = ui.button("Delete track");
            self.pages
                .probe("mixer-item-delete-track", delete.rect.center());
            if delete.clicked() {
                self.fl_edit(json!({"op":"delete_track","track":t.id}));
                ui.close_menu();
            }
        }
        let reset = ui.button("Reset");
        self.pages.probe("mixer-item-reset", reset.rect.center());
        if reset.clicked() {
            self.fl_edit(
                json!({"op":"track","track":t.map_or("backing",|t|t.id.as_str()),"reset":true}),
            );
            ui.close_menu();
        }
        if let Some(t) = t {
            let mut enabled = t.separator;
            let sep = ui.checkbox(&mut enabled, "Separator");
            self.pages.probe("mixer-item-separator", sep.rect.center());
            if sep.changed() {
                self.fl_edit(json!({"op":"track","track":t.id,"separator":enabled}));
                ui.close_menu();
            }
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
        row: &Strip,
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
            self.fl_edit(json!({"op":"track","track":key,"invert_phase":!row.invert_phase}));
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
            self.fl_edit(json!({"op":"track","track":key,"swap_stereo":!row.swap_stereo}));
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
            self.fl_edit(json!({"op":"track","track":key,"fx_enabled":!row.fx_enabled}));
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
            self.fl_edit(json!({"op":"track","track":key,"delay_samples":samples}));
        }
        if open_custom {
            self.fl.mixer.delay_dialog =
                Some((key.to_owned(), row.delay_samples.to_string(), true));
        }
    }

    /// Popup window for typing an exact manual track delay (`0..=96_000` samples).
    fn show_delay_dialog(&mut self, ctx: &Context, d: &Pages) {
        let Some((key, mut text, mut focus)) = self.fl.mixer.delay_dialog.take() else {
            return;
        };
        if key != "backing" && track(d, &key).is_none() {
            return;
        }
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
            self.fl_edit(json!({"op":"track","track":key,"delay_samples":samples}));
        } else if open {
            self.fl.mixer.delay_dialog = Some((key, text, focus));
        }
    }

    /// Target determines whether the shared editor should expect an instrument
    /// or an effect. The bundle category is checked before queueing an edit.
    pub(super) fn mixer_drop(&mut self, d: &Pages, files: Vec<PathBuf>, at: Option<Pos2>) {
        let Some(point) = at else {
            return;
        };
        let items: Vec<_> = files
            .into_iter()
            .filter_map(browser::Item::from_file)
            .collect();
        if self.fl.mixer.empty.is_some_and(|r| r.contains(point)) {
            let mut loaded = false;
            for item in items {
                if let browser::Item::PactInstrument(file) = item {
                    self.load_track_instrument(None, Some(file));
                    loaded = true;
                }
            }
            if !loaded {
                self.status = "Drop an instrument plugin on empty Mixer space".into();
            }
            return;
        }
        let Some((_, key, mut slot)) = self
            .fl
            .mixer
            .drops
            .iter()
            .find(|(r, ..)| r.contains(point))
            .cloned()
        else {
            return;
        };
        // Subsequent files take the next empty slot *after* the previous save.
        let mut loaded = false;
        for item in items {
            if let fx @ browser::Item::PactEffect(_) = item {
                self.load_track_effect(d, &key, slot.take(), fx);
                loaded = true;
            }
        }
        if !loaded {
            self.status = "Drop an effect plugin on a Mixer strip or FX slot".into();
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
}
