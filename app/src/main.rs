#![cfg_attr(not(test), windows_subsystem = "windows")]

mod actions;
mod agent;
mod bench;
mod bridge;
mod check;
// FL Studio's controls. The toolbar uses some, and the window modules the
// rest as they fill in: remove the allow then.
#[allow(dead_code)]
mod controls;
mod fl;
mod icon;
mod pages;
mod panels;
#[cfg(test)]
mod rehearsal;
mod session;
mod style;
mod tempo;
mod unsaved;
// The window manager. Title bar tools are for the window modules: remove the
// allow once they use them.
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
    // egui keeps the window's inner rectangle in screen points.
    let inner = ctx.input(|i| i.viewport().inner_rect)?;
    Some(pos2(at.x as f32, at.y as f32) / ctx.pixels_per_point() - inner.min.to_vec2())
}

// Tests place drops explicitly. Elsewhere a drop without a pointer has no position.
#[cfg(not(all(windows, not(test))))]
fn system_cursor(_: &Context) -> Option<Pos2> {
    None
}

fn order_changed(order: &[String], before: &[bridge::Region], after: &[bridge::Region]) -> bool {
    order.iter().any(|name| {
        before.iter().find(|r| &r.name == name) != after.iter().find(|r| &r.name == name)
    })
}

/// What follows once the musician has saved an untitled song or chosen not
/// to, as after FL Studio's "Save changes?".
#[derive(PartialEq, Clone, Debug)]
enum Next {
    Close,
    New,
    /// Open another song with this authoring request.
    Send(Value),
}

#[derive(PartialEq)]
enum Dialog {
    None,
    Settings,
    Sources,
    Open(PathBuf, String, String),
    /// Save changes to the untitled song before what follows?
    Unsaved(Next),
    Export,
    /// PATTERNS › Rename: the current pattern's new name.
    Rename,
    Harness,
    Install(String),
    Recovery,
    About,
    Error(String),
}

#[derive(Default)]
struct Failures {
    waiting: std::collections::VecDeque<String>,
    resume: Option<Dialog>,
    unseen: bool,
}

struct Studio {
    pages: pages::Editor,
    navigation: std::collections::HashMap<PathBuf, pages::Navigation>,
    bridge: Bridge,
    bench: bench::Bench,
    benches: std::collections::HashMap<PathBuf, bench::Bench>,
    song: Option<Arc<Song>>,
    playing: bool,
    // The session's dropout count when this playback began.
    dropouts_before: Option<u64>,
    play_rect: Rect,
    stop_pressed: bool,
    space_down: bool,
    reference_epoch: Option<u64>,
    playing_file: bool,
    visit: usize,
    /// The pattern PAT loops on its own, as FL Studio's pattern mode, how
    /// far into it the loop is, in frames, and its length in ticks when the
    /// loop began.
    looping: Option<String>,
    loop_frame: u64,
    loop_length: u64,
    repeat: bool,
    exporting: bool,
    position: u64,
    /// Where playback last started. Like FL Studio, Stop returns here.
    started: u64,
    order: Vec<String>,
    range: Option<[u64; 2]>,
    status: String,
    dialog: Dialog,
    failures: Failures,
    /// The text of a name being typed in a dialog.
    name: String,
    /// FL Studio's workspace: its windows and what they share.
    fl: fl::Fl,
    tempo: tempo::Tempo,
    /// Philoop's home, where untitled songs wait for their first save.
    home: Option<PathBuf>,
    /// The folder of the open song while it is untitled.
    untitled: Option<PathBuf>,
    /// The folder of a new untitled song that is opening.
    creating: Option<PathBuf>,
    /// An untitled song to delete once another song has opened.
    discard: Option<PathBuf>,
    /// A first save asked for in this frame, and what follows it.
    save_request: Option<Option<Next>>,
    /// What follows once the untitled song has been saved.
    after_save: Option<Next>,
    /// What Export does after the end. Like FL Studio's export settings,
    /// the last choice is remembered for the next launch.
    tail: philoop_music::length::Tail,
    /// Where that choice is kept. Tests and checks keep none.
    settings: Option<PathBuf>,
    takes: Vec<PathBuf>,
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
    projection_token: String,
}

/// Open the song or project named on the command line.
fn startup(path: std::ffi::OsString) -> std::io::Result<Value> {
    let path = path
        .to_str()
        .ok_or_else(|| std::io::Error::other("Invalid project path"))?;
    let op = if std::path::Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("sqlite"))
    {
        "open"
    } else {
        "inspect"
    };
    Ok(json!({"op":op,"path":path}))
}

/// A new untitled Playlist song in its own folder under `home`.
fn new_untitled(home: &std::path::Path) -> anyhow::Result<(PathBuf, Value)> {
    let folder = philoop::untitled::folder(home)?;
    let path = philoop::untitled::workspace(&folder);
    Ok((folder, json!({"op":"new","playlist":true,"path":path})))
}
/// What Philoop kept for the next launch, if anything.
fn saved_settings(settings: &std::path::Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(settings).ok()?).ok()
}
impl Studio {
    /// Keep a choice for the next launch in settings.json, under `key`:
    /// the export's tail, like FL Studio's export settings, and the
    /// windows' layout. Losing it never stops what the musician did.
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
    /// Keep the tail choice for the next launch.
    fn remember_tail(&self) {
        self.remember("export", json!({"tail":self.tail.name()}));
    }
    /// Take up what the last launch kept: the export's tail and the
    /// windows' layout. A damaged layout gives way to the default.
    fn restore_settings(&mut self, settings: PathBuf) {
        let saved = saved_settings(&settings).unwrap_or_default();
        if let Ok(tail) = philoop_music::length::Tail::parse(saved["export"].get("tail")) {
            self.tail = tail;
        }
        if let Some(Ok(windows)) = saved
            .get("windows")
            .map(|layout| serde_json::from_value(layout.clone()))
        {
            self.fl.windows = windows;
        }
        self.settings = Some(settings);
    }
}
impl Studio {
    fn new(ctx: &Context) -> std::io::Result<Self> {
        // Recordings that a crash left behind go before any new ones.
        philoop::note::reclaim(&std::env::temp_dir());
        let home = philoop::home().ok();
        let mut studio = Self::launch(
            ctx,
            std::env::args_os().nth(1),
            home.clone(),
            philoop_music::Output::Device,
        )?;
        if let Some(home) = home {
            studio.restore_settings(home.join("settings.json"));
        }
        Ok(studio)
    }
    /// Like FL Studio, Philoop starts with a new untitled song, ready at
    /// once, unless you name a song to open.
    fn launch(
        ctx: &Context,
        path: Option<std::ffi::OsString>,
        home: Option<PathBuf>,
        output: philoop_music::Output,
    ) -> std::io::Result<Self> {
        let (open, creating, failed) = match (path, home.as_deref()) {
            (Some(path), _) => (startup(path)?, None, None),
            (None, Some(home)) => match new_untitled(home) {
                Ok((folder, open)) => (open, Some(folder), None),
                Err(e) => (Value::Null, None, Some(format!("{e:#}"))),
            },
            (None, None) => (
                Value::Null,
                None,
                Some("Set PHILOOP_HOME to a writable folder for new songs.".into()),
            ),
        };
        let mut studio = Self::start(ctx, open, output)?;
        studio.home = home;
        studio.creating = creating;
        if let Some(e) = failed {
            studio.status = "Create a new song or open an existing project.".into();
            studio.dialog = Dialog::Error(format!("Could not start a new song. {e}"));
        }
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
            bench: Default::default(),
            benches: Default::default(),
            song: None,
            playing: false,
            dropouts_before: None,
            play_rect: Rect::NOTHING,
            stop_pressed: false,
            space_down: false,
            reference_epoch: None,
            playing_file: false,
            visit: 0,
            looping: None,
            loop_frame: 0,
            loop_length: 0,
            // Like FL Studio, the song and a selection loop until you turn
            // Repeat off.
            repeat: true,
            exporting: false,
            position: 0,
            started: 0,
            order: vec![],
            range: None,
            status: "Opening song…".into(),
            dialog: Dialog::None,
            failures: Failures::default(),
            name: String::new(),
            fl: Default::default(),
            tempo: Default::default(),
            home: None,
            untitled: None,
            creating: None,
            discard: None,
            save_request: None,
            after_save: None,
            tail: Default::default(),
            settings: None,
            navigation: Default::default(),
            takes: vec![],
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
            projection_token: String::new(),
        })
    }

    fn event(&mut self, ev: Event) {
        let Some(mut ev) = self.bridge.settle(ev) else {
            return;
        };
        if let Some(report) = ev.comparison.take() {
            if self
                .song
                .as_ref()
                .is_some_and(|s| s.token == report["token"])
            {
                self.pages.compare(report);
            }
        }
        if let Some(links) = ev.links.take() {
            if let Some(s) = self.song.as_mut().and_then(Arc::get_mut) {
                s.links = links;
            }
        }
        if ev.inspection_id.is_some() {
            self.inspection_reply(ev);
            return;
        }
        if ev.direct && !self.page_reply(&mut ev) {
            return;
        }
        if ev.refresh && self.pages.needs_refresh {
            // Re-reading after rejection isn't evidence of a peer edit.
            ev.status = None;
        }
        if let (Some(receipt), Some(song)) = (&ev.receipt, &self.song) {
            if receipt["path"] == json!(song.workspace) {
                self.pages.record(receipt);
                if receipt["base"] == song.token && receipt["token"] != song.token {
                    self.bench.retired = Some(song.token.clone());
                }
            }
        }
        if let Some(mut s) = ev.song {
            if !ev.opened && !ev.direct && self.pages.saves.active() {
                // An earlier read can finish behind its replacement projection.
                return;
            }
            if !ev.opened {
                if let Some(old) = &self.song {
                    if old.workspace != s.workspace {
                        return;
                    }
                    if old.token != s.token {
                        // A writer won while a projection was in flight. The
                        // native follower will supply the new token. If it
                        // arrived first, ask again for the now-current view.
                        if self.reloading && self.projection_token != old.token {
                            self.refresh_projection();
                        }
                        return;
                    }
                }
            }
            // The follower can advance the revision before its replacement
            // score arrives. Discard presses made on the outgoing view, even
            // if the displayed score already carried the incoming token.
            if self.reloading {
                self.pages.cancel_drag();
            }
            self.reloading = false;
            self.pages.needs_refresh = false;
            if ev.opened {
                // A saved untitled song is the same song in its new place.
                if let Some(moved) = ev.moved.take() {
                    self.relocate(&moved);
                }
                self.tempo = Default::default();
                if let Some(old) = &self.song {
                    self.bench.cancel_read();
                    self.bench.retired = None;
                    self.benches
                        .insert(old.workspace.clone(), std::mem::take(&mut self.bench));
                }
                self.bench = self.benches.remove(&s.workspace).unwrap_or_default();
                self.stop();
                self.cancel_preview();
                self.reference_epoch = None;
                self.follow_untitled(&s.workspace);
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
                    self.bridge.grants.clone(),
                ));
                self.save_label = "Opening…".into();
                s.undo = false;
                s.redo = false;
                self.visit = 0;
            } else if let Some(old) = &self.song {
                s.links = old.links.clone();
                if ev.refresh {
                    if let Some([undo, redo]) = s.history.take() {
                        self.pages.restore_history(undo, redo);
                    }
                }
                s.undo = old.undo;
                s.redo = old.redo;
                // Like FL Studio, the playhead and a selection stay on their
                // bars when the tempo changes.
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
            // Playback resolves names to fixed frames at Play. Stop if an
            // edit changes that route, keeping surviving visits for replay.
            let stop_order = self.playing
                && !self.playing_file
                && self.song.as_ref().is_some_and(|previous| {
                    order_changed(&self.order, &previous.regions, &s.regions)
                });
            if ev.opened {
                // History and in-flight drags belong to one workspace even
                // when a take shares the original timeline.
                if ev.take {
                    self.remember_navigation();
                } else {
                    self.navigation.clear();
                }
                self.pages = Default::default();
                if let Some([undo, redo]) = s.history.take() {
                    self.pages.restore_history(undo, redo);
                }
                let same_song = ev.take && self.song.as_ref().is_some_and(|old| old.rate == s.rate);
                if !same_song {
                    self.takes.clear();
                    self.position = 0;
                    self.range = None;
                    self.order.clear();
                    self.fl_opened(&s);
                }
                if same_song {
                    self.restore_navigation(&s);
                }
                if let Some(e) = self.agent.switch(self.song.as_deref(), &s, same_song) {
                    self.dialog = Dialog::Error(e);
                }
                if !self.takes.contains(&s.workspace) {
                    self.takes.push(s.workspace.clone());
                }
                // Follow Agent starts in an agent's take.
                self.fl.following = fl::agent_workspace(&s);
            } else if let Some(previous) = &self.song {
                self.agent.record(previous, &s, ev.status.as_deref());
            }
            self.order
                .retain(|n| s.regions.iter().any(|r| &r.name == n));
            self.song = Some(Arc::new(s));
            if stop_order {
                self.send(json!({"op":"stop"}));
            }
        }
        if let Some(error) = ev.studio_error {
            self.bench.busy = false;
            self.bench.error = error;
            self.failures.unseen = true;
            self.dialog = Dialog::Sources;
        }
        if let Some(data) = ev.studio {
            if let Some(song) = self.song.as_ref() {
                let loading = data["sources"].is_array();
                let saved = data["token"].is_string() && !loading;
                if saved && data["changed"] == true && data["base"] == song.token {
                    self.bench.retired = Some(song.token.clone());
                }
                let updated = data["updated"].is_object();
                let strip = self.track(song);
                let edited = self.bench.receive(data, &song.tracks[strip]);
                if loading
                    || edited
                    || (updated && song.pages.is_some() && self.dialog == Dialog::Sources)
                {
                    self.dialog = Dialog::Sources
                } else if saved {
                    self.dialog = Dialog::None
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
        // The worker checked a message. Run it if its send is still pending.
        if ev.reviewed && std::mem::take(&mut self.agent.sending) {
            if let Some(review) = ev.review {
                self.send_checked(&review);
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
        if let Some(e) = ev.error {
            if ev.load_id.is_some() {
                // The song that was open stays, untitled or not.
                self.after_save = None;
                if !ev.opened {
                    self.discard = None;
                    if let Some(folder) = self.creating.take() {
                        self.remove_untitled(&folder);
                    }
                }
            }
            if ev.refresh && self.song.as_ref().is_some_and(|s| s.pages.is_some()) {
                self.pages.needs_refresh = true;
                self.pages.failed =
                    "Could not refresh the score. Reopen the song before editing.".into();
            }
            if ev.refresh || ev.load_id.is_some() {
                self.reloading = false;
            }
            if self.song.is_none() {
                self.status = "Create a new song or open an existing project.".into();
            }
            if self.dialog == Dialog::Sources {
                self.failures.resume = Some(Dialog::Sources);
            }
            self.dialog = Dialog::Error(e);
        }
        if let Some(report) = ev.report {
            let digest = report["project_sha256"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let details = format!(
                "{} Hz    •    {} frames\nFiles    {}\nExecutable nodes    {}",
                report["rate"], report["frames"], report["files"], report["executable"]
            );
            self.dialog = Dialog::Open(ev.path, digest, details);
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
        // A song position while a pattern loops plays the song, as a click
        // on FL Studio's Playlist ruler does.
        self.looping = None;
        // Without a selection, Play covers the song and the silence after it.
        if clear_range || (self.range.is_none() && self.order.is_empty()) {
            self.send(json!({"op":"play","frame":frame,"repeat":self.repeat}));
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
        // A previous start may still be priming. Resolve this intent with
        // its own visits even if that earlier request never took effect.
        let mut cmd = json!({"op":"seek","visit":visit,"frame":frame,"repeat":self.repeat});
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

    /// The ruler's range. A pattern looping in PAT keeps playing, and the
    /// range waits for the song.
    fn set_range(&mut self, range: Option<[u64; 2]>) {
        let changed = self.range != range || !self.order.is_empty();
        if changed
            && (self.playing_file
                || (self.looping.is_none()
                    && self
                        .control
                        .as_ref()
                        .is_some_and(session::Control::preparing)))
        {
            self.stop();
        }
        let song = self.playing && self.looping.is_none();
        let release = song && range.is_none() && (self.range.is_some() || !self.order.is_empty());
        self.order.clear();
        self.range = range;
        if release {
            self.jump(self.position, true);
        }
        if let Some([a, _]) = range {
            if !song {
                self.position = a;
            } else if changed {
                self.jump(a, false);
            }
        }
    }

    /// Home: a looping pattern starts over, and the song returns to its
    /// start or the range's.
    fn restart(&mut self, s: &Song) {
        self.visit = 0;
        if self.playing && self.looping.is_some() {
            self.stop_transport();
            self.play();
        } else {
            self.jump(self.cue(s), false);
        }
    }

    /// Space: plays or stops. Like FL Studio, PAT loops the current
    /// pattern from its start through the mixer, and SONG plays the song
    /// from its position, or its range or sections.
    fn play(&mut self) {
        if self.playing {
            self.send(json!({"op":"stop"}));
            return;
        }
        if self.fl.mode == fl::Mode::Pattern {
            let Some(pattern) = self.current_pattern() else {
                self.status = "Add a pattern to play in pattern mode.".into();
                return;
            };
            self.start_transport(false);
            self.started = self.position;
            self.status = "Starting…".into();
            self.looping = Some(pattern.clone());
            self.loop_frame = 0;
            self.loop_length = self
                .song
                .as_ref()
                .and_then(|s| s.pages.as_ref())
                .and_then(|d| d.view.patterns.iter().find(|p| p.id == pattern))
                .map_or(0, |p| p.length);
            self.send(json!({"op":"play","pattern":pattern,"repeat":true}));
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

    /// The keys that work in every window, typed into the main window or a
    /// detached one: Space, Home, L, F2, Esc and the Ctrl shortcuts.
    fn shortcuts(&mut self, ctx: &Context, s: &Song, events: &[eframe::egui::Event]) {
        if self.editing_paused() || ctx.wants_keyboard_input() {
            return;
        }
        let down = ctx.input(|i| i.pointer.any_down());
        // A frame can contain several taps, even with different chords.
        // Keep their order so e.g. a boundary clamp applies to each step.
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
                if !matches!(
                    self.fl.windows.focused(),
                    Some(windows::Win::Mixer | windows::Win::ChannelRack)
                ) {
                    self.restart(s);
                }
            } else if modifiers.command {
                match key {
                    Key::Z => self.send(json!({"op":if modifiers.shift {"redo"} else {"undo"}})),
                    Key::Y => self.send(json!({"op":"redo"})),
                    Key::S if modifiers.shift => self.save_as(s),
                    Key::S => self.publish(s),
                    Key::O => self.open(),
                    Key::N => self.new_song(),
                    Key::E | Key::R if !modifiers.shift && !modifiers.alt => self.export(s),
                    Key::H if !modifiers.shift && !modifiers.alt => self.panic_stop(),
                    Key::C if modifiers.shift && !modifiers.alt && !repeat => {
                        if let Some(d) = &s.pages {
                            self.clone_pattern(d);
                        }
                    }
                    _ => {}
                }
            } else if modifiers.is_none() && !repeat {
                match key {
                    // FL Studio's L switches between pattern and song.
                    Key::L => self.switch_mode(),
                    Key::F4 => {
                        if let Some(d) = &s.pages {
                            self.new_pattern(d);
                        }
                    }
                    Key::F2 => {
                        if let Some(d) = &s.pages {
                            self.context_rename(d);
                        }
                    }
                    // Input has already consumed Escape for a live gesture.
                    // Do not clear or reseek its listening range.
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
        // Keyboard zoom can shrink the available points below the window's
        // native minimum. Keep a way to recover before laying out windows.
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
            || self.bridge.unsettled()
            || self.agent.running
            || self.exporting
    }

    // Waiting is temporary. Keep the actual outcome even when the final
    // reply in a batch is a read-only refresh with no status of its own.
    fn display_status(&self) -> &str {
        if !self.closing && self.bench.slow() {
            if self.pages.inspecting() {
                return "Reading sound source… Press Esc to cancel.";
            }
            return "Checking the sound…";
        }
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
        } else if self.exporting {
            "Waiting for WAV export. Close again when it finishes."
        } else if self.opening() {
            "Waiting for the song to open. Close again when ready."
        } else if self.control.as_ref().is_some_and(session::Control::busy) {
            "Waiting for edits to save. Close again when finished."
        } else if self.bench.busy {
            "Waiting for the sound request. Close again when it finishes."
        } else {
            "Waiting for the current task. Close again when it finishes."
        }
    }

    fn draw(&mut self, ctx: &Context) {
        self.input(ctx);
        self.receive();
        self.note_tick(ctx);
        if !self.close_pending() {
            self.closing = false;
        }
        // Once the untitled song is saved and open again, go on with what
        // asked for the save.
        if self.untitled.is_none() && !self.close_pending() {
            if let Some(next) = self.after_save.take() {
                self.proceed(next);
            }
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
                }
            });
        if let Some(s) = &song {
            self.take_comparison(ctx, s);
        }
        self.dialogs(ctx, song.as_deref());
        self.finish_inspection(ctx);
        controls::finish_frame(ctx);
        drop(song);
        self.save_requested();
        self.show_release();
        if self.pending() || self.playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        self.end_input(ctx);
        // A release can occur in the Close frame.
        // Let every widget finish before deciding whether it is safe to exit.
        if ctx.input(|i| i.viewport().close_requested()) {
            self.stop_for_close();
            self.abort();
            self.closing = self.close_pending();
            if self.closing
                || matches!(self.dialog, Dialog::Error(_))
                || !self.bench.error.is_empty() && self.dialog == Dialog::Sources
            {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                ctx.request_repaint();
            } else if !self.unconfirmed.is_empty() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.dialog = Dialog::Recovery;
            } else if let Some(folder) = self.untitled.clone() {
                // Like FL Studio, ask before an edited untitled song goes.
                // One without edits goes with its folder.
                if philoop::untitled::edited(&folder) {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    self.dialog = Dialog::Unsaved(Next::Close);
                } else {
                    self.discard_now(&folder);
                }
            }
        }
    }
}

fn main() -> eframe::Result {
    #[cfg(any(windows, target_os = "macos"))]
    philoop::use_bundled_compiler();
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
            startup("song.json".into()).unwrap(),
            json!({"op":"inspect","path":"song.json"})
        );
        assert_eq!(
            startup("missing.sqlite".into()).unwrap(),
            json!({"op":"open","path":"missing.sqlite"})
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
