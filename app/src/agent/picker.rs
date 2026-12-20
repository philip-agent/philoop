use super::*;

impl Agent {
    pub fn detected(&mut self, catalog: Catalog) {
        if let Some(active) = &self.selected {
            let kept = catalog
                .items
                .iter()
                .find(|item| {
                    item.id == active.id && item.entry == active.entry && item.entry.is_some()
                })
                .and_then(|item| {
                    let mut updated = item.clone();
                    let ok = if active.custom_model {
                        updated.select_custom_model(&active.model)
                    } else {
                        updated.select_model(&active.model)
                    };
                    (ok && updated.select_effort(&active.effort)).then_some(updated)
                });
            if kept.is_none() {
                self.selected = None;
                self.notice = Some((
                    true,
                    "The harness or model changed. Choose a harness again.".into(),
                ));
            } else {
                self.selected = kept;
            }
        }
        self.models.retain(|id, model| {
            catalog
                .items
                .iter()
                .any(|item| item.id == *id && item.supports(model).is_some())
        });
        self.catalog = catalog;
        self.scanning = false;
    }

    pub fn chosen_model(&self, item: &Provider) -> (String, String, bool) {
        if self.custom_open.get(&item.id).copied().unwrap_or(false) {
            let raw = self
                .custom_models
                .get(&item.id)
                .map(|s| s.trim())
                .unwrap_or_default();
            if bridge::valid_model_id(raw) {
                if let Some(opt) = item.supports(raw) {
                    return (opt.id, opt.name, false);
                }
                return (raw.to_owned(), raw.to_owned(), true);
            }
            return (String::new(), "Custom…".into(), true);
        }
        if let Some(id) = self.models.get(&item.id) {
            if let Some(opt) = item.supports(id) {
                return (opt.id, opt.name, false);
            }
        }
        (item.model.clone(), item.model_name.clone(), false)
    }

    pub fn configured(&self, item: &Provider) -> (Provider, bool) {
        let (chosen_id, _, is_custom) = self.chosen_model(item);
        let mut p = item.clone();
        let valid = if chosen_id.is_empty() {
            false
        } else if is_custom {
            p.select_custom_model(&chosen_id)
        } else {
            p.select_model(&chosen_id)
        };
        if let Some(saved) = self.efforts.get(&item.id) {
            let _ = p.select_effort(saved);
        }
        (p, valid)
    }

    pub fn set_model(&mut self, provider_id: &str, model_id: &str) {
        self.custom_open.insert(provider_id.to_owned(), false);
        self.models
            .insert(provider_id.to_owned(), model_id.to_owned());
        if let Some(active) = self
            .selected
            .as_mut()
            .filter(|active| active.id == provider_id)
        {
            if active.select_model(model_id) {
                self.efforts
                    .insert(provider_id.to_owned(), active.effort.clone());
            }
        }
    }

    pub fn set_effort(&mut self, provider_id: &str, effort: &str) {
        self.efforts
            .insert(provider_id.to_owned(), effort.to_owned());
        if let Some(active) = self
            .selected
            .as_mut()
            .filter(|active| active.id == provider_id)
        {
            active.select_effort(effort);
        }
    }

    pub fn open_custom_model(&mut self, provider_id: &str) {
        self.custom_open.insert(provider_id.to_owned(), true);
        let entry = self
            .custom_models
            .entry(provider_id.to_owned())
            .or_default();
        if entry.is_empty() {
            if let Some(active) = self
                .selected
                .as_ref()
                .filter(|active| active.id == provider_id && active.custom_model)
            {
                *entry = active.model.clone();
            }
        }
    }

    pub fn set_custom_model(&mut self, provider_id: &str, text: String) {
        self.custom_open.insert(provider_id.to_owned(), true);
        let trimmed = text.trim().to_owned();
        self.custom_models.insert(provider_id.to_owned(), text);
        if bridge::valid_model_id(&trimmed) {
            if let Some(active) = self
                .selected
                .as_mut()
                .filter(|active| active.id == provider_id)
            {
                if active.select_custom_model(&trimmed) {
                    self.efforts
                        .insert(provider_id.to_owned(), active.effort.clone());
                }
            }
        }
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
                    let custom_open = self
                        .agent
                        .custom_open
                        .get(&item.id)
                        .copied()
                        .unwrap_or(false);
                    let (configured, model_valid) = self.agent.configured(&item);
                    let chosen_id = configured.model.clone();
                    let chosen_name = configured.model_name.clone();
                    let chosen_effort = configured.effort.clone();
                    let efforts = configured.available_efforts().to_vec();
                    let height = if custom_open { 126. } else { 94. };
                    let (row, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                    let picked = self
                        .agent
                        .selected
                        .as_ref()
                        .is_some_and(|p| p.id == item.id);
                    let installed = item.entry.is_some();
                    let pending = self.agent.installing.as_ref() == Some(&item.name);
                    let p = ui.painter().clone();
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
                    let y = row.top() + 32.;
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
                    let info = rect(x, y + 1., row.width() - 184., 23.);
                    let details = ui.interact(
                        rect(row.left(), row.top(), row.width() - 151., 60.),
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
                        details.on_hover_text(item.install_url.as_deref().unwrap_or(&item.package));
                    }
                    p.with_clip_rect(info).label(
                        pos2(x, y + 11.),
                        Align2::LEFT_CENTER,
                        status,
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
                        if !model_valid {
                            p.label(action.center(), Align2::CENTER_CENTER, "Use", 13., QUIET);
                        } else if button(ui, action, "", "Use", false) {
                            self.agent.selected = Some(configured.clone());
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
                        self.dialog = Dialog::Install(item.id.clone());
                        stay = false;
                    }
                    let model_y = row.top() + 74.;
                    p.label(pos2(x, model_y), Align2::LEFT_CENTER, "Model", 13., QUIET);
                    let combo_w = if efforts.is_empty() {
                        (row.width() - 92.).min(220.)
                    } else {
                        178.
                    };
                    let combo = rect(x + 44., model_y - 12., combo_w, 24.);
                    let mut next = None;
                    let mut next_effort = None;
                    let mut open_custom = false;
                    ui.scope_builder(UiBuilder::new().max_rect(combo), |ui| {
                        ComboBox::from_id_salt(("harness-model", &item.id))
                            .width(combo.width())
                            .selected_text(if custom_open {
                                "Custom…"
                            } else {
                                &chosen_name
                            })
                            .show_ui(ui, |ui| {
                                for opt in &item.models {
                                    if ui
                                        .selectable_label(
                                            !custom_open && chosen_id == opt.id,
                                            &opt.name,
                                        )
                                        .clicked()
                                    {
                                        next = Some(opt.id.clone());
                                    }
                                }
                                if !item.models.is_empty() {
                                    ui.separator();
                                }
                                if ui.selectable_label(custom_open, "Custom…").clicked() {
                                    open_custom = true;
                                }
                            });
                    });
                    if !efforts.is_empty() {
                        let label_x = combo.right() + 12.;
                        p.label(
                            pos2(label_x, model_y),
                            Align2::LEFT_CENTER,
                            "Reasoning",
                            13.,
                            QUIET,
                        );
                        let effort_x = label_x + 70.;
                        let effort_w = (row.right() - effort_x - 10.).clamp(78., 112.);
                        let effort_rect = rect(effort_x, model_y - 12., effort_w, 24.);
                        ui.scope_builder(UiBuilder::new().max_rect(effort_rect), |ui| {
                            ComboBox::from_id_salt(("harness-effort", &item.id))
                                .width(effort_rect.width())
                                .selected_text(bridge::effort_label(&chosen_effort))
                                .show_ui(ui, |ui| {
                                    for level in &efforts {
                                        if ui
                                            .selectable_label(
                                                chosen_effort == *level,
                                                bridge::effort_label(level),
                                            )
                                            .clicked()
                                        {
                                            next_effort = Some(level.clone());
                                        }
                                    }
                                });
                        });
                    } else {
                        p.label(
                            pos2(combo.right() + 12., model_y),
                            Align2::LEFT_CENTER,
                            "Reasoning: Fixed",
                            12.,
                            QUIET,
                        );
                    }
                    if let Some(model_id) = next {
                        self.agent.set_model(&item.id, &model_id);
                    } else if let Some(level) = next_effort {
                        self.agent.set_effort(&item.id, &level);
                    } else if open_custom {
                        self.agent.open_custom_model(&item.id);
                    }
                    if custom_open {
                        let mut draft = self
                            .agent
                            .custom_models
                            .get(&item.id)
                            .cloned()
                            .unwrap_or_default();
                        let input = rect(
                            x + 44.,
                            row.bottom() - 30.,
                            (row.width() - 92.).min(260.),
                            24.,
                        );
                        let resp = ui
                            .scope_builder(UiBuilder::new().max_rect(input), |ui| {
                                ui.add(
                                    TextEdit::singleline(&mut draft)
                                        .desired_width(input.width())
                                        .hint_text(format!("Model ID (e.g. {})", item.model)),
                                )
                            })
                            .inner;
                        if resp.changed() {
                            self.agent.set_custom_model(&item.id, draft.clone());
                        }
                        if !draft.trim().is_empty() && !bridge::valid_model_id(draft.trim()) {
                            p.label(
                                pos2(input.right() + 8., input.center().y),
                                Align2::LEFT_CENTER,
                                "Invalid ID",
                                12.,
                                ACCENT,
                            );
                        }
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
        if item.package.is_empty() {
            ui.label("Install Antigravity CLI with Google Antigravity’s official installer, then sign in once in a terminal and click Refresh in Philoop.");
            let command = if cfg!(windows) {
                "irm https://antigravity.google/cli/install.ps1 | iex"
            } else {
                "curl -fsSL https://antigravity.google/cli/install.sh | bash"
            };
            ui.separator();
            ui.strong(if cfg!(windows) {
                "PowerShell"
            } else {
                "Terminal"
            });
            ui.monospace(command);
            if ui.button(format!("{}   Copy command", ph::FILES)).clicked() {
                ui.ctx().copy_text(command.to_owned());
                self.agent.notice = Some((false, "Copied the Antigravity install command.".into()));
            }
            ui.separator();
            ui.label("After installing, run agy login (or agy) to sign in, then return here and click Refresh.");
            if let Some(url) = &item.install_url {
                ui.hyperlink_to("Antigravity CLI setup guide", url);
            }
            return true;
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
            effort: String::new(),
            custom_model: false,
            models: vec![bridge::ModelOption {
                id: "gpt-6.3-astra".into(),
                name: "GPT-6.3 Astra".into(),
                efforts: vec!["".into(), "low".into(), "medium".into(), "high".into()],
                default_effort: String::new(),
            }],
            custom_efforts: vec!["".into(), "low".into(), "high".into(), "xhigh".into()],
            install_url: None,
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
    fn switching_songs_clears_the_draft_and_audio_notes() {
        let mut agent = Agent::new();
        agent.request = "Like this".into();
        agent.notes = vec![recorded(vec![5; 80]), recorded(vec![6; 40])];
        let old: Vec<_> = agent.notes.iter().map(|n| n.file.clone()).collect();
        assert!(agent.switch().is_none());
        assert!(agent.notes.is_empty() && agent.request.is_empty());
        for path in old {
            assert!(!path.exists());
        }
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
        entry.models = vec![bridge::ModelOption {
            id: "another-model".into(),
            name: "Another Model".into(),
            efforts: vec![],
            default_effort: String::new(),
        }];
        agent.detected(Catalog {
            items: vec![entry],
            ..Default::default()
        });
        assert!(agent.selected.is_none());
        assert!(matches!(agent.notice, Some((true, _))));
    }

    #[test]
    fn selecting_a_provider_model_updates_requests_and_survives_refresh() {
        let mut agent = Agent::new();
        let agy = Provider {
            id: "agy".into(),
            name: "Antigravity".into(),
            model: "gemini-helium".into(),
            model_name: "Gemini Helium".into(),
            effort: "high".into(),
            custom_model: false,
            models: vec![
                bridge::ModelOption {
                    id: "gemini-4-neon".into(),
                    name: "Gemini Neon".into(),
                    efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                    default_effort: "high".into(),
                },
                bridge::ModelOption {
                    id: "gemini-helium".into(),
                    name: "Gemini Helium".into(),
                    efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                    default_effort: "high".into(),
                },
                bridge::ModelOption {
                    id: "gemini-pro-orchestrator-neon".into(),
                    name: "Orchestrator (Neon)".into(),
                    efforts: vec![],
                    default_effort: String::new(),
                },
            ],
            custom_efforts: vec!["".into(), "low".into(), "high".into()],
            install_url: Some("https://antigravity.google/docs/getting-started?tab=cli".into()),
            package: String::new(),
            entry: Some("/app/agy".into()),
            managed: false,
            occupied: false,
        };
        agent.selected = Some(agy.clone());
        agent.request = "Warm up the bass".into();
        agent.set_model("agy", "gemini-4-neon");
        agent.set_effort("agy", "xhigh");
        assert_eq!(
            agent.program_name(),
            "Antigravity   ·   Gemini Neon (XHigh)"
        );
        let req = agent.review_request(&Scope::Song).unwrap();
        assert_eq!(req["model"], "gemini-4-neon");
        assert_eq!(req["effort"], "xhigh");
        assert!(req.get("custom_model").is_none());
        // Refreshing with the same catalog preserves both model and reasoning effort.
        agent.detected(Catalog {
            items: vec![agy.clone()],
            ..Default::default()
        });
        assert_eq!(
            agent.program_name(),
            "Antigravity   ·   Gemini Neon (XHigh)"
        );
        // Switching to a fixed-reasoning model clears effort cleanly.
        agent.set_model("agy", "gemini-pro-orchestrator-neon");
        assert_eq!(
            agent.program_name(),
            "Antigravity   ·   Orchestrator (Neon)"
        );
        assert!(agent
            .review_request(&Scope::Song)
            .unwrap()
            .get("effort")
            .is_none());
        // Dropping the chosen preset model from the catalog clears the selection.
        agent.set_model("agy", "gemini-4-neon");
        let mut narrowed = agy.clone();
        narrowed.models.retain(|m| m.id != "gemini-4-neon");
        agent.detected(Catalog {
            items: vec![narrowed.clone()],
            ..Default::default()
        });
        assert!(agent.selected.is_none());
        assert_eq!(
            agent.chosen_model(&narrowed),
            ("gemini-helium".into(), "Gemini Helium".into(), false)
        );
        // Custom model IDs and reasoning effort work on Codex too, survive refresh, and reject invalid IDs.
        let codex = example(Some("/app/codex"));
        agent.selected = Some(codex.clone());
        agent.set_effort("codex", "high");
        assert_eq!(agent.program_name(), "Codex   ·   GPT-6.3 Astra (High)");
        assert_eq!(
            agent.review_request(&Scope::Song).unwrap()["effort"],
            "high"
        );
        agent.set_custom_model("codex", "gpt-6.3-astra-fast".into());
        assert_eq!(
            agent.program_name(),
            "Codex   ·   gpt-6.3-astra-fast (High)"
        );
        let req = agent.review_request(&Scope::Song).unwrap();
        assert_eq!(req["model"], "gpt-6.3-astra-fast");
        assert_eq!(req["custom_model"], true);
        assert_eq!(req["effort"], "high");
        agent.set_custom_model("codex", "--bad flag".into());
        // An invalid custom draft leaves the last valid selection intact.
        assert_eq!(
            agent.program_name(),
            "Codex   ·   gpt-6.3-astra-fast (High)"
        );
        agent.detected(Catalog {
            items: vec![codex],
            ..Default::default()
        });
        assert_eq!(
            agent.program_name(),
            "Codex   ·   gpt-6.3-astra-fast (High)"
        );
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
