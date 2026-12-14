//! Keep the original preflight on its session owner. A decision is valid for
//! a single release. The UI never reconstructs the approval from display text.
use super::*;

#[derive(Clone)]
pub struct Review {
    pub id: String,
    pub plan: Arc<Value>,
}

impl Studio {
    pub fn review_upgrade(&mut self, ctx: &Context, review: &Review) {
        let mut answer = None;
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            answer = Some(false);
        }
        Window::new("Upgrade this song to save the edit?")
            .id(Id::new(("upgrade", &review.id)))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width(490.)
            .show(ctx, |ui| {
                ui.set_width(490.);
                if let Some(song) = &self.song {
                    ui.strong(song.workspace.to_string_lossy());
                }
                ui.label("Saving this change upgrades the project database to Endpin format 2. Close older editors first. Older tools will need a separate version 1 copy.");
                ui.label("Endpin keeps copies of verified audio and processor files in the database, including available files from earlier versions. Some of those files may have been private.");
                ui.strong("Anyone who can read this database can access the retained files.");
                ui.label("Missing or changed historical files will be skipped. Endpin does not substitute other files.");
                ui.collapsing("Review files", |ui| {
                    file_list(ui, &review.plan);
                });
                ui.separator();
                ui.label("Cancel discards this edit and leaves the database unchanged.");
                ui.horizontal(|ui| {
                    let cancel = ui.button("Cancel");
                    let accept = ui.button("Upgrade and save");
                    #[cfg(test)]
                    {
                        self.probes.decline = cancel.rect;
                        self.probes.accept = accept.rect;
                    }
                    if cancel.clicked() {
                        answer = Some(false);
                    } else if accept.clicked() && answer.is_none() {
                        answer = Some(true);
                    }
                    if self.playing && ui.button("Stop").clicked() {
                        self.stop();
                    }
                });
            });
        if let Some(approved) = answer {
            self.upgrade = None;
            self.native(json!({"op":"upgrade_choice","id":review.id,"approved":approved}));
        }
    }
}

fn file_list(ui: &mut Ui, plan: &Value) {
    for (field, title) in [
        ("current_inputs", "Current files"),
        ("historical_inputs", "Historical files"),
        (
            "unavailable_historical_inputs",
            "Unavailable history to skip",
        ),
        ("unretained_inputs", "Files not yet retained"),
    ] {
        let Some(files) = plan[field].as_array() else {
            continue;
        };
        ui.label(format!("{title} ({})", files.len()));
        ScrollArea::vertical()
            .id_salt(field)
            .max_height(68.)
            .show_rows(
                ui,
                ui.text_style_height(&TextStyle::Body),
                files.len(),
                |ui, rows| {
                    for file in &files[rows] {
                        let name = file.as_str().unwrap_or_default();
                        ui.add(Label::new(name).truncate()).on_hover_text(name);
                    }
                },
            );
    }
}
