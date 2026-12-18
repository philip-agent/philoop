//! Three views of one saved score. The Playlist arranges patterns and audio
//! on tracks and edits them in its docked Step Sequencer and Piano Roll. The
//! editor keeps focus and undo receipts here. Philoop remains the only owner
//! of the music. Code stays in the musician's own files and tools.
use super::*;
use bridge::Pages;
use philoop_music::playlist::{Note as Hit, Pattern, Placement, STEP};
use philoop_music::Meter;
use uuid::Uuid;
mod alternatives;
mod dock;
mod inspection;
mod mix;
mod playlist;
mod roll;
mod saves;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Page {
    #[default]
    Playlist,
    Controls,
    Graph,
}
const PAGES: [(Page, &str, &str); 3] = [
    (Page::Playlist, "Playlist", "Tracks, MIDI clips and audio"),
    (Page::Controls, "Controls", "Sound and mix"),
    (Page::Graph, "Graph", "Signal flow"),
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
    pub(crate) failed: String,
    pub(crate) needs_refresh: bool,
    inspection: Option<inspection::Inspection>,
    pattern: String,
    place: String,
    // Only a deliberately selected placement can narrow an edit or request.
    occurrence: Option<String>,
    audio: String,
    note: String,
    chord: std::collections::BTreeSet<String>,
    piano: bool,
    // The Piano Roll's snap and horizontal zoom, a power of two.
    snap: roll::Snap,
    roll_zoom: f32,
    // Like FL Studio, a new note copies the last note touched.
    template: Option<Hit>,
    // Modifiers held at the last press, so a gesture keeps its meaning.
    press_mods: Modifiers,
    // The last press landed in the docked editor, so its keys edit notes.
    roll_focus: bool,
    // Notes a right-drag has crossed, and velocities a lane drag has set,
    // with the gesture's epoch and the pointer's last position.
    swipe: Option<(u64, std::collections::BTreeSet<String>, Option<Pos2>)>,
    paint: Option<(u64, std::collections::BTreeMap<String, u8>, Option<Pos2>)>,
    // The key the mouse holds down in the Piano Roll, lit as in FL Studio.
    pub(crate) held: Option<u8>,
    only_here: bool,
    pub(super) replaced: bool,
    // When and where a click landed on the clip in focus. It lets go of the
    // clip unless a second click there makes it a double-click.
    letting_go: Option<(f64, Rect)>,
    marker: String,
    zoom: u32,
    /// How far the musician has scrolled the Playlist past its room.
    reach: u64,
    /// Frames shown across the Playlist and its curve lanes.
    pub(crate) extent: u64,
    curve_only: bool,
    /// The ruler drag in progress selects time instead of moving the playhead.
    selecting: bool,
    // The docked editor below the tracks, like a DAW's bottom editor pane.
    // Zero height means the default share of the page.
    dock: f32,
    dock_hidden: bool,
    undo: Vec<String>,
    redo: Vec<String>,
    gesture_epoch: u64,
    pressed: Option<u64>,
    new_pattern: Option<(String, String)>,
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
        if !self.on_track(d, track) || !pattern.events.contains_key(&self.note) {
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
        if !d.playlist.patterns.contains_key(&self.pattern) {
            return true;
        }
        self.on_track(d, track) && self.selection(s, track).is_none()
    }
    /// Whether the MIDI clip plays on this track through the selected copy,
    /// or for a shared selection any copy.
    fn on_track(&self, d: &Pages, track: &str) -> bool {
        clip_track(d, &self.pattern) == Some(track)
            && d.playlist.placements.iter().any(|(id, p)| {
                p.pattern == self.pattern && self.occurrence.as_ref().is_none_or(|o| o == id)
            })
    }
    pub(crate) fn inspecting(&self) -> bool {
        self.inspection.is_some()
    }

    #[cfg(test)]
    pub fn drag_epoch(&self) -> u64 {
        self.gesture_epoch
    }
    #[cfg(test)]
    pub fn selected_event(&self) -> &str {
        &self.note
    }
    #[cfg(test)]
    pub fn selected_pattern(&self) -> (&str, &str) {
        (&self.pattern, &self.place)
    }
    #[cfg(test)]
    pub fn selected_audio(&self) -> &str {
        &self.audio
    }
    /// The MIDI clip open in the docked editor, if any.
    pub(crate) fn open_clip(&self, d: &Pages) -> Option<&str> {
        (self.audio.is_empty() && d.playlist.patterns.contains_key(&self.pattern))
            .then_some(self.pattern.as_str())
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
    pub(crate) fn probe(&mut self, _key: &str, _pos: Pos2) {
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
        self.letting_go = None;
        self.pattern = id.into();
        self.place = place.into();
        self.occurrence = (!place.is_empty()).then(|| place.into());
        self.only_here = false;
        self.audio.clear();
    }
    /// Whether a note belongs to the selection.
    fn picked(&self, key: &str) -> bool {
        self.note == key || self.chord.contains(key)
    }
    /// The selected notes, the one the inspector shows first.
    fn picks(&self) -> Vec<String> {
        (!self.note.is_empty())
            .then(|| self.note.clone())
            .into_iter()
            .chain(self.chord.iter().cloned())
            .collect()
    }
    /// Select exactly these notes.
    fn pick(&mut self, keys: impl IntoIterator<Item = String>) {
        let mut keys = keys.into_iter();
        self.note = keys.next().unwrap_or_default();
        self.chord = keys.filter(|k| *k != self.note).collect();
    }
    /// Add a note to the selection, or take it out.
    fn toggle(&mut self, key: &str) {
        if self.note == key {
            self.note = self.chord.pop_first().unwrap_or_default();
        } else if !self.chord.remove(key) {
            if self.note.is_empty() {
                self.note = key.into();
            } else {
                self.chord.insert(key.into());
            }
        }
    }
    /// Let go of the clip in focus, so no clip stands out or fades. A song
    /// opens this way too.
    fn unfocus(&mut self) {
        self.pattern.clear();
        self.place.clear();
        self.occurrence = None;
        self.note.clear();
        self.chord.clear();
        self.only_here = false;
        self.replaced = false;
        self.letting_go = None;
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
/// The track whose instrument or sampler plays a MIDI clip.
fn clip_track<'a>(data: &'a Pages, pattern: &str) -> Option<&'a str> {
    data.playlist
        .patterns
        .get(pattern)
        .map(|p| p.track.as_str())
}
/// How far into a MIDI clip the song is, in ticks, while any copy of it
/// plays. Of overlapping copies, the later one counts, as it draws on top.
fn clip_playhead(data: &Pages, pattern: &str, position: u64) -> Option<f64> {
    let (start, tick) = data
        .playlist
        .placements
        .iter()
        .filter(|(_, p)| p.pattern == pattern)
        .filter_map(|(id, p)| {
            let &[a, b] = data.bounds.get(id)?;
            (a..b).contains(&position).then_some((a, p.tick))
        })
        .max_by_key(|(a, _)| *a)?;
    // Philoop rounds a copy's first beat to its nearest frame. Pin that
    // frame to zero even for fractional beats.
    if position == start {
        return Some(0.);
    }
    let beat = data.clock.display_beat(position)?;
    Some((beat * philoop_music::playlist::PPQ as f64 - tick as f64).max(0.))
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
    /// Start an empty one-bar MIDI clip on a track, like drawing a clip on a
    /// DAW track. It takes the track's name, and the track's instrument or
    /// sampler plays it.
    fn new_pattern(&mut self, s: &Song, d: &Pages, track: &bridge::Track, tick: u64) {
        let id = fresh_id();
        let base = track.name.as_str();
        let name = (1..)
            .map(|n| match n {
                1 => base.to_owned(),
                _ => format!("{base} {n}"),
            })
            .find(|name| d.playlist.patterns.values().all(|p| p.name != *name))
            .unwrap_or_default();
        let pattern = Pattern {
            variation_of: None,
            local_events: None,
            name,
            track: track.id.clone(),
            length: s.meter.bar(),
            events: Default::default(),
        };
        let place = fresh_id();
        let row = Placement {
            pattern: id.clone(),
            tick,
        };
        self.arrange(vec![
            json!({"path":["playlist","patterns",id],"value":pattern}),
            json!({"path":["playlist","placements",place],"value":row}),
        ]);
        self.pages.new_pattern = Some((id, place));
    }
    /// A new MIDI clip on a track, at the first free bar from the playhead's
    /// bar, so it never hides a clip already there. After the End it makes
    /// the song longer.
    fn new_at_playhead(&mut self, s: &Song, d: &Pages, track: &bridge::Track) {
        let bar = s.meter.bar();
        let end = s.grid.index(s.horizon) * STEP;
        let first = s.grid.index(self.position) * STEP / bar * bar;
        let list = &d.playlist;
        let taken = |tick: u64| {
            list.placements.values().any(|p| {
                list.patterns.get(&p.pattern).is_some_and(|clip| {
                    clip.track == track.id && p.tick < tick + bar && tick < p.tick + clip.length
                })
            })
        };
        match (first..end)
            .step_by(bar.max(1) as usize)
            .find(|&tick| tick + bar <= end && !taken(tick))
        {
            Some(tick) => self.new_pattern(s, d, track, tick),
            None => {
                self.status = format!(
                    "{} has no free bar left before the timeline ends.",
                    track.name
                )
            }
        }
    }
    /// Delete a MIDI clip with every copy. Deleting the open clip lets go of
    /// it first, so a loop gives way to the song before its clip is gone.
    fn delete_clip(&mut self, d: &Pages, id: &str) {
        let cmd = json!({"op":"delete_pattern","pattern":id});
        // Check against the shown score first, so a refusal explains why.
        if let Err(e) = philoop::ArrangementEdit::plan(&d.score, &d.clock, &cmd) {
            self.status = format!("{e:#}");
            return;
        }
        if self.pages.pattern == id {
            self.unfocus();
            self.follow_focus();
        }
        self.page_write(cmd);
    }
    /// Let go of the clip in focus, so an agent request covers the whole
    /// song again.
    pub(super) fn unfocus(&mut self) {
        self.pages.unfocus();
        self.canvas.pick = timeline::Pick::None;
        self.canvas.clip = None;
    }
    /// A click on the clip in focus lets go of it, but it can also be the
    /// first of a double-click, which keeps the clip open, as a double-click
    /// opens a pattern in FL Studio. Wait until egui's double-click window
    /// has passed, and draw again then.
    fn let_go_later(&mut self, ctx: &Context, clicked: Rect) {
        self.pages.letting_go = Some((ctx.input(|i| i.time), clicked));
        let window = ctx.options(|o| o.input_options.max_double_click_delay);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(window));
    }
    /// Before this frame's input acts, let go of the clip once the click on
    /// it can no longer become a double-click. A key, or a press anywhere
    /// else, means no second click is coming, so the clip lets go at once
    /// and that input acts as it would after a single click.
    pub(super) fn settle_click(&mut self, ctx: &Context) {
        let Some((at, clicked)) = self.pages.letting_go else {
            return;
        };
        let window = ctx.options(|o| o.input_options.max_double_click_delay);
        let (since, other) = ctx.input(|i| {
            let other = i.events.iter().any(|e| match *e {
                eframe::egui::Event::Key { pressed: true, .. } => true,
                eframe::egui::Event::PointerButton {
                    pos, pressed: true, ..
                } => !clicked.contains(pos),
                _ => false,
            });
            (i.time - at, other)
        });
        if since < window && !other {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(window - since));
        } else {
            self.unfocus();
        }
    }
    /// How far into a MIDI clip the playhead is, in ticks. A clip looping on
    /// its own counts from its start. Otherwise the song plays it through
    /// any copy.
    fn editor_playhead(&self, d: &Pages, pattern: &str) -> Option<f64> {
        match &self.looping {
            Some(clip) if self.playing => (clip == pattern)
                .then(|| d.clock.display_beat(self.loop_frame))
                .flatten()
                .map(|beat| beat * philoop_music::playlist::PPQ as f64),
            _ => clip_playhead(d, pattern, self.position),
        }
    }
    fn select_pattern(&mut self, s: &Song, d: &Pages, id: &str, place: &str) {
        self.pages.select(id, place);
        if let Some(i) = clip_track(d, id).and_then(|t| s.tracks.iter().position(|row| row.id == t))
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
        if let Some((id, place)) = self.pages.new_pattern.clone() {
            if list.patterns.contains_key(&id)
                && (place.is_empty() || list.placements.contains_key(&place))
            {
                // Open the new pattern in the docked editor, ready to draw.
                self.select_pattern(s, d, &id, &place);
                self.pages.new_pattern = None;
                self.pages.page = Page::Playlist;
                self.pages.dock_hidden = false;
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
            } else if !self.pages.pattern.is_empty()
                && !list.patterns.contains_key(&self.pages.pattern)
            {
                // The clip in focus is gone, so nothing is in focus.
                self.unfocus();
            } else {
                self.pages.place.clear();
            }
        }
        if self.pages.following
            && (self.pages.replaced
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
                self.pages.agent_frame = v["frame"].as_u64().filter(|f| *f < s.horizon);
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
                    if follow.clicked() {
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
            Page::Controls => self.control_page(ui, s, d),
            Page::Graph => self.graph_page(ui, s, d),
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
            let stack = y - ((PAGES.len() - 1) as f32 * 4.5 + 3.) / 2.;
            for j in 0..PAGES.len() {
                let w = 6. + 3.4 * j as f32;
                p.block(
                    rect(x + 13. - w / 2., stack + j as f32 * 4.5, w, 3.),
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
        let rows = PAGES.len() as f32 * 40.;
        let mut tray = sub(
            ui,
            rect(
                x,
                top + rows + 10.,
                r.width() - 32.,
                r.height() - rows - 60.,
            ),
            "pattern_bank",
        );
        let ui = &mut tray;
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(muted("MIDI CLIPS"));
            let add = ui.button("+ New").on_hover_text(
                "Start an empty MIDI clip on the selected track, at the first free bar from the playhead",
            );
            self.pages.probe("new-pattern", add.rect.center());
            if add.clicked() {
                if let Some(track) = s.tracks.get(self.track) {
                    match d.playlist.voices(&d.score, &track.id) {
                        Ok(_) => self.new_at_playhead(s, d, track),
                        Err(e) => self.status = e.to_string(),
                    }
                }
            }
        });
        ScrollArea::vertical()
            .id_salt("pattern_list")
            .show(ui, |ui| {
                // Each MIDI clip belongs to a track, so the list follows the
                // tracks and names each clip's track in its color.
                let order = |track: &str| s.tracks.iter().position(|t| t.id == track);
                let mut clips: Vec<(&String, &Pattern)> = d.playlist.patterns.iter().collect();
                clips.sort_by(|a, b| {
                    order(&a.1.track)
                        .cmp(&order(&b.1.track))
                        .then(a.1.name.cmp(&b.1.name))
                        .then(a.0.cmp(b.0))
                });
                for (id, pattern) in clips {
                    let active = self.pages.pattern == *id && self.pages.audio.is_empty();
                    let home = s
                        .tracks
                        .iter()
                        .find(|t| t.id == pattern.track)
                        .map_or(pattern.track.as_str(), |t| t.name.as_str());
                    let mut text = text::LayoutJob::default();
                    let font = |size| TextFormat {
                        font_id: FontId::proportional(size),
                        color: WHITE,
                        ..Default::default()
                    };
                    text.append(&pattern.name, 0., font(14.));
                    text.append(
                        home,
                        8.,
                        TextFormat {
                            color: id_color(&pattern.track),
                            ..font(11.)
                        },
                    );
                    let response = ui.add_sized(
                        [ui.available_width(), 30.],
                        Button::new(text).selected(active).truncate(),
                    );
                    self.pages
                        .probe(&format!("bank-{id}"), response.rect.center());
                    // Right-click to delete the clip with every copy, as in
                    // FL Studio's pattern list.
                    response.context_menu(|ui| {
                        let copies = d
                            .playlist
                            .placements
                            .values()
                            .filter(|p| p.pattern == *id)
                            .count();
                        let label = match copies {
                            0 => "Delete".to_owned(),
                            1 => "Delete with its copy".to_owned(),
                            n => format!("Delete with all {n} copies"),
                        };
                        let delete = ui.button(label);
                        self.pages.probe("bank-delete", delete.rect.center());
                        if delete.clicked() {
                            self.delete_clip(d, id);
                            ui.close_menu();
                        }
                    });
                    // Clicking the clip in focus again lets go of it, as in the
                    // Playlist. A double-click keeps it open.
                    let single = !(response.double_clicked() || response.triple_clicked());
                    if response.clicked() && single && active && !self.pages.replaced {
                        self.let_go_later(ui.ctx(), response.rect);
                    } else if response.clicked() {
                        self.select_pattern(s, d, id, "");
                    }
                    if response.double_clicked() {
                        self.pages.page = Page::Playlist;
                        self.pages.dock_hidden = false;
                    }
                }
                ui.add_space(8.);
                ui.label(muted(
                    "Each MIDI clip belongs to a track, whose instrument plays it. Select one, then click a free spot on its track to repeat it there. Right-click a clip on the Playlist to clone it or move it to another track. Click the clip again to let go. Right-click it here to delete it with every copy.",
                ));
                ui.separator();
                if ui.button("Import audio…").clicked() {
                    self.import(s);
                }
            });
    }
}
