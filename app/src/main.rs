#![cfg_attr(not(test), windows_subsystem = "windows")]

mod actions;
mod agent;
mod bridge;
mod check;
#[allow(dead_code)]
mod controls;
mod fl;
mod icon;
mod modal;
mod pages;
mod panels;
#[cfg(test)]
mod rehearsal;
mod session;
mod style;
mod tempo;
mod unsaved;
#[allow(dead_code)]
mod windows;

use bridge::{Bridge, Event, Song};
use eframe::egui::*;
use egui_phosphor::regular as ph;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use style::*;

/// Where files dragged from another program are dropped. Windows sends no
/// pointer moves during such a drag, so fall back to the system cursor.
fn drop_point(ctx: &Context) -> Option<Pos2> {
    ctx.pointer_hover_pos().or_else(|| system_cursor(ctx))
}

#[cfg(all(windows, not(test)))]
fn system_cursor(ctx: &Context) -> Option<Pos2> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos only writes the point it is given.
    if unsafe { GetCursorPos(&mut at) } == 0 {
        return None;
    }
    // EXTERNAL: egui keeps the window's inner rectangle in screen points.
    let inner = ctx.input(|i| i.viewport().inner_rect)?;
    Some(pos2(at.x as f32, at.y as f32) / ctx.pixels_per_point() - inner.min.to_vec2())
}

#[cfg(not(all(windows, not(test))))]
fn system_cursor(_: &Context) -> Option<Pos2> {
    None
}

fn order_changed(order: &[String], before: &[bridge::Region], after: &[bridge::Region]) -> bool {
    order.iter().any(|name| {
        before.iter().find(|r| &r.name == name) != after.iter().find(|r| &r.name == name)
    })
}

#[derive(PartialEq, Clone, Debug)]
enum Next {
    Close,
    New,
    Send(Value),
}

#[derive(PartialEq)]
enum Dialog {
    None,
    Settings,
    Open(PathBuf, String),
    Unsaved(Next),
    Export,
    Harness,
    NewSession,
    Install(String),
    Recovery,
    About,
    Error(String),
}

const REFRESH_FAILED: &str = "Could not refresh the score. Reopen the song before editing.";

#[derive(Default)]
struct Failures {
    waiting: std::collections::VecDeque<String>,
    resume: Option<Dialog>,
    unseen: bool,
}

struct Studio {
    pages: pages::Editor,
    bridge: Bridge,
    song: Option<Arc<Song>>,
    playing: bool,
    dropouts_before: Option<u64>,
    play_rect: Rect,
    stop_pressed: bool,
    space_down: bool,
    reference_epoch: Option<u64>,
    playing_file: bool,
    visit: usize,
    repeat: bool,
    exporting: bool,
    position: u64,
    started: u64,
    order: Vec<String>,
    range: Option<[u64; 2]>,
    status: String,
    dialog: Dialog,
    failures: Failures,
    fl: fl::Fl,
    tempo: tempo::Tempo,
    home: Option<PathBuf>,
    working: Option<philoop::untitled::Working>,
    saved_path: Option<PathBuf>,
    saved_digest: Option<String>,
    projects: Option<PathBuf>,
    kept: Vec<String>,
    saving: bool,
    force_close: bool,
    save_request: Option<(Option<Next>, bool)>,
    after_save: Option<Next>,
    tail: philoop_music::length::Tail,
    settings: Option<PathBuf>,
    agent: agent::Agent,
    #[cfg(test)]
    probes: rehearsal::Probes,
    ctx: Context,
    output: philoop_music::Output,
    actor: String,
    journals: std::collections::HashMap<PathBuf, session::Journal>,
    control: Option<session::Control>,
    gesture: Option<(String, Value)>,
    suppressed: bool,
    save_label: String,
    closing: bool,
    unconfirmed: Vec<Value>,
    reloading: bool,
    refresh_in_flight: bool,
    refresh_queued: bool,
    projection_token: String,
}

impl Drop for Studio {
    fn drop(&mut self) {
        if let Some(control) = self.control.take() {
            control.close();
        }
        self.bridge.close();
        self.working.take();
    }
}

fn startup(path: std::ffi::OsString) -> std::io::Result<Value> {
    let path = path
        .to_str()
        .ok_or_else(|| std::io::Error::other("Invalid project path"))?;
    Ok(json!({"op":"open","path":path}))
}
fn saved_settings(settings: &std::path::Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(settings).ok()?).ok()
}
impl Studio {
    fn remember(&self, key: &str, value: Value) {
        let Some(path) = &self.settings else {
            return;
        };
        let keep = || -> anyhow::Result<()> {
            let mut saved = saved_settings(path)
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
            saved[key] = value;
            let folder = path.parent().ok_or_else(|| anyhow::anyhow!("No folder"))?;
            std::fs::create_dir_all(folder)?;
            let mut file = tempfile::NamedTempFile::new_in(folder)?;
            std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(&saved)?)?;
            file.persist(path)?;
            Ok(())
        };
        if let Err(e) = keep() {
            eprintln!("Could not remember the {key} choice: {e:#}");
        }
    }
    fn remember_tail(&self) {
        self.remember("export", json!({"tail":self.tail.name()}));
    }
    fn restore_settings(&mut self, settings: PathBuf) {
        let saved = saved_settings(&settings).unwrap_or_default();
        if let Ok(tail) = philoop_music::length::Tail::parse(saved["export"].get("tail")) {
            self.tail = tail;
        }
        self.settings = Some(settings);
        if let Some(layout) = saved.get("windows") {
            match serde_json::from_value(layout.clone()) {
                Ok(fl::WorkspaceLayout { windows, bottom }) => {
                    self.fl.windows = windows;
                    self.fl.bottom = bottom;
                }
                Err(_) => {
                    self.fl.windows = Default::default();
                    self.fl.bottom = Default::default();
                    self.remember_layout();
                }
            }
        }
        if let Some(browser) = saved.get("browser") {
            self.fl.browser.restore(browser);
        }
    }
}
impl Studio {
    fn new(ctx: &Context) -> std::io::Result<Self> {
        philoop::note::reclaim(&std::env::temp_dir());
        philoop::untitled::reclaim(&philoop::untitled::fallback_root());
        let home = philoop::home().ok();
        let projects = philoop::projects().ok();
        let kept = home.as_deref().map_or_else(Vec::new, |home| {
            philoop::untitled::recover(&philoop::untitled::root(home), projects.as_deref())
        });
        let mut studio = Self::launch(
            ctx,
            std::env::args_os().nth(1),
            home.clone(),
            philoop_music::Output::Device,
        )?;
        studio.projects = projects;
        studio.kept = kept;
        if let Some(home) = home {
            studio.restore_settings(home.join("settings.json"));
        }
        Ok(studio)
    }
    fn launch(
        ctx: &Context,
        path: Option<std::ffi::OsString>,
        home: Option<PathBuf>,
        output: philoop_music::Output,
    ) -> std::io::Result<Self> {
        let mut open = match path {
            Some(path) => startup(path)?,
            None => json!({"op":"new","playlist":true,"untitled":true}),
        };
        if let Some(home) = home.as_deref() {
            open["work_root"] = json!(philoop::untitled::root(home));
        }
        let mut studio = Self::start(ctx, open, output)?;
        studio.home = home;
        Ok(studio)
    }
    fn start(ctx: &Context, open: Value, output: philoop_music::Output) -> std::io::Result<Self> {
        style::install(ctx);
        let mut bridge = Bridge::start(ctx.clone())?;
        if !open.is_null() {
            bridge.send(open)?;
        }
        Ok(Self {
            pages: Default::default(),
            bridge,
            song: None,
            playing: false,
            dropouts_before: None,
            play_rect: Rect::NOTHING,
            stop_pressed: false,
            space_down: false,
            reference_epoch: None,
            playing_file: false,
            visit: 0,
            repeat: true,
            exporting: false,
            position: 0,
            started: 0,
            order: vec![],
            range: None,
            status: "Opening song…".into(),
            dialog: Dialog::None,
            failures: Failures::default(),
            fl: Default::default(),
            tempo: Default::default(),
            home: None,
            working: None,
            saved_path: None,
            saved_digest: None,
            projects: None,
            kept: vec![],
            saving: false,
            force_close: false,
            save_request: None,
            after_save: None,
            tail: Default::default(),
            settings: None,
            agent: agent::Agent::new(),
            #[cfg(test)]
            probes: Default::default(),
            ctx: ctx.clone(),
            output,
            journals: Default::default(),
            actor: format!("musician-{}", uuid::Uuid::new_v4()),
            control: None,
            gesture: None,
            suppressed: false,
            save_label: "Opening…".into(),
            closing: false,
            unconfirmed: vec![],
            reloading: false,
            refresh_in_flight: false,
            refresh_queued: false,
            projection_token: String::new(),
        })
    }

    fn event(&mut self, ev: Event) {
        let Some(mut ev) = self.bridge.settle(ev) else {
            return;
        };
        if ev.save_finished {
            self.saving = false;
        }
        if let Some(saved_path) = ev.saved_song.take() {
            self.saved_path = Some(saved_path.clone());
            self.saved_digest = ev.saved_digest.take();
            let title = ev.title.take();
            let named = title
                .as_deref()
                .or(self.song.as_ref().map(|s| s.title.as_str()));
            if let (Some(work), Some(named)) = (&mut self.working, named) {
                let digest = self.saved_digest.as_deref();
                let _ = work.describe(named, digest, Some(saved_path.as_path()));
            }
            if let Some(s) = self.song.as_mut().and_then(Arc::get_mut) {
                if let Some(title) = title {
                    s.title = title;
                }
                s.saved_path = Some(saved_path);
            }
        }
        if ev.direct && !self.page_reply(&mut ev) {
            return;
        }
        if ev.refresh {
            self.refresh_in_flight = false;
        }
        if ev.refresh && self.pages.needs_refresh {
            ev.status = None;
        }
        if let (Some(receipt), Some(song)) = (&ev.receipt, &self.song) {
            if receipt["path"] == json!(song.workspace) {
                self.pages.record(receipt);
            }
        }
        if let Some(mut s) = ev.song {
            if !ev.opened && !ev.direct && self.pages.saves.active() {
                self.refresh_queued = false;
                return;
            }
            if !ev.opened {
                if let Some(old) = &self.song {
                    if old.workspace != s.workspace {
                        self.refresh_queued = false;
                        return;
                    }
                    if old.token != s.token {
                        if self.reloading
                            && (self.refresh_queued || self.projection_token != old.token)
                        {
                            self.refresh_projection();
                        }
                        return;
                    }
                }
            }
            if self.reloading {
                self.pages.cancel_drag();
            }
            self.reloading = false;
            self.refresh_queued = false;
            self.pages.needs_refresh = false;
            if self.pages.failed == REFRESH_FAILED {
                self.pages.failed = if self.unconfirmed.is_empty() {
                    String::new()
                } else {
                    "Check edits in FILE › Review unconfirmed edits.".into()
                };
            }
            if ev.opened {
                self.tempo = Default::default();
                self.stop();
                self.cancel_preview();
                self.reference_epoch = None;
                if let Some(control) = self.control.take() {
                    control.close();
                }
                self.working = ev.working.take();
                self.saved_path = s.saved_path.clone();
                self.saved_digest = (!ev.reverted).then(|| s.digest.clone());
                self.force_close = false;
                self.control = Some(session::Control::open(
                    self.ctx.clone(),
                    &s.workspace,
                    s.token.clone(),
                    self.actor.clone(),
                    self.journals
                        .entry(s.workspace.clone())
                        .or_default()
                        .clone(),
                    self.output,
                ));
                self.save_label = "Opening…".into();
                s.undo = false;
                s.redo = false;
                self.visit = 0;
            } else if let Some(old) = &self.song {
                s.title = old.title.clone();
                s.saved_path = old.saved_path.clone();
                if ev.refresh {
                    if let Some([undo, redo]) = s.history.take() {
                        self.pages.restore_history(undo, redo);
                    }
                }
                s.undo = old.undo;
                s.redo = old.redo;
                if old.grid.tempo() != s.grid.tempo() {
                    let at = |frame: u64| old.grid.follow(frame, &s.grid).min(s.horizon - 1);
                    self.position = at(self.position);
                    self.started = at(self.started);
                    self.range = self
                        .range
                        .map(|[a, b]| [at(a), at(b)])
                        .filter(|[a, b]| a < b);
                    self.tempo.follow(at);
                }
            }
            let stop_order = self.playing
                && !self.playing_file
                && self.song.as_ref().is_some_and(|previous| {
                    order_changed(&self.order, &previous.regions, &s.regions)
                });
            let prev_song = (!ev.opened).then(|| self.song.clone()).flatten();
            if ev.opened {
                self.pages = Default::default();
                if let Some([undo, redo]) = s.history.take() {
                    self.pages.restore_history(undo, redo);
                }
                self.position = 0;
                self.range = None;
                self.order.clear();
                self.fl_opened(&s);
                if let Some(e) = self.agent.switch() {
                    self.dialog = Dialog::Error(e);
                }
            } else if let Some(previous) = prev_song.as_deref() {
                self.agent.record(previous, &s, ev.status.as_deref());
            }
            self.order
                .retain(|n| s.regions.iter().any(|r| &r.name == n));
            self.song = Some(Arc::new(s));
            if let (Some(previous), Some(current)) = (prev_song.as_deref(), self.song.clone()) {
                self.follow_agent_views(previous, &current);
            }
            if stop_order {
                self.send(json!({"op":"stop"}));
            }
        } else if !ev.save_finished {
            if let Some(digest) = ev.digest.take() {
                if let Some(song) = self.song.as_mut().and_then(Arc::get_mut) {
                    song.digest = digest;
                }
            }
        }
        if let Some(catalog) = ev.catalog {
            self.agent.detected(catalog);
        }
        if ev.setup_finished || ev.setup_message.is_some() {
            self.agent
                .install_result(ev.setup_finished, ev.setup_failed, ev.setup_message);
        }
        if ev.started {
            self.agent.started();
        }
        if ev.finished {
            self.agent.finished(agent::Finished {
                reply: ev.reply.take(),
                log: ev.log.take(),
                listening: ev.listening.take(),
                status: ev.status.clone(),
                success: ev.success,
                error: ev.error.clone(),
            });
        } else {
            if let Some(message) = ev.listening.take() {
                self.agent.progress(message);
            }
            if ev.reply.is_some() || ev.log.is_some() || ev.step.is_some() {
                self.agent
                    .streamed(ev.reply.take(), ev.log.take(), ev.step.take());
            }
        }
        if ev.reviewed && self.agent.sending {
            match ev.review {
                Some(review) => {
                    self.agent.sending = false;
                    self.send_checked(&review);
                }
                None => self.agent.unsend(),
            }
        }
        if ev.opened {
            self.status = "Opening song…".into();
        } else if let Some(status) = ev.status {
            self.status = status;
        }
        if ev.exported {
            self.exporting = false;
        }
        if ev.saved_plugin.is_some() {
            self.fl.browser.refresh_library();
        }
        if let Some(e) = ev.error {
            if ev.load_id.is_some() || ev.save_finished {
                self.after_save = None;
            }
            if ev.refresh && self.song.as_ref().is_some_and(|s| s.pages.is_some()) {
                self.pages.needs_refresh = true;
                self.pages.failed = REFRESH_FAILED.into();
            }
            if ev.refresh || ev.load_id.is_some() {
                self.reloading = false;
                self.refresh_queued = false;
            }
            if self.song.is_none() {
                self.status = "Create a new song or open an existing project.".into();
            }
            self.dialog = Dialog::Error(e);
        }
    }

    fn cue(&self, s: &Song) -> u64 {
        self.bounds(s).map_or(0, |b| b[0])
    }

    fn jump(&mut self, frame: u64, clear_range: bool) {
        if self.playing_file {
            return;
        }
        let frame = self
            .song
            .as_ref()
            .map_or(frame, |s| frame.min(s.horizon - 1));
        if !self.playing {
            self.position = frame;
            return;
        }
        self.started = frame;
        if clear_range || (self.range.is_none() && self.order.is_empty()) {
            self.send(json!({"op":"play","frame":frame,"repeat":self.repeat,"jump":true}));
            return;
        }
        let visit = self
            .song
            .as_ref()
            .and_then(|s| {
                let contains = |name: &String| {
                    s.regions
                        .iter()
                        .any(|r| &r.name == name && (r.start..r.end).contains(&frame))
                };
                if self.order.get(self.visit).is_some_and(contains) {
                    Some(self.visit)
                } else {
                    self.order.iter().position(contains)
                }
            })
            .unwrap_or(0);
        let mut cmd =
            json!({"op":"seek","visit":visit,"frame":frame,"repeat":self.repeat,"jump":true});
        cmd["visits"] = self.visits();
        self.send(cmd);
    }

    fn seek_to(&mut self, s: &Song, frame: u64) {
        if self.playing_file {
            return;
        }
        let frame = frame.min(s.horizon - 1);
        let inside = self.range.is_some_and(|[a, b]| (a..b).contains(&frame))
            || s.regions
                .iter()
                .any(|r| self.order.contains(&r.name) && (r.start..r.end).contains(&frame));
        let clear = (!self.playing || !inside) && (self.range.is_some() || !self.order.is_empty());
        if clear {
            self.range = None;
            self.order.clear();
        }
        self.jump(frame, clear);
    }

    fn bounds(&self, s: &Song) -> Option<[u64; 2]> {
        self.range.or_else(|| {
            self.order
                .first()
                .and_then(|name| s.regions.iter().find(|r| &r.name == name))
                .map(|r| [r.start, r.end])
        })
    }

    fn visits(&self) -> Value {
        self.range
            .map_or_else(|| json!(self.order), |range| json!([range]))
    }

    fn set_range(&mut self, range: Option<[u64; 2]>) {
        let changed = self.range != range || !self.order.is_empty();
        if changed && self.playing_file {
            self.stop();
        }
        let release = self.playing && range.is_none() && changed;
        self.order.clear();
        self.range = range;
        if release {
            self.jump(self.position, true);
        }
        if let Some([a, _]) = range {
            if !self.playing {
                self.position = a;
            } else if changed {
                self.jump(a, false);
            }
        }
    }

    fn restart(&mut self, s: &Song) {
        self.visit = 0;
        self.jump(self.cue(s), false);
    }

    fn standby(&mut self) {
        if self.playing || self.opening() || self.reloading || self.pages.needs_refresh {
            return;
        }
        if let Some(control) = &mut self.control {
            control.standby();
        }
    }

    fn play(&mut self) {
        if self.playing {
            self.send(json!({"op":"stop"}));
            return;
        }
        self.start_transport(false);
        if self.fl.paused_in_place {
            self.started = self.fl.play_origin;
            self.fl.paused_in_place = false;
        } else {
            self.started = self.position;
            self.fl.play_origin = self.position;
        }
        self.status = "Starting…".into();
        let mut cmd = json!({"op":"play","frame":self.position,"repeat":self.repeat});
        if self.range.is_some() || !self.order.is_empty() {
            cmd["visits"] = self.visits()
        }
        self.send(cmd);
    }

    fn shortcuts(&mut self, ctx: &Context, s: &Song, events: &[eframe::egui::Event]) {
        if self.editing_paused() || ctx.wants_keyboard_input() {
            return;
        }
        let down = ctx.input(|i| i.pointer.any_down());
        for event in events {
            let eframe::egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = *event
            else {
                continue;
            };
            if self.editing_paused() {
                break;
            }
            if key == Key::Space && !repeat {
                if modifiers.command {
                    if self.playing {
                        self.pause_transport();
                    } else {
                        self.play();
                    }
                } else {
                    self.play();
                }
            } else if key == Key::Home && modifiers.command && modifiers.alt && !repeat {
                self.fl.allow_left_resize = !self.fl.allow_left_resize;
                self.status = if self.fl.allow_left_resize {
                    "Left-edge resizing enabled".into()
                } else {
                    "Left-edge resizing disabled".into()
                };
            } else if key == Key::Home && modifiers.is_none() {
                if self.active_pane() != Some(fl::Pane::Mixer) {
                    self.restart(s);
                }
            } else if key == Key::F8 && modifiers.alt && !modifiers.command && !repeat {
                self.toggle_browser();
            } else if modifiers.command {
                match key {
                    Key::F if !modifiers.shift && !modifiers.alt => self.find_in_browser(),
                    Key::Z if !modifiers.alt => {
                        self.send(json!({"op":if modifiers.shift {"redo"} else {"undo"}}))
                    }
                    Key::Y if !modifiers.shift && !modifiers.alt => self.send(json!({"op":"redo"})),
                    Key::S if modifiers.shift && !modifiers.alt => self.save_as(s),
                    Key::S if !modifiers.alt => self.save_song(None),
                    Key::O if !modifiers.shift && !modifiers.alt => self.open(),
                    Key::N if !modifiers.shift && !modifiers.alt => self.new_song(),
                    Key::E | Key::R if !modifiers.shift && !modifiers.alt => self.export(s),
                    Key::H if !modifiers.shift && !modifiers.alt => self.panic_stop(),
                    _ => {}
                }
            } else if modifiers.is_none() && !repeat {
                match key {
                    Key::F7 => self.toggle_pane(fl::Pane::PianoRoll),
                    Key::F9 => self.toggle_pane(fl::Pane::Mixer),
                    Key::F2 => {
                        if let Some(d) = &s.pages {
                            self.context_rename(d);
                        }
                    }
                    Key::Escape if !self.suppressed => {
                        self.abort();
                        if !down {
                            self.set_range(None);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn screen(&mut self, ui: &mut Ui, s: &Song) {
        let r = ui.max_rect();
        if r.width() < 880. || r.height() < 480. {
            self.play_rect = Rect::NOTHING;
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.label("Enlarge the window or zoom out to see the editor.");
                    if ui.button("Reset zoom").clicked() {
                        ui.ctx().set_zoom_factor(1.);
                    }
                    if self.playing && ui.button("Stop playback").clicked() {
                        self.play();
                    }
                });
            });
            return;
        }
        self.studio(ui, s);
    }
}

impl eframe::App for Studio {
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
        self.urgent_input(ctx, input)
    }
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.draw(ctx)
    }
}
impl Studio {
    fn close_pending(&self) -> bool {
        self.opening()
            || self.pending()
            || self.saving
            || self.bridge.unsettled()
            || self.agent.running
            || self.exporting
    }

    fn display_status(&self) -> &str {
        if !self.closing {
            if !self.pages.failed.is_empty() {
                return &self.pages.failed;
            }
            if let Some(progress) = self.pages.saves.progress() {
                return progress;
            }
        }
        if !self.closing || !self.close_pending() {
            return &self.status;
        }
        if self.agent.running {
            "Listening revoked. Waiting for the harness to exit."
        } else if self.saving {
            "Waiting for the song to save. Close again when it finishes."
        } else if self.exporting {
            "Waiting for WAV export. Close again when it finishes."
        } else if self.opening() {
            "Waiting for the song to open. Close again when ready."
        } else if self.control.as_ref().is_some_and(session::Control::busy) {
            "Waiting for edits to save. Close again when finished."
        } else {
            "Waiting for the current task. Close again when it finishes."
        }
    }

    fn draw(&mut self, ctx: &Context) {
        self.input(ctx);
        self.receive();
        self.standby();
        self.note_tick(ctx);
        if !self.close_pending() {
            self.closing = false;
        }
        if !self.saving && !self.close_pending() {
            if let Some(next) = self.after_save.take() {
                self.proceed(next);
            }
        }
        if !self.closing && !self.force_close && self.refresh_queued && !self.refresh_in_flight {
            self.refresh_projection();
        }
        self.fl_frame();
        self.pages.track_press(ctx);
        let song = self.song.clone();
        if let Some(s) = &song {
            let events = ctx.input(|i| i.events.clone());
            self.shortcuts(ctx, s, &events);
        } else if self.dialog == Dialog::None
            && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N))
        {
            self.new_song();
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| {
                if self.editing_paused() {
                    ui.disable();
                }
                if let Some(song) = &song {
                    self.screen(ui, song);
                } else {
                    let c = ui.max_rect().center();
                    logo(ui.painter(), c - vec2(74., 20.));
                    ui.painter().bold(
                        c - vec2(34., 20.),
                        Align2::LEFT_CENTER,
                        "Philoop",
                        26.,
                        WHITE,
                    );
                    ui.painter().label(
                        c + vec2(0., 22.),
                        Align2::CENTER_CENTER,
                        self.display_status(),
                        16.,
                        QUIET,
                    );
                    if button(
                        ui,
                        Rect::from_center_size(c + vec2(-72., 80.), vec2(130., 38.)),
                        ph::PLUS,
                        "New song",
                        false,
                    ) {
                        self.new_song();
                    }
                    if button(
                        ui,
                        Rect::from_center_size(c + vec2(72., 80.), vec2(130., 38.)),
                        ph::FOLDER_OPEN,
                        "Open",
                        false,
                    ) {
                        self.open();
                    }
                    if !self.editing_paused() {
                        let dropped: Vec<PathBuf> = ctx.input(|i| {
                            i.raw
                                .dropped_files
                                .iter()
                                .filter_map(|f| f.path.clone())
                                .collect()
                        });
                        if dropped.len() == 1 && philoop::is_song_path(&dropped[0]) {
                            self.prompt_open(dropped.into_iter().next().unwrap());
                        }
                    }
                }
            });
        self.dialogs(ctx, song.as_deref());
        controls::finish_frame(ctx);
        drop(song);
        self.save_requested();
        self.show_release();
        if self.pending() || self.playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        self.end_input(ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            self.stop_for_close();
            self.abort();
            self.closing = self.close_pending();
            if self.closing || matches!(self.dialog, Dialog::Error(_)) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.request_repaint();
            } else if !self.unconfirmed.is_empty() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.dialog = Dialog::Recovery;
            } else if !self.force_close && self.dirty() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.dialog = Dialog::Unsaved(Next::Close);
            } else {
                self.cleanup_working();
                self.force_close = true;
            }
        }
    }
}

fn main() -> eframe::Result {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--inspect-native")
    {
        if let Err(err) = philoop_engine::plugin::catalog::inspect_worker() {
            eprintln!("{err:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--check-desktop")
    {
        if let Err(e) = check::desktop() {
            eprintln!("{e:#}");
            std::process::exit(1)
        }
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Philoop")
            .with_icon(IconData {
                rgba: icon::pixels(icon::SIZE),
                width: icon::SIZE,
                height: icon::SIZE,
            })
            .with_inner_size([1536., 960.])
            .with_min_inner_size([1020., 680.]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Philoop",
        options,
        Box::new(|cc| Ok(Box::new(Studio::new(&cc.egui_ctx)?))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_song_opens_in_place_of_a_new_one() {
        assert_eq!(
            startup("missing.phlp".into()).unwrap(),
            json!({"op":"open","path":"missing.phlp"})
        );
    }
    #[test]
    fn playback_order_depends_only_on_the_selected_section_bounds() {
        let section = |name: &str, end| bridge::Region {
            name: name.into(),
            start: 0,
            end,
        };
        let original = [section("Verse", 200), section("Hook", 300)];
        let order = ["Hook".to_owned(), "Hook".to_owned()];
        assert!(!order_changed(&order, &original, &[section("Hook", 300)]));
        assert!(!order_changed(&[], &original, &[]));
        assert!(order_changed(&order, &original, &[section("Verse", 200)]));
        assert!(order_changed(&order, &original, &[section("Hook", 301)]));
    }
}
