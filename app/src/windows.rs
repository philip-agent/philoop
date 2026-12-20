//! Floating editor windows in the workspace under the toolbar, as in FL
//! Studio. Each window is an egui area, so egui stacks and hit-tests them
//! as drawn. The top open window has focus.
//!
//! As in FL, any window can be detached from its menu. It gets its own OS
//! window where it showed on screen, for the musician to move to another
//! monitor, maximize there or put back. That window is an egui immediate
//! viewport with the same title bar, filled by the same content callback,
//! so window code never asks where it is. On Windows the main window owns
//! it: it stays above the main window and off the taskbar, and hides while
//! Philoop is minimized. Elsewhere it is an ordinary top-level window.
//! Where egui embeds viewports, a detached window stays in the workspace.
//!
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

/// The height of a title bar.
const BAR: f32 = 26.;
/// Edges this close snap together.
const SNAP: f32 = 8.;
/// The width of a minimized window.
const MINI: f32 = 240.;
/// How far in from the border an edge or a corner resizes.
const EDGE: f32 = 5.;
const CORNER: f32 = 10.;
/// Seconds an OS window may take to reach a shape Philoop asked for
/// before what it reports counts again.
const SETTLE: f64 = 0.5;
/// The longest side a saved detached window comes back with, in points.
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
/// The title bar, then each edge and each corner.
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
    Playlist,
    ChannelRack,
    PianoRoll,
    Mixer,
    /// One channel's settings, by channel.
    Channel(String),
    /// One mixer effect's plugin window, by effect id.
    Effect(String),
}

impl Win {
    fn name(&self) -> &str {
        match self {
            Win::Playlist => "Playlist",
            Win::ChannelRack => "Channel rack",
            Win::PianoRoll => "Piano roll",
            Win::Mixer => "Mixer",
            Win::Channel(name) | Win::Effect(name) => name,
        }
    }
    /// Where the window first opens, as fractions of the workspace, which
    /// starts right of the browser. The four editors sit as in Philip's FL
    /// Studio.
    fn home(&self) -> Rect {
        let [l, t, r, b] = match self {
            Win::ChannelRack => [0.003, 0., 0.335, 0.12],
            Win::Mixer => [0.003, 0.51, 0.997, 1.],
            Win::Playlist => [0.345, 0., 0.997, 0.98],
            Win::PianoRoll => [0.42, 0.1, 0.95, 0.89],
            Win::Channel(_) => [0.35, 0.13, 0.85, 0.6],
            Win::Effect(_) => [0.40, 0.16, 0.86, 0.58],
        };
        Rect::from_min_max(pos2(l, t), pos2(r, b))
    }
    fn min_size(&self) -> Vec2 {
        match self {
            Win::ChannelRack => vec2(220., 70.),
            Win::Mixer => vec2(320., 140.),
            Win::Channel(_) | Win::Effect(_) => vec2(240., 120.),
            _ => vec2(300., 140.),
        }
    }
    /// The Channel rack has only a close button. A channel's settings
    /// window has no maximize, like FL's plugin windows.
    fn minimizes(&self) -> bool {
        *self != Win::ChannelRack
    }
    fn maximizes(&self) -> bool {
        !matches!(self, Win::ChannelRack | Win::Channel(_) | Win::Effect(_))
    }
    fn layer(&self) -> LayerId {
        LayerId::new(Order::Middle, Id::new(("window", self)))
    }
    /// The viewport of its own OS window, while detached.
    pub(crate) fn viewport(&self) -> ViewportId {
        ViewportId::from_hash_of(("philoop-window", self))
    }
    /// The title of its own OS window. Philoop finds the window by it, so
    /// no two are the same: a channel's or effect's says so.
    fn os_title(&self) -> String {
        match self {
            Win::Channel(name) => format!("{name} - Channel - Philoop"),
            Win::Effect(name) => format!("{name} - Effect - Philoop"),
            win => format!("{} - Philoop", win.name()),
        }
    }
    /// Its window menu.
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
    /// Where the window sits when neither minimized nor maximized, as
    /// fractions of the workspace.
    rect: Rect,
    /// What a minimized window restores to.
    restore: State,
    /// The top-right corner of a minimized window the musician moved, as
    /// fractions of the workspace.
    bar: Option<Pos2>,
    /// Its own OS window, while detached. Its rects stand in for `rect`
    /// and `bar`.
    detached: Option<Detached>,
}

/// A detached window's own OS window. Rects are on screen, in points as
/// egui reports them.
#[derive(Clone, Debug)]
struct Detached {
    /// Where it sits when neither minimized nor maximized.
    screen: Rect,
    /// The top-right corner of its minimized title bar, when moved, or
    /// minimized from maximized.
    bar: Option<Pos2>,
    // The rest is not saved.
    /// The builder its OS window was made with. Egui moves or remakes a
    /// window whose builder changes, so this one stays.
    built: Option<ViewportBuilder>,
    /// The main window's pass it last showed in.
    pass: Option<u64>,
    /// The state its OS window was last shaped for and the extent asked
    /// of it, and when, until the OS agrees.
    asked: Option<(State, Extent)>,
    since: Option<f64>,
    /// Its OS window's rect, as last reported.
    live: Option<Rect>,
    /// Its OS window has keyboard focus.
    focused: bool,
    /// The main window owns its OS window.
    owned: bool,
    /// The OS moved or resized it this frame. It is saved once it rests.
    moving: bool,
    /// Egui embeds it in the main window, so it shows in the workspace.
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

/// Where a detached window's OS window is, or that it is maximized.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Extent {
    At(Rect),
    /// Filling its monitor but the taskbar, as the OS maximizes.
    Maximized,
}

/// Where a detached window's state puts its OS window. Minimized, it is a
/// title bar under the window's top-right corner.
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
    /// An edge or a corner, by direction from the center.
    Size(i8, i8),
}

#[derive(Clone, Debug)]
struct Gesture {
    win: Win,
    grab: Grab,
    from: Rect,
    press: Pos2,
}

/// What happened to the windows this frame.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub focused: Option<Win>,
    /// A window whose menu arrow was clicked, and the arrow, in the
    /// window's own viewport. Its menu opens under the arrow, filled by
    /// [`TitleBar::menu`].
    pub menu: Option<(Win, Rect)>,
    /// The layout changed and is worth saving.
    pub changed: bool,
    /// Keys typed into detached windows that are not window keys, in
    /// order, for the caller's global shortcuts. The main window's stay in
    /// its own input.
    pub keys: Vec<Event>,
    /// Files dropped on a window this frame.
    pub dropped: Vec<Dropped>,
}

/// Files dropped on a window.
#[derive(Clone, Debug)]
pub struct Dropped {
    pub win: Win,
    pub files: Vec<DroppedFile>,
    /// Where they landed, as the window's body is drawn, when known.
    pub at: Option<Pos2>,
}

/// The tool icons after a window's menu arrow, its title and its menu.
pub struct TitleBar {
    ui: Ui,
    x: f32,
    end: f32,
    tools: usize,
    title: String,
    focused: bool,
    minimized: bool,
    /// The menu arrow, while the window menu is open.
    menu: Option<Response>,
    popup: Id,
    detached: bool,
    /// The musician checked or unchecked Detached.
    toggled: bool,
}

impl TitleBar {
    /// The title with its context, as "Playlist - Arrangement › Pattern 1".
    pub fn title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }
    /// A tool icon after the earlier ones. A minimized window shows none.
    pub fn tool(&mut self, glyph: &str, tip: &str, active: bool) -> Response {
        let at = pos2(self.x + 11., self.ui.max_rect().center().y);
        let r = Rect::from_center_size(at, vec2(22., 20.));
        self.tools += 1;
        let id = self.ui.id().with(("tool", self.tools));
        if self.minimized || r.right() > self.end {
            return self.ui.interact(Rect::NOTHING, id, Sense::hover());
        }
        self.x += 24.;
        // Drags too, so they never move the window.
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
    /// A custom widget slot in the title bar (e.g. swing knob, pattern length,
    /// note color swatch). A minimized window skips it.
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
    /// Fills the window menu under its arrow while it is open, in the
    /// window's own viewport, and ends it with FL's Detached checkbox. A
    /// window whose content adds nothing gets the checkbox alone.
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
                // FL's menus have short rows, as the main menu's.
                let s = ui.spacing_mut();
                s.interact_size.y = 22.;
                s.item_spacing.y = 0.;
                s.button_padding = vec2(8., 2.);
                ui.set_min_width(150.);
                let top = ui.next_widget_position();
                let inner = add(ui);
                if ui.next_widget_position() != top {
                    ui.separator();
                }
                toggled = detached_check(ui, detached).clicked();
                inner
            },
        );
        self.toggled |= toggled;
        inner
    }
}

/// The editor windows, back to front, and how each sits in the workspace
/// or on screen.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "Layout", into = "Layout")]
pub struct Windows {
    list: Vec<Place>,
    /// While a dialog is open the windows ignore keys and the pointer.
    pub paused: bool,
    space: Rect,
    gesture: Option<Gesture>,
    dirty: bool,
    /// The main window's inner top-left on screen, which takes the
    /// workspace's points to the screen's.
    origin: Vec2,
    /// Egui embeds viewports, so detached windows show in the workspace.
    embed: bool,
    /// The monitors' rects on screen, as last asked.
    screens: Vec<Rect>,
    /// The OS window of Philoop's with keyboard focus, if one has it.
    os: Option<ViewportId>,
    /// The focused window when the OS last agreed.
    synced: Option<Win>,
    /// The main window's title, which tells it from the others.
    title: String,
}

impl Default for Windows {
    /// Every window open, back to front, and the Piano roll in front with
    /// focus.
    fn default() -> Self {
        let list = [
            (Win::Mixer, true),
            (Win::Playlist, true),
            (Win::ChannelRack, true),
            (Win::PianoRoll, true),
        ]
        .map(|(win, open)| Place {
            rect: win.home(),
            win,
            open,
            state: State::Normal,
            restore: State::Normal,
            bar: None,
            detached: None,
        });
        Self {
            list: list.to_vec(),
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
    fn opened(&self) -> Vec<Win> {
        self.list
            .iter()
            .filter(|p| p.open)
            .map(|p| p.win.clone())
            .collect()
    }
    /// Whether egui shows the window in its own OS window.
    fn floats(&self, p: &Place) -> bool {
        p.detached
            .as_ref()
            .is_some_and(|d| !self.embed && !d.embedded)
    }
    /// The open windows in the workspace, back to front.
    fn in_workspace(&self) -> Vec<Win> {
        self.list
            .iter()
            .filter(|p| p.open && !self.floats(p))
            .map(|p| p.win.clone())
            .collect()
    }
    /// The open windows in their own OS windows, back to front.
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
    /// The open window in the workspace at a point, as drawn last, for
    /// what the browser drops there.
    pub fn at(&self, ctx: &Context, pos: Pos2) -> Option<Win> {
        let layer = ctx.layer_id_at(pos)?;
        self.list
            .iter()
            .find(|p| p.open && !self.floats(p) && p.win.layer() == layer)
            .map(|p| p.win.clone())
    }
    pub fn focused(&self) -> Option<&Win> {
        self.list.iter().rev().find(|p| p.open).map(|p| &p.win)
    }
    pub fn state(&self, win: &Win) -> Option<State> {
        self.place(win).map(|p| p.state)
    }
    /// The channel settings windows known, open or not.
    pub fn channels(&self) -> Vec<Win> {
        self.list
            .iter()
            .filter(|p| matches!(p.win, Win::Channel(_)))
            .map(|p| p.win.clone())
            .collect()
    }
    /// The floating mixer effect windows known, open or not.
    pub fn effects(&self) -> Vec<Win> {
        self.list
            .iter()
            .filter(|p| matches!(p.win, Win::Effect(_)))
            .map(|p| p.win.clone())
            .collect()
    }
    /// Whether the window has its own OS window, as FL's Detached.
    pub fn is_detached(&self, win: &Win) -> bool {
        self.place(win).is_some_and(|p| p.detached.is_some())
    }
    /// Where the window shows in the workspace last drawn, open or not. A
    /// window in its own OS window gives that window's rect, from the main
    /// window's top-left.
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
    /// A window's rect in the workspace when neither minimized nor
    /// maximized, before it is fitted in.
    fn normal(&self, p: &Place) -> Rect {
        match &p.detached {
            Some(d) => d.screen.translate(-self.origin),
            None => px(p.rect, self.space),
        }
    }
    /// The top-right corner of a minimized window's bar, if it was moved.
    fn corner(&self, p: &Place) -> Option<Pos2> {
        match &p.detached {
            Some(d) => d.bar.map(|bar| bar - self.origin),
            None => p.bar.map(|bar| at(bar, self.space)),
        }
    }

    /// Resizes an undocked `Normal` window's body height in points (used by
    /// the Channel rack to grow with its channel count when not being dragged).
    pub fn set_height(&mut self, win: &Win, body_height: f32) {
        if self.space.height() <= 0. || self.gesture.as_ref().is_some_and(|g| &g.win == win) {
            return;
        }
        let Some(p) = self.list.iter_mut().find(|p| &p.win == win) else {
            return;
        };
        if p.state != State::Normal || p.detached.is_some() {
            return;
        }
        let total = (body_height + BAR).clamp(win.min_size().y, self.space.height());
        let frac = (total / self.space.height()).clamp(0.05, 1.);
        if (p.rect.height() - frac).abs() > 0.002 {
            let max_top = (1. - frac).max(0.);
            let top = p.rect.top().clamp(0., max_top);
            p.rect.set_top(top);
            p.rect.set_bottom((top + frac).min(1.));
        }
    }

    /// Shows a window in front with focus, as it was when it closed. A
    /// channel's window opens the first time near the Channel rack.
    pub fn open(&mut self, win: &Win) {
        if self.index(win).is_none() {
            // Channel and effect windows cascade, like FL's plugin windows.
            let n = self
                .list
                .iter()
                .filter(|p| matches!(p.win, Win::Channel(_) | Win::Effect(_)))
                .count();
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
    /// Hides a window. It keeps its place and state for next time, and a
    /// detached one its own OS window.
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
    /// Brings a window to the front, which gives an open one focus.
    pub fn raise(&mut self, win: &Win) {
        if let Some(i) = self.index(win).filter(|i| i + 1 < self.list.len()) {
            let p = self.list.remove(i);
            self.list.push(p);
            self.dirty = true;
        }
    }
    /// As FL's F-keys and toolbar buttons: shows a hidden window, raises an
    /// unfocused one and hides the focused one.
    pub fn toggle(&mut self, win: &Win) {
        if !self.is_visible(win) {
            self.open(win)
        } else if self.focused() == Some(win) {
            self.close(win)
        } else {
            self.raise(win)
        }
    }
    /// Minimizes a window to its title bar, or restores a minimized one.
    pub fn minimize(&mut self, win: &Win) {
        let Some(p) = self.place_mut(win).filter(|_| win.minimizes()) else {
            return;
        };
        if p.state == State::Minimized {
            // A bar moved while minimized takes the window's corner along.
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
            // Minimized from maximized on a monitor, its bar stays at the
            // monitor's top-right.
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
    /// Fills the workspace with a window, or its monitor if detached, or
    /// restores a maximized one.
    pub fn maximize(&mut self, win: &Win) {
        let Some(p) = self.place_mut(win).filter(|_| win.maximizes()) else {
            return;
        };
        p.state = if p.state == State::Maximized {
            State::Normal
        } else {
            State::Maximized
        };
        p.bar = None;
        if let Some(d) = &mut p.detached {
            d.bar = None;
        }
        self.open(win);
        self.dirty = true;
    }
    /// Gives a window its own OS window where it shows on screen, as FL's
    /// Detached, for the musician to move to any monitor. A minimized one
    /// stays a title bar there, and a maximized one keeps its size. Needs
    /// the workspace drawn once.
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
            // It restores with its top-right corner at the bar's.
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
    /// Puts a detached window back in the workspace where its OS window is
    /// on screen, moved inside the workspace. It keeps its state.
    pub fn attach(&mut self, win: &Win) {
        let (space, origin) = (self.space, self.origin);
        let Some(p) = self.list.iter_mut().find(|p| p.win == *win) else {
            return;
        };
        let Some(d) = p.detached.take() else {
            return;
        };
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
    /// As FL's View › Arrange windows › Into workspace: every detached
    /// window back in the workspace, inside it, as after a monitor is gone.
    pub fn arrange_into_workspace(&mut self) {
        let detached: Vec<Win> = self
            .list
            .iter()
            .filter(|p| p.detached.is_some())
            .map(|p| p.win.clone())
            .collect();
        for win in &detached {
            self.attach(win);
        }
    }
    /// FL's Detached checkbox for a window, for a menu drawn outside
    /// `show`. Every window menu ends with it already.
    pub fn detached_item(&mut self, ui: &mut Ui, win: &Win) -> Response {
        let response = detached_check(ui, self.is_detached(win));
        if response.clicked() {
            self.flip(win);
        }
        response
    }
    fn flip(&mut self, win: &Win) {
        if self.is_detached(win) {
            self.attach(win)
        } else {
            self.detach(win)
        }
    }
    /// Removes a channel or effect window, as when it is deleted.
    pub fn forget(&mut self, win: &Win) {
        if let Some(i) = self
            .index(win)
            .filter(|_| matches!(win, Win::Channel(_) | Win::Effect(_)))
        {
            self.close(win);
            self.list.remove(i);
            self.dirty = true;
        }
    }
    /// Gives focus to the next open window, in F5, F6, F7, F9 order.
    fn cycle(&mut self) {
        let mut open = self.opened();
        open.sort();
        let next = self
            .focused()
            .and_then(|f| open.iter().position(|w| w == f))
            .map_or(0, |i| i + 1);
        if let Some(win) = open.get(next % open.len().max(1)).cloned() {
            self.raise(&win);
        }
    }

    /// Takes the window keys out of the main window's input that egui has
    /// not seen, so a Tab never moves egui's keyboard focus. Call from
    /// `raw_input_hook`; `show` reads detached windows' keys itself. Text
    /// fields and dialogs keep every key.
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
    /// Whether the key is a window key, and if `act`, what it does.
    fn key(&mut self, key: Key, act: bool) -> bool {
        let run: fn(&mut Self) = match key {
            Key::F5 => |w| w.toggle(&Win::Playlist),
            Key::F6 => |w| w.toggle(&Win::ChannelRack),
            Key::F7 => |w| w.toggle(&Win::PianoRoll),
            Key::F9 => |w| w.toggle(&Win::Mixer),
            Key::Enter => |w| w.maximize(&Win::Playlist),
            Key::F12 => Self::close_all,
            Key::Tab => Self::cycle,
            _ => return false,
        };
        if act {
            run(self);
        }
        true
    }

    /// Paints the workspace and draws the open windows in it, back to
    /// front, and the detached ones in their own OS windows. `content`
    /// sets each window's title, tools and menu and fills its body.
    pub fn show(
        &mut self,
        ctx: &Context,
        space: Rect,
        mut content: impl FnMut(&Win, &mut Ui, &mut TitleBar),
    ) -> Shown {
        let space = Rect::from_min_max(space.min.round(), space.max.round());
        ctx.layer_painter(LayerId::background())
            .rect_filled(space, 0., BG);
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
        // Back in the main window from a detached one, the window on top
        // there has focus.
        if typing
            && self.os.is_some_and(|os| os != ViewportId::ROOT)
            && self
                .focused()
                .and_then(|w| self.place(w))
                .is_some_and(|p| self.floats(p))
        {
            if let Some(top) = self.in_workspace().pop() {
                self.raise(&top);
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
        // A window menu closes with its window, and when the musician goes
        // to another OS window, whose clicks it never sees.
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

    /// A press anywhere in a window raises it, as egui raises its area.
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

    /// Applies what the pointer did to a window's frame as drawn last. The
    /// OS moves and resizes a detached window's own OS window.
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
        if clicked("max").is_some() {
            self.maximize(win);
        }
        let read = |grab: Grab| ctx.read_response(id.with(grab));
        if read(Grab::Move).is_some_and(|r| r.double_clicked()) {
            if self.state(win) == Some(State::Minimized) {
                self.minimize(win);
            } else {
                self.maximize(win);
            }
        }
        let state = self.state(win);
        if self.place(win).is_some_and(|p| self.floats(p)) {
            // The OS takes over from the press, across monitors too.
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
            // A maximized window stays put, and only a normal one resizes,
            // even if Enter maximizes it mid-drag.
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
            // The release lands where the pointer was let go.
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

    /// Files dropped on a window in the workspace.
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

    /// Moves or resizes the window being dragged so it follows the
    /// pointer. Its edges snap unless Alt is held.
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
                // Each edge in hand follows the pointer and snaps, then
                // holds the minimum size inside the workspace.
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

    /// Shows a detached window in its own OS window, an immediate
    /// viewport, and takes what the musician did there.
    fn float(
        &mut self,
        ctx: &Context,
        win: &Win,
        content: &mut impl FnMut(&Win, &mut Ui, &mut TitleBar),
        shown: &mut Shown,
    ) {
        let pass = ctx.cumulative_pass_nr();
        // Egui closes a viewport left out of a pass, so this one is new.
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
                // No OS windows here, so it shows in the workspace.
                if let Some(d) = self.place_mut(win).and_then(|p| p.detached.as_mut()) {
                    d.embedded = true;
                }
            } else {
                self.pass(ctx, win, content, shown);
                crate::controls::finish_frame(ctx);
            }
        });
    }

    /// Readies a detached window's new OS window: back over the workspace
    /// if no monitor shows it now, as when one was unplugged, and built for
    /// its state.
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

    /// A detached window's own pass, in its viewport: follows its OS
    /// window, takes its keys, clicks and drops, and draws it.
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
        // As Alt+F4 there.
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

    /// Follows what the OS did to a detached window: the musician moved,
    /// resized, maximized, restored or focused it. Right after Philoop
    /// reshaped it, waits a moment for the OS to agree, and a state
    /// Philoop changed since is on its way, so the OS's does not count.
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
                    // The OS maximized or restored it, as Windows does for
                    // Win+Up and Win+Down.
                    p.state = if maximized {
                        State::Maximized
                    } else {
                        State::Normal
                    };
                }
                if let Some(live) = live.filter(|_| !maximized) {
                    match (p.state, p.restore) {
                        (State::Normal, _) => d.screen = live,
                        // A bar moved while minimized takes the window's
                        // corner along.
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

    /// Asks a detached window's OS window for the shape its state gives
    /// it, once that changed.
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
                // A title bar alone is smaller than the window may be.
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

    /// Gives keyboard focus to the focused window's OS window when a key,
    /// a click or the caller moved focus there from the OS window the
    /// musician is in. Philoop never takes focus from another program.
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

    /// Draws a window at `r`, clipped to `space`, and fills it. True when
    /// the musician checked or unchecked Detached in its menu.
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
                let opener = chrome(&ui, arrow, id.with("menu"), "Window menu");
                let hot = opener.hovered();
                let c = arrow.center();
                p.add(Shape::convex_polygon(
                    vec![c + vec2(-3., -5.), c + vec2(4., 0.), c + vec2(-3., 5.)],
                    if hot { WHITE } else { ink },
                    Stroke::NONE,
                ));
                let mut buttons = vec![("close", ph::X, "Close")];
                if win.maximizes() {
                    buttons.push(if state == State::Maximized {
                        ("max", ph::COPY, "Restore")
                    } else {
                        ("max", ph::SQUARE, "Maximize")
                    });
                }
                if win.minimizes() {
                    buttons.push((
                        "min",
                        ph::MINUS,
                        if minimized { "Restore" } else { "Minimize" },
                    ));
                }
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
                    detached,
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
                // The menu has Detached even when the content adds nothing.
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

/// Sets where a window sits when neither minimized nor maximized, from
/// its rect in the workspace.
fn set_normal(p: &mut Place, r: Rect, space: Rect, origin: Vec2) {
    match &mut p.detached {
        Some(d) => d.screen = r.translate(origin),
        None => p.rect = frac(r, space),
    }
}

/// FL's Detached checkbox, which ends every window menu.
fn detached_check(ui: &mut Ui, on: bool) -> Response {
    let mut on = on;
    let response = ui.checkbox(&mut on, "Detached");
    // Where tests find it.
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::new("detached-item"), response.rect));
    response
}

/// A title bar button. It takes drags as well, so they never move the
/// window.
fn chrome(ui: &Ui, r: Rect, id: Id, tip: &str) -> Response {
    let response = ui
        .interact(r, id, Sense::CLICK | Sense::DRAG)
        .on_hover_text(tip);
    if response.hovered() {
        ui.painter().block(r, 4, LINE);
    }
    response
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

/// The OS's resize from an edge or a corner, by direction from the center.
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

/// The lines an edge snaps to: the workspace's edges and those of other
/// windows level with `r`, vertical lines first.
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

/// The shortest pull, up to SNAP, that lands one of `edges` on a line.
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

/// `r` moved, and shrunk if need be, to lie in `space`.
fn inside(r: Rect, space: Rect) -> Rect {
    let size = r.size().min(space.size());
    Rect::from_min_size(r.min.min(space.max - size).max(space.min), size)
}

/// `r` at least `min` in size, inside `space`.
fn fit(r: Rect, min: Vec2, space: Rect) -> Rect {
    inside(Rect::from_min_size(r.min, r.size().max(min)), space)
}

/// Whether two rects on screen agree, but for rounding to pixels.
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
    /// Each title sought, and the window found with it.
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
                // terminating null included.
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
    // lives through the call.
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
    // top-level window GWLP_HWNDPARENT sets the owner.
    unsafe { SetWindowLongPtrW(window, GWLP_HWNDPARENT, owner as _) };
    true
}

/// Elsewhere, and in tests, a detached window is an ordinary top-level
/// window.
#[cfg(not(all(windows, not(test))))]
fn own(_: &str, _: &str) -> bool {
    true
}

/// Each monitor's rect on screen, in points as egui counts them there.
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
        // enumeration.
        let found = unsafe { &mut *(found as *mut Vec<(RECT, u32)>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dpi, mut _y) = (96, 96);
        // SAFETY: both write only to what they are given. A failed DPI
        // leaves 96.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut _y) };
            found.push((info.rcMonitor, dpi));
        }
        1
    }
    let mut found: Vec<(RECT, u32)> = vec![];
    // SAFETY: the callback writes only to `found`, which lives through the
    // call.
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

/// Where Philoop cannot ask, and in tests, which set the monitors, no
/// window counts as off screen.
#[cfg(not(all(windows, not(test))))]
fn monitors(_: f32) -> Option<Vec<Rect>> {
    None
}

/// The saved layout: each window back to front, whether it is open, its
/// state and its rect as fractions of the workspace, and a detached
/// window's place on screen.
#[derive(Serialize, Deserialize)]
struct Layout {
    windows: Vec<Saved>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    win: Win,
    open: bool,
    state: State,
    /// Left, top, right and bottom.
    rect: [f32; 4],
    restore: State,
    bar: Option<[f32; 2]>,
    /// Its own OS window, while detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detached: Option<Screen>,
}

/// A detached window on screen, in points: its rect when neither minimized
/// nor maximized, left, top, right and bottom, and the top-right corner of
/// its minimized bar if moved.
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
    /// A saved layout is data. Values out of range come back inside, and a
    /// window it lacks opens as it first would.
    fn from(layout: Layout) -> Self {
        let clamp = |v: f32| if v.is_finite() { v.clamp(0., 1.) } else { 0. };
        let mut windows = Self {
            list: vec![],
            ..Self::default()
        };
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
            let allowed = |state| match state {
                State::Normal => true,
                State::Minimized => s.win.minimizes(),
                State::Maximized => s.win.maximizes(),
            };
            let state = if allowed(s.state) {
                s.state
            } else {
                State::Normal
            };
            let restore = if s.restore == State::Maximized && allowed(State::Maximized) {
                State::Maximized
            } else {
                State::Normal
            };
            // A detached window needs a whole rect. Monitors decide where
            // it may be, when it shows.
            let detached = s.detached.and_then(|d| {
                let [l, t, r, b] = d.rect;
                let point =
                    |[x, y]: [f32; 2]| (x.is_finite() && y.is_finite()).then_some(pos2(x, y));
                (d.rect.iter().all(|v| v.is_finite()) && r > l && b > t).then(|| {
                    let size = vec2(r - l, b - t).min(Vec2::splat(LONGEST));
                    Detached::new(Rect::from_min_size(pos2(l, t), size), d.bar.and_then(point))
                })
            });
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
        for p in Self::default().list.into_iter().rev() {
            if windows.index(&p.win).is_none() {
                windows.list.insert(0, p);
            }
        }
        windows
    }
}

#[cfg(test)]
mod tests;
