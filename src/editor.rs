use super::*;
use crate::bridge::Track;

impl Studio {
    pub fn control(&mut self, t: &Track, field: &str, value: Value) {
        self.send(json!({"op":"track", "track":t.id,"field":field,"value":value}));
    }

    pub fn switches(&mut self, ui: &Ui, t: &Track, pt: Pos2, source: &str) {
        let p = ui.painter();
        for (i, label, field, on, color) in [
            (0, "M", "mute", t.mute, rgb(0xff835d)),
            (1, "S", "solo", t.solo, rgb(0xffce67)),
        ] {
            let r = rect(pt.x + i as f32 * 29., pt.y, 24., 21.);
            let resp = target(ui, r, (source, &t.id, field)).on_hover_text(if i == 0 {
                "Mute"
            } else {
                "Solo"
            });
            p.block(
                r,
                4,
                if on {
                    color
                } else if resp.hovered() {
                    rgb(0x484951)
                } else {
                    rgb(0x34353b)
                },
            );
            p.bold(
                r.center() - vec2(0., 0.5),
                Align2::CENTER_CENTER,
                label,
                11.5,
                if on { DARK } else { rgb(0xc8c9d1) },
            );
            if resp.clicked() {
                self.control(t, field, json!(!on));
            }
        }
    }

    pub fn fader(
        &mut self,
        ui: &Ui,
        t: &Track,
        r: Rect,
        field: &str,
        source: &str,
        tint: Color32,
    ) -> f32 {
        let p = ui.painter();
        #[cfg(test)]
        if field == "gain" && source == "side" {
            self.probes.fader = r;
        }
        let pan = field == "pan";
        #[cfg(test)]
        if pan && source == "side" {
            self.probes.pan = r;
        }
        let raw = if pan { t.pan } else { t.gain };
        let to_value = |f: f32| if pan { 2. * f - 1. } else { 2. * f * f };
        let mut v = if pan {
            (raw + 1.) / 2.
        } else {
            (raw / 2.).sqrt().min(1.)
        };
        let response = ui
            .interact(
                r.expand2(vec2(0., 3.)),
                ui.make_persistent_id((source, field, &t.id)),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        let active = !self.suppressed
            && (response.is_pointer_button_down_on()
                || response.dragged()
                || response.drag_stopped()
                || response.clicked());
        if active {
            if let Some(pt) = response.interact_pointer_pos() {
                v = ((pt.x - r.left()) / r.width()).clamp(0., 1.);
                if pan && (v - 0.5).abs() < 0.03 {
                    v = 0.5;
                }
                let value = to_value(v);
                // egui counts clicks even on disabled panels, across rapid
                // workspace switches. Only reset a control clicked in this song.
                let repeated = self.last_fader == Some(response.id);
                if response.clicked() {
                    self.last_fader = Some(response.id)
                }
                if response.double_clicked() && repeated {
                    self.control(t, field, json!(if pan { 0. } else { 1. }));
                } else if response.clicked() || response.drag_stopped() {
                    self.control(t, field, json!(value));
                } else {
                    self.preview(json!({"op":"track","track":t.id,"field":field,"value":value}));
                }
            }
        }
        let y = r.center().y;
        let x = r.left() + r.width() * v;
        let origin = if pan { r.center().x } else { r.left() };
        p.block(rect(r.left(), y - 1.5, r.width(), 3.), 2, rgb(0x46474f));
        p.block(
            rect(origin.min(x), y - 1.5, (x - origin).abs(), 3.),
            2,
            tint,
        );
        p.circle_filled(
            pos2(x, y),
            if response.hovered() || active {
                5.3
            } else {
                4.
            },
            WHITE,
        );
        if active {
            to_value(v)
        } else {
            raw
        }
    }

    pub fn sidebar(&mut self, ui: &mut Ui, s: &Song, r: Rect) {
        let x = r.left() + 16.;
        let w = r.width();
        let p = ui.painter().clone();
        p.block(r, 0, PANEL);
        let y = r.top() + 24.;
        p.bold(pos2(x, y), Align2::LEFT_CENTER, "Takes", 16., WHITE);
        if tool(
            ui,
            pos2(w - 27., y),
            ph::PLUS,
            "New take with its own undo history. Anyone who can read the new database can access the current audio and processor files.",
            false,
        ) {
            self.new_take(s);
        }
        let h = (self
            .takes
            .len()
            .clamp(1, if r.height() > 720. { 4 } else { 2 })
            * 37) as f32;
        let list = rect(8., y + 21., w - 16., h);
        ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ScrollArea::vertical().id_salt("takes").show(ui, |ui| {
                for index in 0..self.takes.len() {
                    let path = &self.takes[index];
                    let current = path == &s.workspace;
                    let (row, resp) =
                        ui.allocate_exact_size(vec2(list.width(), 37.), Sense::click());
                    let resp = resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(path.display().to_string());
                    if current || resp.hovered() {
                        ui.painter().block(
                            row.shrink2(vec2(1., 1.)),
                            6,
                            if current { rgb(0x303138) } else { LINE },
                        );
                    }
                    let y = row.center().y;
                    let p = ui.painter().with_clip_rect(row.intersect(ui.clip_rect()));
                    p.label(
                        pos2(x + 11., y),
                        Align2::CENTER_CENTER,
                        ph::WAVEFORM,
                        19.,
                        if current { ACCENT } else { QUIET },
                    );
                    p.with_clip_rect(rect(x + 33., row.top(), w - 91., row.height()))
                        .bold(
                            pos2(x + 33., y - 1.),
                            Align2::LEFT_CENTER,
                            &path.file_stem().unwrap_or_default().to_string_lossy(),
                            14.,
                            if current { WHITE } else { QUIET },
                        );
                    if current {
                        p.label(
                            pos2(w - 28., y),
                            Align2::CENTER_CENTER,
                            ph::CHECK,
                            15.,
                            WHITE,
                        );
                    }
                    if !current && resp.clicked() {
                        self.send(json!({"op":"open","path":path,"take":true}));
                    }
                }
            });
        });
        let y = list.bottom() + 14.;
        p.rule(pos2(0., y), pos2(w, y), LINE);
        p.bold(pos2(x, y + 26.), Align2::LEFT_CENTER, "Sounds", 16., WHITE);
        let import = pos2(w - 27., y + 26.);
        #[cfg(test)]
        {
            self.probes.import = import;
        }
        if tool(ui, import, ph::PLUS, "Import a WAV at the playhead", false) {
            self.import(s);
        }
        let footer = r.bottom() - if r.height() < 650. { 178. } else { 208. };
        let list = rect(6., y + 49., w - 12., footer - y - 53.);
        ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ScrollArea::vertical().id_salt("sounds").show(ui, |ui| {
                let h = (list.height() / 6.).clamp(48., 66.);
                for (i, t) in s.tracks.iter().enumerate() {
                    let (row, _) = ui.allocate_exact_size(vec2(list.width(), h), Sense::hover());
                    if !ui.is_rect_visible(row) {
                        continue;
                    }
                    let y = row.center().y;
                    let active = self.track == i;
                    let tint = COLORS[i % COLORS.len()];
                    let hit = target(
                        ui,
                        rect(row.left(), row.top(), row.width() - 68., h),
                        ("sound", &t.id),
                    )
                    .on_hover_text(format!("{} · Double-click to rename", t.name));
                    let p = ui.painter().with_clip_rect(row.intersect(ui.clip_rect()));
                    if active || hit.hovered() {
                        p.block(
                            row.shrink2(vec2(2., 2.)),
                            7,
                            if active {
                                blend(PANEL, tint, 0.115)
                            } else {
                                HEADER
                            },
                        );
                    }
                    if active {
                        p.block(rect(row.left() + 2., y - 14., 3., 28.), 1, tint);
                    }
                    let pos = pos2(30., y);
                    p.block(
                        Rect::from_center_size(pos, vec2(29., 29.)),
                        8,
                        blend(PANEL, tint, 0.13),
                    );
                    p.label(
                        pos,
                        Align2::CENTER_CENTER,
                        icon(i, t.instrument.is_some()),
                        18.,
                        tint,
                    );
                    let sub = if t.instrument.is_some() {
                        format!("{} notes", t.notes.len())
                    } else {
                        format!("{} clips", t.clips.len())
                    };
                    let name = p.with_clip_rect(rect(52., row.top(), w - 131., h));
                    name.bold(
                        pos2(54., y - 9.),
                        Align2::LEFT_CENTER,
                        &t.name,
                        14.,
                        if t.mute { QUIET } else { WHITE },
                    );
                    name.label(pos2(54., y + 10.), Align2::LEFT_CENTER, &sub, 12., QUIET);
                    self.switches(ui, t, pos2(w - 69., y - 10.), "sidebar");
                    if hit.clicked() {
                        self.track = i;
                        self.canvas.clear();
                        self.canvas.pick = timeline::Pick::Sound;
                    }
                    if hit.double_clicked() {
                        self.name = t.name.clone();
                        self.dialog = Dialog::Rename;
                    }
                }
            });
        });
        let t = &s.tracks[self.track];
        let tint = COLORS[self.track % COLORS.len()];
        p.rule(pos2(0., footer), pos2(w, footer), LINE);
        let y = footer + 23.;
        p.circle_filled(pos2(x + 5., y), 4., tint);
        p.with_clip_rect(rect(x + 16., y - 13., w - 72., 25.)).bold(
            pos2(x + 17., y - 1.),
            Align2::LEFT_CENTER,
            &t.name,
            15.,
            WHITE,
        );
        if tool(
            ui,
            pos2(w - 27., y),
            ph::EYE,
            "Show only this sound on the canvas",
            self.canvas.isolate,
        ) {
            self.canvas.isolate = !self.canvas.isolate;
        }
        for (i, (field, name)) in [("gain", "Level"), ("pan", "Pan")].into_iter().enumerate() {
            let y = y + 32. + (i as f32) * 34.;
            p.label(pos2(x, y), Align2::LEFT_CENTER, name, 13., QUIET);
            let v = self.fader(ui, t, rect(62., y - 7., w - 146., 14.), field, "side", tint);
            let value = if i == 0 {
                db(v)
            } else if v.abs() < 0.005 {
                "Center".into()
            } else {
                format!("{} {:.0}", if v < 0. { "L" } else { "R" }, v.abs() * 100.)
            };
            p.label(pos2(w - 16., y), Align2::RIGHT_CENTER, &value, 13., WHITE);
        }
        let y = y + 100.;
        if t.instrument.is_some() {
            let selected = self.canvas.notes(t);
            let v0 = selected.first().map_or(self.velocity, |n| n.velocity);
            let r = rect(79., y - 7., w - 140., 14.);
            let resp = ui
                .interact(r, Id::new("velocity"), Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
            let mut v = v0;
            if resp.dragged() || resp.drag_stopped() || resp.clicked() {
                if let Some(pt) = resp.interact_pointer_pos() {
                    v = (((pt.x - r.left()) / r.width() * 127.).round() as i32).clamp(1, 127);
                    let done = resp.drag_stopped() || resp.clicked();
                    if done {
                        self.velocity = v;
                    }
                    if !selected.is_empty() && !self.suppressed {
                        let mut items = selected;
                        for n in &mut items {
                            n.velocity = v;
                        }
                        self.note_gesture(s, &items, false, done);
                    }
                }
            }
            let xx = r.left() + r.width() * v as f32 / 127.;
            p.label(pos2(x, y), Align2::LEFT_CENTER, "Velocity", 13., QUIET);
            p.block(rect(r.left(), y - 1.5, r.width(), 3.), 2, rgb(0x46474f));
            p.block(rect(r.left(), y - 1.5, xx - r.left(), 3.), 2, tint);
            p.circle_filled(pos2(xx, y), 4., WHITE);
            p.label(
                pos2(w - 16., y),
                Align2::RIGHT_CENTER,
                &v.to_string(),
                13.,
                WHITE,
            );
        } else {
            p.label(pos2(x, y), Align2::LEFT_CENTER, "Audio source", 13., QUIET);
            p.bold(pos2(w - 16., y), Align2::RIGHT_CENTER, "WAV", 13., WHITE);
        }
        let y = r.bottom() - 25.;
        let state = if self.opening() {
            "Opening…"
        } else if self.upgrade.is_some() {
            "Awaiting approval"
        } else if self.gesture.is_some() {
            "Auditioning"
        } else if self.pending() {
            "Saving edits…"
        } else {
            &self.save_label
        };
        p.label(pos2(x, y), Align2::LEFT_CENTER, state, 13., QUIET);
    }
}
