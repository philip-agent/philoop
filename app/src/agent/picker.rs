use super::*;

impl Agent {
    pub fn detected(&mut self, catalog: Catalog) {
        if self.selected.as_ref().is_some_and(|active| {
            !catalog.items.iter().any(|item| {
                item.id == active.id
                    && item.model == active.model
                    && item.entry == active.entry
                    && item.entry.is_some()
            })
        }) {
            self.selected = None;
            self.notice = Some((
                true,
                "The harness or model changed. Choose a harness again.".into(),
            ));
        }
        self.catalog = catalog;
        self.scanning = false;
    }

    pub fn install_result(&mut self, finished: bool, failed: bool, message: Option<String>) {
        if finished {
            self.installing = None;
        }
        self.scanning = false;
        self.notice = message.map(|text| (failed, text));
    }
}

impl Studio {
    pub fn scan_harnesses(&mut self) {
        if self.agent.installing.is_some() {
            return;
        }
        self.agent.scanning = true;
        self.agent.notice = None;
        self.send(json!({"op":"discover_harnesses"}));
    }

    pub fn harness_dialog(&mut self, ui: &mut Ui) -> bool {
        let count = self
            .agent
            .catalog
            .items
            .iter()
            .filter(|p| p.entry.is_some())
            .count();
        let busy = self.agent.installing.is_some() || self.agent.scanning;
        ui.horizontal(|ui| {
            if self.agent.scanning {
                ui.spinner();
                ui.label("Looking for installed programs…");
            } else if let Some(name) = &self.agent.installing {
                ui.spinner();
                ui.label(format!("Installing {name}…"));
            } else {
                ui.label(
                    RichText::new(format!("{count} installed on this computer"))
                        .size(15.)
                        .strong(),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !busy,
                        Button::new(format!("{}   Refresh", ph::ARROW_CLOCKWISE)),
                    )
                    .clicked()
                {
                    self.scan_harnesses();
                }
            });
        });
        ui.label("Philoop pairs each harness with a model that can listen to music.");
        if let Some((failed, message)) = &self.agent.notice {
            let color = if *failed { ACCENT } else { COLORS[2] };
            ScrollArea::vertical()
                .id_salt("install_status")
                .max_height(61.)
                .show(ui, |ui| {
                    ui.label(RichText::new(message).color(color));
                });
        }
        let mut stay = true;
        let max_height = (ui.ctx().screen_rect().height() - 319.).clamp(190., 360.);
        ScrollArea::vertical()
            .id_salt("providers")
            .max_height(max_height)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 5.;
                // Show detected tools first, with stable ordering within both groups.
                let mut rows = self.agent.catalog.items.clone();
                rows.sort_by_key(|p| p.entry.is_none());
                for item in rows {
                    let (row, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 64.), Sense::hover());
                    let picked = self
                        .agent
                        .selected
                        .as_ref()
                        .is_some_and(|p| p.id == item.id);
                    let installed = item.entry.is_some();
                    let pending = self.agent.installing.as_ref() == Some(&item.name);
                    let p = ui.painter();
                    let color = if pending {
                        ACCENT
                    } else if installed {
                        COLORS[2]
                    } else {
                        QUIET
                    };
                    p.block(
                        row,
                        7,
                        if picked {
                            blend(PANEL, ACCENT, 0.10)
                        } else {
                            PANEL
                        },
                    );
                    if picked {
                        p.outline(row, 7, blend(PANEL, ACCENT, 0.6));
                    }
                    let x = row.left() + 30.;
                    let y = row.center().y;
                    p.circle_filled(pos2(row.left() + 15., y - 9.), 3.5, color);
                    p.bold(
                        pos2(x, y - 10.),
                        Align2::LEFT_CENTER,
                        &item.name,
                        15.,
                        WHITE,
                    );
                    let status = if pending {
                        "Installing…"
                    } else if item.managed {
                        "Installed by Philoop"
                    } else if installed {
                        "Installed"
                    } else if item.occupied {
                        "Check installation"
                    } else {
                        "Available to install"
                    };
                    let detail = format!("{}   ·   {status}", item.model_name);
                    let info = rect(x, y + 1., row.width() - 184., 23.);
                    let details = ui.interact(
                        rect(row.left(), row.top(), row.width() - 151., row.height()),
                        ui.id().with(("info", &item.id)),
                        Sense::hover(),
                    );
                    if let Some(entry) = &item.entry {
                        details.on_hover_text(entry);
                        if tool(
                            ui,
                            pos2(row.right() - 130., y),
                            ph::FILES,
                            "Copy program path",
                            false,
                        ) {
                            ui.ctx().copy_text(entry.clone());
                            self.agent.notice =
                                Some((false, format!("Copied the {} program path.", item.name)));
                        }
                    } else {
                        details.on_hover_text(&item.package);
                    }
                    p.with_clip_rect(info).label(
                        pos2(x, y + 11.),
                        Align2::LEFT_CENTER,
                        &detail,
                        13.,
                        QUIET,
                    );
                    let action = rect(row.right() - 105., y - 16., 95., 32.);
                    if pending {
                        p.label(
                            action.center(),
                            Align2::CENTER_CENTER,
                            "Installing",
                            13.,
                            ACCENT,
                        );
                    } else if picked {
                        if button(ui, action, ph::CHECK, "Selected", false) {
                            stay = false;
                        }
                    } else if installed {
                        if button(ui, action, "", "Use", false) {
                            self.agent.selected = Some(item);
                            stay = false;
                        }
                    } else if busy {
                        p.label(
                            action.center(),
                            Align2::CENTER_CENTER,
                            "Install…",
                            13.,
                            QUIET,
                        );
                    } else if button(
                        ui,
                        action,
                        "",
                        if item.occupied {
                            "Details"
                        } else {
                            "Install…"
                        },
                        false,
                    ) {
                        self.dialog = Dialog::Install(item.id);
                        stay = false;
                    }
                }
            });
        ui.add_space(2.);
        ui.label(RichText::new("Detection checks local files only. Model access depends on your account and CLI version. Each message you send runs the harness in the song folder, where it can read and edit files. It can listen to the mix and your audio notes and send that audio to its provider.").color(QUIET).size(13.));
        if self.agent.selected.is_some() && ui.button("Clear selection").clicked() {
            self.agent.selected = None;
        }
        stay
    }

    pub fn install_dialog(&mut self, ui: &mut Ui, key: &str) -> bool {
        let catalog = &self.agent.catalog;
        let Some(item) = catalog.items.iter().find(|item| item.id == key) else {
            return false;
        };
        ui.label(
            RichText::new(format!("{}   ·   {}", item.name, item.model_name))
                .size(20.)
                .strong(),
        );
        if item.entry.is_some() {
            ui.label("This harness is already installed. Go back and select it.");
            return true;
        }
        if let Some(note) = &item.install_note {
            ui.label(RichText::new(note).color(ACCENT));
        }
        if item.occupied {
            ui.label("Philoop found an existing install folder but could not locate a runnable program. It will leave these files untouched.");
            ui.monospace(catalog.root.join(key).display().to_string());
            ui.label("Check Node.js and the program files, then refresh the list.");
            return true;
        }
        let (Some(node), Some(npm)) = (&catalog.node, &catalog.npm) else {
            ui.label("Philoop needs Node.js with npm to install this harness. Install the LTS version, then refresh the list or restart Philoop.");
            ui.hyperlink_to("Get Node.js with npm", "https://nodejs.org/en/download");
            return true;
        };
        ui.label("Philoop will download the latest release and its dependencies from the public npm registry. Package setup scripts may run with your permissions.");
        ui.separator();
        ui.strong("Package");
        ui.monospace(format!("{}@latest", item.package));
        ui.strong("Install folder");
        ui.monospace(catalog.root.join(key).display().to_string());
        ui.strong("Installer");
        ui.monospace(node);
        ui.monospace(npm);
        ui.separator();
        ui.label("This copy stays in Philoop’s folder. Installation leaves global tools in place and does not send a song request.");
        if ui
            .add_enabled(
                self.agent.installing.is_none() && !self.agent.scanning,
                Button::new(
                    RichText::new(format!("Install {}", item.name))
                        .strong()
                        .color(DARK),
                )
                .fill(ACCENT),
            )
            .clicked()
        {
            let cmd = json!({"op":"install_harness","provider":key,"ticket":catalog.ticket});
            self.agent.installing = Some(item.name.clone());
            self.agent.notice = None;
            self.send(cmd);
            self.dialog = Dialog::Harness;
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(entry: Option<&str>) -> Provider {
        Provider {
            id: "codex".into(),
            name: "Codex".into(),
            model: "gpt-6.3-astra".into(),
            model_name: "GPT-6.3 Astra".into(),
            install_note: None,
            package: "@openai/codex".into(),
            entry: entry.map(str::to_string),
            managed: false,
            occupied: false,
        }
    }

    #[test]
    fn desktop_reviews_always_include_listening_but_file_requests_do_not() {
        let mut agent = Agent::new();
        agent.selected = Some(example(Some("/app/codex")));
        agent.request = "Ease the bass".into();
        for scope in [Scope::Song, Scope::Passage([100, 15000])] {
            assert_eq!(agent.review_request(&scope).unwrap()["listen"], true);
            assert!(scope.request(&agent.request).get("listen").is_none());
        }
    }

    fn recorded(samples: Vec<i16>) -> AudioNote {
        let mut note = AudioNote::new().unwrap();
        note.note = philoop::note::Note {
            rate: 8000,
            samples,
        };
        std::fs::write(&note.file, note.note.wav().unwrap()).unwrap();
        note
    }

    #[test]
    fn audio_notes_join_review_and_save_file_in_order_but_an_empty_draft_does_not() {
        let mut agent = Agent::new();
        agent.selected = Some(example(Some("/app/codex")));
        agent.notes = vec![AudioNote::new().unwrap()];
        assert!(agent.attachments().is_empty());
        assert!(agent.compose(&Scope::Song).get("audio_notes").is_none());
        agent.notes = vec![recorded(vec![1, 2, 3]), recorded(vec![4])];
        let files = json!([agent.notes[0].file, agent.notes[1].file]);
        for cmd in [
            agent.review_request(&Scope::Passage([4, 8])).unwrap(),
            agent.compose(&Scope::Song),
        ] {
            assert_eq!(cmd["audio_notes"], files);
            assert_eq!(cmd["text"], "");
        }
    }

    #[test]
    fn each_take_keeps_its_own_audio_notes_like_its_draft_text() {
        let song = |name: &str| -> Song {
            serde_json::from_value(
                json!({"title":"Song","workspace":name,"token":"t","rate":8000,
                "frames":8000,"room":8000,"horizon":16000,"bpm":"120","undo":false,"redo":false,
                "regions":[],"tracks":[],"grid":[8000,16000,null]}),
            )
            .unwrap()
        };
        let (a, b, other) = (song("a.sqlite"), song("b.sqlite"), song("other.sqlite"));
        let mut agent = Agent::new();
        agent.switch(None, &a, false);
        agent.request = "Like this".into();
        agent.notes = vec![recorded(vec![5; 80]), recorded(vec![6; 40])];
        // A new take inherits the draft. The first take keeps its own copies.
        assert!(agent.switch(Some(&a), &b, true).is_none());
        assert_eq!(agent.request, "Like this");
        let carried: Vec<_> = agent.notes.iter().map(|n| n.file.clone()).collect();
        agent.notes.clear();
        agent.switch(Some(&b), &a, true);
        assert_eq!(agent.notes.len(), 2);
        for (kept, (old, samples)) in agent
            .notes
            .iter()
            .zip(carried.iter().zip([vec![5; 80], vec![6; 40]]))
        {
            assert_eq!(kept.note.samples, samples);
            assert_ne!(&kept.file, old);
            assert!(!old.exists());
            assert_eq!(std::fs::read(&kept.file).unwrap(), kept.note.wav().unwrap());
        }
        agent.switch(Some(&a), &b, true);
        assert!(agent.notes.is_empty());
        agent.switch(Some(&b), &other, false);
        assert!(agent.notes.is_empty() && agent.request.is_empty());
    }

    #[test]
    fn discovery_does_not_select_a_program_or_switch_an_existing_choice() {
        let mut agent = Agent::new();
        let detected = example(Some("/one/codex"));
        let catalog = || Catalog {
            items: vec![detected.clone()],
            ..Default::default()
        };
        agent.detected(catalog());
        assert!(agent.selected.is_none());
        agent.selected = Some(detected.clone());
        agent.detected(catalog());
        assert_eq!(agent.program_name(), "Codex   ·   GPT-6.3 Astra");
        agent.detected(Catalog {
            items: vec![example(Some("/two/codex"))],
            ..Default::default()
        });
        assert!(agent.selected.is_none());
        assert!(matches!(agent.notice, Some((true, _))));
    }

    #[test]
    fn refreshing_with_a_different_model_requires_a_new_selection() {
        let mut agent = Agent::new();
        let mut entry = example(Some("/one/codex"));
        agent.selected = Some(entry.clone());
        entry.model = "another-model".into();
        agent.detected(Catalog {
            items: vec![entry],
            ..Default::default()
        });
        assert!(agent.selected.is_none());
        assert!(matches!(agent.notice, Some((true, _))));
    }

    #[test]
    fn completion_preserves_the_draft_and_leaves_the_harness_stopped() {
        let mut agent = Agent::new();
        agent.request = "Keep this idea".into();
        agent.installing = Some("Codex".into());
        agent.install_result(true, false, Some("Installed".into()));
        agent.detected(Catalog {
            items: vec![example(Some("/app/codex"))],
            ..Default::default()
        });
        assert!(agent.installing.is_none());
        assert!(agent.selected.is_none());
        assert!(!agent.running);
        assert_eq!(agent.request, "Keep this idea");
    }
}
