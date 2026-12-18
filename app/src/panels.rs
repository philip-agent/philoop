use super::*;
use philoop_music::length::Tail;
use rfd::FileDialog;

fn dialog(s: &Song) -> FileDialog {
    FileDialog::new().set_directory(s.workspace.parent().unwrap())
}

impl Studio {
    pub fn open(&mut self) {
        if self.playing {
            self.dialog = Dialog::Error("Stop playback before changing songs.".into());
            return;
        }
        if let Some(p) = FileDialog::new()
            .add_filter("Philoop workspace or project", &["sqlite", "json"])
            .pick_file()
        {
            if p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("sqlite"))
            {
                self.dialog=Dialog::Open(p,String::new(),"This opens a shared Philoop workspace. All writers can change its processors and files.".into());
            } else {
                self.send(json!({"op":"inspect","path":p}));
            }
        }
    }

    pub fn copy_path(&mut self, ctx: &Context, s: &Song) {
        ctx.copy_text(s.workspace.to_string_lossy().into_owned());
        self.status = "Copied workspace path".into();
    }

    pub fn import(&mut self, s: &Song) {
        #[cfg(not(test))]
        let path = dialog(s)
            .set_title("Copy a WAV into this song at the playhead")
            .add_filter("WAV", &["wav"])
            .pick_file();
        #[cfg(test)]
        let (_, path) = (s, self.probes.wav_path.take());
        if let Some(path) = path {
            let cmd = json!({"op":"import","path":path,"start":self.position});
            if s.pages.is_some() {
                self.page_write(cmd);
            } else {
                self.send(cmd);
            }
        }
    }

    pub fn publish(&mut self, s: &Song) {
        if let Some(path) = dialog(s)
            .set_title("Save a new version beside this workspace")
            .set_file_name(format!("{} - version.json", s.title))
            .add_filter("Philoop project", &["json"])
            .save_file()
        {
            self.send(json!({"op":"publish","path":path}));
        }
    }

    /// Choose what happens after the end, then the file, like a DAW's
    /// export dialog.
    pub fn export(&mut self, _: &Song) {
        if self.exporting {
            return;
        }
        if self.order.len() > 1 {
            self.dialog =
                Dialog::Error("Choose the full song or a single section to export.".into());
            return;
        }
        self.dialog = Dialog::Export;
    }

    fn export_wav(&mut self, s: &Song) {
        let scope = if self.range.is_some() {
            "Selection"
        } else {
            self.order.first().map_or("Full song", String::as_str)
        };
        #[cfg(not(test))]
        let path = dialog(s)
            .set_file_name(format!("{} - {scope}.wav", s.title))
            .set_title("Export a new WAV")
            .add_filter("WAV audio", &["wav"])
            .save_file();
        #[cfg(test)]
        let (_, path) = ((s, scope), self.probes.wav_path.take());
        if let Some(path) = path {
            self.exporting = true;
            self.status = "Exporting WAV…".into();
            self.remember_tail();
            self.send(
                json!({"op":"export","regions":self.visits(),"path":path,"tail":self.tail.name()}),
            );
        }
    }

    pub fn new_take(&mut self, s: &Song) {
        if self.playing || self.agent.running {
            self.dialog = Dialog::Error(
                "Stop playback and finish the agent request before changing takes.".into(),
            );
            return;
        }
        if let Some(path) = dialog(s)
            .set_title("Create a new take beside this song")
            .set_file_name(format!(
                "{} - Take {}.sqlite",
                s.title,
                self.takes.len() + 1
            ))
            .add_filter("Philoop song", &["sqlite"])
            .save_file()
        {
            self.send(json!({"op":"fork","path":path}));
        }
    }

    fn dismiss(&mut self, current: &Dialog) {
        if matches!(current, Dialog::Error(_)) {
            self.dialog = if let Some(next) = self.failures.waiting.pop_front() {
                self.failures.unseen = true;
                Dialog::Error(next)
            } else {
                let resume = self.failures.resume.take().unwrap_or(Dialog::None);
                self.failures.unseen = resume == Dialog::Sources && !self.bench.error.is_empty();
                resume
            };
        }
    }

    pub fn dialogs(&mut self, ctx: &Context, song: Option<&Song>) {
        if self.dialog == Dialog::None {
            return;
        }
        let current = std::mem::replace(&mut self.dialog, Dialog::None);
        // An Escape or pointer release in this input batch was made before
        // the musician could see a newly arrived failure.
        let first = std::mem::take(&mut self.failures.unseen);
        let hold = first || current == Dialog::Sources && self.bench.busy;
        if !hold && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.dismiss(&current);
            return;
        }
        let title = match current {
            Dialog::New => "New song",
            Dialog::Export => "Export",
            Dialog::Sources => "Sound source and controls",
            Dialog::Open(..) => "Open trusted project",
            Dialog::Range => "Sections and play order",
            Dialog::Harness => "Choose a harness",
            Dialog::Install(_) => "Install a harness",
            Dialog::Section => "Name this passage",
            Dialog::Recovery => "Review unconfirmed edits",
            Dialog::Project => "Project",
            Dialog::Settings => "Project settings",
            Dialog::Rename => "Rename track",
            Dialog::Error(_) => "Philoop",
            Dialog::None => return,
        };
        let picker = matches!(current, Dialog::Harness | Dialog::Install(_));
        let width = if current == Dialog::Sources {
            660.
        } else if picker {
            512.
        } else {
            425.
        };
        let popup = Window::new(title)
            .id(Id::new(("dialog", title)))
            .collapsible(false)
            .resizable(false)
            .default_height(if current == Dialog::Sources {
                (ctx.screen_rect().height() - 100.).max(260.)
            } else {
                420.
            })
            .vscroll(current == Dialog::Sources)
            .max_height((ctx.screen_rect().height() - 100.).max(260.))
            .anchor(
                if current == Dialog::Sources {
                    Align2::CENTER_TOP
                } else {
                    Align2::CENTER_CENTER
                },
                if current == Dialog::Sources {
                    vec2(0., 32.)
                } else {
                    Vec2::ZERO
                },
            )
            .default_width(width);
        let mut stay = true;
        popup.show(ctx, |ui| {
            if first && current != Dialog::Sources {
                ui.disable();
                ctx.request_repaint();
            }
            ui.set_width(width);
            stay = self.panel(ui, song, &current);
            ui.separator();
            ui.horizontal(|ui| {
                if matches!(current, Dialog::Install(_)) && ui.button("Back").clicked() {
                    self.dialog = Dialog::Harness;
                    stay = false;
                }
                if ui.add_enabled(!hold, Button::new("Close")).clicked() {
                    stay = false;
                }
            });
        });
        if stay {
            self.dialog = current;
        } else {
            self.dismiss(&current);
        }
    }

    fn panel(&mut self, ui: &mut Ui, song: Option<&Song>, current: &Dialog) -> bool {
        let mut stay = true;
        match current {
            Dialog::Sources => return song.is_some_and(|s| self.source_panel(ui, s)),
            Dialog::Recovery => {
                ui.label("Philoop could not confirm these edits were saved. Check the current workspace before applying them again. This list lasts until you close this window.");
                let report = serde_json::to_string_pretty(&self.unconfirmed).unwrap();
                ScrollArea::vertical().max_height(230.).show(ui, |ui| {
                    ui.monospace(&report);
                });
                if ui.button("Copy edit details").clicked() {
                    ui.ctx().copy_text(report);
                }
                if ui
                    .add_enabled(
                        !self.pending() && !self.opening(),
                        Button::new("Discard this list and exit"),
                    )
                    .on_disabled_hover_text("Finish pending edits first.")
                    .clicked()
                {
                    self.unconfirmed.clear();
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    return false;
                }
            }
            Dialog::Error(message) => {
                ScrollArea::vertical().max_height(280.).show(ui, |ui| {
                    ui.label(message);
                });
            }
            Dialog::Harness => return self.harness_dialog(ui),
            Dialog::Install(key) => return self.install_dialog(ui, key),
            Dialog::Section => {
                if let Some([a, b]) = self.range {
                    ui.label(format!("{a} – {b} frames. Sections can overlap."));
                    ui.text_edit_singleline(&mut self.name);
                    if ui
                        .add_enabled(!self.name.trim().is_empty(), Button::new("Save section"))
                        .clicked()
                    {
                        self.send(json!({"op":"section","name":self.name.trim(),"span":[a,b]}));
                        stay = false;
                    }
                } else {
                    return false;
                }
            }
            Dialog::Project => {
                if let Some(s) = song {
                    ui.label(RichText::new(&s.title).size(18.));
                    ui.label("Philoop saves edits automatically. Save a version to keep a separate, verified copy.");
                    ui.horizontal(|ui| {
                        let ready = !self.playing && !self.pending() && !self.agent.running;
                        if ui
                            .add_enabled(ready, Button::new("Sound source and controls…"))
                            .clicked()
                        {
                            self.inspect_sound(s);
                            stay = false;
                        }
                        for (op, text, target) in [
                            (
                                "processor_undo",
                                "Undo sound change",
                                self.bench.undo.clone(),
                            ),
                            (
                                "processor_redo",
                                "Redo sound change",
                                self.bench.redo.clone(),
                            ),
                        ] {
                            if target.is_some()
                                && ui.add_enabled(ready, Button::new(text)).clicked()
                            {
                                self.send(json!({"op":op,"target":target}));
                                stay = false
                            }
                        }
                    });
                    if !self.unconfirmed.is_empty()
                        && ui.button("Review unconfirmed edits").clicked()
                    {
                        self.dialog = Dialog::Recovery;
                        return false;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Project settings…").clicked() {
                            stay = false;
                            self.dialog = Dialog::Settings;
                        }
                        if ui.button("New song").clicked() {
                            stay = false;
                            self.dialog = Dialog::New;
                        }
                        if ui.button("Open…").clicked() {
                            stay = false;
                            self.open();
                        }
                        if ui.button("Save version…").clicked() {
                            stay = false;
                            self.publish(s);
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Import WAV…").clicked() {
                            stay = false;
                            self.import(s);
                        }
                        if ui.button("After Hours").clicked() {
                            stay = false;
                            self.send(json!({"op":"demo","playlist":true,"bpm":120}));
                        }
                        if ui.button("Night Bloom demo").clicked() {
                            stay = false;
                            self.send(json!({"op":"demo","playlist":false}));
                        }
                        if ui
                            .add_enabled(!self.playing, Button::new("Play WAV…"))
                            .clicked()
                        {
                            if let Some(path) = dialog(s)
                                .set_title("Play WAV on default output")
                                .add_filter("WAV audio", &["wav"])
                                .pick_file()
                            {
                                stay = false;
                                self.playing = true;
                                self.playing_file = true;
                                self.send(json!({"op":"play_file","path":path}));
                            }
                        }
                    });
                    ui.separator();
                    ui.label(s.workspace.to_string_lossy().into_owned());
                    if ui.button("Copy song path").clicked() {
                        self.copy_path(ui.ctx(), s);
                    }
                }
            }
            Dialog::Settings => {
                let Some(s) = song else { return false };
                let playlist = s.pages.is_some();
                // Show the saved or previewed meter. Each choice is one edit.
                let mut meter: [u64; 2] = s.meter.into();
                ui.label(RichText::new("Time signature").strong());
                ui.add_enabled_ui(playlist, |ui| {
                    ui.horizontal(|ui| {
                        for (field, id, choices) in [
                            (0, "meter-beats", (1..=16).collect()),
                            (1, "meter-unit", vec![1, 2, 4, 8, 16]),
                        ] {
                            if field == 1 {
                                ui.label("/");
                            }
                            let _combo = ComboBox::from_id_salt(id)
                                .width(48.)
                                .selected_text(meter[field].to_string())
                                .show_ui(ui, |ui| {
                                    for n in choices {
                                        let _choice = ui.selectable_value(
                                            &mut meter[field],
                                            n,
                                            n.to_string(),
                                        );
                                        #[cfg(test)]
                                        self.pages
                                            .probes
                                            .insert(format!("{id}-{n}"), _choice.rect.center());
                                    }
                                });
                            #[cfg(test)]
                            self.pages
                                .probes
                                .insert(id.into(), _combo.response.rect.center());
                        }
                    });
                });
                if !playlist {
                    ui.label(
                        RichText::new("Time signatures apply to Playlist songs.").color(QUIET),
                    );
                }
                if let Some(m) = philoop_music::Meter::try_from(meter)
                    .ok()
                    .filter(|m| *m != s.meter)
                {
                    self.page_write(json!({"op":"arrange","edits":[{"path":["meter"],"value":m}]}));
                }
            }
            Dialog::New => {
                ui.label("Start with a sampler kit, four instruments and a blank beat. The song grows as you add to it. The song and its edit history inherit the permissions of the folder you choose.");
                ui.add(Slider::new(&mut self.bpm, 60..=200).text("BPM"));
                if ui.button("Create song…").clicked() {
                    if let Some(path) = FileDialog::new()
                        .add_filter("Philoop workspace", &["sqlite"])
                        .set_file_name("Untitled.sqlite")
                        .save_file()
                    {
                        self.send(json!({"op":"new","playlist":true,"path":path,"bpm":self.bpm}));
                        stay = false;
                    }
                }
            }
            Dialog::Export => {
                if let Some(s) = song {
                    // Like FL Studio, a selection or section has the same
                    // choice as the whole song.
                    ui.label(match (&self.range, self.order.first()) {
                        (None, None) => "Full song. After the End:".into(),
                        (None, Some(section)) => format!("{section}. After it ends:"),
                        (Some(_), _) => "Selection. After it ends:".into(),
                    });
                    for (tail, text, tip) in [
                        (
                            Tail::Keep,
                            "Keep the tail until it fades out",
                            "Like Leave remainder in FL Studio or Include Audio Tail in Logic. Releases and echoes finish and nothing new starts.",
                        ),
                        (
                            Tail::Cut,
                            "Cut at the end",
                            "The file stops exactly at the end",
                        ),
                        (
                            Tail::Wrap,
                            "Wrap the tail onto the start",
                            "For loops, like Wrap remainder in FL Studio. The file is one pass as Repeat plays it, so echoes from the end play over the beginning. It is exactly as long as what you export.",
                        ),
                    ] {
                        let choice = ui.radio_value(&mut self.tail, tail, text).on_hover_text(tip);
                        self.pages.probe(&format!("tail-{}", tail.name()), choice.rect.center());
                    }
                    let go = ui.button("Export WAV…");
                    self.pages.probe("export-wav", go.rect.center());
                    if go.clicked() {
                        self.export_wav(s);
                        stay = false;
                    }
                }
            }
            Dialog::Open(path, digest, details) => {
                ui.label(path.display().to_string());
                ScrollArea::vertical().max_height(172.).show(ui, |ui| {
                    ui.label(details);
                });
                ui.separator();
                ui.label("Open only if you trust the files and all writers. Review external processor identities before allowing playback or export.");
                if !digest.is_empty() {
                    ui.label("Philoop keeps the original and creates a new workspace beside it. Anyone who can read the new database can access copies of the project's audio and processor files.");
                }
                if ui.button("Trust and open").clicked() {
                    self.send(json!({"op":"open","path":path,"digest":digest}));
                    stay = false;
                }
            }
            Dialog::Rename => {
                ui.text_edit_singleline(&mut self.name);
                if let Some(s) = song {
                    if ui
                        .add_enabled(!self.name.trim().is_empty(), Button::new("Apply"))
                        .clicked()
                    {
                        self.control(&s.tracks[self.track], "name", json!(self.name.trim()));
                        stay = false;
                    }
                }
            }
            Dialog::Range => {
                if let Some(s) = song {
                    ui.label("Drag on the time ruler and choose Name section to save a passage. Click names below to build a play order, including repeats.");
                    if self.range.is_some() && ui.button("Name selected passage…").clicked() {
                        self.name.clear();
                        self.dialog = Dialog::Section;
                        stay = false;
                    }
                    ScrollArea::vertical().max_height(176.).show(ui, |ui| {
                        for region in &s.regions {
                            ui.horizontal(|ui| {
                                if ui
                                    .button(format!(
                                        "+   {}    {} – {} frames",
                                        region.name, region.start, region.end
                                    ))
                                    .clicked()
                                {
                                    self.selection.push(region.name.clone());
                                }
                                if ui
                                    .button("Remove")
                                    .on_hover_text("Delete this section label")
                                    .clicked()
                                {
                                    self.send(
                                        json!({"op":"section","name":region.name,"remove":true}),
                                    );
                                }
                            });
                        }
                    });
                    let summary = if self.selection.is_empty() {
                        "Full song".into()
                    } else {
                        self.selection.join("   →   ")
                    };
                    ui.label(summary);
                    ui.horizontal(|ui| {
                        if ui.button("Full song").clicked() {
                            self.selection.clear();
                        }
                        if ui.button("Remove last").clicked() {
                            self.selection.pop();
                        }
                        if ui
                            .add_enabled(!self.playing, Button::new("Apply"))
                            .clicked()
                        {
                            self.canvas.clear();
                            self.range = None;
                            self.order = self.selection.clone();
                            self.position = self.cue(s);
                            stay = false;
                        }
                    });
                }
            }
            _ => {}
        }
        stay
    }
}
