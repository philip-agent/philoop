use super::*;
use bridge::{Catalog, Provider};
#[cfg(not(test))]
use rfd::FileDialog;
use std::{path::Path, time::Instant};

mod context;
mod markdown;
mod picker;
mod recorder;
mod thread;
use context::Scope;
pub use recorder::{AudioNote, Input};
pub use thread::Finished;
use thread::Turn;

/// A time as minutes, seconds and milliseconds, as "01:02.500".
fn time(frame: u64, rate: u64) -> String {
    let t = frame.saturating_mul(1000) / rate.max(1);
    format!("{:02}:{:02}.{:03}", t / 60000, (t / 1000) % 60, t % 1000)
}

fn interval_label([a, b]: [u64; 2], rate: u64) -> String {
    if b.saturating_sub(a).saturating_mul(1000) < rate {
        format!("Frames [{a}, {b})")
    } else {
        format!("{} – {}", time(a, rate), time(b, rate))
    }
}

/// Draw one bar per column. A finished note fills the strip. A recording
/// grows to the right and then scrolls, newest last.
fn bars(p: &Painter, wave: Rect, peaks: &[f32], recording: bool, played: Option<f32>) {
    let n = (wave.width() / 3.).floor().max(1.) as usize;
    let len = peaks.len();
    let columns: Vec<f32> = if recording || len == 0 {
        peaks[len.saturating_sub(n)..].to_vec()
    } else {
        (0..n)
            .map(|i| {
                let a = i * len / n;
                let b = ((i + 1) * len / n).clamp(a + 1, len);
                peaks[a..b].iter().copied().fold(0., f32::max)
            })
            .collect()
    };
    let half = wave.height() / 2.;
    for (i, v) in columns.iter().enumerate() {
        let x = wave.left() + i as f32 * 3. + 1.;
        // A square root keeps quiet speech visible beside loud playing.
        let h = (v.sqrt() * half).max(1.);
        let heard = played.is_some_and(|f| (i as f32 + 0.5) / columns.len() as f32 <= f);
        let color = if recording || heard { ACCENT } else { WHITE };
        p.block(
            Rect::from_center_size(pos2(x, wave.center().y), vec2(2., 2. * h)),
            1,
            color,
        );
    }
}

#[derive(Default)]
pub struct Agent {
    pub running: bool,
    // Send was clicked and the harness is checking the message. It runs as
    // soon as the check succeeds.
    pub sending: bool,
    // The Agent window shows this song's changes in place of the conversation.
    pub(crate) changes: bool,
    history: Vec<String>,
    request: String,
    // Recorded attachments in order. They go with Send or Save file, never alone.
    pub notes: Vec<AudioNote>,
    pub input: Input,
    // This song's conversation, and the context of the message being sent.
    turns: Vec<Turn>,
    context: Option<String>,
    // The audio note file playing on the output, and since when.
    playing: Option<(PathBuf, Instant)>,
    catalog: Catalog,
    selected: Option<Provider>,
    models: std::collections::HashMap<String, String>,
    efforts: std::collections::HashMap<String, String>,
    custom_models: std::collections::HashMap<String, String>,
    custom_open: std::collections::HashMap<String, bool>,
    scanning: bool,
    installing: Option<String>,
    notice: Option<(bool, String)>,
    whole_for: Option<Scope>,
}

impl Agent {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop any recording and wait for it. Empty takes leave no note.
    pub fn finish_recording(&mut self) -> Option<String> {
        let mut error = None;
        for note in &mut self.notes {
            if let Some(e) = note.finish() {
                error.get_or_insert(e);
            }
        }
        self.notes.retain(|n| !n.note.samples.is_empty());
        error
    }

    pub fn recording(&self) -> bool {
        self.notes.iter().any(AudioNote::recording)
    }

    /// Clear the draft and conversation when another song opens. A recording
    /// in progress stops first, so the microphone never stays open out of view.
    pub fn switch(&mut self) -> Option<String> {
        let error = self.finish_recording();
        self.playing = None;
        self.context = None;
        self.whole_for = None;
        self.request.clear();
        self.notes.clear();
        self.turns.clear();
        self.history.clear();
        error
    }

    /// The composer text and the length of the conversation.
    #[cfg(test)]
    pub fn draft(&self) -> (&str, usize) {
        (&self.request, self.turns.len())
    }

    #[cfg(test)]
    pub fn choose(&mut self, provider: Provider) {
        self.selected = Some(provider);
    }

    /// The finished notes' files, in order. Recording must stop before a request.
    fn attachments(&self) -> Vec<&Path> {
        self.notes
            .iter()
            .filter(|n| !n.recording() && !n.note.samples.is_empty())
            .map(|n| n.file.as_path())
            .collect()
    }

    fn compose(&self, scope: &Scope) -> Value {
        let mut cmd = scope.request(&self.request);
        let files = self.attachments();
        if !files.is_empty() {
            cmd["audio_notes"] = json!(files);
        }
        cmd
    }

    fn review_request(&self, scope: &Scope) -> Option<Value> {
        let item = self.selected.as_ref()?;
        let mut cmd = self.compose(scope);
        cmd["op"] = json!("review");
        cmd["provider"] = json!(item.id);
        cmd["entry"] = json!(item.entry);
        cmd["model"] = json!(item.model);
        if item.custom_model {
            cmd["custom_model"] = json!(true);
        }
        if !item.effort.is_empty() {
            cmd["effort"] = json!(item.effort);
        }
        cmd["listen"] = json!(true);
        if let Some(earlier) = self.conversation() {
            cmd["conversation"] = earlier;
        }
        Some(cmd)
    }

    pub fn record(&mut self, before: &Song, after: &Song, status: Option<&str>) {
        let mut changes = vec![];
        for t in &after.tracks {
            let Some(old) = before.tracks.iter().find(|o| o.id == t.id) else {
                changes.push(format!("Added {}", t.name));
                continue;
            };
            if t.name != old.name {
                changes.push(format!("{} → {}", old.name, t.name));
            }
            if t.processors != old.processors {
                changes.push(format!(
                    "{}   Sound\n{} → {}",
                    t.name,
                    old.processors.join(", "),
                    t.processors.join(", ")
                ));
            }
            if t.gain != old.gain {
                changes.push(format!("{}   {} → {}", t.name, db(old.gain), db(t.gain)));
            }
            if t.pan != old.pan {
                changes.push(format!("{}   Pan {:.2} → {:.2}", t.name, old.pan, t.pan));
            }
            if t.mute != old.mute {
                changes.push(format!(
                    "{}   {}",
                    t.name,
                    if t.mute { "Muted" } else { "Unmuted" }
                ));
            }
            if t.solo != old.solo {
                changes.push(format!(
                    "{}   {}",
                    t.name,
                    if t.solo { "Solo on" } else { "Solo off" }
                ));
            }
            if t.notes != old.notes {
                let delta = t.notes.len() as i64 - old.notes.len() as i64;
                changes.push(if delta == 0 {
                    format!("{}   Edited notes", t.name)
                } else {
                    format!("{}   {delta:+} notes", t.name)
                });
            }
            if !t
                .clips
                .iter()
                .map(|c| (&c.id, c.start, c.end))
                .eq(old.clips.iter().map(|c| (&c.id, c.start, c.end)))
            {
                changes.push(format!("{}   Edited audio", t.name));
            }
        }
        for t in before
            .tracks
            .iter()
            .filter(|t| after.tracks.iter().all(|o| o.id != t.id))
        {
            changes.push(format!("Removed {}", t.name));
        }
        if !before
            .regions
            .iter()
            .map(|r| (&r.name, r.start, r.end))
            .eq(after.regions.iter().map(|r| (&r.name, r.start, r.end)))
        {
            changes.push("Edited sections".into());
        }
        if before.meter != after.meter {
            changes.push(format!("Time signature {} → {}", before.meter, after.meter));
        }
        if changes.is_empty() {
            changes.push("Song updated".into());
        }
        let who = if status == Some("Shared edit received") {
            "External edit"
        } else {
            "Local edit"
        };
        self.change(format!("{who}\n{}", changes.join("\n")));
    }
    pub fn change(&mut self, message: String) {
        self.history.insert(0, message);
        self.history.truncate(100);
    }

    fn program_name(&self) -> String {
        if let Some(name) = &self.installing {
            return format!("Installing {name}…");
        }
        if let Some(item) = &self.selected {
            return format!("{}   ·   {}", item.name, item.display_model());
        }
        let count = self
            .catalog
            .items
            .iter()
            .filter(|p| p.entry.is_some())
            .count();
        if count > 0 {
            format!("Choose harness   ·   {count} found")
        } else {
            "Choose harness".into()
        }
    }
}

impl Studio {
    fn request(&mut self, s: &Song, scope: &Scope, offline: bool) {
        if self.agent.recording() {
            self.dialog = Dialog::Error("Stop recording the audio note first.".into());
            return;
        }
        if self.agent.request.trim().is_empty() && self.agent.attachments().is_empty() {
            self.dialog = Dialog::Error("Write a request or record an audio note first.".into());
            return;
        }
        if offline {
            #[cfg(test)]
            let path = s.workspace.with_file_name("request.json");
            #[cfg(not(test))]
            let Some(path) = ({
                let mut dialog = match self.saved_path.as_deref().and_then(Path::parent) {
                    Some(dir) => FileDialog::new().set_directory(dir),
                    None => FileDialog::new(),
                };
                dialog = dialog
                    .set_file_name("Idea.philoop.json")
                    .set_title("Save request")
                    .add_filter("JSON", &["json"]);
                dialog.save_file()
            }) else {
                return;
            };
            let mut cmd = self.agent.compose(scope);
            cmd["op"] = json!("handoff");
            cmd["path"] = json!(path);
            self.send(cmd);
        } else if let Some(cmd) = self.agent.review_request(scope) {
            if self.agent.sending {
                return;
            }
            if self.exporting {
                self.dialog = Dialog::Error("Let the WAV export finish first.".into());
                return;
            }
            // Label the message with what it was about once it is sent.
            let (detail, span) = scope.detail(s);
            self.agent.context = Some(if *scope == Scope::Song {
                format!("Whole song   ·   {span}")
            } else {
                format!("{detail}   ·   {span}")
            });
            // The click is the musician's permission to run the harness. The
            // worker checks the message first, then `send_checked` runs it.
            self.agent.sending = true;
            self.send(cmd);
        } else {
            self.scan_harnesses();
            self.dialog = Dialog::Harness;
        }
    }

    pub fn agent_pane(&mut self, ui: &mut Ui, s: &Song, r: Rect) {
        self.agent_drop(ui, r);
        let p = ui.painter().clone();
        p.block(r, 0, PANEL);
        let x = r.left() + 16.;
        let y = r.top() + 24.;
        let w = r.width() - 32.;
        for (i, (label, glyph)) in [("Agent", ph::CHAT), ("Changes", ph::LIST)]
            .into_iter()
            .enumerate()
        {
            let active = self.agent.changes == (i == 1);
            let a = rect(
                x + i as f32 * 92.,
                y - 23.,
                if i == 0 { 74. } else { 92. },
                47.,
            );
            let resp = target(ui, a, ("tab", i));
            let color = if active || resp.hovered() {
                WHITE
            } else {
                QUIET
            };
            p.label(pos2(a.left(), y), Align2::LEFT_CENTER, glyph, 17., color);
            p.bold(
                pos2(a.left() + 23., y - 1.),
                Align2::LEFT_CENTER,
                label,
                14.,
                color,
            );
            if active {
                p.block(rect(a.left(), a.bottom() - 2., a.width(), 2.), 1, ACCENT);
            }
            if resp.clicked() {
                self.agent.changes = i == 1;
            }
        }
        if !self.agent.changes
            && !self.agent.running
            && !self.agent.turns.is_empty()
            && tool(
                ui,
                pos2(r.right() - 22., y),
                ph::NOTE_PENCIL,
                "New conversation. The agent no longer sees the earlier messages.",
                false,
            )
        {
            if self.agent.playing.take().is_some() {
                self.send(json!({"op":"stop"}));
            }
            self.agent.clear();
        }
        p.rule(pos2(r.left(), y + 24.), pos2(r.right(), y + 24.), LINE);
        let top = y + 46.;
        if self.agent.changes {
            p.bold(
                pos2(x, top),
                Align2::LEFT_CENTER,
                "This session",
                14.,
                WHITE,
            );
            if self.agent.history.is_empty() {
                p.label(
                    pos2(x, top + 34.),
                    Align2::LEFT_CENTER,
                    "Edits to this song will appear here.",
                    13.,
                    QUIET,
                );
            }
            ui.scope_builder(
                UiBuilder::new().max_rect(rect(x, top + 26., w, r.bottom() - top - 38.)),
                |ui| {
                    ScrollArea::vertical().id_salt("changes").show(ui, |ui| {
                        ui.set_max_width(w - 12.);
                        for entry in &self.agent.history {
                            ui.label(entry);
                            ui.separator();
                        }
                    });
                },
            );
            return;
        }
        p.bold(
            pos2(x, top + 2.),
            Align2::LEFT_CENTER,
            "Context",
            15.,
            WHITE,
        );
        let selected = Scope::selection(&self.fl.focus, s.pages.as_ref(), self.range, &self.order);
        let can_toggle = selected != Scope::Song;
        let mut swap = false;
        if can_toggle {
            let toggle = rect(x + w - 110., top - 12., 110., 28.);
            let resp = target(ui, toggle, "context")
                .on_hover_text("Switch between this selection and the whole song");
            if resp.hovered() {
                p.block(toggle, 5, LINE);
            }
            p.label(
                pos2(x + w - 8., top + 2.),
                Align2::CENTER_CENTER,
                ph::SWAP,
                14.,
                QUIET,
            );
            swap = resp.clicked();
        }
        let scope = self.agent.scope(selected, swap);
        let whole = scope == Scope::Song;
        p.label(
            pos2(x + w - if can_toggle { 23. } else { 0. }, top + 1.),
            Align2::RIGHT_CENTER,
            if whole { "Whole song" } else { "Selection" },
            13.,
            QUIET,
        );
        let card = rect(x, top + 25., w, 89.);
        p.block(card, 8, BG);
        p.outline(card, 8, LINE);
        let title = scope.title(s);
        let (glyph, tint) = if scope.uses_sound() {
            (ph::PIANO_KEYS, COLORS[0])
        } else {
            (ph::WAVEFORM, WHITE)
        };
        let p_card = p.with_clip_rect(card.shrink(4.));
        p_card.label(
            pos2(x + 14., card.top() + 21.),
            Align2::LEFT_CENTER,
            glyph,
            19.,
            tint,
        );
        p_card.bold(
            pos2(x + 41., card.top() + 21.),
            Align2::LEFT_CENTER,
            &title,
            14.,
            WHITE,
        );
        let (detail, span) = scope.detail(s);
        p_card.label(
            pos2(x + 15., card.top() + 45.),
            Align2::LEFT_CENTER,
            &detail,
            13.,
            QUIET,
        );
        p_card.text(
            pos2(x + 15., card.top() + 67.),
            Align2::LEFT_CENTER,
            span,
            FontId::monospace(13.),
            WHITE,
        );
        let input_h = (r.height() * 0.185).clamp(93., 171.);
        let bottom = r.bottom() - 56.;
        // Up to three note rows show at once. More scroll.
        let strip = self.agent.notes.len().min(3) as f32 * 46.;
        let show_controls = self.agent.installing.is_none() && self.agent.selected.is_some();
        let edit_top = bottom - input_h - 12. - strip;
        let composer = edit_top - if show_controls { 64. } else { 39. };
        let body = rect(x, card.bottom() + 23., w, composer - card.bottom() - 39.);
        ui.scope_builder(UiBuilder::new().max_rect(body),|ui|{
            ScrollArea::vertical().id_salt("thread").stick_to_bottom(true).show(ui,|ui|{
                ui.set_max_width(w-10.);
                if !self.agent.turns.is_empty(){
                    self.thread(ui,w-10.);
                }else{
                    ui.label(RichText::new("Start a conversation").size(16.).strong().color(WHITE));
                    ui.add_space(3.);
                    ui.label(RichText::new("Describe a change or record an audio note, then send it. Replies appear here, and each new message reaches the agent with the conversation so far.").size(14.).color(QUIET));
                }
            });
        });
        p.rule(
            pos2(r.left(), composer - 14.),
            pos2(r.right(), composer - 14.),
            LINE,
        );
        if show_controls {
            let selected = self.agent.selected.as_ref().unwrap().clone();
            let header = rect(x, composer, w, 26.);
            let settings = target(ui, header, "harness_config")
                .on_hover_text("Find, install or choose a local agent harness");
            p.label(
                pos2(x, composer + 13.),
                Align2::LEFT_CENTER,
                ph::GEAR_SIX,
                17.,
                QUIET,
            );
            p.with_clip_rect(header.shrink2(vec2(20., 0.))).bold(
                pos2(x + 24., composer + 12.),
                Align2::LEFT_CENTER,
                &selected.name,
                14.,
                if settings.hovered() { ACCENT } else { WHITE },
            );
            p.label(
                pos2(x + w - 10., composer + 13.),
                Align2::CENTER_CENTER,
                ph::CARET_RIGHT,
                14.,
                QUIET,
            );
            if settings.clicked() {
                self.scan_harnesses();
                self.dialog = Dialog::Harness;
            }
            let row_y = composer + 30.;
            let locked = self.agent.running || self.agent.sending;
            let efforts = selected.available_efforts();
            let (model_w, effort_rect) = if !efforts.is_empty() {
                let effort_w = (w * 0.36).clamp(84., 112.);
                let model_w = (w - effort_w - 6.).max(90.);
                (model_w, Some(rect(x + model_w + 6., row_y, effort_w, 24.)))
            } else {
                (w, None)
            };
            let model_rect = rect(x, row_y, model_w, 24.);
            let mut next_model = None;
            let mut next_effort = None;
            let mut open_custom = false;
            ui.scope_builder(UiBuilder::new().max_rect(model_rect), |ui| {
                ui.add_enabled_ui(!locked, |ui| {
                    ComboBox::from_id_salt("agent-model")
                        .width(model_rect.width())
                        .selected_text(&selected.model_name)
                        .show_ui(ui, |ui| {
                            for opt in &selected.models {
                                if ui
                                    .selectable_label(
                                        !selected.custom_model && selected.model == opt.id,
                                        &opt.name,
                                    )
                                    .clicked()
                                {
                                    next_model = Some(opt.id.clone());
                                }
                            }
                            if !selected.models.is_empty() {
                                ui.separator();
                            }
                            if ui
                                .selectable_label(selected.custom_model, "Custom…")
                                .clicked()
                            {
                                open_custom = true;
                            }
                        });
                });
            });
            if let Some(effort_rect) = effort_rect {
                ui.scope_builder(UiBuilder::new().max_rect(effort_rect), |ui| {
                    ui.add_enabled_ui(!locked, |ui| {
                        ComboBox::from_id_salt("agent-effort")
                            .width(effort_rect.width())
                            .selected_text(bridge::effort_label(&selected.effort))
                            .show_ui(ui, |ui| {
                                for level in efforts {
                                    if ui
                                        .selectable_label(
                                            selected.effort == *level,
                                            bridge::effort_label(level),
                                        )
                                        .clicked()
                                    {
                                        next_effort = Some(level.clone());
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Reasoning effort");
                    });
                });
            }
            if let Some(model_id) = next_model {
                self.agent.set_model(&selected.id, &model_id);
            } else if let Some(level) = next_effort {
                self.agent.set_effort(&selected.id, &level);
            } else if open_custom {
                self.agent.open_custom_model(&selected.id);
                self.scan_harnesses();
                self.dialog = Dialog::Harness;
            }
        } else {
            let config = rect(x, composer, w, 29.);
            let settings = target(ui, config, "harness_config")
                .on_hover_text("Find, install or choose a local agent harness");
            p.label(
                pos2(x, composer + 14.),
                Align2::LEFT_CENTER,
                ph::GEAR_SIX,
                17.,
                QUIET,
            );
            p.with_clip_rect(config.shrink2(vec2(20., 0.))).bold(
                pos2(x + 24., composer + 13.),
                Align2::LEFT_CENTER,
                &self.agent.program_name(),
                14.,
                if settings.hovered() { ACCENT } else { WHITE },
            );
            p.label(
                pos2(x + w - 10., composer + 15.),
                Align2::CENTER_CENTER,
                ph::CARET_RIGHT,
                14.,
                QUIET,
            );
            if settings.clicked() {
                self.scan_harnesses();
                self.dialog = Dialog::Harness;
            }
        }
        let edit = rect(x, edit_top, w, input_h);
        ui.scope_builder(UiBuilder::new().max_rect(edit), |ui| {
            ui.set_clip_rect(edit);
            ScrollArea::vertical()
                .id_salt("compose")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_sized(
                        [w, input_h],
                        TextEdit::multiline(&mut self.agent.request)
                            .desired_width(w)
                            // Keep text clear of the microphone in the corner.
                            .margin(Margin {
                                left: 12,
                                right: 36,
                                top: 12,
                                bottom: 12,
                            })
                            .hint_text(if whole {
                                "Describe a change to the song…"
                            } else {
                                "Describe a change to this selection…"
                            }),
                    );
                });
        });
        // Both buttons sense clicks only. Keep a press from starting a text
        // drag underneath, which would focus the request box.
        let corner = |dy: f32| pos2(edit.right() - 20., edit.bottom() - dy);
        let mut presses = vec![];
        for (dy, key) in [(20., "record-note"), (52., "attach-note")] {
            #[cfg(test)]
            self.pages.probes.insert(key.into(), corner(dy));
            let r = Rect::from_center_size(corner(dy), vec2(31., 31.));
            presses.push(ui.interact(r, ui.id().with((key, "press")), Sense::drag()));
        }
        if self.agent.notes.len() >= philoop::note::MOST {
            let full = format!(
                "A message can carry up to {} audio notes",
                philoop::note::MOST
            );
            for (press, (dy, glyph)) in presses
                .into_iter()
                .zip([(20., ph::MICROPHONE), (52., ph::PAPERCLIP)])
            {
                press.on_hover_text(&full);
                ui.painter()
                    .label(corner(dy), Align2::CENTER_CENTER, glyph, 19., LINE);
            }
        } else {
            let more = !self.agent.notes.is_empty();
            if !self.agent.recording()
                && tool(
                    ui,
                    corner(20.),
                    ph::MICROPHONE,
                    if more {
                        "Record another audio note"
                    } else {
                        "Record an audio note"
                    },
                    false,
                )
            {
                self.record_note(None);
            }
            if tool(
                ui,
                corner(52.),
                ph::PAPERCLIP,
                "Attach audio files. You can also drop them on this window.",
                false,
            ) {
                self.pick_audio();
            }
        }
        if !self.agent.notes.is_empty() {
            self.note_rows(ui, rect(x, edit.bottom() + 6., w, strip - 6.));
        }
        if self.agent.running {
            if button(ui, rect(x, bottom, w, 36.), ph::X, "Stop harness", false) {
                self.agent.stopping();
                self.send(json!({"op":"cancel_harness"}));
            }
        } else {
            if button(
                ui,
                rect(x, bottom, w * 0.5 - 4., 36.),
                ph::FILE_TEXT,
                "Save file",
                false,
            ) {
                self.request(s, &scope, true);
            }
            if button(
                ui,
                rect(x + w * 0.5 + 4., bottom, w * 0.5 - 4., 36.),
                ph::PAPER_PLANE_RIGHT,
                if self.agent.sending {
                    "Sending…"
                } else {
                    "Send"
                },
                false,
            ) {
                self.request(s, &scope, false);
            }
        }
    }

    /// Start a new note, or continue the given one. The click is the
    /// musician's permission to open the input device.
    fn record_note(&mut self, into: Option<usize>) {
        let i = match into {
            Some(i) if i < self.agent.notes.len() => i,
            _ => match AudioNote::new() {
                Ok(note) => {
                    self.agent.notes.push(note);
                    self.agent.notes.len() - 1
                }
                Err(e) => {
                    self.dialog = Dialog::Error(format!("Could not record. {e}"));
                    return;
                }
            },
        };
        let input = self.agent.input.clone();
        if let Err(e) = self.agent.notes[i].record(input) {
            self.dialog = Dialog::Error(e);
        }
    }

    fn pick_audio(&mut self) {
        #[cfg(not(test))]
        let files = FileDialog::new()
            .set_title("Attach audio to your message")
            .add_filter("WAV audio", &["wav"])
            .pick_files()
            .unwrap_or_default();
        #[cfg(test)]
        let files: Vec<PathBuf> = self.probes.wav_path.take().into_iter().collect();
        self.attach(files);
    }

    /// Copy audio files into the message as notes, in order. The originals
    /// are only read.
    pub(crate) fn attach(&mut self, files: Vec<PathBuf>) {
        let mut problems = vec![];
        for path in files {
            if self.agent.notes.len() >= philoop::note::MOST {
                problems.push(format!(
                    "A message can carry up to {} audio notes.",
                    philoop::note::MOST
                ));
                break;
            }
            match AudioNote::from_file(&path) {
                Ok(note) => self.agent.notes.push(note),
                Err(e) => problems.push(e),
            }
        }
        if !problems.is_empty() {
            self.dialog = Dialog::Error(problems.join("\n"));
        }
    }

    /// While files are dragged over the Agent window, it shows that they
    /// will join the message. The workspace hands it what is dropped, and
    /// a drop with no known position, since attaching changes nothing in
    /// the song.
    fn agent_drop(&mut self, ui: &Ui, r: Rect) {
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering || !ui.is_enabled() {
            return;
        }
        let here = drop_point(ui.ctx()).is_none_or(|at| r.contains(at));
        {
            // Follow the cursor while the system drags files over the window.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
            if here {
                let p = ui
                    .ctx()
                    .layer_painter(LayerId::new(Order::Foreground, Id::new("agent-drop")));
                let zone = r.shrink(8.);
                p.rect_filled(zone, 12, BG.gamma_multiply(0.92));
                p.rect_stroke(zone, 12, Stroke::new(2_f32, ACCENT), StrokeKind::Inside);
                p.label(
                    zone.center(),
                    Align2::CENTER_CENTER,
                    ph::PAPERCLIP,
                    30.,
                    ACCENT,
                );
                p.bold(
                    zone.center() + vec2(0., 34.),
                    Align2::CENTER_CENTER,
                    "Drop audio to attach it to your message",
                    14.,
                    WHITE,
                );
            }
        }
    }

    /// Advance a recording every frame, even when the pane is out of view.
    pub fn note_tick(&mut self, ctx: &Context) {
        if !self.playing_file {
            self.agent.playing = None;
        }
        for note in &mut self.agent.notes {
            if let Some(e) = note.poll() {
                self.dialog = Dialog::Error(e);
            }
        }
        // A failed or empty first take leaves nothing to attach.
        self.agent
            .notes
            .retain(|n| n.recording() || !n.note.samples.is_empty());
        if self.agent.recording() {
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
    }

    /// Hear a note alone on the output, stopping the song first.
    fn play_note(&mut self, file: PathBuf) {
        if self.playing {
            self.stop();
        }
        self.start_transport(true);
        self.agent.playing = Some((file.clone(), Instant::now()));
        self.send(json!({"op":"play_file","path":file}));
    }

    // One row per note, in recording order, like a message's attachments.
    fn note_rows(&mut self, ui: &mut Ui, area: Rect) {
        let mut action = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            ScrollArea::vertical()
                .id_salt("notes")
                .max_height(area.height())
                .show(ui, |ui| {
                    // Rows sit 6 points apart. A scrolling list leaves room for its bar.
                    ui.spacing_mut().item_spacing.y = 0.;
                    let count = self.agent.notes.len();
                    let width = area.width() - if count > 3 { 12. } else { 0. };
                    for i in 0..count {
                        if i > 0 {
                            ui.add_space(6.);
                        }
                        let (row, _) = ui.allocate_exact_size(vec2(width, 40.), Sense::hover());
                        if let Some(a) = self.note_row(ui, i, row) {
                            action = Some((a, i));
                        }
                    }
                });
        });
        let Some((action, i)) = action else { return };
        match action {
            "play" => {
                let file = self.agent.notes[i].file.clone();
                self.play_note(file);
            }
            "stop" => self.send(json!({"op":"stop"})),
            "stop_recording" => self.agent.notes[i].stop(),
            other => {
                // Never record a note's own playback.
                if self.agent.playing.take().is_some() {
                    self.send(json!({"op":"stop"}));
                }
                if other == "continue" {
                    self.record_note(Some(i));
                } else {
                    self.agent.notes.remove(i);
                }
            }
        }
    }

    // Play, add to the end or delete, as in Messages.
    fn note_row(&mut self, ui: &mut Ui, i: usize, s: Rect) -> Option<&'static str> {
        let busy = self.agent.recording();
        let note = &self.agent.notes[i];
        let p = ui.painter().clone();
        p.block(s, 8, BG);
        p.outline(s, 8, LINE);
        let cy = s.center().y;
        let recording = note.recording();
        let seconds = note.seconds();
        let mut action = None;
        let left = pos2(s.left() + 20., cy);
        let close = pos2(s.right() - 20., cy);
        #[cfg(test)]
        {
            self.pages.probes.insert(format!("note-left-{i}"), left);
            self.pages.probes.insert(format!("note-right-{i}"), close);
        }
        let wave_right = if recording {
            let pulse = (ui.input(|i| i.time) * 4.).sin() as f32 * 0.35 + 0.65;
            p.circle_filled(left, 5.5, ACCENT.gamma_multiply(pulse));
            if note.stopping() {
                p.label(close, Align2::CENTER_CENTER, ph::CIRCLE_NOTCH, 17., QUIET);
            } else if tool(ui, close, ph::STOP, "Stop recording", true) {
                action = Some("stop_recording");
            }
            p.label(
                pos2(s.right() - 42., cy),
                Align2::RIGHT_CENTER,
                &recorder::clock(seconds),
                13.,
                WHITE,
            );
            s.right() - 84.
        } else {
            let playing = self
                .agent
                .playing
                .as_ref()
                .is_some_and(|(f, _)| *f == note.file);
            if tool(
                ui,
                left,
                if playing { ph::STOP } else { ph::PLAY },
                if playing {
                    "Stop"
                } else {
                    "Play the audio note"
                },
                playing,
            ) {
                action = Some(if playing { "stop" } else { "play" });
            }
            if !busy && tool(ui, close, ph::X, "Delete the audio note", false) {
                action = Some("delete");
            }
            // Apple's continue button carries the length of the note so far.
            let pill = rect(s.right() - 102., cy - 13., 64., 26.);
            #[cfg(test)]
            self.pages
                .probes
                .insert(format!("note-continue-{i}"), pill.center());
            // Attached audio keeps its file name and cannot be continued.
            let file = note.name.as_deref();
            let still = busy || file.is_some();
            let more = target(ui, pill, ("note-continue", i))
                .on_hover_text(file.unwrap_or("Continue recording. Adds to the end of this note."));
            p.block(
                pill,
                13,
                if more.hovered() && !still {
                    LINE
                } else {
                    PANEL
                },
            );
            p.label(
                pos2(pill.left() + 15., cy),
                Align2::CENTER_CENTER,
                if file.is_some() {
                    ph::FILE_AUDIO
                } else {
                    ph::MICROPHONE
                },
                15.,
                if still { QUIET } else { ACCENT },
            );
            p.label(
                pos2(pill.left() + 27., cy),
                Align2::LEFT_CENTER,
                &recorder::clock(seconds),
                13.,
                WHITE,
            );
            if more.clicked() && !still {
                action = Some("continue");
            }
            pill.left() - 8.
        };
        let wave = Rect::from_min_max(
            pos2(s.left() + 40., s.top() + 9.),
            pos2(wave_right, s.bottom() - 9.),
        );
        if note.starting() {
            p.label(
                pos2(wave.left(), cy),
                Align2::LEFT_CENTER,
                "Starting microphone…",
                13.,
                QUIET,
            );
        } else {
            let progress = self
                .agent
                .playing
                .as_ref()
                .filter(|(f, _)| *f == note.file)
                .map(|(_, t)| t.elapsed().as_secs_f32() / note.note.seconds().max(0.001) as f32);
            bars(&p, wave, &note.bars(), recording, progress);
            if let Some(name) = &note.name {
                // The file name sits on the waveform, clipped to it.
                let p = p.with_clip_rect(wave);
                let text = p.layout_no_wrap(name.clone(), FontId::proportional(12.), WHITE);
                let at = pos2(wave.left() + 4., cy - text.size().y / 2.);
                p.rect_filled(
                    Rect::from_min_size(at, text.size()).expand(3.),
                    4,
                    BG.gamma_multiply(0.85),
                );
                p.galley(at, text, WHITE);
            }
        }
        action
    }

    /// Run a message the worker has checked and prepared. It joins the
    /// conversation at once. A run that cannot start returns it to the composer.
    pub fn send_checked(&mut self, review: &Value) {
        if self.agent.playing.take().is_some() {
            self.send(json!({"op":"stop"}));
        }
        self.agent.post(review);
        self.send(json!({"op":"run_harness","id":review["id"],"listen":true}));
    }
}
