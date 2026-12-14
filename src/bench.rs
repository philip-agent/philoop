//! One focused panel for the actual score nodes, shared with roomful-agent.
use super::*;
use anyhow::{ensure, Result};

#[derive(Default)]
pub struct Bench {
    view: Value,
    selected: usize,
    pub source: String,
    original: String,
    item: Value,
    edits: Vec<Value>,
    pub busy: bool,
    pub error: String,
    pub undo: Option<String>,
    pub redo: Option<String>,
    #[cfg(test)]
    pub save: Option<Rect>,
}

impl Bench {
    pub fn receive(&mut self, data: Value, track: &bridge::Track) {
        self.busy = false;
        self.error.clear();
        if let Some(items) = data["sources"].as_array() {
            let selected = items
                .iter()
                .position(|s| s["id"] == self.item["id"] && s["kind"] == self.item["kind"])
                .or_else(|| {
                    items.iter().position(|s| {
                        s["kind"] == "instruments"
                            && track.instrument.as_deref() == s["id"].as_str()
                    })
                })
                .unwrap_or(0);
            self.view = data;
            self.select(selected);
        } else if let Some(t) = data["token"].as_str() {
            if data["action"] == "processor_undo" {
                self.redo = Some(t.into());
                self.undo = None
            } else {
                self.undo = Some(t.into());
                self.redo = None
            }
            self.view = Value::Null;
        }
    }
    fn select(&mut self, i: usize) {
        self.selected = i;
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
    fn instrument(&mut self, id: &str) {
        let spec: Value = serde_json::from_str(include_str!("../examples/rush.json")).unwrap();
        self.source = spec["source"].as_str().unwrap().into();
        self.edits.clear();
        self.item = json!({"kind":"instruments","id":id,"node":{"op":"processor","spec":spec,"voices":8,"release":1400,"params":{"edge":0.3}}});
    }
    fn effect(&mut self, track: &str) {
        let spec: Value = serde_json::from_str(include_str!("../examples/bloom.json")).unwrap();
        let id = format!("Bloom-{}", uuid::Uuid::new_v4().simple());
        self.source = spec["source"].as_str().unwrap().into();
        self.item = json!({"kind":"effects","id":id,"node":{"op":"processor","spec":spec,"voices":1,"release":0,"params":{"drive":0.35}}});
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
        let approval = endpin_session::project(
            &song.workspace,
            json!({"op":"digest","spec":spec,"dependencies":dependencies}),
        )?;
        Ok(
            json!({"op":"change","token":song.token,"id":self.item["id"],"spec":spec,
            "voices":node["voices"],"release":node["release"],"params":node["params"],"dependencies":dependencies,
            "authorized_digest":approval["digest"],"edits":self.edits}),
        )
    }
    fn panel(
        &mut self,
        ui: &mut Ui,
        song: &Song,
        track: &bridge::Track,
        grants: &roomful::Grants,
    ) -> Option<Value> {
        let mut command = None;
        let current = self.view["token"] == song.token;
        if !self.error.is_empty() {
            ScrollArea::vertical()
                .id_salt("build_error")
                .max_height(70.)
                .show(ui, |ui| {
                    ui.colored_label(ACCENT, &self.error);
                });
        }
        if self.busy {
            ui.spinner();
            ui.label("Checking the complete revision…");
            return None;
        }
        if !current {
            ui.label("The song changed. Copy any draft you want to keep before reloading.");
            if ui.button("Reload current source").clicked() {
                return Some(json!({"op":"source"}));
            }
        }
        let offset = self.view["offset"].as_i64().unwrap_or(0);
        if current {
            ui.horizontal(|ui| {
                if offset == 0 {
                    for (key, delta, title) in [
                        ("can_undo", -1, "Inspect previous revision"),
                        ("can_redo", 1, "Inspect next revision"),
                    ] {
                        if self.view[key] == true && ui.button(title).clicked() {
                            command =
                                Some(json!({"op":"source","offset":delta,"token":song.token}));
                        }
                    }
                } else {
                    if ui.button("Return to current").clicked() {
                        command = Some(json!({"op":"source"}))
                    }
                    let (op, label) = if offset < 0 {
                        ("processor_undo", "Undo entire last workspace edit")
                    } else {
                        ("processor_redo", "Redo entire workspace edit")
                    };
                    if ui.button(label).clicked() {
                        command =
                            Some(json!({"op":op,"token":song.token,"checked":self.view["digest"]}));
                    }
                }
            });
            if offset != 0 {
                ui.colored_label(ACCENT,"History preview. Restoring changes the whole score, including other writers’ edits.");
            }
        }
        ui.horizontal(|ui| {
            let mut selected = self.selected;
            ComboBox::from_id_salt("processor")
                .width(230.)
                .selected_text(label(&self.item))
                .show_ui(ui, |ui| {
                    for (i, s) in self.view["sources"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        ui.selectable_value(&mut selected, i, label(s));
                    }
                });
            if selected != self.selected {
                self.select(selected)
            }
            if ui.button("Reset draft").clicked() {
                self.select(self.selected)
            }
            if ui.button("Copy text").clicked() {
                ui.ctx().copy_text(self.source.clone())
            }
        });
        if offset == 0 {
            ui.horizontal(|ui| {
                if let Some(id) = &track.instrument {
                    if ui.button(format!("Draft C replacement for {id}")).clicked() {
                        self.instrument(id)
                    }
                }
                if ui
                    .button(format!("Draft Faust insert on {}", track.name))
                    .clicked()
                {
                    self.effect(&track.id)
                }
            });
        }
        let instrument = self.item["kind"] == "instruments";
        let node = &mut self.item["node"];
        let editable = node["op"] == "processor" && offset == 0;
        let id = node["identity"].as_str().map(str::to_owned);
        if let Some(ref hash) = id {
            ui.monospace(hash);
            if !grants.identities().contains(hash)
                && ui
                    .add_enabled(
                        current && self.original == self.source,
                        Button::new("Trust this saved build for this session"),
                    )
                    .clicked()
            {
                command = Some(
                    json!({"op":"authorize","identity":hash,"token":song.token,"offset":offset}),
                );
            }
        }
        if node["op"] == "processor" {
            if node["dependencies"]
                .as_object()
                .is_some_and(|m| !m.is_empty())
            {
                ui.collapsing("Inline dependencies compiled before this source", |ui| {
                    ScrollArea::both().max_height(110.).show(ui, |ui| {
                        for (name, source) in node["dependencies"].as_object().unwrap() {
                            ui.strong(name);
                            ui.monospace(source.as_str().unwrap_or_default());
                        }
                    });
                });
            }
            ui.label(format!(
                "{}   ·   {} voice(s)   ·   {} release frames",
                node["spec"]["language"], node["voices"], node["release"]
            ));
        } else {
            ui.label("Legacy declaration. Use the optional authoring tools to edit it or start a native draft.");
        }
        ScrollArea::both()
            .id_salt("source_text")
            .max_height(220.)
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut self.source)
                        .code_editor()
                        .desired_width(625.)
                        .desired_rows(11)
                        .interactive(editable),
                );
            });
        if editable {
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
                        if instrument && matches!(name, "freq" | "gate" | "level") {
                            continue;
                        }
                        let mut value = node["params"][name]
                            .as_f64()
                            .or_else(|| c["default"].as_f64())
                            .unwrap_or_default();
                        if ui
                            .add(
                                Slider::new(
                                    &mut value,
                                    c["min"].as_f64().unwrap_or(0.)
                                        ..=c["max"].as_f64().unwrap_or(1.),
                                )
                                .text(name),
                            )
                            .changed()
                        {
                            node["params"][name] = json!(value);
                        }
                    }
                });
            ui.label("Build only trusted source. The compiler runs locally. A successful check saves the change. Close and press Space to listen.");
            let build = ui.add_enabled(current, Button::new("Trust source, build, check and save"));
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
            if current
                && id.is_some()
                && self.source == self.original
                && ui.button("Check and save controls only").clicked()
            {
                command = Some(
                    json!({"op":"controls","kind":self.item["kind"],"id":self.item["id"],"params":self.item["node"]["params"],"token":song.token}),
                );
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
        let command = self
            .bench
            .panel(ui, s, &s.tracks[self.track], &self.bridge.grants);
        if let Some(cmd) = command {
            self.send(cmd)
        }
        true
    }
}
