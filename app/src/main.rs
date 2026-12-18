#![cfg_attr(not(test), windows_subsystem = "windows")]

mod actions;
mod agent;
mod bench;
mod bridge;
mod check;
mod editor;
mod icon;
mod model;
mod pages;
mod panels;
#[cfg(test)]
mod rehearsal;
mod session;

mod style;
mod timeline;

use bridge::{Bridge, Event, Note, Song};
use eframe::egui::*;
use egui_phosphor::regular as ph;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use style::*;

use timeline::{Canvas, Tool};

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

#[derive(PartialEq)]
enum Dialog {
    None,
    Project,
    Settings,
    Sources,
    Open(PathBuf, String, String),
    New,
    Export,
    Range,
    Rename,
    Section,
    Harness,
    Install(String),
    Recovery,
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
    last_fader: Option<Id>,
    song: Option<Arc<Song>>,
    playing: bool,
    // The MIDI clip that playback loops on its own, as in FL Studio's
    // pattern mode, how far into it the loop is, in frames, and its length
    // in ticks when the loop began.
    looping: Option<String>,
    loop_frame: u64,
    loop_length: u64,
    // The session's dropout count when this playback began.
    dropouts_before: Option<u64>,
    play_rect: Rect,
    stop_pressed: bool,
    space_down: bool,
    reference_epoch: Option<u64>,
    playing_file: bool,
    visit: usize,
    pitches: bool,
    repeat: bool,
    exporting: bool,
    position: u64,
    /// Where playback last started. Like FL Studio, Stop returns here.
    started: u64,
    order: Vec<String>,
    selection: Vec<String>,
    range: Option<[u64; 2]>,
    status: String,
    track: usize,
    dialog: Dialog,
    failures: Failures,
    canvas: Canvas,
    velocity: i32,
    name: String,
    bpm: u32,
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

fn startup(path: Option<std::ffi::OsString>) -> std::io::Result<Value> {
    match path {
        None => Ok(json!({"op":"demo","playlist":true,"bpm":120})),
        Some(p) => {
            let path = p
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
    }
}
/// The tail choice from the last export, if Philoop kept one.
fn saved_tail(settings: &std::path::Path) -> Option<philoop_music::length::Tail> {
    let saved: Value = serde_json::from_slice(&std::fs::read(settings).ok()?).ok()?;
    philoop_music::length::Tail::parse(saved["export"].get("tail")).ok()
}
impl Studio {
    /// Keep the tail choice for the next launch. Losing it never stops the
    /// export.
    fn remember_tail(&self) {
        let Some(path) = &self.settings else {
            return;
        };
        let keep = || -> anyhow::Result<()> {
            let mut saved: Value = std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
            if !saved["export"].is_object() {
                saved["export"] = json!({});
            }
            saved["export"]["tail"] = json!(self.tail.name());
            let folder = path.parent().ok_or_else(|| anyhow::anyhow!("No folder"))?;
            std::fs::create_dir_all(folder)?;
            let mut file = tempfile::NamedTempFile::new_in(folder)?;
            std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(&saved)?)?;
            file.persist(path)?;
            Ok(())
        };
        if let Err(e) = keep() {
            eprintln!("Could not remember the export choice: {e:#}");
        }
    }
}
impl Studio {
    fn new(ctx: &Context) -> std::io::Result<Self> {
        // Recordings that a crash left behind go before any new ones.
        philoop::note::reclaim(&std::env::temp_dir());
        let mut studio = Self::start(
            ctx,
            startup(std::env::args_os().nth(1))?,
            philoop_music::Output::Device,
        )?;
        studio.settings = philoop::home().ok().map(|home| home.join("settings.json"));
        if let Some(tail) = studio.settings.as_deref().and_then(saved_tail) {
            studio.tail = tail;
        }
        Ok(studio)
    }
    fn start(ctx: &Context, open: Value, output: philoop_music::Output) -> std::io::Result<Self> {
        style::install(ctx);
        let mut bridge = Bridge::start(ctx.clone())?;
        bridge.send(open)?;
        Ok(Self {
            pages: Default::default(),
            bridge,
            bench: Default::default(),
            benches: Default::default(),
            last_fader: None,
            song: None,
            playing: false,
            looping: None,
            loop_frame: 0,
            loop_length: 0,
            dropouts_before: None,
            play_rect: Rect::NOTHING,
            stop_pressed: false,
            space_down: false,
            reference_epoch: None,
            playing_file: false,
            visit: 0,
            pitches: false,
            // Like FL Studio, the song and a selection loop until you turn
            // Repeat off.
            repeat: true,
            exporting: false,
            position: 0,
            started: 0,
            order: vec![],
            selection: vec![],
            range: None,
            status: "Opening song…".into(),
            track: 0,
            dialog: Dialog::None,
            failures: Failures::default(),
            canvas: Canvas::default(),
            velocity: 86,
            name: String::new(),
            bpm: 108,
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
                if let Some(old) = &self.song {
                    self.bench.cancel_read();
                    self.bench.retired = None;
                    self.benches
                        .insert(old.workspace.clone(), std::mem::take(&mut self.bench));
                }
                self.bench = self.benches.remove(&s.workspace).unwrap_or_default();
                self.last_fader = None;
                self.stop();
                self.cancel_preview();
                self.reference_epoch = None;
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
                self.pages.enter(&s);
                if let Some([undo, redo]) = s.history.take() {
                    self.pages.restore_history(undo, redo);
                }
                let same_song = ev.take && self.song.as_ref().is_some_and(|old| old.rate == s.rate);
                if same_song {
                    let old = &self.song.as_ref().unwrap().tracks[self.track];
                    self.track =
                        s.tracks
                            .iter()
                            .position(|t| t.id == old.id)
                            .unwrap_or_else(|| {
                                self.canvas.clear();
                                0
                            });
                } else {
                    self.takes.clear();
                    self.track = 0;
                    self.canvas = Canvas::default();
                    self.canvas.fit(&s);
                    self.position = 0;
                    self.range = None;
                    self.order.clear();
                }
                if same_song {
                    self.restore_navigation(&s);
                }
                self.pitches = false;
                if let Some(e) = self.agent.switch(self.song.as_deref(), &s, same_song) {
                    self.dialog = Dialog::Error(e);
                }
                if !self.takes.contains(&s.workspace) {
                    self.takes.push(s.workspace.clone());
                }
            } else if let Some(previous) = &self.song {
                self.agent.record(previous, &s, ev.status.as_deref());
                let old_id = &previous.tracks[self.track].id;
                if let Some(index) = s.tracks.iter().position(|t| &t.id == old_id) {
                    self.track = index;
                } else {
                    self.track = 0;
                    self.canvas.clear();
                    if self.dialog == Dialog::Rename {
                        self.dialog = Dialog::None;
                    }
                }
            }
            if !ev.created.is_empty() {
                self.canvas.ids = ev.created.into_iter().collect();
                self.canvas.pick = timeline::Pick::None;
            }
            self.canvas.refresh(&s.tracks[self.track]);
            self.order
                .retain(|n| s.regions.iter().any(|r| &r.name == n));
            self.selection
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
                let edited = self.bench.receive(data, &song.tracks[self.track]);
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
            if ev.refresh && self.song.as_ref().is_some_and(|s| s.pages.is_some()) {
                self.pages.needs_refresh = true;
                self.pages.failed =
                    "Could not refresh the score. Reopen the song before editing.".into();
            }
            if ev.refresh || ev.load_id.is_some() {
                self.reloading = false;
            }
            self.canvas.cancel_erase();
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
        // A song position while a clip loops switches back to the song, as
        // a click on FL Studio's Playlist ruler does.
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
        // Like a click on FL Studio's Playlist ruler in pattern mode, a song
        // position lets go of the open clip, so Space plays the song from
        // there. A clip looping at the time gives way to the song.
        if self.open_clip().is_some() {
            self.unfocus();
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

    /// Where a click on the Playlist ruler puts the playhead. Like FL Studio,
    /// the time selection stays. After it the playhead goes to the same point
    /// in the loop. Playback starts inside the selection, so a click before
    /// it cues its start.
    fn in_range(&self, frame: u64) -> u64 {
        match self.range {
            Some([a, _]) if frame < a => a,
            Some([a, b]) if frame >= b => a + (frame - a).checked_rem(b - a).unwrap_or(0),
            _ => frame,
        }
    }

    /// Move the playhead from the Playlist ruler and keep the time selection.
    /// The ruler belongs to the song, so it lets go of the open clip.
    fn cue_at(&mut self, s: &Song, frame: u64) {
        if self.open_clip().is_some() {
            self.unfocus();
        }
        if self.range.is_some() {
            self.jump(self.in_range(frame), false);
        } else {
            self.seek_to(s, frame);
        }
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
        let playlist = self.song.as_ref().is_some_and(|s| s.pages.is_some());
        let changed = self.range != range || !self.order.is_empty();
        if range.is_some() && playlist {
            self.canvas.pick = timeline::Pick::None;
        }
        // A clip looping on its own keeps playing. The range waits until
        // you let go of the clip and the song plays.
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
            } else if playlist && changed {
                self.jump(a, false);
            }
        }
    }

    /// Clear the selection and keep playing the whole song, as a double-click
    /// on FL Studio's ruler does. Like a seek, the new start takes over from
    /// one that is still being prepared.
    fn release_range(&mut self) {
        if !self.playing || self.playing_file {
            return self.set_range(None);
        }
        let had = self.range.is_some() || !self.order.is_empty();
        self.order.clear();
        self.range = None;
        if had {
            self.jump(self.position, true);
        }
    }

    /// Home: a clip looping on its own starts over, and the song returns to
    /// its start or the range's.
    fn restart(&mut self, s: &Song) {
        self.visit = 0;
        if self.playing && self.looping.is_some() {
            self.stop_transport();
            self.play();
        } else {
            self.jump(self.cue(s), false);
        }
    }

    fn choose_track(&mut self, index: usize) {
        if self.track != index {
            self.track = index;
            self.canvas.clear();
        }
    }

    fn pitch(&mut self, pitch: i32) {
        if let Some(epoch) = self.listen_epoch() {
            self.send(json!({"op":"pitch","pitch":pitch,"reference_epoch":epoch}));
        }
    }

    /// The MIDI clip that Space loops on its own, like FL Studio's pattern
    /// mode: the clip you opened in the docked editor. A song range waits
    /// until you let go of it. A clip the followed agent shows you leaves
    /// Space playing the song where the agent is.
    fn open_clip(&self) -> Option<String> {
        let d = self.song.as_ref()?.pages.as_ref()?;
        self.pages
            .open_clip(d)
            .filter(|_| !self.pages.following)
            .map(str::to_owned)
    }

    /// The length in ticks of the clip that loops.
    fn looping_length(&self) -> Option<u64> {
        let d = self.song.as_ref()?.pages.as_ref()?;
        Some(d.playlist.patterns.get(self.looping.as_deref()?)?.length)
    }

    /// While playing, playback follows what Space would start now. Opening a
    /// clip loops it from its start, opening another loops that one, and
    /// letting go plays the song from its beginning, with no need to stop
    /// and start again. A looping clip whose length changes starts over at
    /// its new length.
    fn follow_focus(&mut self) {
        let Some(s) = self.song.clone().filter(|s| s.pages.is_some()) else {
            return;
        };
        if !self.playing || self.playing_file {
            return;
        }
        let open = self.open_clip();
        let resized = open.is_some()
            && open == self.looping
            && self.looping_length() != Some(self.loop_length);
        if open == self.looping && !resized {
            return;
        }
        self.stop_transport();
        if open.is_none() {
            self.position = self.cue(&s);
        }
        self.play();
    }

    fn play(&mut self) {
        if self.playing {
            self.send(json!({"op":"stop"}));
        } else {
            self.start_transport(false);
            self.started = self.position;
            self.status = "Starting…".into();
            // With a clip open, play just that clip from its start, looping.
            self.looping = self.open_clip();
            if let Some(pattern) = self.looping.clone() {
                self.loop_frame = 0;
                self.loop_length = self.looping_length().unwrap_or_default();
                self.send(json!({"op":"play","pattern":pattern,"repeat":true}));
                return;
            }
            let mut cmd = json!({"op":"play","frame":self.position,"repeat":self.repeat});
            if self.range.is_some() || !self.order.is_empty() {
                cmd["visits"] = self.visits()
            }
            self.send(cmd);
        }
    }

    fn shortcuts(&mut self, ctx: &Context, s: &Song) {
        if self.editing_paused() || ctx.wants_keyboard_input() {
            return;
        }
        ctx.input(|input| {
            // A frame can contain several taps, even with different chords.
            // Keep their order so e.g. a boundary clamp applies to each step.
            for event in &input.events {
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
                    self.play();
                } else if key == Key::Home {
                    self.restart(s);
                } else if modifiers.command {
                    match key {
                        Key::Z => {
                            self.send(json!({"op":if modifiers.shift {"redo"} else {"undo"}}))
                        }
                        Key::Y => self.send(json!({"op":"redo"})),
                        Key::S => self.publish(s),
                        Key::O => self.open(),
                        Key::N => self.dialog = Dialog::New,
                        Key::E => self.export(s),
                        _ => {}
                    }
                } else if s.pages.is_some() {
                    if key == Key::Escape {
                        // input has already consumed Escape for a live
                        // gesture. Do not clear or reseek its listening range.
                        if !self.suppressed {
                            self.abort();
                            if !input.pointer.any_down() {
                                self.set_range(None);
                            }
                        }
                    }
                } else {
                    if self.pitches && modifiers.is_none() {
                        let keys = [
                            Key::A,
                            Key::W,
                            Key::S,
                            Key::E,
                            Key::D,
                            Key::F,
                            Key::T,
                            Key::G,
                            Key::Y,
                            Key::H,
                            Key::U,
                            Key::J,
                            Key::K,
                        ];
                        if let Some(i) = keys.iter().position(|k| *k == key) {
                            self.pitch(60 + i as i32);
                            continue;
                        }
                    }
                    match key {
                        Key::Escape if !self.suppressed => {
                            if self.canvas.erasing() {
                                self.canvas.cancel_erase();
                            } else {
                                self.canvas.clear();
                                self.canvas.tool = Tool::Select;
                                self.set_range(None);
                            }
                        }
                        Key::Num1 => self.canvas.tool = Tool::Select,
                        Key::Num2 => self.canvas.tool = Tool::Draw,
                        Key::Num3 => self.canvas.tool = Tool::Range,
                        Key::Num4 => self.canvas.tool = Tool::Hand,
                        Key::Num0 => self.canvas.fit(s),
                        Key::G if !self.pitches => self.canvas.cycle_snap(),
                        _ if !self.canvas.dragging() => self.edit_key(s, key, modifiers),
                        _ => {}
                    }
                }
            }
        });
    }

    fn top(&mut self, ui: &mut Ui, s: &Song, r: Rect) {
        let p = ui.painter();
        p.block(r, 0, HEADER);
        let y = r.center().y;
        let w = r.width();
        let wide = w > 1210.;
        logo(p, pos2(21., y));
        p.bold(
            pos2(60., y - 1.),
            Align2::LEFT_CENTER,
            "Philoop",
            22.,
            WHITE,
        );
        p.rule(pos2(168., y - 15.), pos2(168., y + 15.), rgb(0x414247));
        let title = rect(180., y - 19., if wide { 187. } else { 130. }, 38.);
        let project = target(ui, title, "project").on_hover_text("Project menu");
        if project.hovered() {
            p.block(title, 6, LINE);
        }
        let name = p.with_clip_rect(title.shrink2(vec2(30., 0.)).union(rect(
            185.,
            r.top(),
            2.,
            r.height(),
        )));
        let width = name
            .text(
                pos2(192., y),
                Align2::LEFT_CENTER,
                &s.title,
                strong(16.),
                WHITE,
            )
            .width();
        p.label(
            pos2((205. + width).min(title.right() - 13.), y + 1.),
            Align2::CENTER_CENTER,
            ph::CARET_DOWN,
            15.,
            QUIET,
        );
        if project.clicked() {
            self.dialog = Dialog::Project;
        }
        if wide {
            for (x, g, mut enabled, op) in [
                (383., ph::ARROW_COUNTER_CLOCKWISE, s.undo, "undo"),
                (420., ph::ARROW_CLOCKWISE, s.redo, "redo"),
            ] {
                if s.pages.is_some() {
                    enabled = self.pages.can_reverse(op == "undo");
                }
                if enabled {
                    if tool(ui, pos2(x, y), g, op, false) {
                        self.send(json!({"op":op}));
                    }
                } else {
                    p.label(pos2(x, y), Align2::CENTER_CENTER, g, 19., rgb(0x62646c));
                }
            }
        }

        let x = (w * 0.5 - 166.).max(if wide { 456. } else { 335. });
        if tool(
            ui,
            pos2(x, y),
            ph::SKIP_BACK,
            "Return to start   Home",
            false,
        ) {
            self.restart(s);
        }
        let center = pos2(x + 49., y);
        let play = target(ui, Rect::from_center_size(center, vec2(44., 44.)), "play")
            .on_hover_text("Play or stop on the default audio output   Space");
        p.circle_filled(
            center,
            21.,
            if play.hovered() {
                rgb(0xff9977)
            } else {
                ACCENT
            },
        );
        if self.playing {
            p.block(Rect::from_center_size(center, vec2(14., 14.)), 2, DARK);
        } else {
            p.add(Shape::convex_polygon(
                vec![
                    center + vec2(-5., -9.),
                    center + vec2(-5., 9.),
                    center + vec2(10., 0.),
                ],
                DARK,
                Stroke::NONE,
            ));
        }
        self.play_rect = play.rect;
        if play.clicked() && !self.stop_pressed {
            self.play();
        }
        if tool(
            ui,
            pos2(x + 98., y),
            ph::REPEAT,
            "Repeat song or selection",
            self.repeat,
        ) {
            self.repeat = !self.repeat;
            // A clip playing on its own always loops.
            if self.playing && !self.playing_file && self.looping.is_none() {
                self.send(json!({"op":"repeat","repeat":self.repeat}))
            }
        }
        let clock = rect(x + 131., y - 22., if wide { 238. } else { 131. }, 44.);
        p.block(clock, 7, rgb(0x141518));
        p.outline(clock, 7, rgb(0x37383c));
        // A clip looping on its own shows its own time, as in FL Studio.
        let shown = if self.looping.is_some() {
            self.loop_frame
        } else {
            self.position
        };
        let t = shown.saturating_mul(1000) / s.rate;
        let display = format!("{:02}:{:02}.{:03}", t / 60000, t / 1000 % 60, t % 1000);
        p.text(
            pos2(clock.left() + 14., y + 1.),
            Align2::LEFT_CENTER,
            display,
            FontId::monospace(19.),
            WHITE,
        );
        if wide {
            p.rule(pos2(x + 262., y - 12.), pos2(x + 262., y + 12.), LINE);
            p.bold(pos2(x + 280., y), Align2::LEFT_CENTER, &s.bpm, 16., WHITE);
            p.bold(
                pos2(x + 356., y + 1.),
                Align2::RIGHT_CENTER,
                "BPM",
                11.,
                QUIET,
            );
        }
        let gear = pos2(w - 312., y);
        #[cfg(test)]
        self.pages.probes.insert("project-settings".into(), gear);
        if tool(ui, gear, ph::GEAR_SIX, "Project settings", false) {
            self.dialog = Dialog::Settings;
        }
        if tool(
            ui,
            pos2(w - 276., y),
            ph::FOLDER_OPEN,
            if cfg!(target_os = "macos") {
                "Open song   Cmd+O"
            } else {
                "Open song   Ctrl+O"
            },
            false,
        ) {
            self.open();
        }
        if button(
            ui,
            rect(w - 247., y - 18., 96., 36.),
            ph::FLOPPY_DISK,
            "Save",
            false,
        ) {
            self.publish(s);
        }
        if button(
            ui,
            rect(w - 140., y - 18., 120., 36.),
            ph::DOWNLOAD_SIMPLE,
            if self.exporting {
                "Writing…"
            } else {
                "Export"
            },
            true,
        ) {
            self.export(s);
        }
    }

    fn screen(&mut self, ui: &mut Ui, s: &Song) {
        let r = ui.max_rect();
        let w = r.width();
        // Keyboard zoom can shrink the available points below the window's
        // native minimum. Keep a way to recover before laying out the ruler.
        if w < 880. || r.height() < 480. {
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
        let left = if s.pages.is_some() {
            195.
        } else {
            (w * 0.165).clamp(220., 260.).round()
        };
        let right = if self.agent.open {
            (w * 0.206).clamp(268., 348.).round()
        } else {
            0.
        };
        let top = rect(0., 0., w, 66.);
        self.top(ui, s, top);
        let foot = r.bottom() - 32.;
        let y = top.bottom() + 1.;
        let h = foot - y;
        if let Some(project) = &s.pages {
            self.pages_screen(
                ui,
                s,
                project,
                rect(0., y, left, h),
                rect(left + 1., y, w - left - right - 2., h),
            );
        } else {
            self.sidebar(ui, s, rect(0., y, left, h));
            self.field(ui, s, rect(left + 1., y, w - left - right - 2., h));
        }
        if right > 0. {
            self.agent_pane(ui, s, rect(w - right, y, right, h));
        }
        let p = ui.painter();
        p.rule(pos2(0., y - 1.), pos2(w, y - 1.), LINE);
        p.rule(pos2(left, y), pos2(left, foot), LINE);
        if right > 0. {
            p.rule(pos2(w - right - 1., y), pos2(w - right - 1., foot), LINE);
        }
        p.block(rect(0., foot, w, 32.), 0, HEADER);
        p.rule(pos2(0., foot), pos2(w, foot), LINE);
        p.circle_filled(
            pos2(21., foot + 16.),
            4.,
            if self.playing { ACCENT } else { rgb(0x6acdad) },
        );
        let status = rect(30., foot, w - 395., 32.);
        p.with_clip_rect(status).label(
            pos2(status.min.x + 3., foot + 15.),
            Align2::LEFT_CENTER,
            self.display_status(),
            13.,
            if self.pages.failed.is_empty() {
                rgb(0xb2b4be)
            } else {
                ACCENT
            },
        );
        if !self.pages.failed.is_empty()
            && target(ui, status, "edit-error")
                .on_hover_text(&self.pages.failed)
                .clicked()
        {
            self.dialog = Dialog::Recovery;
        }
        let info = format!(
            "{} kHz     /     {} tracks",
            s.rate as f32 / 1000.,
            s.tracks.len()
        );
        p.label(
            pos2(w - 235., foot + 15.),
            Align2::RIGHT_CENTER,
            &info,
            13.,
            QUIET,
        );
        if target(ui, rect(w - 206., foot, 194., 32.), "copy_path")
            .on_hover_text(s.workspace.display().to_string())
            .clicked()
        {
            self.copy_path(ui.ctx(), s);
        }
        p.label(
            pos2(w - 201., foot + 16.),
            Align2::LEFT_CENTER,
            ph::LINK_SIMPLE,
            17.,
            WHITE,
        );
        p.bold(
            pos2(w - 177., foot + 15.),
            Align2::LEFT_CENTER,
            "Copy song path",
            13.,
            WHITE,
        );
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
        let song = self.song.clone();
        if let Some(s) = &song {
            self.shortcuts(ctx, s);
        } else if self.dialog == Dialog::None
            && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N))
        {
            self.dialog = Dialog::New;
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
                        self.dialog = Dialog::New;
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
        self.dialogs(ctx, song.as_deref());
        self.finish_inspection(ctx);
        self.follow_focus();
        drop(song);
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
    fn startup_never_substitutes_demo() {
        assert_eq!(startup(None).unwrap()["op"], "demo");
        assert_eq!(
            startup(Some("song.json".into())).unwrap(),
            json!({"op":"inspect","path":"song.json"})
        );
        assert_eq!(
            startup(Some("missing.sqlite".into())).unwrap(),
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
