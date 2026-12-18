//! Gesture boundaries and delivery of applied state to the desktop.
use super::*;
use session::Control;
use uuid::Uuid;

impl Studio {
    pub fn opening(&self) -> bool {
        self.bridge.opening() || self.control.as_ref().is_some_and(|control| !control.ready)
    }

    pub fn editing_paused(&self) -> bool {
        self.closing
            || (self.bench.retired.is_some()
                && self.song.as_ref().is_none_or(|s| s.pages.is_none()))
            || self.opening()
            || self.dialog != Dialog::None
    }

    pub fn refresh_projection(&mut self) {
        if let Some(song) = &self.song {
            self.projection_token = song.token.clone();
            self.reloading = true;
            self.send(json!({"op":"refresh"}));
        }
    }

    pub fn pending(&self) -> bool {
        self.pages.saves.active()
            || self.bench.busy
            || self.bench.retired.is_some()
            || self.control.as_ref().is_some_and(Control::busy)
    }

    /// Playback begins, of the song, a clip or a WAV. Each playback counts
    /// only the dropouts heard during it, however the one before it ended.
    pub(crate) fn start_transport(&mut self, file: bool) {
        self.playing = true;
        self.playing_file = file;
        self.dropouts_before = None;
    }

    pub(crate) fn stop_transport(&mut self) {
        self.pages.saves.play = None;
        if let Some(control) = &self.control {
            control.stop()
        }
        // Like FL Studio, Stop returns to where playback started, even in a
        // selection. A WAV preview leaves the playhead alone.
        if let Some(s) = self
            .song
            .as_ref()
            .filter(|_| self.playing && !self.playing_file)
        {
            self.position = self.started.min(s.horizon - 1);
        }
        self.playing = false;
        self.playing_file = false;
        // A clip looping on its own never moved the song, so its playhead
        // stays where playback started.
        self.looping = None;
        self.visit = 0;
    }

    pub fn stop(&mut self) {
        self.stop_transport();
        self.status = "Stopped".into();
    }

    // Close still fences queued starts when idle. It must not replace a
    // result that just arrived (including in this very input frame).
    pub fn stop_for_close(&mut self) {
        if self.playing {
            self.stop();
        } else {
            self.stop_transport();
        }
        if self.agent.running {
            self.bridge.revoke();
        }
    }

    pub(crate) fn native(&mut self, cmd: Value) {
        if self.opening() && !matches!(cmd["op"].as_str(), Some("ride" | "cancel")) {
            self.status = "Opening song…".into();
            return;
        }
        if (self.reloading || self.pages.needs_refresh)
            && !matches!(cmd["op"].as_str(), Some("ride" | "cancel"))
        {
            self.stop();
            self.dialog = Dialog::Error(
                "The arrangement changed. Review the refreshed song before editing or playing."
                    .into(),
            );
            return;
        }
        if let Some(control) = &mut self.control {
            let op = cmd["op"].as_str().unwrap_or_default();
            if !matches!(op, "pitch" | "play_note" | "repeat" | "cancel" | "ride")
                && control.cancel_priming()
                && !matches!(op, "play" | "play_file" | "seek")
            {
                self.playing = false;
                self.status = "Selection changed. Press Space to hear it.".into();
            }
            if control.send(cmd).is_ok() {
                if control.preparing() {
                    self.status = "Preparing selection… Space stops".into();
                }
                return;
            }
        }
        self.stop();
        self.dialog =
            Dialog::Error("The editor session is unavailable. Reopen this workspace.".into());
    }

    pub fn preview(&mut self, mut cmd: Value) {
        if self.suppressed || self.opening() {
            return;
        }
        let (id, previous) = self
            .gesture
            .get_or_insert_with(|| (Uuid::new_v4().to_string(), Value::Null));
        if *previous == cmd {
            return;
        }
        *previous = cmd.clone();
        cmd["gesture"] = json!(id);
        cmd["preview"] = json!(true);
        self.native(cmd);
    }

    pub fn cancel_preview(&mut self) {
        if let Some((_, draft)) = self.gesture.take() {
            if draft["op"] == "ride" {
                self.native(json!({"op":"ride","phase":"cancel"}));
            } else {
                self.native(json!({"op":"cancel"}));
            }
        }
    }

    pub(crate) fn abort(&mut self) {
        self.pages.cancel_drag();
        self.cancel_preview();
        self.canvas.abort(&mut self.position);
        self.suppressed = true;
    }

    pub fn send(&mut self, mut cmd: Value) {
        let op = cmd["op"].as_str().unwrap_or_default();
        if matches!(op, "new" | "open" | "demo" | "fork") {
            self.cancel_inspection();
        }
        match op {
            "stop" => return self.stop(),
            "play" | "play_file" | "pitch" | "play_note" | "seek" | "repeat" => {
                if op == "repeat" {
                    if let Some(play) = &mut self.pages.saves.play {
                        play["repeat"] = cmd["repeat"].clone();
                        return;
                    }
                }
                if self.pages.saves.active()
                    && !self.pages.saves.mixer_only()
                    && matches!(op, "play" | "seek")
                {
                    self.pages.saves.play = Some(cmd);
                    return;
                }
                return self.native(cmd);
            }
            "undo" | "redo" => {
                if self.gesture.is_some() || self.canvas.dragging() {
                    self.abort();
                    return;
                }
                if self.song.as_ref().is_some_and(|s| s.pages.is_some()) {
                    if self.pages.can_reverse(op == "undo") {
                        self.queue_page(cmd);
                    }
                    return;
                }
                return self.native(cmd);
            }
            "track" | "notes" | "note" | "clip" | "erase" | "nudge" => {
                if self.suppressed {
                    return;
                }
                let id = self
                    .gesture
                    .take()
                    .map(|(id, _)| id)
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                cmd["gesture"] = json!(id);
                return self.native(cmd);
            }
            "discover_harnesses" | "install_harness" | "cancel_harness" | "refresh" | "inspect" => {
            }
            _ => {
                if matches!(
                    op,
                    "new"
                        | "open"
                        | "demo"
                        | "fork"
                        | "section"
                        | "import"
                        | "controls"
                        | "change"
                        | "workspace_undo"
                        | "workspace_redo"
                        | "processor_undo"
                        | "processor_redo"
                ) && self.control.as_ref().is_some_and(Control::preparing)
                {
                    self.stop();
                }
                if self.pending()
                    || (self.bridge.blocks_switch()
                        && !self.bridge.opening()
                        && matches!(op, "new" | "open" | "fork" | "demo"))
                    || self.gesture.is_some()
                    || (self.playing && matches!(op, "new" | "open" | "demo" | "fork"))
                {
                    if op == "export" {
                        self.exporting = false;
                        self.status = "WAV export cancelled".into();
                    }
                    let message = "Finish the edit and wait for it to save. Stop playback before switching songs.";
                    if op == "run_harness" {
                        // Never sent. The message returns to the composer.
                        self.agent.finished(agent::Finished {
                            error: Some(message.into()),
                            ..Default::default()
                        });
                    }
                    if op == "review" {
                        self.agent.sending = false;
                    }
                    self.dialog = Dialog::Error(message.into());
                    return;
                }
            }
        }
        if matches!(op, "new" | "open" | "fork" | "demo") {
            self.projection_token.clear();
            self.reloading = true;
            self.status = "Opening song…".into();
        }
        if matches!(
            op,
            "source"
                | "change"
                | "controls"
                | "processor_undo"
                | "processor_redo"
                | "authorize"
                | "workspace_undo"
                | "read_python"
                | "workspace_redo"
        ) {
            self.bench.begin();
        }
        let export = op == "export";
        let run = op == "run_harness";
        let check = op == "review";
        if let Some(song) = &self.song {
            if cmd.get("token").is_none() {
                cmd["token"] = json!(song.token)
            }
        }
        if let Err(e) = self.bridge.send(cmd) {
            if export {
                self.exporting = false;
                self.status = "WAV export failed".into();
            }
            self.bench.busy = false;
            self.reloading = false;
            if run {
                self.agent.finished(agent::Finished {
                    error: Some(e.to_string()),
                    ..Default::default()
                });
            }
            if check {
                self.agent.sending = false;
            }
            self.dialog = Dialog::Error(e.to_string());
        }
    }

    fn reconcile(&mut self, update: session::Update) {
        let Some(control) = &mut self.control else {
            return;
        };
        #[cfg(test)]
        if update.serial > control.received {
            self.probes.queues.push(update.queued)
        }
        #[cfg(test)]
        if let Some(saved) = update.saved {
            self.probes.saved = Some((saved, std::time::Instant::now()))
        }
        if let Some(drafts) = update.drafts.as_array() {
            for draft in drafts {
                self.agent.change(format!("Unconfirmed edit\n{draft}"));
                self.unconfirmed.push(json!({
                    "workspace": self.song.as_ref().map(|song| &song.workspace),
                    "edit": draft
                }));
            }
        }
        let state = update.status;
        if !control.ready && state["token"].is_string() {
            control.ready = true;
            if !self.bridge.opening() {
                self.save_label = "Saved".into();
                self.status = "Song opened".into();
            }
        }
        for entry in update.recovered {
            self.status = entry.clone();
            self.agent.change(entry);
        }
        let following = self.pages.saves.active();
        let generation_changed = control.generation != update.generation;
        control.blocked = state["blocked"] == true;
        control.generation = update.generation;
        control.received = update.serial;
        control.pending = state["pending"].as_u64().unwrap_or_default() as usize;
        let current = update.transport == Some(control.epoch());
        if generation_changed {
            // A Philoop reset can retire the audio route independently of
            // whether the displayed draft already includes this revision.
            if !following || update.error.is_some() {
                self.abort();
            }
            if !current && self.playing && self.pages.saves.play.is_none() {
                self.stop()
            }
        }
        if current && self.playing && self.pages.saves.play.is_none() {
            // Dropouts keep playing. Count those heard since this play began.
            let missed = state["missed"].as_u64().unwrap_or_default();
            let before = *self.dropouts_before.get_or_insert(missed);
            if state["starting"] == true {
                self.status = "Starting…".into();
            } else if state["playing"] == true {
                self.status = playing_status(
                    state["version"] != state["applied"] && !self.playing_file,
                    missed.saturating_sub(before),
                    state["realtime"] == true,
                );
                if let Some(clip) = &self.looping {
                    // A clip looping on its own keeps the song's playhead
                    // where it was and counts its own time.
                    self.loop_frame = state["frame"].as_u64().unwrap_or(self.loop_frame);
                    let name = self
                        .song
                        .as_ref()
                        .and_then(|s| s.pages.as_ref())
                        .and_then(|d| d.playlist.patterns.get(clip))
                        .map_or("the clip", |p| p.name.as_str());
                    self.status = self
                        .status
                        .replacen("Playing", &format!("Looping {name}"), 1);
                } else if !self.playing_file && !self.canvas.seeking() {
                    self.position = state["frame"].as_u64().unwrap_or(self.position);
                    self.visit = state["visit"].as_u64().unwrap_or_default() as usize;
                }
            } else {
                self.stop()
            }
        }
        // A peer can update just the mixer without a structural reset.
        // Refresh both the classic track and its matching page declaration.
        let mut refresh = !following
            && (update.reset
                || (update.external && self.song.as_ref().is_some_and(|s| s.pages.is_some())));
        let mut changes = vec![];
        let Some(song) = self.song.as_mut().and_then(Arc::get_mut) else {
            unreachable!("updates are applied between frames")
        };
        if let Some(links) = update.links {
            song.links = links;
        }
        if !update.confirmed.is_empty() {
            self.journals[&song.workspace].confirm(update.confirmed);
        }
        if let Some(token) = state["token"].as_str() {
            if song.token != token {
                self.save_label = "Saved".into();
                song.token = token.to_owned();
            }
            if song.pages.is_some() {
                song.undo = self.pages.history(true).is_some();
                song.redo = self.pages.history(false).is_some();
            } else {
                song.undo = state["can_undo"] == true;
                song.redo = state["can_redo"] == true;
            }
        }
        for change in update.changes.into_iter().filter(|_| !following) {
            if change.object.is_null() {
                if change.kind == "notes" {
                    self.canvas.ids.remove(&change.id);
                }
                if change.kind == "clips" && self.canvas.clip.as_ref() == Some(&change.id) {
                    self.canvas.clip = None
                }
            }
            if let Some(desc) = song.reconcile(change) {
                changes.push(desc)
            } else {
                refresh = true
            }
        }
        // A saved live edit can move the end of the song. Redraw the End
        // and the empty bars after it.
        if !following
            && !self.canvas.dragging()
            && state["pending"] == 0
            && state["frames"].as_u64().is_some_and(|f| f != song.frames)
        {
            refresh = true;
        }
        if !update.created.is_empty() {
            self.canvas.ids = update.created.into_iter().collect();
            self.canvas.pick = timeline::Pick::None;
        }
        if !changes.is_empty() {
            self.canvas.cancel_erase();
            let who = if update.external {
                "External edit"
            } else {
                "Local edit"
            };
            self.agent.change(format!("{who}\n{}", changes.join("\n")));
        }
        if refresh || (update.external && self.reloading && self.projection_token != song.token) {
            self.refresh_projection();
        }
        if let Some(error) = update.error {
            if !update.drafts.is_null() {
                self.save_label = "Check changes".into();
            }
            self.dialog = Dialog::Error(
                if update.drafts.as_array().is_some_and(|d| !d.is_empty()) {
                    format!("{error}\nUse Project → Review unconfirmed edits to copy these changes before closing.")
                } else {
                    error
                },
            );
        }
        if let Some((epoch, message)) = update.notice {
            if self.control.as_ref().is_some_and(|c| c.epoch() == epoch) {
                self.status = message;
            }
        }
        if state["blocked"] == true {
            self.stop();
            self.save_label = "Save unconfirmed".into();
            self.status = "Reopen this workspace to verify unsaved edits.".into();
        }
    }

    // Settle every reply, including a source panel requested during export.
    // An error stays in front until explicitly dismissed. Later failures
    // are shown in order, then we resume the latest underlying dialog.
    fn apply_reply(&mut self, apply: impl FnOnce(&mut Self)) {
        let visible = if matches!(self.dialog, Dialog::Error(_)) {
            let behind = self.failures.resume.take().unwrap_or(Dialog::None);
            Some(std::mem::replace(&mut self.dialog, behind))
        } else {
            None
        };
        apply(self);
        if let Some(previous) = visible {
            match std::mem::replace(&mut self.dialog, previous) {
                Dialog::Error(message) => self.failures.waiting.push_back(message),
                other => self.failures.resume = Some(other),
            }
        } else if matches!(self.dialog, Dialog::Error(_)) {
            self.failures.unseen = true;
        }
    }

    pub fn receive(&mut self) {
        // Bound work before the next input frame even if a producer races us.
        for index in 0..32 {
            if index == 31 {
                self.ctx.request_repaint()
            }
            let Some(control) = &self.control else { break };
            match control.events.try_recv() {
                Ok(update) => self.apply_reply(|app| app.reconcile(update)),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(_) => {
                    self.stop();
                    self.control = None;
                    self.save_label = "Save unconfirmed".into();
                    if self.dialog == Dialog::None {
                        self.dialog = Dialog::Error(
                            "The editor session closed. Reopen this workspace to check saved changes.".into(),
                        );
                    }
                    break;
                }
            }
        }
        for index in 0..8 {
            if index == 7 {
                self.ctx.request_repaint()
            }
            let Ok(event) = self.bridge.events.try_recv() else {
                break;
            };
            self.apply_reply(|app| app.event(event))
        }
        self.settle_pages();
        if self.control.as_ref().is_none_or(|c| c.blocked)
            || (!self.reloading
                && self
                    .song
                    .as_ref()
                    .is_none_or(|s| self.bench.retired.as_ref() != Some(&s.token)))
        {
            self.bench.retired = None;
        }
        if self.playing && self.control.as_ref().is_some_and(Control::preparing) {
            self.status = "Preparing selection… Space stops".into();
        }
    }

    pub fn listen_epoch(&self) -> Option<u64> {
        self.reference_epoch
            .filter(|_| self.pitches && !self.playing && !self.agent.running)
    }

    /// The Piano Roll plays a key or note you click, as in FL Studio, but
    /// only while stopped, because hearing it replaces the song.
    pub fn note_epoch(&self) -> Option<u64> {
        self.reference_epoch
            .filter(|_| !self.playing && !self.agent.running)
    }

    /// Latch before egui layout, authoring messages or queued save feedback.
    pub fn urgent_input(&mut self, ctx: &Context, input: &mut RawInput) {
        use eframe::egui::Event;
        // A Stop in this batch, or a reply processed before layout, must
        // never turn an edit made during playback into standalone listening.
        self.reference_epoch =
            if input.focused && !self.playing && !self.agent.running && !self.opening() {
                self.control.as_ref().map(Control::epoch)
            } else {
                None
            };
        if input.viewport().close_requested() {
            self.stop_for_close();
        }
        // We consume a Stop before egui can record the physical keydown.
        // Keep that edge ourselves. Some backends omit the repeat bit.
        let typing = ctx.wants_keyboard_input();
        let mut focused = input.focused;
        if !focused {
            self.space_down = false;
        }
        input.events.retain(|event| match *event {
            Event::WindowFocused(value) => {
                focused = value;
                if !focused {
                    self.space_down = false;
                }
                true
            }
            Event::Key {
                key: Key::Space,
                pressed,
                repeat,
                ..
            } => {
                let was_down = std::mem::replace(&mut self.space_down, pressed && focused);
                if !pressed || typing {
                    true
                } else if !focused || repeat || was_down {
                    false
                } else if self.playing {
                    self.stop();
                    false
                } else {
                    true
                }
            }
            _ => true,
        });
        if !self.playing {
            return;
        }
        let pressed_stop = input.events.iter().any(|event| {
            matches!(
                event,
                eframe::egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } if self.play_rect.contains(*pos)
            )
        });
        if self.dialog == Dialog::None && pressed_stop {
            self.stop();
            self.stop_pressed = true;
        }
    }

    pub fn input(&mut self, ctx: &Context) {
        let (escape, lost, press) = ctx.input(|i| {
            (
                i.key_pressed(Key::Escape),
                !i.focused
                    || i.events
                        .iter()
                        .any(|e| matches!(e, eframe::egui::Event::PointerGone))
                        && !i.pointer.any_released(),
                i.pointer.any_pressed(),
            )
        });
        if press {
            self.suppressed = self.opening() || self.closing;
        }
        if (lost || escape || self.dialog != Dialog::None || self.opening())
            && (self.gesture.is_some() || self.canvas.dragging())
        {
            self.abort();
        }
        self.settle_click(ctx);
    }
    pub fn end_input(&mut self, ctx: &Context) {
        if self.gesture.is_some() && !ctx.input(|i| i.pointer.primary_down()) {
            self.abort();
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            self.stop_pressed = false;
            self.suppressed = false
        }
    }
}

/// The playing status line. Dropouts are counted since this playback began.
fn playing_status(queued: bool, dropouts: u64, realtime: bool) -> String {
    let mut status = String::from(if queued {
        "Playing · change queued"
    } else {
        "Playing"
    });
    if dropouts > 0 {
        let plural = if dropouts == 1 { "" } else { "s" };
        status += &format!(" · {dropouts} dropout{plural}");
        if !realtime {
            status += " (no real-time priority)";
        }
    }
    status
}

#[test]
fn playing_status_counts_dropouts_heard_in_this_playback() {
    assert_eq!(playing_status(false, 0, true), "Playing");
    assert_eq!(playing_status(true, 0, false), "Playing · change queued");
    assert_eq!(playing_status(false, 1, true), "Playing · 1 dropout");
    assert_eq!(
        playing_status(true, 3, false),
        "Playing · change queued · 3 dropouts (no real-time priority)"
    );
}
