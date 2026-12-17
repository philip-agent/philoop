use super::*;

const HEIGHT: f32 = 69.;
const LABEL: f32 = 76.;

pub(super) fn wave(p: &Painter, r: Rect, peaks: &[f32], color: Color32) {
    if peaks.is_empty() {
        return;
    }
    let width = (r.width() as usize).clamp(1, 2048);
    for i in 0..width {
        let a = i * peaks.len() / width;
        let b = ((i + 1) * peaks.len() / width).max(a + 1);
        let h = peaks[a..b].iter().copied().fold(0., f32::max) * r.height() * 0.48;
        let at = pos2(r.left() + i as f32 * r.width() / width as f32, r.center().y);
        p.rule(at - vec2(0., h), at + vec2(0., h), color);
    }
}

impl Studio {
    pub(super) fn playlist_page(&mut self, ui: &mut Ui, s: &Song, d: &Pages) {
        let list = &d.playlist;
        ui.horizontal_wrapped(|ui| {
            if ui.button("−").clicked() {
                self.pages.zoom = self.pages.zoom.saturating_sub(1);
            }
            if ui.button("+").clicked() {
                self.pages.zoom = (self.pages.zoom + 1).min(6);
            }
            if ui.button("Fit").clicked() {
                self.pages.zoom = 0;
            }
            ui.toggle_value(&mut self.pages.curve_only, "Curves only");
            if ui.button("Clear range").clicked() {
                self.set_range(None);
            }
            ui.add(
                TextEdit::singleline(&mut self.pages.marker)
                    .desired_width(100.)
                    .hint_text("Marker name"),
            );
            if ui
                .button("+ Marker")
                .on_hover_text("Place or move a marker to the playhead")
                .clicked()
                && !self.pages.marker.trim().is_empty()
            {
                let mut l = list.clone();
                l.markers
                    .insert(self.pages.marker.trim().into(), self.position);
                self.arrange(vec![l.edit()]);
                self.pages.marker.clear();
            }
        });
        ui.horizontal_wrapped(|ui| {
            if let Some(at) = list.placements.get(&self.pages.place) {
                let pat = &list.patterns[&at.pattern];
                ui.label(RichText::new(format!("{}  ·  {}", pat.name, num(at.tick, s.meter))).strong().color(id_color(&at.pattern)));
                if ui.button("Edit pattern").clicked() {
                    self.pages.page = Page::Material;
                }
                let clone = ui.button("Clone here");
                self.pages.probe("clone", clone.rect.center());
                if clone.on_hover_text("Make this occurrence independent before editing it").clicked() {
                    self.page_write(json!({"op":"clone_pattern","placement":self.pages.place,"id":fresh_id()}));
                }
                if ui.button("Clone with sound").on_hover_text("Give this repeat its own instrument, mixer and insert chain").clicked() {
                    self.page_write(json!({"op":"clone_pattern","placement":self.pages.place,"id":fresh_id(),"own_sound":true}));
                }
                let range=ui.button("Select range");
                self.pages.probe("select-range",range.rect.center());
                if range.clicked() {
                    self.set_range(Some(d.bounds[&self.pages.place]));
                }
                if ui.button("Remove").clicked() {
                    self.arrange(vec![json!({"path":["playlist","placements",self.pages.place]})]);
                }
            } else if !self.pages.audio.is_empty() {
                if ui.button("Edit audio").clicked() {
                    self.pages.page = Page::Material;
                }
                if !list.renders.values().any(|r| r.clip == self.pages.audio) && ui.button("Remove audio").clicked() {
                    let mut l = list.clone();
                    l.lanes.remove(&self.pages.audio);
                    self.arrange(vec![l.edit(), json!({"path":["clips",self.pages.audio]})]);
                }
            } else {
                ui.label(muted("Click a lane to place the selected pattern. Drag across the ruler to select a range."));
            }
        });
        let lanes = list
            .placements
            .values()
            .map(|p| p.lane)
            .chain(list.lanes.values().copied())
            .max()
            .map_or(6, |l| (l + 2).clamp(6, LANES));
        let total = if self.pages.curve_only {
            0.
        } else {
            lanes as f32 * HEIGHT
        };
        let curves = mix::curves(d);
        let height = 58.
            + total
            + if curves.is_empty() {
                38.
            } else {
                curves.len() as f32 * 91.
            };
        let width =
            (ui.available_width() - LABEL - 15.).max(160.) * 2_f32.powi(self.pages.zoom as i32);
        ScrollArea::both().id_salt("playlist_canvas").drag_to_scroll(false).show(ui, |ui| {
            let (sheet, _) = ui.allocate_exact_size(vec2(width + LABEL, height), Sense::hover());
            let p = ui.painter().clone();
            let x = sheet.left() + LABEL;
            let top = sheet.top();
            let y = top + 52.;
            let frame_x = |frame: u64| x + width * (frame as f64 / s.frames as f64) as f32;
            let at_frame = |at: f32| (((at - x) / width).clamp(0., 1.) as f64 * s.frames as f64).round() as u64;
            let at_tick = |at: f32| {
                let f = at_frame(at);
                let next = s.ticks.partition_point(|v| *v < f).min(s.ticks.len() - 1);
                let nearest = if next > 0 && f.saturating_sub(s.ticks[next - 1]) < s.ticks[next].saturating_sub(f) { next - 1 } else { next };
                nearest as u64 * STEP
            };
            let at_lane = |at: f32| (((at - y) / HEIGHT).floor() as u16).min(lanes - 1);
            p.block(sheet, 5, rgb(0x191a1f));
            let ruler = rect(x, top, width, 52.);
            p.block(ruler, 3, HEADER);
            p.bold(pos2(sheet.left() + 6., top + 34.), Align2::LEFT_CENTER, "BARS", 11., QUIET);
            let time = ui.interact(ruler, self.pages.drag_id(ui,s,"time"), Sense::click_and_drag());
            if time.clicked() {
                if let Some(at) = time.interact_pointer_pos() {
                    self.seek_to(s, at_frame(at.x));
                }
            }
            let mut selection = self.range;
            if time.dragged() || time.drag_stopped() {
                if let Some(at) = time.interact_pointer_pos() {
                    let a = at_frame(at.x - displacement(&time).x);
                    let b = at_frame(at.x);
                    if a != b {
                        selection=Some([a.min(b), a.max(b)]);
                        // Preview the drag locally and replace the active loop
                        // once, when the musician releases the ruler.
                        if time.drag_stopped() {
                            self.set_range(selection);
                        }
                    }
                }
            }
            if !self.pages.curve_only {
                let area = rect(x, y, width, total);
                for lane in 0..lanes {
                    let row = rect(sheet.left(), y + lane as f32 * HEIGHT, LABEL + width, HEIGHT - 1.);
                    p.block(row, 2, if lane % 2 == 0 { rgb(0x212226) } else { rgb(0x1c1d21) });
                    p.label(pos2(row.left() + 6., row.center().y), Align2::LEFT_CENTER, &format!("Lane {:02}", lane + 1), 13., QUIET);
                }
                let blank = ui.interact(area, self.pages.drag_id(ui,s,"empty"), Sense::click());
                if blank.clicked() && !self.pages.pattern.is_empty() {
                    if let Some(at) = blank.interact_pointer_pos() {
                        if let Some(pattern) = list.patterns.get(&self.pages.pattern) {
                            let tick = at_tick(at.x);
                            if tick.saturating_add(pattern.length) > (s.ticks.len() - 1) as u64 * STEP {
                                self.status = "The pattern extends beyond the end of the song.".into();
                            } else {
                                let id = fresh_id();
                                let place = Placement { pattern: self.pages.pattern.clone(), tick, lane: at_lane(at.y) };
                                self.arrange(vec![json!({"path":["playlist","placements",id],"value":place})]);
                            }
                        }
                    }
                }
                if let Some(at) = ui.ctx().pointer_hover_pos().filter(|at| area.contains(*at) && ui.clip_rect().contains(*at) && ui.is_enabled()) {
                    if let Some(file) = ui.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
                        self.page_write(json!({"op":"import","path":file,"start":at_frame(at.x),"lane":at_lane(at.y)}));
                    }
                }
            }
            // Sixteenth steps per bar and per counted pulse.
            let bar = (s.meter.bar() / STEP) as usize;
            let pulse = (s.meter.pulse() / STEP) as usize;
            let stride = (s.ticks.len() as f32 * 4. / width).ceil().max(1.) as usize;
            let label_every = (s.ticks.len() as f32 * 32. / (width * bar as f32)).ceil().max(1.) as usize;
            for (i, &frame) in s.ticks.iter().enumerate() {
                if frame >= s.frames {
                    break;
                }
                if i % stride != 0 && i % bar != 0 {
                    continue;
                }
                let at = frame_x(frame);
                #[cfg(test)]
                self.pages.probe(&format!("grid-{i}"),pos2(at,top+32.));
                #[cfg(test)]
                if i % bar == 0 {
                    self.pages.probe(&format!("bar-{}", 1 + i / bar), pos2(at, top + 32.));
                }
                if at < ui.clip_rect().left() - 32. || at > ui.clip_rect().right() {
                    continue;
                }
                p.rule(
                    pos2(at, y),
                    pos2(at, y + total),
                    if i % bar == 0 {
                        rgb(0x454650)
                    } else if i % pulse == 0 {
                        LINE
                    } else {
                        rgb(0x27282e)
                    },
                );
                if i % (bar * label_every) == 0 {
                    p.bold(pos2(at + 5., top + 35.), Align2::LEFT_CENTER, &(1 + i / bar).to_string(), 12., WHITE);
                }
            }
            for (name, &f) in &list.markers {
                let at = frame_x(f);
                let label = p.text(pos2(at + 4., top + 11.), Align2::LEFT_CENTER, name, strong(12.), COLORS[4]);
                p.rule(pos2(at, top), pos2(at, y + total), COLORS[4].gamma_multiply(0.6));
                let hit = ui.interact(label, self.pages.drag_id(ui,s,("marker", name)), Sense::click());
                if hit.clicked() {
                    self.seek_to(s, f);
                    self.pages.marker = name.clone();
                }
                if hit.secondary_clicked() {
                    self.arrange(vec![json!({"path":["playlist","markers",name]})]);
                }
                hit.on_hover_text("Jump to marker · right-click to remove");
            }
            if !self.pages.curve_only {
                for (id, place) in &list.placements {
                    let pattern = &list.patterns[&place.pattern];
                    let [start,end]=d.bounds[id].map(frame_x);
                    let r = rect(start + 1., y + place.lane as f32 * HEIGHT + 3., (end - start - 2.).max(3.), HEIGHT - 7.);
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let hit = ui.interact(r, self.pages.drag_id(ui,s,("place",id)), Sense::click_and_drag());
                    self.pages.probe(id, r.center());
                    let tint = id_color(&place.pattern);
                    let selected = self.pages.place == *id;
                    p.block(r, 4, blend(BG, tint, if selected { 0.42 } else { 0.21 }));
                    p.outline(r, 4, if selected || hit.hovered() { tint } else { blend(BG, tint, 0.45) });
                    let ink = p.with_clip_rect(r.shrink(2.).intersect(ui.clip_rect()));
                    ink.bold(r.min + vec2(6., 12.), Align2::LEFT_CENTER, &pattern.name, 13., tint);
                    let range = pattern.events.values().map(|n| n.pitch).fold((127u8, 0u8), |(a, b), v| (a.min(v), b.max(v)));
                    for &(a,b,pitch) in &d.miniatures[id] {
                        let left = frame_x(a);
                        let ty = (range.1 - pitch) as f32 / (range.1 - range.0).max(1) as f32;
                        let note = rect(left,r.top()+26.+26.*ty,(frame_x(b)-left-1.).max(2.),3.);
                        #[cfg(test)]
                        self.pages.probe(&format!("mini-{id}-{pitch}-{a}"),note.left_center());
                        ink.block(note, 1, tint);
                    }
                    if hit.clicked() || hit.double_clicked() {
                        self.select_pattern(s, d, &place.pattern, id);
                    }
                    if hit.double_clicked() {
                        self.pages.page = Page::Material;
                    }
                    if hit.dragged() {
                        p.outline(r.translate(displacement(&hit)), 4, WHITE);
                    }
                    if hit.drag_stopped() {
                        let delta = displacement(&hit);
                        let tick = if delta.x.abs() < 3. { place.tick } else { at_tick(start + delta.x) };
                        let moved = Placement {
                            pattern: place.pattern.clone(),
                            tick,
                            lane: at_lane(r.center().y + delta.y),
                        };
                        self.arrange(vec![json!({"path":["playlist","placements",id],"value":moved})]);
                    }
                }
                for (i, t) in s.tracks.iter().enumerate() {
                    for c in &t.clips {
                        let lane = list.lanes.get(&c.id).copied().unwrap_or(2);
                        let start = frame_x(c.start);
                        let r = rect(start + 1., y + lane as f32 * HEIGHT + 3., (frame_x(c.end) - start - 2.).max(3.), HEIGHT - 7.);
                        #[cfg(test)] self.pages.probe(&format!("clip-{}",c.id),r.center());
                        let hit = ui.interact(r, self.pages.drag_id(ui,s,("audio",&c.id)), Sense::click_and_drag());
                        let ink = p.with_clip_rect(r.intersect(ui.clip_rect()));
                        let color = COLORS[2];
                        p.block(r, 4, rgb(0x203f3a));
                        p.outline(r, 4, if self.pages.audio == c.id { WHITE } else { color });
                        wave(&ink, rect(r.left(), r.top() + 20., r.width(), r.height() - 21.), &c.wave, color);
                        ink.bold(r.min + vec2(6., 11.), Align2::LEFT_CENTER, c.name.split(" · ").next().unwrap_or("Audio"), 13., color);
                        if hit.clicked() || hit.double_clicked() {
                            self.choose_track(i);
                            self.pages.audio = c.id.clone();
                            self.pages.place.clear();
                            self.canvas.clip = Some(c.id.clone());
                            self.canvas.pick = timeline::Pick::Objects;
                        }
                        if hit.double_clicked() {
                            self.pages.page = Page::Material;
                        }
                        if hit.dragged() {
                            p.outline(r.translate(displacement(&hit)), 4, WHITE);
                        }
                        if hit.drag_stopped() {
                            let delta = displacement(&hit);
                            let a = if delta.x.abs() < 3. { c.start } else { at_frame(start + delta.x).min(s.frames - (c.end - c.start)) };
                            let mut l = list.clone();
                            l.lanes.insert(c.id.clone(), at_lane(r.center().y + delta.y));
                            let mut edits = vec![l.edit()];
                            if a != c.start {
                                edits.push(json!({"path":["clips",c.id,"span"],"frames":[a,a+(c.end-c.start)]}));
                            }
                            self.arrange(edits);
                        }
                    }
                }
            }
            let base = y + total;
            if curves.is_empty() {
                p.label(pos2(x, base + 19.), Align2::LEFT_CENTER, "Add a patch control in Graph to automate it here.", 13., QUIET);
            }
            for (idx, c) in curves.iter().enumerate() {
                self.curve_lane(ui, s, c, rect(x, base + idx as f32 * 91. + 3., width, 85.));
            }
            if let Some([a, b]) = selection {
                p.block(rect(frame_x(a), y, frame_x(b) - frame_x(a), height - 52.), 0, Color32::from_white_alpha(19));
            }
            if let Some(frame)=self.pages.agent_frame.filter(|_|self.pages.following){
                let x=frame_x(frame);
                p.rule(pos2(x,top+24.),pos2(x,sheet.bottom()),COLORS[2]);
            }
            let cursor = frame_x(self.position);
            p.rule(pos2(cursor, top + 24.), pos2(cursor, sheet.bottom()), ACCENT);
            p.circle_filled(pos2(cursor, top + 25.), 4., ACCENT);
        });
    }
}
