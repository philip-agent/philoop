//! One Rust authoring worker. Session gestures and Stop bypass it.
use eframe::egui::Context;
use serde::Deserialize;
use serde_json::Value;

use std::path::PathBuf;
#[cfg(test)]
use std::process::Command;
use std::sync::mpsc::{channel, Receiver};

#[derive(Deserialize)]
pub struct Song {
    pub title: String,
    pub workspace: PathBuf,
    pub token: String,
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub saved_path: Option<PathBuf>,
    pub rate: u64,
    /// The end of the song, on the bar line after its last note or clip.
    pub frames: u64,
    /// The song and eight empty bars after it, as Fit shows them. For the
    /// Playlist window.
    #[allow(dead_code)]
    pub room: u64,
    /// The last frame the timeline, playhead and ranges can reach.
    pub horizon: u64,
    pub bpm: String,
    #[serde(default)]
    pub meter: philoop_music::Meter,
    pub history: Option<[Vec<String>; 2]>,
    pub undo: bool,
    pub redo: bool,
    pub regions: Vec<Region>,
    pub tracks: Vec<Track>,
    #[serde(deserialize_with = "grid")]
    pub grid: Grid,
    pub pages: Option<Pages>,
}

/// Sixteenth-note grid lines at exact frames anywhere on the timeline,
/// including the empty bars after the end, and the tempo map they follow.
pub struct Grid(philoop_music::Clock, Value);
// The sixteenth grid is for the Playlist and Piano roll windows.
#[allow(dead_code)]
impl Grid {
    #[cfg(test)]
    pub fn new(rate: u32, tempo: &Value) -> anyhow::Result<Self> {
        let timing = serde_json::json!({"tempo":tempo});
        Ok(Self(
            philoop_music::Clock::new(rate, u64::MAX, &timing)?,
            tempo.clone(),
        ))
    }
    /// The score's tempo map.
    pub fn tempo(&self) -> &Value {
        &self.1
    }
    /// The frame at the same beat on another grid, so a position stays on
    /// its bar when the tempo changes.
    pub fn follow(&self, frame: u64, next: &Grid) -> u64 {
        self.0.follow(frame, &next.0).unwrap_or(frame)
    }
    /// The frame of sixteenth `i`.
    pub fn frame(&self, i: u64) -> u64 {
        self.0
            .position(&serde_json::json!({"beat":format!("{i}/4")}))
            .unwrap_or(u64::MAX)
    }
    /// The last sixteenth at or before a frame.
    pub fn index(&self, frame: u64) -> u64 {
        let guess = self.0.display_beat(frame).unwrap_or_default() * 4.;
        let mut i = guess.max(0.) as u64;
        while i > 0 && self.frame(i) > frame {
            i -= 1;
        }
        while self.frame(i + 1) <= frame {
            i += 1;
        }
        i
    }
    /// The nearest line every `step` sixteenths, or the frame itself.
    pub fn snap(&self, frame: u64, step: usize) -> u64 {
        if step == 0 {
            return frame;
        }
        let step = step as u64;
        let left = self.index(frame) / step * step;
        let [a, b] = [self.frame(left), self.frame(left + step)];
        if b.abs_diff(frame) < a.abs_diff(frame) {
            b
        } else {
            a
        }
    }
}

fn grid<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Grid, D::Error> {
    let (rate, frames, tempo): (u32, u64, Value) = Deserialize::deserialize(input)?;
    let mut timing = serde_json::json!({});
    if !tempo.is_null() {
        timing["tempo"] = tempo.clone();
    }
    philoop_music::Clock::new(rate, frames, &timing)
        .map(|clock| Grid(clock, tempo))
        .map_err(serde::de::Error::custom)
}

/// A Playlist song as FL Studio's windows show it. `view` holds the Channel
/// rack in order, the patterns with their automatic lengths, the pattern
/// clips on their Playlist tracks, the named or muted Playlist tracks, the
/// mixer (Master, then the inserts), the markers in ticks and the audio
/// clips on their Playlist tracks, with each pattern clip's frames and
/// miniature. The song's `tracks` are its mixer strips, with the waveforms.
#[derive(Deserialize)]
#[serde(try_from = "PageProjection")]
pub struct Pages {
    pub playlist: philoop_music::playlist::Playlist,
    pub clock: philoop_music::Clock,
    /// The partial score the desktop previews an edit on.
    pub score: Value,
    pub view: philoop::PlaylistView,
}

#[derive(Deserialize)]
struct PageProjection {
    #[serde(deserialize_with = "playlist_clock")]
    pub clock: philoop_music::Clock,
    score: Value,
    #[serde(flatten)]
    view: philoop::PlaylistView,
}
impl TryFrom<PageProjection> for Pages {
    type Error = anyhow::Error;
    fn try_from(data: PageProjection) -> anyhow::Result<Self> {
        Ok(Self {
            playlist: philoop_music::playlist::Playlist::read(&data.score)?,
            score: data.score,
            clock: data.clock,
            view: data.view,
        })
    }
}

fn playlist_clock<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<philoop_music::Clock, D::Error> {
    let (rate, frames, tempo): (u32, u64, Value) = Deserialize::deserialize(input)?;
    let mut timing = serde_json::json!({});
    if !tempo.is_null() {
        timing["tempo"] = tempo;
    }
    philoop_music::Clock::new(rate, frames, &timing).map_err(serde::de::Error::custom)
}

#[derive(Deserialize, Clone, PartialEq, Eq)]
pub struct Region {
    pub name: String,
    pub start: u64,
    pub end: u64,
}

/// A mixer strip of a Playlist song: Master, then the inserts by number,
/// with the notes and audio clips that play through it.
#[derive(Deserialize)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub instrument: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub instruments: Vec<String>,
    #[serde(default)]
    pub processors: Vec<String>,
    pub gain: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub notes: Vec<Note>,
    pub clips: Vec<Clip>,
}

#[derive(Deserialize, Clone, PartialEq)]
pub struct Note {
    pub id: String,
    pub start: u64,
    pub end: u64,
    pub pitch: i32,
    pub velocity: i32,
}

/// An audio clip as the Playlist window draws it, with its waveform.
#[derive(Deserialize)]
#[allow(dead_code)]
pub struct Clip {
    pub id: String,
    pub name: String,
    pub start: u64,
    pub end: u64,
    pub wave: Vec<f32>,
    #[serde(default)]
    pub offset: u64,
    #[serde(default = "unit_speed")]
    pub speed: f64,
}

fn unit_speed() -> f64 {
    1.
}

#[test]
fn omitted_clip_speed_is_distinct_from_a_hold() {
    let mut row = serde_json::json!({"id":"clip","name":"take","start":0,"end":8,"wave":[]});
    assert_eq!(
        serde_json::from_value::<Clip>(row.clone()).unwrap().speed,
        1.
    );
    row["speed"] = 0.into();
    assert_eq!(serde_json::from_value::<Clip>(row).unwrap().speed, 0.);
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub default_effort: String,
}

#[derive(Clone, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub model: String,
    pub model_name: String,
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub custom_model: bool,
    #[serde(default)]
    pub models: Vec<ModelOption>,
    #[serde(default)]
    pub custom_efforts: Vec<String>,
    #[serde(default)]
    pub install_url: Option<String>,
    pub package: String,
    pub entry: Option<String>,
    pub managed: bool,
    pub occupied: bool,
}

pub fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
}

pub fn effort_label(effort: &str) -> &'static str {
    match effort {
        "" => "Default",
        "none" => "None",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "XHigh",
        "max" => "Max",
        "ultra" => "Ultra",
        _ => "Custom",
    }
}

impl Provider {
    pub fn supports(&self, model: &str) -> Option<ModelOption> {
        if self.models.is_empty() {
            (self.model == model).then(|| ModelOption {
                id: self.model.clone(),
                name: self.model_name.clone(),
                efforts: vec![],
                default_effort: String::new(),
            })
        } else {
            self.models.iter().find(|m| m.id == model).cloned()
        }
    }

    pub fn available_efforts(&self) -> &[String] {
        if self.custom_model {
            &self.custom_efforts
        } else if let Some(opt) = self.models.iter().find(|m| m.id == self.model) {
            &opt.efforts
        } else {
            &[]
        }
    }

    pub fn display_model(&self) -> String {
        if self.effort.is_empty() {
            self.model_name.clone()
        } else {
            format!("{} ({})", self.model_name, effort_label(&self.effort))
        }
    }

    pub fn select_model(&mut self, model: &str) -> bool {
        let Some(opt) = self.supports(model) else {
            return false;
        };
        let keep = opt.efforts.iter().any(|e| e == &self.effort);
        self.model = opt.id;
        self.model_name = opt.name;
        self.custom_model = false;
        if !keep {
            self.effort = opt.default_effort;
        }
        true
    }

    pub fn select_custom_model(&mut self, model: &str) -> bool {
        let id = model.trim();
        if !valid_model_id(id) {
            return false;
        }
        if self.select_model(id) {
            return true;
        }
        let keep = self.custom_efforts.iter().any(|e| e == &self.effort);
        self.model = id.to_owned();
        self.model_name = id.to_owned();
        self.custom_model = true;
        if !keep {
            self.effort.clear();
        }
        true
    }

    pub fn select_effort(&mut self, effort: &str) -> bool {
        let allowed = self.available_efforts();
        if allowed.is_empty() {
            if effort.is_empty() {
                self.effort.clear();
                return true;
            }
            return false;
        }
        if allowed.iter().any(|e| e == effort) {
            self.effort = effort.to_owned();
            return true;
        }
        false
    }
}

#[derive(Deserialize, Default)]
pub struct Catalog {
    pub items: Vec<Provider>,
    pub root: PathBuf,
    pub node: Option<String>,
    pub npm: Option<String>,
    pub ticket: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Event {
    #[serde(skip)]
    completed: bool,
    pub load_id: Option<u64>,
    closed: bool,
    pub song: Option<Song>,
    pub status: Option<String>,
    pub error: Option<String>,
    pub exported: bool,
    pub opened: bool,
    /// The song opened from its last backup, so its changes are unsaved.
    pub reverted: bool,
    pub created: Vec<String>,
    pub studio: Option<Value>,
    pub receipt: Option<Value>,
    #[serde(skip)]
    pub direct: bool,
    #[serde(skip)]
    pub refresh: bool,
    #[serde(skip)]
    pub save_finished: bool,
    #[serde(skip)]
    pub inspection_id: Option<String>,
    pub studio_error: Option<String>,
    // The answer to a message check, prepared or refused.
    #[serde(skip)]
    pub reviewed: bool,
    pub review: Option<Value>,
    pub reply: Option<String>,
    // The harness's activity and standard error, kept apart from its reply.
    pub log: Option<String>,
    // What a running harness is doing now.
    pub step: Option<String>,
    pub listening: Option<String>,
    pub started: bool,
    pub finished: bool,
    pub success: Option<bool>,
    pub catalog: Option<Catalog>,
    pub setup_message: Option<String>,
    pub setup_failed: bool,
    pub setup_finished: bool,
    pub saved_song: Option<PathBuf>,
    pub saved_digest: Option<String>,
    pub digest: Option<String>,
    pub title: Option<String>,
    #[serde(skip)]
    pub working: Option<philoop::untitled::Working>,
}

#[cfg(test)]
pub fn background_command(path: PathBuf) -> Command {
    philoop_engine::helper(path)
}

pub struct Bridge {
    writer: Option<std::thread::JoinHandle<()>>,
    pending: usize,
    inspections: usize,
    fence: philoop::harness::Fence,
    pub grants: philoop::Grants,
    commands: Option<std::sync::mpsc::Sender<Value>>,
    pub events: Receiver<Event>,
    requested: u64,
    received: u64,
    candidate: Option<Event>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.close();
    }
}

impl Bridge {
    pub fn close(&mut self) {
        self.fence.revoke();
        self.commands.take();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
    pub fn unsettled(&self) -> bool {
        self.pending > 0
    }
    // A cancelled read still drains before shutdown. It cannot write to
    // the old project or prevent the next load on this same serial worker.
    pub fn blocks_switch(&self) -> bool {
        self.pending > self.inspections
    }
    pub fn revoke(&self) {
        self.fence.revoke()
    }

    pub fn start(ctx: Context) -> std::io::Result<Self> {
        let (commands, writer) = channel::<Value>();
        let (tx, events) = channel();
        let desk = philoop::Desk::default();
        let grants = desk.grants.clone();
        let harness = philoop::harness::Harness::default();
        let fence = harness.fence();
        let owner = std::thread::Builder::new()
            .name("Philoop authoring".into())
            .spawn(move || author(desk, harness, writer, tx, ctx))?;
        Ok(Self {
            writer: Some(owner),
            pending: 0,
            inspections: 0,
            fence,
            grants,
            commands: Some(commands),
            events,
            requested: 0,
            received: 0,
            candidate: None,
        })
    }

    pub fn opening(&self) -> bool {
        self.requested != self.received
    }

    /// The authoring pipe replies to loads in order. Only expose a workspace
    /// once its following requests have settled. A failed load leaves the worker
    /// on the last successful workspace, so retain that exact reply.
    pub fn settle(&mut self, mut event: Event) -> Option<Event> {
        if event.completed {
            self.pending -= 1;
            if event.inspection_id.is_some() {
                self.inspections -= 1;
            }
        }
        if event.closed {
            self.received = self.requested;
            self.candidate = None;
            return Some(event);
        }
        let Some(id) = event.load_id else {
            return (!event.opened).then_some(event);
        };
        if id <= self.received || id > self.requested {
            return None;
        }
        self.received = id;
        if self.opening() {
            if event.opened {
                self.candidate = Some(event);
            }
            return None;
        }
        if let Some(mut previous) = self.candidate.take() {
            if !event.opened {
                previous.error = event.error.take();
                return Some(previous);
            }
        }
        Some(event)
    }

    pub fn send(&mut self, mut message: Value) -> std::io::Result<()> {
        let load = matches!(message["op"].as_str(), Some("new" | "open" | "demo"));
        if load {
            message["load_id"] = Value::from(self.requested + 1);
        }
        if message["op"] == "cancel_harness" {
            self.revoke()
        }
        let inspection = inspection_id(&message).is_some();
        self.commands.as_ref().unwrap().send(message).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Authoring bridge closed")
        })?;
        self.pending += 1;
        if inspection {
            self.inspections += 1;
        }
        if load {
            self.requested += 1;
        }
        Ok(())
    }
}

fn inspection_id(cmd: &Value) -> Option<&str> {
    cmd["inspection_id"]
        .as_str()
        .filter(|_| cmd["op"] == "source")
}

fn author(
    mut desk: philoop::Desk,
    mut harness: philoop::harness::Harness,
    rx: Receiver<Value>,
    tx: std::sync::mpsc::Sender<Event>,
    ctx: Context,
) {
    let emit =
        |data: Value, command: Option<&Value>, working: Option<philoop::untitled::Working>| {
            let mut event: Event = serde_json::from_value(data).unwrap_or_else(|e| Event {
                error: Some(format!("Invalid authoring response. {e}")),
                ..Default::default()
            });
            event.completed = command.is_some();
            event.direct = command.is_some_and(|cmd| cmd["direct"] == true);
            event.refresh = command.is_some_and(|cmd| cmd["op"] == "refresh");
            event.save_finished = command.is_some_and(|cmd| cmd["op"] == "save_song");
            event.inspection_id = command.and_then(inspection_id).map(str::to_owned);
            event.reviewed = command.is_some_and(|cmd| cmd["op"] == "review");
            event.working = working;
            let sent = tx.send(event).is_ok();
            ctx.request_repaint();
            sent
        };
    loop {
        // Check a running harness often enough for its reply to read as live.
        let wait = if harness.running() { 50 } else { 160 };
        match rx.recv_timeout(std::time::Duration::from_millis(wait)) {
            Ok(cmd) => {
                let op = cmd["op"].as_str().unwrap_or_default();
                let source = matches!(
                    op,
                    "source"
                        | "read_python"
                        | "change"
                        | "authorize"
                        | "processor_undo"
                        | "processor_redo"
                        | "controls"
                );
                let response = harness.handle(&mut desk, &cmd);
                let working = if response.is_ok() {
                    desk.take_working()
                } else {
                    None
                };
                let result = match response {
                    Ok(mut v) if source => {
                        v["base"] = cmd["token"].clone();
                        if matches!(op, "change" | "controls") && v["token"].is_string() {
                            // Refresh the exact saved baseline off the UI thread.
                            // Do not turn a failed read into a failed build.
                            match desk.request(
                                &serde_json::json!({"op":"source","token":v["token"]}),
                                true,
                            ) {
                                Ok(updated) => v["updated"] = updated,
                                Err(e) => {
                                    v["refresh_error"] = Value::String(format!(
                                        "Saved. Copy your draft before reloading. {e:#}"
                                    ))
                                }
                            }
                        }
                        serde_json::json!({"studio":v,"status":v["status"]})
                    }
                    Ok(v) => v,
                    Err(e) if source => {
                        let status = match op {
                            "change" => "Sound change failed",
                            "source" => "Could not load sound source",
                            _ => "Sound request failed",
                        };
                        serde_json::json!({"studio_error":format!("{e:#}"),"status":status})
                    }
                    Err(e) if matches!(op, "install_harness" | "discover_harnesses") => {
                        serde_json::json!({
                            "setup_failed":true,"setup_finished":true,"setup_message":format!("{e:#}")
                        })
                    }
                    Err(e) => {
                        let title = match op {
                            "export" => Some("WAV export failed"),
                            "save_song" => Some("Save song failed"),
                            _ => None,
                        };
                        let message = match title {
                            Some(title) => format!("{title}. {e:#}"),
                            None => format!("{e:#}"),
                        };
                        let status = title
                            .or_else(|| message.lines().next())
                            .unwrap_or("Request failed");
                        serde_json::json!({
                            "error":message, "status":status, "load_id":cmd["load_id"],
                            "finished":op=="run_harness", "exported":op=="export"
                        })
                    }
                };
                if !emit(result, Some(&cmd), working) {
                    return;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            Err(_) => {}
        }
        let progress = match harness.poll(&mut desk) {
            Ok(Some(v)) => v,
            Err(e) => serde_json::json!({"error":format!("{e:#}"),"finished":true}),
            Ok(None) => continue,
        };
        if !emit(progress, None, None) {
            return;
        }
    }
}
