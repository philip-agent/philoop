//! FL Studio's controls in Philoop's colors: knobs, lights, faders, step
//! buttons, number displays, peak meters, the main menu and toggles. Each
//! draws in a rect under an id from the caller and reports what the
//! musician did. A dragged value previews live, makes one edit when the
//! button comes up, and Esc puts back its start, as Philoop's gestures do.
//! None takes keyboard focus but a number display being typed into.
use crate::style::*;
use eframe::egui::epaint::{tessellator::path::rounded_rectangle, CornerRadiusF32};
use eframe::egui::*;
use std::f32::consts::{PI, TAU};
use std::ops::RangeInclusive;

/// FL Studio's green, of lit lights and the selected fader.
pub const GREEN: Color32 = rgb(0xa8e44a);
/// FL Studio's orange, of PAT and toolbar options that are on.
pub const ORANGE: Color32 = rgb(0xffc376);
/// A meter over 0 dB.
pub const RED: Color32 = rgb(0xff4b3e);
/// A knob's value arc.
pub const ARC: Color32 = GREEN;

/// Points of drag across a knob's range.
const TRAVEL: f64 = 200.;
/// Ctrl moves a drag or a wheel notch this share as far.
const FINE: f64 = 0.1;
/// A wheel notch turns a control as far as this many points of drag.
const NOTCH: f64 = 4.;
/// Points of drag for each step of a number display.
const PER_STEP: f64 = 4.;
/// A knob turns this far each side of twelve o'clock, in radians.
pub const SWEEP: f32 = 0.75 * PI;
/// Where 0 dB sits on a fader, as a share of its travel.
pub const UNITY: f64 = 0.8;
/// A meter's floor and top, in dB.
pub const FLOOR: f32 = -60.;
pub const TOP: f32 = 6.;
/// A meter's peak holds this many seconds, then falls this many dB a
/// second.
const HOLD: f64 = 1.;
const FALL: f32 = 20.;

/// A level in percent, as "78%".
pub fn percent_text(v: f64) -> String {
    format!("{:.0}%", v * 100.)
}

/// A pan, as "30% left", "centered" or "100% right".
pub fn pan_text(v: f64) -> String {
    let n = (v * 100.).round();
    if n == 0. {
        "centered".into()
    } else if n < 0. {
        format!("{}% left", -n)
    } else {
        format!("{n}% right")
    }
}

/// The text for a value, and the value for typed text.
type Format<'a> = Box<dyn Fn(f64) -> String + 'a>;
type Parse<'a> = Box<dyn Fn(&str) -> Option<f64> + 'a>;

/// What a dragged control did this frame. Preview `value` while it
/// `changed`, send it as one edit on `commit`, and drop the preview on
/// `cancel`.
#[derive(Clone, Debug)]
pub struct Live {
    pub response: Response,
    /// The value to show: the held value during a gesture, else the
    /// caller's.
    pub value: f64,
    pub changed: bool,
    /// A gesture that moved the value ended. A reset, a wheel notch, a
    /// click on an arrow or a typed value is a whole gesture.
    pub commit: bool,
    /// Esc ended the gesture, and `value` is its start again.
    pub cancel: bool,
    /// A right click, for the caller's menu.
    pub menu: bool,
    /// The name and value for the hint bar while the pointer is on the
    /// control or holds it, as "Volume 78%".
    pub hint: Option<String>,
}

impl Live {
    fn still(response: Response, value: f64) -> Self {
        Self {
            response,
            value,
            changed: false,
            commit: false,
            cancel: false,
            menu: false,
            hint: None,
        }
    }
    /// Moves the value as a gesture of its own.
    fn set(&mut self, value: f64) {
        if value != self.value {
            self.value = value;
            self.changed = true;
            self.commit = true;
        }
    }
}

/// Screen-pixel cursor tracker for FL Studio's unconstrained hidden-cursor drag.
/// Waits for 2px of drag motion before warping (preserving single/double clicks),
/// warps to the safe center of the window/monitor whenever the hidden cursor
/// approaches an edge, and records `origin` to restore on release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScreenDrag {
    origin: [i32; 2],
    last: [i32; 2],
    warped: bool,
}

impl ScreenDrag {
    #[cfg(any(all(windows, not(test)), test))]
    fn new(origin: [i32; 2]) -> Self {
        Self {
            origin,
            last: origin,
            warped: false,
        }
    }

    /// Advances from physical cursor `pos` inside `safe` bounds (`[min_xy, max_xy]`),
    /// with optional raw `raw_dy` fallback when the cursor is already pinned against
    /// a monitor edge. Returns `(up_px, warp_target)`.
    #[cfg(any(all(windows, not(test)), test))]
    fn step(&mut self, pos: [i32; 2], safe: [[i32; 2]; 2], raw_dy: i32) -> (i32, Option<[i32; 2]>) {
        let mut up = self.last[1].saturating_sub(pos[1]);
        self.last = pos;
        if up == 0 && raw_dy != 0 {
            up = raw_dy.saturating_neg();
        }
        let center = [
            safe[0][0] + (safe[1][0] - safe[0][0]) / 2,
            safe[0][1] + (safe[1][1] - safe[0][1]) / 2,
        ];
        let inside = pos[0] >= safe[0][0]
            && pos[0] <= safe[1][0]
            && pos[1] >= safe[0][1]
            && pos[1] <= safe[1][1];
        let should_warp = if self.warped {
            !inside
        } else {
            (pos[0] - self.origin[0]).abs() >= 2
                || (pos[1] - self.origin[1]).abs() >= 2
                || (raw_dy != 0 && !inside)
        };
        let warp = if should_warp && center != pos {
            self.warped = true;
            Some(center)
        } else {
            None
        };
        (up, warp)
    }

    #[cfg(any(all(windows, not(test)), test))]
    fn note_warped(&mut self, actual: [i32; 2]) {
        self.last = actual;
    }
}

#[cfg(all(windows, not(test)))]
fn win_cursor_pos() -> Option<[i32; 2]> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos only writes into the valid POINT we pass.
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        Some([pt.x, pt.y])
    } else {
        None
    }
}

#[cfg(all(windows, not(test)))]
fn win_set_cursor_pos(pos: [i32; 2]) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos;
    // SAFETY: SetCursorPos takes plain integer screen coordinates.
    unsafe {
        SetCursorPos(pos[0], pos[1]);
    }
}

#[cfg(all(windows, not(test)))]
fn win_safe_box(inner: Rect, ppp: f32, around: [i32; 2]) -> [[i32; 2]; 2] {
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST},
        UI::WindowsAndMessaging::GetClipCursor,
    };
    let mut left = (inner.min.x * ppp).ceil() as i32;
    let mut top = (inner.min.y * ppp).ceil() as i32;
    let mut right = (inner.max.x * ppp).floor() as i32;
    let mut bottom = (inner.max.y * ppp).floor() as i32;
    let pt = POINT {
        x: (inner.center().x * ppp).round() as i32,
        y: (inner.center().y * ppp).round() as i32,
    };
    // SAFETY: MonitorFromPoint and GetMonitorInfoW operate on plain value structs.
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    if !mon.is_null() {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            rcWork: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            dwFlags: 0,
        };
        if unsafe { GetMonitorInfoW(mon, &mut info) } != 0 {
            left = left.max(info.rcMonitor.left);
            top = top.max(info.rcMonitor.top);
            right = right.min(info.rcMonitor.right - 1);
            bottom = bottom.min(info.rcMonitor.bottom - 1);
        }
    }
    let mut clip = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: GetClipCursor only writes into the RECT we pass.
    if unsafe { GetClipCursor(&mut clip) } != 0 && clip.right > clip.left && clip.bottom > clip.top
    {
        left = left.max(clip.left);
        top = top.max(clip.top);
        right = right.min(clip.right - 1);
        bottom = bottom.min(clip.bottom - 1);
    }
    if right <= left || bottom <= top {
        return [around, around];
    }
    let mx = ((right - left) / 4).clamp(1, 32);
    let my = ((bottom - top) / 4).clamp(1, 32);
    [[left + mx, top + my], [right - mx, bottom - my]]
}

#[derive(Clone, Copy, Debug)]
struct CursorLock {
    owner: Id,
    pass: u64,
    grabbed: bool,
    #[cfg(all(windows, not(test)))]
    screen: Option<ScreenDrag>,
}

fn lock_key(ctx: &Context) -> Id {
    Id::new(("controls-cursor-lock", ctx.viewport_id()))
}

fn acquire_cursor_lock(ctx: &Context, owner: Id, inner_rect: Option<Rect>) -> CursorLock {
    let key = lock_key(ctx);
    let pass = ctx.cumulative_pass_nr();
    #[allow(unused_mut)]
    let mut grabbed = false;
    #[cfg(all(windows, not(test)))]
    let screen = inner_rect.and_then(|_| win_cursor_pos().map(ScreenDrag::new));
    #[cfg(not(all(windows, not(test))))]
    if inner_rect.is_some() {
        ctx.send_viewport_cmd(ViewportCommand::CursorGrab(viewport::CursorGrab::Locked));
        grabbed = true;
    }
    ctx.send_viewport_cmd(ViewportCommand::CursorVisible(false));
    ctx.set_cursor_icon(CursorIcon::None);
    let lock = CursorLock {
        owner,
        pass,
        grabbed,
        #[cfg(all(windows, not(test)))]
        screen,
    };
    ctx.data_mut(|d| d.insert_temp(key, lock));
    lock
}

fn release_cursor_lock(ctx: &Context) {
    let key = lock_key(ctx);
    let Some(lock) = ctx.data_mut(|d| {
        let cur = d.get_temp::<CursorLock>(key);
        d.remove::<CursorLock>(key);
        cur
    }) else {
        return;
    };
    #[cfg(all(windows, not(test)))]
    if let Some(screen) = lock.screen {
        if screen.warped {
            win_set_cursor_pos(screen.origin);
        }
    }
    if lock.grabbed {
        ctx.send_viewport_cmd(ViewportCommand::CursorGrab(viewport::CursorGrab::None));
    }
    ctx.send_viewport_cmd(ViewportCommand::CursorVisible(true));
}

/// Finalizes any active hidden-cursor knob or number drag for the current
/// viewport: keeps `CursorIcon::None` over later widgets while held, and
/// restores the cursor if the dragged control vanished or focus was lost.
pub fn finish_frame(ctx: &Context) {
    let key = lock_key(ctx);
    let Some(lock) = ctx.data(|d| d.get_temp::<CursorLock>(key)) else {
        return;
    };
    let pass = ctx.cumulative_pass_nr();
    let focused = ctx.input(|i| i.focused);
    if lock.pass == pass && focused {
        ctx.set_cursor_icon(CursorIcon::None);
    } else {
        release_cursor_lock(ctx);
    }
}

/// A press on a dragged control, kept in egui's memory until release.
#[derive(Clone, Copy, Debug)]
struct Hold {
    start: f64,
    now: f64,
    /// Travel short of a whole step, for controls that step.
    carry: f64,
    /// The pointer's height last frame.
    y: f32,
    moved: bool,
    cancelled: bool,
}

/// Wheel travel short of a whole step.
#[derive(Clone, Copy, Debug, Default)]
struct Wheel(f64);

/// Runs Philoop's gesture on a dragged control: a press holds it, moving
/// up or down turns it, the release commits and Esc cancels. When
/// `lock_cursor` is true (knobs and draggable number displays), hides the
/// cursor and allows unconstrained vertical drag past window and screen
/// edges, restoring the cursor on release, as FL Studio does. `turn` moves
/// a value by points of upward travel, finer with Ctrl, and keeps travel
/// short of a step in its carry. `reset` is where Alt+click, a middle
/// click or a double click puts the value.
#[allow(clippy::too_many_arguments)]
fn drive(
    ui: &Ui,
    response: Response,
    value: f64,
    reset: Option<f64>,
    lock_cursor: bool,
    turn: impl Fn(f64, &mut f64, f64, bool) -> f64,
    hint: impl Fn(f64) -> String,
) -> Live {
    let ctx = ui.ctx().clone();
    let id = response.id;
    let on = ui.is_enabled() && response.sense.interactive();
    let (fine, alt, esc, y, motion, pressed, down, middle, wheel, focused, inner_rect) =
        ctx.input(|i| {
            (
                i.modifiers.ctrl || i.modifiers.command,
                i.modifiers.alt,
                i.key_pressed(Key::Escape),
                i.pointer.latest_pos().map(|p| p.y),
                i.pointer.motion(),
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_down(PointerButton::Primary),
                i.pointer.button_pressed(PointerButton::Middle),
                i.raw_scroll_delta.y,
                i.focused,
                i.viewport().inner_rect,
            )
        });
    let ppp = ctx.pixels_per_point();
    let pass = ctx.cumulative_pass_nr();
    let on_it = on && response.is_pointer_button_down_on();
    let hovered = response.hovered();
    let mut live = Live::still(response, value);
    live.menu = on && live.response.secondary_clicked();
    let mut hold = ctx.data(|d| d.get_temp::<Hold>(id));
    let mut just_started = false;
    if hold.is_none() && on_it && pressed && !alt {
        hold = Some(Hold {
            start: value,
            now: value,
            carry: 0.,
            y: y.unwrap_or_default(),
            moved: false,
            cancelled: false,
        });
        just_started = true;
        if lock_cursor {
            acquire_cursor_lock(&ctx, id, inner_rect);
        }
    }
    let mut just_ended_drag = false;
    if let Some(mut h) = hold {
        // Esc cancels, and so does a dialog that disables the control or focus loss.
        if (esc || !on || !focused) && !h.cancelled {
            h.cancelled = true;
            h.now = h.start;
            live.cancel = true;
            if lock_cursor {
                release_cursor_lock(&ctx);
            }
        }
        if !h.cancelled {
            let mut up = 0.0;
            if lock_cursor {
                let key = lock_key(&ctx);
                let mut lock = ctx
                    .data(|d| d.get_temp::<CursorLock>(key))
                    .filter(|l| l.owner == id);
                if lock.is_none() && down {
                    lock = Some(acquire_cursor_lock(&ctx, id, inner_rect));
                }
                if let Some(mut l) = lock {
                    l.pass = pass;
                    if down {
                        ctx.set_cursor_icon(CursorIcon::None);
                    }
                    #[allow(unused_mut)]
                    let mut handled_win = false;
                    #[cfg(all(windows, not(test)))]
                    if let (Some(mut screen), Some(inner)) = (l.screen, inner_rect) {
                        handled_win = true;
                        if !just_started {
                            if let Some(pos) = win_cursor_pos() {
                                let safe = win_safe_box(inner, ppp, pos);
                                let raw_dy = motion.map_or(0, |m| m.y.round() as i32);
                                let (dy_px, warp) = screen.step(pos, safe, raw_dy);
                                if let Some(target) = warp {
                                    win_set_cursor_pos(target);
                                    screen.note_warped(win_cursor_pos().unwrap_or(target));
                                }
                                up = dy_px as f64 / f64::from(ppp);
                            }
                        }
                        l.screen = Some(screen);
                    }
                    if !handled_win && !just_started {
                        if let Some(m) = motion {
                            up = -f64::from(m.y) / f64::from(ppp);
                            if let Some(y) = y {
                                h.y = y;
                            }
                        } else if let Some(y) = y {
                            up = (h.y - y) as f64;
                            h.y = y;
                        }
                    }
                    ctx.data_mut(|d| d.insert_temp(key, l));
                } else if !just_started {
                    if let Some(y) = y {
                        up = (h.y - y) as f64;
                        h.y = y;
                    }
                }
            } else if let Some(y) = y {
                up = (h.y - y) as f64;
                h.y = y;
            }
            if up != 0. {
                let to = turn(h.now, &mut h.carry, up, fine);
                if to != h.now {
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
            just_ended_drag = h.moved || h.cancelled;
            if lock_cursor {
                release_cursor_lock(&ctx);
            }
            None
        };
    }
    if hold.is_none() && !just_ended_drag && on {
        let reset = reset
            .filter(|_| (on_it && ((pressed && alt) || middle)) || live.response.double_clicked());
        if let Some(to) = reset {
            live.set(to);
        } else if hovered && wheel != 0. {
            let mut carry = ctx.data(|d| d.get_temp::<Wheel>(id)).unwrap_or_default().0;
            let notches = (wheel / ctx.options(|o| o.line_scroll_speed)) as f64;
            let to = turn(live.value, &mut carry, notches * NOTCH, fine);
            ctx.data_mut(|d| d.insert_temp(id, Wheel(carry)));
            live.set(to);
        }
    }
    if on && hovered {
        // The wheel turns the control, not what scrolls around it.
        ctx.input_mut(|i| {
            i.raw_scroll_delta = Vec2::ZERO;
            i.smooth_scroll_delta = Vec2::ZERO;
        });
    }
    if hovered || hold.is_some() {
        live.hint = Some(hint(live.value));
    }
    ctx.data_mut(|d| match hold {
        Some(h) => d.insert_temp(id, h),
        None => d.remove::<Hold>(id),
    });
    live
}

/// FL Studio's volume display: "78%  -5.2 dB  0.55".
pub fn fl_volume_text(gain: f64) -> String {
    let pct = (philoop_music::mixer::fl_volume_norm(gain) * 100.).round();
    format!("{pct:.0}%  {}  {gain:.2}", db(gain as f32))
}

/// FL Studio's stereo separation display: "50% separated", "original", "50% merged".
pub fn sep_text(v: f64) -> String {
    let n = (v * 100.).round();
    if n == 0. {
        "original".into()
    } else if n < 0. {
        format!("{}% separated", -n)
    } else {
        format!("{n}% merged")
    }
}

/// FL Studio's EQ gain display: "+3.5 dB".
pub fn eq_db_text(v: f64) -> String {
    if v.abs() < 0.05 {
        "0.0 dB".into()
    } else {
        format!("{v:+.1} dB")
    }
}

/// FL Studio's EQ frequency display: "90 Hz" or "1.50 kHz".
pub fn eq_hz_text(v: f64) -> String {
    if v >= 1000. {
        format!("{:.2} kHz", v / 1000.)
    } else {
        format!("{v:.0} Hz")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KnobCurve {
    Linear,
    /// FL Studio's `0..=100%` channel volume taper (`0.0..=1.0` gain, default 78% = -5.2 dB).
    FlVolume,
    /// Logarithmic frequency across `EQ_MIN_HZ..=EQ_MAX_HZ`.
    LogHz,
}

/// FL Studio's knob, as the Channel rack's volume and pan and the Mixer's
/// pan. Drag up or down, with Ctrl to go finer, or turn the wheel over
/// it. Alt+click, a middle click or a double click resets it. Its arc
/// shows the value from the bottom left or, for a pan, from the top.
pub struct Knob<'a> {
    name: &'a str,
    value: f64,
    range: RangeInclusive<f64>,
    default: f64,
    center: bool,
    curve: KnobCurve,
    arc_pos: Color32,
    arc_neg: Color32,
    format: Format<'a>,
    enabled: bool,
    probe: Option<&'a str>,
}

impl<'a> Knob<'a> {
    /// A level shown in percent, as "Volume 78%".
    pub fn level(name: &'a str, value: f64, range: RangeInclusive<f64>, default: f64) -> Self {
        Self {
            name,
            value,
            range,
            default,
            center: false,
            curve: KnobCurve::Linear,
            arc_pos: ARC,
            arc_neg: ARC,
            format: Box::new(percent_text),
            enabled: true,
            probe: None,
        }
    }
    /// FL Studio's channel volume knob: `0..=100%` FL volume taper, default 78% (-5.2 dB).
    pub fn fl_volume(name: &'a str, gain: f64) -> Self {
        Self {
            name,
            value: gain,
            range: 0.0..=1.0,
            default: philoop_music::mixer::default_channel_volume(),
            center: false,
            curve: KnobCurve::FlVolume,
            arc_pos: ARC,
            arc_neg: ARC,
            format: Box::new(fl_volume_text),
            enabled: true,
            probe: None,
        }
    }
    /// A pan from -1, hard left, to 1, hard right, reset to the center.
    pub fn pan(name: &'a str, value: f64) -> Self {
        Self {
            center: true,
            format: Box::new(pan_text),
            ..Self::level(name, value, -1.0..=1.0, 0.)
        }
    }
    /// FL Studio's stereo separation knob: blue left (separated) / purple right (merged).
    pub fn stereo_sep(name: &'a str, value: f64) -> Self {
        Self {
            center: true,
            arc_neg: rgb(0x4ea6ff),
            arc_pos: rgb(0xb47aff),
            format: Box::new(sep_text),
            ..Self::level(name, value, -1.0..=1.0, 0.)
        }
    }
    /// FX slot dry/wet mix knob (`0..=100%`, default 100%).
    pub fn mix(name: &'a str, value: f64) -> Self {
        Self::level(name, value, 0.0..=1.0, 1.0)
    }
    /// Logarithmic EQ frequency knob (`10 Hz..=20 kHz`).
    pub fn eq_freq(name: &'a str, hz: f64, default_hz: f64) -> Self {
        Self {
            name,
            value: hz,
            range: philoop_music::mixer::EQ_MIN_HZ..=philoop_music::mixer::EQ_MAX_HZ,
            default: default_hz,
            center: false,
            curve: KnobCurve::LogHz,
            arc_pos: rgb(0x88c8ff),
            arc_neg: rgb(0x88c8ff),
            format: Box::new(eq_hz_text),
            enabled: true,
            probe: None,
        }
    }
    /// Override the arc color.
    pub fn arc_color(mut self, color: Color32) -> Self {
        self.arc_pos = color;
        self.arc_neg = color;
        self
    }
    /// How the hint bar shows the value.
    pub fn format(mut self, format: impl Fn(f64) -> String + 'a) -> Self {
        self.format = Box::new(format);
        self
    }
    /// A disabled knob is dimmed and takes no input.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Names the knob for tests, which find it with `probe`.
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    fn to_norm(&self, v: f64) -> f64 {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        match self.curve {
            KnobCurve::Linear => ((v - lo) / (hi - lo)).clamp(0., 1.),
            KnobCurve::FlVolume => philoop_music::mixer::fl_volume_norm(v).clamp(0., 1.),
            KnobCurve::LogHz => philoop_music::mixer::EqBand::norm_from_hz(v),
        }
    }
    /// The value arc's ends, in radians clockwise from twelve o'clock.
    pub fn arc(&self) -> [f32; 2] {
        self.arc_at(self.value)
    }
    fn arc_at(&self, v: f64) -> [f32; 2] {
        let t = self.to_norm(v);
        let angle = |u: f64| (2. * u - 1.) as f32 * SWEEP;
        let from = if self.center { 0. } else { -SWEEP };
        [from, angle(t)]
    }
    pub fn show(self, ui: &mut Ui, id: Id, r: Rect) -> Live {
        let mut response = ui.interact(r, id, sense(self.enabled));
        if self.enabled {
            response = response.on_hover_cursor(CursorIcon::ResizeVertical);
        }
        mark(ui, self.probe, r.center());
        let curve = self.curve;
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let to_norm = |v: f64| match curve {
            KnobCurve::Linear => ((v - lo) / (hi - lo)).clamp(0., 1.),
            KnobCurve::FlVolume => philoop_music::mixer::fl_volume_norm(v).clamp(0., 1.),
            KnobCurve::LogHz => philoop_music::mixer::EqBand::norm_from_hz(v),
        };
        let from_norm = |t: f64| {
            let t = t.clamp(0., 1.);
            match curve {
                KnobCurve::Linear => lo + t * (hi - lo),
                KnobCurve::FlVolume => philoop_music::mixer::fl_volume_gain(t),
                KnobCurve::LogHz => philoop_music::mixer::EqBand::hz_from_norm(t),
            }
        };
        let live = drive(
            ui,
            response,
            self.value,
            Some(self.default),
            true,
            |v, _, up, fine| {
                let step = up / TRAVEL * if fine { FINE } else { 1. };
                match curve {
                    KnobCurve::Linear => (v + step * (hi - lo)).clamp(lo, hi),
                    _ => from_norm(to_norm(v) + step),
                }
            },
            |v| format!("{} {}", self.name, (self.format)(v)),
        );
        let enabled = self.enabled && ui.is_enabled();
        let [a, b] = self.arc_at(live.value);
        let p = ui.painter();
        let c = r.center();
        let ring = r.width().min(r.height()) / 2. - 1.;
        let body = ring - 2.;
        // The sweep the value can fill, then the value.
        p.add(arc(c, ring, -SWEEP, SWEEP, fade(rgb(0x111214), enabled)));
        if (b - a).abs() > 0.005 {
            let color = if self.center && b < a {
                self.arc_neg
            } else {
                self.arc_pos
            };
            p.add(arc(c, ring, a, b, fade(color, enabled)));
        }
        p.circle_filled(c + vec2(0., 1.), body + 0.5, Color32::from_black_alpha(110));
        let top = if enabled && live.response.hovered() {
            rgb(0x8a9197)
        } else {
            rgb(0x72797f)
        };
        let outline = circle(c, body);
        shade(
            p,
            &outline,
            fade(top, enabled),
            fade(rgb(0x262c31), enabled),
        );
        p.add(Shape::closed_line(
            outline,
            Stroke::new(1_f32, fade(rgb(0x191c20), enabled)),
        ));
        let dir = vec2(b.sin(), -b.cos());
        p.line_segment(
            [c + dir * body * 0.3, c + dir * (body - 1.5)],
            Stroke::new(2_f32, fade(rgb(0xd5dbdf), enabled)),
        );
        live
    }
}

/// FL Studio's green light, as the mute switch of a channel or a mixer
/// track, lit while it plays. A click toggles it. Ctrl+click or a right
/// click asks to solo. Shift+click locks its mute state; Alt+click or
/// Alt+right-click asks for Alt-solo (keeping upstream sources).
pub struct Light<'a> {
    on: bool,
    locked: bool,
    enabled: bool,
    probe: Option<&'a str>,
}

/// What a click on a light asked for.
#[derive(Clone, Debug)]
pub struct Lit {
    pub response: Response,
    pub toggle: bool,
    pub solo: bool,
    pub alt_solo: bool,
    pub lock: bool,
}

impl<'a> Light<'a> {
    pub fn new(on: bool) -> Self {
        Self {
            on,
            locked: false,
            enabled: true,
            probe: None,
        }
    }
    /// Marks the light as mute-locked (immune to solo-by-muting).
    pub fn locked(mut self, locked: bool) -> Self {
        self.locked = locked;
        self
    }
    /// A disabled light is dimmed and takes no clicks.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    pub fn show(self, ui: &mut Ui, id: Id, r: Rect) -> Lit {
        let sense = if self.enabled {
            Sense::CLICK
        } else {
            Sense::hover()
        };
        let response = ui.interact(r, id, sense);
        mark(ui, self.probe, r.center());
        let enabled = self.enabled && ui.is_enabled();
        let (ctrl, shift, alt) = ui.input(|i| {
            (
                i.modifiers.ctrl || i.modifiers.command,
                i.modifiers.shift,
                i.modifiers.alt,
            )
        });
        let lock = enabled && response.clicked() && shift && !ctrl && !alt;
        let alt_solo = enabled && alt && (response.clicked() || response.secondary_clicked());
        let toggle = enabled && response.clicked() && !ctrl && !shift && !alt;
        let solo =
            enabled && !alt && (response.secondary_clicked() || (response.clicked() && ctrl));
        let p = ui.painter();
        let c = r.center();
        let radius = r.width().min(r.height()) / 2.;
        let body = radius - 1.5;
        if self.on && enabled {
            p.circle_filled(c, radius + 2., GREEN.gamma_multiply(0.16));
        }
        p.circle_filled(c, radius, fade(rgb(0x0f1012), enabled));
        let (center, edge, rim) = if self.on {
            (rgb(0xdaf8a6), rgb(0x76c62f), rgb(0x3a6a0e))
        } else {
            (rgb(0x4d564d), rgb(0x272c28), rgb(0x191c1a))
        };
        let outline = circle(c, body);
        fan(
            p,
            (c - vec2(0., body * 0.3), fade(center, enabled)),
            &outline,
            |_| fade(edge, enabled),
        );
        p.add(Shape::closed_line(
            outline,
            Stroke::new(1_f32, fade(rim, enabled)),
        ));
        if self.locked {
            p.circle_stroke(c, radius - 0.5, Stroke::new(1.2_f32, fade(ORANGE, enabled)));
        }
        if enabled && response.hovered() {
            p.circle_stroke(c, radius + 0.5, Stroke::new(1_f32, rgb(0x70747c)));
        }
        Lit {
            response,
            toggle,
            solo,
            alt_solo,
            lock,
        }
    }
}

/// Where `gain` sits on an FL Studio mixer fader, from 0 (silent) to 1
/// (+5.6 dB), with 0.0 dB at `UNITY` (`0.8`).
pub fn fader_position(gain: f64) -> f64 {
    philoop_music::mixer::fl_volume_norm(gain) / philoop_music::mixer::MAX_VOLUME_NORM
}

/// The linear gain at a place on an FL Studio mixer fader.
pub fn fader_gain(position: f64) -> f64 {
    philoop_music::mixer::fl_volume_gain(
        position.clamp(0., 1.) * philoop_music::mixer::MAX_VOLUME_NORM,
    )
}

/// FL Studio's mixer fader: a cap on a groove marked at 0 dB, green while
/// its track is selected. The cap follows a drag up or down, finer with
/// Ctrl, and steps with the wheel. Alt+click, a middle click or a double
/// click resets it. Its value is a linear gain.
pub struct Fader<'a> {
    name: &'a str,
    gain: f64,
    default: f64,
    selected: bool,
    enabled: bool,
    probe: Option<&'a str>,
}

impl<'a> Fader<'a> {
    /// A mixer track's volume, reset to 0 dB.
    pub fn volume(gain: f64) -> Self {
        Self {
            name: "Volume",
            gain,
            default: 1.,
            selected: false,
            enabled: true,
            probe: None,
        }
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    /// A disabled fader is dimmed and takes no input.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Names the fader's cap for tests.
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    /// The cap for `gain` on a fader drawn in `r`.
    pub fn cap(r: Rect, gain: f64) -> Rect {
        let w = r.width().min(18.);
        let size = vec2(w, (w * 1.6).round());
        let span = (r.height() - size.y).max(0.);
        let at = fader_position(gain).clamp(0., 1.) as f32;
        Rect::from_center_size(
            pos2(r.center().x, r.bottom() - size.y / 2. - at * span),
            size,
        )
    }
    pub fn show(self, ui: &mut Ui, id: Id, r: Rect) -> Live {
        let mut response = ui.interact(r, id, sense(self.enabled));
        if self.enabled {
            response = response.on_hover_cursor(CursorIcon::ResizeVertical);
        }
        mark(ui, self.probe, Self::cap(r, self.gain).center());
        let zero = Self::cap(r, 1.);
        let span = (r.height() - zero.height()).max(1.) as f64;
        let live = drive(
            ui,
            response,
            self.gain,
            Some(self.default),
            false,
            |v, _, up, fine| {
                fader_gain(fader_position(v).min(1.) + up / span * if fine { FINE } else { 1. })
            },
            |v| format!("{} {}", self.name, db(v as f32)),
        );
        let enabled = self.enabled && ui.is_enabled();
        let p = ui.painter();
        let cap = Self::cap(r, live.value);
        let x = r.center().x;
        let half = zero.height() / 2.;
        let (top, bottom) = (r.top() + half, r.bottom() - half);
        p.block(
            Rect::from_x_y_ranges(x - 2.0..=x + 2., top - 2.0..=bottom + 2.),
            2,
            fade(rgb(0x0e0f11), enabled),
        );
        if self.selected {
            // FL Studio lights the groove under a selected track's cap.
            p.block(
                Rect::from_x_y_ranges(x - 1.0..=x + 1., cap.center().y..=bottom + 1.),
                1,
                fade(rgb(0x8dbc4a), enabled),
            );
        }
        let y = zero.center().y.round() + 0.5;
        for side in [-1., 1.] {
            p.rule(
                pos2(x + side * 4., y),
                pos2(x + side * r.width() / 2., y),
                fade(rgb(0x7a7e87), enabled),
            );
        }
        let (hi, lo, groove) = if self.selected {
            (rgb(0xd7ff89), rgb(0x4f8101), rgb(0x2b4706))
        } else {
            (rgb(0xd5d8df), rgb(0x55585f), rgb(0x2a2c31))
        };
        let hi = if enabled && live.response.hovered() {
            blend(hi, WHITE, 0.25)
        } else {
            hi
        };
        p.block(
            cap.translate(vec2(0., 2.)),
            3,
            Color32::from_black_alpha(90),
        );
        let outline = rounded(cap, 2.);
        shade(p, &outline, fade(hi, enabled), fade(lo, enabled));
        p.add(Shape::closed_line(
            outline,
            Stroke::new(1_f32, fade(rgb(0x141518), enabled)),
        ));
        let line = |y: f32, color: Color32| {
            p.rule(
                pos2(cap.left() + 2., y),
                pos2(cap.right() - 2., y),
                fade(color, enabled),
            )
        };
        let mid = cap.center().y.round() + 0.5;
        line(mid, groove);
        line(mid + 1., blend(hi, WHITE, 0.3));
        for dy in [-0.3, 0.3] {
            line(
                (cap.center().y + dy * cap.height()).round() + 0.5,
                blend(groove, lo, 0.4),
            );
        }
        live
    }
}

/// One gesture on a row of steps: the steps it changed and whether they
/// lit up or went out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepEdit {
    pub steps: Vec<usize>,
    pub on: bool,
}

/// A row being painted with the first step's new state, from step `lo` to
/// `hi`. Esc drops it until the button comes up.
#[derive(Clone, Copy, Debug)]
struct Paint {
    on: bool,
    lo: usize,
    hi: usize,
    dropped: bool,
}

/// FL Studio's step buttons for one channel: blocks of four, grey then
/// red-grey, lit pale when on. A left click lights a step and a right
/// click puts it out. A drag paints the first step's new state over every
/// step the pointer crosses, as one edit when the button comes up, and
/// Esc drops it.
pub struct Steps<'a> {
    count: usize,
    probe: Option<&'a str>,
}

impl<'a> Steps<'a> {
    pub fn new(count: usize) -> Self {
        Self { count, probe: None }
    }
    /// Names each step for tests, as "step-0".
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    /// Step `i`'s button in a row of `count` across `r`.
    pub fn cell(r: Rect, count: usize, i: usize) -> Rect {
        let w = r.width() / count.max(1) as f32;
        let gap = (w * 0.16).clamp(1., 4.);
        Rect::from_min_max(
            pos2(r.left() + w * i as f32 + gap / 2., r.top()),
            pos2(r.left() + w * (i + 1) as f32 - gap / 2., r.bottom()),
        )
    }
    pub fn show(
        self,
        ui: &mut Ui,
        id: Id,
        r: Rect,
        is_on: impl Fn(usize) -> bool,
    ) -> Option<StepEdit> {
        let n = self.count;
        if n == 0 {
            return None;
        }
        let response = ui.interact(r, id, Sense::CLICK | Sense::DRAG);
        if cfg!(test) {
            if let Some(key) = self.probe {
                for i in 0..n {
                    mark(
                        ui,
                        Some(&format!("{key}-{i}")),
                        Self::cell(r, n, i).center(),
                    );
                }
            }
        }
        let ctx = ui.ctx().clone();
        let at = |x: f32| (((x - r.left()) / r.width() * n as f32).max(0.) as usize).min(n - 1);
        let (x, left, right, left_down, right_down, esc) = ctx.input(|i| {
            (
                i.pointer.latest_pos().map(|p| p.x),
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_pressed(PointerButton::Secondary),
                i.pointer.button_down(PointerButton::Primary),
                i.pointer.button_down(PointerButton::Secondary),
                i.key_pressed(Key::Escape),
            )
        });
        let mut paint = ctx.data(|d| d.get_temp::<Paint>(id));
        // A press and its release in one frame still counts.
        let pressed = (response.is_pointer_button_down_on() && (left || right))
            || response.clicked()
            || response.secondary_clicked();
        if let (None, true, Some(x)) = (paint, ui.is_enabled() && pressed, x) {
            paint = Some(Paint {
                on: left || response.clicked(),
                lo: at(x),
                hi: at(x),
                dropped: false,
            });
        }
        let mut edit = None;
        if let Some(mut stroke) = paint {
            stroke.dropped |= esc || !ui.is_enabled();
            if let (Some(x), false) = (x, stroke.dropped) {
                stroke.lo = stroke.lo.min(at(x));
                stroke.hi = stroke.hi.max(at(x));
            }
            paint = if (stroke.on && left_down) || (!stroke.on && right_down) {
                Some(stroke)
            } else {
                let steps: Vec<usize> = (stroke.lo..=stroke.hi)
                    .filter(|&i| !stroke.dropped && is_on(i) != stroke.on)
                    .collect();
                if !steps.is_empty() {
                    edit = Some(StepEdit {
                        steps,
                        on: stroke.on,
                    });
                }
                None
            };
        }
        ctx.data_mut(|d| match paint {
            Some(stroke) => d.insert_temp(id, stroke),
            None => d.remove::<Paint>(id),
        });
        let hover = response.hover_pos().map(|q| at(q.x));
        let p = ui.painter();
        for i in 0..n {
            let lit = match paint {
                Some(s) if !s.dropped && (s.lo..=s.hi).contains(&i) => s.on,
                _ => is_on(i),
            };
            let (top, bottom) = match ((i / 4) % 2 == 1, lit) {
                (false, false) => (rgb(0x62686c), rgb(0x4b5155)),
                (true, false) => (rgb(0x726162), rgb(0x5b4a4b)),
                (false, true) => (rgb(0xc8d6df), rgb(0x95a5af)),
                (true, true) => (rgb(0xe8cdcd), rgb(0xb89b9c)),
            };
            let lift = if hover == Some(i) { 0.12 } else { 0. };
            let b = Self::cell(r, n, i);
            let outline = rounded(b, 2.5);
            shade(
                p,
                &outline,
                blend(top, WHITE, lift),
                blend(bottom, WHITE, lift),
            );
            p.add(Shape::closed_line(
                outline,
                Stroke::new(1_f32, rgb(0x1c2124)),
            ));
            // The slot near the top of FL Studio's buttons.
            let y = (b.top() + b.height() * 0.2).round();
            let slot = Rect::from_min_max(
                pos2(b.left() + b.width() * 0.22, y),
                pos2(b.right() - b.width() * 0.22, y + 2.),
            );
            let (dark, shine) = if lit {
                (rgb(0x7a8a94), rgb(0xe2eaef))
            } else {
                (rgb(0x2a3034), rgb(0x6c7276))
            };
            p.block(slot, 0, dark);
            p.block(
                Rect::from_min_size(slot.left_bottom(), vec2(slot.width(), 1.)),
                0,
                shine,
            );
        }
        edit
    }
}

/// A value being typed into a number display, and the text it started
/// from.
#[derive(Clone, Debug)]
struct Typing {
    text: String,
    from: String,
}

/// FL Studio's number display, as the Channel rack's mixer track selector
/// ("---" for Master) or the tempo ("140.000"). Drag up or down, with
/// Ctrl for fine steps, turn the wheel, or click its arrows to step once.
/// A double click types a value: Enter keeps it and Esc cancels. A right
/// click asks the caller for a menu.
pub struct Number<'a> {
    name: &'a str,
    value: f64,
    range: RangeInclusive<f64>,
    step: f64,
    fine: f64,
    format: Format<'a>,
    parse: Parse<'a>,
    lcd: bool,
    probe: Option<&'a str>,
}

impl<'a> Number<'a> {
    /// Whole steps, shown as whole numbers.
    pub fn new(name: &'a str, value: f64, range: RangeInclusive<f64>) -> Self {
        Self {
            name,
            value,
            range,
            step: 1.,
            fine: 1.,
            format: Box::new(|v| format!("{v:.0}")),
            parse: Box::new(|s| s.trim().parse().ok().filter(|v: &f64| v.is_finite())),
            lcd: false,
            probe: None,
        }
    }
    /// How far a step goes.
    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }
    /// How far a step goes with Ctrl, and what typed values round to.
    pub fn fine(mut self, fine: f64) -> Self {
        self.fine = fine;
        self
    }
    /// The text for a value, as "---" for Master.
    pub fn format(mut self, format: impl Fn(f64) -> String + 'a) -> Self {
        self.format = Box::new(format);
        self
    }
    /// The value for typed text. By default, a plain number.
    pub fn parse(mut self, parse: impl Fn(&str) -> Option<f64> + 'a) -> Self {
        self.parse = Box::new(parse);
        self
    }
    /// FL Studio's light display, its fraction in smaller digits, as its
    /// tempo.
    pub fn lcd(mut self) -> Self {
        self.lcd = true;
        self
    }
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    /// The arrows that step up and down, at the right of a display wide
    /// enough for them.
    pub fn arrows(r: Rect) -> Option<[Rect; 2]> {
        (r.width() >= 30.).then(|| {
            let x = r.right() - 11.;
            [
                Rect::from_min_max(pos2(x, r.top()), pos2(r.right(), r.center().y)),
                Rect::from_min_max(pos2(x, r.center().y), r.max),
            ]
        })
    }
    pub fn show(self, ui: &mut Ui, id: Id, r: Rect) -> Live {
        mark(ui, self.probe, r.center());
        match ui.ctx().data(|d| d.get_temp::<Typing>(id)) {
            Some(typing) => self.typed(ui, id, r, typing),
            None => self.dragged(ui, id, r),
        }
    }
    fn dragged(self, ui: &mut Ui, id: Id, r: Rect) -> Live {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let (step, fine) = (self.step, self.fine);
        let response = ui
            .interact(r, id, Sense::CLICK | Sense::DRAG)
            .on_hover_cursor(CursorIcon::ResizeVertical);
        let on_arrow = Self::arrows(r)
            .zip(ui.ctx().input(|i| i.pointer.latest_pos()))
            .is_some_and(|([up, down], at)| up.contains(at) || down.contains(at));
        let key = lock_key(ui.ctx());
        let lock_cursor = !on_arrow
            || ui
                .ctx()
                .data(|d| d.get_temp::<CursorLock>(key).is_some_and(|l| l.owner == id));
        let mut live = drive(
            ui,
            response,
            self.value,
            None,
            lock_cursor,
            |v, carry, up, small| {
                *carry += up / PER_STEP;
                let n = carry.trunc();
                *carry -= n;
                snap(
                    (v + n * if small { fine } else { step }).clamp(lo, hi),
                    fine,
                )
            },
            |v| format!("{} {}", self.name, (self.format)(v)),
        );
        let arrow = Self::arrows(r)
            .zip(live.response.interact_pointer_pos())
            .and_then(|([up, down], at)| {
                if up.contains(at) {
                    Some(step)
                } else if down.contains(at) {
                    Some(-step)
                } else {
                    None
                }
            });
        if let (true, Some(by)) = (live.response.clicked(), arrow) {
            live.set(snap((live.value + by).clamp(lo, hi), fine));
        }
        if live.response.double_clicked() && arrow.is_none() && ui.is_enabled() {
            let text = (self.format)(live.value);
            let ctx = ui.ctx();
            let field = id.with("type");
            ctx.memory_mut(|m| m.request_focus(field));
            let mut state = TextEdit::load_state(ctx, field).unwrap_or_default();
            state.cursor.set_char_range(Some(text::CCursorRange::two(
                text::CCursor::default(),
                text::CCursor::new(text.chars().count()),
            )));
            state.store(ctx, field);
            let typing = Typing {
                from: text.clone(),
                text,
            };
            return self.typed(ui, id, r, typing);
        }
        let (bg, edge, ink) = self.colors();
        let p = ui.painter();
        let hot = live.response.hovered() || live.response.is_pointer_button_down_on();
        p.block(r, 3, bg);
        p.outline(r, 3, if hot { blend(edge, WHITE, 0.3) } else { edge });
        let arrows = Self::arrows(r);
        let body = Rect::from_min_max(
            r.min,
            pos2(arrows.map_or(r.right(), |[a, _]| a.left()), r.bottom()),
        );
        let text = (self.format)(live.value);
        let font = self.font(r);
        let (whole, fraction) = match (self.lcd, text.find('.')) {
            (true, Some(i)) => text.split_at(i),
            _ => (text.as_str(), ""),
        };
        let big = p.layout_no_wrap(whole.into(), font.clone(), ink);
        let small = p.layout_no_wrap(
            fraction.into(),
            FontId::new(font.size * 0.7, font.family.clone()),
            ink,
        );
        let left = body.center().x - (big.size().x + small.size().x) / 2.;
        let bottom = body.center().y + big.size().y / 2.;
        let width = big.size().x;
        p.galley(pos2(left, bottom - big.size().y), big, ink);
        p.galley(pos2(left + width, bottom - small.size().y), small, ink);
        if let Some(arrows) = arrows {
            let pointer = live.response.hover_pos();
            for (k, a) in arrows.into_iter().enumerate() {
                let s = if k == 0 { 1. } else { -1. };
                let c = a.center() + vec2(-1., 2. * s);
                let color = if pointer.is_some_and(|q| a.contains(q)) {
                    ink
                } else {
                    ink.gamma_multiply(0.45)
                };
                p.add(Shape::convex_polygon(
                    vec![
                        c + vec2(-2.5, 1.5 * s),
                        c + vec2(0., -1.5 * s),
                        c + vec2(2.5, 1.5 * s),
                    ],
                    color,
                    Stroke::NONE,
                ));
            }
        }
        live
    }
    /// The text field that takes the display's place while a value is
    /// typed.
    fn typed(self, ui: &mut Ui, id: Id, r: Rect, mut typing: Typing) -> Live {
        let ctx = ui.ctx().clone();
        let (bg, _, ink) = self.colors();
        ui.painter().block(r, 3, bg);
        ui.painter().outline(r, 3, ACCENT);
        let mut field = ui.new_child(
            UiBuilder::new()
                .max_rect(r.shrink2(vec2(3., 0.)))
                .layout(Layout::centered_and_justified(Direction::LeftToRight)),
        );
        let response = field.add(
            TextEdit::singleline(&mut typing.text)
                .id(id.with("type"))
                .frame(false)
                .margin(Margin::ZERO)
                .horizontal_align(Align::Center)
                .vertical_align(Align::Center)
                .font(self.font(r))
                .text_color(ink)
                .desired_width(r.width() - 6.),
        );
        let mut live = Live::still(response, self.value);
        if live.response.has_focus() {
            ctx.data_mut(|d| d.insert_temp(id, typing));
        } else {
            ctx.data_mut(|d| d.remove::<Typing>(id));
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                live.cancel = true;
            } else if typing.text != typing.from {
                if let Some(v) = (self.parse)(&typing.text) {
                    let (lo, hi) = (*self.range.start(), *self.range.end());
                    live.set(snap(v.clamp(lo, hi), self.fine));
                }
            }
        }
        live
    }
    fn colors(&self) -> (Color32, Color32, Color32) {
        if self.lcd {
            (rgb(0xc2d1d8), rgb(0x7d8c94), rgb(0x1c265f))
        } else {
            (rgb(0x141518), rgb(0x3a3c43), rgb(0xdfe4e8))
        }
    }
    fn font(&self, r: Rect) -> FontId {
        let size = (r.height() * 0.6).clamp(10., 20.);
        if self.lcd {
            FontId::proportional(size)
        } else {
            strong(size)
        }
    }
}

/// `v` on the grid of `unit`. A unit such as 0.001 rounds to its decimals.
fn snap(v: f64, unit: f64) -> f64 {
    if unit <= 0. {
        return v;
    }
    let k = (1. / unit).round();
    if k >= 1. && (k * unit - 1.).abs() < 1e-9 {
        (v * k).round() / k
    } else {
        (v / unit).round() * unit
    }
}

/// A linear gain in dB on a meter, from `FLOOR` to `TOP`.
pub fn meter_db(gain: f32) -> f32 {
    if gain > 0. {
        (20. * gain.log10()).clamp(FLOOR, TOP)
    } else {
        FLOOR
    }
}

/// How far up a meter a linear gain reaches: 0 at `FLOOR`, 1 at `TOP`,
/// evenly in dB.
pub fn meter_fraction(gain: f32) -> f32 {
    (meter_db(gain) - FLOOR) / (TOP - FLOOR)
}

/// A meter's peak tick. It holds `HOLD` seconds, then falls `FALL` dB a
/// second until a level reaches it again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    db: f32,
    since: f64,
}

impl Default for Peak {
    fn default() -> Self {
        Self {
            db: FLOOR,
            since: f64::NEG_INFINITY,
        }
    }
}

impl Peak {
    /// The tick at `now`, in seconds.
    pub fn at(&self, now: f64) -> f32 {
        let late = (now - self.since - HOLD).max(0.) as f32;
        (self.db - FALL * late).max(FLOOR)
    }
    /// The tick once a level of `db` arrives at `now`.
    pub fn update(&mut self, db: f32, now: f64) -> f32 {
        let tick = self.at(now);
        if db >= tick {
            *self = Self { db, since: now };
            db
        } else {
            tick
        }
    }
}

/// The bar's color at a level: green, then yellow toward 0 dB, red over.
fn tint(db: f32) -> Color32 {
    const STOPS: [(f32, Color32); 4] = [
        (FLOOR, rgb(0x2a8a3a)),
        (-18., rgb(0x63d23f)),
        (-6., rgb(0xe6dc45)),
        (0., rgb(0xffa035)),
    ];
    if db > 0. {
        return RED;
    }
    for w in STOPS.windows(2) {
        let ((a, from), (b, to)) = (w[0], w[1]);
        if db <= b {
            return blend(from, to, ((db - a) / (b - a)).clamp(0., 1.));
        }
    }
    RED
}

/// FL Studio's peak meter: a thin bar for each side, filling green, then
/// yellow toward 0 dB and red over, evenly in dB from `FLOOR` to `TOP`,
/// with a tick at each recent peak.
pub struct Meter<'a> {
    levels: [f32; 2],
    probe: Option<&'a str>,
}

/// A meter as drawn: its peaks in dB and, while the pointer is on it, the
/// level there for the hint bar, as FL Studio shows.
#[derive(Clone, Debug)]
pub struct Reading {
    pub response: Response,
    pub peaks: [f32; 2],
    pub hint: Option<String>,
}

impl<'a> Meter<'a> {
    /// Left and right levels as linear gains.
    pub fn new(levels: [f32; 2]) -> Self {
        Self {
            levels,
            probe: None,
        }
    }
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    pub fn show(self, ui: &mut Ui, id: Id, r: Rect) -> Reading {
        let response = ui.interact(r, id, Sense::hover());
        mark(ui, self.probe, r.center());
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let mut held = ctx
            .data(|d| d.get_temp::<[Peak; 2]>(id))
            .unwrap_or_default();
        let peaks = [0, 1].map(|k| held[k].update(meter_db(self.levels[k]), now));
        ctx.data_mut(|d| d.insert_temp(id, held));
        if peaks.iter().any(|&db| db > FLOOR) {
            ctx.request_repaint();
        }
        let p = ui.painter();
        p.block(r, 1, rgb(0x0c0d0f));
        let inner = r.shrink(1.);
        let w = (inner.width() - 1.) / 2.;
        let y = |db: f32| inner.bottom() - inner.height() * (db - FLOOR) / (TOP - FLOOR);
        for (k, peak) in peaks.into_iter().enumerate() {
            let bar = Rect::from_min_size(
                pos2(inner.left() + k as f32 * (w + 1.), inner.top()),
                vec2(w, inner.height()),
            );
            let level = meter_db(self.levels[k]);
            if level > FLOOR {
                // A quad from each color stop under the level to the next.
                let mut dbs: Vec<f32> = [FLOOR, -18., -6., 0., 0.001]
                    .into_iter()
                    .filter(|&db| db < level)
                    .collect();
                dbs.push(level);
                let mut mesh = Mesh::default();
                for (i, &db) in dbs.iter().enumerate() {
                    mesh.colored_vertex(pos2(bar.left(), y(db)), tint(db));
                    mesh.colored_vertex(pos2(bar.right(), y(db)), tint(db));
                    if i > 0 {
                        let v = 2 * i as u32;
                        mesh.add_triangle(v - 2, v - 1, v);
                        mesh.add_triangle(v - 1, v, v + 1);
                    }
                }
                p.add(mesh);
            }
            if peak > FLOOR {
                let t = y(peak).round();
                p.block(
                    Rect::from_x_y_ranges(bar.x_range(), t - 1.0..=t + 1.),
                    0,
                    blend(tint(peak), WHITE, 0.3),
                );
            }
        }
        let hint = response.hover_pos().map(|q| {
            let up = ((inner.bottom() - q.y) / inner.height()).clamp(0., 1.);
            format!("{:.1} dB", FLOOR + (TOP - FLOOR) * up)
        });
        Reading {
            response,
            peaks,
            hint,
        }
    }
}

/// FL Studio's main menu, FILE EDIT ADD …, as text across the toolbar. A
/// click opens a title's menu, filled by `add`. While one is open the
/// pointer opens the others. Esc, a click outside or on its title closes
/// it.
pub struct MenuBar<'a> {
    titles: &'a [&'a str],
    probe: Option<&'a str>,
}

impl<'a> MenuBar<'a> {
    pub fn new(titles: &'a [&'a str]) -> Self {
        Self {
            titles,
            probe: None,
        }
    }
    /// Names each title for tests, as "menu-FILE".
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    /// Draws the titles from the left of `r` and returns the one whose
    /// menu is open.
    pub fn show(
        self,
        ui: &mut Ui,
        id: Id,
        r: Rect,
        mut add: impl FnMut(&str, &mut Ui),
    ) -> Option<usize> {
        let ctx = ui.ctx().clone();
        let font = FontId::proportional(14.);
        let mut bar = menu::BarState::load(&ctx, id);
        let mut open = None;
        let mut x = r.left();
        for (i, title) in self.titles.iter().enumerate() {
            let width = ui
                .painter()
                .layout_no_wrap(title.to_string(), font.clone(), WHITE)
                .size()
                .x;
            let cell = Rect::from_min_max(pos2(x, r.top()), pos2(x + width + 12., r.bottom()));
            x = cell.right();
            let response = ui.interact(cell, id.with(i), Sense::CLICK);
            if cfg!(test) {
                if let Some(key) = self.probe {
                    mark(ui, Some(&format!("{key}-{title}")), cell.center());
                }
            }
            // FL Studio's menus have short rows. Egui returns a menu's
            // contents only as it closes, so ask the bar which is open.
            bar.bar_menu(&response, |ui| {
                let s = ui.spacing_mut();
                s.interact_size.y = 22.;
                s.item_spacing.y = 0.;
                s.button_padding = vec2(8., 2.);
                add(title, ui)
            });
            let lit = matches!(&**bar, Some(m) if m.id == response.id);
            let p = ui.painter();
            if lit {
                open = Some(i);
                p.block(cell.shrink2(vec2(1., 3.)), 3, rgb(0x3a3d44));
            }
            p.text(
                pos2(cell.left() + 6., cell.center().y),
                Align2::LEFT_CENTER,
                title,
                font.clone(),
                if lit || response.hovered() {
                    WHITE
                } else {
                    rgb(0xc4cbd0)
                },
            );
        }
        bar.store(&ctx, id);
        open
    }
}

/// A half of the PAT/SONG switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    Pat,
    Song,
}

/// What a click on the PAT/SONG switch asked for.
#[derive(Clone, Debug)]
pub struct Switched {
    pub response: Response,
    /// A left click: switch between pattern and song mode, as the L key
    /// does.
    pub switch: bool,
    /// A right click on a half. FL Studio opens the Channel rack from PAT
    /// and the Playlist from SONG.
    pub open: Option<Half>,
}

/// FL Studio's PAT/SONG switch: PAT lit orange in pattern mode, SONG lit
/// green in song mode.
pub struct PatSong<'a> {
    pat: bool,
    probe: Option<&'a str>,
}

impl<'a> PatSong<'a> {
    pub fn new(pat: bool) -> Self {
        Self { pat, probe: None }
    }
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    pub fn show(self, ui: &mut Ui, id: Id, r: Rect) -> Switched {
        let response = ui.interact(r, id, Sense::CLICK);
        mark(ui, self.probe, r.center());
        let on = ui.is_enabled();
        let half = |q: Pos2| {
            if q.y < r.center().y {
                Half::Pat
            } else {
                Half::Song
            }
        };
        let open = response
            .interact_pointer_pos()
            .map(half)
            .filter(|_| on && response.secondary_clicked());
        let switch = on && response.clicked();
        let p = ui.painter();
        let top = Rect::from_min_max(r.min, pos2(r.right(), r.center().y));
        let bottom = Rect::from_min_max(pos2(r.left(), r.center().y), r.max);
        p.block(r, 4, rgb(0x141518));
        let (lit, a, b, ink) = if self.pat {
            (top, rgb(0xffdc8f), rgb(0xffb45e), rgb(0x4d2a00))
        } else {
            (bottom, rgb(0xc2ef7c), rgb(0x7cc52e), rgb(0x1f3a05))
        };
        shade(p, &rounded(lit.shrink(2.), 3.), a, b);
        for (half, label, pat) in [(top, "PAT", true), (bottom, "SONG", false)] {
            let color = if pat == self.pat {
                ink
            } else if response.hovered() {
                rgb(0xa7abb2)
            } else {
                rgb(0x6d7179)
            };
            p.text(
                half.center(),
                Align2::CENTER_CENTER,
                label,
                strong(11.),
                color,
            );
        }
        p.outline(r, 4, rgb(0x3a3c43));
        Switched {
            response,
            switch,
            open,
        }
    }
}

/// A toolbar option with an icon, lit orange while on, as in FL Studio. A
/// click on the response toggles it.
pub struct Toggle<'a> {
    glyph: &'a str,
    on: bool,
    probe: Option<&'a str>,
}

impl<'a> Toggle<'a> {
    pub fn new(glyph: &'a str, on: bool) -> Self {
        Self {
            glyph,
            on,
            probe: None,
        }
    }
    pub fn probe(mut self, key: &'a str) -> Self {
        self.probe = Some(key);
        self
    }
    pub fn show(self, ui: &mut Ui, id: Id, r: Rect) -> Response {
        let response = ui.interact(r, id, Sense::CLICK);
        mark(ui, self.probe, r.center());
        let p = ui.painter();
        let (a, b, edge, ink) = if self.on {
            (rgb(0xffe6a0), ORANGE, rgb(0x7a4a12), rgb(0x9a3a00))
        } else {
            (rgb(0x3b3d43), rgb(0x2a2b30), rgb(0x141518), rgb(0xd5d5db))
        };
        let lift = if response.hovered() { 0.15 } else { 0. };
        let outline = rounded(r, 3.);
        shade(p, &outline, blend(a, WHITE, lift), blend(b, WHITE, lift));
        p.add(Shape::closed_line(outline, Stroke::new(1_f32, edge)));
        p.label(
            r.center(),
            Align2::CENTER_CENTER,
            self.glyph,
            (r.height() * 0.6).round(),
            ink,
        );
        response
    }
}

/// Clicks and drags, never keyboard focus, or nothing for a disabled
/// control.
fn sense(enabled: bool) -> Sense {
    if enabled {
        Sense::CLICK | Sense::DRAG
    } else {
        Sense::hover()
    }
}

/// A color dimmed toward the panel, for a disabled control.
fn fade(color: Color32, enabled: bool) -> Color32 {
    if enabled {
        color
    } else {
        blend(color, PANEL, 0.6)
    }
}

/// A stroke 2 points wide along a circle from angle `a` to `b`, in radians
/// clockwise from twelve o'clock.
fn arc(c: Pos2, radius: f32, a: f32, b: f32, color: Color32) -> Shape {
    let n = ((b - a).abs() / 0.12).ceil().max(1.) as usize;
    let points = (0..=n)
        .map(|k| {
            let t = a + (b - a) * k as f32 / n as f32;
            c + radius * vec2(t.sin(), -t.cos())
        })
        .collect();
    Shape::line(points, Stroke::new(2_f32, color))
}

fn circle(c: Pos2, radius: f32) -> Vec<Pos2> {
    (0..40)
        .map(|k| {
            let t = k as f32 / 40. * TAU;
            c + radius * vec2(t.sin(), -t.cos())
        })
        .collect()
}

fn rounded(r: Rect, radius: f32) -> Vec<Pos2> {
    let mut path = vec![];
    rounded_rectangle(&mut path, r, CornerRadiusF32::same(radius));
    path
}

/// Fills a convex outline from a vertex inside it, coloring each vertex.
fn fan(
    p: &Painter,
    (mid, inner): (Pos2, Color32),
    outline: &[Pos2],
    color: impl Fn(Pos2) -> Color32,
) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(mid, inner);
    for q in outline {
        mesh.colored_vertex(*q, color(*q));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(mesh);
}

/// Fills a convex outline with a blend from `top` to `bottom`.
fn shade(p: &Painter, outline: &[Pos2], top: Color32, bottom: Color32) {
    let (y0, y1) = outline
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), q| (a.min(q.y), b.max(q.y)));
    let at = |y: f32| blend(top, bottom, ((y - y0) / (y1 - y0).max(1.)).clamp(0., 1.));
    let mid = outline.iter().fold(Vec2::ZERO, |s, q| s + q.to_vec2()) / outline.len().max(1) as f32;
    fan(p, (mid.to_pos2(), at(mid.y)), outline, |q| at(q.y));
}

#[cfg(test)]
const PROBES: &str = "controls::probes";

/// Each probed control's center, as last drawn.
#[cfg(test)]
#[derive(Clone, Default)]
struct Probes(std::collections::HashMap<String, Pos2>);

/// Records where tests find a control. Outside tests it does nothing.
fn mark(_ui: &Ui, _key: Option<&str>, _at: Pos2) {
    #[cfg(test)]
    if let Some(key) = _key {
        _ui.ctx().data_mut(|d| {
            d.get_temp_mut_or_default::<Probes>(Id::new(PROBES))
                .0
                .insert(key.into(), _at);
        });
    }
}

/// Where the control probed as `key` was last drawn.
#[cfg(test)]
pub fn probe(ctx: &Context, key: &str) -> Option<Pos2> {
    ctx.data(|d| d.get_temp::<Probes>(Id::new(PROBES)))
        .and_then(|p| p.0.get(key).copied())
}

/// Clears recorded control probes so a test can verify a control stopped drawing.
#[cfg(test)]
pub fn clear_probes(ctx: &Context) {
    ctx.data_mut(|d| {
        d.remove::<Probes>(Id::new(PROBES));
    });
}

#[cfg(test)]
mod tests;
