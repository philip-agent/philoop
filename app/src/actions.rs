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
        let Some(song) = &self.song else {
            return;
        };
        self.projection_token = song.token.clone();
        self.reloading = true;
        if self.refresh_in_flight || self.closing {
            self.refresh_queued = true;
            return;
        }
        self.refresh_in_flight = true;
        self.refresh_queued = false;
        self.send(json!({"op":"refresh"}));
    }

    pub fn pending(&self) -> bool {
        self.pages.saves.active()
            || self.bench.busy
            || self.bench.retired.is_some()
            || self.control.as_ref().is_some_and(Control::busy)
    }

    /// Playback begins, of the song or a WAV. Each playback counts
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
        // A pattern looping on its own never moved the song, so its
        // playhead stays where playback started.
        self.looping = None;
        self.visit = 0;
    }

    pub fn stop(&mut self) {
        self.fl.paused_in_place = false;
        self.stop_transport();
        self.status = "Stopped".into();
    }

    /// FL Studio's Ctrl+Space: pause in place without snapping back to where
    /// playback started.
    pub(crate) fn pause_transport(&mut self) {
        if !self.playing {
            return;
        }
        let here = self.position;
        self.stop_transport();
        self.position = here;
        self.fl.paused_in_place = true;
        self.status = "Paused".into();
    }

    /// FL Studio's Ctrl+H: stop all sound immediately (panic).
    pub(crate) fn panic_stop(&mut self) {
        self.abort();
        self.stop();
        self.status = "Sound stopped".into();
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
        self.suppressed = true;
    }

    /// Whether another song cannot open yet: an edit is still saving, a
    /// gesture or playback is in progress, or a request is on its way.
    pub(crate) fn switch_blocked(&self) -> bool {
        self.pending()
            || self.saving
            || self.gesture.is_some()
            || self.playing
            || (self.bridge.blocks_switch() && !self.bridge.opening())
    }

    /// Before another song replaces a song with unsaved changes, ask whether
    /// to save it, as FL Studio does.
    pub fn send(&mut self, cmd: Value) {
        if !self.ask_to_save(&cmd) {
            self.dispatch(cmd);
        }
    }

    pub(crate) fn dispatch(&mut self, mut cmd: Value) {
        let op = cmd["op"].as_str().unwrap_or_default().to_owned();
        let op = op.as_str();
        let load = matches!(op, "new" | "open" | "demo");
        if load {
            self.cancel_inspection();
            if cmd.get("work_root").is_none() {
                if let Some(home) = &self.home {
                    cmd["work_root"] = json!(philoop::untitled::root(home));
                }
            }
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
                if self.gesture.is_some() {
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
            "discover_harnesses" | "install_harness" | "cancel_harness" | "refresh" => {}
            _ => {
                if matches!(
                    op,
                    "new"
                        | "open"
                        | "demo"
                        | "section"
                        | "import"
                        | "controls"
                        | "change"
                        | "processor_undo"
                        | "processor_redo"
                ) && self.control.as_ref().is_some_and(Control::preparing)
                {
                    self.stop();
                }
                if (load && self.switch_blocked())
                    || (!load && (self.pending() || self.gesture.is_some()))
                {
                    if op == "export" {
                        self.exporting = false;
                        self.status = "WAV export cancelled".into();
                    }
                    if op == "save_song" {
                        self.saving = false;
                        self.after_save = None;
                        self.status = "Save cancelled".into();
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
                        self.agent.unsend();
                    }
                    self.dialog = Dialog::Error(message.into());
                    return;
                }
            }
        }
        if load {
            self.projection_token.clear();
            self.refresh_queued = false;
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
                | "read_python"
        ) {
            self.bench.begin();
        }
        let export = op == "export";
        let save = op == "save_song";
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
            if save {
                self.saving = false;
                self.after_save = None;
                self.status = "Save song failed".into();
            }
            self.bench.busy = false;
            self.reloading = false;
            if op == "refresh" {
                self.refresh_in_flight = false;
                self.refresh_queued = false;
            }
            if run {
                self.agent.finished(agent::Finished {
                    error: Some(e.to_string()),
                    ..Default::default()
                });
            }
            if check {
                self.agent.unsend();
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
        if let Some(levels) = update.levels {
            let now = self.ctx.input(|i| i.time);
            self.fl.meters.hear(levels, now);
        }
        let state = update.status;
        if !control.ready && state["token"].is_string() {
            control.ready = true;
            if !self.bridge.opening() {
                self.save_label = "Saved".into();
                self.status = "Song opened".into();
                // Once, like FL Studio's reminders in the hint bar: where
                // the last session's unsaved work went.
                let kept = std::mem::take(&mut self.kept);
                if !kept.is_empty() {
                    let open = self.song.as_ref().map_or("", |s| s.title.as_str());
                    self.status = if kept.iter().any(|title| title == open) {
                        "Kept your unsaved work: FILE › Revert to last backup".into()
                    } else {
                        format!(
                            "Kept unsaved changes to {}. Open, then Revert to last backup",
                            kept.join(", ")
                        )
                    };
                }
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
                if let Some(pattern) = &self.looping {
                    // A pattern looping on its own keeps the song's playhead
                    // where it was and counts its own time.
                    self.loop_frame = state["frame"].as_u64().unwrap_or(self.loop_frame);
                    let name = self
                        .song
                        .as_ref()
                        .and_then(|s| s.pages.as_ref())
                        .map_or(pattern.as_str(), |d| fl::pattern_name(d, pattern));
                    self.status = self
                        .status
                        .replacen("Playing", &format!("Looping {name}"), 1);
                } else if !self.playing_file {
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
        // The desktop edits a Playlist song through the edit queue, never
        // the session, so a change the session reports comes from elsewhere.
        // Show the whole song again.
        for change in update.changes.into_iter().filter(|_| !following) {
            let what = if change.object.is_null() {
                "Removed"
            } else {
                "Changed"
            };
            changes.push(format!("{what} {} {}", change.kind, change.id));
            refresh = true;
        }
        // A saved live edit can move the end of the song. Redraw the End
        // and the empty bars after it.
        if !following
            && self.gesture.is_none()
            && state["pending"] == 0
            && state["frames"].as_u64().is_some_and(|f| f != song.frames)
        {
            refresh = true;
        }
        if !changes.is_empty() {
            let who = if update.external {
                "External edit"
            } else {
                "Local edit"
            };
            self.agent.change(format!("{who}\n{}", changes.join("\n")));
        }
        // A blocked writer has lost its workspace. Only a verified reopen
        // recovers it, so a fresh projection would fail the same way.
        if (refresh || (update.external && self.reloading && self.projection_token != song.token))
            && state["blocked"] != true
        {
            self.refresh_projection();
        }
        if let Some(error) = update.error {
            if !update.drafts.is_null() {
                self.save_label = "Check changes".into();
            }
            self.dialog = Dialog::Error(
                if update.drafts.as_array().is_some_and(|d| !d.is_empty()) {
                    format!("{error}\nUse FILE › Review unconfirmed edits to copy these changes before closing.")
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

    /// A note you click plays on its own, as in FL Studio, but only while
    /// stopped, because hearing it takes the output from the song.
    pub fn note_epoch(&self) -> Option<u64> {
        self.reference_epoch
            .filter(|_| !self.playing && !self.agent.running)
    }

    /// Latch before egui layout, authoring messages or queued save feedback.
    pub fn urgent_input(&mut self, ctx: &Context, input: &mut RawInput) {
        use eframe::egui::Event;
        // FL Studio's window keys, F5 to F12, Enter and Tab, go to the
        // windows before egui sees them. A dialog or a text field keeps them.
        self.fl.windows.paused = self.editing_paused();
        self.fl.windows.keys(ctx, input);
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
        let mut ptr = ctx.input(|i| i.pointer.latest_pos());
        for ev in &input.events {
            if let Event::PointerMoved(p) = *ev {
                ptr = Some(p);
            }
        }
        let line_speed = ctx.options(|o| o.line_scroll_speed).max(1.);
        let roll_rect = self.fl.windows.rect(&windows::Win::PianoRoll);
        let roll_focused = self.fl.windows.focused() == Some(&windows::Win::PianoRoll);
        let raw_alt = input.modifiers.alt;
        self.fl.roll_alt_wheel = 0.;
        input.events.retain(|event| match *event {
            Event::WindowFocused(value) => {
                focused = value;
                if !focused {
                    self.space_down = false;
                }
                true
            }
            Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } if (modifiers.alt || raw_alt)
                && !modifiers.command
                && !modifiers.ctrl
                && roll_focused
                && roll_rect.is_some_and(|r| ptr.is_some_and(|p| r.contains(p))) =>
            {
                let scale = match unit {
                    eframe::egui::MouseWheelUnit::Point => 1.0,
                    eframe::egui::MouseWheelUnit::Line => line_speed,
                    eframe::egui::MouseWheelUnit::Page => line_speed * 3.0,
                };
                self.fl.roll_alt_wheel += delta.y * scale;
                false
            }
            Event::Key {
                key: Key::Space,
                pressed,
                repeat,
                modifiers,
                ..
            } => {
                let was_down = std::mem::replace(&mut self.space_down, pressed && focused);
                if !pressed || typing {
                    true
                } else if !focused || repeat || was_down {
                    false
                } else if self.playing {
                    if modifiers.command {
                        self.pause_transport();
                    } else {
                        self.stop();
                    }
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
        // Esc during a tempo drag keeps the tempo, before anything else
        // hears the key.
        if (lost || escape || self.dialog != Dialog::None) && self.tempo.dragging() {
            self.tempo.cancel();
            self.suppressed = true;
        }
        if (lost || escape || self.dialog != Dialog::None || self.opening())
            && self.gesture.is_some()
        {
            self.abort();
        }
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
