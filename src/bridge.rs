//! One private child. Only UTF-8 JSON data crosses the pipes.
use eframe::egui::Context;
use serde::Deserialize;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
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
    #[serde(default)]
    pub speed: f64,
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
    writer: std::thread::JoinHandle<std::io::Result<std::process::ExitStatus>>,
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
        assert!(self.writer.join().unwrap().unwrap().success());
    }

    pub fn start(ctx: Context) -> std::io::Result<Self> {
        let mut cmd = python_command();
        let mut child = cmd
            .args(["-I", "-u", "-m", "roomful.bridge"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        // Export and agent I/O cannot hold up a Stop or the next drag.
        let (commands, writer) = channel::<Value>();
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let _writer = std::thread::spawn(move || {
            for cmd in writer {
                if writeln!(stdin, "{cmd}").is_err() {
                    break;
                }
            }
            drop(stdin);
            child.wait()
        });
        let (tx, events) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let mut event = serde_json::from_str(&line).unwrap_or_else(|err| Event {
                    error: Some(format!("Invalid response from Endpin bridge. {err}")),
                    ..Default::default()
                });
                if let Some(song) = &mut event.song {
                    song.reindex()
                }
                if tx.send(event).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            let _ = tx.send(Event {
                closed: true,
                error: Some("Endpin bridge closed. Check the local Roomful installation.".into()),
                ..Default::default()
            });
            ctx.request_repaint();
        });
        Ok(Self {
            #[cfg(test)]
            writer: _writer,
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
    /// once its following requests have settled. A failed load leaves Python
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
