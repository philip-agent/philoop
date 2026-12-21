//! Native arrangement and transport over a verified Philoop workspace.

mod arrange;
mod tools;
use tools::batch;
pub mod alignment;
pub mod length;
pub mod listening;
pub mod midi;
pub mod mixer;
pub mod playlist;
pub mod takes;
pub use alignment::calibrate;
pub use listening::{analyze, compare_phrases};
pub use midi::{export_midi, import_midi, import_midi_track, import_notes, note_events, read_midi};
pub use takes::{capture, passes, punch};
mod workspace;
pub use arrange::{arrange, beat_frame, span};
pub use meter::Meter;
pub use time::Clock;
pub use workspace::{
    advance_history, apply_edits, difference, edit_history, insert_channels, inspect_history,
    mix_graph, project, project_edits, project_with_registry, render, save_workspace,
    vacant_workspace, write_stem, Playback,
};
mod audio;
mod evidence;
mod meter;
mod rides;
mod score;
mod store;
mod time;

use anyhow::{bail, ensure, Context, Result};
use audio::Audio;
pub use audio::{Levels, Processor, Registry};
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
/// FL Studio's pattern mode. The prepared audio plays the song holding
/// only this pattern, which loops through the normal mixer.
struct Loop {
    pattern: String,
    score: Score,
    span: [u64; 2],
}

pub struct Session {
    score: Score,
    root: PathBuf,
    actor: String,
    store: Store,
    history: History,
    eligible: (bool, bool),
    pending: VecDeque<Pending>,
    preview: Option<Preview>,
    version: u64,
    saved: u64,
    audio: Option<Audio>,
    looped: Option<Loop>,
    stop: Stop,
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
            eligible: history.availability(),
            history,
            pending: VecDeque::new(),
            preview: None,
            version: 1,
            saved: 1,
            audio: None,
            looped: None,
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
        ensure!(
            !self.prepared() || self.looped.is_some(),
            "session already prepared"
        );
        // Like a DAW, an open output stays open. The song goes in place of a
        // dry reference or a pattern.
        if let Some(audio) = self.audio.as_mut().filter(|a| a.plays(block, output)) {
            audio.install(&self.score, registry, self.version)?;
            self.looped = None;
            return Ok(());
        }
        self.release();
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
    /// Prepare FL Studio's pattern mode. Play then loops one pattern on its
    /// own through the normal mixer: its channels, their inserts and Master,
    /// with every mute and solo as it is. No audio clip, raw note or backing
    /// plays. Edits to the song reach the loop as they arrive.
    pub fn prepare_pattern(
        &mut self,
        pattern: &str,
        block: usize,
        output: Output,
        registry: Registry,
    ) -> Result<()> {
        ensure!(
            !self.prepared() || self.looping() != Some(pattern),
            "session already prepared"
        );
        let (score, span) = self.score.pattern_loop(pattern)?;
        // An open output stays open, and the pattern goes in place of what
        // it holds.
        if let Some(audio) = self.audio.as_mut().filter(|a| a.plays(block, output)) {
            audio.install(&score, registry, self.version)?;
        } else {
            self.release();
            self.audio = Some(Audio::prepare(
                &score,
                &self.root,
                block,
                output,
                registry,
                self.stop.clone(),
                self.version,
            )?);
        }
        self.looped = Some(Loop {
            pattern: pattern.into(),
            score,
            span,
        });
        Ok(())
    }
    /// The pattern that pattern mode is prepared to loop, if any.
    pub fn looping(&self) -> Option<&str> {
        self.looped.as_ref().map(|l| l.pattern.as_str())
    }
    /// Let go of prepared playback and close the output, so the song or
    /// another pattern can be prepared. Stop it first.
    pub fn release(&mut self) {
        self.audio = None;
        self.looped = None;
    }
    /// Let go of the prepared song or pattern but keep the output open, as
    /// a DAW does, so the next Play needn't open it again. Stop it first.
    pub fn rest(&mut self) {
        self.looped = None;
        if let Some(audio) = &mut self.audio {
            if audio.clear(self.version).is_err() {
                self.audio = None;
            }
        }
    }
    /// Keep prepared playback in step with the song. In pattern mode the
    /// audio holds only the looped pattern, so it follows that instead.
    /// Like FL Studio, playback goes on through any change: one the running
    /// graph cannot take builds the graph again.
    fn follow(&mut self, keys: &Keys, solo_changed: bool, version: u64) -> Result<()> {
        let Some(audio) = self.audio.as_mut() else {
            return Ok(());
        };
        let Some(looped) = self.looped.as_mut() else {
            return audio
                .update(&self.score, keys, solo_changed, version)
                .or_else(|_| audio.rebuild(&self.score, version));
        };
        let (next, span) = self.score.pattern_loop(&looped.pattern)?;
        match looped
            .score
            .event_changes(&next)
            .filter(|keys| audio.fits(&next, keys))
        {
            Some(keys) => audio
                .update(&next, &keys, false, version)
                .or_else(|_| audio.rebuild(&next, version))?,
            None => audio.rebuild(&next, version)?,
        }
        // A pattern that changes length loops on from where it is.
        if span != looped.span && audio.visits == [looped.span] {
            audio
                .engine
                .reroute(self.stop.epoch(), vec![span], audio.repeat)?;
            audio.visits = vec![span];
        }
        looped.score = next;
        looped.span = span;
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
    /// Hear one note through its channel in place of the route, as a Piano
    /// Roll plays a key or note you click. Call `prepare_audition` or
    /// `prepare` first. Only that instrument or sample loads. The channel's
    /// volume and pan and the faders of its insert and Master apply, but no
    /// effects. A Sampler plays its sample repitched from C5. `note.tick`
    /// places an instrument's note in the song, which sets its length in
    /// frames. False means an empty Sampler, which is silent.
    pub fn audition_note(
        &mut self,
        epoch: u64,
        note: &playlist::Note,
        registry: &Registry,
    ) -> Result<bool> {
        let audio = self.audio.as_mut().context("prepare_audition first")?;
        audio.note(epoch, &self.score, registry, note)
    }
    pub fn span(&self, v: &Value) -> Result<[u64; 2]> {
        self.score.span(v)
    }
    /// The song grows to fit a span past its current end.
    pub fn retime(&self, v: &Value, frames: [u64; 2]) -> Result<Value> {
        Clock::new(self.score.rate, u64::MAX, &self.score.raw)?.retime(&self.score.raw, v, frames)
    }
    pub fn receipt(&self, id: &str) -> Result<Value> {
        self.store.receipt(id)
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
    /// The loudest sample on each side that each mixer insert and Channel
    /// rack channel played since the last call, as linear gain: FL Studio's
    /// Mixer meters and channel lights. Master is `backing`. Every insert
    /// and channel of the song has a key, even before playback. Stopped,
    /// all read zero at once. Poll it each frame while playing and hold the
    /// peaks on screen. Device output reports what the device has played.
    pub fn levels(&mut self) -> Levels {
        let zero = |id: &str| (id.to_owned(), [0.; 2]);
        let channels = self.score.raw["playlist"]["channels"].as_object();
        let mut levels = Levels {
            inserts: self.score.track_ids().into_iter().map(zero).collect(),
            channels: channels
                .into_iter()
                .flatten()
                .map(|(id, _)| zero(id))
                .collect(),
        };
        if let Some(audio) = self.audio.as_mut() {
            let state = audio.engine.status();
            // Reading also starts the meters over, so the next Play
            // begins from silence.
            let heard = audio.levels();
            if state.playing && state.epoch == self.stop.epoch() {
                for (all, measured) in [
                    (&mut levels.inserts, heard.inserts),
                    (&mut levels.channels, heard.channels),
                ] {
                    for (id, peak) in measured {
                        if let Some(level) = all.get_mut(&id) {
                            *level = peak;
                        }
                    }
                }
            }
        }
        levels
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
            "schema":store::SCHEMA,
            "token": self.store.token(), "version": self.version,
            "saved": self.saved, "pending": self.pending.len(),
            "frames": self.score.frames, "horizon": self.score.horizon(), "rate": self.score.rate,
            "playing": s.playing, "starting": s.starting, "frame": s.position,
            "repeat": s.repeat, "visit": s.visit, "iteration": s.iteration,
            "output": s.clock, "applied": s.revision, "applied_at": s.applied_at,
            "started_at":s.started_at, "fault":s.fault, "fault_at":s.fault_at,
            "missed": s.misses, "gaps": s.gaps, "failed": s.failed,
            "realtime": s.realtime,
            "capture_dropped": s.capture_dropped, "epoch": self.stop.epoch(),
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
            let a = self.audio()?;
            a.engine.set_repeat(epoch, repeat)?;
            a.repeat = repeat;
            return Ok(());
        }
        let horizon = self.score.horizon();
        // Without a selection, Play covers the whole song and the silence
        // after it. A seek keeps the current route. Pattern mode plays its
        // clip from the start instead.
        let song = cmd.get("visits").is_none()
            && self.looped.is_none()
            && (op == "play" || self.audio()?.song);
        let visits = if let Some(v) = cmd.get("visits") {
            let list = v.as_array().context("expected visits")?;
            ensure!((1..=65536).contains(&list.len()), "invalid visit count");
            // A selection can reach into the empty bars after the end.
            let clock = Clock::new(self.score.rate, horizon, &self.score.raw)?;
            list.iter()
                .map(|v| clock.span(&self.score.raw, v))
                .collect::<Result<Vec<_>>>()?
        } else if song {
            vec![[0, horizon]]
        } else if let Some(looped) = self.looped.as_ref().filter(|_| op == "play") {
            vec![looped.span]
        } else {
            self.audio()?.visits.clone()
        };
        let visit = cmd
            .get("visit")
            .map_or(Ok(0), |v| v.as_u64().context("visit"))? as usize;
        let start = visits.get(visit).context("unknown visit")?[0];
        let frame = cmd
            .get("frame")
            .map_or(Ok(start), |v| v.as_u64().context("frame"))?;
        // Like a DAW, Play starts at once wherever it is. A jump moves a
        // playing mix there, as at the loop point.
        let jump = cmd
            .get("jump")
            .map_or(Ok(false), |v| v.as_bool().context("jump flag"))?;
        let end = self.score.frames;
        let a = self.audio()?;
        let repeat = cmd
            .get("repeat")
            .map_or(Ok(op == "seek" && a.repeat), |v| {
                v.as_bool().context("repeat")
            })?;
        if jump && song {
            a.engine
                .jump_song_from(epoch, [end, horizon], repeat, frame)?;
        } else if jump {
            a.engine
                .jump_from(epoch, visits.clone(), repeat, visit, frame)?;
        } else if song {
            a.engine
                .play_song_from(epoch, [end, horizon], repeat, frame)?;
        } else {
            a.engine
                .play_from(epoch, visits.clone(), repeat, visit, frame)?;
        }
        a.visits = visits;
        a.repeat = repeat;
        a.song = song;
        Ok(())
    }
    /// Repeat follows the end of the song while it plays.
    fn follow_end(&mut self, frames: u64) {
        let end = self.score.frames;
        if end != frames {
            if let Some(a) = self.audio.as_mut().filter(|a| a.song) {
                // The edit stands even if the queue is momentarily full. The
                // next Play or seek installs the new end.
                let _ = a.engine.set_wrap(self.stop.epoch(), end);
            }
        }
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
        let frames = self.score.frames;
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
            .map(|p| p.edits.clone())
            .unwrap_or_default();
        self.score.restore_with_keys(&diff, &mut keys);
        // Compose before applying. Every discarded path must keep its exact
        // stored representation, including decimal beats near frame boundaries.
        let mut receipt_inverse = Vec::new();
        let final_group = (|| {
            if op == "cancel" {
                return Ok(Vec::new());
            }
            if matches!(op, "commit" | "audition") {
                (edits, receipt_inverse) = workspace::gesture(&self.score, &edits)?;
            }
            self.score.apply(&edits, &mut keys)
        })();
        let inverse = match final_group {
            Ok(inv) => inv,
            Err(e) => {
                self.score.restore(&restore_preview);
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
        if same {
            diff.clear()
        } else if !noop {
            diff.extend_from_slice(&edits)
        }
        if same {
            keys.clear()
        }
        if let Err(e) = self.follow(&keys, was_solo != (self.score.solos > 0), self.version + 1) {
            if op == "cancel" || self.looped.is_some() {
                // Cancelling must always discard the draft, even if a
                // newly prepared sink cannot admit the prior media. A clip
                // looping in pattern mode stops rather than block the edit.
                // The output stays open.
                self.stop.stop();
                self.rest();
            } else {
                self.score.restore(&inverse);
                self.score.restore(&restore_preview);
                return Err(e);
            }
        }
        self.follow_end(frames);
        self.version += 1;
        self.preview = None;
        if op == "audition" {
            self.preview = Some(Preview { id, inverse, edits })
        } else if durable && !noop {
            let group = target.unwrap_or_else(|| Group {
                id: id.clone(),
                edits: edits.clone(),
                inverse: receipt_inverse,
                sequence: self.store.seq + self.pending.len() as u64 + 1,
                changes_solo: false,
            });
            let req = Request {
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
            let mut group = group;
            if self.score.raw.get("playlist").is_some() {
                group.sequence = self.store.seq + self.pending.len() as u64 + 1;
                group.id = self.store.receipt_id(group.sequence);
            }
            self.history.advance(action, group);
            self.eligible = self.history.availability();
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
        let frames = self.score.frames;
        let rollback = self
            .preview
            .iter()
            .flat_map(|p| &p.inverse)
            .chain(self.pending.iter().rev().flat_map(|p| &p.inverse));
        self.score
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
        let playback = self
            .audio
            .is_some()
            .then(|| self.follow(&keys, was_solo != (self.score.solos > 0), self.version));
        if matches!(playback, Some(Err(_))) {
            self.stop.stop();
            self.rest();
        }
        self.follow_end(frames);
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
    pub fn poll(&mut self) -> Vec<Value> {
        let mut out = vec![];
        while let Ok(e) = self.store.rx.try_recv() {
            match e {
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
                    self.saved = p.version;
                    let mut v = self.reply(&[], Some(&id));
                    v["kind"] = json!("saved");
                    v["saved"] = json!(self.saved);
                    out.push(v)
                }
                Event::External(edits, seq, h) => {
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
                        Ok(()) => (),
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
                            let calm = self.audio.is_some()
                                && !self.blocked
                                && self.pending.is_empty()
                                && self.preview.is_none();
                            // Pattern mode follows its clip once the new
                            // score is in place.
                            let looped = self.prepared() && self.looped.is_some();
                            let compatible = if calm && !looped {
                                self.score.event_changes(&score).filter(|keys| {
                                    self.audio
                                        .as_ref()
                                        .is_some_and(|audio| audio.fits(&score, keys))
                                })
                            } else {
                                None
                            };
                            if looped {
                                score.rides = self.score.rides.clone();
                            } else if let Some(audio) =
                                self.audio.as_mut().filter(|audio| audio.prepared())
                            {
                                // Like FL Studio, the song plays on through
                                // any change. One the running graph cannot
                                // take builds the graph again.
                                score.rides = self.score.rides.clone();
                                let next = self.version + 1;
                                let played = match &compatible {
                                    Some(keys) => audio
                                        .update(
                                            &score,
                                            keys,
                                            (self.score.solos > 0) != (score.solos > 0),
                                            next,
                                        )
                                        .or_else(|_| audio.rebuild(&score, next)),
                                    None => audio.rebuild(&score, next),
                                };
                                if let Err(err) = played {
                                    self.stop.stop();
                                    self.rest();
                                    out.push(json!({"kind":"error","error":format!("Playback stopped: {err:#}")}));
                                }
                            } else if self.audio.as_ref().is_some_and(|a| a.rate() != score.rate) {
                                // An open output holds no song to keep in
                                // step, unless the song moves to another
                                // rate. Nothing plays to stop.
                                self.release();
                            }

                            self.store.seq = seq;
                            let frames = self.score.frames;
                            self.score = score;
                            self.follow_end(frames);
                            self.history = h;
                            self.eligible = self.history.availability();
                            self.preview = None;
                            self.pending.clear();
                            self.blocked = false;
                            self.version += 1;
                            self.saved = self.version;
                            if looped {
                                if let Err(err) = self.follow(&Keys::new(), false, self.version) {
                                    self.stop.stop();
                                    self.rest();
                                    out.push(json!({"kind":"error","error":format!("Playback stopped: {err:#}")}));
                                }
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
            self.release();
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
