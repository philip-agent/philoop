//! Synthetic pointer and key input to a bare egui context, as the desktop
//! sends it, with a placeholder body in each window. A stand-in for the OS
//! gives detached windows their own windows: it runs each viewport's pass
//! with the input waiting for that window and does what egui asks of it.
use super::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// The toolbar's height in these tests.
const TOP: f32 = 66.;
/// Where the inside of the main window sits on screen.
const ROOT_AT: Vec2 = vec2(160., 90.);
/// Two monitors side by side, each with a taskbar along its bottom.
const MONITORS: [Rect; 2] = [
    Rect {
        min: pos2(0., 0.),
        max: pos2(1920., 1080.),
    },
    Rect {
        min: pos2(1920., 0.),
        max: pos2(3840., 1080.),
    },
];
const TASKBAR: f32 = 48.;

struct Rig {
    ctx: Context,
    windows: Windows,
    space: Rect,
    modifiers: Modifiers,
    time: f64,
    shown: Shown,
    /// Every menu arrow click so far.
    menus: Vec<(Win, Rect)>,
    /// A text field in the Mixer, while set.
    text: Option<String>,
    /// The OS of the detached windows, and whether the main window has
    /// keyboard focus.
    os: Rc<RefCell<Os>>,
    /// Files dropped on the main window in the next frame.
    files: Vec<DroppedFile>,
}

impl Rig {
    fn new() -> Self {
        Self::with(Windows::default())
    }
    fn with(windows: Windows) -> Self {
        Self::build(windows, false)
    }
    /// Detached windows get OS windows, and the main window has focus.
    fn detached() -> Self {
        Self::detached_with(Windows::default())
    }
    fn detached_with(windows: Windows) -> Self {
        Self::build(windows, true)
    }
    fn build(windows: Windows, viewports: bool) -> Self {
        let ctx = Context::default();
        install(&ctx);
        let os = Rc::new(RefCell::new(Os::default()));
        if viewports {
            os.borrow_mut().main = Some(true);
            play(&ctx, &os);
        }
        let mut rig = Self {
            ctx,
            windows,
            space: rect(0., TOP, 1536., 960. - TOP),
            modifiers: Modifiers::NONE,
            time: 0.,
            shown: Shown::default(),
            menus: vec![],
            text: None,
            os,
            files: vec![],
        };
        // Egui sizes a new area in its first frame and shows it in the next.
        rig.idle();
        rig.idle();
        rig
    }
    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.time += 1. / 60.;
        let screen = Rect::from_min_max(Pos2::ZERO, self.space.max);
        let main = {
            let mut os = self.os.borrow_mut();
            os.time = self.time;
            os.modifiers = self.modifiers;
            ViewportInfo {
                title: Some("Philoop".into()),
                native_pixels_per_point: Some(1.),
                inner_rect: Some(screen.translate(ROOT_AT)),
                outer_rect: Some(screen.translate(ROOT_AT)),
                focused: os.main,
                ..Default::default()
            }
        };
        let mut raw = RawInput {
            viewports: std::iter::once((ViewportId::ROOT, main)).collect(),
            screen_rect: Some(screen),
            time: Some(self.time),
            events,
            modifiers: self.modifiers,
            dropped_files: std::mem::take(&mut self.files),
            ..Default::default()
        };
        let Self {
            ctx,
            windows,
            space,
            shown,
            menus,
            text,
            os,
            ..
        } = self;
        windows.keys(ctx, &mut raw);
        let output = ctx.run(raw, |ctx| {
            let p = ctx.layer_painter(LayerId::background());
            p.block(rect(0., 0., space.right(), space.top()), 0, HEADER);
            logo(&p, pos2(24., space.top() / 2.));
            p.bold(
                pos2(64., space.top() / 2.),
                Align2::LEFT_CENTER,
                "Toolbar",
                16.,
                QUIET,
            );
            *shown = windows.show(ctx, *space, |win, ui, bar| body(win, ui, bar, text));
        });
        os.borrow_mut().apply(&output);
        menus.extend(shown.menu.clone());
        output
    }
    fn idle(&mut self) {
        self.frame(vec![]);
    }
    fn key(&mut self, key: Key) {
        self.frame(taps(key, self.modifiers));
    }
    fn button(&mut self, at: Pos2, pressed: bool) {
        // A press activates the main window, where the OS is played.
        if pressed && self.os.borrow().main.is_some() {
            self.os.borrow_mut().focus(ViewportId::ROOT);
        }
        let modifiers = self.modifiers;
        self.frame(vec![
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            },
        ]);
    }
    /// A click, then a pause so egui never joins it to the next one.
    fn click(&mut self, at: Pos2) {
        self.button(at, true);
        self.button(at, false);
        self.time += 1.;
    }
    fn double_click(&mut self, at: Pos2) {
        for pressed in [true, false, true, false] {
            self.button(at, pressed);
        }
        self.time += 1.;
    }
    /// Presses and moves, by way of a detour so even a short move counts
    /// as a drag.
    fn hold(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, true);
        for at in [from + vec2(20., 20.), to] {
            self.frame(vec![Event::PointerMoved(at)]);
        }
    }
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.hold(from, to);
        self.button(to, false);
        self.time += 1.;
    }
    fn rect(&self, win: &Win) -> Rect {
        self.windows.rect(win).unwrap()
    }
    fn focused(&self) -> Option<Win> {
        self.windows.focused().cloned()
    }
    /// The open windows in the workspace back to front, as egui stacks
    /// them. Ours agree.
    fn stack(&self) -> Vec<Win> {
        let ours = self.windows.in_workspace();
        let layers: Vec<LayerId> = self.ctx.memory(|m| m.layer_ids().collect());
        let egui: Vec<Win> = layers
            .iter()
            .filter_map(|l| ours.iter().find(|w| w.layer() == *l).cloned())
            .collect();
        assert_eq!(egui, ours);
        ours
    }
    /// A point on a window's title bar, `x` in from its left.
    fn title(&self, win: &Win, x: f32) -> Pos2 {
        let r = self.rect(win);
        pos2(r.left() + x, r.top() + BAR / 2.)
    }
    /// A title bar button, counting from the right: close is 0.
    fn button_at(&self, win: &Win, n: usize) -> Pos2 {
        let r = self.rect(win);
        pos2(r.right() - 18. - 24. * n as f32, r.top() + BAR / 2.)
    }
    /// The Detached checkbox in the open window menu, which egui shows a
    /// frame after it opens.
    fn detached_item(&mut self) -> Pos2 {
        self.idle();
        self.ctx
            .data(|d| d.get_temp::<Rect>(Id::new("detached-item")))
            .unwrap()
            .center()
    }

    /// Detaches a window and waits out its OS window's first frame, which
    /// egui spends sizing it.
    fn detach(&mut self, win: &Win) {
        self.windows.detach(win);
        self.idle();
        self.idle();
    }
    /// A detached window's OS window as it is now.
    fn native(&self, win: &Win) -> Native {
        self.os
            .borrow()
            .natives
            .get(&win.viewport())
            .cloned()
            .unwrap_or_else(|| panic!("{win:?} has no OS window"))
    }
    fn has_native(&self, win: &Win) -> bool {
        self.os.borrow().natives.contains_key(&win.viewport())
    }
    /// What egui asked of a detached window's OS window since last asked
    /// here.
    fn commands(&self, win: &Win) -> Vec<ViewportCommand> {
        let mut os = self.os.borrow_mut();
        std::mem::take(&mut os.natives.get_mut(&win.viewport()).unwrap().commands)
    }
    /// The musician changes a detached window's OS window, for a frame.
    fn os_does(&mut self, win: &Win, change: impl FnOnce(&mut Native)) {
        change(
            self.os
                .borrow_mut()
                .natives
                .get_mut(&win.viewport())
                .unwrap(),
        );
        self.idle();
    }
    /// Gives an OS window keyboard focus, the main window's for None, as
    /// a click there does, for a frame.
    fn os_focus(&mut self, win: Option<&Win>) {
        self.idle();
        self.os
            .borrow_mut()
            .focus(win.map_or(ViewportId::ROOT, Win::viewport));
        self.idle();
    }
    /// Input to a detached window's OS window, in its own points, in a
    /// frame.
    fn frame_in(&mut self, win: &Win, events: Vec<Event>) {
        self.os
            .borrow_mut()
            .natives
            .get_mut(&win.viewport())
            .unwrap()
            .events
            .extend(events);
        self.idle();
    }
    fn button_in(&mut self, win: &Win, at: Pos2, pressed: bool) {
        // A press activates the OS window under it.
        if pressed {
            self.os.borrow_mut().focus(win.viewport());
        }
        let modifiers = self.modifiers;
        self.frame_in(
            win,
            vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                },
            ],
        );
    }
    fn click_in(&mut self, win: &Win, at: Pos2) {
        self.button_in(win, at, true);
        self.button_in(win, at, false);
        self.time += 1.;
    }
    fn double_click_in(&mut self, win: &Win, at: Pos2) {
        for pressed in [true, false, true, false] {
            self.button_in(win, at, pressed);
        }
        self.time += 1.;
    }
    fn drag_in(&mut self, win: &Win, from: Pos2, to: Pos2) {
        self.frame_in(win, vec![Event::PointerMoved(from)]);
        self.button_in(win, from, true);
        for at in [from + vec2(20., 20.), to] {
            self.frame_in(win, vec![Event::PointerMoved(at)]);
        }
        self.button_in(win, to, false);
        self.time += 1.;
    }
    fn key_in(&mut self, win: &Win, key: Key) {
        let modifiers = self.modifiers;
        self.frame_in(win, taps(key, modifiers));
    }
    /// A title bar button of a detached window, in its own points,
    /// counting from the right: close is 0.
    fn button_of(&self, win: &Win, n: usize) -> Pos2 {
        let w = self.native(win).rect.width();
        pos2(w - 18. - 24. * n as f32, BAR / 2.)
    }
}

/// The OS of the detached windows: each viewport's window, and the main
/// window's keyboard focus.
#[derive(Default)]
struct Os {
    natives: HashMap<ViewportId, Native>,
    /// Each OS window's title as it was made, in order.
    made: Vec<String>,
    /// Whether the main window has keyboard focus, if known.
    main: Option<bool>,
    time: f64,
    modifiers: Modifiers,
}

impl Os {
    /// Does what a frame asked of each OS window, as eframe does after
    /// it, and closes those egui no longer shows.
    fn apply(&mut self, output: &FullOutput) {
        self.natives
            .retain(|id, _| output.viewport_output.contains_key(id));
        for (id, viewport) in &output.viewport_output {
            for command in &viewport.commands {
                if *command == ViewportCommand::Focus {
                    self.focus(*id);
                }
                if let Some(native) = self.natives.get_mut(id) {
                    native.command(command);
                }
            }
        }
    }
    /// Gives an OS window keyboard focus, from all the others.
    fn focus(&mut self, id: ViewportId) {
        self.main = Some(id == ViewportId::ROOT);
        for (other, native) in &mut self.natives {
            native.focused = *other == id;
        }
    }
}

/// A detached window's OS window, without decorations, so its outer and
/// inner rects are one.
#[derive(Clone)]
struct Native {
    title: String,
    builder: ViewportBuilder,
    rect: Rect,
    /// What a maximized window restores to, as Windows keeps it.
    normal: Rect,
    maximized: bool,
    focused: bool,
    min: Vec2,
    /// Input for its next pass.
    events: Vec<Event>,
    files: Vec<DroppedFile>,
    /// The musician pressed Alt+F4 there.
    closing: bool,
    /// Every command egui gave it.
    commands: Vec<ViewportCommand>,
}

impl Native {
    fn new(builder: &ViewportBuilder) -> Self {
        let rect = Rect::from_min_size(
            builder.position.unwrap_or_default(),
            builder.inner_size.unwrap_or(vec2(800., 600.)),
        );
        let mut native = Self {
            title: builder.title.clone().unwrap_or_default(),
            builder: builder.clone(),
            rect,
            normal: rect,
            maximized: false,
            focused: builder.active.unwrap_or(true),
            min: builder.min_inner_size.unwrap_or_default(),
            events: vec![],
            files: vec![],
            closing: false,
            commands: vec![],
        };
        if builder.maximized == Some(true) {
            native.maximize(true);
        }
        native
    }
    /// Fills the work area of its monitor, or restores.
    fn maximize(&mut self, on: bool) {
        if on && !self.maximized {
            self.normal = self.rect;
            self.rect = work(self.rect.center());
        } else if !on && self.maximized {
            self.rect = self.normal;
        }
        self.maximized = on;
    }
    /// Does what egui asks, as Windows does. Moves and resizes the musician
    /// starts are the OS's own, so they wait for the test to make them.
    fn command(&mut self, command: &ViewportCommand) {
        self.commands.push(command.clone());
        match command {
            ViewportCommand::Maximized(on) => self.maximize(*on),
            ViewportCommand::MinInnerSize(min) => {
                self.min = *min;
                self.rect = Rect::from_min_size(self.rect.min, self.rect.size().max(*min));
            }
            ViewportCommand::InnerSize(size) => {
                self.rect = Rect::from_min_size(self.rect.min, size.max(self.min))
            }
            ViewportCommand::OuterPosition(at) => {
                self.rect = Rect::from_min_size(*at, self.rect.size())
            }
            _ => {}
        }
    }
    /// What egui hears of it before its pass.
    fn info(&self, closing: bool) -> ViewportInfo {
        ViewportInfo {
            parent: Some(ViewportId::ROOT),
            title: Some(self.title.clone()),
            events: if closing {
                vec![ViewportEvent::Close]
            } else {
                vec![]
            },
            native_pixels_per_point: Some(1.),
            inner_rect: Some(self.rect),
            outer_rect: Some(self.rect),
            minimized: Some(false),
            maximized: Some(self.maximized),
            focused: Some(self.focused),
            ..Default::default()
        }
    }
}

/// The work area, a monitor but its taskbar, nearest a point: what the OS
/// maximizes a window there to.
fn work(at: Pos2) -> Rect {
    let m = MONITORS
        .iter()
        .min_by(|a, b| {
            a.distance_sq_to_pos(at)
                .total_cmp(&b.distance_sq_to_pos(at))
        })
        .unwrap();
    Rect::from_min_max(m.min, m.max - vec2(0., TASKBAR))
}

/// Lets the context make OS windows, played by `os`: each viewport's pass
/// runs at once with the input waiting for its window, as eframe's does.
fn play(ctx: &Context, os: &Rc<RefCell<Os>>) {
    ctx.set_embed_viewports(false);
    let os = os.clone();
    Context::set_immediate_viewport_renderer(move |ctx, viewport| {
        let id = viewport.ids.this;
        let raw = {
            let mut os = os.borrow_mut();
            if !os.natives.contains_key(&id) {
                let native = Native::new(&viewport.builder);
                os.made.push(native.title.clone());
                let focused = native.focused;
                os.natives.insert(id, native);
                if focused {
                    os.focus(id);
                }
            }
            let (time, modifiers) = (os.time, os.modifiers);
            let native = os.natives.get_mut(&id).unwrap();
            let closing = std::mem::take(&mut native.closing);
            RawInput {
                viewport_id: id,
                viewports: std::iter::once((id, native.info(closing))).collect(),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, native.rect.size())),
                time: Some(time),
                modifiers,
                events: std::mem::take(&mut native.events),
                dropped_files: std::mem::take(&mut native.files),
                focused: native.focused,
                ..Default::default()
            }
        };
        let mut ui = viewport.viewport_ui_cb;
        let _ = ctx.run(raw, |ctx| ui(ctx));
    });
}

fn taps(key: Key, modifiers: Modifiers) -> Vec<Event> {
    [true, false]
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        })
        .to_vec()
}

/// The keys pressed in these events, with their modifiers.
fn pressed(events: &[Event]) -> Vec<(Key, Modifiers)> {
    events
        .iter()
        .filter_map(|e| match *e {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => Some((key, modifiers)),
            _ => None,
        })
        .collect()
}

/// FL's titles with context, a few tools and the window's name. The
/// Channel rack has a button egui could focus. The Playlist's menu has an
/// item of its own.
fn body(win: &Win, ui: &mut Ui, bar: &mut TitleBar, text: &mut Option<String>) {
    bar.title(match win {
        Win::Playlist => "Playlist - Arrangement › Pattern 1",
        Win::PianoRoll => "Piano roll - Sampler",
        Win::Mixer => "Mixer - Master",
        win => win.name(),
    });
    let tools: &[&str] = match win {
        Win::Playlist | Win::PianoRoll => &[ph::MAGNET, ph::PENCIL_SIMPLE, ph::SCISSORS],
        Win::Mixer => &[ph::SLIDERS_HORIZONTAL],
        _ => &[ph::FUNNEL],
    };
    for (i, glyph) in tools.iter().enumerate() {
        bar.tool(glyph, "Tool", i == 0);
    }
    if *win == Win::Playlist {
        bar.menu(|ui| {
            let snap = ui.button("Snap to grid");
            ui.ctx()
                .data_mut(|d| d.insert_temp(Id::new("snap-item"), snap.rect));
        });
    }
    let r = ui.max_rect();
    ui.painter()
        .label(r.center(), Align2::CENTER_CENTER, win.name(), 18., QUIET);
    let field = Rect::from_min_size(r.min + vec2(20., 20.), vec2(200., 24.));
    match (win, text) {
        (Win::Mixer, Some(text)) => {
            ui.put(field, TextEdit::singleline(text));
        }
        (Win::ChannelRack, _) => {
            let at = pos2(r.right() - 72., r.top() + 8.);
            ui.put(Rect::from_min_size(at, vec2(60., 24.)), Button::new("Fill"));
        }
        _ => {}
    }
}

/// Writes the frame as RGB when PHILOOP_TRACE_DIR is set, with the pointer
/// marked. Adapted from the rasterizer in rehearsal/pages/motion.rs.
fn film(rig: &mut Rig, name: &str) {
    let Some(folder) = std::env::var_os("PHILOOP_TRACE_DIR") else {
        return;
    };
    let screen = Rect::from_min_max(Pos2::ZERO, rig.space.max);
    let width = screen.width() as usize;
    let mut frame = rig.frame(vec![]);
    let ctx = rig.ctx.clone();
    if let Some(p) = ctx.pointer_latest_pos() {
        let down = ctx.input(|i| i.pointer.any_down());
        for shape in [
            Shape::circle_stroke(p, 13., Stroke::new(3f32, Color32::from_rgb(7, 219, 251))),
            Shape::circle_filled(p, if down { 6. } else { 2. }, Color32::WHITE),
        ] {
            frame.shapes.push(epaint::ClippedShape {
                clip_rect: Rect::EVERYTHING,
                shape,
            });
        }
    }
    let tris = ctx.tessellate(frame.shapes, frame.pixels_per_point);
    let tex = ctx.fonts(|f| f.image());
    let mut rgb = vec![0u8; width * screen.height() as usize * 3];
    for t in tris {
        let epaint::Primitive::Mesh(m) = t.primitive else {
            continue;
        };
        for v in m.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|i| m.vertices[v[i] as usize]);
            let r = Rect::from_two_pos(a.pos, b.pos)
                .union(Rect::from_two_pos(c.pos, c.pos))
                .intersect(t.clip_rect)
                .intersect(screen);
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
    std::fs::write(PathBuf::from(folder).join(format!("{name}.rgb")), rgb).unwrap();
}

const EDITORS: [Win; 4] = [Win::Mixer, Win::Playlist, Win::ChannelRack, Win::PianoRoll];
/// The default stack, back to front.
const DEFAULT: [Win; 5] = [
    Win::Mixer,
    Win::Agent,
    Win::Playlist,
    Win::ChannelRack,
    Win::PianoRoll,
];

#[test]
fn the_default_layout_keeps_fl_studios_proportions_at_any_size() {
    let mut rig = Rig::new();
    for size in [
        vec2(1536., 960. - TOP),
        vec2(1020., 680. - TOP),
        vec2(2560., 1440. - TOP),
    ] {
        rig.space = Rect::from_min_size(pos2(0., TOP), size);
        rig.idle();
        for (win, [l, t, r, b]) in [
            (Win::ChannelRack, [0.003, 0., 0.24, 0.12]),
            (Win::Mixer, [0.003, 0.51, 0.997, 1.]),
            (Win::Playlist, [0.3, 0., 0.767, 0.98]),
            (Win::PianoRoll, [0.39, 0.1, 0.73, 0.89]),
            (Win::Agent, [0.77, 0., 0.997, 0.98]),
        ] {
            let want = Rect::from_min_max(
                rig.space.min + vec2(l, t) * size,
                rig.space.min + vec2(r, b) * size,
            );
            let got = rig.rect(&win);
            // A window narrower than its smallest width keeps that width
            // inside the workspace, as the Agent does at 1020 points.
            if want.width() < win.min_size().x {
                assert_eq!(got.right(), rig.space.right(), "{win:?}");
                assert_eq!(got.width(), win.min_size().x, "{win:?}");
                continue;
            }
            assert!(
                got.min.distance(want.min) < 1. && got.max.distance(want.max) < 1.,
                "{win:?} {got:?} {want:?}"
            );
        }
        // The agent stays central: its window is open on the right, above
        // the Mixer, and at Philoop's size and larger no other window
        // covers it.
        assert!(rig.windows.is_visible(&Win::Agent));
        let agent = rig.rect(&Win::Agent);
        if size.x >= 1536. {
            for win in [Win::Playlist, Win::PianoRoll, Win::ChannelRack] {
                assert!(!rig.rect(&win).intersects(agent), "{win:?}");
            }
        }
        let low = pos2(agent.center().x, agent.bottom() - 20.);
        assert!(rig.rect(&Win::Mixer).contains(low));
        assert_eq!(rig.ctx.layer_id_at(low), Some(Win::Agent.layer()));
    }
    // The Playlist is above the Mixer, and the Piano roll above both with
    // focus.
    assert_eq!(rig.stack(), DEFAULT);
    assert_eq!(rig.focused(), Some(Win::PianoRoll));
    let piano = rig.rect(&Win::PianoRoll);
    let overlap = pos2(piano.center().x, piano.bottom() - 20.);
    assert!(rig.rect(&Win::Mixer).contains(overlap));
    assert!(rig.rect(&Win::Playlist).contains(overlap));
    assert_eq!(rig.ctx.layer_id_at(overlap), Some(Win::PianoRoll.layer()));
}

#[test]
fn a_click_anywhere_in_a_window_raises_and_focuses_it() {
    let mut rig = Rig::new();
    let before = EDITORS.map(|w| rig.rect(&w));
    let mixer = rig.rect(&Win::Mixer);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    assert_eq!(
        rig.stack(),
        [
            Win::Agent,
            Win::Playlist,
            Win::ChannelRack,
            Win::PianoRoll,
            Win::Mixer
        ]
    );
    assert_eq!(rig.focused(), Some(Win::Mixer));
    assert_eq!(rig.shown.focused, Some(Win::Mixer));
    let playlist = rig.rect(&Win::Playlist);
    rig.click(pos2(playlist.right() - 30., playlist.top() + 60.));
    assert_eq!(
        rig.stack(),
        [
            Win::Agent,
            Win::ChannelRack,
            Win::PianoRoll,
            Win::Mixer,
            Win::Playlist
        ]
    );
    // The empty workspace takes no focus.
    rig.click(pos2(200., 300.));
    assert_eq!(rig.focused(), Some(Win::Playlist));
    // Nothing moved.
    assert_eq!(EDITORS.map(|w| rig.rect(&w)), before);
}

#[test]
fn drag_a_title_bar_to_move_a_window_but_not_from_its_buttons_or_tools() {
    let mut rig = Rig::new();
    let piano = rig.rect(&Win::PianoRoll);
    let at = rig.title(&Win::PianoRoll, piano.width() / 2.);
    rig.drag(at, at + vec2(-100., 40.));
    let piano = piano.translate(vec2(-100., 40.));
    assert_eq!(rig.rect(&Win::PianoRoll), piano);
    assert!(rig.shown.changed);
    // The menu arrow, a tool, maximize, minimize and close.
    for x in [
        17.,
        42.,
        piano.width() - 42.,
        piano.width() - 66.,
        piano.width() - 18.,
    ] {
        let at = rig.title(&Win::PianoRoll, x);
        rig.drag(at, at + vec2(-80., 60.));
        assert_eq!(rig.rect(&Win::PianoRoll), piano, "{x}");
        assert_eq!(rig.windows.state(&Win::PianoRoll), Some(State::Normal));
        assert!(rig.windows.is_visible(&Win::PianoRoll));
    }
    assert!(rig.menus.is_empty());
}

#[test]
fn moving_snaps_to_the_workspace_and_to_other_windows_unless_alt_is_held() {
    let mut rig = Rig::new();
    rig.key(Key::F12);
    rig.key(Key::F7);
    let piano = rig.rect(&Win::PianoRoll);
    // Left 5 points from the workspace's edge, it lands on the edge.
    let at = rig.title(&Win::PianoRoll, 300.);
    rig.drag(at, at - vec2(piano.left() - 5., 0.));
    assert_eq!(
        rig.rect(&Win::PianoRoll),
        piano.translate(vec2(-piano.left(), 0.))
    );
    rig.modifiers = Modifiers::ALT;
    let at = rig.title(&Win::PianoRoll, 300.);
    rig.drag(at, at + vec2(5., 0.));
    assert_eq!(rig.rect(&Win::PianoRoll).left(), 5.);
    rig.modifiers = Modifiers::NONE;
    // The Channel rack's right edge lands on the Playlist's left.
    rig.key(Key::F6);
    rig.key(Key::F5);
    let rack = rig.rect(&Win::ChannelRack);
    let gap = rig.rect(&Win::Playlist).left() - rack.right();
    let at = rig.title(&Win::ChannelRack, 150.);
    rig.drag(at, at + vec2(gap - 4., 0.));
    assert_eq!(rig.rect(&Win::ChannelRack), rack.translate(vec2(gap, 0.)));
    rig.modifiers = Modifiers::ALT;
    let at = rig.title(&Win::ChannelRack, 150.);
    rig.drag(at, at - vec2(4., 0.));
    assert_eq!(
        rig.rect(&Win::ChannelRack),
        rack.translate(vec2(gap - 4., 0.))
    );
}

#[test]
fn resize_from_an_edge_or_a_corner_down_to_the_minimum_size() {
    let mut rig = Rig::new();
    let piano = rig.rect(&Win::PianoRoll);
    let y = piano.center().y;
    // Short of the Agent's left edge, which a right edge would snap to.
    rig.drag(pos2(piano.right() - 2., y), pos2(piano.right() + 38., y));
    let wider = Rect::from_min_max(piano.min, piano.max + vec2(40., 0.));
    assert_eq!(rig.rect(&Win::PianoRoll), wider);
    let corner = wider.right_bottom() - vec2(3., 3.);
    rig.drag(corner, corner - vec2(50., 30.));
    let smaller = Rect::from_min_max(wider.min, wider.max - vec2(50., 30.));
    assert_eq!(rig.rect(&Win::PianoRoll), smaller);
    // Far past the minimum, the left and top edges stop there.
    rig.drag(pos2(smaller.left() + 2., y), pos2(1500., y));
    let r = rig.rect(&Win::PianoRoll);
    rig.drag(pos2(r.center().x, r.top() + 2.), pos2(r.center().x, 950.));
    let min = Win::PianoRoll.min_size();
    assert_eq!(
        rig.rect(&Win::PianoRoll),
        Rect::from_min_max(smaller.max - min, smaller.max)
    );
    // And the right edge stops at the workspace's.
    let r = rig.rect(&Win::PianoRoll);
    rig.drag(
        pos2(r.right() - 2., r.center().y),
        pos2(1600., r.center().y),
    );
    assert_eq!(rig.rect(&Win::PianoRoll).right(), rig.space.right());
}

#[test]
fn minimize_leaves_the_title_bar_under_the_old_top_right_corner() {
    let mut rig = Rig::new();
    let mixer = rig.rect(&Win::Mixer);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    rig.click(rig.button_at(&Win::Mixer, 2));
    assert_eq!(rig.windows.state(&Win::Mixer), Some(State::Minimized));
    let bar = Rect::from_min_size(pos2(mixer.right() - MINI, mixer.top()), vec2(MINI, BAR));
    assert_eq!(rig.rect(&Win::Mixer), bar);
    assert_eq!(rig.focused(), Some(Win::Mixer));
    // Minimize again restores it, in front.
    rig.click(rig.button_at(&Win::Mixer, 2));
    assert_eq!(rig.rect(&Win::Mixer), mixer);
    assert_eq!(rig.windows.state(&Win::Mixer), Some(State::Normal));
    assert_eq!(rig.stack().last(), Some(&Win::Mixer));
    // So does a double click on the bar.
    rig.click(rig.button_at(&Win::Mixer, 2));
    rig.double_click(rig.title(&Win::Mixer, 120.));
    assert_eq!(rig.rect(&Win::Mixer), mixer);
    // A bar moved while minimized takes the window's top-right corner.
    rig.click(rig.button_at(&Win::Mixer, 2));
    let at = rig.title(&Win::Mixer, 120.);
    rig.drag(at, at - vec2(300., 100.));
    let moved = bar.translate(vec2(-300., -100.));
    assert_eq!(rig.rect(&Win::Mixer), moved);
    rig.click(rig.button_at(&Win::Mixer, 2));
    let want = inside(
        Rect::from_min_size(moved.right_top() - vec2(mixer.width(), 0.), mixer.size()),
        rig.space,
    );
    let got = rig.rect(&Win::Mixer);
    assert!(
        got.min.distance(want.min) <= 1. && got.max.distance(want.max) <= 1.,
        "{got:?} {want:?}"
    );
}

#[test]
fn maximize_fills_the_workspace_and_ignores_drags_until_restored() {
    let mut rig = Rig::new();
    let playlist = rig.rect(&Win::Playlist);
    rig.click(rig.button_at(&Win::Playlist, 1));
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Maximized));
    assert_eq!(rig.rect(&Win::Playlist), rig.space);
    assert_eq!(rig.stack().last(), Some(&Win::Playlist));
    // Neither the title bar nor an edge moves it.
    let at = rig.title(&Win::Playlist, 600.);
    rig.drag(at, at + vec2(-200., 150.));
    let edge = pos2(rig.space.right() - 2., 500.);
    rig.drag(edge, edge - vec2(300., 0.));
    assert_eq!(rig.rect(&Win::Playlist), rig.space);
    // The same button, now Restore, puts it back.
    rig.click(rig.button_at(&Win::Playlist, 1));
    assert_eq!(rig.rect(&Win::Playlist), playlist);
    // A double click on the title bar toggles it too.
    rig.double_click(rig.title(&Win::Playlist, 600.));
    assert_eq!(rig.rect(&Win::Playlist), rig.space);
    rig.double_click(rig.title(&Win::Playlist, 600.));
    assert_eq!(rig.rect(&Win::Playlist), playlist);
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Normal));
    // Maximized in mid-drag, it stops following the pointer.
    let at = rig.title(&Win::Playlist, 600.);
    rig.hold(at, at - vec2(150., 0.));
    let moved = playlist.translate(vec2(-150., 0.));
    assert_eq!(rig.rect(&Win::Playlist), moved);
    rig.key(Key::Enter);
    rig.frame(vec![Event::PointerMoved(at + vec2(-300., 100.))]);
    rig.button(at + vec2(-300., 100.), false);
    assert_eq!(rig.rect(&Win::Playlist), rig.space);
    rig.key(Key::Enter);
    assert_eq!(rig.rect(&Win::Playlist), moved);
}

#[test]
fn a_closed_window_reopens_as_it_was() {
    let mut rig = Rig::new();
    let mixer = rig.rect(&Win::Mixer);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    let edge = pos2(mixer.left() + 40., mixer.top() + 2.);
    rig.drag(edge, edge - vec2(0., 42.));
    let taller = Rect::from_min_max(mixer.min - vec2(0., 42.), mixer.max);
    assert_eq!(rig.rect(&Win::Mixer), taller);
    rig.click(rig.button_at(&Win::Mixer, 0));
    assert!(!rig.windows.is_visible(&Win::Mixer));
    rig.key(Key::F9);
    assert_eq!(rig.rect(&Win::Mixer), taller);
    assert_eq!(rig.focused(), Some(Win::Mixer));
    // Closed maximized, it comes back maximized.
    rig.key(Key::Enter);
    rig.click(rig.button_at(&Win::Playlist, 0));
    assert!(!rig.windows.is_visible(&Win::Playlist));
    rig.key(Key::F5);
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Maximized));
    assert_eq!(rig.rect(&Win::Playlist), rig.space);
}

#[test]
fn f5_f6_f7_and_f9_show_raise_or_hide_their_windows() {
    let mut rig = Rig::new();
    for (key, win) in [
        (Key::F5, Win::Playlist),
        (Key::F6, Win::ChannelRack),
        (Key::F7, Win::PianoRoll),
        (Key::F9, Win::Mixer),
    ] {
        let other = rig.stack().into_iter().find(|w| *w != win).unwrap();
        rig.windows.raise(&other);
        rig.idle();
        let at = rig.rect(&win);
        // Unfocused: raised with focus.
        rig.key(key);
        assert_eq!(rig.focused(), Some(win.clone()), "{win:?}");
        assert_eq!(rig.stack().last(), Some(&win));
        // Focused: hidden.
        rig.key(key);
        assert!(!rig.windows.is_visible(&win));
        assert!(rig.focused().is_some_and(|f| f != win));
        // Hidden: shown with focus, where it was.
        rig.key(key);
        assert_eq!(rig.stack().last(), Some(&win));
        assert_eq!(rig.rect(&win), at);
    }
}

#[test]
fn enter_maximizes_the_playlist() {
    let mut rig = Rig::new();
    let playlist = rig.rect(&Win::Playlist);
    rig.key(Key::Enter);
    assert_eq!(rig.rect(&Win::Playlist), rig.space);
    assert_eq!(rig.focused(), Some(Win::Playlist));
    rig.key(Key::Enter);
    assert_eq!(rig.rect(&Win::Playlist), playlist);
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Normal));
    // Closed, it opens maximized.
    rig.key(Key::F12);
    rig.key(Key::Enter);
    assert_eq!(rig.stack(), [Win::Playlist]);
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Maximized));
}

#[test]
fn f12_closes_every_window() {
    let mut rig = Rig::new();
    rig.windows.open(&Win::Agent);
    rig.key(Key::F12);
    assert!(rig.stack().is_empty());
    assert_eq!(rig.shown.focused, None);
    assert!(rig.shown.changed);
    rig.key(Key::F5);
    assert_eq!(rig.stack(), [Win::Playlist]);
}

#[test]
fn tab_moves_focus_through_the_open_windows_in_f_key_order() {
    let mut rig = Rig::new();
    let mut seen = vec![];
    for _ in 0..5 {
        rig.key(Key::Tab);
        seen.push(rig.focused().unwrap());
    }
    assert_eq!(
        seen,
        [
            Win::Mixer,
            Win::Agent,
            Win::Playlist,
            Win::ChannelRack,
            Win::PianoRoll
        ]
    );
    // Egui never saw the Tab, so it focused no widget.
    assert_eq!(rig.ctx.memory(|m| m.focused()), None);
    rig.windows.close(&Win::ChannelRack);
    seen.clear();
    for _ in 0..4 {
        rig.key(Key::Tab);
        seen.push(rig.focused().unwrap());
    }
    assert_eq!(
        seen,
        [Win::Mixer, Win::Agent, Win::Playlist, Win::PianoRoll]
    );
}

#[test]
fn windows_raised_together_settle_in_order_a_frame_each() {
    let mut rig = Rig::new();
    // Egui keeps its own order among layers raised in the same frame, and
    // puts a new one last.
    for win in [Win::Mixer, Win::Agent, Win::Playlist] {
        rig.windows.open(&win);
    }
    rig.idle();
    rig.idle();
    assert_eq!(
        rig.stack(),
        [
            Win::ChannelRack,
            Win::PianoRoll,
            Win::Mixer,
            Win::Agent,
            Win::Playlist
        ]
    );
    assert_eq!(rig.focused(), Some(Win::Playlist));
}

#[test]
fn text_fields_and_dialogs_keep_their_keys() {
    let mut rig = Rig::new();
    rig.text = Some(String::new());
    rig.idle();
    let mixer = rig.rect(&Win::Mixer);
    rig.click(mixer.min + vec2(100., BAR + 30.));
    assert!(rig.ctx.wants_keyboard_input());
    let stack = rig.stack();
    for key in [Key::F5, Key::F7, Key::F12] {
        rig.key(key);
    }
    assert_eq!(rig.stack(), stack);
    let mut raw = RawInput {
        events: taps(Key::F5, Modifiers::NONE),
        ..Default::default()
    };
    rig.windows.keys(&rig.ctx, &mut raw);
    assert_eq!(raw.events.len(), 2);
    // Out of the field, F5 is the window manager's again. It leaves the
    // release.
    rig.key(Key::Escape);
    assert!(!rig.ctx.wants_keyboard_input());
    rig.windows.keys(&rig.ctx, &mut raw);
    assert_eq!(raw.events.len(), 1);
    assert_eq!(rig.focused(), Some(Win::Playlist));
    // Other chords stay with the app.
    let mut raw = RawInput {
        events: taps(Key::F9, Modifiers::CTRL),
        ..Default::default()
    };
    rig.windows.keys(&rig.ctx, &mut raw);
    assert_eq!(raw.events.len(), 2);
    rig.idle();
    assert_eq!(rig.stack().last(), Some(&Win::Playlist));
    // While a dialog is open, windows take no keys and no clicks.
    rig.windows.paused = true;
    rig.key(Key::F12);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    assert_eq!(rig.stack().len(), 5);
    assert_eq!(rig.focused(), Some(Win::Playlist));
    // Egui takes a frame to let the pointer back in.
    rig.windows.paused = false;
    rig.idle();
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    assert_eq!(rig.focused(), Some(Win::Mixer));
}

#[test]
fn every_window_stays_inside_a_smaller_workspace_and_returns_after() {
    let mut rig = Rig::new();
    rig.windows.minimize(&Win::Mixer);
    rig.idle();
    let before = EDITORS.map(|w| rig.rect(&w));
    let full = rig.space;
    rig.space = Rect::from_min_size(full.min, vec2(700., 400.));
    rig.idle();
    for win in &EDITORS {
        let r = rig.rect(win);
        assert!(rig.space.contains_rect(r), "{win:?} {r:?}");
        let min = if rig.windows.state(win) == Some(State::Minimized) {
            vec2(MINI, BAR)
        } else {
            win.min_size()
        };
        assert!(
            r.size() == min.max(r.size()).min(rig.space.size()),
            "{win:?} {r:?}"
        );
    }
    rig.space = full;
    rig.idle();
    assert_eq!(EDITORS.map(|w| rig.rect(&w)), before);
}

#[test]
fn the_layout_round_trips_through_settings_and_survives_bad_values() {
    let mut rig = Rig::new();
    let at = rig.title(&Win::PianoRoll, 300.);
    rig.drag(at, at + vec2(-120., 30.));
    rig.windows.minimize(&Win::Mixer);
    rig.windows.open(&Win::Channel("Kick".into()));
    rig.windows.close(&Win::ChannelRack);
    rig.idle();
    rig.key(Key::Enter);
    let json = serde_json::to_value(&rig.windows).unwrap();
    let copy = Rig::with(serde_json::from_value(json.clone()).unwrap());
    assert_eq!(serde_json::to_value(&copy.windows).unwrap(), json);
    assert_eq!(copy.stack(), rig.stack());
    for win in [
        Win::Playlist,
        Win::ChannelRack,
        Win::PianoRoll,
        Win::Mixer,
        Win::Agent,
        Win::Channel("Kick".into()),
    ] {
        assert_eq!(copy.windows.is_visible(&win), rig.windows.is_visible(&win));
        assert_eq!(copy.windows.state(&win), rig.windows.state(&win));
        assert_eq!(copy.rect(&win), rig.rect(&win), "{win:?}");
    }
    // A damaged or hand-edited layout is data. Out of range comes back in.
    let bad = serde_json::json!({"windows": [
        {"win": "Mixer", "open": true, "state": "Maximized", "rect": [2.0, -1.0, 0.5, 1e39],
            "restore": "Minimized", "bar": [9.0, -3.0]},
        {"win": "ChannelRack", "open": true, "state": "Minimized", "rect": [0.1, 0.1, 0.05, 0.2],
            "restore": "Maximized", "bar": null},
        {"win": "Mixer", "open": false, "state": "Normal", "rect": [0.0, 0.0, 1.0, 1.0],
            "restore": "Normal", "bar": null},
        {"win": {"Channel": "Pad"}, "open": true, "state": "Maximized", "rect": [0.2, 0.2, 0.6, 0.7],
            "restore": "Normal", "bar": null}
    ]});
    let mut odd = Rig::with(serde_json::from_value(bad).unwrap());
    let pad = Win::Channel("Pad".into());
    // Windows it lacks go at the back, as they first open.
    assert_eq!(
        odd.stack(),
        [
            Win::Agent,
            Win::Playlist,
            Win::PianoRoll,
            Win::Mixer,
            Win::ChannelRack,
            pad.clone()
        ]
    );
    assert_eq!(odd.rect(&Win::Mixer), odd.space);
    assert_eq!(odd.windows.state(&Win::ChannelRack), Some(State::Normal));
    assert_eq!(
        odd.rect(&Win::ChannelRack),
        px(Win::ChannelRack.home(), odd.space)
    );
    assert_eq!(odd.windows.state(&pad), Some(State::Normal));
    odd.windows.maximize(&Win::Mixer);
    odd.idle();
    assert_eq!(odd.rect(&Win::Mixer), px(Win::Mixer.home(), odd.space));
}

#[test]
fn the_menu_arrow_says_where_to_open_the_window_menu() {
    let mut rig = Rig::new();
    let mixer = rig.rect(&Win::Mixer);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    let arrow = rig.title(&Win::Mixer, 17.);
    rig.click(arrow);
    let (win, at) = rig.menus.last().cloned().unwrap();
    assert_eq!(win, Win::Mixer);
    assert!(at.contains(arrow));
    assert_eq!(rig.rect(&Win::Mixer), mixer);
}

#[test]
fn a_channel_window_minimizes_but_never_maximizes() {
    let mut rig = Rig::new();
    let kick = Win::Channel("Kick".into());
    rig.windows.open(&kick);
    rig.idle();
    rig.idle();
    assert_eq!(rig.focused(), Some(kick.clone()));
    let r = rig.rect(&kick);
    assert_eq!(r, px(kick.home(), rig.space));
    rig.double_click(rig.title(&kick, 150.));
    rig.windows.maximize(&kick);
    rig.idle();
    assert_eq!(rig.rect(&kick), r);
    // Its buttons are minimize and close.
    rig.click(rig.button_at(&kick, 1));
    assert_eq!(rig.windows.state(&kick), Some(State::Minimized));
    // A second channel's window cascades from the first.
    let pad = Win::Channel("Pad".into());
    rig.windows.open(&pad);
    rig.idle();
    rig.idle();
    let step = (0.02 * rig.space.size()).round();
    assert!((rig.rect(&pad).min - (r.min + step)).length() <= 1.);
    rig.windows.forget(&kick);
    rig.idle();
    assert_eq!(rig.windows.state(&kick), None);
    assert_eq!(rig.stack().last(), Some(&pad));
}

#[test]
fn film_the_windows() {
    let mut rig = Rig::new();
    rig.frame(vec![Event::PointerGone]);
    film(&mut rig, "windows-default");
    let mixer = rig.rect(&Win::Mixer);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    rig.click(rig.button_at(&Win::Mixer, 2));
    assert_eq!(rig.windows.state(&Win::Mixer), Some(State::Minimized));
    rig.frame(vec![Event::PointerGone]);
    film(&mut rig, "windows-minimized");
    rig.click(rig.button_at(&Win::Mixer, 2));
    // The Piano roll floats over the maximized Playlist.
    rig.key(Key::Enter);
    rig.key(Key::F7);
    assert_eq!(rig.stack().last(), Some(&Win::PianoRoll));
    rig.frame(vec![Event::PointerGone]);
    film(&mut rig, "windows-maximized");
    rig.key(Key::Enter);
    // The Channel rack in mid-drag, its right edge snapped to the Playlist.
    let at = rig.title(&Win::ChannelRack, 150.);
    let gap = rig.rect(&Win::Playlist).left() - rig.rect(&Win::ChannelRack).right();
    let to = at + vec2(gap - 5., 120.);
    rig.hold(at, to);
    film(&mut rig, "windows-dragging");
    assert_eq!(
        rig.rect(&Win::ChannelRack).right(),
        rig.rect(&Win::Playlist).left()
    );
    rig.button(to, false);
}

#[test]
fn every_window_menu_ends_with_detached() {
    let mut rig = Rig::new();
    // The Playlist's own item comes first.
    rig.click(rig.title(&Win::Playlist, 17.));
    let snap = rig
        .ctx
        .data(|d| d.get_temp::<Rect>(Id::new("snap-item")))
        .unwrap();
    assert!(rig.detached_item().y > snap.bottom());
    rig.key(Key::Escape);
    // A window whose content adds nothing has Detached alone, under its
    // arrow.
    let mixer = rig.rect(&Win::Mixer);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    rig.ctx
        .data_mut(|d| d.remove::<Rect>(Id::new("detached-item")));
    let arrow = rig.title(&Win::Mixer, 17.);
    rig.click(arrow);
    let item = rig.detached_item();
    assert!(item.y > arrow.y && item.y < arrow.y + 60., "{item:?}");
    // A click elsewhere closes it, and the window stays in the workspace.
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    rig.ctx
        .data_mut(|d| d.remove::<Rect>(Id::new("detached-item")));
    rig.idle();
    assert!(rig
        .ctx
        .data(|d| d.get_temp::<Rect>(Id::new("detached-item")))
        .is_none());
    assert!(!rig.windows.is_detached(&Win::Mixer));
}

#[test]
fn detached_keeps_its_place_on_screen_and_unchecked_comes_back_inside_the_workspace() {
    let mut rig = Rig::detached();
    let mixer = rig.rect(&Win::Mixer);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    rig.click(rig.title(&Win::Mixer, 17.));
    let item = rig.detached_item();
    rig.click(item);
    assert!(rig.windows.is_detached(&Win::Mixer));
    assert!(rig.shown.changed);
    rig.idle();
    // Its own OS window, at the same rect on screen, has FL's title bar
    // and no other: no frame and no taskbar button.
    let native = rig.native(&Win::Mixer);
    assert_eq!(native.rect, mixer.translate(ROOT_AT));
    assert_eq!(native.builder.decorations, Some(false));
    assert_eq!(native.builder.taskbar, Some(false));
    assert_eq!(native.builder.min_inner_size, Some(Win::Mixer.min_size()));
    assert_eq!(native.title, "Mixer - Philoop");
    // It had focus, and its OS window took it.
    assert!(native.focused);
    assert_eq!(rig.os.borrow().main, Some(false));
    assert_eq!(rig.focused(), Some(Win::Mixer));
    // The workspace no longer draws it.
    assert_eq!(
        rig.stack(),
        [Win::Agent, Win::Playlist, Win::ChannelRack, Win::PianoRoll]
    );
    // The musician moves it, half off the main window.
    let moved = native.rect.translate(vec2(700., 200.));
    rig.os_does(&Win::Mixer, |n| n.rect = moved);
    assert_eq!(rig.rect(&Win::Mixer), moved.translate(-ROOT_AT));
    // Its menu opens in its own OS window, and closes when the musician
    // goes back to the main window.
    let menu = |rig: &Rig| rig.ctx.memory(|m| m.is_popup_open(Win::Mixer.menu()));
    rig.click_in(&Win::Mixer, pos2(17., BAR / 2.));
    assert!(menu(&rig));
    rig.os_focus(None);
    assert!(!menu(&rig));
    // Unchecked there, it comes back where it is on screen, moved inside
    // the workspace.
    rig.click_in(&Win::Mixer, pos2(17., BAR / 2.));
    let item = rig.detached_item();
    rig.click_in(&Win::Mixer, item);
    assert!(!rig.windows.is_detached(&Win::Mixer));
    rig.idle();
    assert!(!rig.has_native(&Win::Mixer));
    assert_eq!(
        rig.rect(&Win::Mixer),
        inside(moved.translate(-ROOT_AT), rig.space)
    );
    assert_eq!(rig.stack().last(), Some(&Win::Mixer));
}

#[test]
fn dragging_a_detached_title_bar_hands_the_move_to_the_os() {
    let mut rig = Rig::detached();
    rig.detach(&Win::PianoRoll);
    rig.commands(&Win::PianoRoll);
    // The OS moves the window from there, to any monitor.
    let at = pos2(300., BAR / 2.);
    rig.drag_in(&Win::PianoRoll, at, at + vec2(400., 120.));
    assert_eq!(rig.commands(&Win::PianoRoll), [ViewportCommand::StartDrag]);
    // Not from the menu arrow, a tool or a button.
    let w = rig.native(&Win::PianoRoll).rect.width();
    for x in [17., 42., w - 18., w - 42., w - 66.] {
        let at = pos2(x, BAR / 2.);
        rig.drag_in(&Win::PianoRoll, at, at + vec2(-80., 60.));
        assert!(rig.commands(&Win::PianoRoll).is_empty(), "{x}");
    }
    assert_eq!(rig.windows.state(&Win::PianoRoll), Some(State::Normal));
    assert!(rig.windows.is_visible(&Win::PianoRoll));
    // A maximized one stays put.
    rig.windows.maximize(&Win::PianoRoll);
    rig.idle();
    rig.commands(&Win::PianoRoll);
    rig.drag_in(&Win::PianoRoll, at, at + vec2(400., 120.));
    assert!(rig.commands(&Win::PianoRoll).is_empty());
}

#[test]
fn edges_and_corners_of_a_detached_window_hand_the_resize_to_the_os() {
    let mut rig = Rig::detached();
    rig.detach(&Win::Mixer);
    rig.commands(&Win::Mixer);
    let size = rig.native(&Win::Mixer).rect.size();
    let (w, h) = (size.x, size.y);
    for (at, direction) in [
        (pos2(2., h / 2.), ResizeDirection::West),
        (pos2(w - 2., h / 2.), ResizeDirection::East),
        (pos2(w / 2., 2.), ResizeDirection::North),
        (pos2(w / 2., h - 2.), ResizeDirection::South),
        (pos2(3., 3.), ResizeDirection::NorthWest),
        (pos2(w - 3., 3.), ResizeDirection::NorthEast),
        (pos2(3., h - 3.), ResizeDirection::SouthWest),
        (pos2(w - 3., h - 3.), ResizeDirection::SouthEast),
    ] {
        rig.drag_in(&Win::Mixer, at, at + vec2(30., 30.));
        assert_eq!(
            rig.commands(&Win::Mixer),
            [ViewportCommand::BeginResize(direction)],
            "{direction:?}"
        );
    }
    // Minimized or maximized, it does not resize.
    let resizes = |commands: Vec<ViewportCommand>| {
        commands
            .iter()
            .any(|c| matches!(c, ViewportCommand::BeginResize(_)))
    };
    rig.windows.minimize(&Win::Mixer);
    rig.idle();
    rig.drag_in(&Win::Mixer, pos2(MINI - 2., 2.), pos2(MINI + 40., 40.));
    assert!(!resizes(rig.commands(&Win::Mixer)));
    rig.windows.maximize(&Win::Mixer);
    rig.idle();
    let edge = rig.native(&Win::Mixer).rect.size() - vec2(2., 2.);
    rig.drag_in(&Win::Mixer, edge.to_pos2(), edge.to_pos2() - vec2(50., 50.));
    assert!(!resizes(rig.commands(&Win::Mixer)));
}

#[test]
fn maximize_fills_the_monitor_but_its_taskbar_and_restore_returns_it() {
    let mut rig = Rig::detached();
    rig.detach(&Win::Playlist);
    let before = rig.native(&Win::Playlist).rect;
    rig.click_in(&Win::Playlist, rig.button_of(&Win::Playlist, 1));
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Maximized));
    rig.idle();
    let native = rig.native(&Win::Playlist);
    assert!(native.maximized);
    assert_eq!(native.rect, work(before.center()));
    // The same button, now Restore, puts it back.
    rig.click_in(&Win::Playlist, rig.button_of(&Win::Playlist, 1));
    rig.idle();
    assert_eq!(rig.native(&Win::Playlist).rect, before);
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Normal));
    // So does a double click on its title bar, both ways.
    rig.double_click_in(&Win::Playlist, pos2(600., BAR / 2.));
    rig.idle();
    assert!(rig.native(&Win::Playlist).maximized);
    rig.double_click_in(&Win::Playlist, pos2(600., BAR / 2.));
    rig.idle();
    assert_eq!(rig.native(&Win::Playlist).rect, before);
    // When the OS maximizes or restores it, as Win+Up and Win+Down do,
    // the window follows.
    rig.os_does(&Win::Playlist, |n| n.maximize(true));
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Maximized));
    rig.os_does(&Win::Playlist, |n| n.maximize(false));
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Normal));
    assert_eq!(rig.native(&Win::Playlist).rect, before);
}

#[test]
fn minimize_collapses_a_detached_window_to_its_title_bar_and_back() {
    let mut rig = Rig::detached();
    rig.detach(&Win::Mixer);
    let before = rig.native(&Win::Mixer).rect;
    rig.click_in(&Win::Mixer, rig.button_of(&Win::Mixer, 2));
    assert_eq!(rig.windows.state(&Win::Mixer), Some(State::Minimized));
    rig.idle();
    let bar = Rect::from_min_size(before.right_top() - vec2(MINI, 0.), vec2(MINI, BAR));
    assert_eq!(rig.native(&Win::Mixer).rect, bar);
    // The same button restores it.
    rig.click_in(&Win::Mixer, rig.button_of(&Win::Mixer, 2));
    rig.idle();
    assert_eq!(rig.native(&Win::Mixer).rect, before);
    assert_eq!(rig.windows.state(&Win::Mixer), Some(State::Normal));
    // A bar the musician moved takes the window's top-right corner along,
    // and a double click on it restores too.
    rig.click_in(&Win::Mixer, rig.button_of(&Win::Mixer, 2));
    rig.idle();
    rig.os_does(&Win::Mixer, |n| {
        n.rect = n.rect.translate(vec2(-300., 120.))
    });
    rig.double_click_in(&Win::Mixer, pos2(100., BAR / 2.));
    rig.idle();
    assert_eq!(
        rig.native(&Win::Mixer).rect,
        before.translate(vec2(-300., 120.))
    );
}

#[test]
fn close_hides_a_detached_window_which_comes_back_detached() {
    let mut rig = Rig::detached();
    rig.detach(&Win::Mixer);
    let at = rig.native(&Win::Mixer).rect;
    rig.click_in(&Win::Mixer, rig.button_of(&Win::Mixer, 0));
    assert!(!rig.windows.is_visible(&Win::Mixer));
    assert!(rig.windows.is_detached(&Win::Mixer));
    rig.idle();
    assert!(!rig.has_native(&Win::Mixer));
    // F9 shows it again in its own OS window, as it was, with focus.
    rig.key(Key::F9);
    assert_eq!(rig.native(&Win::Mixer).rect, at);
    assert!(rig.native(&Win::Mixer).focused);
    assert_eq!(rig.os.borrow().made, ["Mixer - Philoop", "Mixer - Philoop"]);
    // Alt+F4 there hides it too.
    rig.os_does(&Win::Mixer, |n| n.closing = true);
    assert!(!rig.windows.is_visible(&Win::Mixer));
    assert!(rig.windows.is_detached(&Win::Mixer));
}

#[test]
fn window_keys_typed_in_a_detached_window_work_as_in_the_main_window() {
    let mut rig = Rig::detached();
    let rack = Win::ChannelRack;
    rig.detach(&rack);
    rig.os_focus(Some(&rack));
    assert_eq!(rig.focused(), Some(rack.clone()));
    // F7 there raises the Piano roll, and the main window takes focus.
    rig.key_in(&rack, Key::F7);
    assert_eq!(rig.focused(), Some(Win::PianoRoll));
    assert_eq!(rig.os.borrow().main, Some(true));
    assert!(pressed(&rig.shown.keys).is_empty());
    // F6 there hides the focused rack.
    rig.os_focus(Some(&rack));
    rig.key_in(&rack, Key::F6);
    assert!(!rig.windows.is_visible(&rack));
    // Tab moves focus on, and egui's to no widget, though the rack has a
    // button egui could focus: F5 there still works.
    rig.key(Key::F6);
    rig.key_in(&rack, Key::Tab);
    assert_eq!(rig.focused(), Some(Win::PianoRoll));
    rig.key_in(&rack, Key::F5);
    assert_eq!(rig.focused(), Some(Win::Playlist));
    // Enter maximizes the Playlist, and F12 closes every window.
    rig.key_in(&rack, Key::Enter);
    assert_eq!(rig.windows.state(&Win::Playlist), Some(State::Maximized));
    rig.key_in(&rack, Key::F12);
    assert!(rig.windows.opened().is_empty());
    assert!(pressed(&rig.shown.keys).is_empty());
    rig.idle();
    assert!(!rig.has_native(&rack));
}

#[test]
fn other_keys_typed_in_a_detached_window_reach_the_callers_shortcuts() {
    let mut rig = Rig::detached();
    rig.detach(&Win::Mixer);
    rig.os_focus(Some(&Win::Mixer));
    rig.key_in(&Win::Mixer, Key::Space);
    assert_eq!(pressed(&rig.shown.keys), [(Key::Space, Modifiers::NONE)]);
    rig.modifiers = Modifiers::CTRL;
    rig.key_in(&Win::Mixer, Key::Z);
    rig.modifiers = Modifiers::NONE;
    assert_eq!(pressed(&rig.shown.keys), [(Key::Z, Modifiers::CTRL)]);
    // The window keys stay with the windows.
    rig.key_in(&Win::Mixer, Key::F5);
    assert!(pressed(&rig.shown.keys).is_empty());
    assert_eq!(rig.focused(), Some(Win::Playlist));
    // The main window's keys stay in its own input.
    rig.key(Key::Space);
    assert!(rig.shown.keys.is_empty());
    // A text field there keeps every key.
    rig.text = Some(String::new());
    rig.idle();
    rig.click_in(&Win::Mixer, pos2(100., BAR + 30.));
    assert_eq!(rig.focused(), Some(Win::Mixer));
    for key in [Key::Space, Key::F5] {
        rig.key_in(&Win::Mixer, key);
        assert!(rig.shown.keys.is_empty(), "{key:?}");
    }
    assert_eq!(rig.focused(), Some(Win::Mixer));
}

#[test]
fn the_window_whose_os_window_has_keyboard_focus_is_focused() {
    let mut rig = Rig::detached();
    rig.detach(&Win::Mixer);
    // Detached without focus, its OS window leaves the main window focused.
    assert_eq!(rig.focused(), Some(Win::PianoRoll));
    assert!(!rig.native(&Win::Mixer).focused);
    // The musician clicks into it, and back into the main window, where
    // the window on top has focus.
    rig.os_focus(Some(&Win::Mixer));
    assert_eq!(rig.shown.focused, Some(Win::Mixer));
    rig.os_focus(None);
    assert_eq!(rig.shown.focused, Some(Win::PianoRoll));
    // F9 there raises the Mixer, and its OS window takes focus.
    rig.key(Key::F9);
    assert_eq!(rig.focused(), Some(Win::Mixer));
    assert!(rig.native(&Win::Mixer).focused);
    assert_eq!(rig.os.borrow().main, Some(false));
    // F7 typed there gives the Piano roll focus, in the main window.
    rig.key_in(&Win::Mixer, Key::F7);
    assert_eq!(rig.focused(), Some(Win::PianoRoll));
    assert_eq!(rig.os.borrow().main, Some(true));
    assert!(!rig.native(&Win::Mixer).focused);
    // In another program, Philoop takes no focus.
    rig.os
        .borrow_mut()
        .focus(ViewportId::from_hash_of("another program"));
    rig.idle();
    rig.windows.raise(&Win::Mixer);
    rig.idle();
    assert_eq!(rig.focused(), Some(Win::Mixer));
    assert_eq!(rig.os.borrow().main, Some(false));
    assert!(!rig.native(&Win::Mixer).focused);
}

#[test]
fn files_dropped_on_a_window_reach_the_caller_with_it() {
    let mut rig = Rig::detached();
    rig.windows.open(&Win::Agent);
    rig.idle();
    rig.detach(&Win::Agent);
    let wav = DroppedFile {
        path: Some("kick.wav".into()),
        ..Default::default()
    };
    // On the detached Agent window, where the pointer is.
    rig.os
        .borrow_mut()
        .natives
        .get_mut(&Win::Agent.viewport())
        .unwrap()
        .files
        .push(wav.clone());
    rig.frame_in(&Win::Agent, vec![Event::PointerMoved(pos2(120., 300.))]);
    let [dropped] = &rig.shown.dropped[..] else {
        panic!("{:?}", rig.shown.dropped)
    };
    assert_eq!(dropped.win, Win::Agent);
    assert_eq!(dropped.files, std::slice::from_ref(&wav));
    assert_eq!(dropped.at, Some(pos2(120., 300.)));
    // On the Channel rack in the workspace.
    let rack = rig.rect(&Win::ChannelRack);
    rig.files.push(wav.clone());
    rig.frame(vec![Event::PointerMoved(rack.center())]);
    let [dropped] = &rig.shown.dropped[..] else {
        panic!("{:?}", rig.shown.dropped)
    };
    assert_eq!(dropped.win, Win::ChannelRack);
    assert_eq!(dropped.at, Some(rack.center()));
    // Off the windows, the main window keeps it.
    rig.files.push(wav);
    rig.frame(vec![Event::PointerMoved(pos2(300., 20.))]);
    assert!(rig.shown.dropped.is_empty());
}

#[test]
fn the_layout_round_trips_with_detached_windows() {
    let mut rig = Rig::detached();
    let detached = [Win::Mixer, Win::PianoRoll, Win::Playlist];
    for win in &detached {
        rig.detach(win);
    }
    rig.windows.maximize(&Win::PianoRoll);
    rig.windows.minimize(&Win::Mixer);
    rig.idle();
    // The musician put the Playlist on the second monitor.
    let playlist = rig.native(&Win::Playlist).rect.translate(vec2(1920., 0.));
    rig.os_does(&Win::Playlist, |n| n.rect = playlist);
    rig.idle();
    let json = serde_json::to_value(&rig.windows).unwrap();
    let saved = |win: &str| {
        json["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["win"] == win)
            .unwrap()
            .clone()
    };
    assert_eq!(
        saved("Playlist")["detached"]["rect"],
        serde_json::json!([
            playlist.min.x,
            playlist.min.y,
            playlist.max.x,
            playlist.max.y
        ])
    );
    assert!(saved("ChannelRack").get("detached").is_none());
    let natives: Vec<Native> = detached.iter().map(|w| rig.native(w)).collect();
    // Another OS makes each window again as it was.
    let copy = Rig::detached_with(serde_json::from_value(json.clone()).unwrap());
    assert_eq!(serde_json::to_value(&copy.windows).unwrap(), json);
    for (win, native) in detached.iter().zip(natives) {
        assert!(copy.windows.is_detached(win));
        assert_eq!(copy.windows.state(win), rig.windows.state(win));
        let made = copy.native(win);
        assert_eq!(made.rect, native.rect, "{win:?}");
        assert_eq!(made.maximized, native.maximized, "{win:?}");
    }
    // A detached rect that is not whole comes back in the workspace.
    let bad = serde_json::json!({"windows": [
        {"win": "Mixer", "open": true, "state": "Normal", "rect": [0.0, 0.5, 1.0, 1.0],
            "restore": "Normal", "bar": null,
            "detached": {"rect": [900.0, 500.0, 100.0, 800.0], "bar": null}}
    ]});
    let odd: Windows = serde_json::from_value(bad).unwrap();
    assert!(!odd.is_detached(&Win::Mixer));
}

#[test]
fn a_detached_window_whose_monitor_is_gone_comes_back_on_screen() {
    let layout = serde_json::json!({"windows": [
        {"win": "Mixer", "open": true, "state": "Normal", "rect": [0.003, 0.51, 0.997, 1.0],
            "restore": "Normal", "bar": null,
            "detached": {"rect": [4000.0, 200.0, 4800.0, 600.0], "bar": null}},
        {"win": "Playlist", "open": true, "state": "Normal", "rect": [0.3, 0.0, 0.997, 0.98],
            "restore": "Normal", "bar": null,
            "detached": {"rect": [2000.0, 100.0, 3000.0, 900.0], "bar": null}}
    ]});
    let mut windows: Windows = serde_json::from_value(layout).unwrap();
    // The Mixer was on a third monitor, which is gone.
    windows.screens = MONITORS.to_vec();
    let rig = Rig::detached_with(windows);
    let mixer = rig.native(&Win::Mixer).rect;
    assert!(
        rig.space.translate(ROOT_AT).contains_rect(mixer),
        "{mixer:?}"
    );
    assert_eq!(mixer.size(), vec2(800., 400.));
    // A window on a monitor still there stays put.
    assert_eq!(
        rig.native(&Win::Playlist).rect,
        Rect::from_min_max(pos2(2000., 100.), pos2(3000., 900.))
    );
    // It saves where it came back.
    let json = serde_json::to_value(&rig.windows).unwrap();
    let saved = json["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["win"] == "Mixer")
        .unwrap()["detached"]["rect"]
        .clone();
    assert_eq!(
        saved,
        serde_json::json!([mixer.min.x, mixer.min.y, mixer.max.x, mixer.max.y])
    );
}

#[test]
fn into_workspace_puts_every_detached_window_back_inside() {
    let mut rig = Rig::detached();
    let detached = [Win::Mixer, Win::Playlist, Win::PianoRoll];
    for win in &detached {
        rig.detach(win);
    }
    // One went to the second monitor, and one is maximized.
    let far = rig.native(&Win::Playlist).rect.translate(vec2(1920., 0.));
    rig.os_does(&Win::Playlist, |n| n.rect = far);
    rig.windows.maximize(&Win::PianoRoll);
    rig.idle();
    rig.windows.arrange_into_workspace();
    // Egui raises the three a frame each.
    rig.idle();
    rig.idle();
    rig.idle();
    for win in &detached {
        assert!(!rig.windows.is_detached(win));
        assert!(!rig.has_native(win));
        assert!(rig.space.contains_rect(rig.rect(win)), "{win:?}");
    }
    assert_eq!(rig.rect(&Win::Playlist).right(), rig.space.right());
    assert_eq!(rig.windows.state(&Win::PianoRoll), Some(State::Maximized));
    assert_eq!(rig.rect(&Win::PianoRoll), rig.space);
    assert_eq!(rig.stack().len(), 5);
}

#[test]
fn without_viewports_a_detached_window_stays_in_the_workspace() {
    // Egui embeds viewports by default, as where a backend has none.
    let mut rig = Rig::new();
    let mixer = rig.rect(&Win::Mixer);
    rig.click(pos2(mixer.left() + 40., mixer.bottom() - 40.));
    rig.click(rig.title(&Win::Mixer, 17.));
    let item = rig.detached_item();
    rig.click(item);
    assert!(rig.windows.is_detached(&Win::Mixer));
    let output = rig.frame(vec![]);
    assert_eq!(output.viewport_output.len(), 1);
    assert_eq!(rig.rect(&Win::Mixer), mixer);
    assert_eq!(rig.stack().last(), Some(&Win::Mixer));
    // It moves and hides as any window in the workspace. Alt keeps its
    // left edge from snapping to the workspace's.
    let at = rig.title(&Win::Mixer, 300.);
    rig.modifiers = Modifiers::ALT;
    rig.drag(at, at - vec2(0., 50.));
    rig.modifiers = Modifiers::NONE;
    let moved = mixer.translate(vec2(0., -50.));
    assert_eq!(rig.rect(&Win::Mixer), moved);
    rig.key(Key::F9);
    assert!(!rig.windows.is_visible(&Win::Mixer));
    rig.key(Key::F9);
    assert_eq!(rig.rect(&Win::Mixer), moved);
    // Unchecked, it stays where it is.
    rig.click(rig.title(&Win::Mixer, 17.));
    let item = rig.detached_item();
    rig.click(item);
    assert!(!rig.windows.is_detached(&Win::Mixer));
    assert_eq!(rig.rect(&Win::Mixer), moved);
    // Without a renderer, egui embeds the viewport too.
    let mut bare = Rig::new();
    bare.ctx.set_embed_viewports(false);
    let mixer = bare.rect(&Win::Mixer);
    bare.windows.detach(&Win::Mixer);
    bare.idle();
    bare.idle();
    assert!(bare.stack().contains(&Win::Mixer));
    assert_eq!(bare.rect(&Win::Mixer), mixer);
}
