use super::*;
use anyhow::Result;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Saves {
    commands: VecDeque<PendingEdit>,
    lineage: VecDeque<String>,
    started: Option<Instant>,
    riding: bool,
    preview_from: Option<usize>,
}

impl Saves {
    pub(crate) fn mixer_only(&self) -> bool {
        self.riding
            && self
                .commands
                .iter()
                .all(|edit| edit.kind == EditKind::Control)
    }
    pub fn active(&self) -> bool {
        !self.lineage.is_empty()
    }

    pub fn slow(&self) -> bool {
        self.started
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(750))
    }

    pub(crate) fn progress(&self) -> Option<&'static str> {
        self.slow().then_some("Still saving edits…")
    }
}

impl Editor {
    pub fn can_reverse(&self, undo: bool) -> bool {
        let (mut u, mut r) = (self.undo.len(), self.redo.len());
        for cmd in &self.saves.commands {
            match cmd.command["op"].as_str() {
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
    pub(crate) fn edit<'a>(&mut self, edit: impl Into<Edit<'a>>) -> bool {
        let edit = edit.into();
        let Edit::Control(control) = edit else {
            return self.enqueue(edit);
        };
        if !self.enqueue(edit) {
            self.cancel_preview();
            return false;
        }
        self.send_ride(control.release());
        self.gesture = None;
        true
    }

    fn enqueue(&mut self, edit: Edit<'_>) -> bool {
        let Some(song) = &self.song else {
            return false;
        };
        let Some(pages) = &song.pages else {
            return false;
        };
        let (edit, follow_up) = match edit.prepare(pages) {
            Ok(edits) => edits,
            Err(error) => {
                self.status = error.to_string();
                return false;
            }
        };
        if edit.kind == EditKind::History {
            if self.gesture.is_some() {
                self.abort();
                return false;
            }
            if !self.pages.can_reverse(edit.command["op"] == "undo") {
                return false;
            }
        }
        let stale = self
            .pages
            .pressed
            .is_some_and(|e| e != self.pages.gesture_epoch);
        if stale && edit.previewable() && edit.command["op"] != "tempo" {
            self.status = "Edit cancelled. Try again on the current version.".into();
            return false;
        }
        let unavailable = edit.kind == EditKind::File && (stale || self.opening());
        let saves = &mut self.pages.saves;
        if unavailable
            || self.reloading
            || self.pages.needs_refresh
            || self.control.as_ref().is_none_or(|c| c.blocked || !c.ready)
            || (!saves.active() && self.control.as_ref().is_some_and(session::Control::busy))
            || (edit.previewable() && !saves.commands.iter().all(PendingEdit::previewable))
        {
            if edit.kind == EditKind::File {
                for pending in std::iter::once(edit).chain(follow_up) {
                    self.unconfirmed
                        .push(json!({"workspace":song.workspace,"base":song.token,"edit":pending.command}));
                }
                self.pages.failed = "Edit not applied. See FILE › Review unconfirmed edits.".into();
            }
            self.status =
                "Waiting for the current revision. Try this edit again when it finishes.".into();
            return false;
        }
        if !saves.active() {
            saves.lineage.push_back(song.token.clone());
        }
        let first = saves.commands.is_empty();
        self.pages.failed.clear();
        if edit.previewable() {
            saves.preview_from.get_or_insert(saves.commands.len());
        }
        saves.riding |= edit.kind == EditKind::Control;
        saves.commands.push_back(edit);
        saves.commands.extend(follow_up);
        if first {
            self.dispatch_page();
        }
        !self.pages.saves.commands.is_empty()
    }

    fn dispatch_page(&mut self) {
        let saves = &mut self.pages.saves;
        let edit = saves.commands.front().unwrap();
        let token = saves.lineage.back().unwrap();
        saves.started.get_or_insert_with(Instant::now);
        if let Err(e) = self.bridge.send_edit(edit, token) {
            self.reject_pages(e.to_string());
        }
    }

    pub(crate) fn show_release(&mut self) {
        let Some(start) = self.pages.saves.preview_from.take() else {
            return;
        };
        self.ctx.request_repaint();
        let song = Arc::get_mut(self.song.as_mut().unwrap()).unwrap();
        for edit in self
            .pages
            .saves
            .commands
            .iter()
            .skip(start)
            .take_while(|c| c.previewable())
        {
            if let Err(error) = preview(song, &edit.command) {
                self.status = format!("Checking edit. {error:#}");
            }
        }
    }

    fn reject_pages(&mut self, error: String) {
        self.gesture = None;
        self.send_ride(editor::Ride::reject());
        let saves = std::mem::take(&mut self.pages.saves);
        self.pages.cancel_drag();
        self.pages.needs_refresh = true;
        if self.play_pending() {
            self.stop();
        }
        let song = self.song.as_ref().unwrap();
        for edit in saves.commands {
            self.unconfirmed.push(
                json!({"workspace":song.workspace,"base":saves.lineage.back(),"edit":edit.command}),
            );
        }
        self.pages.failed = format!("Check edits in FILE › Review unconfirmed edits. {error}");
        self.refresh_projection();
    }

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
        if saves.commands.pop_front().is_some_and(|c| !c.previewable()) {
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
        let Some(next) = &mut ev.song else {
            self.reject_pages("Saved, but the score was missing from the reply.".into());
            return false;
        };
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
                let riding = saves.riding;
                *saves = Saves::default();
                if riding {
                    self.send_ride(editor::Ride::settle());
                }
                self.resume_pending_play();
            }
        } else if saves.commands.is_empty() {
            *saves = Saves::default();
            self.send_ride(editor::Ride::reject());
            self.stop();
            self.abort();
            self.refresh_projection();
        }
    }
}

fn preview(song: &mut Song, cmd: &Value) -> Result<()> {
    let data = song.pages.as_mut().unwrap();
    let plan = philoop::ArrangementEdit::plan(&data.score, &data.clock, cmd)?;
    let next = philoop_music::project_edits(&data.score, &plan.edits)?;
    let meter = philoop_music::Meter::read(&next)?;
    let clock = philoop_music::Clock::new(data.clock.rate(), u64::MAX, &next)?;
    let list = philoop_music::playlist::Playlist::read(&next)?;
    let mut view = philoop::PlaylistView::new(&clock, &next)?;
    for row in &mut view.tracks {
        let Some(instrument) = &mut row.instrument else {
            continue;
        };
        let source = if cmd["op"] == "clone_track" && plan.id.as_ref() == Some(&row.id) {
            cmd["track"].as_str().unwrap_or(&row.id)
        } else {
            &row.id
        };
        if let Some(prev) = data
            .view
            .tracks
            .iter()
            .find(|t| t.id == source)
            .and_then(|t| t.instrument.as_ref())
            .filter(|old| old.op == instrument.op && old.sample == instrument.sample)
        {
            instrument.missing = prev.missing;
            if instrument.op == "pact" {
                instrument.label.clone_from(&prev.label);
            }
            if let Some(wave) = data.view.sampler_waves.get(source) {
                view.sampler_waves.insert(row.id.clone(), wave.clone());
            }
        }
    }
    let sources: std::collections::HashMap<_, _> = data
        .view
        .audio
        .iter()
        .map(|a| (&a.take, (a.source_frames, a.source_rate)))
        .collect();
    for clip in &mut view.audio {
        if let Some(&(frames, rate)) = sources.get(&clip.take) {
            clip.source_frames = frames;
            clip.source_rate = rate;
        }
    }
    let mut waves: std::collections::HashMap<_, _> = song
        .tracks
        .iter_mut()
        .flat_map(|t| t.clips.drain(..))
        .map(|c| (c.id.clone(), c.wave))
        .collect();
    let mut rows: std::collections::HashMap<_, _> =
        song.tracks.drain(..).map(|t| (t.id.clone(), t)).collect();
    let master = ("backing", "Master", &view.master, false);
    let tracks = view
        .tracks
        .iter()
        .map(|t| (t.id.as_str(), t.name.as_str(), &t.strip, t.solo));
    let mut clips = view.audio.iter().peekable();
    for (id, name, strip, solo) in std::iter::once(master).chain(tracks) {
        let mut track = rows.remove(id).unwrap_or_else(|| {
            let spec = next["instruments"].get(id);
            authoring_bridge::Track {
                id: id.to_owned(),
                name: String::new(),
                instrument: spec
                    .filter(|v| philoop_music::playlist::plays_notes(v))
                    .map(|_| id.to_owned()),
                instruments: spec.map(|_| id.to_owned()).into_iter().collect(),
                ..Default::default()
            }
        });
        name.clone_into(&mut track.name);
        track.gain = strip.gain as f32;
        track.pan = strip.pan as f32;
        track.mute = strip.mute;
        track.solo = solo;
        while let Some(c) = clips.next_if(|c| c.track == id) {
            track.clips.push(authoring_bridge::Clip {
                id: c.id.clone(),
                name: c.take.clone(),
                start: c.start,
                end: c.end,
                offset: c.offset,
                speed: c.speed,
                wave: waves.remove(&c.id).unwrap_or_default(),
            });
        }
        song.tracks.push(track);
    }
    song.meter = meter;
    data.playlist = list;
    data.view = view;
    data.clock = clock;
    data.score = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_live_controls_can_play_through_a_pending_save() {
        let mut saves = Saves::default();
        let control = PendingEdit {
            kind: EditKind::Control,
            command: json!({"op":"track","track":"keys","gain":0.8}),
        };
        saves.commands.push_back(control);
        assert!(!saves.mixer_only());
        saves.riding = true;
        assert!(saves.mixer_only());
        for cmd in [
            json!({"op":"send","track":"keys","to":"bus-1"}),
            json!({"op":"send","track":"keys","to":"bus-1","pre":true}),
            json!({"op":"send","track":"keys","to":"bus-1","remove":true}),
            json!({"op":"track_eq","track":"keys","band":0,"reset":true}),
            json!({"op":"track","track":"keys","mute":true}),
            json!({"op":"undo"}),
        ] {
            saves.commands.push_back(PendingEdit::new(cmd).unwrap());
            assert!(!saves.mixer_only());
            saves.commands.pop_back();
        }
    }

    #[test]
    fn the_queue_uses_the_shared_operation_lists_and_rejects_non_edits() {
        for op in philoop::PLANNED {
            assert!(PendingEdit::new(json!({"op":op})).unwrap().previewable());
        }
        for op in philoop::FILED.iter().chain(["import"].iter()) {
            assert_eq!(
                PendingEdit::new(json!({"op":op})).unwrap().kind,
                EditKind::File
            );
        }
        for op in ["undo", "redo"] {
            assert_eq!(
                PendingEdit::new(json!({"op":op})).unwrap().kind,
                EditKind::History
            );
        }
        for op in ["save_song", "edit", "sequence", "commit", "ride"] {
            assert!(PendingEdit::new(json!({"op":op})).is_err(), "{op}");
        }
    }

    #[test]
    fn only_the_save_queue_supplies_revision_and_dispatch_fields() {
        let command = json!({"op":"notes","clip":"keys.1","remove":["first"]});
        for field in ["token", "direct", "gesture", "preview"] {
            let mut forged = command.clone();
            forged[field] = json!(true);
            assert!(PendingEdit::new(forged).is_err(), "{field}");
        }
        let edit = PendingEdit::new(command.clone()).unwrap();
        let request = edit.request("current");
        assert_eq!(request["token"], "current");
        assert_eq!(request["direct"], true);
        assert_eq!(edit.command, command);
    }
}
