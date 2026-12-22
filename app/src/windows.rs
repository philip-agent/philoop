//! The main window's keys reach [`Windows::keys`] through
//! `raw_input_hook`, which a detached window's never pass. `show` reads
//! those in the window's own pass instead: the window keys work there as
//! in the main window, and the rest come back in [`Shown::keys`] for the
//! caller's global shortcuts, such as Space and Ctrl+Z. A text field with
//! focus keeps its keys in either. The window whose OS window has keyboard
//! focus is the focused window. Files dropped on a window come back in
//! [`Shown::dropped`] with the window.
use crate::style::*;
use eframe::egui::*;
use egui_phosphor::regular as ph;
use serde::{Deserialize, Serialize};

pub(crate) const BAR: f32 = 26.;
const SNAP: f32 = 8.;
const MINI: f32 = 240.;
const EDGE: f32 = 5.;
const CORNER: f32 = 10.;
/// Seconds an OS window may take to reach a shape Philoop asked for
/// before what it reports counts again.
const SETTLE: f64 = 0.5;
const LONGEST: f32 = 16384.;
const UNIT: Rect = Rect {
    min: Pos2::ZERO,
    max: pos2(1., 1.),
};
const SHADOW: Shadow = Shadow {
    offset: [0, 3],
    blur: 12,
    spread: 0,
    color: Color32::from_black_alpha(100),
};
const GRABS: [Grab; 9] = [
    Grab::Move,
    Grab::Size(-1, 0),
    Grab::Size(1, 0),
    Grab::Size(0, -1),
    Grab::Size(0, 1),
    Grab::Size(-1, -1),
    Grab::Size(1, -1),
    Grab::Size(-1, 1),
    Grab::Size(1, 1),
];

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Win {
    Instrument(String),
    Effect(String),
}

impl Win {
    fn name(&self) -> &str {
        match self {
            Win::Instrument(name) | Win::Effect(name) => name,
        }
    }
    fn home(&self) -> Rect {
        let [l, t, r, b] = match self {
            Win::Instrument(_) => [0.35, 0.13, 0.85, 0.6],
            Win::Effect(_) => [0.40, 0.16, 0.86, 0.58],
        };
        Rect::from_min_max(pos2(l, t), pos2(r, b))
    }
    fn min_size(&self) -> Vec2 {
        vec2(240., 120.)
    }
    fn layer(&self) -> LayerId {
        LayerId::new(Order::Middle, Id::new(("window", self)))
    }
    pub(crate) fn viewport(&self) -> ViewportId {
        ViewportId::from_hash_of(("philoop-window", self))
    }
    /// The title of its own OS window. Philoop finds the window by it, so
    /// no two are the same: an instrument's or effect's says so.
    fn os_title(&self) -> String {
        match self {
            Win::Instrument(name) => format!("{name} - Instrument - Philoop"),
            Win::Effect(name) => format!("{name} - Effect - Philoop"),
        }
    }
    fn menu(&self) -> Id {
        Id::new(("window-menu", self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Normal,
    Minimized,
    Maximized,
}

#[derive(Clone, Debug)]
struct Place {
    win: Win,
    open: bool,
    state: State,
    rect: Rect,
    restore: State,
    bar: Option<Pos2>,
    detached: Option<Detached>,
}

#[derive(Clone, Debug)]
struct Detached {
    screen: Rect,
    bar: Option<Pos2>,
    /// The builder its OS window was made with. Egui moves or remakes a
    /// window whose builder changes, so this one stays.
    built: Option<ViewportBuilder>,
    pass: Option<u64>,
    asked: Option<(State, Extent)>,
    since: Option<f64>,
    live: Option<Rect>,
    focused: bool,
    owned: bool,
    moving: bool,
    embedded: bool,
}

impl Detached {
    fn new(screen: Rect, bar: Option<Pos2>) -> Self {
        Self {
            screen,
            bar,
            built: None,
            pass: None,
            asked: None,
            since: None,
            live: None,
            focused: false,
            owned: false,
            moving: false,
            embedded: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Extent {
    At(Rect),
    Maximized,
}

fn extent(state: State, d: &Detached) -> Extent {
    match state {
        State::Normal => Extent::At(d.screen),
        State::Maximized => Extent::Maximized,
        State::Minimized => {
            let corner = d.bar.unwrap_or(d.screen.right_top());
            Extent::At(Rect::from_min_size(
                corner - vec2(MINI, 0.),
                vec2(MINI, BAR),
            ))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Grab {
    Move,
    Size(i8, i8),
}

#[derive(Clone, Debug)]
struct Gesture {
    win: Win,
    grab: Grab,
    from: Rect,
    press: Pos2,
}

#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub focused: Option<Win>,
    pub menu: Option<(Win, Rect)>,
    pub changed: bool,
    pub keys: Vec<Event>,
    pub dropped: Vec<Dropped>,
}

#[derive(Clone, Debug)]
pub struct Dropped {
    pub win: Win,
    pub files: Vec<DroppedFile>,
    pub at: Option<Pos2>,
}

pub struct TitleBar {
    ui: Ui,
    x: f32,
    end: f32,
    tools: usize,
    title: String,
    focused: bool,
    minimized: bool,
    menu: Option<Response>,
    popup: Id,
    detached: Option<bool>,
    toggled: bool,
}

impl TitleBar {
    pub(crate) fn pane(
        parent: &mut Ui,
        name: &str,
        r: Rect,
        left: f32,
        focused: bool,
        content: impl FnOnce(&mut Ui, &mut TitleBar),
    ) {
        let mut ui = parent.new_child(UiBuilder::new().id_salt(name).max_rect(r));
        ui.set_clip_rect(r);
        let p = ui.painter().clone();
        let header = Rect::from_min_max(pos2(left, r.top()), pos2(r.right(), r.top() + BAR));
        p.block(header, 0, if focused { rgb(0x37393f) } else { HEADER });
        let ink = if focused { WHITE } else { QUIET };
        let arrow = Rect::from_center_size(header.left_center() + vec2(17., 0.), vec2(20., 20.));
        let opener = menu_arrow(&ui, arrow, ui.id(), ink, &format!("{name} menu"));
        let popup = ui.id().with("pane-menu");
        if opener.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup));
        }
        let mut title = TitleBar {
            ui: ui.new_child(UiBuilder::new().id_salt("bar").max_rect(header)),
            x: arrow.right() + 4.,
            end: r.right() - 4.,
            tools: 0,
            title: name.to_owned(),
            focused,
            minimized: false,
            menu: ui.memory(|m| m.is_popup_open(popup)).then_some(opener),
            popup,
            detached: None,
            toggled: false,
        };
        let body = Rect::from_min_max(pos2(r.left(), header.bottom() + 1.), r.max);
        p.block(body, 0, PANEL);
        let mut inner = ui.new_child(UiBuilder::new().id_salt("body").max_rect(body));
        inner.set_clip_rect(body);
        content(&mut inner, &mut title);
        let text = Rect::from_min_max(pos2(title.x + 4., header.top()), header.max);
        if text.is_positive() {
            p.with_clip_rect(text).label(
                text.left_center(),
                Align2::LEFT_CENTER,
                &title.title,
                13.,
                ink,
            );
        }
    }

    pub fn title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }
    pub fn tool(&mut self, glyph: &str, tip: &str, active: bool) -> Response {
        let at = pos2(self.x + 11., self.ui.max_rect().center().y);
        let r = Rect::from_center_size(at, vec2(22., 20.));
        self.tools += 1;
        let id = self.ui.id().with(("tool", self.tools));
        if self.minimized || r.right() > self.end {
            return self.ui.interact(Rect::NOTHING, id, Sense::hover());
        }
        self.x += 24.;
        let response = self
            .ui
            .interact(r, id, Sense::CLICK | Sense::DRAG)
            .on_hover_text(tip);
        let p = self.ui.painter();
        if active {
            p.block(r, 4, rgb(0x49312b));
        } else if response.hovered() {
            p.block(r, 4, LINE);
        }
        p.label(
            at,
            Align2::CENTER_CENTER,
            glyph,
            15.,
            if active { ACCENT } else { rgb(0xd5d5db) },
        );
        response
    }
    pub fn custom<R>(&mut self, width: f32, add: impl FnOnce(&mut Ui, Rect) -> R) -> Option<R> {
        let r = Rect::from_min_size(
            pos2(self.x, self.ui.max_rect().center().y - 10.),
            vec2(width, 20.),
        );
        self.tools += 1;
        if self.minimized || r.right() > self.end {
            return None;
        }
        self.x += width + 4.;
        Some(add(&mut self.ui, r))
    }
    pub fn focused(&self) -> bool {
        self.focused
    }
    pub fn minimized(&self) -> bool {
        self.minimized
    }
    pub fn menu<R>(&mut self, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let arrow = self.menu.take()?;
        let detached = self.detached;
        let mut toggled = false;
        let inner = popup_below_widget(
            &self.ui,
            self.popup,
            &arrow,
            PopupCloseBehavior::CloseOnClick,
            |ui| {
                let s = ui.spacing_mut();
                s.interact_size.y = 22.;
                s.item_spacing.y = 0.;
                s.button_padding = vec2(8., 2.);
                ui.set_min_width(150.);
                let top = ui.next_widget_position();
                let inner = add(ui);
                if let Some(detached) = detached {
                    if ui.next_widget_position() != top {
                        ui.separator();
                    }
                    toggled = detached_check(ui, detached).clicked();
                }
                inner
            },
        );
        self.toggled |= toggled;
        inner
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "Layout", into = "Layout")]
pub struct Windows {
    list: Vec<Place>,
    blurred: bool,
    pub paused: bool,
    space: Rect,
    gesture: Option<Gesture>,
    dirty: bool,
    origin: Vec2,
    embed: bool,
    screens: Vec<Rect>,
    os: Option<ViewportId>,
    synced: Option<Win>,
    title: String,
}

impl Default for Windows {
    fn default() -> Self {
        Self {
            list: vec![],
            blurred: false,
            paused: false,
            space: Rect::ZERO,
            gesture: None,
            dirty: false,
            origin: Vec2::ZERO,
            embed: false,
            screens: vec![],
            os: None,
            synced: None,
            title: String::new(),
        }
    }
}

impl Windows {
    fn index(&self, win: &Win) -> Option<usize> {
        self.list.iter().position(|p| p.win == *win)
    }
    fn place(&self, win: &Win) -> Option<&Place> {
        self.list.iter().find(|p| p.win == *win)
    }
    fn place_mut(&mut self, win: &Win) -> Option<&mut Place> {
        self.list.iter_mut().find(|p| p.win == *win)
    }
    fn floats(&self, p: &Place) -> bool {
        p.detached
            .as_ref()
            .is_some_and(|d| !self.embed && !d.embedded)
    }
    fn in_workspace(&self) -> Vec<Win> {
        self.list
            .iter()
            .filter(|p| p.open && !self.floats(p))
            .map(|p| p.win.clone())
            .collect()
    }
    fn floating(&self) -> Vec<Win> {
        self.list
            .iter()
            .filter(|p| p.open && self.floats(p))
            .map(|p| p.win.clone())
            .collect()
    }

    pub fn is_visible(&self, win: &Win) -> bool {
        self.place(win).is_some_and(|p| p.open)
    }
    pub fn at(&self, ctx: &Context, pos: Pos2) -> Option<Win> {
        let layer = ctx.layer_id_at(pos)?;
        self.list
            .iter()
            .find(|p| p.open && !self.floats(p) && p.win.layer() == layer)
            .map(|p| p.win.clone())
    }
    pub fn blur(&mut self) {
        self.blurred = true;
    }
    pub fn focused(&self) -> Option<&Win> {
        if self.blurred {
            None
        } else {
            self.front()
        }
    }
    pub fn front(&self) -> Option<&Win> {
        self.list.iter().rev().find(|p| p.open).map(|p| &p.win)
    }
    pub fn state(&self, win: &Win) -> Option<State> {
        self.place(win).map(|p| p.state)
    }
    pub fn instruments(&self) -> Vec<Win> {
        self.list
            .iter()
            .filter(|p| matches!(p.win, Win::Instrument(_)))
            .map(|p| p.win.clone())
            .collect()
    }
    pub fn effects(&self) -> Vec<Win> {
        self.list
            .iter()
            .filter(|p| matches!(p.win, Win::Effect(_)))
            .map(|p| p.win.clone())
            .collect()
    }
    pub fn is_detached(&self, win: &Win) -> bool {
        self.place(win).is_some_and(|p| p.detached.is_some())
    }
    pub fn rect(&self, win: &Win) -> Option<Rect> {
        let p = self.place(win)?;
        let space = self.space;
        if let Some(d) = p.detached.as_ref().filter(|_| self.floats(p)) {
            let r = match extent(p.state, d) {
                Extent::At(r) => r,
                Extent::Maximized => d.screen,
            };
            return Some(d.live.unwrap_or(r).translate(-self.origin));
        }
        let normal = fit(self.normal(p), win.min_size(), space);
        Some(match p.state {
            State::Normal => normal,
            State::Maximized => space,
            State::Minimized => {
                let corner = match (self.corner(p), p.restore) {
                    (Some(corner), _) => corner,
                    (None, State::Maximized) => space.right_top(),
                    _ => normal.right_top(),
                };
                inside(
                    Rect::from_min_size(corner - vec2(MINI, 0.), vec2(MINI, BAR)),
                    space,
                )
            }
        })
    }
    fn normal(&self, p: &Place) -> Rect {
        match &p.detached {
            Some(d) => d.screen.translate(-self.origin),
            None => px(p.rect, self.space),
        }
    }
    fn corner(&self, p: &Place) -> Option<Pos2> {
        match &p.detached {
            Some(d) => d.bar.map(|bar| bar - self.origin),
            None => p.bar.map(|bar| at(bar, self.space)),
        }
    }

    pub fn open(&mut self, win: &Win) {
        if self.index(win).is_none() {
            let n = self.list.len();
            let step = 0.02 * (n % 8) as f32;
            self.list.push(Place {
                win: win.clone(),
                open: false,
                state: State::Normal,
                rect: win.home().translate(vec2(step, step)),
                restore: State::Normal,
                bar: None,
                detached: None,
            });
        }
        if let Some(p) = self.list.iter_mut().find(|p| p.win == *win) {
            self.dirty |= !p.open;
            p.open = true;
        }
        self.raise(win);
    }
    pub fn close(&mut self, win: &Win) {
        if let Some(p) = self.list.iter_mut().find(|p| p.win == *win) {
            self.dirty |= p.open;
            p.open = false;
        }
        if self.gesture.as_ref().is_some_and(|g| g.win == *win) {
            self.gesture = None;
        }
    }
    pub fn close_all(&mut self) {
        for p in &mut self.list {
            self.dirty |= p.open;
            p.open = false;
        }
        self.gesture = None;
    }
    pub fn raise(&mut self, win: &Win) {
        self.blurred = false;
        if let Some(i) = self.index(win).filter(|i| i + 1 < self.list.len()) {
            let p = self.list.remove(i);
            self.list.push(p);
            self.dirty = true;
        }
    }
    pub fn minimize(&mut self, win: &Win) {
        let Some(p) = self.place_mut(win) else {
            return;
        };
        if p.state == State::Minimized {
            if p.restore == State::Normal {
                match &mut p.detached {
                    Some(d) => {
                        if let Some(bar) = d.bar {
                            d.screen = d.screen.translate(bar - d.screen.right_top());
                        }
                    }
                    None => {
                        if let Some(bar) = p.bar {
                            p.rect = inside(p.rect.translate(bar - p.rect.right_top()), UNIT);
                        }
                    }
                }
            }
            p.state = p.restore;
            if let Some(d) = &mut p.detached {
                d.bar = None;
            }
        } else {
            if let Some(d) = &mut p.detached {
                d.bar = d
                    .live
                    .filter(|_| p.state == State::Maximized)
                    .map(|r| r.right_top());
            }
            p.restore = p.state;
            p.state = State::Minimized;
        }
        p.bar = None;
        self.open(win);
        self.dirty = true;
    }
    pub fn detach(&mut self, win: &Win) {
        let (space, origin) = (self.space, self.origin);
        if self.is_detached(win) || !space.is_positive() {
            return;
        }
        let Some(shows) = self.rect(win) else {
            return;
        };
        let Some(p) = self.list.iter_mut().find(|p| p.win == *win) else {
            return;
        };
        let screen = match p.state {
            State::Normal => shows,
            State::Maximized => {
                p.state = State::Normal;
                shows
            }
            State::Minimized => {
                let normal = fit(px(p.rect, space), win.min_size(), space);
                normal.translate(shows.right_top() - normal.right_top())
            }
        };
        p.detached = Some(Detached::new(screen.translate(origin), None));
        p.bar = None;
        if self.gesture.as_ref().is_some_and(|g| g.win == *win) {
            self.gesture = None;
        }
        self.dirty = true;
    }
    pub fn attach(&mut self, win: &Win) {
        let (space, origin) = (self.space, self.origin);
        let Some(p) = self.list.iter_mut().find(|p| p.win == *win) else {
            return;
        };
        let Some(d) = p.detached.take() else {
            return;
        };
        if p.state == State::Maximized {
            p.state = State::Normal;
        }
        p.restore = State::Normal;
        if space.is_positive() {
            let normal = fit(d.screen.translate(-origin), win.min_size(), space);
            p.rect = frac(normal, space);
            p.bar = (p.state == State::Minimized).then(|| {
                let corner = d.bar.unwrap_or(d.screen.right_top()) - origin;
                let bar = inside(
                    Rect::from_min_size(corner - vec2(MINI, 0.), vec2(MINI, BAR)),
                    space,
                );
                unit(bar.right_top(), space)
            });
        }
        self.dirty = true;
    }
    fn flip(&mut self, win: &Win) {
        if self.is_detached(win) {
            self.attach(win)
        } else {
            self.detach(win)
        }
    }
    pub fn forget(&mut self, win: &Win) {
        if let Some(i) = self.index(win) {
            self.close(win);
            self.list.remove(i);
            self.dirty = true;
        }
    }
    pub fn keys(&mut self, ctx: &Context, input: &mut RawInput) {
        if self.paused || ctx.wants_keyboard_input() {
            return;
        }
        input.events.retain(|event| match *event {
            Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } if modifiers.is_none() => !self.key(key, !repeat),
            _ => true,
        });
    }
    fn key(&mut self, key: Key, act: bool) -> bool {
        if key == Key::Tab {
            return true;
        }
        if key != Key::F12 {
            return false;
        }
        if act {
            self.close_all();
        }
        true
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        space: Rect,
        mut content: impl FnMut(&Win, &mut Ui, &mut TitleBar),
    ) -> Shown {
        let space = Rect::from_min_max(space.min.round(), space.max.round());
        let mut shown = Shown::default();
        let main = ctx.input(|i| i.viewport().clone());
        if let Some(inner) = main.inner_rect {
            self.origin = inner.min.to_vec2();
        }
        if let Some(title) = main.title {
            self.title = title;
        }
        self.embed = ctx.embed_viewports();
        let typing = main.focused == Some(true);
        let away = main.focused == Some(false);
        if typing
            && self.os.is_some_and(|os| os != ViewportId::ROOT)
            && self
                .focused()
                .and_then(|w| self.place(w))
                .is_some_and(|p| self.floats(p))
        {
            if let Some(top) = self.in_workspace().pop() {
                self.raise(&top);
            } else {
                self.blur();
            }
        }
        if space.is_positive() {
            self.space = space;
            if self.paused {
                self.gesture = None;
            } else {
                self.press(ctx);
                for win in self.in_workspace() {
                    self.handle(ctx, &win, &mut shown);
                }
                self.drops(ctx, &mut shown);
            }
        }
        for win in self.floating() {
            self.float(ctx, &win, &mut content, &mut shown);
        }
        if space.is_positive() {
            if !self.paused {
                self.stack(ctx);
            }
            let focused = self.focused().cloned();
            for win in self.in_workspace() {
                let Some(r) = self.rect(&win) else {
                    continue;
                };
                if self.draw(
                    ctx,
                    &win,
                    r,
                    space,
                    focused.as_ref() == Some(&win),
                    &mut content,
                ) {
                    self.flip(&win);
                }
            }
        }
        self.follow(ctx, typing);
        let left = |p: &Place| match &p.detached {
            Some(d) if self.floats(p) => !d.focused,
            _ => away,
        };
        ctx.memory_mut(|m| {
            if self
                .list
                .iter()
                .any(|p| m.is_popup_open(p.win.menu()) && (!p.open || left(p)))
            {
                m.close_popup();
            }
        });
        shown.focused = self.focused().cloned();
        shown.changed = std::mem::take(&mut self.dirty);
        shown
    }

    fn press(&mut self, ctx: &Context) {
        if !ctx.input(|i| i.pointer.any_pressed()) {
            return;
        }
        let layer = ctx
            .pointer_interact_pos()
            .and_then(|at| ctx.layer_id_at(at));
        let win = self
            .list
            .iter()
            .find(|p| p.open && Some(p.win.layer()) == layer)
            .map(|p| p.win.clone());
        if let Some(win) = win {
            self.raise(&win);
        }
    }

    /// Brings egui's stacking to ours. Egui raises in its own order, so a
    /// few windows raised at once can take a frame each.
    fn stack(&self, ctx: &Context) {
        let ours: Vec<LayerId> = self.in_workspace().iter().map(Win::layer).collect();
        let mut kept = 0;
        ctx.memory(|m| {
            for layer in m.layer_ids() {
                if ours.get(kept) == Some(&layer) {
                    kept += 1;
                }
            }
        });
        for &layer in &ours[kept..] {
            ctx.move_to_top(layer);
        }
        if kept < ours.len() {
            ctx.request_repaint();
        }
    }

    fn handle(&mut self, ctx: &Context, win: &Win, shown: &mut Shown) {
        let id = win.layer().id;
        let clicked = |part: &str| ctx.read_response(id.with(part)).filter(Response::clicked);
        if clicked("close").is_some() {
            return self.close(win);
        }
        if let Some(arrow) = clicked("menu") {
            shown.menu = Some((win.clone(), arrow.rect));
            ctx.memory_mut(|m| m.toggle_popup(win.menu()));
        }
        if clicked("min").is_some() {
            self.minimize(win);
        }
        let read = |grab: Grab| ctx.read_response(id.with(grab));
        if read(Grab::Move).is_some_and(|r| r.double_clicked())
            && self.state(win) == Some(State::Minimized)
        {
            self.minimize(win);
        }
        let state = self.state(win);
        if self.place(win).is_some_and(|p| self.floats(p)) {
            for grab in GRABS {
                if !read(grab).is_some_and(|r| r.drag_started()) {
                    continue;
                }
                match grab {
                    Grab::Move if state != Some(State::Maximized) => {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag)
                    }
                    Grab::Size(sx, sy) if state == Some(State::Normal) => {
                        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction(sx, sy)))
                    }
                    _ => {}
                }
            }
            return;
        }
        let (press, to, alt) = ctx.input(|i| {
            (
                i.pointer.press_origin(),
                i.pointer.interact_pos(),
                i.modifiers.alt,
            )
        });
        for grab in GRABS {
            let Some(response) = read(grab) else {
                continue;
            };
            // EXTERNAL: The OS can maximize a detached plugin during a drag.
            let allowed = match grab {
                Grab::Move => state != Some(State::Maximized),
                Grab::Size(..) => state == Some(State::Normal),
            };
            if response.drag_started() && allowed {
                self.gesture = self.rect(win).zip(press).map(|(from, press)| Gesture {
                    win: win.clone(),
                    grab,
                    from,
                    press,
                });
            }
            let mine = allowed
                && self
                    .gesture
                    .as_ref()
                    .is_some_and(|g| g.win == *win && g.grab == grab);
            if let (true, Some(to)) = (mine && (response.dragged() || response.drag_stopped()), to)
            {
                self.drag(to, alt);
            }
        }
        if self
            .gesture
            .as_ref()
            .is_some_and(|g| g.win == *win && !read(g.grab).is_some_and(|r| r.dragged()))
        {
            self.gesture = None;
            self.dirty = true;
        }
    }

    fn drops(&self, ctx: &Context, shown: &mut Shown) {
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        if files.is_empty() {
            return;
        }
        let at = crate::drop_point(ctx);
        let layer = at.and_then(|at| ctx.layer_id_at(at));
        if let Some(p) = self
            .list
            .iter()
            .find(|p| p.open && Some(p.win.layer()) == layer)
        {
            shown.dropped.push(Dropped {
                win: p.win.clone(),
                files,
                at,
            });
        }
    }

    fn drag(&mut self, to: Pos2, alt: bool) {
        let Some(g) = self.gesture.clone() else {
            return;
        };
        let (space, origin) = (self.space, self.origin);
        let others: Vec<Rect> = self
            .list
            .iter()
            .filter(|p| p.open && p.win != g.win && !self.floats(p))
            .filter_map(|p| self.rect(&p.win))
            .collect();
        let snaps = |r: Rect| {
            if alt {
                Default::default()
            } else {
                lines(r, &others, space)
            }
        };
        let d = to - g.press;
        let Some(p) = self.list.iter_mut().find(|p| p.win == g.win) else {
            return;
        };
        match g.grab {
            Grab::Move => {
                let r = g.from.translate(d);
                let [xs, ys] = snaps(r);
                let r = r.translate(vec2(
                    pull(&[r.left(), r.right()], &xs),
                    pull(&[r.top(), r.bottom()], &ys),
                ));
                let r = inside(r, space);
                if p.state == State::Minimized {
                    match &mut p.detached {
                        Some(detached) => detached.bar = Some(r.right_top() + origin),
                        None => p.bar = Some(unit(r.right_top(), space)),
                    }
                } else {
                    set_normal(p, r, space, origin);
                }
            }
            Grab::Size(sx, sy) => {
                let min = g.win.min_size();
                let mut r = g.from;
                match sx {
                    -1 => r.min.x += d.x,
                    1 => r.max.x += d.x,
                    _ => {}
                }
                match sy {
                    -1 => r.min.y += d.y,
                    1 => r.max.y += d.y,
                    _ => {}
                }
                let [xs, ys] = snaps(r);
                match sx {
                    -1 => {
                        r.min.x = (r.min.x + pull(&[r.min.x], &xs))
                            .min(r.max.x - min.x)
                            .max(space.left())
                    }
                    1 => {
                        r.max.x = (r.max.x + pull(&[r.max.x], &xs))
                            .max(r.min.x + min.x)
                            .min(space.right())
                    }
                    _ => {}
                }
                match sy {
                    -1 => {
                        r.min.y = (r.min.y + pull(&[r.min.y], &ys))
                            .min(r.max.y - min.y)
                            .max(space.top())
                    }
                    1 => {
                        r.max.y = (r.max.y + pull(&[r.max.y], &ys))
                            .max(r.min.y + min.y)
                            .min(space.bottom())
                    }
                    _ => {}
                }
                set_normal(p, r, space, origin);
            }
        }
    }

    fn float(
        &mut self,
        ctx: &Context,
        win: &Win,
        content: &mut impl FnMut(&Win, &mut Ui, &mut TitleBar),
        shown: &mut Shown,
    ) {
        let pass = ctx.cumulative_pass_nr();
        // EXTERNAL: Egui closes a viewport left out of a pass, so this one is new.
        if self
            .place(win)
            .and_then(|p| p.detached.as_ref())
            .is_some_and(|d| d.pass.is_none_or(|n| n + 1 < pass))
        {
            self.make(ctx, win);
        }
        let Some(d) = self.place_mut(win).and_then(|p| p.detached.as_mut()) else {
            return;
        };
        d.pass = Some(pass);
        let Some(builder) = d.built.clone() else {
            return;
        };
        ctx.show_viewport_immediate(win.viewport(), builder, |ctx, class| {
            if class == ViewportClass::Embedded {
                if let Some(d) = self.place_mut(win).and_then(|p| p.detached.as_mut()) {
                    d.embedded = true;
                }
            } else {
                self.pass(ctx, win, content, shown);
                crate::controls::finish_frame(ctx);
            }
        });
    }

    fn make(&mut self, ctx: &Context, win: &Win) {
        if let Some(screens) = monitors(ctx.zoom_factor()) {
            self.screens = screens;
        }
        let workspace = self.space.translate(self.origin);
        let active = self.focused() == Some(win);
        let screens = &self.screens;
        let Some(p) = self.list.iter_mut().find(|p| p.win == *win) else {
            return;
        };
        let Some(d) = p.detached.as_mut() else {
            return;
        };
        let shows = match extent(p.state, d) {
            Extent::At(r) => r,
            Extent::Maximized => d.screen,
        };
        let gone = !screens.is_empty() && !screens.iter().any(|m| m.intersect(shows).is_positive());
        if gone && workspace.is_positive() {
            d.screen = inside(d.screen, workspace);
            d.bar = None;
            self.dirty = true;
        }
        let (r, min) = match extent(p.state, d) {
            Extent::At(r) if p.state == State::Minimized => (r, vec2(MINI, BAR)),
            Extent::At(r) => (r, win.min_size()),
            Extent::Maximized => (d.screen, win.min_size()),
        };
        d.built = Some(
            ViewportBuilder::default()
                .with_title(win.os_title())
                .with_decorations(false)
                .with_taskbar(false)
                .with_position(r.min)
                .with_inner_size(r.size())
                .with_min_inner_size(min)
                .with_maximized(p.state == State::Maximized)
                .with_active(active),
        );
        d.asked = Some((p.state, extent(p.state, d)));
        d.since = None;
        d.live = None;
        d.focused = false;
        d.owned = false;
        d.moving = false;
    }

    fn pass(
        &mut self,
        ctx: &Context,
        win: &Win,
        content: &mut impl FnMut(&Win, &mut Ui, &mut TitleBar),
        shown: &mut Shown,
    ) {
        let info = ctx.input(|i| i.viewport().clone());
        let now = ctx.input(|i| i.time);
        self.track(ctx, win, &info, now);
        let main = &self.title;
        if let Some(d) = self
            .list
            .iter_mut()
            .find(|p| p.win == *win)
            .and_then(|p| p.detached.as_mut())
            .filter(|d| !d.owned)
        {
            d.owned = own(&win.os_title(), main);
        }
        if info.close_requested() {
            self.close(win);
        }
        if !self.paused {
            if ctx.input(|i| i.pointer.any_pressed()) {
                self.raise(win);
            }
            self.typed(ctx, win, shown);
            self.handle(ctx, win, shown);
            let files = ctx.input(|i| i.raw.dropped_files.clone());
            if !files.is_empty() {
                shown.dropped.push(Dropped {
                    win: win.clone(),
                    files,
                    at: crate::drop_point(ctx),
                });
            }
        }
        self.reshape(ctx, win, now);
        let full = ctx.screen_rect();
        ctx.layer_painter(LayerId::background())
            .rect_filled(full, 0., BG);
        let Some(state) = self.state(win) else {
            return;
        };
        let r = if state == State::Minimized {
            Rect::from_min_size(full.min, vec2(full.width(), BAR))
        } else {
            full
        };
        let focused = self.focused() == Some(win);
        if self.draw(ctx, win, r, full, focused, content) {
            self.flip(win);
        }
    }

    fn track(&mut self, ctx: &Context, win: &Win, info: &ViewportInfo, now: f64) {
        let Some(p) = self.list.iter_mut().find(|p| p.win == *win) else {
            return;
        };
        let Some(d) = p.detached.as_mut() else {
            return;
        };
        let focused = info.focused == Some(true);
        let gained = focused && !d.focused;
        d.focused = focused;
        let maximized = info.maximized == Some(true);
        let live = info
            .outer_rect
            .zip(info.inner_rect)
            .map(|(outer, inner)| Rect::from_min_size(outer.min, inner.size()));
        let mut rested = false;
        if let Some((shaped, asked)) = d.asked.filter(|_| info.minimized != Some(true)) {
            let agrees = match (asked, live) {
                (Extent::Maximized, _) => maximized,
                (Extent::At(r), Some(live)) => !maximized && near(live, r),
                (Extent::At(_), None) => !maximized,
            };
            if agrees || d.since.is_none_or(|t| now - t > SETTLE) {
                d.since = None;
                d.live = live;
            }
            if d.since.is_none() && p.state == shaped {
                let before = (d.screen, d.bar, p.state);
                if maximized != (shaped == State::Maximized) {
                    // EXTERNAL: The OS maximized or restored it, as Windows does for
                    //   Win+Up and Win+Down.
                    p.state = if maximized {
                        State::Maximized
                    } else {
                        State::Normal
                    };
                }
                if let Some(live) = live.filter(|_| !maximized) {
                    match (p.state, p.restore) {
                        (State::Normal, _) => d.screen = live,
                        (State::Minimized, State::Normal) => {
                            d.screen = d.screen.translate(live.right_top() - d.screen.right_top())
                        }
                        (State::Minimized, _) => d.bar = Some(live.right_top()),
                        (State::Maximized, _) => {}
                    }
                }
                d.asked = Some((p.state, extent(p.state, d)));
                if (d.screen, d.bar, p.state) != before {
                    d.moving = true;
                } else if d.moving {
                    d.moving = false;
                    rested = true;
                }
            }
        }
        if d.moving {
            ctx.request_repaint();
        }
        self.dirty |= rested;
        if gained {
            self.raise(win);
        }
    }

    /// Takes the window keys out of a detached window's input, as `keys`
    /// does for the main window's, and passes its other keys to the
    /// caller. Egui saw a Tab before this could take it, so its focus move
    /// goes to a widget that is not there.
    fn typed(&mut self, ctx: &Context, win: &Win, shown: &mut Shown) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let mut tab = false;
        let events = ctx.input(|i| i.events.clone());
        let mut kept = Vec::with_capacity(events.len());
        for event in events {
            if let Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            {
                if modifiers.is_none() && self.key(key, !repeat) {
                    tab |= key == Key::Tab;
                    continue;
                }
            }
            if matches!(
                event,
                Event::Key { .. } | Event::Copy | Event::Cut | Event::Paste(_)
            ) {
                shown.keys.push(event.clone());
            }
            kept.push(event);
        }
        ctx.input_mut(|i| i.events = kept);
        if tab {
            let nobody = Id::new(("tab", win));
            ctx.memory_mut(|m| {
                m.interested_in_focus(nobody, win.layer());
                m.surrender_focus(nobody);
            });
        }
    }

    fn reshape(&mut self, ctx: &Context, win: &Win, now: f64) {
        let Some(p) = self.place_mut(win) else {
            return;
        };
        let state = p.state;
        let Some(d) = p.detached.as_mut() else {
            return;
        };
        let want = extent(state, d);
        if d.asked == Some((state, want)) {
            return;
        }
        match want {
            Extent::Maximized => ctx.send_viewport_cmd(ViewportCommand::Maximized(true)),
            Extent::At(r) => {
                if matches!(d.asked, Some((_, Extent::Maximized))) {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                }
                let min = if state == State::Minimized {
                    vec2(MINI, BAR)
                } else {
                    win.min_size()
                };
                for command in [
                    ViewportCommand::MinInnerSize(min),
                    ViewportCommand::InnerSize(r.size()),
                    ViewportCommand::OuterPosition(r.min),
                ] {
                    ctx.send_viewport_cmd(command);
                }
            }
        }
        d.asked = Some((state, want));
        d.since = Some(now);
    }

    fn follow(&mut self, ctx: &Context, typing: bool) {
        let os = if typing {
            Some(ViewportId::ROOT)
        } else {
            self.list
                .iter()
                .find(|p| {
                    p.open && self.floats(p) && p.detached.as_ref().is_some_and(|d| d.focused)
                })
                .map(|p| p.win.viewport())
        };
        let focus = self.focused().cloned();
        if focus != self.synced {
            if let Some(os) = os {
                let want = focus
                    .as_ref()
                    .filter(|w| self.place(w).is_some_and(|p| self.floats(p)))
                    .map_or(ViewportId::ROOT, Win::viewport);
                if want != os {
                    ctx.send_viewport_cmd_to(want, ViewportCommand::Focus);
                }
            }
            self.synced = focus;
        }
        self.os = os;
    }

    fn draw(
        &self,
        ctx: &Context,
        win: &Win,
        r: Rect,
        space: Rect,
        focused: bool,
        content: &mut impl FnMut(&Win, &mut Ui, &mut TitleBar),
    ) -> bool {
        let Some(state) = self.state(win) else {
            return false;
        };
        let id = win.layer().id;
        let live = !self.paused;
        let ink = if focused { WHITE } else { QUIET };
        let minimized = state == State::Minimized;
        let menu = ctx.memory(|m| m.is_popup_open(win.menu()));
        let detached = self.is_detached(win);
        let mut toggled = false;
        Area::new(id)
            .order(Order::Middle)
            .fixed_pos(r.min)
            .constrain(false)
            .fade_in(false)
            .sense(Sense::hover())
            .interactable(live)
            .enabled(live)
            .show(ctx, |ui| {
                ui.expand_to_include_rect(r);
                ui.painter()
                    .with_clip_rect(space)
                    .add(SHADOW.as_shape(r, 0.));
                let mut ui = ui.new_child(UiBuilder::new().id_salt("frame").max_rect(r));
                ui.set_clip_rect(r.intersect(space));
                let p = ui.painter().clone();
                let bar = Rect::from_min_size(r.min, vec2(r.width(), BAR));
                let y = bar.center().y;
                p.block(
                    bar,
                    0,
                    if focused {
                        rgb(0x37393f)
                    } else {
                        rgb(0x2a2b30)
                    },
                );
                let sense = if state == State::Maximized {
                    Sense::CLICK
                } else {
                    Sense::CLICK | Sense::DRAG
                };
                ui.interact(bar, id.with(Grab::Move), sense);
                let arrow = Rect::from_center_size(pos2(r.left() + 17., y), vec2(20., 20.));
                let opener = menu_arrow(&ui, arrow, id, ink, "Window menu");
                let buttons = [
                    ("close", ph::X, "Close"),
                    (
                        "min",
                        ph::MINUS,
                        if minimized { "Restore" } else { "Minimize" },
                    ),
                ];
                let mut x = r.right() - 18.;
                for (part, glyph, tip) in buttons {
                    let b = Rect::from_center_size(pos2(x, y), vec2(22., 20.));
                    let hot = chrome(&ui, b, id.with(part), tip).hovered();
                    p.label(
                        b.center(),
                        Align2::CENTER_CENTER,
                        glyph,
                        14.,
                        if hot { WHITE } else { ink },
                    );
                    x -= 24.;
                }
                let right = x + 12.;
                let mut title = TitleBar {
                    ui: ui.new_child(UiBuilder::new().id_salt("bar").max_rect(bar)),
                    x: arrow.right() + 4.,
                    end: right - 4.,
                    tools: 0,
                    title: win.name().into(),
                    focused,
                    minimized,
                    menu: menu.then_some(opener),
                    popup: win.menu(),
                    detached: Some(detached),
                    toggled: false,
                };
                let body = if minimized {
                    Rect::from_min_size(bar.left_bottom(), vec2(r.width(), 0.))
                } else {
                    p.block(
                        Rect::from_min_size(bar.left_bottom(), vec2(r.width(), 1.)),
                        0,
                        LINE,
                    );
                    let body =
                        Rect::from_min_max(bar.left_bottom() + vec2(1., 1.), r.max - vec2(1., 1.));
                    p.block(body, 0, PANEL);
                    body
                };
                let mut inner = UiBuilder::new().id_salt("body").max_rect(body);
                if minimized {
                    inner = inner.invisible();
                }
                let mut inner = ui.new_child(inner);
                inner.set_clip_rect(body.intersect(space));
                content(win, &mut inner, &mut title);
                title.menu(|_| ());
                toggled = title.toggled;
                let text = Rect::from_min_max(
                    pos2(title.x + 4., bar.top()),
                    pos2(right - 6., bar.bottom()),
                );
                p.with_clip_rect(text).label(
                    pos2(text.left(), y),
                    Align2::LEFT_CENTER,
                    &title.title,
                    13.,
                    ink,
                );
                p.outline(
                    r,
                    0,
                    if focused {
                        rgb(0x4b4d54)
                    } else {
                        rgb(0x37393f)
                    },
                );
                if state == State::Normal {
                    for grab in &GRABS[1..] {
                        grip(&ui, r, id, *grab);
                    }
                }
            });
        toggled
    }
}

fn set_normal(p: &mut Place, r: Rect, space: Rect, origin: Vec2) {
    match &mut p.detached {
        Some(d) => d.screen = r.translate(origin),
        None => p.rect = frac(r, space),
    }
}

fn detached_check(ui: &mut Ui, on: bool) -> Response {
    let mut on = on;
    let response = ui.checkbox(&mut on, "Detached");
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::new("detached-item"), response.rect));
    response
}

fn chrome(ui: &Ui, r: Rect, id: Id, tip: &str) -> Response {
    let response = ui
        .interact(r, id, Sense::CLICK | Sense::DRAG)
        .on_hover_text(tip);
    if response.hovered() {
        ui.painter().block(r, 4, LINE);
    }
    response
}

fn menu_arrow(ui: &Ui, arrow: Rect, id: Id, ink: Color32, tip: &str) -> Response {
    let opener = chrome(ui, arrow, id.with("menu"), tip);
    let hot = opener.hovered();
    let c = arrow.center();
    ui.painter().add(Shape::convex_polygon(
        vec![c + vec2(-3., -5.), c + vec2(4., 0.), c + vec2(-3., 5.)],
        if hot { WHITE } else { ink },
        Stroke::NONE,
    ));
    opener
}

/// A resize handle just inside an edge or a corner. Edges stop short of
/// the corners, since egui gives a tie to the thinner handle.
fn grip(ui: &Ui, r: Rect, id: Id, grab: Grab) {
    let Grab::Size(sx, sy) = grab else {
        return;
    };
    let depth = if sx != 0 && sy != 0 { CORNER } else { EDGE };
    let span = |lo: f32, hi: f32, side: i8| match side {
        -1 => Rangef::new(lo, lo + depth),
        1 => Rangef::new(hi - depth, hi),
        _ => Rangef::new(lo + CORNER, hi - CORNER),
    };
    let g = Rect::from_x_y_ranges(span(r.left(), r.right(), sx), span(r.top(), r.bottom(), sy));
    let response = ui.interact(g, id.with(grab), Sense::DRAG);
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(match (sx, sy) {
            (_, 0) => CursorIcon::ResizeHorizontal,
            (0, _) => CursorIcon::ResizeVertical,
            (a, b) if a == b => CursorIcon::ResizeNwSe,
            _ => CursorIcon::ResizeNeSw,
        });
    }
}

fn direction(sx: i8, sy: i8) -> ResizeDirection {
    match (sx, sy) {
        (-1, 0) => ResizeDirection::West,
        (1, 0) => ResizeDirection::East,
        (0, -1) => ResizeDirection::North,
        (0, 1) => ResizeDirection::South,
        (-1, -1) => ResizeDirection::NorthWest,
        (1, -1) => ResizeDirection::NorthEast,
        (-1, 1) => ResizeDirection::SouthWest,
        _ => ResizeDirection::SouthEast,
    }
}

fn lines(r: Rect, others: &[Rect], space: Rect) -> [Vec<f32>; 2] {
    let mut lines = [
        vec![space.left(), space.right()],
        vec![space.top(), space.bottom()],
    ];
    for o in others {
        if o.top() <= r.bottom() + SNAP && r.top() <= o.bottom() + SNAP {
            lines[0].extend([o.left(), o.right()]);
        }
        if o.left() <= r.right() + SNAP && r.left() <= o.right() + SNAP {
            lines[1].extend([o.top(), o.bottom()]);
        }
    }
    lines
}

fn pull(edges: &[f32], lines: &[f32]) -> f32 {
    let mut best = (SNAP, 0.);
    for e in edges {
        for l in lines {
            if (l - e).abs() <= best.0 {
                best = ((l - e).abs(), l - e);
            }
        }
    }
    best.1
}

fn inside(r: Rect, space: Rect) -> Rect {
    let size = r.size().min(space.size());
    Rect::from_min_size(r.min.min(space.max - size).max(space.min), size)
}

fn fit(r: Rect, min: Vec2, space: Rect) -> Rect {
    inside(Rect::from_min_size(r.min, r.size().max(min)), space)
}

fn near(a: Rect, b: Rect) -> bool {
    (a.min - b.min).length() < 2. && (a.max - b.max).length() < 2.
}

fn at(f: Pos2, space: Rect) -> Pos2 {
    (space.min + f.to_vec2() * space.size()).round()
}
fn px(f: Rect, space: Rect) -> Rect {
    Rect::from_min_max(at(f.min, space), at(f.max, space))
}
fn unit(p: Pos2, space: Rect) -> Pos2 {
    ((p - space.min) / space.size()).to_pos2()
}
fn frac(r: Rect, space: Rect) -> Rect {
    Rect::from_min_max(unit(r.min, space), unit(r.max, space))
}

/// Makes Philoop's main window own a detached window's OS window, as FL's
/// are: it stays above the main window and off the taskbar, and hides
/// while Philoop is minimized. Egui 0.31 cannot ask for an owner, so this
/// finds both windows among this thread's by title once the viewport's
/// window exists. True once owned.
#[cfg(all(windows, not(test)))]
fn own(title: &str, main: &str) -> bool {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GetWindowTextLengthW, GetWindowTextW, SetWindowLongPtrW, GWLP_HWNDPARENT,
    };
    type Search = [(Vec<u16>, HWND); 2];
    extern "system" fn each(hwnd: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `own` passes its search, which outlives the enumeration.
        let search = unsafe { &mut *(search as *mut Search) };
        // SAFETY: only reads the title of a window of this thread.
        let len = unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize;
        for (title, found) in search.iter_mut() {
            if found.is_null() && title.len() == len {
                let mut text = vec![0u16; len + 1];
                // SAFETY: writes at most `text.len()` characters, the
                //   terminating null included.
                let n = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
                if text[..n.max(0) as usize] == title[..] {
                    *found = hwnd;
                }
            }
        }
        1
    }
    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let mut search: Search = [
        (wide(title), std::ptr::null_mut()),
        (wide(main), std::ptr::null_mut()),
    ];
    // SAFETY: the callback reads titles and writes only to `search`, which
    //   lives through the call.
    unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(each),
            &mut search as *mut Search as LPARAM,
        )
    };
    let [(_, window), (_, owner)] = search;
    if window.is_null() || owner.is_null() {
        return false;
    }
    // SAFETY: both are live top-level windows of this thread. On a
    //   top-level window GWLP_HWNDPARENT sets the owner.
    unsafe { SetWindowLongPtrW(window, GWLP_HWNDPARENT, owner as _) };
    true
}

#[cfg(not(all(windows, not(test))))]
fn own(_: &str, _: &str) -> bool {
    true
}

#[cfg(all(windows, not(test)))]
fn monitors(zoom: f32) -> Option<Vec<Rect>> {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
        // SAFETY: `monitors` passes its list, which outlives the
        //   enumeration.
        let found = unsafe { &mut *(found as *mut Vec<(RECT, u32)>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dpi, mut _y) = (96, 96);
        // SAFETY: both write only to what they are given. A failed DPI
        //   leaves 96.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut _y) };
            found.push((info.rcMonitor, dpi));
        }
        1
    }
    let mut found: Vec<(RECT, u32)> = vec![];
    // SAFETY: the callback writes only to `found`, which lives through the
    //   call.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(each),
            &mut found as *mut Vec<(RECT, u32)> as LPARAM,
        )
    };
    let rects: Vec<Rect> = found
        .into_iter()
        .map(|(r, dpi)| {
            let pixels = Rect::from_min_max(
                pos2(r.left as f32, r.top as f32),
                pos2(r.right as f32, r.bottom as f32),
            );
            pixels / (dpi.max(1) as f32 / 96. * zoom)
        })
        .collect();
    (!rects.is_empty()).then_some(rects)
}

#[cfg(not(all(windows, not(test))))]
fn monitors(_: f32) -> Option<Vec<Rect>> {
    None
}

#[derive(Serialize, Deserialize)]
struct Layout {
    windows: Vec<Saved>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    win: Win,
    open: bool,
    state: State,
    rect: [f32; 4],
    restore: State,
    bar: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detached: Option<Screen>,
}

#[derive(Serialize, Deserialize)]
struct Screen {
    rect: [f32; 4],
    bar: Option<[f32; 2]>,
}

impl From<Windows> for Layout {
    fn from(windows: Windows) -> Self {
        let windows = windows
            .list
            .into_iter()
            .map(|p| Saved {
                win: p.win,
                open: p.open,
                state: p.state,
                rect: [p.rect.min.x, p.rect.min.y, p.rect.max.x, p.rect.max.y],
                restore: p.restore,
                bar: p.bar.map(|b| [b.x, b.y]),
                detached: p.detached.map(|d| Screen {
                    rect: [
                        d.screen.min.x,
                        d.screen.min.y,
                        d.screen.max.x,
                        d.screen.max.y,
                    ],
                    bar: d.bar.map(|b| [b.x, b.y]),
                }),
            })
            .collect();
        Self { windows }
    }
}

impl From<Layout> for Windows {
    fn from(layout: Layout) -> Self {
        let clamp = |v: f32| if v.is_finite() { v.clamp(0., 1.) } else { 0. };
        let mut windows = Self::default();
        for s in layout.windows {
            if windows.index(&s.win).is_some() {
                continue;
            }
            let [l, t, r, b] = s.rect.map(clamp);
            let rect = if r > l && b > t {
                Rect::from_min_max(pos2(l, t), pos2(r, b))
            } else {
                s.win.home()
            };
            let detached = s.detached.and_then(|d| {
                let [l, t, r, b] = d.rect;
                let point =
                    |[x, y]: [f32; 2]| (x.is_finite() && y.is_finite()).then_some(pos2(x, y));
                (d.rect.iter().all(|v| v.is_finite()) && r > l && b > t).then(|| {
                    let size = vec2(r - l, b - t).min(Vec2::splat(LONGEST));
                    Detached::new(Rect::from_min_size(pos2(l, t), size), d.bar.and_then(point))
                })
            });
            let state = if s.state == State::Maximized && detached.is_none() {
                State::Normal
            } else {
                s.state
            };
            let restore = if s.restore == State::Maximized && detached.is_some() {
                State::Maximized
            } else {
                State::Normal
            };
            windows.list.push(Place {
                open: s.open,
                state,
                rect,
                restore,
                bar: s.bar.map(|[x, y]| pos2(clamp(x), clamp(y))),
                detached,
                win: s.win,
            });
        }
        windows
    }
}

#[cfg(test)]
mod tests;
