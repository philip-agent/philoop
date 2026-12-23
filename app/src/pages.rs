use super::*;
use philoop_music::playlist::{commit_slots_edits, numbered_name, resolve_slots, Kind};
use std::path::Path;
mod saves;

pub(crate) enum Edit<'a> {
    AddTrack(Kind),
    LoadSample {
        track: &'a str,
        file: &'a Path,
    },
    Import {
        path: &'a Path,
        start: u64,
        track: Option<&'a str>,
    },
    Send {
        track: &'a str,
        to: &'a str,
    },
    SendToNewBus(&'a str),
    Output {
        track: &'a str,
        to: &'a str,
    },
    EffectSwitches {
        track: &'a str,
        enabled: &'a [bool],
    },
    CloneTrack(&'a str),
    DeleteTrack(&'a str),
    Marker {
        name: &'a str,
        tick: u64,
    },
    Tempo(u64),
    Control(editor::Control<'a>),
    Command(Value),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EditKind {
    Planned,
    Control,
    File,
    History,
}

pub(crate) struct PendingEdit {
    kind: EditKind,
    command: Value,
}

impl PendingEdit {
    fn new(command: Value) -> anyhow::Result<Self> {
        let kind = match command["op"].as_str().unwrap_or_default() {
            "undo" | "redo" => EditKind::History,
            op if op == "import" || philoop::FILED.contains(&op) => EditKind::File,
            op if philoop::PLANNED.contains(&op) => EditKind::Planned,
            op => anyhow::bail!("Unknown Playlist edit {op}"),
        };
        for field in ["direct", "token", "gesture", "preview"] {
            anyhow::ensure!(
                command.get(field).is_none(),
                "The Playlist editor manages {field}"
            );
        }
        Ok(Self { kind, command })
    }

    pub(crate) fn request(&self, token: &str) -> Value {
        let mut request = self.command.clone();
        request["token"] = json!(token);
        request["direct"] = json!(true);
        request
    }

    fn previewable(&self) -> bool {
        matches!(self.kind, EditKind::Planned | EditKind::Control)
    }
}

impl From<Value> for Edit<'_> {
    fn from(cmd: Value) -> Self {
        Self::Command(cmd)
    }
}

impl Edit<'_> {
    fn prepare(
        self,
        pages: &authoring_bridge::Pages,
    ) -> anyhow::Result<(PendingEdit, Option<PendingEdit>)> {
        let send = |track: &str, to: &str| json!({"op":"send","track":track,"to":to});
        let cmd = match self {
            Self::AddTrack(kind) => json!({"op":"add_track","kind":kind}),
            Self::LoadSample { track, file } => {
                json!({"op":"load_sample","track":track,"file":file})
            }
            Self::Import { path, start, track } => {
                let mut cmd = json!({"op":"import","path":path,"start":start});
                if let Some(track) = track {
                    cmd["track"] = json!(track);
                }
                cmd
            }
            Self::Send { track, to } => send(track, to),
            Self::SendToNewBus(track) => {
                let name = numbered_name(&pages.score, "Bus");
                let id = pages.playlist.track_id(&pages.score, &name);
                let bus = json!({"op":"add_track","kind":Kind::Bus,"id":id,"name":name});
                return Ok((
                    PendingEdit::new(bus)?,
                    Some(PendingEdit::new(send(track, &id))?),
                ));
            }
            Self::Output { track, to } => json!({"op":"track","track":track,"output":to}),
            Self::EffectSwitches { track, enabled } => {
                let list = &pages.playlist;
                let mut slots = resolve_slots(&pages.score, &list.bypassed, &list.fx, track);
                for (slot, &on) in slots.iter_mut().zip(enabled) {
                    if let Some((_, active, _)) = slot {
                        *active = on;
                    }
                }
                let edits = commit_slots_edits(track, &slots, &list.bypassed, &list.fx);
                json!({"op":"arrange","edits":edits})
            }
            Self::CloneTrack(track) => json!({"op":"clone_track","track":track}),
            Self::DeleteTrack(track) => json!({"op":"delete_track","track":track}),
            Self::Marker { name, tick } => {
                json!({"op":"arrange","edits":[{"path":["playlist","markers",name],"value":tick}]})
            }
            Self::Tempo(milli) => json!({"op":"tempo","bpm":philoop::tempo_value(milli)}),
            Self::Control(control) => {
                return Ok((
                    PendingEdit {
                        kind: EditKind::Control,
                        command: control.edit(),
                    },
                    None,
                ));
            }
            Self::Command(cmd) => {
                editor::Control::reject_raw(&cmd)?;
                cmd
            }
        };
        Ok((PendingEdit::new(cmd)?, None))
    }
}

#[derive(Default)]
pub struct Editor {
    pub(crate) saves: saves::Saves,
    pub(crate) failed: String,
    pub(crate) needs_refresh: bool,
    undo: Vec<String>,
    redo: Vec<String>,
    gesture_epoch: u64,
    pressed: Option<u64>,
    #[cfg(test)]
    pub probes: std::collections::HashMap<String, Pos2>,
}

impl Editor {
    pub(super) fn cancel_drag(&mut self) {
        self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
    }
    pub(crate) fn track_press(&mut self, ctx: &Context) {
        ctx.input(|i| {
            if i.pointer.any_pressed() {
                self.pressed = Some(self.gesture_epoch);
            } else if !i.pointer.any_down() && !i.pointer.any_released() {
                self.pressed = None;
            }
        });
    }
    pub fn restore_history(&mut self, undo: Vec<String>, redo: Vec<String>) {
        self.undo = undo;
        self.redo = redo;
    }
    pub fn history(&self, undo: bool) -> Option<String> {
        if undo {
            self.undo.last()
        } else {
            self.redo.last()
        }
        .cloned()
    }
    pub fn record(&mut self, v: &Value) {
        if v["reversible"] != true || v["base"] == v["token"] {
            return;
        }
        let Some(token) = v["token"].as_str() else {
            return;
        };
        philoop_music::advance_history(
            &mut self.undo,
            &mut self.redo,
            token.into(),
            v["target"].as_str(),
        );
    }
    pub(crate) fn probe(&mut self, _key: &str, _pos: Pos2) {
        #[cfg(test)]
        self.probes.insert(_key.into(), _pos);
    }
}
