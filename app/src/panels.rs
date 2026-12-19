use super::*;
use philoop_music::length::Tail;
#[cfg(not(test))]
use rfd::FileDialog;

/// File dialogs start in the song's folder. An untitled song's folder is
/// Philoop's own, so they start where the system chooses.
#[cfg(not(test))]
fn dialog(s: &Song, untitled: bool) -> FileDialog {
    if untitled {
        FileDialog::new()
    } else {
        FileDialog::new().set_directory(s.workspace.parent().unwrap())
    }
}

impl Studio {
    pub fn open(&mut self) {
        if self.playing {
            self.dialog = Dialog::Error("Stop playback before changing songs.".into());
            return;
        }
        // Rehearsals choose the file themselves, never through a system picker.
        #[cfg(not(test))]
        let picked = FileDialog::new()
            .add_filter("Philoop workspace or project", &["sqlite", "json"])
            .pick_file();
        #[cfg(test)]
        let picked = self.probes.open_path.take();
        if let Some(p) = picked {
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

    /// Save. Like FL Studio, the first Save of an untitled song chooses its
    /// name and folder. A saved song keeps every edit already, so Save adds
    /// a separate, verified version beside it.
    pub fn publish(&mut self, s: &Song) {
        if self.untitled.is_some() {
            return self.save_untitled(None);
        }
        #[cfg(not(test))]
        let path = dialog(s, false)
            .set_title("Save a new version beside this workspace")
            .set_file_name(format!("{} - version.json", s.title))
            .add_filter("Philoop project", &["json"])
            .save_file();
        #[cfg(test)]
        let (_, path) = (s, self.probes.save_path.take());
        if let Some(path) = path {
            self.send(json!({"op":"publish","path":path}));
        }
    }

    /// FILE › Save as…: like FL Studio, go on in a copy under a new name.
    /// The first save of an untitled song chooses its name and folder, as
    /// Save does. A saved song's copy is a new take beside it, which opens.
    pub fn save_as(&mut self, s: &Song) {
        if self.untitled.is_some() {
            return self.save_untitled(None);
        }
        if self.playing || self.agent.running {
            self.dialog = Dialog::Error(
                "Stop playback and finish the agent request before saving a copy.".into(),
            );
            return;
        }
        #[cfg(not(test))]
        let path = dialog(s, false)
            .set_title("Save the song as")
            .set_file_name(format!("{} copy.sqlite", s.title))
            .add_filter("Philoop song", &["sqlite"])
            .save_file();
        #[cfg(test)]
        let (_, path) = (s, self.probes.save_path.take());
        if let Some(path) = path {
            self.send(json!({"op":"fork","path":path}));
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
        let path = dialog(s, self.untitled.is_some())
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
        #[cfg(not(test))]
        let path = dialog(s, false)
            .set_title("Create a new take beside this song")
            .set_file_name(format!(
                "{} - Take {}.sqlite",
                s.title,
                self.takes.len() + 1
            ))
            .add_filter("Philoop song", &["sqlite"])
            .save_file();
        #[cfg(test)]
        let (_, path) = (s, self.probes.save_path.take());
        if let Some(path) = path {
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
            Dialog::Unsaved(_) | Dialog::About => "Philoop",
            Dialog::Export => "Export",
            Dialog::Sources => "Sound source and controls",
            Dialog::Open(..) => "Open trusted project",
            Dialog::Harness => "Choose a harness",
            Dialog::Install(_) => "Install a harness",
            Dialog::Recovery => "Review unconfirmed edits",
            Dialog::Settings => "Project settings",
            Dialog::Rename => "Rename pattern",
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
        // Dialogs stay in front of every window.
        let popup = Window::new(title)
            .id(Id::new(("dialog", title)))
            .order(Order::Foreground)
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
            // The save question has its own Cancel.
            if matches!(current, Dialog::Unsaved(_)) {
                return;
            }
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
                if let Some(d) = &s.pages {
                    ui.add_space(12.);
                    ui.label(RichText::new("Panning law").strong());
                    let mut law = d.view.pan_law;
                    ui.horizontal(|ui| {
                        ui.radio_value(
                            &mut law,
                            philoop_music::mixer::PanLaw::Circular,
                            "Circular (-3 dB channel center, default)",
                        );
                        ui.radio_value(
                            &mut law,
                            philoop_music::mixer::PanLaw::Triangular,
                            "Triangular",
                        );
                    });
                    if law != d.view.pan_law {
                        self.page_write(json!({"op":"pan_law","pan_law":law}));
                    }
                }
            }
            Dialog::Unsaved(next) => {
                ui.label(
                    RichText::new(format!("Save changes to {}?", philoop::untitled::NAME))
                        .size(16.),
                );
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    let mut choice = None;
                    for (key, text, save) in [
                        ("unsaved-save", "Save", Some(true)),
                        ("unsaved-discard", "Don't save", Some(false)),
                        ("unsaved-cancel", "Cancel", None),
                    ] {
                        let button = ui.button(text);
                        self.pages.probe(key, button.rect.center());
                        if button.clicked() {
                            stay = false;
                            choice = save;
                        }
                    }
                    if let Some(save) = choice {
                        self.answer(next.clone(), save);
                    }
                });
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
                let Some(d) = song.and_then(|s| s.pages.as_ref()) else {
                    return false;
                };
                let field = ui.text_edit_singleline(&mut self.name);
                self.pages.probe("rename-field", field.rect.center());
                let name = self.name.trim().to_owned();
                let current = fl::pattern_name(d, &self.fl.pattern);
                let old_color = d
                    .playlist
                    .patterns
                    .get(&self.fl.pattern)
                    .and_then(|p| p.color.clone());
                ui.add_space(6.);
                let palette = fl::fl_palette();
                let mut picked_color = self.fl.rename.color.clone();
                if self.fl.rename.focus {
                    picked_color = old_color.clone();
                    self.fl.rename.color = old_color.clone();
                    self.fl.rename.focus = false;
                }
                Grid::new("pattern-rename-palette")
                    .spacing(vec2(3., 3.))
                    .show(ui, |ui| {
                        for (i, c) in palette.iter().enumerate() {
                            let hex = fl::format_hex_color(*c);
                            let selected = picked_color.as_deref() == Some(hex.as_str());
                            let (r, resp) = ui.allocate_exact_size(vec2(16., 16.), Sense::click());
                            ui.painter().rect_filled(r, 2., *c);
                            if selected {
                                ui.painter().rect_stroke(
                                    r,
                                    2.,
                                    Stroke::new(2_f32, WHITE),
                                    StrokeKind::Inside,
                                );
                            }
                            if resp.clicked() {
                                picked_color = Some(hex);
                            }
                            if (i + 1) % 12 == 0 {
                                ui.end_row();
                            }
                        }
                    });
                self.fl.rename.color = picked_color.clone();
                ui.add_space(4.);
                let apply = ui
                    .horizontal(|ui| {
                        if ui.button("Default color").clicked() {
                            self.fl.rename.color = None;
                        }
                        ui.add_enabled(
                            !name.is_empty()
                                && (name != current || self.fl.rename.color != old_color),
                            Button::new("Rename"),
                        )
                    })
                    .inner;
                self.pages.probe("rename-apply", apply.rect.center());
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if (apply.clicked() || enter)
                    && !name.is_empty()
                    && (name != current || self.fl.rename.color != old_color)
                {
                    let color = self.fl.rename.color.clone();
                    self.fl_edit(
                        json!({"op":"pattern","pattern":self.fl.pattern,"name":name,"color":color}),
                    );
                    stay = false;
                }
            }
            Dialog::About => {
                ui.label(RichText::new("Philoop").size(18.));
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.label("FL Studio's workspace for songs you make with an agent. The guides are in the docs folder beside Philoop.");
            }
            _ => {}
        }
        stay
    }
}
