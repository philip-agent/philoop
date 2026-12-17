//! Five views of one saved score. The editor keeps focus, drafts and undo
//! receipts here. Philoop remains the only owner of the music.
use super::*;
use bridge::Pages;
use philoop_music::playlist::{Note as Hit, Pattern, Placement, LANES, STEP};
use philoop_music::Meter;
use uuid::Uuid;
mod alternatives;
mod inspection;
mod material;
mod mix;
mod playlist;
mod saves;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Page {
    #[default]
    Playlist,
    Material,
    Controls,
    Graph,
    Source,
}
const PAGES: [(Page, &str, &str); 5] = [
    (Page::Playlist, "Playlist", "Arrangement"),
    (Page::Material, "Material", "Events and audio"),
    (Page::Controls, "Controls", "Sound and mix"),
    (Page::Graph, "Graph", "Signal flow"),
    (Page::Source, "Source", "Implementation"),
];

pub(super) struct Navigation {
    token: String,
    page: Page,
    track: String,
    pattern: String,
    place: String,
    occurrence: Option<String>,
    local: bool,
    note: String,
    chord: std::collections::BTreeSet<String>,
    audio: String,
    piano: bool,
    pick: timeline::Pick,
    range: Option<[u64; 2]>,
    position: u64,
    order: Vec<String>,
    replaced: bool,
}

#[derive(Default)]
pub struct Editor {
    page: Page,
    pub(super) following: bool,
    pub(super) agent_frame: Option<u64>,
    comp: Option<alternatives::Comparison>,
    pub(crate) saves: saves::Saves,
    pub(crate) error: String,
    pub(crate) failed: String,
    pub(crate) needs_refresh: bool,
    pub(crate) review_before_leaving: bool,
    inspection: Option<inspection::Inspection>,
    pattern: String,
    place: String,
    // Only a deliberately selected placement can narrow an edit or request.
    occurrence: Option<String>,
    audio: String,
    note: String,
    chord: std::collections::BTreeSet<String>,
    piano: bool,
    only_here: bool,
    pub(super) replaced: bool,
    marker: String,
    zoom: u32,
    curve_only: bool,
    undo: Vec<String>,
    redo: Vec<String>,
    pub(super) recipes: std::collections::BTreeMap<(std::path::PathBuf, String, String), String>,
    source_id: String,
    source_pending: bool,
    #[cfg(test)]
    pub patch_area: Option<Rect>,
    source_base: String,
    pub(super) source: String,
    pub(super) source_saved: String,
    gesture_epoch: u64,
    pressed: Option<u64>,
    new_pattern: Option<String>,
    search: String,
    effect: String,
    #[cfg(test)]
    pub probes: std::collections::HashMap<String, Pos2>,
}

impl Editor {
    pub(super) fn enter(&mut self, s: &Song) {
        self.following = agent_workspace(s);
    }
    pub(super) fn selection(&self, s: &Song, track: &str) -> Option<Value> {
        if self.replaced || !self.audio.is_empty() {
            return None;
        }
        let d = s.pages.as_ref()?;
        let pattern = d.playlist.patterns.get(&self.pattern)?;
        if track_for(d, &pattern.instrument)? != track || !pattern.events.contains_key(&self.note) {
            return None;
        }
        let mut scope = json!({"pattern":self.pattern,"event":self.note});
        if !self.chord.is_empty() {
            if !self.chord.iter().all(|k| pattern.events.contains_key(k)) {
                return None;
            }
            scope["events"] = json!(std::iter::once(&self.note)
                .chain(self.chord.iter())
                .collect::<Vec<_>>());
        }
        if let Some(place) = &self.occurrence {
            if d.playlist.placements.get(place)?.pattern != self.pattern {
                return None;
            }
            scope["placement"] = json!(place);
        }
        Some(scope)
    }
    pub(super) fn stale_selection(&self, s: &Song, track: &str) -> bool {
        if !self.audio.is_empty() || self.note.is_empty() {
            return false;
        }
        let Some(d) = &s.pages else { return false };
        let Some(pattern) = d.playlist.patterns.get(&self.pattern) else {
            return true;
        };
        track_for(d, &pattern.instrument) == Some(track) && self.selection(s, track).is_none()
    }
    pub(crate) fn inspecting(&self) -> bool {
        self.inspection.is_some()
    }

    pub(crate) fn patch_draft(&self) -> bool {
        !self.error.is_empty() || self.source != self.source_saved
    }

    #[cfg(test)]
    pub fn drag_epoch(&self) -> u64 {
        self.gesture_epoch
    }
    #[cfg(test)]
    pub fn selected_event(&self) -> &str {
        &self.note
    }
    pub(super) fn cancel_drag(&mut self) {
        self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
    }
    // egui dispatches pointer release to the widget that captured the
    // press. Invalidate that widget if a peer writes or we abort.
    fn drag_id(&self, ui: &Ui, s: &Song, key: impl std::hash::Hash) -> Id {
        ui.id().with((&s.workspace, self.gesture_epoch, key))
    }
    pub fn restore_history(&mut self, undo: Vec<String>, redo: Vec<String>) {
        self.undo = undo;
        self.redo = redo;
    }
    pub fn history(&self, undo: bool) -> Option<String> {
        if undo {
            self.undo.last()
        } else {
            self.redo.last()
        }
        .cloned()
    }
    pub fn record(&mut self, v: &Value) {
        if v["op"] == "edit_patch" && v["base"] == self.source_base && v["effect"] == self.source_id
        {
            if let Some(text) = v["submitted"].as_str() {
                self.error.clear();
                self.source_saved = text.into();
                self.source_base = v["token"].as_str().unwrap_or_default().into();
                self.source_pending = true;
            }
        }
        if v["reversible"] != true || v["base"] == v["token"] {
            return;
        }
        let Some(token) = v["token"].as_str() else {
            return;
        };
        philoop_music::advance_history(
            &mut self.undo,
            &mut self.redo,
            token.into(),
            v["target"].as_str(),
        );
    }
    fn probe(&mut self, _key: &str, _pos: Pos2) {
        #[cfg(test)]
        self.probes.insert(_key.into(), _pos);
    }
    // Only called while projecting our own command or applying its checked
    // reversal. Never infer this relationship from a peer's new score.
    fn local_assignment(
        &mut self,
        before: &philoop_music::playlist::Playlist,
        after: &philoop_music::playlist::Playlist,
        explicit_clone: bool,
    ) {
        let retain = |editor: &mut Self, p: &Pattern| {
            editor.chord.retain(|key| p.events.contains_key(key));
            if !p.events.contains_key(&editor.note) {
                editor.note = editor.chord.pop_first().unwrap_or_default();
            }
        };
        if after
            .placements
            .get(&self.place)
            .is_none_or(|p| p.pattern == self.pattern)
        {
            if let Some(pattern) = after.patterns.get(&self.pattern) {
                retain(self, pattern);
            }
            return;
        }
        let Some(old) = before.placements.get(&self.place) else {
            return;
        };
        let Some(next) = after.placements.get(&self.place) else {
            return;
        };
        if old.pattern != self.pattern || next.pattern == self.pattern {
            return;
        }
        let a = &before.patterns[&old.pattern];
        let b = &after.patterns[&next.pattern];
        let copied = !before.patterns.contains_key(&next.pattern)
            && (b.variation_of.as_ref() == Some(&old.pattern)
                || (explicit_clone && a.events == b.events));
        let restored = !after.patterns.contains_key(&old.pattern)
            && a.variation_of.as_ref() == Some(&next.pattern);
        if copied || restored {
            self.pattern = next.pattern.clone();
            retain(self, b);
        }
    }

    fn select(&mut self, id: &str, place: &str) {
        if self.pattern != id {
            self.note.clear();
            self.chord.clear();
        }
        self.replaced = false;
        self.pattern = id.into();
        self.place = place.into();
        self.occurrence = (!place.is_empty()).then(|| place.into());
        self.only_here = false;
        self.audio.clear();
    }
}

fn agent_workspace(s: &Song) -> bool {
    let has = |role: &str| {
        s.links
            .as_array()
            .into_iter()
            .flatten()
            .any(|l| l["role"] == role)
    };
    has("main") && has("musician")
}

fn fresh_id() -> String {
    Uuid::new_v4().simple().to_string()
}

// The score is immutable for a frame. Keep the last value egui actually
// changed until release, and reject a gesture if the revision moved.
fn released<T: Clone + Send + Sync + 'static>(r: &Response, value: T, epoch: u64) -> Option<T> {
    let key = r.id.with(("widget-gesture", epoch));
    let cancel = r.ctx.input(|i| i.key_pressed(Key::Escape));
    let moved = r.drag_delta() != Vec2::ZERO;
    r.ctx.data_mut(|d| {
        if cancel {
            d.remove::<Option<T>>(key);
            return None;
        }
        if r.drag_started() {
            d.insert_temp(key, None::<T>);
        }
        if r.dragged() && (r.changed() || moved) {
            // A move back to the saved value clears an earlier pending edit.
            if d.get_temp::<Option<T>>(key).is_some() {
                d.insert_temp(key, r.changed().then(|| value.clone()));
            }
        }
        if r.drag_stopped() {
            let entry = d.get_temp::<Option<T>>(key);
            d.remove::<Option<T>>(key);
            return entry.and_then(|saved| if r.changed() { Some(value) } else { saved });
        }
        (r.changed() && !r.dragged()).then_some(value)
    })
}

// egui's drag_delta is per frame and zero on release. Keep the press
// position until the release frame, including the last bit of motion.
fn displacement(hit: &Response) -> Vec2 {
    let key = hit.id.with("press");
    if hit.drag_started() {
        if let Some(origin) = hit.ctx.input(|i| i.pointer.press_origin()) {
            hit.ctx.data_mut(|d| d.insert_temp(key, origin));
        }
    }
    let origin = hit.ctx.data_mut(|d| {
        let start = d.get_temp::<Pos2>(key);
        if hit.drag_stopped() {
            d.remove::<Pos2>(key);
        }
        start
    });
    origin
        .zip(hit.ctx.input(|i| i.pointer.latest_pos()))
        .map_or(Vec2::ZERO, |(a, b)| b - a)
}
fn id_color(id: &str) -> Color32 {
    COLORS[id.bytes().map(usize::from).sum::<usize>() % COLORS.len()]
}
fn track_for<'a>(data: &'a Pages, instrument: &str) -> Option<&'a str> {
    if let Some(sampler) = data.playlist.samplers.get(instrument) {
        return Some(&sampler.track);
    }
    data.score["tracks"]
        .as_object()?
        .iter()
        .find_map(|(id, t)| {
            (t["instruments"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|v| v == instrument))
                || data
                    .playlist
                    .renders
                    .get(id)
                    .is_some_and(|r| r.instruments.iter().any(|s| s == instrument)))
            .then_some(id.as_str())
        })
}
fn sub(ui: &mut Ui, r: Rect, id: &str) -> Ui {
    let mut inner = ui.new_child(
        UiBuilder::new()
            .max_rect(r)
            .id_salt(id)
            .layout(Layout::top_down(Align::Min)),
    );
    inner.set_clip_rect(ui.clip_rect().intersect(r));
    inner
}
fn muted(s: impl Into<String>) -> RichText {
    RichText::new(s).size(13.).color(QUIET)
}
fn num(t: u64, meter: Meter) -> String {
    let bar = meter.bar();
    format!("{}.{:02}", t / bar + 1, (t % bar) / STEP + 1)
}

impl Studio {
    fn arrange(&mut self, changes: Vec<Value>) {
        self.page_write(json!({"op":"arrange","edits":changes}));
    }
    pub(super) fn page_write(&mut self, cmd: Value) {
        // Ordinary buttons and toggles can keep their widget ID across
        // refreshes. Never apply a click to music first seen on release.
        if self
            .pages
            .pressed
            .is_some_and(|epoch| epoch != self.pages.gesture_epoch)
        {
            self.status = "Edit cancelled. Try again on the current version.".into();
            return;
        }
        self.queue_page(cmd);
    }
    fn select_pattern(&mut self, s: &Song, d: &Pages, id: &str, place: &str) {
        self.pages.select(id, place);
        if let Some(i) = d
            .playlist
            .patterns
            .get(id)
            .and_then(|p| track_for(d, &p.instrument))
            .and_then(|t| s.tracks.iter().position(|row| row.id == t))
        {
            self.choose_track(i);
            self.canvas.pick = timeline::Pick::Sound;
        }
    }
    pub(super) fn remember_navigation(&mut self) {
        let Some(s) = self.song.as_ref().filter(|s| s.pages.is_some()) else {
            return;
        };
        let p = &self.pages;
        self.navigation.insert(
            s.workspace.clone(),
            Navigation {
                token: s.token.clone(),
                page: p.page,
                track: s.tracks[self.track].id.clone(),
                pattern: p.pattern.clone(),
                place: p.place.clone(),
                occurrence: p.occurrence.clone(),
                local: p.only_here,
                note: p.note.clone(),
                chord: p.chord.clone(),
                audio: p.audio.clone(),
                piano: p.piano,
                pick: self.canvas.pick,
                range: self.range,
                position: self.position,
                order: self.order.clone(),
                replaced: p.replaced,
            },
        );
    }

    pub(super) fn restore_navigation(&mut self, s: &Song) {
        if s.pages.is_none() {
            return;
        }
        self.canvas.clear();
        let Some(nav) = self
            .navigation
            .remove(&s.workspace)
            .filter(|n| n.token == s.token)
        else {
            if agent_workspace(s)
                || s.links
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|l| l["role"] == "main")
            {
                self.range = None;
                self.position = 0;
                self.order.clear();
            }
            return;
        };
        self.position = nav.position;
        self.range = nav.range;
        self.order = nav.order;
        self.track = s.tracks.iter().position(|t| t.id == nav.track).unwrap_or(0);
        let p = &mut self.pages;
        p.page = nav.page;
        p.pattern = nav.pattern;
        p.place = nav.place;
        p.occurrence = nav.occurrence;
        p.only_here = nav.local;
        p.note = nav.note;
        p.chord = nav.chord;
        p.audio = nav.audio;
        p.piano = nav.piano;
        p.replaced = nav.replaced;
        self.canvas.pick = nav.pick;
    }

    pub fn pages_screen(&mut self, ui: &mut Ui, s: &Song, d: &Pages, rail: Rect, body: Rect) {
        ui.input(|i| {
            if i.pointer.any_pressed() {
                self.pages.pressed = Some(self.pages.gesture_epoch);
            } else if !i.pointer.any_down() && !i.pointer.any_released() {
                self.pages.pressed = None;
            }
        });
        let list = &d.playlist;
        if let Some(id) = self.pages.new_pattern.clone() {
            if list.patterns.contains_key(&id) {
                self.select_pattern(s, d, &id, "");
                self.pages.new_pattern = None;
                self.pages.page = Page::Material;
            }
        }
        if !self.pages.audio.is_empty()
            && !s
                .tracks
                .iter()
                .any(|t| t.clips.iter().any(|c| c.id == self.pages.audio))
        {
            self.pages.audio.clear();
        }
        if self.pages.audio.is_empty() {
            if let Some(place) = list.placements.get(&self.pages.place) {
                if place.pattern != self.pages.pattern {
                    // Event IDs are local to a pattern. A peer assignment
                    // cannot inherit our note or expand a request to a track.
                    self.pages.cancel_drag();
                    let stale = !self.pages.note.is_empty() || self.pages.replaced;
                    self.select_pattern(s, d, &place.pattern, &self.pages.place.clone());
                    self.pages.replaced = stale;
                    self.canvas.pick = timeline::Pick::None;
                }
            } else if self.pages.occurrence.is_some() {
                // A vanished placement cannot implicitly turn into a shared selection.
                if !self.pages.place.is_empty() {
                    self.pages.cancel_drag();
                    self.pages.place.clear();
                    self.pages.note.clear();
                    self.pages.chord.clear();
                    self.pages.replaced = true;
                }
            } else if !list.patterns.contains_key(&self.pages.pattern) {
                if let Some((id, p)) = list.placements.first_key_value() {
                    self.select_pattern(s, d, &p.pattern, id);
                } else if let Some((id, _)) = list.patterns.first_key_value() {
                    self.select_pattern(s, d, id, "");
                }
                self.pages.occurrence = None;
                // Default visual focus does not narrow an agent request.
                self.canvas.pick = timeline::Pick::None;
            } else {
                self.pages.place.clear();
            }
        }
        if self.pages.following
            && (self.pages.patch_draft()
                || self.pages.replaced
                || ui.input(|i| i.pointer.any_pressed() || i.raw_scroll_delta != Vec2::ZERO))
        {
            self.pages.following = false;
        }
        if self.pages.following && !self.pending() && !self.reloading {
            self.pages.agent_frame = None;
            if let Some(v) = s
                .links
                .as_array()
                .into_iter()
                .flatten()
                .map(|l| &l["view"])
                .find(|v| v["token"] == s.token)
            {
                if let Some((page, _, _)) = v["page"]
                    .as_u64()
                    .and_then(|n| PAGES.get(n.saturating_sub(1) as usize))
                {
                    self.pages.page = *page;
                }
                if let Some(id) = v["placement"].as_str() {
                    if let Some(p) = list.placements.get(id) {
                        if self.pages.place != id {
                            self.pages.note.clear();
                            self.pages.chord.clear();
                            self.select_pattern(s, d, &p.pattern, id);
                            self.canvas.pick = timeline::Pick::None;
                        }
                    }
                }
                if let Some(i) = s.tracks.iter().position(|t| v["track"] == t.id) {
                    self.choose_track(i);
                }
                self.pages.agent_frame = v["frame"].as_u64().filter(|f| *f < s.frames);
            }
        }
        self.take_comparison(ui, s);
        self.page_rail(ui, s, d, rail);
        let r = body.shrink2(vec2(18., 12.));
        let mut section = sub(ui, r, "editor_page");
        let ui = &mut section;
        let (i, (_, title, desc)) = PAGES
            .iter()
            .enumerate()
            .find(|(_, item)| item.0 == self.pages.page)
            .unwrap();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("0{}", i + 1))
                    .monospace()
                    .color(ACCENT),
            );
            ui.label(RichText::new(*title).size(23.).strong());
            ui.label(muted(*desc));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.take_picker(ui, s);
                if agent_workspace(s) {
                    let follow = ui.selectable_label(self.pages.following, "Follow Agent")
                        .on_hover_text("Follow the shared page and playhead. Navigate locally to pause. Space plays the confirmed take.");
                    self.pages.probe("follow", follow.rect.center());
                    if follow.clicked() && !self.pages.patch_draft() {
                        self.pages.following = true;
                    }
                    if self.pages.following {
                        if let Some(frame) = self.pages.agent_frame {
                            ui.label(format!("Agent · {frame}"));
                        }
                    }
                }
                if let Some([a, b]) = self.range {
                    if ui
                        .small_button(format!("{:.2} s  ×", (b - a) as f64 / s.rate as f64))
                        .clicked()
                    {
                        self.set_range(None);
                    }
                }
            });
        });
        ui.separator();
        match self.pages.page {
            Page::Playlist => self.playlist_page(ui, s, d),
            Page::Material => self.material_page(ui, s, d),
            Page::Controls => self.control_page(ui, s, d),
            Page::Graph => self.graph_page(ui, s, d),
            Page::Source => self.source_page(ui, s, d),
        }
    }
    fn page_rail(&mut self, ui: &mut Ui, s: &Song, d: &Pages, r: Rect) {
        let p = ui.painter().clone();
        p.block(r, 0, PANEL);
        let x = r.left() + 16.;
        let top = r.top() + 40.;
        p.bold(
            pos2(x, r.top() + 21.),
            Align2::LEFT_CENTER,
            "DEPTH",
            11.,
            QUIET,
        );
        for (i, (page, title, _)) in PAGES.iter().enumerate() {
            let row = rect(r.left() + 7., top + i as f32 * 40., r.width() - 14., 37.);
            let select = target(ui, row, ("depth", i));
            let active = self.pages.page == *page;
            if active || select.hovered() {
                p.block(row, 6, if active { rgb(0x393036) } else { LINE });
            }
            let y = row.center().y;
            let color = if active { ACCENT } else { QUIET };
            for j in 0..5 {
                let w = 6. + 3.4 * j as f32;
                p.block(
                    rect(x + 13. - w / 2., y - 10. + j as f32 * 4.5, w, 3.),
                    1,
                    if i == j { color } else { rgb(0x54555c) },
                );
            }
            p.bold(
                pos2(x + 38., y),
                Align2::LEFT_CENTER,
                title,
                15.,
                if active { ACCENT } else { WHITE },
            );
            p.label(
                pos2(row.right() - 10., y),
                Align2::RIGHT_CENTER,
                &(i + 1).to_string(),
                12.,
                QUIET,
            );
            self.pages.probe(title, row.center());
            if select.clicked() {
                self.pages.page = *page;
            }
        }
        let mut tray = sub(
            ui,
            rect(x, top + 210., r.width() - 32., r.height() - 260.),
            "pattern_bank",
        );
        let ui = &mut tray;
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(muted("PATTERNS"));
            let menu = ui.menu_button("+ New", |ui| {
                for key in d.playlist.samplers.keys().chain(
                    d.score["instruments"]
                        .as_object()
                        .into_iter()
                        .flat_map(|m| m.keys()),
                ) {
                    if let Some(track) = track_for(d, key) {
                        let name = d.score["tracks"][track]["name"].as_str().unwrap_or(track);
                        let choice = ui.button(format!("{name} · {key}"));
                        self.pages
                            .probe(&format!("new-{key}"), choice.rect.center());
                        if choice.clicked() {
                            let id = fresh_id();
                            let p = Pattern {
                                variation_of: None,
                                local_events: None,
                                name: format!("{name} {}", d.playlist.patterns.len() + 1),
                                instrument: key.clone(),
                                length: s.meter.bar(),
                                events: Default::default(),
                            };
                            self.arrange(vec![
                                json!({"path":["playlist","patterns",id],"value":p}),
                            ]);
                            self.pages.new_pattern = Some(id);
                            ui.close_menu();
                        }
                    }
                }
            });
            self.pages.probe("new-pattern", menu.response.rect.center());
        });
        ScrollArea::vertical()
            .id_salt("pattern_list")
            .show(ui, |ui| {
                for (id, pattern) in &d.playlist.patterns {
                    let active = self.pages.pattern == *id && self.pages.audio.is_empty();
                    let count = d
                        .playlist
                        .placements
                        .values()
                        .filter(|p| p.pattern == *id)
                        .count();
                    let response = ui.add_sized(
                        [ui.available_width(), 34.],
                        Button::new(
                            RichText::new(format!("{}   ×{count}", pattern.name))
                                .color(id_color(id))
                                .strong(),
                        )
                        .selected(active)
                        .truncate(),
                    );
                    if response.clicked() {
                        self.select_pattern(s, d, id, "");
                    }
                    if response.double_clicked() {
                        self.pages.page = Page::Material;
                    }
                }
                ui.add_space(8.);
                ui.label(muted(
                    "Select a pattern and click a free spot on the Playlist to place it.",
                ));
                ui.separator();
                if ui.button("Import audio…").clicked() {
                    self.import(s);
                }
            });
    }
}
