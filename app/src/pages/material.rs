use super::*;
use std::collections::BTreeMap;

fn note_label(n: u8) -> String {
    style::note_name(i32::from(n))
}
fn label(name: &str) -> &str {
    name.split(" · ").next().unwrap_or(name)
}
#[derive(Clone, Copy, PartialEq)]
enum Intent {
    Insert,
    Selection,
    EraseOne,
}
impl Studio {
    fn change_hit(&mut self, d: &Pages, event: &str, note: Option<Hit>, intent: Intent) {
        if self.pages.occurrence.as_ref().is_some_and(|id| {
            d.playlist
                .placements
                .get(id)
                .is_none_or(|p| p.pattern != self.pages.pattern)
        }) {
            self.status = "That placement changed. Select a pattern or placement again.".into();
            return;
        }
        let placement = if self.pages.only_here {
            let Some(place) = self.pages.occurrence.as_deref() else {
                self.status = "Select the placement again before editing this hit.".into();
                return;
            };
            Some(place)
        } else {
            None
        };
        let result = if intent == Intent::Selection
            && event == self.pages.note
            && !self.pages.chord.is_empty()
        {
            let pattern = &d.playlist.patterns[&self.pages.pattern];
            let Some(old) = pattern.events.get(event) else {
                return;
            };
            let mut notes = BTreeMap::from([(event.to_owned(), note)]);
            for key in &self.pages.chord {
                let Some(mut n) = pattern.events.get(key).copied() else {
                    self.status = "Selection changed. Select the notes again.".into();
                    return;
                };
                if let Some(next) = note {
                    let tick = i128::from(n.tick) + i128::from(next.tick) - i128::from(old.tick);
                    let pitch = i16::from(n.pitch) + i16::from(next.pitch) - i16::from(old.pitch);
                    if !(0..i128::from(pattern.length)).contains(&tick)
                        || !(0..128).contains(&pitch)
                    {
                        self.status = "Move the whole selection inside the pattern.".into();
                        return;
                    }
                    n.tick = tick as u64;
                    n.pitch = pitch as u8;
                    if next.velocity != old.velocity {
                        n.velocity = next.velocity
                    }
                    if next.duration != old.duration {
                        n.duration = next.duration
                    }
                    if next.pan != old.pan {
                        n.pan = next.pan
                    }
                }
                notes.insert(key.clone(), note.map(|_| n));
            }
            d.playlist
                .selection_edits(&self.pages.pattern, placement, notes, &fresh_id())
        } else {
            d.playlist.hit_edits(
                &self.pages.pattern,
                event,
                placement,
                note,
                intent == Intent::Insert,
                &fresh_id(),
            )
        };
        match result {
            Ok(edits) if !edits.is_empty() => self.arrange(edits),
            Ok(_) => {}
            Err(err) => self.status = err.to_string(),
        }
    }
    pub(super) fn material_page(&mut self, ui: &mut Ui, s: &Song, d: &Pages) {
        if self.pages.replaced {
            ui.label("Placement changed. Select a placement or pattern again before editing.");
            return;
        }
        let list = &d.playlist;
        if let Some(clip) = s
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .find(|c| c.id == self.pages.audio)
        {
            self.audio_material(ui, s, clip);
            return;
        }
        let id = self.pages.pattern.clone();
        let Some(pattern) = list.patterns.get(&id) else {
            ui.label("Choose or create a pattern.");
            return;
        };
        let sampler = list.samplers.get(&pattern.instrument);
        let steps = sampler.is_some() && !self.pages.piano;
        let count = list.placements.values().filter(|p| p.pattern == id).count();
        let place = list.placements.get(&self.pages.place);
        let offset = place.map_or(0, |p| p.tick);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&pattern.name).size(18.).strong().color(id_color(&id)));
            ui.label(muted(format!("{count} linked placements")));
            if sampler.is_some() {
                let button = ui.selectable_label(steps, "Step Sequencer");
                self.pages.probe("sequencer", button.rect.center());
                if button.clicked() {
                    self.pages.piano = false;
                }
                let button = ui.selectable_label(!steps, "Piano Roll");
                self.pages.probe("piano", button.rect.center());
                if button.clicked() {
                    self.pages.piano = true;
                }
                if ui.button("+ Sound").on_hover_text("Load a WAV onto a new sampler pad").clicked() {
                    if let Some(pitch) = (36..=127).chain(0..36).find(|k| !sampler.unwrap().pads.contains_key(k)) {
                        if let Some(path) = rfd::FileDialog::new().add_filter("Wave audio", &["wav"]).pick_file() {
                            self.page_write(json!({"op":"load_pad","sampler":pattern.instrument,"pitch":pitch,"path":path}));
                        }
                    } else {
                        self.status = "All sampler pads are assigned.".into();
                    }
                }
            } else {
                ui.label("Piano Roll");
            }
            if count > 1 && place.is_some() && ui.button("Clone here").clicked() {
                self.page_write(json!({"op":"clone_pattern","placement":self.pages.place,"id":fresh_id()}));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let mut steps_per_pattern = pattern.length.div_ceil(STEP);
            let length = ui.add(
                DragValue::new(&mut steps_per_pattern)
                    .clamp_existing_to_range(false)
                    .range(1..=65536)
                    .prefix("Steps "),
            );
            if let Some(n) = released(&length, steps_per_pattern, self.pages.gesture_epoch) {
                self.arrange(vec![
                    json!({"path":["playlist","patterns",id,"length"],"value":n*STEP}),
                ]);
            }
            if let Some(row) = pattern.events.get(&self.pages.note) {
                let mut n = *row;
                let chord = ui.button("Chord").on_hover_text(
                    "Select notes starting together. Shift-click to include staggered notes.",
                );
                self.pages.probe("select-chord", chord.rect.center());
                if chord.clicked() {
                    self.pages.chord = pattern
                        .events
                        .iter()
                        .filter(|(k, v)| **k != self.pages.note && v.tick == row.tick)
                        .map(|(k, _)| k.clone())
                        .collect();
                }
                if ui.button("All notes").clicked() {
                    self.pages.chord = pattern
                        .events
                        .keys()
                        .filter(|k| **k != self.pages.note)
                        .cloned()
                        .collect();
                }
                if !self.pages.chord.is_empty() {
                    ui.label(format!("{} selected", self.pages.chord.len() + 1));
                }
                ui.label(RichText::new(note_label(n.pitch)).strong());
                if self.pages.occurrence.is_some() && count > 1 {
                    let local = ui.checkbox(&mut self.pages.only_here, "This hit only");
                    self.pages.probe("only-here", local.rect.center());
                }
                ui.label(muted("Tick"));
                let t = ui.add(DragValue::new(&mut n.tick).range(0..=pattern.length - 1));
                ui.label(muted("Velocity"));
                let v = ui.add(DragValue::new(&mut n.velocity).range(1..=127));
                self.pages.probe("velocity", v.rect.center());
                let l = if sampler.is_none() {
                    ui.label(muted("Length"));
                    Some(
                        ui.add(
                            DragValue::new(&mut n.duration)
                                .clamp_existing_to_range(false)
                                .range(1..=u64::MAX - n.tick),
                        ),
                    )
                } else {
                    None
                };
                ui.label(muted("Pan"));
                let pan = ui.add(DragValue::new(&mut n.pan).range(-100..=100));
                self.pages.probe("note-pan", pan.rect.center());
                let responses = [Some(&t), Some(&v), l.as_ref(), Some(&pan)];
                if let Some(n) = responses
                    .into_iter()
                    .flatten()
                    .find_map(|r| released(r, n, self.pages.gesture_epoch))
                    .filter(|n| row != n)
                {
                    self.change_hit(d, &self.pages.note.clone(), Some(n), Intent::Selection);
                }
                if ui
                    .button(if self.pages.chord.is_empty() {
                        "Delete hit"
                    } else {
                        "Delete selected notes"
                    })
                    .clicked()
                {
                    self.change_hit(d, &self.pages.note.clone(), None, Intent::Selection);
                }
            } else {
                ui.label(muted(if steps {
                    "Click to toggle a hit. Right-click to inspect its timing and velocity."
                } else {
                    "Click to draw or select. Drag to move. Right-click a note to remove it."
                }));
            }
        });
        let mut rows: Vec<_> = if let Some(sampler) = sampler {
            sampler.pads.keys().copied().collect()
        } else {
            (0..=127).collect()
        };
        if !steps {
            rows.reverse();
        }
        let row_h = if steps { 64. } else { 23. };
        let label_w = if steps { 118. } else { 80. };
        let length = pattern.length.div_ceil(STEP);
        let (bar, pulse) = (s.meter.bar() / STEP, s.meter.pulse() / STEP);
        let cell = ((ui.available_width() - label_w - 18.) / length as f32).max(if steps {
            24.
        } else {
            16.
        });
        let mut scroll = ScrollArea::both()
            .id_salt(("notes", &id, steps))
            .drag_to_scroll(false);
        if sampler.is_none() {
            let center = pattern.events.values().next().map_or(60, |n| n.pitch);
            let key = ui.id().with(("visited", &id));
            if !ui.data(|d| d.get_temp::<bool>(key).unwrap_or(false)) {
                scroll = scroll.vertical_scroll_offset(
                    ((127 - center) as f32 * row_h - ui.available_height() / 2.).max(0.),
                );
                ui.data_mut(|d| d.insert_temp(key, true));
            }
        }
        scroll.show(ui, |ui| {
            let (area, _) = ui.allocate_exact_size(
                vec2(
                    label_w + length as f32 * cell,
                    38. + row_h * rows.len() as f32,
                ),
                Sense::hover(),
            );
            let p = ui.painter().clone();
            let x = area.left() + label_w;
            let y = area.top() + 35.;
            let grid = rect(x, y, cell * length as f32, rows.len() as f32 * row_h);
            let mut cells = BTreeMap::new();
            for (key, n) in &pattern.events {
                cells.entry((n.pitch, n.tick / STEP)).or_insert((key, n));
            }
            let begin = ((ui.clip_rect().left() - x) / cell).floor().max(0.) as u64;
            let end = length.min(((ui.clip_rect().right() - x) / cell).ceil().max(0.) as u64 + 1);
            for step in begin..end {
                let at = x + step as f32 * cell;
                if cell >= 30. || step % pulse == 0 {
                    p.label(
                        pos2(at + 4., y - 18.),
                        Align2::LEFT_CENTER,
                        &if step % pulse == 0 {
                            num(offset + step * STEP, s.meter)
                        } else {
                            (1 + step % bar).to_string()
                        },
                        12.,
                        if step % pulse == 0 { WHITE } else { QUIET },
                    );
                }
            }
            for (i, &pitch) in rows.iter().enumerate() {
                let line = y + i as f32 * row_h;
                let r = rect(area.left(), line, area.width(), row_h - 1.);
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let black = matches!(pitch % 12, 1 | 3 | 6 | 8 | 10);
                p.block(r, 3, if black { rgb(0x1b1c21) } else { PANEL });
                let name = if let Some(sampler) = sampler {
                    let sound = label(&sampler.pads[&pitch].take);
                    if steps {
                        sound.to_owned()
                    } else {
                        format!("{} {sound}", note_label(pitch))
                    }
                } else {
                    note_label(pitch)
                };
                let tint = if steps {
                    COLORS[i % COLORS.len()]
                } else {
                    id_color(&id)
                };
                p.with_clip_rect(
                    rect(area.left(), line, label_w - 3., row_h).intersect(ui.clip_rect()),
                )
                .bold(
                    pos2(area.left() + 7., line + row_h * 0.5),
                    Align2::LEFT_CENTER,
                    &name,
                    13.,
                    tint,
                );
                for step in begin..end {
                    let cell_rect = rect(x + step as f32 * cell, line, cell, row_h);
                    if steps {
                        let r = cell_rect.shrink2(vec2(2., 7.));
                        let hit = ui.interact(
                            r,
                            self.pages.drag_id(ui, s, ("step", &id, pitch, step)),
                            Sense::click(),
                        );
                        let lit = cells.get(&(pitch, step));
                        self.pages.probe(&format!("pad-{pitch}-{step}"), r.center());
                        let base = if step / pulse % 2 == 0 {
                            rgb(0x3b3c44)
                        } else {
                            rgb(0x49424a)
                        };
                        let color = lit.map_or(base, |(_, n)| {
                            blend(base, tint, 0.3 + n.velocity as f32 / 182.)
                        });
                        p.block(
                            r,
                            5,
                            if hit.hovered() {
                                blend(color, WHITE, 0.2)
                            } else {
                                color
                            },
                        );
                        if let Some((key, n)) = lit {
                            if self.pages.note == **key || self.pages.chord.contains(*key) {
                                p.outline(r, 5, WHITE);
                            }
                            let at = r.left()
                                + 2.
                                + (r.width() - 4.) * (n.tick % STEP) as f32 / STEP as f32;
                            p.rule(pos2(at, r.bottom() - 11.), pos2(at, r.bottom() - 4.), DARK);
                            if hit.secondary_clicked() {
                                self.pages.chord.clear();
                                self.pages.note = (*key).clone();
                            }
                            if hit.clicked() {
                                self.change_hit(d, key, None, Intent::EraseOne);
                            }
                        } else if hit.clicked() {
                            self.draw_hit(d, pitch, step);
                        }
                    } else {
                        p.rule(
                            cell_rect.left_top(),
                            cell_rect.left_bottom(),
                            if step % pulse == 0 {
                                rgb(0x555866)
                            } else {
                                LINE
                            },
                        );
                    }
                }
            }
            if !steps {
                let blank = ui.interact(
                    grid,
                    self.pages.drag_id(ui, s, ("draw", &id)),
                    Sense::click(),
                );
                if blank.clicked() {
                    if let Some(at) = blank.interact_pointer_pos() {
                        if let Some(&pitch) = rows.get(((at.y - y) / row_h) as usize) {
                            let step = ((at.x - x) / cell) as u64;
                            if step < length {
                                self.draw_hit(d, pitch, step);
                            }
                        }
                    }
                }
                for (key, n) in &pattern.events {
                    let Some(row) = rows.iter().position(|pitch| *pitch == n.pitch) else {
                        continue;
                    };
                    let width = if sampler.is_some() {
                        n.duration.min(STEP)
                    } else {
                        n.duration
                    };
                    let r = rect(
                        x + n.tick as f32 * cell / STEP as f32,
                        y + row as f32 * row_h + 2.,
                        (width as f32 * cell / STEP as f32 - 2.).max(5.),
                        row_h - 4.,
                    );
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let hit = ui.interact(
                        r,
                        self.pages.drag_id(ui, s, ("hit", &id, key)),
                        Sense::click_and_drag(),
                    );
                    self.pages
                        .probe(&format!("hit-{key}"), r.intersect(ui.clip_rect()).center());
                    p.block(
                        r,
                        3,
                        blend(PANEL, id_color(&id), 0.4 + n.velocity as f32 / 215.),
                    );
                    if self.pages.note == *key || self.pages.chord.contains(key) || hit.hovered() {
                        p.outline(r, 3, WHITE);
                    }
                    if hit.clicked() {
                        if ui.input(|i| i.modifiers.shift)
                            && pattern.events.contains_key(&self.pages.note)
                        {
                            if self.pages.note != *key && !self.pages.chord.remove(key) {
                                self.pages.chord.insert(key.clone());
                            }
                        } else {
                            self.pages.chord.clear();
                            self.pages.note = key.clone();
                        }
                    }
                    if hit.secondary_clicked() {
                        self.change_hit(d, key, None, Intent::EraseOne);
                    }
                    if hit.dragged() {
                        p.outline(r.translate(displacement(&hit)), 3, WHITE);
                    }
                    if hit.drag_stopped() {
                        let delta = displacement(&hit);
                        let tick = n
                            .tick
                            .saturating_add_signed((delta.x * STEP as f32 / cell).round() as i64)
                            .min(pattern.length - 1);
                        let pitch = rows[(row as i32 + (delta.y / row_h).round() as i32)
                            .clamp(0, rows.len() as i32 - 1)
                            as usize];
                        if self.pages.note != *key {
                            if self.pages.chord.remove(key) {
                                self.pages.chord.insert(self.pages.note.clone());
                            } else {
                                self.pages.chord.clear();
                            }
                        }
                        self.pages.note = key.clone();
                        self.change_hit(d, key, Some(Hit { tick, pitch, ..*n }), Intent::Selection);
                    }
                }
            }
            if let Some(&[start, end]) = d.bounds.get(&self.pages.place) {
                if !(start..end).contains(&self.position) {
                    return;
                }
                // Philoop rounds a placement boundary to its nearest frame.
                // Pin that first frame to zero even for fractional beats.
                let step = if self.position == start {
                    0.
                } else if let Some(beat) = d.clock.display_beat(self.position) {
                    ((beat * philoop_music::playlist::PPQ as f64 - offset as f64) / STEP as f64)
                        .max(0.)
                } else {
                    return;
                };
                let at = x + step as f32 * cell;
                self.pages.probe("material-cursor", pos2(at, area.top()));
                p.rule(pos2(at, area.top()), pos2(at, grid.bottom()), ACCENT);
            }
        });
    }
    fn draw_hit(&mut self, d: &Pages, pitch: u8, step: u64) {
        let key = fresh_id();
        let event = Hit {
            pitch,
            tick: step * STEP,
            duration: STEP,
            velocity: 100,
            pan: 0,
        };
        self.pages.chord.clear();
        self.pages.note = key.clone();
        self.change_hit(d, &key, Some(event), Intent::Insert);
    }
    fn audio_material(&mut self, ui: &mut Ui, s: &Song, c: &bridge::Clip) {
        ui.heading(&c.name);
        ui.label(muted(format!(
            "{:.2} s · click the waveform to move the playhead",
            (c.end - c.start) as f64 / s.rate as f64
        )));
        let (r, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 180.), Sense::click());
        ui.painter().block(r, 4, PANEL);
        playlist::wave(ui.painter(), r, &c.wave, COLORS[2]);
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                self.seek_to(
                    s,
                    c.start + ((pos.x - r.left()) / r.width() * (c.end - c.start) as f32) as u64,
                );
            }
        }
        if (c.start..c.end).contains(&self.position) {
            let x =
                r.left() + r.width() * (self.position - c.start) as f32 / (c.end - c.start) as f32;
            ui.painter()
                .rule(pos2(x, r.top()), pos2(x, r.bottom()), WHITE);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Select clip").clicked() {
                self.set_range(Some([c.start, c.end]));
            }
            let inside = self.position > c.start && self.position < c.end;
            let offset = trim_offset(
                c.offset,
                self.position.saturating_sub(c.start),
                c.source_rate,
                s.rate,
            );
            if ui
                .add_enabled(
                    inside && c.speed == 1. && offset.is_some(),
                    Button::new("Trim left at cursor"),
                )
                .on_disabled_hover_text(
                    "Choose a whole source sample inside a clip playing at normal speed.",
                )
                .clicked()
            {
                self.arrange(vec![
                    json!({"path":["clips",c.id,"span"],"frames":[self.position,c.end]}),
                    json!({"path":["clips",c.id,"offset"],"value":offset}),
                ]);
            }
            if ui
                .add_enabled(inside, Button::new("Trim right at cursor"))
                .clicked()
            {
                self.arrange(vec![
                    json!({"path":["clips",c.id,"span"],"frames":[c.start,self.position]}),
                ]);
            }
        });
    }
}

fn trim_offset(offset: u64, elapsed: u64, source_rate: u64, rate: u64) -> Option<u64> {
    if source_rate == 0 || rate == 0 {
        return None;
    }
    let scaled = u128::from(elapsed) * u128::from(source_rate);
    if !scaled.is_multiple_of(u128::from(rate)) {
        return None;
    }
    offset.checked_add((scaled / u128::from(rate)).try_into().ok()?)
}

#[test]
fn trims_in_whole_source_samples() {
    assert_eq!(trim_offset(10, 48000, 24000, 48000), Some(24010));
    assert_eq!(trim_offset(10, 48001, 24000, 48000), None);
    assert_eq!(trim_offset(10, 48000, 96000, 48000), Some(96010));
    assert_eq!(trim_offset(u64::MAX, 1, 48000, 48000), None);
}
