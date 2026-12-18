//! Track-based arrangement with MIDI clips. Each row is a mixer track. Each
//! MIDI clip belongs to one track, whose instrument or sampler plays it, and
//! an audio clip plays through the track it sits on. A right-click clones a
//! MIDI clip onto another track or moves it there. The Step Sequencer and
//! Piano Roll dock below the tracks, like a DAW's bottom editor.
use super::*;

/// The height of every track's row.
const HEIGHT: f32 = 54.;
/// The fixed track header column, like a DAW's track list.
const LABEL: f32 = 156.;
const RULER: f32 = 46.;
/// Space below the last track. Dropping audio there starts a new track.
const DROP: f32 = 40.;
const CURVE: f32 = 91.;
/// The handle between the tracks and the docked editor.
const SPLIT: f32 = 10.;
const DOCK_MIN: f32 = 150.;
const TRACKS_MIN: f32 = 150.;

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

/// A track's row on the Playlist with the blocks that play through it, in
/// time order. Like FL Studio, blocks that overlap share the row, so a track
/// never changes height. The later block draws over the earlier one.
struct TrackRow<'a> {
    index: usize,
    track: &'a bridge::Track,
    top: f32,
    places: Vec<&'a str>,
    clips: Vec<&'a bridge::Clip>,
}

fn track_rows<'a>(s: &'a Song, d: &'a Pages) -> Vec<TrackRow<'a>> {
    s.tracks
        .iter()
        .enumerate()
        .map(|(index, track)| {
            let mut places: Vec<&str> = d
                .playlist
                .placements
                .iter()
                .filter(|(_, p)| clip_track(d, &p.pattern) == Some(track.id.as_str()))
                .map(|(id, _)| id.as_str())
                .collect();
            places.sort_by_key(|id| d.bounds[*id]);
            let mut clips: Vec<&bridge::Clip> = track.clips.iter().collect();
            clips.sort_by_key(|c| (c.start, c.end));
            TrackRow {
                index,
                track,
                top: index as f32 * HEIGHT,
                places,
                clips,
            }
        })
        .collect()
}

/// Bring the selected block to the top of its overlaps, like FL Studio's
/// focused clip, so it stays visible and easy to grab.
fn on_top<T: Copy>(rows: &[T], selected: impl Fn(T) -> bool) -> Vec<T> {
    let (mut rest, top): (Vec<T>, Vec<T>) = rows.iter().copied().partition(|b| !selected(*b));
    rest.extend(top);
    rest
}

/// What plays a track, in the musician's words.
fn kind(d: &Pages, t: &bridge::Track) -> &'static str {
    if d.playlist.renders.contains_key(&t.id) {
        "Rendered"
    } else if d.playlist.samplers.values().any(|s| s.track == t.id) {
        "Sampler"
    } else if t.instruments.is_empty() {
        "Audio"
    } else {
        "Instrument"
    }
}

/// A small toggle in the fixed track column. It paints and responds only
/// inside that column, even while the tracks scroll beneath it.
fn chip(ui: &Ui, p: &Painter, id: Id, r: Rect, text: &str, on: bool, tint: Color32) -> Response {
    let response = ui.interact(r.intersect(p.clip_rect()), id, Sense::click());
    p.block(
        r,
        4,
        if on {
            tint
        } else if response.hovered() {
            LINE
        } else {
            rgb(0x303137)
        },
    );
    p.bold(
        r.center(),
        Align2::CENTER_CENTER,
        text,
        11.,
        if on { DARK } else { WHITE },
    );
    response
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
            if ui
                .button("Clear range")
                .on_hover_text("Or double-click the ruler")
                .clicked()
            {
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
            // The song ends on the bar line after its last note or clip.
            // Releases and echoes ring on after it, and Export keeps them.
            let bars = s.grid.index(s.frames).div_ceil(s.meter.bar() / STEP);
            ui.label(muted(format!("{bars} bars")))
                .on_hover_text("Place anything after the End to make the song longer");
            let editor = ui
                .selectable_label(!self.pages.dock_hidden, "Editor")
                .on_hover_text("Show the Step Sequencer and Piano Roll below the tracks");
            self.pages.probe("editor-toggle", editor.rect.center());
            if editor.clicked() {
                self.pages.dock_hidden = !self.pages.dock_hidden;
            }
        });
        ui.horizontal_wrapped(|ui| {
            if let Some(at) = list.placements.get(&self.pages.place) {
                let pat = &list.patterns[&at.pattern];
                let home = s
                    .tracks
                    .iter()
                    .find(|row| row.id == pat.track)
                    .map_or("", |t| t.name.as_str());
                ui.label(
                    RichText::new(format!("{}  ·  {home}  ·  {}", pat.name, num(at.tick, s.meter)))
                        .strong()
                        .color(id_color(&pat.track)),
                );
                let clone = ui.button("Clone here");
                self.pages.probe("clone", clone.rect.center());
                if clone.on_hover_text("Give this copy its own notes before editing it").clicked() {
                    self.page_write(json!({"op":"clone_pattern","placement":self.pages.place,"id":fresh_id()}));
                }
                if ui
                    .button("Clone with sound")
                    .on_hover_text("Give this copy its own notes and its own track with a copy of the instrument, mixer and inserts")
                    .clicked()
                {
                    self.page_write(json!({"op":"clone_pattern","placement":self.pages.place,"id":fresh_id(),"own_sound":true}));
                }
                let range = ui
                    .button("Select range")
                    .on_hover_text("Play these bars of the song. This lets go of the clip.");
                self.pages.probe("select-range", range.rect.center());
                if range.clicked() {
                    let bars = d.bounds[&self.pages.place];
                    self.unfocus();
                    self.set_range(Some(bars));
                }
                if ui.button("Remove").clicked() {
                    self.arrange(vec![json!({"path":["playlist","placements",self.pages.place]})]);
                }
            } else if !self.pages.audio.is_empty() {
                if !list.renders.values().any(|r| r.clip == self.pages.audio)
                    && ui.button("Remove audio").clicked()
                {
                    self.arrange(vec![json!({"path":["clips",self.pages.audio]})]);
                }
            } else {
                // A click on an empty spot of the focused clip's track repeats
                // it there. Anywhere else it starts a new clip.
                let paint = if list.patterns.contains_key(&self.pages.pattern) {
                    "repeat the selected MIDI clip on its track"
                } else {
                    "start a MIDI clip"
                };
                // One line, like the selection bar it replaces, so the tracks
                // never shift under the pointer.
                ui.add(
                    Label::new(muted(format!(
                        "Click a clip to edit it below, again to let go · Click an empty spot to {paint} · Right-click a clip to clone, move or delete it · Click or drag the ruler to move the playhead, and Ctrl+drag it to select a range"
                    )))
                    .truncate(),
                );
            }
        });
        let rest = ui.available_rect_before_wrap();
        let shown = !self.pages.dock_hidden;
        let most = (rest.height() - TRACKS_MIN - SPLIT).max(DOCK_MIN);
        let dock = if !shown {
            0.
        } else if self.pages.dock > 0. {
            self.pages.dock.clamp(DOCK_MIN, most)
        } else {
            (rest.height() * 0.46).round().clamp(DOCK_MIN, most)
        };
        let tracks = rect(
            rest.left(),
            rest.top(),
            rest.width(),
            rest.height() - if shown { dock + SPLIT } else { 0. },
        );
        let mut area = sub(ui, tracks, "arrangement");
        self.arrangement(&mut area, s, d);
        if !shown {
            return;
        }
        let bar = rect(rest.left(), tracks.bottom(), rest.width(), SPLIT);
        let handle = ui
            .interact(bar, ui.id().with("dock-split"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::ResizeVertical)
            .on_hover_text("Drag to resize the editor. Double-click to reset it.");
        self.pages.probe("dock-split", bar.center());
        if handle.dragged() {
            self.pages.dock = (dock - handle.drag_delta().y).clamp(DOCK_MIN, most);
        }
        if handle.double_clicked() {
            self.pages.dock = 0.;
        }
        let p = ui.painter();
        let active = handle.hovered() || handle.dragged();
        p.rule(
            pos2(bar.left(), bar.center().y),
            pos2(bar.right(), bar.center().y),
            if active { QUIET } else { LINE },
        );
        p.block(
            Rect::from_center_size(bar.center(), vec2(36., 3.)),
            1,
            if active { WHITE } else { QUIET },
        );
        let mut panel = sub(
            ui,
            rect(rest.left(), bar.bottom(), rest.width(), dock),
            "dock",
        );
        self.dock_editor(&mut panel, s, d);
    }

    // A copy moves in time on its MIDI clip's track. After the End it makes
    // the song longer.
    fn move_block(&mut self, d: &Pages, id: &str, tick: u64) {
        if tick == d.playlist.placements[id].tick {
            return;
        }
        self.page_write(json!({"op":"move_placement","placement":id,"tick":tick}));
    }

    // Check against the shown score first, so a track that can't play the
    // MIDI clip explains why instead of failing the save.
    fn send_clip(&mut self, d: &Pages, cmd: Value) -> bool {
        match philoop::ArrangementEdit::plan(&d.score, &d.clock, &cmd) {
            Ok(_) => {
                self.page_write(cmd);
                true
            }
            Err(e) => {
                self.status = format!("{e:#}");
                false
            }
        }
    }

    /// A MIDI clip's right-click menu. Clone to puts a copy with its own
    /// notes on another track at the same time. Move to takes the clip, with
    /// every linked copy, to another track. Delete removes this copy.
    fn clip_menu(&mut self, ui: &mut Ui, s: &Song, d: &Pages, id: &str) {
        let list = &d.playlist;
        let Some((key, pattern)) = list
            .placements
            .get(id)
            .and_then(|p| list.patterns.get_key_value(&p.pattern))
        else {
            return;
        };
        let copies = list
            .placements
            .values()
            .filter(|p| p.pattern == *key)
            .count();
        // Tracks with an instrument or sampler that could play it instead.
        let others: Vec<&bridge::Track> = s
            .tracks
            .iter()
            .filter(|t| t.id != pattern.track && list.voices(&d.score, &t.id).is_ok())
            .collect();
        let none = |ui: &mut Ui| {
            if others.is_empty() {
                ui.label(muted("No other instrument or sampler track"));
            }
        };
        let clone = ui.menu_button("Clone to", |ui| {
            none(ui);
            for t in &others {
                let item = ui.button(&t.name);
                self.pages
                    .probe(&format!("clone-to-{}", t.id), item.rect.center());
                if item.clicked() {
                    let new = fresh_id();
                    let cmd = json!({"op":"clone_to_track","placement":id,"track":t.id,"id":new});
                    if self.send_clip(d, cmd) {
                        // The clone opens in the editor once it arrives.
                        self.pages.new_pattern = Some((new.clone(), new));
                    }
                    ui.close_menu();
                }
            }
        });
        self.pages.probe("menu-clone", clone.response.rect.center());
        clone
            .response
            .on_hover_text("A copy with its own notes on another track, at the same time");
        let title = if copies > 1 {
            format!("Move all {copies} copies to")
        } else {
            "Move to".to_owned()
        };
        let moved = ui.menu_button(title, |ui| {
            none(ui);
            for t in &others {
                let item = ui.button(&t.name);
                self.pages
                    .probe(&format!("move-to-{}", t.id), item.rect.center());
                if item.clicked() {
                    let cmd = json!({"op":"move_pattern","pattern":key,"track":t.id});
                    // The selection follows the clip to the track that now plays it.
                    if self.send_clip(d, cmd) {
                        if let Some(i) = s.tracks.iter().position(|row| row.id == t.id) {
                            self.choose_track(i);
                        }
                    }
                    ui.close_menu();
                }
            }
        });
        self.pages.probe("menu-move", moved.response.rect.center());
        moved.response.on_hover_text(
            "Its track's instrument or sampler plays it there. Linked copies keep sharing notes.",
        );
        ui.separator();
        let delete = ui.button("Delete");
        self.pages.probe("menu-delete", delete.rect.center());
        if delete.clicked() {
            self.arrange(vec![json!({"path":["playlist","placements",id]})]);
            ui.close_menu();
        }
    }

    fn arrangement(&mut self, ui: &mut Ui, s: &Song, d: &Pages) {
        let list = &d.playlist;
        let rows = track_rows(s, d);
        // The MIDI clip open in the docked editor.
        let focus = Some(self.pages.pattern.clone())
            .filter(|id| self.pages.audio.is_empty() && list.patterns.contains_key(id));
        let tracks = if self.pages.curve_only {
            0.
        } else {
            rows.len() as f32 * HEIGHT + DROP
        };
        let curves = mix::curves(d);
        let height = RULER
            + tracks
            + if curves.is_empty() {
                38.
            } else {
                curves.len() as f32 * CURVE
            };
        // Fit shows the song and eight empty bars. Scrolling right keeps
        // adding empty bars, so anything can go anywhere.
        let fit =
            (ui.available_width() - LABEL - 15.).max(160.) * 2_f32.powi(self.pages.zoom as i32);
        let scale = f64::from(fit) / s.room as f64;
        let ahead = s
            .grid
            .frame(s.grid.index(self.position) + s.meter.bar() / STEP);
        let extent = s.room.max(self.pages.reach).max(ahead).min(s.horizon);
        self.pages.extent = extent;
        let width = (extent as f64 * scale) as f32;
        // Sixteenth steps per bar and per counted pulse.
        let bar = (s.meter.bar() / STEP) as usize;
        let pulse = (s.meter.pulse() / STEP) as usize;
        // Like FL Studio's default snap to the visible grid, blocks land on
        // sixteenths once they are wide enough to aim at, else on beats or bars.
        // A little sideways wobble while dragging then leaves the time alone.
        let step_px = fit / s.grid.index(s.room).max(1) as f32;
        let snap = [1, pulse, bar]
            .into_iter()
            .find(|n| *n as f32 * step_px >= 12.)
            .unwrap_or(bar);
        let scroll = ScrollArea::both()
            .id_salt("playlist_canvas")
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(ui, |ui| {
            let (sheet, _) = ui.allocate_exact_size(vec2(width + LABEL, height), Sense::hover());
            // The track column and the ruler stay in view while the tracks
            // scroll beneath them, like the track list of a DAW.
            let view = ui.clip_rect();
            let left = sheet.left().max(view.left());
            let top = sheet.top().max(view.top());
            let x = sheet.left() + LABEL;
            let y = sheet.top() + RULER;
            let body = Rect::from_min_max(pos2(left + LABEL, top + RULER), view.max);
            let ruler = Rect::from_min_max(pos2(left + LABEL, top), pos2(view.right(), top + RULER));
            let heads = Rect::from_min_max(pos2(left, top + RULER), pos2(left + LABEL, view.bottom()));
            let p = ui.painter().with_clip_rect(body);
            let rp = ui.painter().with_clip_rect(ruler);
            let hp = ui.painter().with_clip_rect(heads);
            let frame_x = |frame: u64| x + (frame as f64 * scale) as f32;
            let at_frame = |at: f32| ((f64::from(at - x) / scale).max(0.).round() as u64).min(extent);
            // Round once, from the exact position between grid lines, so a
            // small wobble never tips a clip into the next beat.
            let at_tick = |at: f32| {
                let f = at_frame(at);
                let i = s.grid.index(f);
                let [a, b] = [s.grid.frame(i), s.grid.frame(i + 1)];
                let steps = i as f64 + (f - a) as f64 / (b - a).max(1) as f64;
                (steps / snap as f64).round() as u64 * snap as u64 * STEP
            };
            // The step under the pointer, for a block that starts there.
            let under = |at: f32| s.grid.index(at_frame(at)) * STEP;
            let row_at = |at: f32| {
                rows
                    .iter()
                    .position(|l| at - y >= l.top && at - y < l.top + HEIGHT)
            };
            p.block(body, 0, rgb(0x191a1f));
            rp.block(ruler, 0, HEADER);
            let time = ui.interact(ruler, self.pages.drag_id(ui,s,"time"), Sense::click_and_drag());
            // Like FL Studio: click or drag the ruler to move the playhead,
            // Ctrl+drag it to select a range, and double-click or Ctrl+click
            // it to clear the range. Other clicks keep the range. The ruler
            // belongs to the song, so it lets go of the open clip.
            let ctrl = ui.input(|i| i.modifiers.command);
            // A click just before a double-click makes egui count three.
            if time.double_clicked() || time.triple_clicked() || (time.clicked() && ctrl) {
                if self.open_clip().is_some() {
                    self.unfocus();
                }
                self.release_range();
            } else if time.clicked() {
                if let Some(at) = time.interact_pointer_pos() {
                    self.cue_at(s, at_frame(at.x));
                }
            }
            if time.drag_started() {
                self.pages.selecting = ctrl;
            }
            let mut selection = self.range;
            if time.dragged() || time.drag_stopped() {
                if let Some(at) = time.interact_pointer_pos() {
                    if self.pages.selecting {
                        // A range can reach into the tail and the empty bars.
                        let a = at_frame(at.x - displacement(&time).x);
                        let b = at_frame(at.x);
                        if a != b {
                            selection=Some([a.min(b), a.max(b)]);
                            // Preview the drag locally and replace the active
                            // loop once, when the musician releases the ruler.
                            // Space then plays the range.
                            if time.drag_stopped() {
                                if self.open_clip().is_some() {
                                    self.unfocus();
                                }
                                self.set_range(selection);
                            }
                        }
                    } else if time.drag_stopped() {
                        self.cue_at(s, at_frame(at.x));
                    } else if !self.playing {
                        self.position = self.in_range(at_frame(at.x));
                    }
                }
            }
            if !self.pages.curve_only {
                for row in &rows {
                    let band = rect(x, y + row.top, width, HEIGHT - 1.);
                    p.block(
                        band,
                        2,
                        if self.track == row.index {
                            rgb(0x26272d)
                        } else if row.index % 2 == 0 {
                            rgb(0x212226)
                        } else {
                            rgb(0x1c1d21)
                        },
                    );
                    let open = band.intersect(body);
                    if !open.is_positive() {
                        continue;
                    }
                    let hit = ui.interact(open, self.pages.drag_id(ui, s, ("row", &row.track.id)), Sense::click());
                    let Some(at) = hit.interact_pointer_pos() else {
                        continue;
                    };
                    // Like FL Studio's draw tool, a click paints the selected MIDI
                    // clip on its own track. Anywhere else it starts a new one
                    // that the track's instrument plays. The new block shows at
                    // once, so a double-click opens it.
                    if !hit.clicked() {
                        continue;
                    }
                    self.choose_track(row.index);
                    // An audio track holds audio, not MIDI clips.
                    if let Err(e) = list.voices(&d.score, &row.track.id) {
                        if list.renders.contains_key(&row.track.id) {
                            self.status = e.to_string();
                        }
                        continue;
                    }
                    let selected = list
                        .patterns
                        .get(&self.pages.pattern)
                        .filter(|p| self.pages.audio.is_empty() && p.track == row.track.id);
                    if selected.is_some() {
                        let place = Placement { pattern: self.pages.pattern.clone(), tick: at_tick(at.x) };
                        self.arrange(vec![json!({"path":["playlist","placements",fresh_id()],"value":place})]);
                    } else {
                        let bar = s.meter.bar();
                        self.new_pattern(s, d, row.track, under(at.x) / bar * bar);
                    }
                }
                let drops = rect(x, y, width, tracks).intersect(body);
                if let Some(file) = ui.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone())) {
                    if let Some(at) = crate::drop_point(ui.ctx()).filter(|at| drops.contains(*at) && ui.is_enabled()) {
                        // Audio dropped on a track plays through it. Below the
                        // last track it gets a new track of its own.
                        let mut cmd = json!({"op":"import","path":file,"start":at_frame(at.x)});
                        match row_at(at.y).map(|i| rows[i].track) {
                            Some(t) if list.renders.contains_key(&t.id) => {
                                self.status = format!("Restore {} to live playback before adding audio to it", t.name);
                            }
                            Some(t) => {
                                cmd["track"] = json!(t.id);
                                self.page_write(cmd);
                            }
                            None => self.page_write(cmd),
                        }
                    }
                }
            }
            let (bar, pulse) = (bar as u64, pulse as u64);
            // Draw only the visible lines, at least four pixels apart. Bars
            // are labelled at least 32 pixels apart.
            let first = s.grid.index(at_frame(view.left() - 32.));
            let last = s.grid.index(at_frame(view.right())) + 1;
            let step = f64::from(frame_x(s.grid.frame(last)) - frame_x(s.grid.frame(first))) / (last - first) as f64;
            // Each spacing divides the next, so every bar line is drawn until
            // bars themselves are too close: the halvings that divide a pulse,
            // the pulse and its doublings that divide a bar, then whole bars.
            let doubled = |n: u64| std::iter::successors(Some(n), |n| Some(n * 2));
            let spacings: Vec<u64> = doubled(1)
                .take_while(|&n| pulse.is_multiple_of(n))
                .chain(doubled(pulse).take_while(|&n| bar.is_multiple_of(n)))
                .chain(doubled(bar).take_while(|&n| n < 1 << 40))
                .collect();
            let every = |px: f64| spacings.iter().copied().find(|&n| n as f64 * step >= px).unwrap_or(1 << 40);
            let (stride, label_every) = (every(4.), every(32.).max(bar));
            for i in (first / stride * stride..=last).step_by(stride as usize) {
                let at = frame_x(s.grid.frame(i));
                if at > view.right() {
                    break;
                }
                #[cfg(test)]
                self.pages.probe(&format!("grid-{i}"),pos2(at,top+30.));
                #[cfg(test)]
                if i % bar == 0 {
                    self.pages.probe(&format!("bar-{}", 1 + i / bar), pos2(at, top + 30.));
                }
                p.rule(
                    pos2(at, y),
                    pos2(at, y + tracks - DROP),
                    if i % bar == 0 {
                        rgb(0x454650)
                    } else if i % pulse == 0 {
                        LINE
                    } else {
                        rgb(0x27282e)
                    },
                );
                if i % label_every == 0 {
                    rp.bold(pos2(at + 5., top + 31.), Align2::LEFT_CENTER, &(1 + i / bar).to_string(), 12., WHITE);
                }
            }
            // Dim the empty bars after the end. Placing anything there makes
            // the song longer. Playback runs on into them.
            let end = frame_x(s.frames);
            let after = Color32::from_black_alpha(46);
            p.block(rect(end, y, x + width - end, height - RULER), 0, after);
            rp.block(rect(end, top + 24., x + width - end, RULER - 24.), 0, after);
            p.rule(pos2(end, y), pos2(end, y + tracks), QUIET);
            rp.rule(pos2(end, top + 24.), pos2(end, top + RULER), QUIET);
            rp.text(pos2(end + 4., top + 11.), Align2::LEFT_CENTER, "End", strong(12.), QUIET);
            self.pages.probe("song-end", pos2(end, top + 30.));
            for (name, &f) in &list.markers {
                let at = frame_x(f);
                let label = rp.text(pos2(at + 4., top + 11.), Align2::LEFT_CENTER, name, strong(12.), COLORS[4]);
                p.rule(pos2(at, y), pos2(at, y + tracks), COLORS[4].gamma_multiply(0.6));
                rp.rule(pos2(at, top), pos2(at, top + RULER), COLORS[4].gamma_multiply(0.6));
                let hit = ui.interact(label.intersect(ruler), self.pages.drag_id(ui,s,("marker", name)), Sense::click());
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
                for row in &rows {
                    // While dragging, the outline snaps to the destination track.
                    // A MIDI clip's copies stay on its track.
                    let ghost = |r: Rect, delta: Vec2, across: bool| {
                        let to = row_at(r.center().y + delta.y).filter(|_| across).map_or(row, |i| &rows[i]);
                        rect(r.left() + delta.x, y + to.top + 3., r.width(), HEIGHT - 7.)
                    };
                    let target = |r: Rect, delta: Vec2| {
                        row_at(r.center().y + delta.y)
                            .map(|i| rows[i].track)
                            .filter(|t| t.id != row.track.id)
                    };
                    for id in on_top(&row.places, |id| id == self.pages.place) {
                        let place = &list.placements[id];
                        let pattern = &list.patterns[&place.pattern];
                        let [start,end]=d.bounds[id].map(frame_x);
                        let r = rect(start + 1., y + row.top + 3., (end - start - 2.).max(3.), HEIGHT - 7.);
                        let open = r.intersect(body);
                        if !open.is_positive() {
                            continue;
                        }
                        let hit = ui.interact(open, self.pages.drag_id(ui,s,("place",id)), Sense::click_and_drag());
                        self.pages.probe(id, open.center());
                        // Like a DAW, a clip takes the color of the track it sits on.
                        let tint = id_color(&pattern.track);
                        let selected = self.pages.place == id;
                        // Every copy of the focused MIDI clip lights up solid in
                        // its track color with dark notes, and every other clip
                        // fades back. The copy being edited gets a white frame.
                        let focused = focus.as_deref() == Some(place.pattern.as_str());
                        let (fill, edge, mark) = if focused {
                            (blend(BG, tint, 0.82), blend(tint, WHITE, 0.4), DARK)
                        } else if focus.is_some() {
                            (blend(BG, tint, 0.07), blend(BG, tint, 0.22), tint.gamma_multiply(0.4))
                        } else {
                            (blend(BG, tint, 0.21), blend(BG, tint, 0.45), tint)
                        };
                        // See-through, as FL Studio draws overlapping clips.
                        p.block(r, 4, fill.gamma_multiply(0.92));
                        if selected {
                            p.rect_stroke(r, 4, Stroke::new(2_f32, WHITE), StrokeKind::Inside);
                        } else {
                            p.outline(r, 4, if hit.hovered() { tint } else { edge });
                        }
                        let ink = p.with_clip_rect(r.shrink(2.).intersect(body));
                        ink.bold(r.min + vec2(6., 12.), Align2::LEFT_CENTER, &pattern.name, 13., mark);
                        let range = pattern.events.values().map(|n| n.pitch).fold((127u8, 0u8), |(a, b), v| (a.min(v), b.max(v)));
                        for &(a,b,pitch) in &d.miniatures[id] {
                            let left = frame_x(a);
                            let ty = (range.1 - pitch) as f32 / (range.1 - range.0).max(1) as f32;
                            let note = rect(left,r.top()+22.+(r.height()-27.)*ty,(frame_x(b)-left-1.).max(2.),3.);
                            #[cfg(test)]
                            self.pages.probe(&format!("mini-{id}-{pitch}-{a}"),note.left_center());
                            ink.block(note, 1, mark);
                        }
                        // Right-click to clone the clip onto another track, move it
                        // there or delete this copy.
                        hit.context_menu(|ui| self.clip_menu(ui, s, d, id));
                        // Clicking any lit copy of the clip in focus lets go of it,
                        // and every clip shows alike. A double-click, or a quicker
                        // run of clicks, keeps the clicked copy open, so the first
                        // click waits to see which it is.
                        if hit.clicked() && !(hit.double_clicked() || hit.triple_clicked()) && focused && !self.pages.replaced {
                            self.let_go_later(ui.ctx(), hit.rect);
                        } else if hit.clicked() || hit.double_clicked() || hit.drag_started() {
                            self.select_pattern(s, d, &place.pattern, id);
                        }
                        if hit.double_clicked() {
                            self.pages.dock_hidden = false;
                        }
                        if hit.dragged() {
                            p.outline(ghost(r, displacement(&hit), false), 4, WHITE);
                        }
                        if hit.drag_stopped() {
                            let delta = displacement(&hit);
                            let tick = if delta.x.abs() < 3. { place.tick } else { at_tick(start + delta.x) };
                            self.move_block(d, id, tick);
                        }
                    }
                    for c in on_top(&row.clips, |c| c.id == self.pages.audio) {
                        let start = frame_x(c.start);
                        let r = rect(start + 1., y + row.top + 3., (frame_x(c.end) - start - 2.).max(3.), HEIGHT - 7.);
                        let open = r.intersect(body);
                        if !open.is_positive() {
                            continue;
                        }
                        #[cfg(test)] self.pages.probe(&format!("clip-{}",c.id),open.center());
                        let hit = ui.interact(open, self.pages.drag_id(ui,s,("audio",&c.id)), Sense::click_and_drag());
                        let ink = p.with_clip_rect(r.intersect(body));
                        // Audio fades back too while a MIDI clip is in focus.
                        let tint = id_color(&row.track.id);
                        let (fill, color) = if focus.is_some() { (0.07, tint.gamma_multiply(0.4)) } else { (0.21, tint) };
                        p.block(r, 4, blend(BG, tint, fill).gamma_multiply(0.86));
                        p.outline(r, 4, if self.pages.audio == c.id { WHITE } else { color });
                        wave(&ink, rect(r.left(), r.top() + 20., r.width(), r.height() - 21.), &c.wave, color);
                        ink.bold(r.min + vec2(6., 11.), Align2::LEFT_CENTER, c.name.split(" · ").next().unwrap_or("Audio"), 13., color);
                        if hit.secondary_clicked() {
                            if list.renders.values().any(|r| r.clip == c.id) {
                                self.status = "Choose Restore live in Controls to remove a render.".into();
                            } else {
                                self.arrange(vec![json!({"path":["clips",c.id]})]);
                            }
                            continue;
                        }
                        if hit.clicked() && !(hit.double_clicked() || hit.triple_clicked()) && self.pages.audio == c.id {
                            self.let_go_later(ui.ctx(), hit.rect);
                        } else if hit.clicked() || hit.double_clicked() || hit.drag_started() {
                            self.choose_track(row.index);
                            self.pages.audio = c.id.clone();
                            self.pages.place.clear();
                            self.pages.letting_go = None;
                            self.canvas.clip = Some(c.id.clone());
                            self.canvas.pick = timeline::Pick::Objects;
                        }
                        if hit.double_clicked() {
                            self.pages.dock_hidden = false;
                        }
                        if hit.dragged() {
                            p.outline(ghost(r, displacement(&hit), true), 4, WHITE);
                        }
                        if hit.drag_stopped() {
                            let delta = displacement(&hit);
                            let a = if delta.x.abs() < 3. { c.start } else { at_frame(start + delta.x).min(s.horizon - (c.end - c.start)) };
                            let mut edits = vec![];
                            if let Some(t) = target(r, delta) {
                                if list.renders.values().any(|r| r.clip == c.id) {
                                    self.status = "A render stays on its track. Restore live playback to move the original audio.".into();
                                    continue;
                                }
                                if list.renders.contains_key(&t.id) {
                                    self.status = format!("Restore {} to live playback before adding audio to it", t.name);
                                    continue;
                                }
                                edits.push(json!({"path":["clips",c.id,"track"],"value":t.id}));
                            }
                            if a != c.start {
                                edits.push(json!({"path":["clips",c.id,"span"],"frames":[a,a+(c.end-c.start)]}));
                            }
                            if !edits.is_empty() {
                                self.arrange(edits);
                            }
                        }
                    }
                }
                let below = rect(x, y + tracks - DROP, width, DROP);
                p.label(pos2(body.left().max(below.left()) + 10., below.center().y), Align2::LEFT_CENTER, "Drop a WAV here for a new track", 12., QUIET);
            }
            let base = y + tracks;
            if curves.is_empty() {
                p.label(pos2(body.left().max(x) + 8., base + 19.), Align2::LEFT_CENTER, "Add a patch control in Graph to automate it here.", 13., QUIET);
            }
            for (idx, c) in curves.iter().enumerate() {
                self.curve_lane(ui, s, c, rect(x, base + idx as f32 * CURVE + 3., width, CURVE - 6.), body);
            }
            if let Some([a, b]) = selection {
                p.block(rect(frame_x(a), y, frame_x(b) - frame_x(a), height - RULER), 0, Color32::from_white_alpha(19));
            }
            let lp = ui.painter().with_clip_rect(Rect::from_min_max(pos2(left + LABEL, top), view.max));
            if let Some(frame)=self.pages.agent_frame.filter(|_|self.pages.following){
                let x=frame_x(frame);
                lp.rule(pos2(x,top+24.),pos2(x,view.bottom()),COLORS[2]);
            }
            let cursor = frame_x(self.position);
            lp.rule(pos2(cursor, top + 24.), pos2(cursor, view.bottom()), ACCENT);
            lp.circle_filled(pos2(cursor, top + 25.), 4., ACCENT);
            // Ctrl+wheel zooms, as in FL Studio.
            if ui.rect_contains_pointer(view) {
                let zoom = ui.input(|i| i.zoom_delta());
                if zoom > 1. {
                    self.pages.zoom = (self.pages.zoom + 1).min(6);
                } else if zoom < 1. {
                    self.pages.zoom = self.pages.zoom.saturating_sub(1);
                }
            }
            // The fixed track column, drawn last so it covers the scrolled tracks.
            hp.block(heads, 0, PANEL);
            if !self.pages.curve_only {
                for row in &rows {
                    let t = row.track;
                    let r = rect(left, y + row.top, LABEL - 1., HEIGHT - 1.);
                    let open = r.intersect(heads);
                    if !open.is_positive() {
                        continue;
                    }
                    let head = ui.interact(open, self.pages.drag_id(ui, s, ("head", &t.id)), Sense::click());
                    self.pages.probe(&format!("head-{}", t.id), open.center());
                    let active = self.track == row.index;
                    hp.block(r.shrink2(vec2(4., 2.)), 5, if active { rgb(0x393036) } else if head.hovered() { LINE } else { rgb(0x26272c) });
                    hp.block(rect(r.left() + 4., r.top() + 2., 4., r.height() - 4.), 2, id_color(&t.id));
                    let ink = hp.with_clip_rect(rect(r.left() + 14., r.top(), LABEL - 22., r.height()).intersect(heads));
                    ink.bold(pos2(r.left() + 14., r.top() + 14.), Align2::LEFT_CENTER, &t.name, 13., if active { ACCENT } else { WHITE });
                    let chips = r.top() + 25.;
                    let mute = chip(ui, &hp, self.pages.drag_id(ui, s, ("mute", &t.id)), rect(r.left() + 14., chips, 22., 20.), "M", t.mute, ACCENT);
                    self.pages.probe(&format!("head-mute-{}", t.id), mute.rect.center());
                    let solo = chip(ui, &hp, self.pages.drag_id(ui, s, ("solo", &t.id)), rect(r.left() + 40., chips, 22., 20.), "S", t.solo, COLORS[2]);
                    ink.label(pos2(r.left() + 66., chips + 10.), Align2::LEFT_CENTER, kind(d, t), 11., QUIET);
                    if mute.clicked() {
                        self.arrange(vec![json!({"path":["tracks",t.id,"mute"],"value":!t.mute})]);
                    } else if solo.clicked() {
                        self.arrange(vec![json!({"path":["tracks",t.id,"solo"],"value":!t.solo})]);
                    } else if head.clicked() {
                        self.choose_track(row.index);
                    }
                }
                hp.label(pos2(left + 14., y + tracks - DROP / 2.), Align2::LEFT_CENTER, "New track", 12., QUIET);
            }
            for (idx, c) in curves.iter().enumerate() {
                let at = pos2(left + 14., y + tracks + idx as f32 * CURVE + 20.);
                hp.bold(at, Align2::LEFT_CENTER, c.name, 12., COLORS[1]);
                hp.label(at + vec2(0., 21.), Align2::LEFT_CENTER, c.effect, 11., QUIET);
            }
            let corner = Rect::from_min_size(pos2(left, top), vec2(LABEL, RULER));
            let cp = ui.painter().with_clip_rect(corner.intersect(view));
            cp.block(corner, 0, HEADER);
            cp.bold(pos2(left + 14., top + 31.), Align2::LEFT_CENTER, "TRACKS", 11., QUIET);
            cp.bold(pos2(left + LABEL - 8., top + 31.), Align2::RIGHT_CENTER, "BARS", 11., QUIET);
        });
        // Near the right edge, add another screen of empty bars.
        let view = scroll.inner_rect.width();
        if scroll.state.offset.x + view >= scroll.content_size.x - 64. && extent < s.horizon {
            self.pages.reach = extent + (f64::from(view) / scale) as u64;
        }
    }
}
