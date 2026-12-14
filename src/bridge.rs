//! One private child. Only UTF-8 JSON data crosses the pipes.
use eframe::egui::Context;
use serde::Deserialize;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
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
    pub live_frames: u64,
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
    pub song: Option<Song>,
    pub status: Option<String>,
    pub error: Option<String>,
    pub stopped: bool,
    pub exported: bool,
    pub opened: bool,
    pub take: bool,
    pub created: Vec<String>,
    pub frame: Option<u64>,
    pub serial: u64,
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

fn python() -> PathBuf {
    if let Some(path) = std::env::var_os("ROOMFUL_PYTHON") {
        return path.into();
    }
    let exe = std::env::current_exe().unwrap_or_default();
    for root in exe.ancestors().skip(1).take(3) {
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

pub struct Bridge {
    child: Child,
    pub events: Receiver<Event>,
}

impl Bridge {
    pub fn start(ctx: Context) -> std::io::Result<Self> {
        let mut cmd = Command::new(python());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let mut child = cmd
            .args(["-I", "-u", "-m", "roomful.bridge"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().unwrap();
        let (tx, events) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let event = serde_json::from_str(&line).unwrap_or_else(|err| Event {
                    error: Some(format!("Invalid response from Endpin bridge. {err}")),
                    ..Default::default()
                });
                if tx.send(event).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            let _ = tx.send(Event {
                error: Some("Endpin bridge closed. Check the local Roomful installation.".into()),
                stopped: true,
                ..Default::default()
            });
            ctx.request_repaint();
        });
        Ok(Self { child, events })
    }

    pub fn send(&mut self, message: Value) -> std::io::Result<()> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{message}")
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        // wait closes the command pipe first. EOF lets the reader exit cleanly.
        let _ = self.child.wait();
    }
}
