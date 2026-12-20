use super::*;

fn validate_provider(active: &Provider, catalog: &Catalog) -> Option<Provider> {
    catalog
        .items
        .iter()
        .find(|item| item.id == active.id && item.entry == active.entry && item.entry.is_some())
        .and_then(|item| {
            let mut updated = item.clone();
            let ok = if active.custom_model {
                updated.select_custom_model(&active.model)
            } else {
                updated.select_model(&active.model)
            };
            (ok && updated.select_effort(&active.effort)).then_some(updated)
        })
}

impl Agent {
    pub fn detected(&mut self, catalog: Catalog) {
        let mut invalidated = false;
        if let Some(active) = &self.selected {
            let kept = validate_provider(active, &catalog);
            if kept.is_none() {
                invalidated = true;
            }
            self.selected = kept;
        }
        for session in &mut self.sessions {
            if let Some(active) = &session.provider {
                let kept = validate_provider(active, &catalog);
                if kept.is_none() {
                    invalidated = true;
                }
                session.provider = kept;
            }
        }
        if invalidated {
            self.notice = Some((
                true,
                "The harness or model changed. Choose a harness again.".into(),
            ));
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

    /// Initialize transient New session modal state without changing the
    /// active harness selection or any existing session.
    pub fn prepare_new_session(&mut self) {
        self.draft_session = NewSession {
            provider: self.selected.as_ref().map(|p| p.id.clone()),
            offline: false,
            name: String::new(),
            search: String::new(),
            installing: false,
        };
    }

    pub fn catalog_empty(&self) -> bool {
        self.catalog.items.is_empty()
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

    pub fn set_draft_model(&mut self, provider_id: &str, model_id: &str) {
        self.custom_open.insert(provider_id.to_owned(), false);
        self.models
            .insert(provider_id.to_owned(), model_id.to_owned());
        if let Some(item) = self.catalog.items.iter().find(|p| p.id == provider_id) {
            let mut p = item.clone();
            if p.select_model(model_id) {
                self.efforts.insert(provider_id.to_owned(), p.effort);
            }
        }
    }

    pub fn set_draft_effort(&mut self, provider_id: &str, effort: &str) {
        self.efforts
            .insert(provider_id.to_owned(), effort.to_owned());
    }

    pub fn open_draft_custom_model(&mut self, provider_id: &str) {
        self.custom_open.insert(provider_id.to_owned(), true);
        let fallback = self
            .selected
            .as_ref()
            .filter(|active| active.id == provider_id && active.custom_model)
            .map(|active| active.model.clone());
        let entry = self
            .custom_models
            .entry(provider_id.to_owned())
            .or_default();
        if entry.is_empty() {
            if let Some(model) = fallback {
                *entry = model;
            }
        }
    }

    pub fn set_draft_custom_model(&mut self, provider_id: &str, text: String) {
        self.custom_open.insert(provider_id.to_owned(), true);
        let trimmed = text.trim().to_owned();
        self.custom_models.insert(provider_id.to_owned(), text);
        if bridge::valid_model_id(&trimmed) {
            if let Some(item) = self.catalog.items.iter().find(|p| p.id == provider_id) {
                let mut p = item.clone();
                if p.select_custom_model(&trimmed) {
                    self.efforts.insert(provider_id.to_owned(), p.effort);
                }
            }
        }
    }

    pub fn set_model(&mut self, provider_id: &str, model_id: &str) {
        self.custom_open.insert(provider_id.to_owned(), false);
        self.models
            .insert(provider_id.to_owned(), model_id.to_owned());
        let mut next_effort = None;
        if let Some(active) = self
            .selected
            .as_mut()
            .filter(|active| active.id == provider_id)
        {
            if active.select_model(model_id) {
                next_effort = Some(active.effort.clone());
            }
        }
        if let Some(active) = self
            .shown_mut()
            .and_then(|s| s.provider.as_mut())
            .filter(|active| active.id == provider_id)
        {
            if active.select_model(model_id) {
                next_effort = Some(active.effort.clone());
            }
        }
        if let Some(effort) = next_effort {
            self.efforts.insert(provider_id.to_owned(), effort);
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
        if let Some(active) = self
            .shown_mut()
            .and_then(|s| s.provider.as_mut())
            .filter(|active| active.id == provider_id)
        {
            active.select_effort(effort);
        }
    }

    pub fn open_custom_model(&mut self, provider_id: &str) {
        self.custom_open.insert(provider_id.to_owned(), true);
        let fallback = self
            .active_provider()
            .filter(|active| active.id == provider_id && active.custom_model)
            .map(|active| active.model.clone());
        let entry = self
            .custom_models
            .entry(provider_id.to_owned())
            .or_default();
        if entry.is_empty() {
            if let Some(model) = fallback {
                *entry = model;
            }
        }
    }

    pub fn set_custom_model(&mut self, provider_id: &str, text: String) {
        self.custom_open.insert(provider_id.to_owned(), true);
        let trimmed = text.trim().to_owned();
        self.custom_models.insert(provider_id.to_owned(), text);
        if bridge::valid_model_id(&trimmed) {
            let mut next_effort = None;
            if let Some(active) = self
                .selected
                .as_mut()
                .filter(|active| active.id == provider_id)
            {
                if active.select_custom_model(&trimmed) {
                    next_effort = Some(active.effort.clone());
                }
            }
            if let Some(active) = self
                .shown_mut()
                .and_then(|s| s.provider.as_mut())
                .filter(|active| active.id == provider_id)
            {
                if active.select_custom_model(&trimmed) {
                    next_effort = Some(active.effort.clone());
                }
            }
            if let Some(effort) = next_effort {
                self.efforts.insert(provider_id.to_owned(), effort);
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
                        .active_provider()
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
                    let x = row.left() + 36.;
                    let y = row.top() + 32.;
                    brand::paint(
                        &p,
                        pos2(row.left() + 18., y - 9.),
                        16.,
                        Some(&item.id),
                        !installed,
                    );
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
                    let info = rect(x, y + 1., row.width() - 190., 23.);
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
                    p.circle_filled(pos2(x + 3.5, y + 11.), 3.0, color);
                    p.with_clip_rect(info).label(
                        pos2(x + 12., y + 11.),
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
                            if let Some(shown) = self.agent.shown_mut() {
                                shown.provider = Some(configured.clone());
                            }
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
                        self.agent.draft_session.installing = false;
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
        if self.agent.active_provider().is_some() && ui.button("Clear selection").clicked() {
            self.agent.selected = None;
            if let Some(shown) = self.agent.shown_mut() {
                shown.provider = None;
            }
        }
        stay
    }

    /// Modal for creating a new agent session: pick harness (or offline
    /// file-only mode), model, reasoning effort and an optional name.
    pub fn new_session_dialog(&mut self, ui: &mut Ui) -> bool {
        // Consume Ctrl+Enter before any singleline TextEdit consumes Enter.
        let submit_key = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let busy = self.agent.installing.is_some() || self.agent.scanning;
        let mut rows = self.agent.catalog.items.clone();
        rows.sort_by_key(|p| p.entry.is_none());

        let selected_item = if self.agent.draft_session.offline {
            None
        } else {
            self.agent
                .draft_session
                .provider
                .as_deref()
                .and_then(|id| rows.iter().find(|p| p.id == id))
                .or_else(|| rows.first())
                .cloned()
        };

        let full_w = ui.available_width();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Harness").size(13.).color(QUIET));
            if self.agent.scanning {
                ui.spinner();
                ui.label(RichText::new("Scanning…").size(12.).color(QUIET));
            } else if let Some(name) = &self.agent.installing {
                ui.spinner();
                ui.label(
                    RichText::new(format!("Installing {name}…"))
                        .size(12.)
                        .color(ACCENT),
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let refresh = ui.add_enabled(
                    !busy,
                    Button::new(
                        RichText::new(format!("{}  Refresh", ph::ARROW_CLOCKWISE))
                            .size(12.)
                            .color(if busy { LINE } else { QUIET }),
                    )
                    .frame(false),
                );
                self.pages
                    .probe("new-session-refresh", refresh.rect.center());
                if refresh
                    .on_hover_text("Scan for installed harnesses")
                    .clicked()
                {
                    self.scan_harnesses();
                }
                if let Some(entry) = selected_item.as_ref().and_then(|i| i.entry.as_ref()) {
                    let item_name = selected_item.as_ref().unwrap().name.clone();
                    let copy = ui
                        .add(
                            Button::new(RichText::new(ph::FILES).size(13.).color(QUIET))
                                .frame(false),
                        )
                        .on_hover_text(format!("Copy program path\n{entry}"));
                    if copy.clicked() {
                        ui.ctx().copy_text(entry.clone());
                        self.agent.notice =
                            Some((false, format!("Copied the {item_name} program path.")));
                    }
                }
            });
        });

        let selected_config = selected_item.as_ref().map(|item| {
            let custom_open = self
                .agent
                .custom_open
                .get(&item.id)
                .copied()
                .unwrap_or(false);
            let (configured, model_valid) = self.agent.configured(item);
            (custom_open, configured, model_valid)
        });
        let primary_label = match &selected_item {
            Some(item) => item.name.clone(),
            None => "Save file only (offline)".into(),
        };
        let popup_id = Id::new("new-session-harness-popup");
        let popup_open = ui.memory(|m| m.is_popup_open(popup_id));
        let secondary_label = match (&selected_item, &selected_config) {
            (Some(item), _) if self.agent.installing.as_ref() == Some(&item.name) => {
                Some("·  Installing…".into())
            }
            (Some(item), _) if item.entry.is_none() && item.occupied => {
                Some("·  Check installation".into())
            }
            (Some(item), _) if item.entry.is_none() => Some("·  Not installed".into()),
            (Some(_), Some((custom_open, configured, model_valid))) if popup_open => {
                let model_text = if *custom_open && !model_valid {
                    "Custom…"
                } else {
                    configured.model_name.as_str()
                };
                if configured.available_efforts().is_empty() {
                    Some(format!("·  {model_text}"))
                } else {
                    Some(format!(
                        "·  {model_text}  ·  {}",
                        bridge::effort_label(&configured.effort)
                    ))
                }
            }
            _ => None,
        };

        let (btn_rect, btn_resp) = ui.allocate_exact_size(vec2(full_w, 32.), Sense::click());
        let btn_resp = btn_resp.on_hover_cursor(CursorIcon::PointingHand);
        self.pages.probe("new-session-harness", btn_rect.center());
        {
            let p = ui.painter();
            let fill = if popup_open || btn_resp.hovered() {
                rgb(0x404249)
            } else {
                rgb(0x37393f)
            };
            p.block(btn_rect, 5, fill);
            if popup_open {
                p.outline(btn_rect, 5, ACCENT);
            } else if btn_resp.hovered() {
                p.outline(btn_rect, 5, rgb(0x52545c));
            }
            brand::paint(
                p,
                pos2(btn_rect.left() + 18., btn_rect.center().y),
                16.,
                selected_item.as_ref().map(|i| i.id.as_str()),
                selected_item.as_ref().is_some_and(|i| i.entry.is_none()),
            );
            let name_galley = p.layout_no_wrap(primary_label, strong(14.), WHITE);
            let name_x = btn_rect.left() + 34.;
            p.galley(
                pos2(name_x, btn_rect.center().y - name_galley.size().y * 0.5),
                name_galley.clone(),
                WHITE,
            );
            if let Some(sub) = &secondary_label {
                let sub_x = name_x + name_galley.size().x + 7.;
                let max_w = (btn_rect.right() - 28. - sub_x).max(0.);
                let mut job = text::LayoutJob::simple_singleline(
                    sub.clone(),
                    FontId::proportional(13.),
                    QUIET,
                );
                job.wrap = text::TextWrapping::truncate_at_width(max_w);
                let sub_galley = p.layout_job(job);
                p.galley(
                    pos2(sub_x, btn_rect.center().y - sub_galley.size().y * 0.5),
                    sub_galley,
                    QUIET,
                );
            }
            p.label(
                pos2(btn_rect.right() - 14., btn_rect.center().y),
                Align2::CENTER_CENTER,
                if popup_open {
                    ph::CARET_UP
                } else {
                    ph::CARET_DOWN
                },
                12.,
                QUIET,
            );
        }
        if btn_resp.clicked() {
            ui.memory_mut(|m| m.toggle_popup(popup_id));
        }

        // Unified Orca-style Agent / Model / Effort popover.
        let mut picked_harness: Option<Option<String>> = None;
        let mut picked_model: Option<(String, String)> = None;
        let mut picked_effort: Option<(String, String)> = None;
        let mut open_custom_for: Option<String> = None;
        let mut custom_edit: Option<(String, String)> = None;
        let mut clear_search = false;
        let installing_name = self.agent.installing.clone();
        let custom_open_map = self.agent.custom_open.clone();
        let custom_models_map = self.agent.custom_models.clone();

        popup_below_widget(
            ui,
            popup_id,
            &btn_resp,
            PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                let pop_w = (full_w - 16.).max(400.);
                ui.set_width(pop_w);
                ui.set_max_width(pop_w);
                ui.spacing_mut().item_spacing = vec2(6., 6.);

                // Search bar across all harnesses & models.
                let (search_rect, _) = ui.allocate_exact_size(vec2(pop_w, 30.), Sense::hover());
                {
                    let p = ui.painter();
                    p.block(search_rect, 5, BG);
                    p.outline(search_rect, 5, LINE);
                    p.label(
                        pos2(search_rect.left() + 13., search_rect.center().y),
                        Align2::CENTER_CENTER,
                        ph::MAGNIFYING_GLASS,
                        14.,
                        QUIET,
                    );
                }
                let text_rect = Rect::from_min_max(
                    pos2(search_rect.left() + 26., search_rect.top()),
                    pos2(search_rect.right() - 24., search_rect.bottom()),
                );
                let search_edit = ui.put(
                    text_rect,
                    TextEdit::singleline(&mut self.agent.draft_session.search)
                        .id_salt("new-session-search")
                        .frame(false)
                        .vertical_align(Align::Center)
                        .hint_text(RichText::new("Search all agents & models…").color(QUIET)),
                );
                self.pages
                    .probe("new-session-search", search_edit.rect.center());
                if !self.agent.draft_session.search.is_empty() {
                    let cx = pos2(search_rect.right() - 13., search_rect.center().y);
                    let hit = target(
                        ui,
                        Rect::from_center_size(cx, vec2(20., 20.)),
                        "new-session-search-clear",
                    );
                    ui.painter().label(
                        cx,
                        Align2::CENTER_CENTER,
                        ph::X_CIRCLE,
                        14.,
                        if hit.hovered() { WHITE } else { QUIET },
                    );
                    if hit.clicked() {
                        clear_search = true;
                    }
                }

                let body_h = 224.;
                let query = self.agent.draft_session.search.trim().to_lowercase();
                if !query.is_empty() {
                    Frame::new()
                        .fill(BG)
                        .stroke(Stroke::new(1_f32, LINE))
                        .corner_radius(6)
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            let inner_w = pop_w - 14.;
                            ui.set_width(inner_w);
                            ui.set_min_height(body_h);
                            let mut matches: Vec<(&Provider, &bridge::ModelOption)> = vec![];
                            for item in &rows {
                                let harness_hit = item.name.to_lowercase().contains(&query)
                                    || item.id.to_lowercase().contains(&query);
                                for opt in &item.models {
                                    if harness_hit
                                        || opt.name.to_lowercase().contains(&query)
                                        || opt.id.to_lowercase().contains(&query)
                                    {
                                        matches.push((item, opt));
                                    }
                                }
                            }
                            let offline_hit = "save file only offline".contains(&query);
                            ScrollArea::vertical()
                                .id_salt("new-session-search-results")
                                .auto_shrink([false, false])
                                .max_height(body_h)
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.;
                                        if matches.is_empty() && !offline_hit {
                                            ui.add_space(6.);
                                            ui.label(
                                                RichText::new("No matching models")
                                                    .size(13.)
                                                    .color(QUIET),
                                            );
                                            return;
                                        }
                                        for (item, opt) in matches {
                                            let is_cur = selected_item
                                                .as_ref()
                                                .is_some_and(|s| s.id == item.id)
                                                && selected_config.as_ref().is_some_and(
                                                    |(custom, cfg, _)| {
                                                        !*custom && cfg.model == opt.id
                                                    },
                                                );
                                            let (r, resp) = ui.allocate_exact_size(
                                                vec2(inner_w, 28.),
                                                Sense::click(),
                                            );
                                            let resp =
                                                resp.on_hover_cursor(CursorIcon::PointingHand);
                                            self.pages.probe(
                                                &format!(
                                                    "new-session-search-{}-{}",
                                                    item.id, opt.id
                                                ),
                                                r.center(),
                                            );
                                            let p = ui.painter();
                                            if is_cur {
                                                p.block(r, 5, blend(PANEL, ACCENT, 0.24));
                                            } else if resp.hovered() {
                                                p.block(r, 5, rgb(0x2b2d33));
                                            }
                                            brand::paint(
                                                p,
                                                pos2(r.left() + 15., r.center().y),
                                                15.,
                                                Some(&item.id),
                                                item.entry.is_none(),
                                            );
                                            p.label(
                                                pos2(r.left() + 30., r.center().y),
                                                Align2::LEFT_CENTER,
                                                &opt.name,
                                                13.,
                                                if item.entry.is_none() { QUIET } else { WHITE },
                                            );
                                            let tag_x = if is_cur {
                                                r.right() - 26.
                                            } else {
                                                r.right() - 8.
                                            };
                                            p.label(
                                                pos2(tag_x, r.center().y),
                                                Align2::RIGHT_CENTER,
                                                &item.name,
                                                12.,
                                                QUIET,
                                            );
                                            if is_cur {
                                                p.label(
                                                    pos2(r.right() - 12., r.center().y),
                                                    Align2::CENTER_CENTER,
                                                    ph::CHECK,
                                                    13.,
                                                    ACCENT,
                                                );
                                            }
                                            if resp.clicked() {
                                                picked_harness = Some(Some(item.id.clone()));
                                                picked_model =
                                                    Some((item.id.clone(), opt.id.clone()));
                                                clear_search = true;
                                            }
                                        }
                                        if offline_hit {
                                            let is_cur = selected_item.is_none();
                                            let (r, resp) = ui.allocate_exact_size(
                                                vec2(inner_w, 28.),
                                                Sense::click(),
                                            );
                                            let resp =
                                                resp.on_hover_cursor(CursorIcon::PointingHand);
                                            self.pages
                                                .probe("new-session-search-offline", r.center());
                                            let p = ui.painter();
                                            if is_cur {
                                                p.block(r, 5, blend(PANEL, ACCENT, 0.24));
                                            } else if resp.hovered() {
                                                p.block(r, 5, rgb(0x2b2d33));
                                            }
                                            brand::paint(
                                                p,
                                                pos2(r.left() + 15., r.center().y),
                                                15.,
                                                None,
                                                false,
                                            );
                                            p.label(
                                                pos2(r.left() + 30., r.center().y),
                                                Align2::LEFT_CENTER,
                                                "Save file only (offline)",
                                                13.,
                                                WHITE,
                                            );
                                            if resp.clicked() {
                                                picked_harness = Some(None);
                                                clear_search = true;
                                            }
                                        }
                                    });
                                });
                        });
                    return;
                }

                // 3-column Orca layout: Harness icon rail | Models | Effort.
                let rail_w = 38.;
                let gap = 8.;
                let effort_w = 136.;
                let models_w = (pop_w - rail_w - effort_w - gap * 2.).max(180.);

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;

                    // Column 1: Vertical harness icon rail.
                    ui.vertical(|ui| {
                        ui.set_width(rail_w);
                        ui.spacing_mut().item_spacing.y = 4.;
                        for item in &rows {
                            let selected = selected_item.as_ref().is_some_and(|s| s.id == item.id);
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(rail_w, 34.), Sense::click());
                            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                            self.pages.probe(
                                &format!("new-session-harness-{}", item.id),
                                r.center(),
                            );
                            let p = ui.painter();
                            if selected {
                                p.block(r, 6, blend(PANEL, ACCENT, 0.24));
                                p.outline(r, 6, blend(PANEL, ACCENT, 0.55));
                            } else if resp.hovered() {
                                p.block(r, 6, LINE);
                            }
                            brand::paint(p, r.center(), 18., Some(&item.id), item.entry.is_none());
                            let tip = if item.entry.is_some() {
                                item.name.clone()
                            } else if installing_name.as_ref() == Some(&item.name) {
                                format!("{} (Installing…)", item.name)
                            } else {
                                format!("{} (Not installed)", item.name)
                            };
                            if resp.on_hover_text(tip).clicked() {
                                picked_harness = Some(Some(item.id.clone()));
                            }
                        }
                        if !rows.is_empty() {
                            let (sep, _) =
                                ui.allocate_exact_size(vec2(rail_w, 6.), Sense::hover());
                            ui.painter().rule(
                                pos2(sep.left() + 6., sep.center().y),
                                pos2(sep.right() - 6., sep.center().y),
                                LINE,
                            );
                        }
                        let off_sel = selected_item.is_none();
                        let (r, resp) = ui.allocate_exact_size(vec2(rail_w, 34.), Sense::click());
                        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                        self.pages.probe("new-session-harness-offline", r.center());
                        let p = ui.painter();
                        if off_sel {
                            p.block(r, 6, blend(PANEL, ACCENT, 0.24));
                            p.outline(r, 6, blend(PANEL, ACCENT, 0.55));
                        } else if resp.hovered() {
                            p.block(r, 6, LINE);
                        }
                        brand::paint(p, r.center(), 16., None, false);
                        if resp
                            .on_hover_text("Save file only (offline)")
                            .clicked()
                        {
                            picked_harness = Some(None);
                        }
                    });

                    // Column 2: Models list card.
                    Frame::new()
                        .fill(BG)
                        .stroke(Stroke::new(1_f32, LINE))
                        .corner_radius(6)
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                let inner_w = models_w - 14.;
                                ui.set_width(inner_w);
                                ui.set_max_width(inner_w);
                                ui.set_min_height(body_h);
                                if let (Some(item), Some((custom_open, configured, _))) =
                                    (&selected_item, &selected_config)
                                {
                                    let chosen_id = configured.model.as_str();
                                    ScrollArea::vertical()
                                        .id_salt(("new-session-models", &item.id))
                                        .auto_shrink([false, false])
                                        .max_height(body_h)
                                        .show(ui, |ui| {
                                            ui.spacing_mut().item_spacing.y = 2.;
                                            let row_w = (inner_w - 10.).max(100.);
                                            for opt in &item.models {
                                                let on = !*custom_open && chosen_id == opt.id;
                                                let (r, resp) = ui.allocate_exact_size(
                                                    vec2(row_w, 28.),
                                                    Sense::click(),
                                                );
                                                let resp =
                                                    resp.on_hover_cursor(CursorIcon::PointingHand);
                                                self.pages.probe(
                                                    &format!("new-session-model-{}", opt.id),
                                                    r.center(),
                                                );
                                                let p = ui.painter();
                                                if on {
                                                    p.block(r, 5, blend(PANEL, ACCENT, 0.24));
                                                } else if resp.hovered() {
                                                    p.block(r, 5, rgb(0x2b2d33));
                                                }
                                                let max_w = (r.width()
                                                    - if on { 30. } else { 14. })
                                                .max(0.);
                                                let mut job = text::LayoutJob::simple_singleline(
                                                    opt.name.clone(),
                                                    FontId::proportional(13.),
                                                    WHITE,
                                                );
                                                job.wrap =
                                                    text::TextWrapping::truncate_at_width(max_w);
                                                let g = p.layout_job(job);
                                                p.galley(
                                                    pos2(
                                                        r.left() + 8.,
                                                        r.center().y - g.size().y * 0.5,
                                                    ),
                                                    g,
                                                    WHITE,
                                                );
                                                if on {
                                                    p.label(
                                                        pos2(r.right() - 12., r.center().y),
                                                        Align2::CENTER_CENTER,
                                                        ph::CHECK,
                                                        13.,
                                                        ACCENT,
                                                    );
                                                }
                                                if resp.clicked() {
                                                    picked_model =
                                                        Some((item.id.clone(), opt.id.clone()));
                                                }
                                            }
                                            if !item.models.is_empty() {
                                                ui.separator();
                                            }
                                            let is_custom = custom_open_map
                                                .get(&item.id)
                                                .copied()
                                                .unwrap_or(false);
                                            let (r, resp) = ui.allocate_exact_size(
                                                vec2(row_w, 28.),
                                                Sense::click(),
                                            );
                                            let resp =
                                                resp.on_hover_cursor(CursorIcon::PointingHand);
                                            self.pages
                                                .probe("new-session-model-custom", r.center());
                                            let p = ui.painter();
                                            if is_custom {
                                                p.block(r, 5, blend(PANEL, ACCENT, 0.24));
                                            } else if resp.hovered() {
                                                p.block(r, 5, rgb(0x2b2d33));
                                            }
                                            p.label(
                                                pos2(r.left() + 8., r.center().y),
                                                Align2::LEFT_CENTER,
                                                "Custom…",
                                                13.,
                                                if is_custom { WHITE } else { QUIET },
                                            );
                                            if is_custom {
                                                p.label(
                                                    pos2(r.right() - 12., r.center().y),
                                                    Align2::CENTER_CENTER,
                                                    ph::CHECK,
                                                    13.,
                                                    ACCENT,
                                                );
                                            }
                                            if resp.clicked() {
                                                open_custom_for = Some(item.id.clone());
                                            }
                                            if is_custom {
                                                ui.add_space(2.);
                                                let mut draft = custom_models_map
                                                    .get(&item.id)
                                                    .cloned()
                                                    .unwrap_or_default();
                                                let edit = ui.add(
                                                    TextEdit::singleline(&mut draft)
                                                        .id_salt((
                                                            "new-session-custom-model",
                                                            &item.id,
                                                        ))
                                                        .desired_width(row_w)
                                                        .hint_text(
                                                            RichText::new(format!(
                                                                "Model ID (e.g. {})",
                                                                item.model
                                                            ))
                                                            .color(QUIET),
                                                        ),
                                                );
                                                self.pages.probe(
                                                    "new-session-custom-model",
                                                    edit.rect.center(),
                                                );
                                                if edit.changed() {
                                                    custom_edit =
                                                        Some((item.id.clone(), draft.clone()));
                                                }
                                                if !draft.trim().is_empty()
                                                    && !bridge::valid_model_id(draft.trim())
                                                {
                                                    ui.label(
                                                        RichText::new("Invalid model ID")
                                                            .size(12.)
                                                            .color(ACCENT),
                                                    );
                                                }
                                            }
                                        });
                                } else {
                                    ui.add_space(4.);
                                    ui.label(
                                        RichText::new("Save file only (offline)")
                                            .size(13.5)
                                            .strong()
                                            .color(WHITE),
                                    );
                                    ui.add_space(4.);
                                    ui.label(
                                        RichText::new(
                                            "Write requests and record audio notes, then save a handoff file without running a local harness.",
                                        )
                                        .size(12.)
                                        .color(QUIET),
                                    );
                                }
                            });
                        });

                    // Column 3: Reasoning / Effort card.
                    Frame::new()
                        .fill(BG)
                        .stroke(Stroke::new(1_f32, LINE))
                        .corner_radius(6)
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                let inner_w = effort_w - 14.;
                                ui.set_width(inner_w);
                                ui.set_max_width(inner_w);
                                ui.set_min_height(body_h);
                                ui.label(RichText::new("Effort").size(12.).color(QUIET));
                                ui.add_space(2.);
                                if let (Some(item), Some((_, configured, _))) =
                                    (&selected_item, &selected_config)
                                {
                                    let efforts = configured.available_efforts();
                                    if efforts.is_empty() {
                                        ui.add_space(4.);
                                        ui.label(RichText::new("Fixed").size(13.).color(QUIET));
                                    } else {
                                        let chosen_effort = configured.effort.as_str();
                                        let row_w = (inner_w - 10.).max(80.);
                                        ScrollArea::vertical()
                                            .id_salt(("new-session-efforts", &item.id))
                                            .auto_shrink([false, false])
                                            .max_height(body_h - 22.)
                                            .show(ui, |ui| {
                                                ui.spacing_mut().item_spacing.y = 2.;
                                                for level in efforts {
                                                    let on = chosen_effort == level;
                                                    let (r, resp) = ui.allocate_exact_size(
                                                        vec2(row_w, 28.),
                                                        Sense::click(),
                                                    );
                                                    let resp = resp.on_hover_cursor(
                                                        CursorIcon::PointingHand,
                                                    );
                                                    let key = if level.is_empty() {
                                                        "default"
                                                    } else {
                                                        level.as_str()
                                                    };
                                                    self.pages.probe(
                                                        &format!("new-session-effort-{key}"),
                                                        r.center(),
                                                    );
                                                    let p = ui.painter();
                                                    if on {
                                                        p.block(
                                                            r,
                                                            5,
                                                            blend(PANEL, ACCENT, 0.24),
                                                        );
                                                    } else if resp.hovered() {
                                                        p.block(r, 5, rgb(0x2b2d33));
                                                    }
                                                    p.label(
                                                        pos2(r.left() + 8., r.center().y),
                                                        Align2::LEFT_CENTER,
                                                        bridge::effort_label(level),
                                                        13.,
                                                        WHITE,
                                                    );
                                                    if on {
                                                        p.label(
                                                            pos2(r.right() - 12., r.center().y),
                                                            Align2::CENTER_CENTER,
                                                            ph::CHECK,
                                                            13.,
                                                            ACCENT,
                                                        );
                                                    }
                                                    if resp.clicked() {
                                                        picked_effort = Some((
                                                            item.id.clone(),
                                                            level.clone(),
                                                        ));
                                                    }
                                                }
                                            });
                                    }
                                } else {
                                    ui.add_space(4.);
                                    ui.label(RichText::new("None").size(13.).color(QUIET));
                                }
                            });
                        });
                });
            },
        );

        if clear_search {
            self.agent.draft_session.search.clear();
        }
        if let Some(choice) = picked_harness {
            match choice {
                Some(id) => {
                    self.agent.draft_session.offline = false;
                    self.agent.draft_session.provider = Some(id);
                }
                None => {
                    self.agent.draft_session.offline = true;
                }
            }
        }
        if let Some((provider_id, model_id)) = picked_model {
            self.agent.set_draft_model(&provider_id, &model_id);
        } else if let Some((provider_id, level)) = picked_effort {
            self.agent.set_draft_effort(&provider_id, &level);
        } else if let Some(provider_id) = open_custom_for {
            self.agent.open_draft_custom_model(&provider_id);
        } else if let Some((provider_id, draft)) = custom_edit {
            self.agent.set_draft_custom_model(&provider_id, draft);
        }

        // Recompute the resolved item & readiness after any click in the popover.
        let active_item = if self.agent.draft_session.offline {
            None
        } else {
            self.agent
                .draft_session
                .provider
                .as_deref()
                .and_then(|id| rows.iter().find(|p| p.id == id))
                .or_else(|| rows.first())
                .cloned()
        };
        let mut ready_provider: Option<Provider> = None;
        let mut can_create = false;
        let showing_harness = active_item.is_some();
        if let Some(item) = active_item {
            let installed = item.entry.is_some();
            let pending = self.agent.installing.as_ref() == Some(&item.name);
            if !installed {
                ui.add_space(2.);
                Frame::new()
                    .fill(PANEL)
                    .stroke(Stroke::new(1_f32, LINE))
                    .corner_radius(6)
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let msg = if pending {
                                format!("Installing {}…", item.name)
                            } else if item.occupied {
                                format!("{} folder found, but no runnable program.", item.name)
                            } else {
                                format!("{} is not installed on this computer.", item.name)
                            };
                            ui.label(RichText::new(msg).size(13.).color(QUIET));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let label = if item.occupied {
                                    "Details"
                                } else {
                                    "Install…"
                                };
                                let btn = ui.add_enabled(!busy, Button::new(label));
                                self.pages.probe("new-session-install", btn.rect.center());
                                if btn.clicked() {
                                    ui.memory_mut(|m| m.close_popup());
                                    self.agent.draft_session.installing = true;
                                    self.dialog = Dialog::Install(item.id.clone());
                                }
                            });
                        });
                    });
                if matches!(self.dialog, Dialog::Install(_)) {
                    return false;
                }
            }
            let (configured, model_valid) = self.agent.configured(&item);
            if installed && model_valid {
                ready_provider = Some(configured);
                can_create = true;
            }
        } else {
            can_create = true;
        }

        ui.add_space(4.);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Name").size(13.).color(QUIET));
            ui.label(
                RichText::new("[Optional]")
                    .size(12.)
                    .color(blend(HEADER, QUIET, 0.7)),
            );
        });
        let name_edit = ui.add(
            TextEdit::singleline(&mut self.agent.draft_session.name)
                .id_salt("new-session-name")
                .desired_width(full_w)
                .hint_text(RichText::new("Auto-named from your first message").color(QUIET)),
        );
        self.pages
            .probe("new-session-name", name_edit.rect.center());

        if let Some((failed, message)) = &self.agent.notice {
            let color = if *failed { ACCENT } else { COLORS[2] };
            ui.label(RichText::new(message).size(12.).color(color));
        }

        ui.add_space(2.);
        let note = if showing_harness {
            "Detection checks local files only. Each message you send runs the harness in the song folder and can share the mix and audio notes with its provider."
        } else {
            "File-only sessions let you write requests and record audio notes, then save a handoff file without running a local harness."
        };
        ui.label(RichText::new(note).size(12.).color(QUIET));

        ui.add_space(4.);
        ui.separator();
        ui.add_space(2.);

        let shortcut = can_create && submit_key;
        let mut create = shortcut;
        let mut cancel = false;
        let hint_key = if cfg!(target_os = "macos") {
            "Cmd+Enter"
        } else {
            "Ctrl+Enter"
        };
        ui.horizontal(|ui| {
            let cancel_btn = ui.button("Cancel");
            self.pages
                .probe("new-session-cancel", cancel_btn.rect.center());
            if cancel_btn.clicked() {
                cancel = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut btn = Button::new(
                    RichText::new(format!("Create   {hint_key}"))
                        .strong()
                        .color(if can_create { DARK } else { QUIET }),
                );
                if can_create {
                    btn = btn.fill(ACCENT);
                }
                let create_btn = ui.add_enabled(can_create, btn);
                self.pages
                    .probe("new-session-create", create_btn.rect.center());
                if create_btn.clicked() {
                    create = true;
                }
            });
        });

        if cancel {
            ui.memory_mut(|m| m.close_popup());
            self.agent.draft_session.installing = false;
            return false;
        }
        if create {
            ui.memory_mut(|m| m.close_popup());
            let name = std::mem::take(&mut self.agent.draft_session.name);
            self.agent.draft_session.installing = false;
            if let Some(provider) = ready_provider {
                self.agent.selected = Some(provider.clone());
                self.create_session(name, Some(provider));
            } else {
                self.create_session(name, None);
            }
            return false;
        }
        true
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
            self.dialog = if self.agent.draft_session.installing {
                Dialog::NewSession
            } else {
                Dialog::Harness
            };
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
        agent.choose(example(Some("/app/codex")));
        agent.write("Ease the bass");
        for scope in [Scope::Song, Scope::Passage([100, 15000])] {
            assert_eq!(agent.review_request(&scope).unwrap()["listen"], true);
            assert!(scope
                .request(&agent.shown().unwrap().request)
                .get("listen")
                .is_none());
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
        agent.choose(example(Some("/app/codex")));
        agent.new_session();
        agent.shown_mut().unwrap().notes = vec![AudioNote::new().unwrap()];
        assert!(agent.attachments().is_empty());
        assert!(agent.compose(&Scope::Song).get("audio_notes").is_none());
        agent.shown_mut().unwrap().notes = vec![recorded(vec![1, 2, 3]), recorded(vec![4])];
        let files = json!([agent.notes()[0].file, agent.notes()[1].file]);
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
        agent.write("Like this");
        agent.shown_mut().unwrap().notes = vec![recorded(vec![5; 80]), recorded(vec![6; 40])];
        let old: Vec<_> = agent.notes().iter().map(|n| n.file.clone()).collect();
        assert!(agent.switch().is_none());
        assert!(agent.sessions().is_empty() && agent.shown().is_none() && agent.notes().is_empty());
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
        agent.write("Warm up the bass");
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
        agent.choose(codex.clone());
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
        agent.write("Keep this idea");
        agent.installing = Some("Codex".into());
        agent.install_result(true, false, Some("Installed".into()));
        agent.detected(Catalog {
            items: vec![example(Some("/app/codex"))],
            ..Default::default()
        });
        assert!(agent.installing.is_none());
        assert!(agent.selected.is_none());
        assert!(!agent.running);
        assert_eq!(agent.shown().unwrap().request, "Keep this idea");
    }

    #[test]
    fn configuring_a_draft_new_session_does_not_mutate_existing_sessions() {
        let mut agent = Agent::new();
        let codex = example(Some("/app/codex"));
        agent.detected(Catalog {
            items: vec![codex.clone()],
            ..Default::default()
        });
        let mut high = codex.clone();
        high.select_effort("high");
        let first = agent.create_session("Drums".into(), Some(high.clone()));
        agent.selected = Some(high);
        assert_eq!(agent.program_name(), "Codex   ·   GPT-6.3 Astra (High)");
        // Changing effort in the New session draft leaves the existing session at High.
        agent.prepare_new_session();
        agent.set_draft_effort("codex", "low");
        assert_eq!(agent.program_name(), "Codex   ·   GPT-6.3 Astra (High)");
        let (configured, valid) = agent.configured(&codex);
        assert!(valid && configured.effort == "low");
        let second = agent.create_session(String::new(), Some(configured));
        assert_eq!(agent.program_name(), "Codex   ·   GPT-6.3 Astra (Low)");
        assert_eq!(agent.shown().unwrap().title(), "Codex · GPT-6.3 Astra");
        // Switching back preserves the first session's High effort.
        agent.show(first);
        assert_eq!(agent.program_name(), "Codex   ·   GPT-6.3 Astra (High)");
        agent.show(second);
        assert_eq!(agent.program_name(), "Codex   ·   GPT-6.3 Astra (Low)");
    }
}
