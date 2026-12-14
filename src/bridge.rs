//! One Rust authoring worker. Session gestures and Stop bypass it.
use eframe::egui::Context;
use serde::Deserialize;
use serde_json::Value;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

#[derive(Deserialize)]
pub struct Song {
    pub title: String,
    pub workspace: PathBuf,
    pub token: String,
    pub rate: u64,
    pub frames: u64,
    pub bpm: String,
    pub undo: bool,
    pub redo: bool,
    pub regions: Vec<Region>,
    pub tracks: Vec<Track>,
    pub ticks: Vec<u64>,
}

#[derive(Deserialize, Clone, PartialEq, Eq)]
pub struct Region {
    pub name: String,
    pub start: u64,
    pub end: u64,
}

#[derive(Deserialize)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub instrument: Option<String>,
    #[serde(default)]
    pub instruments: Vec<String>,
    #[serde(skip)]
    pub index: crate::model::Index,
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

#[derive(Deserialize)]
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

#[derive(Clone, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub model: String,
    pub model_name: String,
    pub install_note: Option<String>,
    pub package: String,
    pub entry: Option<String>,
    pub managed: bool,
    pub occupied: bool,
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
    pub load_id: Option<u64>,
    closed: bool,
    pub song: Option<Song>,
    pub status: Option<String>,
    pub error: Option<String>,
    pub exported: bool,
    pub opened: bool,
    pub take: bool,
    pub created: Vec<String>,
    pub report: Option<Value>,
    pub studio: Option<Value>,
    pub studio_error: Option<String>,
    pub review: Option<Value>,
    pub reply: Option<String>,
    pub listening: Option<String>,
    pub finished: bool,
    pub catalog: Option<Catalog>,
    pub setup_message: Option<String>,
    pub setup_failed: bool,
    pub setup_finished: bool,
    pub path: PathBuf,
}

pub fn python() -> PathBuf {
    if let Some(path) = std::env::var_os("ROOMFUL_PYTHON") {
        return path.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    for root in exe.ancestors().skip(1).take(if cfg!(test) { 4 } else { 3 }) {
        let interpreter = root.join(if cfg!(windows) {
            ".venv/Scripts/python.exe"
        } else {
            ".venv/bin/python"
        });
        if interpreter.is_file() {
            return interpreter;
        }
    }
    PathBuf::from(if cfg!(windows) {
        "python.exe"
    } else {
        "python3"
    })
}

pub fn python_command() -> Command {
    background_command(python())
}

pub fn background_command(path: PathBuf) -> Command {
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

pub struct Bridge {
    #[cfg(test)]
    writer: std::thread::JoinHandle<()>,
    pub grants: roomful::Grants,
    commands: std::sync::mpsc::Sender<Value>,
    pub events: Receiver<Event>,
    requested: u64,
    received: u64,
    candidate: Option<Event>,
}

impl Bridge {
    #[cfg(test)]
    pub fn shutdown(self) {
        drop(self.commands);
        self.writer.join().unwrap();
    }

    pub fn start(ctx: Context) -> std::io::Result<Self> {
        let (commands, writer) = channel::<Value>();
        let (tx, events) = channel();
        let desk = roomful::Desk::default();
        let grants = desk.grants.clone();
        let _writer = std::thread::Builder::new()
            .name("Roomful authoring".into())
            .spawn(move || author(desk, writer, tx, ctx))?;
        Ok(Self {
            #[cfg(test)]
            writer: _writer,
            grants,
            commands,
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
        let load = matches!(
            message["op"].as_str(),
            Some("new" | "open" | "demo" | "fork")
        );
        if load {
            message["load_id"] = Value::from(self.requested + 1);
        }
        self.commands.send(message).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Authoring bridge closed")
        })?;
        if load {
            self.requested += 1;
        }
        Ok(())
    }
}

// The only production Python entry point. No implicit retry or fallback.
// A separate trusted command can explicitly export an old Python project.
fn legacy_export(desk: &roomful::Desk, cmd: &Value) -> anyhow::Result<Value> {
    use std::io::Write;
    desk.view(cmd)?;
    let mut child = python_command()
        .args([
            "-I",
            "-c",
            r#"
import json,sys
from pathlib import Path
import endpin as ep
from roomful.project import export_wav
cmd=json.load(sys.stdin.buffer)
path=Path(cmd['workspace'].removeprefix(chr(92)*2+'?'+chr(92)))
p=ep.Workspace(path).snapshot(expected=cmd['token'],verify=True)['project']
bounds,=ep.route(p,cmd['regions'] or [[0,p['frames']]])
export_wav(p,path.parent,bounds,Path(cmd['path']))
"#,
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let mut input = cmd.clone();
    input["workspace"] = serde_json::json!(desk.path()?);
    let written = child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes());
    let output = child.wait_with_output()?;
    written?;
    anyhow::ensure!(
        output.status.success(),
        "Legacy export failed. {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::json!({"exported":true,"status":"Exported legacy WAV"}))
}

fn author(
    mut desk: roomful::Desk,
    rx: Receiver<Value>,
    tx: std::sync::mpsc::Sender<Event>,
    ctx: Context,
) {
    let mut harness = roomful::harness::Harness::default();
    let emit = |data: Value| {
        let mut event = serde_json::from_value(data).unwrap_or_else(|e| Event {
            error: Some(format!("Invalid authoring response. {e}")),
            ..Default::default()
        });
        if let Some(s) = &mut event.song {
            s.reindex()
        }
        let sent = tx.send(event).is_ok();
        ctx.request_repaint();
        sent
    };
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(160)) {
            Ok(cmd) => {
                let op = cmd["op"].as_str().unwrap_or_default();
                let source = matches!(
                    op,
                    "source"
                        | "change"
                        | "authorize"
                        | "processor_undo"
                        | "processor_redo"
                        | "controls"
                );
                let response = if op == "legacy_export" {
                    legacy_export(&desk, &cmd)
                } else {
                    harness.handle(&mut desk, &cmd)
                };
                let result = match response {
                    Ok(v) if source => serde_json::json!({"studio":v,"status":v["status"]}),
                    Ok(v) => v,
                    Err(e) if source => serde_json::json!({"studio_error":format!("{e:#}")}),
                    Err(e) if matches!(op, "install_harness" | "discover_harnesses") => {
                        serde_json::json!({
                            "setup_failed":true,"setup_finished":true,"setup_message":format!("{e:#}")
                        })
                    }
                    Err(e) => serde_json::json!({"error":format!("{e:#}"),"load_id":cmd["load_id"],
                        "finished":op=="run_harness","exported":matches!(op,"export"|"legacy_export")}),
                };
                if !emit(result) {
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
        if !emit(progress) {
            return;
        }
    }
}
