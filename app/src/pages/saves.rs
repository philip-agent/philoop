//! Display each release in the next frame. Persist one gesture per conditional
//! Philoop transaction, always based on the preceding receipt, never a newly
//! observed peer token. The playback follower and receipts can arrive in
//! either order, including one follower update for many transactions.
use super::*;
use anyhow::{ensure, Result};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Saves {
    commands: VecDeque<Value>,
    // Last followed revision and its confirmed local successors.
    lineage: VecDeque<String>,
    started: Option<Instant>,
    pub play: Option<Value>,
    pub(super) riding: bool,
    preview_from: Option<usize>,
}

impl Saves {
    pub(super) fn count(&self) -> usize {
        self.commands.len()
    }
    pub(crate) fn mixer_only(&self) -> bool {
        self.riding
            && self.commands.iter().all(|cmd| {
                cmd["op"] == "arrange"
                    && cmd["edits"].as_array().is_some_and(|edits| {
                        edits.iter().all(|e| {
                            e["path"][0] == "tracks"
                                && matches!(e["path"][2].as_str(), Some("gain" | "pan"))
                        })
                    })
            })
    }
    pub fn active(&self) -> bool {
        !self.lineage.is_empty()
    }

    pub fn slow(&self) -> bool {
        self.started
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(750))
    }

    pub(crate) fn progress(&self) -> Option<&'static str> {
        if self
            .commands
            .front()
            .is_some_and(|cmd| cmd["op"] == "render_track")
        {
            Some("Rendering the selected track…")
        } else if self.slow() {
            Some("Still saving edits…")
        } else {
            None
        }
    }
}

fn immediate(cmd: &Value) -> bool {
    match cmd["op"].as_str() {
        Some(
            "arrange" | "edit_patch" | "move_placement" | "move_pattern" | "clone_to_track"
            | "delete_pattern",
        ) => true,
        Some("clone_pattern") => cmd["own_sound"] != true,
        _ => false,
    }
}

impl Editor {
    pub fn can_reverse(&self, undo: bool) -> bool {
        let (mut u, mut r) = (self.undo.len(), self.redo.len());
        for cmd in &self.saves.commands {
            match cmd["op"].as_str() {
                Some("undo") => {
                    u = u.saturating_sub(1);
                    r += 1;
                }
                Some("redo") => {
                    r = r.saturating_sub(1);
                    u += 1;
                }
                _ => {
                    u += 1;
                    r = 0;
                }
            }
        }
        if undo {
            u > 0
        } else {
            r > 0
        }
    }
}

impl Studio {
    pub(crate) fn queue_page(&mut self, cmd: Value) {
        // Release first. If the same view still wants to inspect the
        // sound, it needs a fresh read after this edit is confirmed.
        self.defer_inspection();
        let history = matches!(cmd["op"].as_str(), Some("undo" | "redo"));
        let saves = &mut self.pages.saves;
        if self.reloading
            || self.pages.needs_refresh
            || self.bench.busy
            || self.bench.retired.is_some()
            || self.control.as_ref().is_none_or(|c| c.blocked || !c.ready)
            || (!saves.active() && self.control.as_ref().is_some_and(session::Control::busy))
            || (!history && saves.commands.iter().any(|c| !immediate(c)))
        {
            self.status =
                "Waiting for the current revision. Try this edit again when it finishes.".into();
            return;
        }
        if !saves.active() {
            let token = &self.song.as_ref().unwrap().token;
            saves.lineage.push_back(token.clone());
        }
        let first = saves.commands.is_empty();
        self.pages.failed.clear();
        if immediate(&cmd) {
            saves.preview_from.get_or_insert(saves.commands.len());
        }
        saves.commands.push_back(cmd);
        if first {
            self.dispatch_page();
        }
    }

    fn dispatch_page(&mut self) {
        let mut cmd = self.pages.saves.commands.front().unwrap().clone();
        let saves = &mut self.pages.saves;
        cmd["token"] = json!(saves.lineage.back().unwrap());
        cmd["direct"] = json!(true);
        saves.started.get_or_insert_with(Instant::now);
        if let Err(e) = self.bridge.send(cmd) {
            self.reject_pages(e.to_string());
        }
    }

    pub(crate) fn show_release(&mut self) {
        let Some(start) = self.pages.saves.preview_from.take() else {
            return;
        };
        self.ctx.request_repaint();
        let song = Arc::get_mut(self.song.as_mut().unwrap()).unwrap();
        for index in start..self.pages.saves.commands.len() {
            let cmd = self.pages.saves.commands[index].clone();
            if !immediate(&cmd) {
                continue;
            }
            if let Err(error) = preview(song, &cmd, &mut self.pages) {
                self.status = format!("Checking edit. {error:#}");
            }
        }
    }

    fn reject_pages(&mut self, error: String) {
        self.gesture = None;
        self.native(json!({"op":"ride","phase":"reject"}));
        let saves = std::mem::take(&mut self.pages.saves);
        self.cancel_inspection();
        self.pages.cancel_drag();
        self.pages.needs_refresh = true;
        self.pages.new_pattern = None;
        if saves.play.is_some() {
            self.stop();
        }
        let song = self.song.as_ref().unwrap();
        for edit in saves.commands {
            self.unconfirmed
                .push(json!({"workspace":song.workspace,"base":saves.lineage.back(),"edit":edit}));
        }
        self.pages.failed = format!("Check edits in Project. {error}");
        self.refresh_projection();
    }

    // Acknowledge a gesture without replacing a newer visible draft.
    pub(crate) fn page_reply(&mut self, ev: &mut Event) -> bool {
        let song = self.song.as_ref().unwrap();
        let displayed = song.token.clone();
        let Some(receipt) = ev.receipt.take().filter(|r| {
            r["base"] == json!(self.pages.saves.lineage.back())
                && r["path"] == json!(song.workspace)
                && r["token"].is_string()
        }) else {
            self.reject_pages(
                ev.error
                    .take()
                    .unwrap_or_else(|| "Could not verify the saved edit.".into()),
            );
            return false;
        };
        self.pages.record(&receipt);
        let saves = &mut self.pages.saves;
        if saves.commands.pop_front().is_some_and(|c| !immediate(&c)) {
            self.pages.cancel_drag();
        }
        let saves = &mut self.pages.saves;
        if receipt["token"] != receipt["base"] {
            saves
                .lineage
                .push_back(receipt["token"].as_str().unwrap().into());
        }
        if let Some(error) = ev.error.take() {
            self.reject_pages(error);
            return false;
        }
        if !saves.commands.is_empty() {
            if self.control.as_ref().is_none_or(|c| c.blocked) {
                self.reject_pages("Session unavailable. Reopen the song before editing.".into());
                return false;
            }
            self.dispatch_page();
            return false;
        }
        // The native owner advances song.token. Until it catches up all
        // writes must still go through the receipt chain.
        let Some(next) = &mut ev.song else {
            self.reject_pages("Saved, but the score was missing from the reply.".into());
            return false;
        };
        if matches!(
            receipt["op"].as_str(),
            Some("reverse_edit" | "clone_pattern" | "move_placement")
        ) {
            if let (Some(before), Some(after)) = (&song.pages, &next.pages) {
                self.pages.local_assignment(
                    &before.playlist,
                    &after.playlist,
                    receipt["op"] != "reverse_edit",
                );
            }
        }
        next.token = displayed;
        true
    }

    pub(crate) fn settle_pages(&mut self) {
        let saves = &mut self.pages.saves;
        if !saves.active() {
            return;
        }
        if self.control.as_ref().is_none_or(|c| c.blocked) {
            if saves.commands.is_empty() {
                *saves = Saves::default();
                self.stop();
            }
            return;
        }
        let token = &self.song.as_ref().unwrap().token;
        if let Some(index) = saves.lineage.iter().position(|v| v == token) {
            saves.lineage.drain(..index);
            if saves.commands.is_empty() && saves.lineage.len() == 1 {
                let play = saves.play.take();
                let riding = saves.riding;
                *saves = Saves::default();
                if riding {
                    self.native(json!({"op":"ride","phase":"settle"}));
                }
                if let Some(cmd) = play {
                    self.native(cmd);
                }
            }
        } else if saves.commands.is_empty() {
            // A peer followed our last commit before the next poll.
            *saves = Saves::default();
            self.native(json!({"op":"ride","phase":"reject"}));
            self.cancel_inspection();
            self.stop();
            self.abort();
            self.refresh_projection();
        }
    }
}

// In-memory display data only. Never send this partial projection back to
// Philoop. The authoring worker checks the original command on the full score.
fn preview(song: &mut Song, cmd: &Value, editor: &mut Editor) -> Result<()> {
    let data = song.pages.as_mut().unwrap();
    let plan = philoop::ArrangementEdit::plan(&data.score, &data.clock, cmd)?;
    let next = philoop_music::project_edits(&data.score, &plan.edits)?;
    let meter = philoop_music::Meter::read(&next)?;
    // Resolve every visible span before changing the displayed assignment.
    // A rejected timing edit must leave the whole projection intact.
    let mut spans = std::collections::BTreeMap::new();
    if let Some(clips) = next["clips"].as_object() {
        for clip in song.tracks.iter().flat_map(|track| &track.clips) {
            if let Some(row) = clips.get(&clip.id) {
                spans.insert(clip.id.clone(), data.clock.span(&next, &row["span"])?);
            }
        }
    }
    if data.score["playlist"] != next["playlist"] {
        let list = philoop_music::playlist::Playlist::read(&next)?;
        ensure!(
            list.patterns
                .values()
                .all(|p| p.length > 0 && p.events.values().all(|e| e.tick < p.length)),
            "The MIDI clip ends before its notes"
        );
        let geometry = philoop::PlaylistGeometry::new(&data.clock, &list)?;
        data.bounds = geometry.bounds;
        data.miniatures = geometry.miniatures;
        editor.local_assignment(
            &data.playlist,
            &list,
            matches!(cmd["op"].as_str(), Some("clone_pattern" | "move_placement")),
        );
        data.playlist = list;
    }
    // A clip dragged onto another track moves to that row with its waveform.
    let mut moved = vec![];
    for track in &mut song.tracks {
        let mut i = 0;
        while i < track.clips.len() {
            let owner = next["clips"][&track.clips[i].id]["track"]
                .as_str()
                .unwrap_or("backing");
            if next["clips"].get(&track.clips[i].id).is_some() && owner != track.id {
                moved.push((owner.to_owned(), track.clips.remove(i)));
            } else {
                i += 1;
            }
        }
    }
    for (owner, clip) in moved {
        if let Some(track) = song.tracks.iter_mut().find(|t| t.id == owner) {
            track.clips.push(clip);
        }
    }
    for track in &mut song.tracks {
        let row = &next["tracks"][&track.id];
        track.gain = row["gain"].as_f64().unwrap_or(1.) as f32;
        track.pan = row["pan"].as_f64().unwrap_or_default() as f32;
        track.mute = row["mute"] == true;
        track.solo = row["solo"] == true;
        track.clips.retain_mut(|clip| {
            let Some(v) = next["clips"].get(&clip.id) else {
                return false;
            };
            [clip.start, clip.end] = spans[&clip.id];
            clip.offset = v["offset"].as_u64().unwrap_or(0);
            true
        });
    }
    song.meter = meter;
    data.score = next;
    Ok(())
}
