//! Display each release in the next frame. Persist one gesture per conditional
//! Philoop transaction, always based on the preceding receipt, never a newly
//! observed peer token. The playback follower and receipts can arrive in
//! either order, including one follower update for many transactions.
use super::*;
use anyhow::Result;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Saves {
    commands: VecDeque<Value>,
    // Last followed revision and its confirmed local successors.
    lineage: VecDeque<String>,
    started: Option<Instant>,
    pub play: Option<Value>,
    pub(crate) riding: bool,
    preview_from: Option<usize>,
}

impl Saves {
    /// Only knob and fader levels wait to save, so playback can go on.
    pub(crate) fn mixer_only(&self) -> bool {
        self.riding
            && self.commands.iter().all(|cmd| match cmd["op"].as_str() {
                Some("arrange") => cmd["edits"].as_array().is_some_and(|edits| {
                    edits.iter().all(|e| {
                        e["path"][0] == "tracks"
                            && matches!(e["path"][2].as_str(), Some("gain" | "pan"))
                    })
                }),
                Some("track") => cmd.as_object().is_some_and(|o| {
                    o.keys().all(|k| {
                        matches!(
                            k.as_str(),
                            "op" | "token" | "direct" | "track" | "gain" | "pan" | "stereo_sep"
                        )
                    })
                }),
                Some("send") => cmd.as_object().is_some_and(|o| {
                    o.contains_key("gain")
                        && o.keys().all(|k| {
                            matches!(
                                k.as_str(),
                                "op" | "token" | "direct" | "track" | "to" | "gain"
                            )
                        })
                }),
                Some("track_eq") => cmd.as_object().is_some_and(|o| {
                    o.keys()
                        .any(|k| matches!(k.as_str(), "db" | "hz" | "width"))
                        && o.keys().all(|k| {
                            matches!(
                                k.as_str(),
                                "op" | "token"
                                    | "direct"
                                    | "track"
                                    | "band"
                                    | "db"
                                    | "hz"
                                    | "width"
                            )
                        })
                }),
                Some("effect_mix") => cmd.as_object().is_some_and(|o| {
                    o.contains_key("mix")
                        && o.keys().all(|k| {
                            matches!(k.as_str(), "op" | "token" | "direct" | "effect" | "mix")
                        })
                }),
                _ => false,
            })
    }
    /// How many edits wait to save.
    pub(crate) fn count(&self) -> usize {
        self.commands.len()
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

// An edit planned from the score alone shows before its save is confirmed.
fn immediate(cmd: &Value) -> bool {
    cmd["op"]
        .as_str()
        .is_some_and(|op| philoop::PLANNED.contains(&op))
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
        self.enqueue(cmd, false);
    }

    /// A file edit may follow another file edit. Keep both in the receipt
    /// chain, so a refresh cannot retarget the tail to a peer revision.
    pub(crate) fn queue_file_edit(&mut self, cmd: Value) {
        self.enqueue(cmd, true);
    }

    fn enqueue(&mut self, cmd: Value, file_edit: bool) {
        let history = matches!(cmd["op"].as_str(), Some("undo" | "redo"));
        let stale = file_edit
            && (self.opening()
                || self
                    .pages
                    .pressed
                    .is_some_and(|e| e != self.pages.gesture_epoch));
        let saves = &mut self.pages.saves;
        if stale
            || self.reloading
            || self.pages.needs_refresh
            || self.control.as_ref().is_none_or(|c| c.blocked || !c.ready)
            || (!saves.active() && self.control.as_ref().is_some_and(session::Control::busy))
            || (!file_edit && !history && saves.commands.iter().any(|c| !immediate(c)))
        {
            if file_edit {
                if let Some(song) = &self.song {
                    self.unconfirmed
                        .push(json!({"workspace":song.workspace,"base":song.token,"edit":cmd}));
                    self.pages.failed =
                        "Edit not applied. See FILE › Review unconfirmed edits.".into();
                }
            }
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
        if immediate(&cmd) && saves.commands.iter().all(immediate) {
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
            if let Err(error) = preview(song, &cmd) {
                self.status = format!("Checking edit. {error:#}");
            }
        }
    }

    fn reject_pages(&mut self, error: String) {
        self.gesture = None;
        self.native(json!({"op":"ride","phase":"reject"}));
        let saves = std::mem::take(&mut self.pages.saves);
        self.pages.cancel_drag();
        self.pages.needs_refresh = true;
        if saves.play.is_some() {
            self.stop();
        }
        let song = self.song.as_ref().unwrap();
        for edit in saves.commands {
            self.unconfirmed
                .push(json!({"workspace":song.workspace,"base":saves.lineage.back(),"edit":edit}));
        }
        self.pages.failed = format!("Check edits in FILE › Review unconfirmed edits. {error}");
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
            self.stop();
            self.abort();
            self.refresh_projection();
        }
    }
}

// In-memory display data only. Never send this partial projection back to
// Philoop. The authoring worker checks the original command on the full score.
fn preview(song: &mut Song, cmd: &Value) -> Result<()> {
    let data = song.pages.as_mut().unwrap();
    let plan = philoop::ArrangementEdit::plan(&data.score, &data.clock, cmd)?;
    let next = philoop_music::project_edits(&data.score, &plan.edits)?;
    let meter = philoop_music::Meter::read(&next)?;
    // An edit can change the tempo. Every boundary follows the new one.
    let clock = philoop_music::Clock::new(data.clock.rate(), u64::MAX, &next)?;
    // Resolve all boundaries before replacing any of the visible draft.
    let list = philoop_music::playlist::Playlist::read(&next)?;
    let mut view = philoop::PlaylistView::new(&clock, &next)?;
    // A draft cannot open media or plugin files. Reuse the resolved metadata
    // for unchanged sources, including a new copy of an instrument track.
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
    // Track additions, moves and deletions also change the timeline rows.
    // Associate existing waveforms by clip ID so moves keep their media.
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
            bridge::Track {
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
            track.clips.push(bridge::Clip {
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

    fn saves_with(riding: bool, cmds: Vec<Value>) -> Saves {
        Saves {
            riding,
            commands: cmds.into(),
            ..Default::default()
        }
    }

    #[test]
    fn mixer_only_allows_send_eq_and_effect_mix_rides_only() {
        for cmd in [
            json!({"op":"track","track":"keys","gain":0.8}),
            json!({"op":"track","track":"keys","pan":-0.25}),
            json!({"op":"track","track":"keys","stereo_sep":0.5}),
            json!({"op":"send","track":"keys","to":"bus-1","gain":0.4}),
            json!({"op":"track_eq","track":"keys","band":0,"db":3.5}),
            json!({"op":"track_eq","track":"keys","band":1,"hz":1800.0}),
            json!({"op":"track_eq","track":"keys","band":2,"width":0.4}),
            json!({"op":"effect_mix","effect":"colour","mix":0.5}),
        ] {
            assert!(
                saves_with(true, vec![cmd.clone()]).mixer_only(),
                "expected mixer_only=true for live ride {cmd}"
            );
            assert!(
                !saves_with(false, vec![cmd.clone()]).mixer_only(),
                "expected mixer_only=false when not riding for {cmd}"
            );
        }

        for cmd in [
            json!({"op":"send","track":"keys","to":"bus-1"}),
            json!({"op":"send","track":"keys","to":"bus-1","pre":true}),
            json!({"op":"send","track":"keys","to":"bus-1","remove":true}),
            json!({"op":"track_eq","track":"keys","band":0,"reset":true}),
            json!({"op":"track","track":"keys","mute":true}),
            json!({"op":"effect_mix","effect":"colour"}),
        ] {
            assert!(
                !saves_with(true, vec![cmd.clone()]).mixer_only(),
                "expected mixer_only=false for structural/non-ride op {cmd}"
            );
        }
    }
}
