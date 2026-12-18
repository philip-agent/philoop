use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn note_label(n: u8) -> String {
    style::note_name(i32::from(n))
}
fn label(name: &str) -> &str {
    name.split(" · ").next().unwrap_or(name)
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Intent {
    Insert,
    Selection,
    EraseOne,
}
impl Studio {
    /// The placement an edit stays inside when "This hit only" is on. None
    /// means the edit cannot go ahead, and the status says why.
    pub(super) fn edit_scope(&mut self, d: &Pages) -> Option<Option<String>> {
        if self.pages.occurrence.as_ref().is_some_and(|id| {
            d.playlist
                .placements
                .get(id)
                .is_none_or(|p| p.pattern != self.pages.pattern)
        }) {
            self.status = "That MIDI clip changed. Select it again.".into();
            return None;
        }
        if !self.pages.only_here {
            return Some(None);
        }
        let place = self.pages.occurrence.clone();
        if place.is_none() {
            self.status = "Select the placement again before editing this hit.".into();
        }
        place.map(Some)
    }
    pub(super) fn change_hit(&mut self, d: &Pages, event: &str, note: Option<Hit>, intent: Intent) {
        let Some(placement) = self.edit_scope(d) else {
            return;
        };
        let placement = placement.as_deref();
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
                        self.status = "Move the whole selection inside the MIDI clip.".into();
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
    /// Change or remove several hits as one edit, such as every hit in a step.
    pub(super) fn change_hits(&mut self, d: &Pages, notes: BTreeMap<String, Option<Hit>>) {
        let Some(placement) = self.edit_scope(d) else {
            return;
        };
        let pattern = &self.pages.pattern;
        match d
            .playlist
            .selection_edits(pattern, placement.as_deref(), notes, &fresh_id())
        {
            Ok(edits) if !edits.is_empty() => self.arrange(edits),
            Ok(_) => {}
            Err(err) => self.status = err.to_string(),
        }
    }
    /// The Step Sequencer, Piano Roll or audio clip editor docked below the
    /// Playlist tracks. It follows the selected block.
    pub(super) fn dock_editor(&mut self, ui: &mut Ui, s: &Song, d: &Pages) {
        let dock = ui.max_rect();
        ui.painter().block(dock, 5, rgb(0x1c1d22));
        if self.pages.replaced {
            ui.label("That MIDI clip changed. Select it again before editing.");
            return;
        }
        let list = &d.playlist;
        if let Some((track, clip)) = s.tracks.iter().find_map(|t| {
            t.clips
                .iter()
                .find(|c| c.id == self.pages.audio)
                .map(|c| (t, c))
        }) {
            self.audio_editor(ui, s, clip, id_color(&track.id));
            return;
        }
        let id = self.pages.pattern.clone();
        let Some(pattern) = list.patterns.get(&id) else {
            ui.label(muted(
                "Select a MIDI clip or audio clip on a track to edit it here. Click an empty spot on an instrument track to start a MIDI clip.",
            ));
            return;
        };
        // The clip's track plays its notes. On a sampler track the Step
        // Sequencer shows its pads, like a drum rack.
        let count = list.placements.values().filter(|p| p.pattern == id).count();
        let track = Some(pattern.track.as_str());
        let kit = list.samplers.iter().find(|(_, s)| s.track == pattern.track);
        let sampler = kit.map(|(_, s)| s);
        let steps = sampler.is_some() && !self.pages.piano;
        let place = list
            .placements
            .get(&self.pages.place)
            .filter(|p| p.pattern == id);
        // Like a clip in the Playlist, the notes take the color of their track.
        let color = id_color(&pattern.track);
        let home = s
            .tracks
            .iter()
            .find(|row| row.id == pattern.track)
            .map_or("", |t| t.name.as_str());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&pattern.name).size(18.).strong().color(color));
            ui.label(muted(if count == 0 {
                format!("{home} · no copies yet · click a free spot on {home} to place it")
            } else {
                home.to_owned()
            }));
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
                            self.page_write(json!({"op":"load_pad","sampler":kit.map(|(id, _)| id),"pitch":pitch,"path":path}));
                        }
                    } else {
                        self.status = "All sampler pads are assigned.".into();
                    }
                }
            } else {
                ui.label("Piano Roll");
            }
        });
        // One line that keeps its height whatever is selected, so the notes
        // never move under the pointer. Whatever does not fit is cut off.
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
        let mut tools = sub(ui, line, "dock-tools");
        tools.horizontal(|ui| {
            if !steps {
                // FL Studio's magnet menu. Line follows the zoom.
                ui.label(muted("Snap"));
                let snap = ComboBox::from_id_salt("roll-snap")
                    .selected_text(self.pages.snap.name())
                    .width(84.)
                    .show_ui(ui, |ui| {
                        for choice in roll::Snap::ALL {
                            ui.selectable_value(&mut self.pages.snap, choice, choice.name());
                        }
                    });
                self.pages.probe("snap", snap.response.rect.center());
            }
            // The clip holds every note, and every copy ends inside the song.
            let song_ticks = (s.ticks.len() - 1) as u64 * STEP;
            let least = pattern
                .events
                .values()
                .map(|n| n.tick / STEP + 1)
                .max()
                .unwrap_or(1);
            let most = list
                .placements
                .values()
                .filter(|p| p.pattern == id)
                .map(|p| song_ticks.saturating_sub(p.tick) / STEP)
                .min()
                .unwrap_or(65536)
                .max(least);
            let mut steps_per_pattern = pattern.length.div_ceil(STEP);
            let length = ui
                .add(
                    DragValue::new(&mut steps_per_pattern)
                        .clamp_existing_to_range(false)
                        .range(least..=most)
                        .prefix("Steps "),
                )
                .on_hover_text(
                    "The clip's length. It holds every note, and every copy ends inside the song.",
                );
            self.pages.probe("clip-steps", length.rect.center());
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
                        "Delete notes"
                    })
                    .clicked()
                {
                    self.change_hit(d, &self.pages.note.clone(), None, Intent::Selection);
                }
            } else {
                ui.add(
                    Label::new(muted(if steps {
                        "Click a step to add or clear it. Drag a hit up or down to change its velocity. Right-click it for its timing and pan."
                    } else {
                        "Click to add a note, drag it or its ends · Right-click or right-drag to remove · Ctrl+drag to select · Drag in Velocity"
                    }))
                    .truncate(),
                );
            }
        });
        if !steps {
            let offset = place.map(|p| p.tick);
            let open = roll::Open {
                id: &id,
                pattern,
                track,
                sampler,
                color,
                offset,
                dock,
            };
            self.piano_roll(ui, s, d, open);
            return;
        }
        // A row for every pad and for every other note the clip plays, so
        // the Step Sequencer shows the same notes as the Piano Roll.
        let rows: Vec<u8> = sampler
            .iter()
            .flat_map(|kit| kit.pads.keys().copied())
            .chain(pattern.events.values().map(|n| n.pitch))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let (row_h, label_w) = (64., 118.);
        let length = pattern.length.div_ceil(STEP);
        let (bar, pulse) = (s.meter.bar() / STEP, s.meter.pulse() / STEP);
        let cell = ((ui.available_width() - label_w - 18.) / length as f32).max(24.);
        let scroll = ScrollArea::both()
            .id_salt(("notes", &id, steps))
            .drag_to_scroll(false);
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
            // Each hit belongs to its nearest step, so a hit nudged up to half
            // a step early or late stays on its beat, as in Logic's Step
            // Sequencer. A step can hold several hits, such as a flam.
            let mut cells: BTreeMap<(u8, u64), Vec<(&String, &Hit)>> = BTreeMap::new();
            for (key, n) in &pattern.events {
                let step = ((n.tick + STEP / 2) / STEP).min(length - 1);
                cells.entry((n.pitch, step)).or_default().push((key, n));
            }
            for hits in cells.values_mut() {
                hits.sort_by_key(|(_, n)| n.tick);
            }
            let begin = ((ui.clip_rect().left() - x) / cell).floor().max(0.) as u64;
            let end = length.min(((ui.clip_rect().right() - x) / cell).ceil().max(0.) as u64 + 1);
            for step in begin..end {
                let at = x + step as f32 * cell;
                if cell >= 30. || step % pulse == 0 {
                    p.label(
                        pos2(at + 4., y - 18.),
                        Align2::LEFT_CENTER,
                        // The clip counts from its own first bar, whichever
                        // copy is selected, as FL Studio's pattern does.
                        &if step % pulse == 0 {
                            num(step * STEP, s.meter)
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
                let name = match sampler.and_then(|s| s.pads.get(&pitch)) {
                    Some(pad) => label(&pad.take).to_owned(),
                    None => format!("{} · no pad", note_label(pitch)),
                };
                // On a sampler track a note without a pad makes no sound.
                let silent = sampler.is_some_and(|s| !s.pads.contains_key(&pitch));
                let tint = if silent {
                    QUIET
                } else {
                    COLORS[i % COLORS.len()]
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
                    {
                        let r = cell_rect.shrink2(vec2(2., 7.));
                        let hit = ui.interact(
                            r,
                            self.pages.drag_id(ui, s, ("step", &id, pitch, step)),
                            Sense::click_and_drag(),
                        );
                        self.pages.probe(&format!("pad-{pitch}-{step}"), r.center());
                        let base = if step / pulse % 2 == 0 {
                            rgb(0x3b3c44)
                        } else {
                            rgb(0x49424a)
                        };
                        p.block(
                            r,
                            5,
                            if hit.hovered() {
                                blend(base, WHITE, 0.12)
                            } else {
                                base
                            },
                        );
                        let hits = cells.get(&(pitch, step)).map_or(&[][..], Vec::as_slice);
                        let Some((first, _)) = hits.first() else {
                            if hit.clicked() {
                                self.draw_hit(d, pitch, step);
                            }
                            continue;
                        };
                        // Drag a hit up or down to change its velocity, as in
                        // Logic. Every hit in the step moves by the same amount.
                        let lift = if hit.dragged() || hit.drag_stopped() {
                            -displacement(&hit).y.round() as i16
                        } else {
                            0
                        };
                        let velocity = |n: &Hit| (i16::from(n.velocity) + lift).clamp(1, 127) as u8;
                        // A lit step fills higher and brighter for a louder hit.
                        let loudest = hits.iter().map(|(_, n)| velocity(n)).max().unwrap_or(1);
                        let fill = r.height() * f32::from(loudest) / 127.;
                        p.block(r, 5, blend(base, tint, 0.3));
                        p.block(
                            Rect::from_min_max(pos2(r.left(), r.bottom() - fill), r.max),
                            5,
                            blend(base, tint, 0.85),
                        );
                        if lift != 0 {
                            p.bold(
                                r.center(),
                                Align2::CENTER_CENTER,
                                &loudest.to_string(),
                                13.,
                                WHITE,
                            );
                        }
                        // A tick marks a hit nudged off its step, and each hit
                        // of a flam, early to the left of center, late to the right.
                        for (_key, n) in hits {
                            let nudge = n.tick as f32 - (step * STEP) as f32;
                            let at = r.center().x + (r.width() - 6.) * nudge / STEP as f32;
                            if nudge != 0. || hits.len() > 1 {
                                p.rule(pos2(at, r.top() + 3.), pos2(at, r.top() + 12.), WHITE);
                            }
                            #[cfg(test)]
                            self.pages
                                .probe(&format!("step-hit-{_key}"), pos2(at, r.top() + 7.));
                        }
                        if hits.iter().any(|(key, _)| {
                            self.pages.note == **key || self.pages.chord.contains(*key)
                        }) {
                            p.outline(r, 5, WHITE);
                        }
                        if hit.secondary_clicked() {
                            // Right-click selects every hit in the step for the
                            // timing, velocity and pan controls above.
                            self.pages.note = (*first).clone();
                            self.pages.chord =
                                hits[1..].iter().map(|(key, _)| (*key).clone()).collect();
                        }
                        if hit.clicked() {
                            // A click clears the step, flam and all, as one edit.
                            let clear =
                                hits.iter().map(|(key, _)| ((*key).clone(), None)).collect();
                            self.change_hits(d, clear);
                        }
                        if hit.drag_stopped() && lift != 0 {
                            let louder = hits
                                .iter()
                                .map(|(key, n)| {
                                    (
                                        (*key).clone(),
                                        Some(Hit {
                                            velocity: velocity(n),
                                            ..**n
                                        }),
                                    )
                                })
                                .collect();
                            self.change_hits(d, louder);
                        }
                    }
                }
            }
            // The playhead, while any copy of the clip plays.
            if let Some(tick) = self.editor_playhead(d, &id) {
                let at = x + (tick / STEP as f64) as f32 * cell;
                self.pages.probe("editor-cursor", pos2(at, area.top()));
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
    fn audio_editor(&mut self, ui: &mut Ui, s: &Song, c: &bridge::Clip, color: Color32) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&c.name).size(18.).strong().color(color));
            ui.label(muted(format!(
                "{:.2} s · click the waveform to move the playhead",
                (c.end - c.start) as f64 / s.rate as f64
            )));
        });
        // Keep the trim buttons above the waveform, so a short dock still shows them.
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
        let height = (ui.available_height() - 6.).clamp(48., 220.);
        let (r, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        ui.painter().block(r, 4, PANEL);
        playlist::wave(ui.painter(), r, &c.wave, color);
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
