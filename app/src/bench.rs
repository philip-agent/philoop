//! One focused panel for the actual score nodes, shared with philoop-agent.
use super::*;
use anyhow::{ensure, Result};

struct Draft {
    item: Value,
    text: String,
    original: String,
    template: Option<Value>,
    edits: Vec<Value>,
    token: Value,
}
#[derive(Default)]
pub struct Bench {
    drafts: Vec<Draft>,
    view: Value,
    track_id: String,
    insert_template: Option<Value>,
    pub source: String,
    original: String,
    item: Value,
    edits: Vec<Value>,
    pub busy: bool,
    submitted: Option<(std::time::Instant, Value, String)>,
    #[cfg(test)]
    pub text: Option<Rect>,
    // A successful write can return before the playback owner has observed
    // it. Do not issue another review against the retired revision.
    pub retired: Option<String>,
    pub error: String,
    pub undo: Option<String>,
    pub redo: Option<String>,
    #[cfg(test)]
    pub save: Option<Rect>,
    #[cfg(test)]
    pub save_controls: Option<(Rect, bool)>,
    #[cfg(test)]
    pub level: Option<Rect>,
    #[cfg(test)]
    pub dependency: Option<Rect>,
    #[cfg(test)]
    pub header: Option<Rect>,
    #[cfg(test)]
    pub python_instrument: Option<Rect>,
    #[cfg(test)]
    pub bass: Option<Rect>,
    #[cfg(test)]
    pub python_insert: Option<Rect>,
    #[cfg(test)]
    pub slider: Option<Rect>,
}

impl Bench {
    pub fn cancel_read(&mut self) {
        self.busy = false;
        self.submitted = None;
    }

    pub fn begin(&mut self) {
        self.busy = true;
        self.error.clear();
        self.submitted = Some((
            std::time::Instant::now(),
            self.item.clone(),
            self.source.clone(),
        ));
    }
    pub fn slow(&self) -> bool {
        self.busy
            && self.submitted.as_ref().is_some_and(|(start, _, _)| {
                start.elapsed() >= std::time::Duration::from_millis(750)
            })
    }

    pub fn receive(&mut self, mut data: Value, track: &bridge::Track) -> bool {
        let edited = self
            .submitted
            .take()
            .is_some_and(|(_, item, source)| self.item != item || self.source != source);
        self.busy = false;
        self.error.clear();
        if edited && (data["source"].is_string() || data["sources"].is_array()) {
            self.error =
                "Kept the edits you made while loading. Copy your draft before reloading.".into();
            return true;
        }
        if let Some(text) = data["source"].as_str() {
            self.source = text.into();
        } else if let Some(items) = data["sources"].as_array() {
            let selected = items
                .iter()
                .position(|s| {
                    self.track_id == track.id
                        && s["id"] == self.item["id"]
                        && s["kind"] == self.item["kind"]
                })
                .or_else(|| {
                    items.iter().position(|s| {
                        s["kind"] == "instruments"
                            && track.instrument.as_deref() == s["id"].as_str()
                    })
                })
                .or_else(|| {
                    items.iter().position(|s| {
                        data["tracks"][&track.id][s["kind"].as_str().unwrap()]
                            .as_array()
                            .is_some_and(|ids| ids.contains(&s["id"]))
                    })
                })
                .unwrap_or(items.len());
            // Compare the outgoing item only with its own revision. Once
            // parked, a clean former selection must not become a new draft.
            self.park();
            self.item = Value::Null;
            self.track_id = track.id.clone();
            self.view = data;
            self.select(selected);
        } else if let Some(t) = data["token"].as_str() {
            if data["changed"] == false {
                // A neutral control write has no receipt and must leave the
                // previous selective undo/redo available.
            } else if data["reversible"] != true {
                self.undo = None;
                self.redo = None;
            } else if data["action"] == "processor_undo" {
                self.redo = Some(t.into());
                self.undo = None
            } else if data["action"].is_null()
                || data["action"] == "processor_redo"
                || data["action"] == "controls"
            {
                self.undo = Some(t.into());
                self.redo = None
            } else {
                self.undo = None;
                self.redo = None
            }
            if let Some(error) = data["refresh_error"].as_str() {
                self.error = error.into();
                return true;
            }
            self.view = data["updated"].take();
            if let Some(index) = self.selected() {
                let draft = self.item.clone();
                let text = std::mem::take(&mut self.source);
                self.load(index);
                // Only the submitted bytes and controls became the baseline.
                // Continue editing the same buffer, including post-click input.
                self.source = text;
                for field in ["params", "dependencies", "voices", "release"] {
                    if let Some(value) = draft["node"].get(field) {
                        self.item["node"][field] = value.clone();
                    }
                }
            }
        }
        edited
    }
    // A draft can target a different processor from the one the musician
    // was inspecting. A new insert has no counterpart in the saved score.
    fn selected(&self) -> Option<usize> {
        self.view["sources"]
            .as_array()?
            .iter()
            .position(|row| row["kind"] == self.item["kind"] && row["id"] == self.item["id"])
    }
    fn reset(&mut self) {
        if let Some(template) = &self.insert_template {
            self.item = template.clone();
            self.source = self.original.clone();
        } else if let Some(i) = self.selected() {
            self.load(i);
        }
    }
    fn park(&mut self) {
        if self.item.is_null() || self.view["offset"].as_i64().unwrap_or(0) != 0 {
            return;
        }
        if self.source != self.original
            || self
                .selected()
                .is_none_or(|i| self.view["sources"][i] != self.item)
        {
            self.drafts.push(Draft {
                item: self.item.take(),
                text: std::mem::take(&mut self.source),
                original: std::mem::take(&mut self.original),
                template: self.insert_template.take(),
                edits: std::mem::take(&mut self.edits),
                token: self.view["token"].clone(),
            });
        }
    }
    fn resume(&mut self, index: usize) {
        let draft = self.drafts.remove(index);
        self.park();
        self.item = draft.item;
        self.source = draft.text;
        self.original = draft.original;
        self.insert_template = draft.template;
        self.edits = draft.edits;
    }
    fn select(&mut self, i: usize) {
        let row = &self.view["sources"][i];
        if self.view["offset"].as_i64().unwrap_or(0) == 0 {
            if let Some(index) = self.drafts.iter().rposition(|d| {
                d.item["kind"] == row["kind"]
                    && d.item["id"] == row["id"]
                    && d.token == self.view["token"]
            }) {
                self.resume(index);
                return;
            }
        }
        self.park();
        self.load(i);
    }
    fn load(&mut self, i: usize) {
        self.insert_template = None;
        self.item = self.view["sources"][i].clone();
        self.edits.clear();
        let n = &self.item["node"];
        self.source = n["spec"]["source"]
            .as_str()
            .or(n["text"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| serde_json::to_string_pretty(n).unwrap());
        self.original = self.source.clone();
    }
    fn instrument(&mut self, id: &str, typed: bool) {
        self.park();
        let spec: Value = if typed {
            philoop::typed::template("instrument").unwrap()
        } else {
            serde_json::from_str(include_str!("templates/rush.json")).unwrap()
        };
        self.source = spec["source"].as_str().unwrap().into();
        self.edits.clear();
        self.insert_template = None;
        self.item = json!({"kind":"instruments","id":id,"node":{"op":"processor","spec":spec,"voices":8,"release":1400,"params":{"edge":0.3}}});
    }
    fn effect(&mut self, track: &str, typed: bool) {
        if typed {
            self.insert(track, "Veil", philoop::typed::template("effect").unwrap());
        } else {
            self.insert(
                track,
                "Bloom",
                serde_json::from_str(include_str!("templates/bloom.json")).unwrap(),
            );
        }
    }
    fn insert(&mut self, track: &str, name: &str, spec: Value) {
        self.park();
        let mut params = json!({});
        for c in spec["controls"].as_array().unwrap() {
            params[c["name"].as_str().unwrap()] = c["default"].clone();
        }
        let id = format!("{name}-{}", uuid::Uuid::new_v4().simple());
        self.source = spec["source"].as_str().unwrap().into();
        self.item = json!({"kind":"effects","id":id,"node":{"op":"processor","spec":spec,"voices":1,"release":0,"params":params}});
        self.insert_template = Some(self.item.clone());
        self.original = self.source.clone();
        let mut row = self.view["tracks"][track].clone();
        let mut effects = row["effects"].as_array().cloned().unwrap_or_default();
        effects.push(json!(id));
        row["effects"] = json!(effects);
        self.edits = vec![json!({"path":["tracks",track],"value":row})];
    }
    // This is called only by a deliberate click on the build button. The
    // approved digest is computed from the exact contents of the editor.
    fn approve(&self, song: &Song) -> Result<Value> {
        ensure!(
            self.view["token"] == song.token,
            "The song changed. Copy your draft and reload the current source."
        );
        let node = &self.item["node"];
        let mut spec = node["spec"].clone();
        spec["source"] = json!(self.source);
        let dependencies = node.get("dependencies").cloned().unwrap_or(json!({}));
        let approval = philoop_music::project(
            &song.workspace,
            json!({"op":"digest","spec":spec,"dependencies":dependencies}),
        );
        let mut request = json!({"op":"change","token":song.token,"id":self.item["id"],"spec":spec,
            "voices":node["voices"],"release":node["release"],"params":node["params"],"dependencies":dependencies,
            "edits":self.edits});
        match approval {
            Ok(v) => request["authorized_digest"] = v["digest"].clone(),
            Err(e) => request["validation_error"] = json!(format!("{e:#}")),
        }
        let old = self.selected().map(|i| &self.view["sources"][i]);
        match old {
            Some(row) if row["node"]["op"] == "processor" => {
                request["previous"] = row["node"]["identity"].clone()
            }
            None => request["previous"] = Value::Null,
            _ => {}
        }
        Ok(request)
    }
    fn panel(
        &mut self,
        ui: &mut Ui,
        song: &Song,
        track: &bridge::Track,
        grants: &philoop::Grants,
    ) -> Option<Value> {
        let mut command = None;
        let current = self.view["token"] == song.token;
        // A fixed strip keeps diagnostics from pushing the text under the
        // cursor. Pending builds fence submissions only, never the draft.
        let waiting = self.busy || self.retired.is_some();
        let message = if !self.error.is_empty() {
            &self.error
        } else if self.slow() {
            "Checking the sound… You can keep editing."
        } else if !current && !waiting {
            "The song changed. Copy your draft before reloading."
        } else {
            ""
        };
        let mut reload = false;
        ui.horizontal(|ui| {
            if !current && !waiting {
                reload = ui.button("Reload current source").clicked();
            }
            if !self.error.is_empty() && ui.button("Copy error").clicked() {
                ui.ctx().copy_text(self.error.clone());
            }
            // A truncated message can round past the strip's edge. Claim the
            // exact remaining width so it never widens the dialog.
            let size = vec2(ui.available_width().max(0.), ui.spacing().interact_size.y);
            let (strip, _) = ui.allocate_exact_size(size, Sense::hover());
            let layout = Layout::left_to_right(Align::Center);
            ui.new_child(UiBuilder::new().max_rect(strip).layout(layout))
                .add(Label::new(RichText::new(message).color(ACCENT)).truncate())
                .on_hover_text(message);
        });
        if reload {
            command = Some(json!({"op":"source"}));
        }
        let offset = self.view["offset"].as_i64().unwrap_or(0);
        if current || waiting {
            ui.horizontal(|ui| {
                if offset == 0 {
                    for (key, delta, title) in [
                        ("can_inspect_previous", -1, "Inspect previous revision"),
                        ("can_inspect_next", 1, "Inspect next revision"),
                    ] {
                        if ui
                            .add_enabled(!waiting && self.view[key] == true, Button::new(title))
                            .clicked()
                        {
                            command =
                                Some(json!({"op":"source","offset":delta,"token":song.token}));
                        }
                    }
                } else {
                    if ui.button("Return to current").clicked() {
                        command = Some(json!({"op":"source"}))
                    }
                    let (op, label) = if offset < 0 {
                        ("workspace_undo", "Undo entire last workspace edit")
                    } else {
                        ("workspace_redo", "Redo entire workspace edit")
                    };
                    if ui.button(label).clicked() {
                        command =
                            Some(json!({"op":op,"token":song.token,"checked":self.view["digest"]}));
                    }
                }
            });
            if offset != 0 {
                ui.colored_label(ACCENT,"History preview. Restoring changes the whole score, including other writers’ edits.");
                ui.label("Current → proposed");
                ScrollArea::vertical()
                    .id_salt("differences")
                    .max_height(95.)
                    .show(ui, |ui| {
                        for line in self.view["differences"].as_array().into_iter().flatten() {
                            ui.monospace(line.as_str().unwrap_or_default());
                        }
                    });
            }
        }
        ui.add_enabled_ui(!waiting, |ui| {
            ui.horizontal(|ui| {
                let current = self.selected();
                let mut selected = current;
                ComboBox::from_id_salt("processor")
                    .width(230.)
                    .selected_text(label(&self.item))
                    .show_ui(ui, |ui| {
                        if self.insert_template.is_some() {
                            ui.selectable_value(&mut selected, None, label(&self.item));
                        }
                        for (i, s) in self.view["sources"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .enumerate()
                        {
                            ui.selectable_value(&mut selected, Some(i), label(s));
                        }
                    });
                if let Some(i) = selected.filter(|_| current != selected) {
                    self.select(i)
                }
                if !self.drafts.is_empty() {
                    let mut restore=None;
                    ui.menu_button("Drafts",|ui|{
                        for (index,d) in self.drafts.iter().enumerate(){
                            ui.horizontal(|ui|{
                                ui.label(label(&d.item));
                                if ui.button("Copy draft").clicked(){ui.ctx().copy_text(json!({"node":d.item,"source":d.text,"edits":d.edits,"base":d.token}).to_string());}
                                if ui.add_enabled(self.view["token"]==song.token && offset==0 && d.token==self.view["token"],Button::new("Resume")).clicked(){
                                    restore=Some(index);
                                    ui.close_menu();
                                }
                            });
                        }
                    });
                    if let Some(index)=restore{self.resume(index);}
                }
                if ui.button("Reset draft").clicked() {
                    self.reset()
                }
                if ui.button("Copy text").clicked() {
                    ui.ctx().copy_text(self.source.clone())
                }
            });
            if offset == 0 {
                ui.horizontal(|ui| {
                    if let Some(id) = &track.instrument {
                        if ui.button(format!("Draft C replacement for {id}")).clicked() {
                            self.instrument(id, false)
                        }
                    }
                    if ui
                        .button(format!("Draft Faust insert on {}", track.name))
                        .clicked()
                    {
                        self.effect(&track.id, false)
                    }
                });
                ui.menu_button("More insert drafts", |ui| {
                    for (name, language, source) in [
                        ("Dusk", "Rust", include_str!("templates/dusk.json")),
                        ("Lift", "C++", include_str!("templates/lift.json")),
                        ("Cross", "Cmajor", include_str!("templates/cross.json")),
                    ] {
                        if ui.button(format!("{name} ({language})")).clicked() {
                            self.insert(&track.id, name, serde_json::from_str(source).unwrap());
                            ui.close_menu();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.strong("Python (typed)");
                    if let Some(id) = &track.instrument {
                        let button = ui.button(format!("Draft replacement for {id}"));
                        #[cfg(test)]
                        {
                            self.python_instrument = Some(button.rect);
                        }
                        if button.clicked() {
                            self.instrument(id, true)
                        }
                    }
                    let button = ui.button(format!("Draft insert on {}", track.name));
                    #[cfg(test)]
                    {
                        self.python_insert = Some(button.rect);
                    }
                    if button.clicked() {
                        self.effect(&track.id, true)
                    }
                });
            }
        });
        if self.item.is_null() {
            ui.label("No sound on this track. Choose a source or draft an insert.");
            return command;
        }
        let kind = self.item["kind"].as_str().unwrap_or_default();
        let routes = self.view["tracks"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, t)| {
                t[kind]
                    .as_array()?
                    .iter()
                    .position(|id| id == &self.item["id"])
                    .map(|i| {
                        format!(
                            "{} ({key}) · {} {}",
                            t["name"].as_str().unwrap_or(key),
                            if kind == "effects" {
                                "insert"
                            } else {
                                "instrument"
                            },
                            i + 1
                        )
                    })
            })
            .collect::<Vec<_>>();
        let route = if !self.edits.is_empty() {
            format!("New insert on {}", track.name)
        } else if routes.is_empty() {
            "Unassigned".to_owned()
        } else {
            routes.join(", ")
        };
        ui.label(format!("{}   ·   {route}", label(&self.item)));
        let instrument = self.item["kind"] == "instruments";
        let stored = self
            .selected()
            .map_or(&Value::Null, |i| &self.view["sources"][i]["node"]);
        let build_same = |n: &Value| {
            ["voices", "release", "dependencies"]
                .iter()
                .all(|k| n[k] == stored[k])
        };
        let node = &self.item["node"];
        let editable = node["op"] == "processor" && offset == 0;
        let id = node["identity"].as_str().map(str::to_owned);
        if editable || id.is_some() {
            let hash = id.as_deref().unwrap_or("New build");
            ui.add(Label::new(RichText::new(hash).monospace()).truncate())
                .on_hover_text(hash);
            ui.collapsing("Compiler recipe and artifact digest", |ui| {
                if id.is_none() {
                    ui.label("Build to inspect the compiler recipe and artifact digest.");
                    return;
                }
                ui.monospace(self.item["artifact_digest"].as_str().unwrap_or_default());
                ui.monospace(self.item["recipe"].to_string());
            });
            if id.is_some()
                && !grants.identities().iter().any(|v| v == hash)
                && ui
                    .add_enabled(
                        current && self.original == self.source && build_same(node),
                        Button::new("Trust this saved build for this session"),
                    )
                    .clicked()
            {
                command = Some(
                    json!({"op":"authorize","identity":hash,"token":song.token,"offset":offset}),
                );
            }
        }
        let (kind, key) = (self.item["kind"].clone(), self.item["id"].clone());
        let node = &mut self.item["node"];
        if node["op"] == "processor" {
            if self.insert_template.is_some() {
                ui.label("Unsaved insert. No saved controls yet.");
            } else if !stored["params"].is_null() {
                let summary = format!("Saved controls   {}", stored["params"]);
                ui.add(Label::new(RichText::new(&summary).monospace()).truncate())
                    .on_hover_text(summary);
            } else {
                ui.label("This instrument has no saved controls.");
            }
            if node["dependencies"]
                .as_object()
                .is_some_and(|m| !m.is_empty())
            {
                let _sources =
                    ui.collapsing("Inline dependencies compiled before this source", |ui| {
                        ScrollArea::both().max_height(110.).show(ui, |ui| {
                            for (name, source) in node["dependencies"].as_object_mut().unwrap() {
                                ui.strong(name);
                                let mut text = source.as_str().unwrap_or_default().to_owned();
                                let response = ui.add(
                                    TextEdit::multiline(&mut text)
                                        .id_salt(name)
                                        .desired_rows(3)
                                        .code_editor()
                                        .interactive(editable),
                                );
                                #[cfg(test)]
                                {
                                    self.dependency = Some(response.rect);
                                }
                                if response.changed() {
                                    *source = json!(text);
                                }
                            }
                        });
                    });
                #[cfg(test)]
                {
                    self.header = Some(_sources.header_response.rect);
                }
            }
            if editable && instrument {
                ui.horizontal(|ui| {
                    for (k, label, limit) in [
                        ("voices", "Voices", 16),
                        ("release", "Release frames", song.frames),
                    ] {
                        let mut v = node[k].as_u64().unwrap_or_default();
                        ui.label(label);
                        if ui
                            .add(
                                DragValue::new(&mut v)
                                    .range(u64::from(k == "voices")..=limit)
                                    .clamp_existing_to_range(false),
                            )
                            .changed()
                        {
                            node[k] = json!(v)
                        }
                    }
                });
            }
            let language = node["spec"]["language"].as_str().unwrap_or_default();
            if language == "python" {
                ui.horizontal(|ui| {
                    ui.strong("Python (typed)");
                    if editable && ui.button("Load .py into draft…").clicked() {
                        #[cfg(not(test))]
                        if let Some(p) = rfd::FileDialog::new()
                            .add_filter("Python source", &["py"])
                            .pick_file()
                        {
                            command = Some(json!({"op":"read_python","path":p}));
                        }
                    }
                    ui.label(format!(
                        "{} voice(s)   ·   {} release frames",
                        node["voices"], node["release"]
                    ));
                });
                ui.label("Use float state, arithmetic and a typed tick function. No imports, NumPy or dynamic Python. Build uses the optional Philoop compiler. Play uses the saved build.");
            } else {
                ui.label(format!(
                    "{language}   ·   {} voice(s)   ·   {} release frames",
                    node["voices"], node["release"]
                ));
            }
        } else if node["op"] == "native"
            && node["text"]
                .as_str()
                .unwrap_or_default()
                .replace("\r\n", "\n")
                == philoop::starter::SOURCE.replace("\r\n", "\n")
        {
            ui.label(
                "Built-in Rust instrument. Review its source below or start a new draft above.",
            );
            ui.add_enabled_ui((current || waiting) && offset == 0, |ui| {
                ui.horizontal(|ui| {
                    for voice in ["Keys", "Pad", "Bass", "Pluck"] {
                        let _choice =
                            ui.selectable_value(&mut node["params"]["voice"], json!(voice), voice);
                        #[cfg(test)]
                        if voice == "Bass" {
                            self.bass = Some(_choice.rect);
                        }
                    }
                });
                if node["params"]["voice"] != "Bass" {
                    let mut delay = node["params"]["delay"].as_u64().unwrap_or_default();
                    let slider = Slider::new(&mut delay, 0..=song.rate * 2)
                        .text("Echo spacing (frames)")
                        .clamping(SliderClamping::Never);
                    if ui.add(slider).changed() {
                        node["params"]["delay"] = json!(delay);
                    }
                }
                let save = ui.add_enabled(
                    current && !waiting && node["params"] != stored["params"],
                    Button::new("Check and save controls only"),
                ).on_disabled_hover_text(if waiting {
                    "Checking the previous submission. You can keep editing and submit again when it finishes."
                } else {
                    "Change the controls to save a new setting."
                });
                #[cfg(test)]
                {
                    self.save_controls = Some((save.rect, save.enabled()));
                }
                if save.clicked() {
                    command = Some(json!({
                        "op": "controls", "kind": kind, "id": key,
                        "params": node["params"], "token": song.token
                    }));
                }
            });
        } else {
            ui.label("Score declaration. Review the saved definition below.");
        }
        ScrollArea::both()
            .id_salt("source_text")
            .max_height(175.)
            .show(ui, |ui| {
                let _text = ui.add(
                    TextEdit::multiline(&mut self.source)
                        .id_salt("processor-text")
                        .code_editor()
                        .desired_width(625.)
                        .desired_rows(11)
                        .interactive(editable),
                );
                #[cfg(test)]
                {
                    self.text = Some(_text.rect);
                }
            });
        if editable {
            let node = &mut self.item["node"];
            ScrollArea::vertical()
                .id_salt("controls")
                .max_height(85.)
                .show(ui, |ui| {
                    for c in node["spec"]["controls"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                    {
                        let Some(name) = c["name"].as_str() else {
                            continue;
                        };
                        if instrument && matches!(name, "freq" | "gate") {
                            continue;
                        }
                        let mut value = node["params"][name]
                            .as_f64()
                            .or_else(|| (instrument && name == "level").then_some(1.0))
                            .or_else(|| c["default"].as_f64())
                            .unwrap_or_default();
                        let slider = ui.add(
                            Slider::new(
                                &mut value,
                                c["min"].as_f64().unwrap_or(0.)..=c["max"].as_f64().unwrap_or(1.),
                            )
                            .text(name),
                        );
                        #[cfg(test)]
                        if name == "level" {
                            self.level = Some(slider.rect);
                        }
                        #[cfg(test)]
                        {
                            self.slider = Some(slider.rect);
                        }
                        if slider.changed() {
                            node["params"][name] = json!(value);
                        }
                    }
                });
            let can_save_controls =
                current && id.is_some() && self.source == self.original && build_same(node);
            let dirty = node["params"] != stored["params"];
            ui.label("Build only trusted source. The compiler runs locally. A successful check saves the change. Close and press Space to listen.");
            let build = ui.add_enabled(
                current && !waiting,
                Button::new("Trust source, build, check and save"),
            );
            #[cfg(test)]
            {
                self.save = Some(build.rect);
            }
            if build.clicked() {
                match self.approve(song) {
                    Ok(cmd) => command = Some(cmd),
                    Err(e) => self.error = format!("{e:#}"),
                }
            }
            if can_save_controls {
                let controls = ui.add_enabled(
                    dirty && !waiting,
                    Button::new("Check and save controls only"),
                );
                #[cfg(test)]
                {
                    self.save_controls = Some((controls.rect, controls.enabled()));
                }
                if controls.clicked() {
                    command = Some(
                        json!({"op":"controls","kind":self.item["kind"],"id":self.item["id"],"params":self.item["node"]["params"],"token":song.token}),
                    );
                }
            }
        }
        command
    }
}
fn label(item: &Value) -> String {
    format!(
        "{} / {}",
        item["kind"].as_str().unwrap_or(""),
        item["id"].as_str().unwrap_or("No processor")
    )
}

impl Studio {
    pub fn source_panel(&mut self, ui: &mut Ui, s: &Song) -> bool {
        let strip = self.track(s);
        let command = self
            .bench
            .panel(ui, s, &s.tracks[strip], &self.bridge.grants);
        if let Some(cmd) = command.filter(|_| !self.bench.busy && self.bench.retired.is_none()) {
            self.send(cmd)
        }
        true
    }
}

#[test]
fn replacement_and_insert_have_independent_picker_controls_and_reset() {
    let mut bench = Bench {
        view: json!({
            "sources":[
                {"kind":"effects","id":"01","node":{"spec":{"source":"effect"},"params":{"drive":0.61}}},
                {"kind":"instruments","id":"01","node":{"spec":{"source":"instrument"},"params":{"edge":0.49}}}
            ],
            "tracks":{"backing":{"name":"Glass Keys","effects":["01"]}}
        }),
        ..Default::default()
    };
    for typed in [false, true] {
        bench.select(0);
        bench.instrument("01", typed);
        assert_eq!(bench.selected(), Some(1));
        assert_eq!(label(&bench.item), "instruments / 01");
        bench.reset();
        assert_eq!(bench.source, "instrument");
        assert_eq!(bench.item["node"]["params"], json!({"edge":0.49}));
        bench.effect("backing", typed);
        assert!(bench.selected().is_none());
        let id = bench.item["id"].clone();
        let original = bench.source.clone();
        bench.source.clear();
        bench.item["node"]["params"]["drive"] = json!(0.9);
        bench.reset();
        assert!(bench.selected().is_none());
        assert_eq!(bench.item["kind"], "effects");
        assert_eq!(bench.item["id"], id);
        assert_eq!(bench.edits[0]["value"]["effects"], json!(["01", id]));
        assert_eq!(bench.source, original);
        assert_eq!(bench.item["node"]["params"], json!({"drive":0.35}));
        bench.select(1);
        bench.reset();
        assert_eq!(bench.source, "instrument");
    }
}

#[test]
fn switching_sources_retains_text_and_controls() {
    let mut b = Bench {
        view: json!({"sources":[{"kind":"instruments","id":"a","node":{"text":"first"}},{"kind":"effects","id":"b","node":{"text":"second"}}]}),
        ..Default::default()
    };
    b.select(0);
    b.source.push_str(" draft");
    b.item["node"]["params"] = json!({"gain":0.33});
    b.select(1);
    assert_eq!(b.source, "second");
    b.select(0);
    assert_eq!(b.source, "first draft");
    assert_eq!(b.item["node"]["params"]["gain"], 0.33);
    b.reset();
    assert_eq!(b.source, "first");
}

#[test]
fn reload_uses_new_controls_and_preserves_only_real_drafts_at_their_base() {
    let t:bridge::Track=serde_json::from_value(json!({"id":"backing","instrument":"a","name":"Test","gain":1.0,"pan":0.0,"mute":false,"solo":false,"notes":[],"clips":[]})).unwrap();
    let mut b = Bench::default();
    let view = |token: &str, level: f64| json!({"token":token,"offset":0,"sources":[{"kind":"instruments","id":"a","node":{"text":"a","params":{"gain":level}}},{"kind":"effects","id":"b","node":{"text":"b"}}]});
    b.receive(view("s.0", 0.4), &t);
    b.begin();
    b.receive(view("s.1", 0.9), &t);
    b.select(1);
    b.select(0);
    assert_eq!(b.item["node"]["params"]["gain"], 0.9);
    assert!(b.drafts.is_empty());
    b.item["node"]["params"]["gain"] = json!(0.74);
    b.source.push_str(" unsaved");
    b.begin();
    b.receive(view("s.2", 0.25), &t);
    b.select(1);
    b.select(0);
    assert_eq!(b.item["node"]["params"]["gain"], 0.25);
    assert_eq!(b.drafts.len(), 1);
    assert_eq!(b.drafts[0].item["node"]["params"]["gain"], 0.74);
    assert_eq!(b.drafts[0].text, "a unsaved");
    assert_eq!(b.drafts[0].token, "s.1");
}
