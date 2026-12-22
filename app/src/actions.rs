use super::*;
use session::Control;
use uuid::Uuid;

impl Studio {
    pub fn opening(&self) -> bool {
        self.bridge.opening() || self.control.as_ref().is_some_and(|control| !control.ready)
    }

    pub fn editing_paused(&self) -> bool {
        self.closing || self.opening() || self.dialog != Dialog::None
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
        self.pages.saves.active() || self.control.as_ref().is_some_and(Control::busy)
    }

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
        if let Some(s) = self
            .song
            .as_ref()
            .filter(|_| self.playing && !self.playing_file)
        {
            self.position = self.started.min(s.horizon - 1);
        }
        self.playing = false;
        self.playing_file = false;
        self.visit = 0;
    }

    pub fn stop(&mut self) {
        self.editor.paused_in_place = false;
        self.stop_transport();
        self.status = "Stopped".into();
    }

    pub(crate) fn pause_transport(&mut self) {
        if !self.playing {
            return;
        }
        let here = self.position;
        self.stop_transport();
        self.position = here;
        self.editor.paused_in_place = true;
        self.status = "Paused".into();
    }

    pub(crate) fn panic_stop(&mut self) {
        self.abort();
        self.stop();
        self.status = "Sound stopped".into();
    }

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
            && cmd["jump"] != true
        {
            self.stop();
            self.dialog = Dialog::Error(
                "The arrangement changed. Review the refreshed song before editing or playing."
                    .into(),
            );
            return;
        }
        if let Some(control) = &mut self.control {
            if control.send(cmd).is_ok() {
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

    pub(crate) fn switch_blocked(&self) -> bool {
        self.pending()
            || self.saving
            || self.gesture.is_some()
            || self.playing
            || (self.bridge.blocks_switch() && !self.bridge.opening())
    }

    pub fn send(&mut self, cmd: Value) {
        if !self.ask_to_save(&cmd) {
            self.dispatch(cmd);
        }
    }

    pub(crate) fn dispatch(&mut self, mut cmd: Value) {
        let op = cmd["op"].as_str().unwrap_or_default().to_owned();
        let op = op.as_str();
        let load = matches!(op, "new" | "open");
        if load && cmd.get("work_root").is_none() {
            if let Some(home) = &self.home {
                cmd["work_root"] = json!(philoop::untitled::root(home));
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
                        self.agent.finished(assistant::Finished {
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
            self.reloading = false;
            if op == "refresh" {
                self.refresh_in_flight = false;
                self.refresh_queued = false;
            }
            if run {
                self.agent.finished(assistant::Finished {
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
            self.editor.meters.hear(levels, now);
        }
        let state = update.status;
        if !control.ready && state["token"].is_string() {
            control.ready = true;
            if !self.bridge.opening() {
                self.save_label = "Saved".into();
                self.status = "Song opened".into();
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
        let moved = update.serial >= control.moved;
        if generation_changed {
            if !following || update.error.is_some() {
                self.abort();
            }
            if !current && self.playing && self.pages.saves.play.is_none() {
                self.stop()
            }
        }
        if current && self.playing && self.pages.saves.play.is_none() {
            let missed = state["missed"].as_u64().unwrap_or_default();
            let before = *self.dropouts_before.get_or_insert(missed);
            if state["starting"] == true {
                if state["playing"] != true {
                    self.status = "Starting…".into();
                }
            } else if state["playing"] == true {
                self.status = playing_status(
                    state["version"] != state["applied"] && !self.playing_file,
                    missed.saturating_sub(before),
                    state["realtime"] == true,
                );
                if !self.playing_file && moved {
                    self.position = state["frame"].as_u64().unwrap_or(self.position);
                    self.visit = state["visit"].as_u64().unwrap_or_default() as usize;
                }
            } else {
                self.stop()
            }
        }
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
        for change in update.changes.into_iter().filter(|_| !following) {
            let what = if change.object.is_null() {
                "Removed"
            } else {
                "Changed"
            };
            changes.push(format!("{what} {} {}", change.kind, change.id));
            refresh = true;
        }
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
    }

    pub fn note_epoch(&self) -> Option<u64> {
        self.reference_epoch
            .filter(|_| !self.playing && !self.agent.running)
    }

    pub fn urgent_input(&mut self, ctx: &Context, input: &mut RawInput) {
        use eframe::egui::Event;
        self.editor.windows.paused = self.editing_paused();
        self.editor.windows.keys(ctx, input);
        self.reference_epoch =
            if input.focused && !self.playing && !self.agent.running && !self.opening() {
                self.control.as_ref().map(Control::epoch)
            } else {
                None
            };
        if input.viewport().close_requested() {
            self.stop_for_close();
        }
        // EXTERNAL: We consume a Stop before egui can record the physical keydown.
        //   Keep that edge ourselves. Some backends omit the repeat bit.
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
        let roll_rect = self.editor.bottom_rect;
        let roll_focused = self.active_pane() == Some(editor::Pane::PianoRoll);
        let raw_alt = input.modifiers.alt;
        self.editor.roll_alt_wheel = 0.;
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
                && ptr.is_some_and(|p| roll_rect.contains(p)) =>
            {
                let scale = match unit {
                    eframe::egui::MouseWheelUnit::Point => 1.0,
                    eframe::egui::MouseWheelUnit::Line => line_speed,
                    eframe::egui::MouseWheelUnit::Page => line_speed * 3.0,
                };
                self.editor.roll_alt_wheel += delta.y * scale;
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
