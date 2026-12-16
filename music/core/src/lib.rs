//! Native arrangement and transport over a verified Philoop workspace.
// Keep the public import in the v1 instrument file byte-identical to the
// archived source that earlier clients pinned in their projects.
extern crate self as endpin_session;
mod arrange;
mod tools;
use tools::batch;
pub mod alignment;
pub mod listening;
pub mod midi;
pub mod playlist;
pub mod starter;
pub mod takes;
pub use alignment::calibrate;
pub use listening::{analyze, compare_phrases};
pub use midi::{export_midi, import_midi, import_midi_track, import_notes, note_events, read_midi};
pub use takes::{capture, passes, punch};
mod program;
mod workspace;
pub use arrange::{arrange, beat_frame, span};
pub use time::Clock;
pub use workspace::{
    apply_edits, diff, difference, edit_history, export_session, graph_drafts, insert_channels,
    link_take, mix_graph, open_session, pair_takes, project, project_with_prints,
    project_with_registry, render, save_graph_draft, show_workspace, take_base, take_links,
    write_stem, Playback,
};
mod audio;
mod migration;
mod rides;
mod score;
mod selection;
mod stock;
mod store;
mod time;

use anyhow::{bail, ensure, Context, Result};
use audio::Audio;
pub use audio::{Processor, Registry};
pub use philoop_engine::session::{Delay, Effect, Output, Stop, Timing, Voice};
use score::{Keys, Score};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
};
use store::{Event, Group, History, Request, Store};

/// A valid release would upgrade an unapproved v1 workspace.
#[derive(Debug)]
pub struct UpgradeRequired;
impl std::fmt::Display for UpgradeRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("workspace upgrade requires authorization")
    }
}
impl std::error::Error for UpgradeRequired {}

struct Pending {
    action: String,
    redo: Vec<Group>,
    id: String,
    inverse: Vec<Value>,
    edits: Vec<Value>,
    version: u64,
}
struct Preview {
    id: String,
    inverse: Vec<Value>,
    edits: Vec<Value>,
}

pub struct Session {
    score: Score,
    root: PathBuf,
    actor: String,
    store: Store,
    changed_links: Option<Value>,
    history: History,
    eligible: (bool, bool),
    pending: VecDeque<Pending>,
    preview: Option<Preview>,
    version: u64,
    saved: u64,
    audio: Option<Audio>,
    stop: Stop,
    context_invalidated_at: Option<u64>,
    blocked: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.audio.is_some() {
            self.stop.stop();
            self.audio = None;
        }
    }
}

impl Session {
    /// Verify the workspace and all active inputs without running any processor or compiler.
    pub fn open_native(path: &Path, actor: &str, stop: Stop) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let (store, data, history) = Store::open(&path, actor)?;
        Ok(Self {
            score: Score::load(data)?,
            root: path
                .canonicalize()?
                .parent()
                .context("workspace parent")?
                .into(),
            actor: actor.into(),
            store,
            changed_links: None,
            eligible: history.availability(),
            history,
            pending: VecDeque::new(),
            preview: None,
            version: 1,
            saved: 1,
            audio: None,
            context_invalidated_at: None,
            stop,
            blocked: false,
        })
    }
    pub fn stop_handle(&self) -> Stop {
        self.stop.clone()
    }
    pub fn prepared(&self) -> bool {
        self.audio.as_ref().is_some_and(Audio::prepared)
    }
    /// Open an independent dry sink, or reuse the already running output.
    /// No song media, processor or routing is required for a reference.
    pub fn prepare_audition(&mut self, block: usize, output: Output) -> Result<()> {
        if self.audio.is_none() {
            self.audio = Some(Audio::reference(
                self.score.rate,
                &self.root,
                block,
                output,
                self.stop.clone(),
            )?);
        }
        Ok(())
    }
    pub fn prepare(&mut self, block: usize, output: Output, registry: Registry) -> Result<()> {
        ensure!(!self.prepared(), "session already prepared");
        // Release any reference-only sink before opening the song output.
        self.audio = None;
        self.audio = Some(Audio::prepare(
            &self.score,
            &self.root,
            block,
            output,
            registry,
            self.stop.clone(),
            self.version,
        )?);
        Ok(())
    }
    fn audio(&mut self) -> Result<&mut Audio> {
        self.audio.as_mut().context("prepare playback first")
    }
    pub fn pull(&mut self, frames: usize) -> Result<Vec<[f32; 2]>> {
        self.audio()?.engine.pull(frames)
    }
    pub fn capture(&mut self) -> Vec<[f32; 2]> {
        self.audio
            .as_mut()
            .map(|a| a.engine.capture())
            .unwrap_or_default()
    }
    pub fn audition_wav(&mut self, epoch: u64, path: &Path) -> Result<()> {
        self.audio()?.wav(epoch, path)
    }
    pub fn audition_voice(
        &mut self,
        epoch: u64,
        voice: Arc<dyn Voice>,
        duration: u64,
    ) -> Result<()> {
        self.audio()?.audition(
            epoch,
            philoop_engine::session::Source::Voice(voice),
            duration,
        )
    }
    pub fn span(&self, v: &Value) -> Result<[u64; 2]> {
        self.score.span(v)
    }
    pub fn retime(&self, v: &Value, frames: [u64; 2]) -> Result<Value> {
        self.score.clock.retime(&self.score.raw, v, frames)
    }
    pub fn receipt(&self, id: &str) -> Result<Value> {
        self.store.receipt(id)
    }
    /// Cold inspection only. Reads and checks historical inputs outside playback.
    pub fn preflight(&self) -> Result<Value> {
        ensure!(
            !self.blocked && self.pending.is_empty(),
            "wait for workspace recovery or outstanding writes"
        );
        self.store.preflight(&self.score.files)
    }
    /// Approve only this session's displayed, verified workspace and file pins.
    pub fn authorize_upgrade(&mut self, preflight: &Value) -> Result<()> {
        ensure!(
            self.store.schema == 1 && &self.preflight()? == preflight,
            "stale upgrade preflight"
        );
        self.store.approval = Some(Arc::new(preflight.clone()));
        Ok(())
    }
    pub fn object(&self, kind: &str, id: &str) -> Value {
        let Some(v) = self.score.raw[kind].get(id) else {
            return Value::Null;
        };
        let span = match kind {
            "regions" => self.span(v).ok(),
            "clips" | "notes" => self.span(&v["span"]).ok(),
            _ => None,
        };
        json!({"value":v,"span":span})
    }
    pub fn snapshot(&self) -> Value {
        let mut state = self.status();
        state["score"] = self.score.authored();
        state
    }
    /// Cumulative block counts and nanoseconds from the independent paced sink.
    pub fn timing(&self) -> Timing {
        self.audio
            .as_ref()
            .map(|a| a.engine.timing())
            .unwrap_or_default()
    }
    pub fn status(&self) -> Value {
        let s = self
            .audio
            .as_ref()
            .map(|a| a.engine.status())
            .unwrap_or_default();
        let undo = self.history.undo.last();
        let redo = self.history.redo.last();
        json!({
            "schema":self.store.schema, "upgrade_required":self.store.schema==1 && self.store.approval.is_none(),
            "upgrade_authorized":self.store.approval.is_some(),
            "token": self.store.token(), "version": self.version,
            "saved": self.saved, "pending": self.pending.len(),
            "frames": self.score.frames, "rate": self.score.rate,
            "playing": s.playing, "starting": s.starting, "frame": s.position,
            "repeat": s.repeat, "visit": s.visit, "iteration": s.iteration,
            "output": s.clock, "applied": s.revision, "applied_at": s.applied_at,
            "started_at":s.started_at, "fault":s.fault, "fault_at":s.fault_at,
            "missed": s.misses, "gaps": s.gaps, "failed": s.failed,
            "capture_dropped": s.capture_dropped, "epoch": self.stop.epoch(),
            "context_invalidated":self.context_invalidated_at.is_some(),
            "context_invalidated_at":self.context_invalidated_at,
            "can_undo": self.eligible.0,
            "can_redo": self.eligible.1,
            "undo_target": undo.map(|g| &g.id), "redo_target": redo.map(|g| &g.id),
            "blocked": self.blocked
        })
    }
    fn transport(&mut self, op: &str, cmd: &Value) -> Result<()> {
        ensure!(self.prepared(), "prepare playback first");
        let epoch = cmd["epoch"]
            .as_u64()
            .context("capture stop epoch before queuing transport")?;
        ensure!(epoch == self.stop.epoch(), "stale transport request");
        if op == "repeat" {
            let repeat = cmd["repeat"].as_bool().context("repeat flag")?;
            if repeat
                && self
                    .audio()?
                    .selection
                    .as_ref()
                    .is_some_and(|s| s.epoch == epoch && s.dirty)
            {
                self.stop.stop();
                self.context_invalidated_at = Some(self.version);
                bail!("selection history changed, start playback again");
            }
            let a = self.audio()?;
            a.engine.set_repeat(epoch, repeat)?;
            a.repeat = repeat;
            return Ok(());
        }
        let context = cmd
            .get("context")
            .map_or(Ok(false), |v| v.as_bool().context("context flag"))?;
        let stop = self.stop.clone();
        let guard = if context {
            ensure!(cmd["version"] == self.version, "stale selection version");
            ensure!(
                cmd.get("expected").is_none_or(|v| v == &self.store.token()),
                "stale selection token"
            );
            Some(self.store.priming(stop.clone(), epoch)?)
        } else {
            None
        };
        let visits = if let Some(v) = cmd.get("visits") {
            let list = v.as_array().context("expected visits")?;
            ensure!((1..=65536).contains(&list.len()), "invalid visit count");
            list.iter()
                .map(|v| self.span(v))
                .collect::<Result<Vec<_>>>()?
        } else if op == "seek" {
            self.audio()?.visits.clone()
        } else {
            vec![[0, self.score.frames]]
        };
        let preview_start = if context { self.preview_start() } else { None };
        let a = self.audio()?;
        let visit = cmd
            .get("visit")
            .map_or(Ok(0), |v| v.as_u64().context("visit"))? as usize;
        let start = visits.get(visit).context("unknown visit")?[0];
        let frame = cmd
            .get("frame")
            .map_or(Ok(start), |v| v.as_u64().context("frame"))?;
        let repeat = cmd
            .get("repeat")
            .map_or(Ok(op == "seek" && a.repeat), |v| {
                v.as_bool().context("repeat")
            })?;
        if context {
            let queued_at = a.engine.status().clock;
            a.engine
                .play_context_from(epoch, visits.clone(), repeat, visit, frame)?;
            drop(guard);
            ensure!(stop.epoch() == epoch, "selection cancelled");
            let mut selection = selection::Selection::new(epoch, &visits, visit, queued_at);
            selection.preview_start = preview_start;
            a.selection = Some(selection);
        } else {
            a.engine
                .play_from(epoch, visits.clone(), repeat, visit, frame)?;
            a.selection = None;
        }
        a.visits = visits;
        a.repeat = repeat;
        self.context_invalidated_at = None;
        Ok(())
    }
    /// File-only check for a manual client before it submits a gesture
    /// or asks for samples. Never called by playback or a render callback.
    pub fn monitor_head(&self) -> Result<String> {
        self.store.monitor_head(&self.pending)
    }
    pub fn operation_id(&self, gesture: &str) -> String {
        format!(
            "{:x}",
            Sha256::digest(json!([self.actor, gesture]).to_string().as_bytes())
        )
    }
    fn reply(&self, edits: &[Value], operation: Option<&str>) -> Value {
        json!({"version":self.version,"token":self.store.token(),"edits":edits,"operation":operation})
    }
    pub fn command(&mut self, cmd: Value) -> Result<Value> {
        let op = cmd["op"].as_str().context("missing op")?;
        if op == "stop" {
            self.stop.stop();
            return Ok(self.reply(&[], None));
        }
        ensure!(!self.blocked, "workspace unavailable, poll or reopen");
        if matches!(op, "play" | "seek" | "repeat") {
            self.transport(op, &cmd)?;
            return Ok(self.reply(&[], None));
        }
        ensure!(cmd["version"] == self.version, "stale edit version");
        if op == "cancel" && self.preview.is_none() {
            return Ok(self.reply(&[], None));
        }
        let mut target = None;
        let mut id = String::new();
        let mut gesture_id = String::new();
        let mut action = "edit";
        let mut edits = match op {
            "undo" | "redo" => {
                let stack = if op == "undo" {
                    &self.history.undo
                } else {
                    &self.history.redo
                };
                let g = stack
                    .last()
                    .with_context(|| format!("nothing to {op} for this editor"))?;
                ensure!(
                    self.history.eligible(g),
                    "conflict: intervening change overlaps {op} target {}",
                    g.id
                );
                if let Some(expected) = cmd.get("target") {
                    ensure!(expected == &g.id, "conflict: {op} target changed");
                }
                target = Some(g.clone());
                action = op;
                gesture_id = match cmd.get("gesture") {
                    Some(v) => v
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .context("expected gesture ID")?
                        .to_owned(),
                    None => uuid::Uuid::new_v4().to_string(),
                };
                id = self.operation_id(&gesture_id);
                ensure!(
                    !self.history.seen.contains(&id),
                    "gesture already submitted: {id}"
                );
                if op == "undo" {
                    g.inverse.clone()
                } else {
                    g.edits.clone()
                }
            }
            "commit" | "audition" => {
                let gesture = cmd["gesture"]
                    .as_str()
                    .filter(|g| !g.trim().is_empty())
                    .context("unique gesture required")?;
                gesture_id = gesture.to_owned();
                id = self.operation_id(gesture);
                ensure!(
                    !self.history.seen.contains(&id),
                    "gesture already submitted: {id}"
                );
                ensure!(
                    self.preview.as_ref().is_none_or(|p| p.id == id),
                    "cancel the active audition first"
                );
                cmd["edits"].as_array().context("expected edits")?.clone()
            }
            "cancel" => vec![],
            _ => bail!("unknown operation {op}"),
        };
        let durable = matches!(op, "commit" | "undo" | "redo");
        ensure!(!durable || self.pending.len() < 128, "save queue full");
        let was_solo = self.score.solos > 0;
        let mut keys = Keys::new();
        let mut diff = self
            .preview
            .as_ref()
            .map(|p| p.inverse.clone())
            .unwrap_or_default();
        // Undo the transient draft without validating an intermediate state.
        // A repair can be the only thing making an old score playable.
        let restore_preview = self
            .preview
            .as_ref()
            .map(|p| p.edits.as_slice())
            .unwrap_or_default();
        self.score.restore_with_keys(&diff, &mut keys);
        // Compose before applying. Every discarded path must keep its exact
        // stored representation, including decimal beats near frame boundaries.
        let final_group = (|| {
            if op == "cancel" {
                return Ok(Vec::new());
            }
            if matches!(op, "commit" | "audition") {
                edits = workspace::gesture(&self.score, &edits)?;
            }
            self.score.apply(&edits, &mut keys)
        })();
        let inverse = match final_group {
            Ok(inv) => inv,
            Err(e) => {
                self.score.restore(restore_preview);
                // An invalid channel layout must never keep an earlier audible
                // preview of this gesture active after the release failed.
                if e.is::<score::LayoutConflict>()
                    && self.preview.as_ref().is_some_and(|p| p.id == id)
                {
                    self.command(json!({"op":"cancel","version":self.version}))?;
                }
                return Err(e);
            }
        };
        let same = self.preview.as_ref().is_some_and(|p| p.edits == edits);
        let noop = op == "commit" && edits.is_empty();
        if noop && self.preview.is_none() {
            return Ok(self.reply(&[], None));
        }
        let needs_approval =
            durable && !noop && self.store.schema == 1 && self.store.approval.is_none();
        if same {
            diff.clear()
        } else if !noop {
            diff.extend_from_slice(&edits)
        }
        if let Some(audio) = &mut self.audio {
            if same {
                keys.clear()
            }
            if let Err(e) = audio.update(
                &self.score,
                &keys,
                was_solo != (self.score.solos > 0),
                self.version + 1,
                needs_approval,
            ) {
                if op == "cancel" {
                    // Cancelling must always discard the draft, even if a
                    // newly prepared sink cannot admit the prior media.
                    self.stop.stop();
                    self.audio = None;
                } else {
                    self.score.restore(&inverse);
                    self.score.restore(restore_preview);
                    return Err(e);
                }
            }
        }
        if needs_approval {
            self.score.restore(&inverse);
            self.score.restore(restore_preview);
            return Err(UpgradeRequired.into());
        }
        self.version += 1;
        self.preview = None;
        if op == "cancel" || noop {
            // A route started during audition may contain draft history.
            self.invalidate_prefix(&[], &[]);
        }
        if op == "audition" {
            self.preview = Some(Preview { id, inverse, edits })
        } else if durable && !noop {
            let group = target.unwrap_or_else(|| Group {
                id: id.clone(),
                edits: edits.clone(),
                inverse: inverse.clone(),
                sequence: self.store.seq + self.pending.len() as u64 + 1,
                changes_solo: false,
            });
            let req = Request {
                approval: if self.pending.is_empty() {
                    self.store.approval.clone()
                } else {
                    None
                },
                gesture: gesture_id,
                generation: self.store.generation,
                expected: self.store.seq + self.pending.len() as u64,
                id: id.clone(),
                action: action.into(),
                group: group.clone(),
            };
            if !self.store.enqueue(req) {
                self.stop.stop();
                self.eligible = (false, false);
                self.blocked = true;
                bail!("writer disconnected, reopen workspace")
            }
            let redo = if action == "edit" {
                std::mem::take(&mut self.history.redo)
            } else {
                vec![]
            };
            self.history.seen.insert(id.clone());
            self.history.advance(action, group);
            self.eligible = self.history.availability();
            self.invalidate_prefix(&edits, &inverse);
            self.pending.push_back(Pending {
                action: action.into(),
                redo,
                id: id.clone(),
                inverse,
                edits,
                version: self.version,
            });
            return Ok(self.reply(&diff, Some(&id)));
        }
        if op == "cancel" {
            self.eligible = self.history.availability();
        }
        Ok(self.reply(&diff, None))
    }
    fn external(
        &mut self,
        batches: Vec<Vec<Value>>,
        seq: u64,
        h: Option<History>,
        out: &mut Vec<Value>,
    ) -> Result<()> {
        ensure!(
            seq.checked_sub(self.store.seq) == Some(batches.len() as u64),
            "noncontiguous workspace changes"
        );
        // Roll back any local drafts and replay the complete suffix before
        // publishing its token or changing history. A failed replay restores
        // the old view until verification replaces it with a full snapshot.
        let mut keys = Keys::new();
        let was_solo = self.score.solos > 0;
        let rollback = self
            .preview
            .iter()
            .flat_map(|p| &p.inverse)
            .chain(self.pending.iter().rev().flat_map(|p| &p.inverse));
        let inverse = self
            .score
            .replay(rollback.chain(batches.iter().flatten()), &mut keys)?;
        let mut all = self.preview.take().map(|p| p.inverse).unwrap_or_default();
        for p in self.pending.drain(..).rev() {
            self.history.seen.remove(&p.id);
            self.history.reject(&p.action, p.redo, &p.inverse);
            all.extend(p.inverse)
        }
        if let Some(history) = h {
            self.history = history;
        } else {
            // Multiple peer transactions can arrive in a single poll. A
            // later reversal must not hide an intervening solo change.
            for (sequence, edits) in (self.store.seq + 1..=seq).zip(&batches) {
                self.history.observe(edits, sequence);
            }
        }
        self.eligible = self.history.availability();
        all.extend(batches.into_iter().flatten());
        self.store.seq = seq;
        self.version += 1;
        self.saved = self.version;
        self.invalidate_prefix(&all, &inverse);
        let playback = self.audio.as_mut().map(|audio| {
            audio.update(
                &self.score,
                &keys,
                was_solo != (self.score.solos > 0),
                self.version,
                false,
            )
        });
        if matches!(playback, Some(Err(_))) {
            self.stop.stop();
            self.audio = None;
        }
        // Every accepted change has exactly one ordered edit notification,
        // even if installing the same revision in the audio engine fails.
        let mut change = self.reply(&all, None);
        change["kind"] = json!("external");
        out.push(change);
        if let Some(Err(e)) = playback {
            let mut reply = self.reply(&[], None);
            reply["kind"] = json!("error");
            reply["error"] = json!(format!("playback stopped: {e:#}"));
            out.push(reply);
        }
        Ok(())
    }
    fn failed(&mut self, error: String) -> Value {
        self.store.invalidate(self.store.schema);
        self.eligible = (false, false);
        self.blocked = true;
        self.stop.stop();
        let mut reply = self.reply(&[], None);
        reply["kind"] = json!("error");
        reply["error"] = json!(error);
        reply["drafts"] = Value::Array(
            self.pending
                .iter()
                .map(|p| json!({"operation":p.id,"edits":p.edits}))
                .collect(),
        );
        reply
    }
    pub fn changed_links(&mut self) -> Option<Value> {
        self.changed_links.take()
    }

    pub fn poll(&mut self) -> Vec<Value> {
        let mut out = vec![];
        while let Ok(e) = self.store.rx.try_recv() {
            match e {
                Event::Links(v) => self.changed_links = Some(v),
                Event::Saved(id, seq) => {
                    let Some(p) = self.pending.pop_front() else {
                        out.push(self.failed("unexpected receipt".into()));
                        break;
                    };
                    if p.id != id || seq != self.store.seq + 1 {
                        out.push(self.failed("receipt out of order".into()));
                        break;
                    }
                    self.store.seq = seq;
                    if self.store.schema == 1 {
                        self.store.invalidate(2)
                    }
                    self.saved = p.version;
                    let mut v = self.reply(&[], Some(&id));
                    v["kind"] = json!("saved");
                    v["saved"] = json!(self.saved);
                    out.push(v)
                }
                Event::External(edits, seq, h, schema) => {
                    self.store.generation += 1;
                    if self.blocked {
                        // The writer may already have queued later deltas.
                        // Only a verified reset can bridge a replay failure.
                        continue;
                    }
                    if !self.pending.is_empty() {
                        out.push(self.failed("conflict: external edit won".into()));
                        self.blocked = false;
                    }
                    match self.external(edits, seq, h, &mut out) {
                        Ok(()) => self.store.invalidate(schema),
                        Err(e) => {
                            out.push(self.failed(format!("reloading workspace: {e:#}")));
                            self.store.reload(seq);
                        }
                    }
                }
                Event::Reset(data, h) => {
                    self.store.generation += 1;
                    if !self.blocked && !self.pending.is_empty() {
                        out.push(self.failed("conflict: external edit won".into()))
                    }
                    let schema = data["schema"].as_u64().unwrap() as u32;
                    let seq = data["token"]
                        .as_str()
                        .unwrap()
                        .rsplit_once('.')
                        .unwrap()
                        .1
                        .parse()
                        .unwrap();
                    match Score::load(data) {
                        Ok(mut score) => {
                            let compatible = if self.audio.is_some()
                                && !self.blocked
                                && self.pending.is_empty()
                                && self.preview.is_none()
                            {
                                self.score.event_changes(&score).filter(|(keys, _)| {
                                    self.audio
                                        .as_ref()
                                        .is_some_and(|audio| audio.fits(&score, keys))
                                })
                            } else {
                                None
                            };
                            if let Some((keys, _)) = &compatible {
                                score.rides = self.score.rides.clone();
                                if let Some(audio) = &mut self.audio {
                                    if let Err(err) = audio.update(
                                        &score,
                                        keys,
                                        (self.score.solos > 0) != (score.solos > 0),
                                        self.version + 1,
                                        false,
                                    ) {
                                        self.stop.stop();
                                        self.audio = None;
                                        out.push(json!({"kind":"error","error":format!("Playback stopped: {err:#}")}));
                                    }
                                }
                            } else {
                                self.stop.stop();
                                self.audio = None;
                            }
                            self.store.invalidate(schema);
                            self.store.seq = seq;
                            self.score = score;
                            self.history = h;
                            self.eligible = self.history.availability();
                            self.preview = None;
                            self.pending.clear();
                            self.blocked = false;
                            self.version += 1;
                            self.saved = self.version;
                            if let Some((_, spans)) = compatible {
                                self.invalidate_prefix(&spans, &[]);
                            }
                            let mut v = self.reply(&[], None);
                            v["kind"] = json!("reset");
                            out.push(v)
                        }
                        Err(e) => out.push(self.failed(format!("{e:#}"))),
                    }
                }
                Event::Failed(error) | Event::Fatal(error) => out.push(self.failed(error)),
            }
        }
        if let Some(status) = self
            .audio
            .as_ref()
            .map(|a| a.engine.status())
            .filter(|s| s.failed)
        {
            let mut v = self.reply(&[], None);
            v["timing"] = json!(self.timing());
            v["engine"] = json!(status);
            self.stop.stop();
            self.audio = None;
            v["kind"] = json!("error");
            v["error"] = json!(format!(
                "audio execution failed at {}: {:?}",
                status.fault_at, status.fault
            ));
            out.push(v)
        }
        out
    }
}
