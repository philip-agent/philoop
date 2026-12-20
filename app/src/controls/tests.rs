//! Synthetic pointer, wheel and key input to a bare egui context, as the
//! desktop sends it, with each control drawn alone. Looks are checked on
//! the rasterized frame, as the windows tests film theirs.
use super::*;
use egui_phosphor::regular as ph;
use std::path::Path;

const fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect {
        min: pos2(x, y),
        max: pos2(x + w, y + h),
    }
}
const SCREEN: Rect = area(0., 0., 1536., 960.);
const KNOB: Rect = area(100., 100., 20., 20.);
const LIGHT: Rect = area(200., 104., 12., 12.);
const FADER: Rect = area(300., 100., 20., 160.);
const STEPS: Rect = area(100., 300., 320., 24.);
const TEMPO: Rect = area(600., 100., 72., 24.);
const INSERT: Rect = area(700., 100., 40., 22.);
const METER: Rect = area(800., 100., 12., 180.);
const BAR: Rect = area(20., 20., 500., 24.);
const PATSONG: Rect = area(900., 20., 36., 40.);
const TOGGLE: Rect = area(950., 24., 28., 28.);
const TITLES: [&str; 8] = [
    "FILE", "EDIT", "ADD", "PATTERNS", "VIEW", "OPTIONS", "TOOLS", "HELP",
];

/// Controls on screen, redrawn each frame from `state` by `draw`.
struct Rig<S> {
    ctx: Context,
    time: f64,
    modifiers: Modifiers,
    state: S,
    draw: fn(&mut S, &mut Ui),
}

impl<S> Rig<S> {
    fn new(state: S, draw: fn(&mut S, &mut Ui)) -> Self {
        let ctx = Context::default();
        install(&ctx);
        let mut rig = Self {
            ctx,
            time: 0.,
            modifiers: Modifiers::NONE,
            state,
            draw,
        };
        rig.idle();
        rig.idle();
        rig
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.time += 1. / 60.;
        let raw = RawInput {
            screen_rect: Some(SCREEN),
            time: Some(self.time),
            events,
            modifiers: self.modifiers,
            ..Default::default()
        };
        let Self {
            ctx, state, draw, ..
        } = self;
        ctx.run(raw, |ctx| {
            CentralPanel::default()
                .frame(Frame::NONE.fill(PANEL))
                .show(ctx, |ui| draw(state, ui));
            finish_frame(ctx);
        })
    }
    fn idle(&mut self) {
        self.frame(vec![]);
    }
    fn key(&mut self, key: Key) {
        let modifiers = self.modifiers;
        self.frame(
            [true, false]
                .map(|pressed| Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .to_vec(),
        );
    }
    fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool) {
        let modifiers = self.modifiers;
        self.frame(vec![
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers,
            },
        ]);
    }
    /// A click, then a pause so egui never joins it to the next one.
    fn click_with(&mut self, at: Pos2, button: PointerButton) {
        self.button(at, button, true);
        self.button(at, button, false);
        self.time += 1.;
    }
    fn click(&mut self, at: Pos2) {
        self.click_with(at, PointerButton::Primary);
    }
    fn double_click(&mut self, at: Pos2) {
        for pressed in [true, false, true, false] {
            self.button(at, PointerButton::Primary, pressed);
        }
        self.time += 1.;
    }
    /// Presses at `from` and moves to `to` over four frames, still held.
    fn hold_with(&mut self, from: Pos2, to: Pos2, button: PointerButton) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, button, true);
        for k in 1..=4 {
            self.frame(vec![Event::PointerMoved(from.lerp(to, k as f32 / 4.))]);
        }
    }
    fn hold(&mut self, from: Pos2, to: Pos2) {
        self.hold_with(from, to, PointerButton::Primary);
    }
    fn release_with(&mut self, at: Pos2, button: PointerButton) {
        self.button(at, button, false);
        self.time += 1.;
    }
    fn release(&mut self, at: Pos2) {
        self.release_with(at, PointerButton::Primary);
    }
    fn drag_with(&mut self, from: Pos2, to: Pos2, button: PointerButton) {
        self.hold_with(from, to, button);
        self.release_with(to, button);
    }
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.drag_with(from, to, PointerButton::Primary);
    }
    fn hover(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
    }
    /// Turns the wheel by whole notches, as a mouse does.
    fn wheel(&mut self, at: Pos2, notches: f32) {
        let modifiers = self.modifiers;
        self.frame(vec![
            Event::PointerMoved(at),
            Event::MouseWheel {
                unit: MouseWheelUnit::Line,
                delta: vec2(0., notches),
                modifiers,
            },
        ]);
    }
    fn type_text(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
    }
    /// The next frame as RGB.
    fn shot(&mut self) -> Vec<u8> {
        let output = self.frame(vec![]);
        raster(&self.ctx, output)
    }
    fn pixel(&mut self, at: Pos2) -> [u8; 3] {
        px(&self.shot(), at)
    }
}

fn px(shot: &[u8], at: Pos2) -> [u8; 3] {
    let i = (at.y as usize * SCREEN.width() as usize + at.x as usize) * 3;
    [shot[i], shot[i + 1], shot[i + 2]]
}

fn green([r, g, b]: [u8; 3]) -> bool {
    g > 120 && g as i32 > r as i32 + 30 && g as i32 > b as i32 + 50
}

fn light([r, g, b]: [u8; 3]) -> u32 {
    (r as u32 + g as u32 + b as u32) / 3
}

#[track_caller]
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

/// A value as a caller keeps it: the model changes only on a commit, and
/// a preview follows the gesture until it commits or cancels.
#[derive(Default)]
struct Dial {
    value: f64,
    preview: Option<f64>,
    commits: Vec<f64>,
    cancels: usize,
    menus: usize,
    hint: Option<String>,
    /// The value the control showed last.
    shown: f64,
    /// The fader's selected look.
    selected: bool,
    /// A dialog has disabled the controls.
    paused: bool,
}

impl Dial {
    fn new(value: f64) -> Self {
        Self {
            value,
            shown: value,
            ..Default::default()
        }
    }
    fn take(&mut self, live: Live) {
        if live.changed {
            self.preview = Some(live.value);
        }
        if live.commit {
            self.commits.push(live.value);
            self.value = live.value;
            self.preview = None;
        }
        if live.cancel {
            self.cancels += 1;
            self.preview = None;
        }
        self.menus += live.menu as usize;
        self.hint = live.hint;
        self.shown = live.value;
    }
}

fn volume(d: &mut Dial, ui: &mut Ui) {
    if d.paused {
        ui.disable();
    }
    let live = Knob::level("Volume", d.value, 0.0..=1.0, 0.78)
        .probe("volume")
        .show(ui, Id::new("volume"), KNOB);
    d.take(live);
}

fn panning(d: &mut Dial, ui: &mut Ui) {
    let live = Knob::pan("Pan", d.value)
        .probe("pan")
        .show(ui, Id::new("pan"), KNOB);
    d.take(live);
}

#[test]
fn a_knob_turns_with_a_vertical_drag_and_makes_one_edit_on_release() {
    let mut rig = Rig::new(Dial::new(0.5), volume);
    let c = probe(&rig.ctx, "volume").unwrap();
    assert_eq!(c, KNOB.center());
    rig.hold(c, c - vec2(0., 40.));
    // 40 points up turn a fifth of the range, previewed and shown live.
    near(rig.state.preview.unwrap(), 0.7);
    near(rig.state.shown, 0.7);
    assert_eq!(rig.state.hint.as_deref(), Some("Volume 70%"));
    assert!(rig.state.commits.is_empty());
    near(rig.state.value, 0.5);
    rig.release(c - vec2(0., 40.));
    assert_eq!(rig.state.commits.len(), 1);
    near(rig.state.value, 0.7);
    assert_eq!(rig.state.preview, None);
    // Down turns it back, and it stops at the bottom.
    rig.drag(c, c + vec2(0., 300.));
    near(rig.state.value, 0.);
    // A sideways drag or a plain click is no edit.
    rig.drag(c, c + vec2(80., 0.));
    rig.click(c);
    assert_eq!(rig.state.commits.len(), 2);
    // Ctrl makes a drag ten times finer.
    rig.modifiers = Modifiers::CTRL;
    rig.drag(c, c - vec2(0., 40.));
    near(rig.state.value, 0.02);
    assert_eq!(rig.state.commits.len(), 3);
}

#[test]
fn the_wheel_steps_a_knob_an_edit_a_notch_and_ctrl_steps_finer() {
    let mut rig = Rig::new(Dial::new(0.5), volume);
    let c = KNOB.center();
    rig.wheel(c, 1.);
    near(rig.state.value, 0.52);
    rig.wheel(c, -3.);
    near(rig.state.value, 0.46);
    assert_eq!(rig.state.commits.len(), 2);
    rig.modifiers = Modifiers::CTRL;
    rig.wheel(c, 1.);
    near(rig.state.value, 0.462);
    // Away from the knob the wheel leaves it alone.
    rig.modifiers = Modifiers::NONE;
    rig.wheel(c + vec2(60., 0.), 1.);
    assert_eq!(rig.state.commits.len(), 3);
    // It stops at the top.
    rig.state.value = 0.99;
    rig.wheel(c, 2.);
    near(rig.state.value, 1.);
}

#[test]
fn alt_click_a_middle_click_or_a_double_click_resets_a_knob() {
    let mut rig = Rig::new(Dial::new(0.2), volume);
    let c = KNOB.center();
    rig.modifiers = Modifiers::ALT;
    rig.click(c);
    near(rig.state.value, 0.78);
    rig.modifiers = Modifiers::NONE;
    rig.state.value = 0.1;
    rig.click_with(c, PointerButton::Middle);
    near(rig.state.value, 0.78);
    rig.state.value = 0.3;
    rig.double_click(c);
    near(rig.state.value, 0.78);
    assert_eq!(rig.state.commits.len(), 3);
    // At its default a reset is no edit.
    rig.double_click(c);
    assert_eq!(rig.state.commits.len(), 3);
}

#[test]
fn esc_cancels_a_knob_drag_and_restores_its_start() {
    let mut rig = Rig::new(Dial::new(0.5), volume);
    let c = KNOB.center();
    rig.hold(c, c - vec2(0., 40.));
    near(rig.state.preview.unwrap(), 0.7);
    rig.key(Key::Escape);
    assert_eq!(rig.state.cancels, 1);
    assert_eq!(rig.state.preview, None);
    near(rig.state.shown, 0.5);
    // The rest of the drag does nothing and its release is no edit.
    rig.hover(c - vec2(0., 80.));
    near(rig.state.shown, 0.5);
    rig.release(c - vec2(0., 80.));
    assert!(rig.state.commits.is_empty());
    near(rig.state.value, 0.5);
    // The next drag starts afresh.
    rig.drag(c, c - vec2(0., 20.));
    near(rig.state.value, 0.6);
    // A dialog that disables the knob mid-drag cancels it too.
    rig.hold(c, c - vec2(0., 20.));
    near(rig.state.preview.unwrap(), 0.7);
    rig.state.paused = true;
    rig.idle();
    assert_eq!(rig.state.cancels, 2);
    near(rig.state.shown, 0.6);
    rig.release(c - vec2(0., 20.));
    rig.state.paused = false;
    rig.idle();
    assert_eq!(rig.state.commits.len(), 1);
    near(rig.state.value, 0.6);
}

#[test]
fn knob_drag_hides_cursor_and_reaches_max_past_screen_edges() {
    fn top_knob(d: &mut Dial, ui: &mut Ui) {
        if d.paused {
            return;
        }
        // Placed at the very top edge of the viewport where cursor Y cannot go negative.
        let top = area(100., 2., 20., 20.);
        let live = Knob::level("Swing", d.value, 0.0..=1.0, 0.0)
            .probe("swing")
            .show(ui, Id::new("swing"), top);
        d.take(live);
    }
    let cmds = |out: &FullOutput| out.viewport_output[&ViewportId::ROOT].commands.clone();
    let mut rig = Rig::new(Dial::new(0.0), top_knob);
    let c = probe(&rig.ctx, "swing").unwrap();

    // Pressing the knob hides the cursor.
    let out = rig.frame(vec![
        Event::PointerMoved(c),
        Event::PointerButton {
            pos: c,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    assert_eq!(out.platform_output.cursor_icon, CursorIcon::None);
    assert!(cmds(&out)
        .iter()
        .any(|c| matches!(c, ViewportCommand::CursorVisible(false))));

    // Cursor pins at y = 0 (top edge of screen), yet continued upward raw mouse
    // motion drives the knob all the way to its maximum (1.0).
    let edge = pos2(c.x, 0.);
    for _ in 0..4 {
        let out = rig.frame(vec![
            Event::PointerMoved(edge),
            Event::MouseMoved(vec2(0., -60.)),
        ]);
        assert_eq!(out.platform_output.cursor_icon, CursorIcon::None);
    }
    near(rig.state.shown, 1.0);
    near(rig.state.preview.unwrap(), 1.0);

    // Releasing commits 1.0 and restores cursor visibility.
    let out = rig.frame(vec![Event::PointerButton {
        pos: edge,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    near(rig.state.value, 1.0);
    assert!(cmds(&out)
        .iter()
        .any(|c| matches!(c, ViewportCommand::CursorVisible(true))));

    // Pressing Esc mid-drag restores cursor visibility right away.
    rig.frame(vec![
        Event::PointerMoved(c),
        Event::PointerButton {
            pos: c,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    let out = rig.frame(vec![Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(cmds(&out)
        .iter()
        .any(|c| matches!(c, ViewportCommand::CursorVisible(true))));
    rig.release(c);

    // If the knob disappears mid-drag (e.g. window closed), finish_frame restores the cursor.
    rig.frame(vec![
        Event::PointerMoved(c),
        Event::PointerButton {
            pos: c,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    rig.state.paused = true;
    let out = rig.frame(vec![]);
    assert!(cmds(&out)
        .iter()
        .any(|c| matches!(c, ViewportCommand::CursorVisible(true))));
    rig.state.paused = false;
    rig.release(c);
}

#[test]
fn screen_drag_warps_to_safe_center_without_losing_pixels_or_breaking_clicks() {
    let safe = [[32, 32], [968, 568]];
    let mut drag = ScreenDrag::new([200, 40]);

    // A stationary click (or 1px jitter) never warps, preserving click/double-click.
    assert_eq!(drag.step([200, 40], safe, 0), (0, None));
    assert_eq!(drag.step([200, 39], safe, 0), (1, None));
    assert!(!drag.warped);

    // Dragging >= 2px warps to the safe center so fast drags never leave the window.
    let (up, warp) = drag.step([200, 38], safe, 0);
    assert_eq!(up, 1);
    assert_eq!(warp, Some([500, 300]));
    assert!(drag.warped);
    drag.note_warped([500, 300]);

    // Subsequent moves accumulate exact deltas without warping while inside safe bounds.
    assert_eq!(drag.step([500, 260], safe, 0), (40, None));
    assert_eq!(drag.step([500, 31], safe, 0), (229, Some([500, 300])));
    drag.note_warped([500, 300]);

    // Edge-pin rescue when cursor starts pinned at y = 0 and user pushes up.
    let mut pinned = ScreenDrag::new([200, 0]);
    let (up, warp) = pinned.step([200, 0], safe, -12);
    assert_eq!(up, 12);
    assert_eq!(warp, Some([500, 300]));
}

#[test]
fn a_pan_arc_grows_from_the_center_toward_its_side() {
    let [a, b] = Knob::pan("Pan", -0.3).arc();
    assert_eq!(a, 0.);
    assert!((b + 0.3 * SWEEP).abs() < 1e-6, "{b}");
    let [a, b] = Knob::pan("Pan", 0.3).arc();
    assert_eq!(a, 0.);
    assert!((b - 0.3 * SWEEP).abs() < 1e-6, "{b}");
    // A level fills from its bottom.
    let [a, b] = Knob::level("Volume", 0.5, 0.0..=1.0, 0.78).arc();
    assert_eq!([a, b], [-SWEEP, 0.]);
    // Drawn, a pan to the left lights the knob's left side only.
    let mut rig = Rig::new(Dial::new(-0.6), panning);
    let c = KNOB.center();
    let lit = |shot: &[u8], left: bool| {
        let mut n = 0;
        for y in KNOB.top() as i32..KNOB.bottom() as i32 {
            for x in KNOB.left() as i32..KNOB.right() as i32 {
                let off = x as f32 - c.x;
                if (left && off < -2.) || (!left && off > 2.) {
                    let [r, g, b] = px(shot, pos2(x as f32, y as f32));
                    n += (r.abs_diff(ARC.r()) < 50
                        && g.abs_diff(ARC.g()) < 50
                        && b.abs_diff(ARC.b()) < 60) as usize;
                }
            }
        }
        n
    };
    let shot = rig.shot();
    assert!(lit(&shot, true) > 5);
    assert_eq!(lit(&shot, false), 0);
    rig.state.value = 0.6;
    let shot = rig.shot();
    assert_eq!(lit(&shot, true), 0);
    assert!(lit(&shot, false) > 5);
    // Centered, there is no arc.
    rig.state.value = 0.;
    let shot = rig.shot();
    assert_eq!(lit(&shot, true) + lit(&shot, false), 0);
    // The hint bar names the side.
    for (v, hint) in [
        (-0.3, "Pan 30% left"),
        (0., "Pan centered"),
        (1., "Pan 100% right"),
    ] {
        rig.state.value = v;
        rig.hover(c);
        assert_eq!(rig.state.hint.as_deref(), Some(hint));
    }
    rig.hover(c + vec2(100., 0.));
    assert_eq!(rig.state.hint, None);
}

#[derive(Default)]
struct Mute {
    on: bool,
    enabled: bool,
    toggles: usize,
    solos: usize,
}

fn mute(m: &mut Mute, ui: &mut Ui) {
    let lit = Light::new(m.on)
        .enabled(m.enabled)
        .probe("mute")
        .show(ui, Id::new("mute"), LIGHT);
    if lit.toggle {
        m.on = !m.on;
        m.toggles += 1;
    }
    m.solos += lit.solo as usize;
}

#[test]
fn a_light_toggles_on_a_click_and_asks_to_solo_on_a_right_click_or_ctrl_click() {
    let mut rig = Rig::new(
        Mute {
            on: true,
            enabled: true,
            ..Default::default()
        },
        mute,
    );
    let c = probe(&rig.ctx, "mute").unwrap();
    assert_eq!(c, LIGHT.center());
    // Lit green while on, dark when off.
    assert!(green(rig.pixel(c)));
    rig.click(c);
    assert!(!rig.state.on);
    assert!(!green(rig.pixel(c)));
    rig.click(c);
    assert!(rig.state.on);
    rig.click_with(c, PointerButton::Secondary);
    rig.modifiers = Modifiers::CTRL;
    rig.click(c);
    assert_eq!((rig.state.toggles, rig.state.solos), (2, 2));
    assert!(rig.state.on);
    // A disabled light is dimmer and takes no clicks.
    rig.modifiers = Modifiers::NONE;
    let bright = rig.pixel(c);
    rig.state.enabled = false;
    let dim = rig.pixel(c);
    assert!(light(dim) + 30 < light(bright), "{dim:?} {bright:?}");
    rig.click(c);
    rig.click_with(c, PointerButton::Secondary);
    assert_eq!((rig.state.toggles, rig.state.solos), (2, 2));
}

fn fader(d: &mut Dial, ui: &mut Ui) {
    let live = Fader::volume(d.value)
        .selected(d.selected)
        .probe("fader")
        .show(ui, Id::new("fader"), FADER);
    d.take(live);
}

#[test]
fn a_fader_cap_follows_the_pointer_and_resets_to_0_db() {
    let mut rig = Rig::new(Dial::new(1.), fader);
    let cap = Fader::cap(FADER, 1.);
    assert_eq!(probe(&rig.ctx, "fader"), Some(cap.center()));
    let span = (FADER.height() - cap.height()) as f64;
    let at = cap.center();
    rig.hold(at, at - vec2(0., 20.));
    let up = fader_gain(UNITY + 20. / span);
    near(rig.state.preview.unwrap(), up);
    let hint = rig.state.hint.clone().unwrap();
    assert_eq!(hint, format!("Volume {}", db(up as f32)));
    rig.release(at - vec2(0., 20.));
    assert_eq!(rig.state.commits.len(), 1);
    near(rig.state.value, up);
    // The cap moved with the pointer.
    let moved = Fader::cap(FADER, rig.state.value).center().y;
    assert!((moved - (at.y - 20.)).abs() < 1e-3, "{moved}");
    // Ctrl is ten times finer.
    rig.modifiers = Modifiers::CTRL;
    let at = Fader::cap(FADER, rig.state.value).center();
    rig.drag(at, at + vec2(0., 20.));
    near(rig.state.value, fader_gain(UNITY + 18. / span));
    // The wheel steps it, and it stops at the top.
    rig.modifiers = Modifiers::NONE;
    rig.wheel(at, 1.);
    near(rig.state.value, fader_gain(UNITY + 22. / span));
    rig.wheel(at, 100.);
    near(rig.state.value, fader_gain(1.));
    // Esc puts the start back.
    rig.hold(at, at + vec2(0., 50.));
    rig.key(Key::Escape);
    rig.release(at + vec2(0., 50.));
    near(rig.state.value, fader_gain(1.));
    assert_eq!(rig.state.cancels, 1);
    // A double click, Alt+click or a middle click puts it back at 0 dB.
    rig.double_click(FADER.center());
    near(rig.state.value, 1.);
    for (modifiers, button) in [
        (Modifiers::ALT, PointerButton::Primary),
        (Modifiers::NONE, PointerButton::Middle),
    ] {
        rig.state.value = 0.25;
        rig.modifiers = modifiers;
        rig.click_with(FADER.center(), button);
        near(rig.state.value, 1.);
    }
    assert_eq!(rig.state.commits.len(), 7);
}

#[test]
fn the_fader_taper_rises_steadily_and_inverts() {
    assert_eq!(fader_gain(0.), 0.);
    near(fader_gain(UNITY), 1.);
    near(fader_position(1.), UNITY);
    // The top is FL Studio's +5.6 dB.
    let top = 20. * fader_gain(1.).log10();
    assert!((top - 5.59).abs() < 0.02, "{top}");
    // Half way down is about -9.2 dB under FL Studio's (11^v - 1)/10 taper.
    let half = 20. * fader_gain(0.5).log10();
    assert!((half + 9.17).abs() < 0.02, "{half}");
    let mut last = -1.;
    for k in 0..=1000 {
        let p = k as f64 / 1000.;
        let g = fader_gain(p);
        assert!(g > last, "{p}");
        near(fader_position(g), p);
        last = g;
    }
    // Out of range, the ends.
    assert_eq!(fader_gain(-0.5), 0.);
    near(fader_gain(2.), fader_gain(1.));
}

#[test]
fn a_selected_fader_shows_a_green_cap_and_every_fader_marks_0_db() {
    let mut rig = Rig::new(Dial::new(1.), fader);
    let cap = Fader::cap(FADER, 1.);
    let top = pos2(cap.center().x, cap.top() + 4.);
    assert!(!green(rig.pixel(top)));
    assert!(light(rig.pixel(top)) > 120);
    rig.state.selected = true;
    assert!(green(rig.pixel(top)), "{:?}", rig.pixel(top));
    // With the cap low, the 0 dB mark shows beside the groove.
    rig.state.value = 0.01;
    let mark = pos2(FADER.center().x + 6., cap.center().y.round());
    let panel = light([PANEL.r(), PANEL.g(), PANEL.b()]);
    assert!(light(rig.pixel(mark)) > panel + 30);
    let off = pos2(mark.x, mark.y - 12.);
    assert!(light(rig.pixel(off)) < panel + 5);
}

#[derive(Default)]
struct Row {
    on: Vec<bool>,
    edits: Vec<StepEdit>,
}

fn row(r: &mut Row, ui: &mut Ui) {
    let on = r.on.clone();
    if let Some(edit) = Steps::new(on.len())
        .probe("step")
        .show(ui, Id::new("steps"), STEPS, |i| on[i])
    {
        for &i in &edit.steps {
            r.on[i] = edit.on;
        }
        r.edits.push(edit);
    }
}

fn step(i: usize) -> Pos2 {
    Steps::cell(STEPS, 16, i).center()
}

#[test]
fn a_click_lights_a_step_and_a_right_click_puts_it_out() {
    let mut rig = Rig::new(
        Row {
            on: vec![false; 16],
            ..Default::default()
        },
        row,
    );
    assert_eq!(probe(&rig.ctx, "step-3"), Some(step(3)));
    let dark = rig.pixel(step(3));
    rig.click(step(3));
    assert_eq!(
        rig.state.edits,
        [StepEdit {
            steps: vec![3],
            on: true
        }]
    );
    // Lit pale.
    let lit = rig.pixel(step(3));
    assert!(light(lit) > light(dark) + 60, "{lit:?} {dark:?}");
    // A left click on a lit step or a right click on a dark one changes
    // nothing.
    rig.click(step(3));
    rig.click_with(step(5), PointerButton::Secondary);
    assert_eq!(rig.state.edits.len(), 1);
    rig.click_with(step(3), PointerButton::Secondary);
    assert_eq!(
        rig.state.edits[1],
        StepEdit {
            steps: vec![3],
            on: false
        }
    );
    assert_eq!(rig.state.on, vec![false; 16]);
    // Steps come in blocks of four, grey then red-grey.
    let [r0, _, b0] = rig.pixel(step(1));
    let [r1, _, b1] = rig.pixel(step(5));
    assert!(r0 <= b0 + 4 && r1 > b1 + 8, "{r0} {b0} {r1} {b1}");
}

#[test]
fn a_drag_across_six_steps_paints_them_as_one_edit() {
    let mut rig = Rig::new(
        Row {
            on: vec![false; 16],
            ..Default::default()
        },
        row,
    );
    let dark = light(rig.pixel(step(4)));
    // Held, the painted steps show lit, the step the pointer skipped too.
    rig.hold(step(2), step(7));
    assert!(rig.state.edits.is_empty());
    let shot = rig.shot();
    for i in 2..=7 {
        assert!(light(px(&shot, step(i))) > dark + 60, "{i}");
    }
    assert!(light(px(&shot, step(8))) < dark + 10);
    rig.release(step(7));
    assert_eq!(
        rig.state.edits,
        [StepEdit {
            steps: (2..=7).collect(),
            on: true
        }]
    );
    // A right drag puts out the lit steps it crosses, in one edit, and
    // moving back over them changes nothing.
    rig.state.on[9] = true;
    rig.hold_with(step(9), step(4), PointerButton::Secondary);
    rig.frame(vec![Event::PointerMoved(step(6))]);
    rig.release_with(step(6), PointerButton::Secondary);
    assert_eq!(
        rig.state.edits[1],
        StepEdit {
            steps: vec![4, 5, 6, 7, 9],
            on: false
        }
    );
    // Esc drops a paint.
    rig.hold(step(10), step(13));
    rig.key(Key::Escape);
    rig.release(step(13));
    assert_eq!(rig.state.edits.len(), 2);
    assert!(!rig.state.on[10..=13].contains(&true));
}

fn tempo(d: &mut Dial, ui: &mut Ui) {
    let live = Number::new("Tempo", d.value, 10.0..=522.0)
        .fine(0.001)
        .format(|v| format!("{v:.3}"))
        .lcd()
        .probe("tempo")
        .show(ui, Id::new("tempo"), TEMPO);
    d.take(live);
}

#[test]
fn a_number_display_steps_with_a_drag_and_ctrl_steps_finer() {
    let mut rig = Rig::new(Dial::new(140.), tempo);
    let c = probe(&rig.ctx, "tempo").unwrap();
    rig.hold(c, c - vec2(0., 20.));
    // Four points a step, previewed live.
    near(rig.state.preview.unwrap(), 145.);
    assert_eq!(rig.state.hint.as_deref(), Some("Tempo 145.000"));
    rig.release(c - vec2(0., 20.));
    near(rig.state.value, 145.);
    rig.modifiers = Modifiers::CTRL;
    rig.drag(c, c - vec2(0., 20.));
    near(rig.state.value, 145.005);
    // Whole steps keep the fraction.
    rig.modifiers = Modifiers::NONE;
    rig.drag(c, c + vec2(0., 40.));
    near(rig.state.value, 135.005);
    assert_eq!(rig.state.commits.len(), 3);
    // Esc puts the start back.
    rig.hold(c, c - vec2(0., 40.));
    rig.key(Key::Escape);
    rig.release(c - vec2(0., 40.));
    near(rig.state.value, 135.005);
    assert_eq!((rig.state.commits.len(), rig.state.cancels), (3, 1));
}

#[test]
fn the_wheel_and_the_arrows_step_a_number_display() {
    let mut rig = Rig::new(Dial::new(140.), tempo);
    let c = TEMPO.center();
    rig.wheel(c, 1.);
    near(rig.state.value, 141.);
    rig.modifiers = Modifiers::CTRL;
    rig.wheel(c, -2.);
    near(rig.state.value, 140.998);
    rig.modifiers = Modifiers::NONE;
    // The small arrows at the right step once a click.
    let [up, down] = Number::arrows(TEMPO).unwrap();
    rig.click(up.center());
    near(rig.state.value, 141.998);
    rig.click(down.center());
    rig.click(down.center());
    near(rig.state.value, 139.998);
    // It stops at its range.
    rig.state.value = 521.5;
    rig.wheel(c, 3.);
    near(rig.state.value, 522.);
    assert_eq!(rig.state.commits.len(), 6);
}

#[test]
fn double_click_a_number_display_to_type_a_value() {
    let mut rig = Rig::new(Dial::new(140.), tempo);
    let c = TEMPO.center();
    rig.double_click(c);
    assert!(rig.ctx.wants_keyboard_input());
    // The shown text is selected, so typing replaces it.
    rig.type_text("150.5");
    assert!(rig.state.commits.is_empty());
    rig.key(Key::Enter);
    assert!(!rig.ctx.wants_keyboard_input());
    assert_eq!(rig.state.commits, [150.5]);
    // Esc keeps the value.
    rig.double_click(c);
    rig.type_text("99");
    rig.key(Key::Escape);
    assert_eq!(rig.state.cancels, 1);
    near(rig.state.value, 150.5);
    // A value out of range comes in at its end, and text that is no
    // number changes nothing.
    for (text, value) in [("1000", 522.), ("fast", 522.), ("98.2504", 98.25)] {
        rig.double_click(c);
        rig.type_text(text);
        rig.key(Key::Enter);
        near(rig.state.value, value);
    }
    assert_eq!(rig.state.commits.len(), 3);
    // Unchanged text is no edit.
    rig.double_click(c);
    rig.key(Key::Enter);
    assert_eq!(rig.state.commits.len(), 3);
    // Clicking elsewhere keeps what was typed.
    rig.double_click(c);
    rig.type_text("120");
    rig.click(c + vec2(0., 200.));
    near(rig.state.value, 120.);
    assert!(!rig.ctx.wants_keyboard_input());
}

fn insert(d: &mut Dial, ui: &mut Ui) {
    let live = Number::new("Mixer track", d.value, 0.0..=125.0)
        .format(|v| {
            if v == 0. {
                "---".into()
            } else {
                format!("{v:.0}")
            }
        })
        .probe("insert")
        .show(ui, Id::new("insert"), INSERT);
    d.take(live);
}

#[test]
fn the_mixer_track_selector_shows_master_as_dashes_and_asks_for_a_menu() {
    let mut rig = Rig::new(Dial::new(0.), insert);
    let c = probe(&rig.ctx, "insert").unwrap();
    rig.hover(c);
    assert_eq!(rig.state.hint.as_deref(), Some("Mixer track ---"));
    rig.click_with(c, PointerButton::Secondary);
    assert_eq!(rig.state.menus, 1);
    assert!(rig.state.commits.is_empty());
    rig.drag(c, c - vec2(0., 8.));
    assert_eq!(rig.state.commits, [2.]);
    assert_eq!(rig.state.hint.as_deref(), Some("Mixer track 2"));
    // It never goes below Master.
    rig.drag(c, c + vec2(0., 40.));
    assert_eq!(rig.state.commits, [2., 0.]);
}

#[derive(Default)]
struct Levels {
    levels: [f32; 2],
    reading: Option<[f32; 2]>,
    hint: Option<String>,
}

fn levels(l: &mut Levels, ui: &mut Ui) {
    let reading = Meter::new(l.levels)
        .probe("meter")
        .show(ui, Id::new("meter"), METER);
    l.reading = Some(reading.peaks);
    l.hint = reading.hint;
}

#[test]
fn a_meter_maps_linear_gain_to_db() {
    assert_eq!(meter_db(0.), FLOOR);
    assert_eq!(meter_db(-1.), FLOOR);
    assert!((meter_db(0.5) + 6.0206).abs() < 1e-3);
    assert_eq!(meter_db(100.), TOP);
    assert_eq!(meter_fraction(0.), 0.);
    assert_eq!(meter_fraction(4.), 1.);
    // 0 dB sits 60 dB up a 66 dB meter.
    assert!((meter_fraction(1.) - 60. / 66.).abs() < 1e-6);
    let mut last = -1.;
    for k in 1..=200 {
        let f = meter_fraction(k as f32 / 100.);
        assert!(f > last);
        last = f;
    }
    // Drawn, a level past 0 dB fills red at the top and a quiet one green
    // near the bottom.
    let mut rig = Rig::new(
        Levels {
            levels: [1.8, 0.01],
            ..Default::default()
        },
        levels,
    );
    let shot = rig.shot();
    let bar = |k: f32, fraction: f32| {
        pos2(
            METER.left() + 1. + (METER.width() - 2.) * (0.25 + 0.5 * k),
            METER.bottom() - 1. - (METER.height() - 2.) * fraction,
        )
    };
    let [r, g, b] = px(&shot, bar(0., 0.97));
    assert!(r > 200 && g < 120 && b < 120, "{r} {g} {b}");
    assert!(green(px(&shot, bar(1., 0.1))));
    // Above the level the bar is empty.
    assert!(light(px(&shot, bar(1., 0.5))) < 40);
    // The hint reads the level at the pointer.
    rig.hover(bar(0., 0.5));
    assert_eq!(rig.state.hint.as_deref(), Some("-27.0 dB"));
}

#[test]
fn a_meters_peak_holds_a_second_then_falls_back() {
    let mut peak = Peak::default();
    assert_eq!(peak.at(0.), FLOOR);
    for (level, now, tick) in [
        (-6., 0., -6.),
        (-30., 0.5, -6.),
        (-30., 1., -6.),
        (-30., 1.5, -16.),
        (-30., 2., -26.),
        // Once it falls below the level, the level is the new peak.
        (-30., 2.5, -30.),
        (-40., 3., -30.),
        // A louder level takes over at once and holds afresh.
        (-3., 3.4, -3.),
        (-40., 4.39, -3.),
        (-40., 4.6, -7.),
    ] {
        let got = peak.update(level, now);
        assert!((got - tick).abs() < 1e-3, "{now}: {got} is not {tick}");
    }
    // It never falls below the floor.
    assert_eq!(peak.at(100.), FLOOR);
    // The meter keeps each side's peak between frames.
    let mut rig = Rig::new(
        Levels {
            levels: [1., 0.5],
            ..Default::default()
        },
        levels,
    );
    rig.state.levels = [0.01, 0.];
    for _ in 0..30 {
        rig.idle();
    }
    let [l, r] = rig.state.reading.unwrap();
    assert_eq!(l, 0.);
    assert!((r + 6.0206).abs() < 1e-3);
    rig.time += 1.;
    rig.idle();
    let [l, r] = rig.state.reading.unwrap();
    assert!(l < -9. && l > -12., "{l}");
    assert!(r < -15. && r > -18., "{r}");
}

#[derive(Default)]
struct Menus {
    open: Option<usize>,
    filled: Vec<String>,
    chosen: Vec<String>,
    item: Option<Pos2>,
}

fn menus(m: &mut Menus, ui: &mut Ui) {
    let mut chosen = None;
    let mut item = None;
    let mut filled = vec![];
    m.open = MenuBar::new(&TITLES)
        .probe("menu")
        .show(ui, Id::new("menu"), BAR, |title, ui| {
            filled.push(title.to_string());
            let response = ui.button(format!("{title} item"));
            item = Some(response.rect.center());
            if response.clicked() {
                chosen = Some(title.to_string());
                ui.close_menu();
            }
        });
    m.filled = filled;
    m.chosen.extend(chosen);
    if item.is_some() {
        m.item = item;
    }
}

#[test]
fn a_menu_title_opens_its_menu_and_the_pointer_moves_between_open_menus() {
    let mut rig = Rig::new(Menus::default(), menus);
    assert_eq!(rig.state.open, None);
    assert!(rig.state.filled.is_empty());
    // The titles sit left to right across the bar.
    let at: Vec<Pos2> = TITLES
        .iter()
        .map(|t| probe(&rig.ctx, &format!("menu-{t}")).unwrap())
        .collect();
    assert!(at.windows(2).all(|w| w[0].x < w[1].x && w[0].y == w[1].y));
    assert!(BAR.contains(at[0]) && BAR.contains(at[7]));
    rig.click(at[0]);
    assert_eq!(rig.state.open, Some(0));
    assert_eq!(rig.state.filled, ["FILE"]);
    // With one open, pointing at another title opens that one.
    rig.hover(at[1]);
    assert_eq!(rig.state.open, Some(1));
    rig.idle();
    rig.idle();
    let item = rig.state.item.unwrap();
    rig.click(item);
    assert_eq!(rig.state.chosen, ["EDIT"]);
    rig.idle();
    assert_eq!(rig.state.open, None);
    // Esc closes a menu, and so does a second click on its title.
    rig.click(at[2]);
    assert_eq!(rig.state.open, Some(2));
    rig.key(Key::Escape);
    rig.idle();
    assert_eq!(rig.state.open, None);
    rig.click(at[3]);
    rig.click(at[3]);
    rig.idle();
    assert_eq!(rig.state.open, None);
    // Without an open menu, pointing opens nothing.
    rig.hover(at[4]);
    assert_eq!(rig.state.open, None);
}

#[derive(Default)]
struct Transport {
    pat: bool,
    switches: usize,
    opened: Vec<Half>,
    metronome: bool,
}

fn transport(t: &mut Transport, ui: &mut Ui) {
    let switch = PatSong::new(t.pat)
        .probe("patsong")
        .show(ui, Id::new("patsong"), PATSONG);
    if switch.switch {
        t.pat = !t.pat;
        t.switches += 1;
    }
    t.opened.extend(switch.open);
    if Toggle::new(ph::METRONOME, t.metronome)
        .probe("metronome")
        .show(ui, Id::new("metronome"), TOGGLE)
        .clicked()
    {
        t.metronome = !t.metronome;
    }
}

#[test]
fn pat_song_switches_on_a_click_and_a_right_click_asks_for_a_window() {
    let mut rig = Rig::new(
        Transport {
            pat: true,
            ..Default::default()
        },
        transport,
    );
    let c = probe(&rig.ctx, "patsong").unwrap();
    let pat = c - vec2(0., PATSONG.height() / 4.);
    let song = c + vec2(0., PATSONG.height() / 4.);
    let top = Rect::from_min_max(PATSONG.min, pos2(PATSONG.right(), c.y));
    let bottom = Rect::from_min_max(pos2(PATSONG.left(), c.y), PATSONG.max);
    // PAT lit orange in pattern mode, SONG green in song mode, past their
    // labels.
    let shot = rig.shot();
    assert!(share(&shot, top, orange) > 0.5);
    assert_eq!(share(&shot, bottom, green), 0.);
    rig.click(song);
    assert!(!rig.state.pat);
    let shot = rig.shot();
    assert!(share(&shot, bottom, green) > 0.5);
    assert_eq!(share(&shot, top, orange), 0.);
    // A click anywhere on it switches, as the L key does.
    rig.click(song);
    assert!(rig.state.pat);
    assert_eq!(rig.state.switches, 2);
    // FL opens the Channel rack from PAT and the Playlist from SONG.
    rig.click_with(pat, PointerButton::Secondary);
    rig.click_with(song, PointerButton::Secondary);
    assert_eq!(rig.state.opened, [Half::Pat, Half::Song]);
    assert_eq!(rig.state.switches, 2);
    // A toggle reports its click and shows orange while on.
    let t = probe(&rig.ctx, "metronome").unwrap();
    assert_eq!(share(&rig.shot(), TOGGLE, orange), 0.);
    rig.click(t);
    assert!(rig.state.metronome);
    rig.hover(TOGGLE.max + vec2(40., 40.));
    assert!(share(&rig.shot(), TOGGLE, orange) > 0.5);
}

fn orange([r, g, b]: [u8; 3]) -> bool {
    r > 220 && g > 150 && b < 180 && r > b + 70
}

/// The share of the pixels in `r` that pass `test`.
fn share(shot: &[u8], r: Rect, test: fn([u8; 3]) -> bool) -> f32 {
    let mut n = 0;
    let mut hits = 0;
    for y in r.top() as usize..r.bottom() as usize {
        for x in r.left() as usize..r.right() as usize {
            n += 1;
            hits += test(px(shot, pos2(x as f32, y as f32))) as usize;
        }
    }
    hits as f32 / n.max(1) as f32
}

/// Every control in its states, with labels, to compare with FL Studio.
#[derive(Default)]
struct Gallery {
    frames: usize,
    hint: Option<String>,
    menu: Option<usize>,
}

fn caption(p: &Painter, at: Pos2, text: &str) {
    p.label(at, Align2::CENTER_TOP, text, 11., QUIET);
}

fn heading(p: &Painter, at: Pos2, text: &str) {
    p.bold(at, Align2::LEFT_CENTER, text, 14., WHITE);
}

fn gallery(g: &mut Gallery, ui: &mut Ui) {
    g.frames += 1;
    let p = ui.painter().clone();
    let mut hints = vec![];
    // The toolbar: the main menu, PAT/SONG, the tempo and option toggles.
    p.block(rect(0., 0., 1536., 76.), 0, HEADER);
    p.block(rect(10., 8., 452., 28.), 4, rgb(0x18191c));
    g.menu = MenuBar::new(&TITLES).probe("menu").show(
        ui,
        Id::new("menu"),
        rect(14., 8., 444., 28.),
        |title, ui| {
            let items: &[(&str, &str)] = match title {
                "FILE" => &[
                    ("New", "Ctrl+N"),
                    ("Open…", "Ctrl+O"),
                    ("Open demo song", ""),
                    ("Save", "Ctrl+S"),
                    ("Save as…", ""),
                    ("Export WAV…", "Ctrl+E"),
                    ("Close", ""),
                ],
                _ => &[("Undo", "Ctrl+Z"), ("Redo", "Ctrl+Y")],
            };
            for (item, keys) in items {
                let _ = ui.add(Button::new(*item).shortcut_text(*keys));
            }
        },
    );
    PatSong::new(true).show(ui, Id::new("pat"), rect(474., 6., 36., 42.));
    PatSong::new(false).show(ui, Id::new("song"), rect(516., 6., 36., 42.));
    hints.push(
        Number::new("Tempo", 140., 10.0..=522.0)
            .fine(0.001)
            .format(|v| format!("{v:.3}"))
            .lcd()
            .show(ui, Id::new("tempo"), rect(562., 13., 78., 28.))
            .hint,
    );
    for (i, (glyph, on)) in [
        (ph::PIANO_KEYS, true),
        (ph::METRONOME, true),
        (ph::TIMER, false),
        (ph::REPEAT, false),
    ]
    .into_iter()
    .enumerate()
    {
        Toggle::new(glyph, on).show(
            ui,
            Id::new(("toggle", i)),
            rect(652. + 34. * i as f32, 12., 30., 30.),
        );
    }
    // The hint bar.
    p.block(rect(474., 50., 520., 22.), 4, rgb(0x18191c));

    // Clear of the open FILE menu.
    heading(&p, pos2(200., 100.), "Knobs");
    let pans = [-1., -0.3, 0., 0.3, 1.];
    for (i, v) in pans.into_iter().enumerate() {
        let at = rect(200. + 64. * i as f32, 120., 20., 20.);
        let key = ["pan-l", "pan-30l", "pan-c", "pan-30r", "pan-r"][i];
        hints.push(
            Knob::pan("Pan", v)
                .probe(key)
                .show(ui, Id::new(key), at)
                .hint,
        );
        caption(&p, pos2(at.center().x, 146.), &pan_text(v));
    }
    for (i, v) in [0., 0.78, 1., 1.25].into_iter().enumerate() {
        let at = rect(530. + 64. * i as f32, 120., 20., 20.);
        let key = format!("volume-{i}");
        hints.push(
            Knob::level("Volume", v, 0.0..=1.25, 1.)
                .probe(&key)
                .show(ui, Id::new(&key), at)
                .hint,
        );
        caption(&p, pos2(at.center().x, 146.), &percent_text(v));
    }
    for (i, (size, label)) in [(16., "16 px"), (22., "22 px")].into_iter().enumerate() {
        let at = Rect::from_center_size(pos2(800. + 50. * i as f32, 130.), vec2(size, size));
        Knob::pan("Pan", -0.5).show(ui, Id::new(("size", i)), at);
        caption(&p, pos2(at.center().x, 146.), label);
    }
    let at = rect(890., 120., 20., 20.);
    Knob::level("Volume", 0.78, 0.0..=1.25, 1.)
        .enabled(false)
        .show(ui, Id::new("knob-off"), at);
    caption(&p, pos2(900., 146.), "disabled");

    heading(&p, pos2(200., 186.), "Lights");
    for (i, (on, enabled, label)) in [
        (true, true, "on"),
        (false, true, "off"),
        (true, false, "disabled on"),
        (false, false, "disabled off"),
    ]
    .into_iter()
    .enumerate()
    {
        let at = rect(206. + 80. * i as f32, 204., 12., 12.);
        Light::new(on)
            .enabled(enabled)
            .show(ui, Id::new(("light", i)), at);
        caption(&p, pos2(at.center().x, 222.), label);
    }
    for (i, size) in [10., 14.].into_iter().enumerate() {
        let at = Rect::from_center_size(pos2(540. + 40. * i as f32, 210.), vec2(size, size));
        Light::new(true).show(ui, Id::new(("light-size", i)), at);
        caption(&p, pos2(at.center().x, 222.), &format!("{size} px"));
    }

    heading(&p, pos2(24., 262.), "Faders");
    for (i, (gain, selected, enabled, label)) in [
        (0., false, true, "−∞"),
        (0.25, false, true, "−12 dB"),
        (1., false, true, "0 dB"),
        (fader_gain(1.), false, true, "+5.6 dB"),
        (1., true, true, "selected"),
        (0.5, true, true, "selected −6"),
        (0.6, false, false, "disabled"),
    ]
    .into_iter()
    .enumerate()
    {
        let at = rect(40. + 56. * i as f32, 280., 20., 170.);
        hints.push(
            Fader::volume(gain)
                .selected(selected)
                .enabled(enabled)
                .show(ui, Id::new(("fader", i)), at)
                .hint,
        );
        caption(&p, pos2(at.center().x, 456.), label);
    }

    heading(&p, pos2(24., 494.), "Steps");
    let lit = [0, 3, 4, 8, 10, 12, 13];
    Steps::new(16).show(ui, Id::new("steps16"), rect(40., 510., 384., 24.), |i| {
        lit.contains(&i)
    });
    caption(
        &p,
        pos2(232., 538.),
        "16 steps, blocks of 4 grey and red-grey, lit when on",
    );
    Steps::new(32).show(ui, Id::new("steps32"), rect(40., 556., 640., 22.), |i| {
        i % 3 == 0
    });
    caption(&p, pos2(360., 582.), "32 steps");

    heading(&p, pos2(24., 616.), "Number displays");
    let selector = |v: f64| {
        if v == 0. {
            "---".to_string()
        } else {
            format!("{v:.0}")
        }
    };
    for (i, v) in [0., 12.].into_iter().enumerate() {
        let at = rect(40. + 60. * i as f32, 632., 44., 22.);
        hints.push(
            Number::new("Mixer track", v, 0.0..=125.0)
                .format(selector)
                .show(ui, Id::new(("insert", i)), at)
                .hint,
        );
        caption(
            &p,
            pos2(at.center().x, 658.),
            if v == 0. { "Master" } else { "Insert 12" },
        );
    }
    Number::new("Tempo", 140., 10.0..=522.0)
        .fine(0.001)
        .format(|v| format!("{v:.3}"))
        .lcd()
        .show(ui, Id::new("tempo-2"), rect(170., 630., 80., 26.));
    caption(&p, pos2(210., 658.), "tempo, FL's LCD");
    Number::new("Tempo", 98.25, 10.0..=522.0)
        .fine(0.001)
        .format(|v| format!("{v:.3}"))
        .show(ui, Id::new("tempo-3"), rect(270., 632., 80., 22.));
    caption(&p, pos2(310., 658.), "tempo, dark");

    // FL's Channel rack row and a Mixer strip, built from the controls.
    heading(&p, pos2(24., 700.), "In a Channel rack row");
    p.block(rect(30., 716., 690., 76.), 4, rgb(0x1b1c20));
    for (k, (name, on, steps)) in [
        ("Kick", true, [0, 4, 8, 12].as_slice()),
        ("Sampler", false, [2, 6, 7, 14].as_slice()),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 724. + 32. * k as f32;
        Light::new(on).show(ui, Id::new(("rack-light", k)), rect(40., y + 6., 12., 12.));
        Knob::pan("Pan", if k == 0 { 0. } else { -0.4 }).show(
            ui,
            Id::new(("rack-pan", k)),
            rect(58., y + 3., 18., 18.),
        );
        Knob::level("Volume", 0.78, 0.0..=1.25, 1.).show(
            ui,
            Id::new(("rack-vol", k)),
            rect(80., y + 3., 18., 18.),
        );
        Number::new("Mixer track", k as f64 * 3., 0.0..=125.0)
            .format(selector)
            .show(
                ui,
                Id::new(("rack-insert", k)),
                rect(104., y + 1., 40., 22.),
            );
        let button = rect(152., y, 96., 24.);
        p.block(button, 3, rgb(0x3a3c43));
        p.outline(button, 3, rgb(0x15161a));
        p.label(button.center(), Align2::CENTER_CENTER, name, 13., WHITE);
        let selector = rect(254., y + 1., 8., 22.);
        p.block(selector, 2, rgb(0x2a2b30));
        if k == 0 {
            p.rect_stroke(selector, 2, Stroke::new(2_f32, GREEN), StrokeKind::Inside);
        }
        Steps::new(16).show(
            ui,
            Id::new(("rack-steps", k)),
            rect(270., y, 440., 24.),
            |i| steps.contains(&i),
        );
    }

    heading(&p, pos2(1000., 100.), "Meters");
    let meters: [([f32; 2], [f32; 2], &str); 6] = [
        ([0., 0.], [0., 0.], "silent"),
        ([0.03, 0.025], [0.03, 0.025], "−30 dB"),
        ([0.25, 0.22], [0.25, 0.22], "−12 dB"),
        ([0.7, 0.65], [0.7, 0.65], "−3 dB"),
        ([1.25, 1.1], [1.25, 1.1], "+2 dB"),
        ([0.9, 0.8], [0.3, 0.2], "peak held"),
    ];
    for (i, (first, then, label)) in meters.into_iter().enumerate() {
        let at = rect(1010. + 52. * i as f32, 120., 12., 200.);
        let levels = if g.frames < 4 { first } else { then };
        hints.push(Meter::new(levels).show(ui, Id::new(("meter", i)), at).hint);
        caption(&p, pos2(at.center().x, 326.), label);
    }

    heading(&p, pos2(1000., 370.), "In a Mixer strip");
    for (k, (name, selected, levels, pan, gain)) in [
        ("M", true, [0.6, 0.55], 0., 1.),
        ("1", false, [0.2, 0.25], -0.4, 0.5),
        ("2", false, [0., 0.], 0.5, 1.),
    ]
    .into_iter()
    .enumerate()
    {
        let strip = rect(1010. + 64. * k as f32, 386., 60., 330.);
        p.block(strip, 3, rgb(0x1b1c20));
        p.block(rect(strip.left(), strip.top(), 60., 20.), 3, rgb(0x2a2b30));
        p.bold(
            pos2(strip.center().x, strip.top() + 10.),
            Align2::CENTER_CENTER,
            name,
            12.,
            if selected { WHITE } else { QUIET },
        );
        Meter::new(levels).show(
            ui,
            Id::new(("strip-meter", k)),
            rect(strip.center().x - 7., strip.top() + 28., 14., 110.),
        );
        Light::new(true).show(
            ui,
            Id::new(("strip-light", k)),
            Rect::from_center_size(pos2(strip.center().x, strip.top() + 152.), vec2(12., 12.)),
        );
        Knob::pan("Pan", pan).show(
            ui,
            Id::new(("strip-pan", k)),
            Rect::from_center_size(pos2(strip.center().x, strip.top() + 180.), vec2(26., 26.)),
        );
        Fader::volume(gain).selected(selected).show(
            ui,
            Id::new(("strip-fader", k)),
            rect(strip.center().x - 10., strip.top() + 200., 20., 124.),
        );
    }

    // The hint bar shows what is under the pointer.
    g.hint = hints.into_iter().flatten().last();
    if let Some(hint) = &g.hint {
        p.label(pos2(484., 61.), Align2::LEFT_CENTER, hint, 13., WHITE);
    }
}

#[test]
fn film_the_controls() {
    let mut rig = Rig::new(Gallery::default(), gallery);
    for _ in 0..4 {
        rig.idle();
    }
    rig.click(probe(&rig.ctx, "menu-FILE").unwrap());
    rig.idle();
    assert_eq!(rig.state.menu, Some(0));
    rig.hover(probe(&rig.ctx, "volume-1").unwrap());
    assert_eq!(rig.state.hint.as_deref(), Some("Volume 78%"));
    let shot = rig.shot();
    if let Some(folder) = std::env::var_os("PHILOOP_TRACE_DIR") {
        png(&Path::new(&folder).join("controls.png"), &shot);
    }
}

/// Rasterizes a frame to RGB. Adapted from the windows tests' film, which
/// came from the rasterizer in rehearsal/pages/motion.rs.
fn raster(ctx: &Context, frame: FullOutput) -> Vec<u8> {
    let width = SCREEN.width() as usize;
    let tris = ctx.tessellate(frame.shapes, frame.pixels_per_point);
    let tex = ctx.fonts(|f| f.image());
    let mut rgb = vec![0u8; width * SCREEN.height() as usize * 3];
    for t in tris {
        let epaint::Primitive::Mesh(m) = t.primitive else {
            continue;
        };
        for v in m.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|i| m.vertices[v[i] as usize]);
            let r = Rect::from_two_pos(a.pos, b.pos)
                .union(Rect::from_two_pos(c.pos, c.pos))
                .intersect(t.clip_rect)
                .intersect(SCREEN);
            let u = b.pos - a.pos;
            let w = c.pos - a.pos;
            let det = u.x * w.y - u.y * w.x;
            if det.abs() < 0.0001 {
                continue;
            }
            for y in r.min.y as usize..r.max.y.ceil() as usize {
                for x in r.min.x as usize..r.max.x.ceil() as usize {
                    let z = pos2(x as f32 + 0.5, y as f32 + 0.5) - a.pos;
                    let j = (z.x * w.y - z.y * w.x) / det;
                    let k = (z.y * u.x - z.x * u.y) / det;
                    let i = 1. - j - k;
                    if i < 0. || j < 0. || k < 0. {
                        continue;
                    }
                    let uv = a.uv.to_vec2() * i + b.uv.to_vec2() * j + c.uv.to_vec2() * k;
                    let mask = tex
                        .pixels
                        .get(
                            (uv.x * tex.size[0] as f32) as usize
                                + (uv.y * tex.size[1] as f32) as usize * tex.size[0],
                        )
                        .copied()
                        .unwrap_or(1.);
                    let ch = |n: usize| {
                        mask * (i * a.color[n] as f32
                            + j * b.color[n] as f32
                            + k * c.color[n] as f32)
                    };
                    let alpha = ch(3) / 255.;
                    for n in 0..3 {
                        let dest = &mut rgb[(width * y + x) * 3 + n];
                        *dest = (ch(n) + *dest as f32 * (1. - alpha)) as u8
                    }
                }
            }
        }
    }
    rgb
}

/// Writes the screen's RGB as a PNG, its deflate stream stored rather than
/// compressed, so the tests need no image library.
fn png(path: &Path, rgb: &[u8]) {
    fn crc(bytes: &[u8]) -> u32 {
        let mut c = !0u32;
        for b in bytes {
            c ^= *b as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        let c = crc(&out[start..]);
        out.extend(c.to_be_bytes());
    }
    let (width, height) = (SCREEN.width() as u32, SCREEN.height() as u32);
    let mut raw = vec![];
    for line in rgb.chunks(width as usize * 3) {
        raw.push(0);
        raw.extend(line);
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, block) in blocks.iter().enumerate() {
        z.push((i + 1 == blocks.len()) as u8);
        z.extend((block.len() as u16).to_le_bytes());
        z.extend((!(block.len() as u16)).to_le_bytes());
        z.extend(*block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for x in &raw {
        a = (a + *x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut header = vec![];
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    std::fs::write(path, out).unwrap();
}
