use super::*;
use crate::bridge::Track;
use eframe::egui::Event as InputEvent;
use std::collections::HashSet;

mod erase;
use erase::Eraser;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Tool {
    #[default]
    Select,
    Draw,
    Range,
    Hand,
}

/// The active instrument and newly drawn notes can be highlighted without
/// the musician having selected them for an edit.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Pick {
    #[default]
    None,
    Sound,
    Objects,
}

#[derive(Default)]
pub struct Canvas {
    pub tool: Tool,
    pub isolate: bool,
    pub grid: bool,
    pub snap: usize,
    pub ids: HashSet<String>,
    pub clip: Option<String>,
    pub pick: Pick,
    from: f64,
    pub(crate) span: f64,
    high: i32,
    rows: i32,
    pending_press: Option<Pos2>,
    drag: Option<Gesture>,
    eraser: Eraser,
}

#[derive(PartialEq, Clone, Copy)]
enum Edge {
    Left,
    Right,
    Body,
}

enum Motion {
    Box,
    Range,
    Seek(u64),
    Pan(f64, i32),
    Notes(Vec<Note>, Vec<Note>, usize, Edge),
    Clip(String, u64, u64, u64),
    Ink(Vec<Note>, u64),
}

struct Gesture {
    origin: Pos2,
    point: Pos2,
    kind: Motion,
}

struct View {
    field: Rect,
    roll: Rect,
    // Note layers in paint order. Isolated sounds and hidden audio rows
    // follow the same visibility rules for painting and pointer gestures.
    layers: Vec<usize>,
    audio: Vec<(usize, Rect)>,
    from: f64,
    span: f64,
    high: i32,
    row: f32,
}

impl View {
    fn x(&self, frame: u64) -> f32 {
        self.field.left()
            + ((frame as f64 - self.from) / self.span * self.field.width() as f64) as f32
    }
    fn frame(&self, x: f32, max: u64) -> u64 {
        (self.from + (x - self.field.left()) as f64 / self.field.width() as f64 * self.span)
            .round()
            .clamp(0., max as f64) as u64
    }
    fn seek_handle(&self, pt: Pos2, position: u64, playing: bool, tool: Tool) -> bool {
        if playing {
            return pt.y < self.roll.top() || tool == Tool::Range;
        }
        tool == Tool::Select
            && (pt.x - self.x(position)).abs() <= 6.
            && pt.y >= self.field.top() + 20.
            && pt.y < self.roll.top()
    }
    fn delta(&self, dx: f32) -> i64 {
        (dx as f64 / self.field.width() as f64 * self.span).round() as i64
    }
    fn y(&self, pitch: i32) -> f32 {
        self.roll.top() + (self.high - pitch) as f32 * self.row + self.row * 0.5
    }
    fn pitch(&self, y: f32) -> i32 {
        (self.high - ((y - self.roll.top()) / self.row).floor() as i32).clamp(0, 127)
    }
    fn note(&self, n: &Note) -> Rect {
        let height = (self.row * 0.7).clamp(3., 14.);
        rect(
            self.x(n.start),
            self.y(n.pitch) - height / 2.,
            (self.x(n.end) - self.x(n.start)).max(2.8),
            height,
        )
    }
    fn note_target(&self, n: &Note) -> Rect {
        let note = self.note(n);
        if !note.intersects(self.roll) {
            return Rect::NOTHING;
        }
        note.expand2(vec2(1., (self.row * 0.14).min(2.)))
            .intersect(self.roll)
    }
    fn box_hits(&self, origin: Pos2, point: Pos2, note: &Note) -> bool {
        self.roll.contains(origin)
            && Rect::from_two_pos(origin, point)
                .intersect(self.roll)
                .intersects(self.note(note))
    }
    fn clip(&self, band: Rect, a: u64, b: u64) -> Rect {
        rect(
            self.x(a),
            band.top() + 2.,
            (self.x(b) - self.x(a)).max(3.),
            band.height() - 4.,
        )
    }
}

impl Canvas {
    /// Show the whole song, like zoom to fit in a DAW. Zoom out or scroll
    /// right for the empty bars after the end.
    pub fn fit(&mut self, s: &Song) {
        self.from = 0.;
        self.span = s.frames as f64;
        let mut lo = 127;
        let mut hi = 0;
        for n in s.tracks.iter().flat_map(|t| &t.notes) {
            lo = lo.min(n.pitch);
            hi = hi.max(n.pitch);
        }
        if lo > hi {
            lo = 48;
            hi = 72;
        }
        self.rows = (hi - lo + 9).clamp(30, 128);
        self.high = ((lo + hi + self.rows) / 2).clamp(self.rows - 1, 127);
    }
    fn zoom(&mut self, total: u64, factor: f64, focus: f64) {
        let f = focus.clamp(0., 1.);
        let span = (self.span * factor).clamp(32_f64.min(total as f64), total as f64);
        self.from = (self.from + f * (self.span - span)).clamp(0., total as f64 - span);
        self.span = span;
    }
    pub fn cycle_snap(&mut self) {
        self.snap = match self.snap {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => 0,
        };
    }
    pub fn clear(&mut self) {
        self.ids.clear();
        self.clip = None;
        self.pick = Pick::None;
        self.pending_press = None;
        self.drag = None;
        self.cancel_erase();
    }
    pub fn abort(&mut self, position: &mut u64) {
        if let Some(Gesture {
            kind: Motion::Seek(cue),
            ..
        }) = self.drag.take()
        {
            *position = cue;
        }
        self.pending_press = None;
        self.cancel_erase();
    }
    pub fn cancel_erase(&mut self) {
        self.eraser = Eraser::default();
    }
    pub fn erasing(&self) -> bool {
        self.eraser.active()
    }
    pub fn dragging(&self) -> bool {
        self.drag.is_some() || self.erasing()
    }
    pub fn seeking(&self) -> bool {
        matches!(self.drag.as_ref().map(|d| &d.kind), Some(Motion::Seek(_)))
    }
    pub fn refresh(&mut self, t: &Track) {
        self.pending_press = None;
        self.cancel_erase();
        if !self.seeking() {
            self.drag = None;
        }
        self.ids.retain(|id| t.note_index(id).is_some());
        if self
            .clip
            .as_ref()
            .is_some_and(|id| !t.clips.iter().any(|c| c.id == *id))
        {
            self.clip = None;
        }
    }
    pub fn notes(&self, t: &Track) -> Vec<Note> {
        let mut indices: Vec<_> = self.ids.iter().filter_map(|id| t.note_index(id)).collect();
        indices.sort_unstable();
        indices.into_iter().map(|i| t.notes[i].clone()).collect()
    }

    // A fast drag can cross the click threshold and finish between two
    // frames. egui then reports neither a click nor a drag.
    fn short_drag(&mut self, response: &Response) -> Option<Pos2> {
        if !response.enabled()
            || response.dragged()
            || response.drag_stopped()
            || response.clicked()
            || self.drag.is_some()
        {
            self.pending_press = None;
            return None;
        }
        let threshold = response.ctx.options(|o| o.input_options.max_click_dist);
        response.ctx.input(|i| {
            for event in &i.events {
                match *event {
                    InputEvent::PointerButton {
                        button: PointerButton::Primary,
                        pos,
                        pressed,
                        ..
                    } => {
                        if pressed {
                            self.pending_press =
                                response.interact_rect.contains(pos).then_some(pos);
                        } else {
                            return self
                                .pending_press
                                .take()
                                .filter(|start| start.distance(pos) > threshold);
                        }
                    }
                    InputEvent::PointerGone | InputEvent::WindowFocused(false) => {
                        self.pending_press = None
                    }
                    _ => {}
                }
            }
            None
        })
    }
}

// One display frame can include motion both before a press and after release.
// The release point is the end of the gesture, even if the cursor moved on.
fn pointer_path(events: &[InputEvent], button: PointerButton) -> (&[InputEvent], Option<Pos2>) {
    let mut start = 0;
    for (index, event) in events.iter().enumerate() {
        if let InputEvent::PointerButton {
            button: b,
            pressed,
            pos,
            ..
        } = event
        {
            if *b == button {
                if !pressed {
                    return (&events[start..index], Some(*pos));
                }
                start = index + 1;
            }
        }
    }
    (&events[start..], None)
}

// Clamp the gesture once so the intervals between attacks never change.
fn translate(notes: &[Note], frames: u64, dx: i64, dy: i32) -> Vec<Note> {
    let (mut shift, mut pitch) = (dx, dy);
    for n in notes {
        shift = shift.clamp(-(n.start as i64), (frames - n.end) as i64);
        pitch = pitch.clamp(-n.pitch, 127 - n.pitch);
    }
    notes
        .iter()
        .cloned()
        .map(|mut n| {
            n.start = n.start.saturating_add_signed(shift);
            n.end = n.end.saturating_add_signed(shift);
            n.pitch += pitch;
            n
        })
        .collect()
}

// A stroke may cross several pitch rows between input events. Intersect
// those rows with the line the musician drew, even on a slow display.
fn ink(notes: &mut Vec<Note>, tail: &mut u64, end: u64, pitch: i32, snapped: bool) {
    if end <= *tail {
        return;
    }
    let previous = notes.last().unwrap();
    let initial = previous.pitch;
    let velocity = previous.velocity;
    let distance = end - *tail;
    let count = (pitch - initial).unsigned_abs() as u64;
    if snapped {
        if pitch != initial && previous.start < *tail {
            notes.push(Note {
                id: String::new(),
                start: *tail,
                end,
                pitch,
                velocity,
            });
        }
    } else {
        for crossing in 0..count {
            let at = *tail + distance * (2 * crossing + 1) / (count * 2);
            let n = notes.last_mut().unwrap();
            if at <= n.start || at >= end {
                continue;
            }
            n.end = at;
            let next_pitch = initial + (pitch - initial).signum() * (crossing as i32 + 1);
            notes.push(Note {
                id: String::new(),
                start: at,
                end,
                pitch: next_pitch,
                velocity,
            });
        }
    }
    notes.last_mut().unwrap().end = end;
    *tail = end;
}

enum Hit {
    Note(usize, usize, Edge),
    Clip(usize, usize),
    Empty,
}

impl Studio {
    pub fn send_notes(&mut self, s: &Song, notes: &[Note], moved: bool) {
        self.note_gesture(s, notes, moved, true);
    }
    pub fn note_gesture(&mut self, s: &Song, notes: &[Note], moved: bool, done: bool) {
        let track = &s.tracks[self.track];
        let items: Vec<Value> = notes
            .iter()
            .map(|n| {
                json!({
                    "id":n.id,"pitch":n.pitch,"velocity":n.velocity,"instrument":track.instrument,
                    "move":moved,"span":[n.start,n.end]
                })
            })
            .collect();
        if !items.is_empty() {
            let cmd = json!({"op":"notes","items":items});
            if done {
                self.send(cmd)
            } else {
                self.preview(cmd)
            }
        }
    }

    pub fn edit_key(&mut self, s: &Song, key: Key, modifiers: Modifiers) {
        let t = &s.tracks[self.track];
        let step = if modifiers.shift {
            (s.rate / 100) as i64
        } else {
            1
        };
        let (dx, dy) = match key {
            Key::ArrowLeft => (-step, 0),
            Key::ArrowRight => (step, 0),
            Key::ArrowUp => (0, 1),
            Key::ArrowDown => (0, -1),
            Key::Delete | Key::Backspace => (0, 0),
            _ => return,
        };
        if let Some(c) = t
            .clips
            .iter()
            .find(|c| self.canvas.clip.as_ref() == Some(&c.id))
        {
            if dx != 0 {
                self.send(json!({"op":"nudge","kind":"clips","ids":[c.id],"dx":dx,"dy":0}));
            }
            return;
        }
        if self.canvas.ids.is_empty() {
            return;
        }
        if matches!(key, Key::Delete | Key::Backspace) {
            let items: Vec<Value> = self
                .canvas
                .ids
                .iter()
                .map(|id| json!({"id":id,"remove":true}))
                .collect();
            self.send(json!({"op":"notes","items":items}));
            self.canvas.clear();
        } else {
            self.send(
                json!({"op":"nudge","kind":"notes","ids":self.canvas.ids,"dx":dx,"dy":dy,
                "reference_epoch": self.listen_epoch()}),
            );
        }
    }

    fn visible(&self, i: usize) -> bool {
        !self.canvas.isolate || self.track == i
    }
}

impl View {
    fn candidates<'a>(
        &self,
        song: &'a Song,
        track: usize,
        left: f32,
        right: f32,
    ) -> impl DoubleEndedIterator<Item = &'a Note> {
        // Include the minimum 2.8-pixel mark and the one-pixel hit margin.
        song.tracks[track].visible(
            self.frame(left - 4., song.horizon),
            self.frame(right + 4., song.horizon),
        )
    }

    fn hit(&self, s: &Song, pt: Pos2) -> Hit {
        for &(i, band) in &self.audio {
            for (j, c) in s.tracks[i].clips.iter().enumerate().rev() {
                if self.clip(band, c.start, c.end).contains(pt) {
                    return Hit::Clip(i, j);
                }
            }
        }
        if self.roll.contains(pt) {
            for &i in self.layers.iter().rev() {
                if let Some(n) = self
                    .candidates(s, i, pt.x, pt.x)
                    .rev()
                    .find(|n| self.note_target(n).contains(pt))
                {
                    let j = s.tracks[i].note_index(&n.id).unwrap();
                    let a = self.note(n);
                    let edge = if a.width() < 9. {
                        Edge::Body
                    } else if pt.x < a.left() + 4_f32.min(a.width() * 0.24) {
                        Edge::Left
                    } else if pt.x > a.right() - 4_f32.min(a.width() * 0.24) {
                        Edge::Right
                    } else {
                        Edge::Body
                    };
                    return Hit::Note(i, j, edge);
                }
            }
        }
        Hit::Empty
    }
}

impl Studio {
    fn place(&self, s: &Song, v: &View, pt: Pos2, step: usize) -> Note {
        let start = s
            .grid
            .snap(v.frame(pt.x, s.horizon), step)
            .min(s.horizon - 1);
        let end = if step == 0 {
            start + s.rate / 4
        } else {
            s.grid.frame(s.grid.index(start) + step as u64)
        };
        Note {
            id: String::new(),
            start,
            end: end.clamp(start + 1, s.horizon),
            pitch: v.pitch(pt.y),
            velocity: self.velocity,
        }
    }

    fn click(
        &mut self,
        s: &Song,
        v: &View,
        pt: Pos2,
        resp: &Response,
        mods: Modifiers,
        step: usize,
    ) {
        if pt.y < v.roll.top() || self.canvas.tool == Tool::Range {
            if !resp.secondary_clicked() {
                self.canvas.clear();
                self.seek_to(s, s.grid.snap(v.frame(pt.x, s.horizon), step));
            }
            return;
        }
        if self.canvas.tool == Tool::Hand {
            return;
        }
        let hit = v.hit(s, pt);
        if resp.secondary_clicked() {
            if let Hit::Note(i, j, _) = hit {
                self.send(json!({"op":"note","id":s.tracks[i].notes[j].id,"remove":true}));
            }
            return;
        }
        if self.canvas.tool == Tool::Draw && v.roll.contains(pt)
            || (resp.double_clicked() && v.roll.contains(pt) && matches!(hit, Hit::Empty))
        {
            if s.tracks[self.track].instrument.is_none() {
                self.status = "Select an instrument to draw notes".into();
                return;
            }
            let note = self.place(s, v, pt, step);
            self.canvas.clear();
            self.pitch(note.pitch);
            self.send_notes(s, &[note], true);
            return;
        }
        match hit {
            Hit::Note(i, j, _) => {
                self.choose_track(i);
                let n = &s.tracks[i].notes[j];
                if !mods.shift {
                    self.canvas.clear();
                }
                self.canvas.clip = None;
                self.canvas.pick = Pick::Objects;
                if !self.canvas.ids.insert(n.id.clone()) {
                    self.canvas.ids.remove(&n.id);
                }
                self.pitch(n.pitch);
            }
            Hit::Clip(i, j) => {
                self.choose_track(i);
                self.canvas.clear();
                self.canvas.pick = Pick::Objects;
                self.canvas.clip = Some(s.tracks[i].clips[j].id.clone());
            }
            Hit::Empty => {
                self.canvas.clear();
                self.seek_to(s, s.grid.snap(v.frame(pt.x, s.horizon), step));
            }
        }
    }

    fn start_drag(&mut self, s: &Song, v: &View, origin: Pos2, step: usize, pan: bool) {
        let tool = self.canvas.tool;
        let hit = v.hit(s, origin);
        let on_selection =
            matches!(hit,Hit::Note(i,j,_) if self.canvas.ids.contains(&s.tracks[i].notes[j].id));
        let kind = if !pan
            && !self.playing_file
            && v.seek_handle(origin, self.position, self.playing, tool)
        {
            Motion::Seek(self.position)
        } else if pan || tool == Tool::Hand {
            Motion::Pan(self.canvas.from, self.canvas.high)
        } else if origin.y < v.roll.top() || tool == Tool::Range {
            if self.playing {
                return;
            }
            self.canvas.clear();
            Motion::Range
        } else if tool == Tool::Draw && v.roll.contains(origin) && !on_selection {
            if s.tracks[self.track].instrument.is_none() {
                self.status = "Select an instrument to draw notes".into();
                return;
            }
            self.canvas.clear();
            let n = self.place(s, v, origin, step);
            self.pitch(n.pitch);
            Motion::Ink(vec![n.clone()], n.start)
        } else {
            match hit {
                Hit::Clip(i, j) => {
                    self.choose_track(i);
                    self.canvas.clear();
                    let c = &s.tracks[i].clips[j];
                    self.canvas.clip = Some(c.id.clone());
                    Motion::Clip(c.id.clone(), c.start, c.end, c.start)
                }
                Hit::Note(i, j, edge) => {
                    self.choose_track(i);
                    let t = &s.tracks[i];
                    let n = &t.notes[j];
                    let edge = if on_selection && self.canvas.ids.len() > 1 {
                        Edge::Body
                    } else {
                        edge
                    };
                    if !on_selection || edge != Edge::Body {
                        self.canvas.clear();
                        self.canvas.ids.insert(n.id.clone());
                    }
                    let notes = self.canvas.notes(t);
                    let anchor = notes.iter().position(|note| note.id == n.id).unwrap();
                    Motion::Notes(notes.clone(), notes, anchor, edge)
                }
                Hit::Empty => {
                    self.canvas.clear();
                    if !v.roll.contains(origin) {
                        return;
                    }
                    Motion::Box
                }
            }
        };
        if matches!(kind, Motion::Box | Motion::Notes(..) | Motion::Clip(..)) {
            self.canvas.pick = Pick::Objects;
        }
        self.canvas.drag = Some(Gesture {
            origin,
            point: origin,
            kind,
        });
    }

    fn motion(&mut self, s: &Song, v: &View, pt: Pos2, step: usize, done: bool) {
        let Some(mut drag) = self.canvas.drag.take() else {
            return;
        };
        drag.point = pt;
        let origin = drag.origin;
        let dx = v.delta(pt.x - origin.x);
        let shift = |frame: u64| {
            let dest = frame.saturating_add_signed(dx).min(s.horizon);
            if dx == 0 {
                frame
            } else {
                s.grid.snap(dest, step)
            }
        };
        match &mut drag.kind {
            Motion::Seek(_) => {
                let target = s
                    .grid
                    .snap(v.frame(pt.x, s.horizon), step)
                    .min(s.horizon - 1);
                if done {
                    self.seek_to(s, target);
                } else {
                    self.position = target;
                }
            }
            Motion::Range => {
                let a = s.grid.snap(v.frame(origin.x, s.horizon), step);
                let b = s.grid.snap(v.frame(pt.x, s.horizon), step);
                if a != b {
                    self.set_range(Some([a.min(b), a.max(b)]));
                } else {
                    self.set_range(None);
                }
            }
            Motion::Pan(from, high) => {
                self.canvas.from =
                    (*from - dx as f64).clamp(0., s.horizon as f64 - self.canvas.span);
                let jump = ((pt.y - origin.y) / v.row).round() as i32;
                self.canvas.high = (*high + jump).clamp(self.canvas.rows - 1, 127);
            }
            Motion::Box => {
                self.canvas.ids = v
                    .candidates(s, self.track, origin.x.min(pt.x), origin.x.max(pt.x))
                    .filter(|n| v.box_hits(origin, pt, n))
                    .map(|n| n.id.clone())
                    .collect();
            }
            Motion::Notes(orig, next, anchor, edge) => {
                let n = &orig[*anchor];
                let previous = next[*anchor].pitch;
                match edge {
                    Edge::Left => next[0].start = shift(n.start).min(n.end - 1),
                    Edge::Right => next[0].end = shift(n.end).max(n.start + 1),
                    Edge::Body => {
                        let dx = shift(n.start) as i64 - n.start as i64;
                        let dy = ((origin.y - pt.y) / v.row).round() as i32;
                        *next = translate(orig, s.horizon, dx, dy);
                    }
                }
                if previous != next[*anchor].pitch {
                    self.pitch(next[*anchor].pitch);
                }
                if next != orig {
                    let moved = orig[0].start != next[0].start || orig[0].end != next[0].end;
                    self.note_gesture(s, next, moved, done);
                } else {
                    self.cancel_preview();
                }
            }
            Motion::Clip(id, start, end, to) => {
                *to = shift(*start).min(s.horizon - (*end - *start));
                if *to != *start {
                    let cmd = json!({"op":"clip","id":id,"start":to});
                    if done {
                        self.send(cmd)
                    } else {
                        self.preview(cmd)
                    }
                } else {
                    self.cancel_preview();
                }
            }
            Motion::Ink(notes, tail) => {
                let end = s.grid.snap(v.frame(pt.x, s.horizon), step);
                let pitch = v.pitch(pt.y);
                let count = notes.len();
                ink(notes, tail, end, pitch, step != 0);
                if notes.len() > count {
                    self.pitch(pitch);
                }
                self.note_gesture(s, notes, true, done);
            }
        }
        if !done {
            self.canvas.drag = Some(drag);
        }
    }

    fn interact_field(&mut self, ui: &Ui, s: &Song, v: &View) {
        if self.suppressed {
            return;
        }
        let response = ui.interact(v.field, Id::new("music"), Sense::click_and_drag());
        let (erasing, edit) = self.canvas.erase_input(s, v, &response);
        if let Some(cmd) = edit {
            self.send(cmd);
        }
        if erasing {
            self.canvas.pending_press = None;
            return;
        }
        let short_drag = self.canvas.short_drag(&response);
        let (mods, origin, point, wheel) = ui.input(|i| {
            (
                i.modifiers,
                i.pointer.press_origin(),
                i.pointer.interact_pos(),
                i.raw_scroll_delta,
            )
        });
        let step = if mods.alt { 0 } else { self.canvas.snap };
        if response.hovered() {
            if let Some(pt) = point {
                let cursor = if self.canvas.seeking() {
                    CursorIcon::Grabbing
                } else if self.canvas.tool == Tool::Hand
                    || (!self.playing_file
                        && v.seek_handle(pt, self.position, self.playing, self.canvas.tool))
                {
                    CursorIcon::Grab
                } else if self.canvas.tool != Tool::Select || pt.y < v.roll.top() {
                    CursorIcon::Crosshair
                } else {
                    match v.hit(s, pt) {
                        Hit::Note(_, _, Edge::Body) | Hit::Clip(..) => CursorIcon::Grab,
                        Hit::Note(..) => CursorIcon::ResizeHorizontal,
                        Hit::Empty => CursorIcon::Crosshair,
                    }
                };
                ui.ctx().set_cursor_icon(cursor);
                if wheel != Vec2::ZERO && self.canvas.drag.is_none() {
                    let c = &mut self.canvas;
                    let f = ((pt.x - v.field.left()) / v.field.width()) as f64;
                    if mods.shift || wheel.x.abs() > wheel.y.abs() {
                        let dx = if wheel.x != 0. { wheel.x } else { wheel.y };
                        c.from =
                            (c.from - v.delta(dx * 2.) as f64).clamp(0., s.horizon as f64 - c.span);
                    } else if mods.alt {
                        c.high = (c.high + wheel.y.signum() as i32 * 3).clamp(c.rows - 1, 127);
                    } else if mods.command {
                        let pivot = ((pt.y - v.roll.top()) / v.roll.height()).clamp(0., 1.);
                        let rows = (c.rows - wheel.y.signum() as i32 * 4).clamp(9, 128);
                        c.high = (c.high + ((rows - c.rows) as f32 * pivot).round() as i32)
                            .clamp(rows - 1, 127);
                        c.rows = rows;
                    } else {
                        let reach = s.room.max((c.from + c.span) as u64);
                        c.zoom(reach, (-wheel.y as f64 * 0.006).exp(), f);
                    }
                    ui.ctx().request_repaint();
                }
            }
        }
        if response.clicked() || response.secondary_clicked() {
            let button = if response.secondary_clicked() {
                PointerButton::Secondary
            } else {
                PointerButton::Primary
            };
            let release = ui.input(|i| pointer_path(&i.events, button).1);
            if let Some(pt) = release.or(point) {
                self.click(s, v, pt, &response, mods, step);
            }
        }
        if let Some(pt) = short_drag {
            self.start_drag(s, v, pt, step, false);
        } else if response.drag_started() && !response.drag_started_by(PointerButton::Secondary) {
            if let Some(pt) = origin {
                self.start_drag(
                    s,
                    v,
                    pt,
                    step,
                    response.drag_started_by(PointerButton::Middle),
                );
            }
        }
        let done = response.drag_stopped() || short_drag.is_some();
        if response.dragged() || done {
            let button = if response.drag_stopped_by(PointerButton::Middle) {
                PointerButton::Middle
            } else {
                PointerButton::Primary
            };
            let drawing = matches!(
                self.canvas.drag.as_ref().map(|d| &d.kind),
                Some(Motion::Ink(..))
            );
            let release = ui.input(|i| {
                let (path, release) = pointer_path(&i.events, button);
                if drawing {
                    for event in path {
                        if let InputEvent::PointerMoved(pt) = event {
                            self.motion(s, v, *pt, step, false);
                        }
                    }
                }
                release
            });
            if let Some(pt) = release
                .or(point)
                .or_else(|| self.canvas.drag.as_ref().map(|d| d.point))
            {
                self.motion(s, v, pt, step, done);
            }
        }
    }

    fn toolbar(&mut self, ui: &Ui, s: &Song, r: Rect) {
        let x = r.left();
        let y = r.center().y;
        let p = ui.painter();
        let w = r.width();
        p.block(r, 0, PANEL);
        for (i, (tool_mode, glyph, tip)) in [
            (
                Tool::Select,
                ph::CURSOR,
                "Select or move  1    •    Double-click to add a note",
            ),
            (
                Tool::Draw,
                ph::PENCIL_LINE,
                "Pencil  2    •    Drag to draw, right-drag to erase",
            ),
            (
                Tool::Range,
                ph::SELECTION,
                "Select a passage for playback, export or a request  3",
            ),
            (
                Tool::Hand,
                ph::HAND_PALM,
                "Pan  4    •    Middle drag anywhere",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if tool(
                ui,
                pos2(x + 25. + i as f32 * 34., y),
                glyph,
                tip,
                self.canvas.tool == tool_mode,
            ) {
                self.canvas.tool = tool_mode;
            }
        }
        p.rule(pos2(x + 153., y - 11.), pos2(x + 153., y + 11.), LINE);
        let snap = rect(x + 164., y - 15., 82., 30.);
        let res = target(ui, snap, "snap")
            .on_hover_text("Cycle snap  G    •    Hold Alt for free timing");
        if res.clicked() {
            self.canvas.cycle_snap();
        }
        let c = if self.canvas.snap == 0 { WHITE } else { ACCENT };
        if res.hovered() {
            p.block(snap, 6, LINE);
        }
        p.label(pos2(x + 179., y), Align2::CENTER_CENTER, ph::MAGNET, 17., c);
        p.bold(
            pos2(x + 195., y - 1.),
            Align2::LEFT_CENTER,
            match self.canvas.snap {
                0 => "Free",
                1 => "1/16",
                2 => "1/8",
                _ => "1/4",
            },
            13.,
            c,
        );
        p.label(
            pos2(x + 235., y + 1.),
            Align2::CENTER_CENTER,
            ph::CARET_DOWN,
            11.,
            QUIET,
        );
        if tool(
            ui,
            pos2(x + 264., y),
            ph::GRID_FOUR,
            "Show beat guides independently of snapping",
            self.canvas.grid,
        ) {
            self.canvas.grid = !self.canvas.grid;
        }
        let headphones = pos2(x + 299., y);
        #[cfg(test)]
        {
            self.probes.headphones = headphones;
        }
        if tool(
            ui,
            headphones,
            ph::HEADPHONES,
            "Pitch preview on the default audio output",
            self.pitches,
        ) {
            self.pitches = !self.pitches;
            if !self.pitches && !self.playing {
                if let Some(control) = &self.control {
                    control.stop()
                }
            }
        }
        let right = r.right();
        if w > 638. {
            if button(
                ui,
                rect(right - 267., y - 15., 106., 30.),
                ph::BOOKMARK,
                "Sections",
                false,
            ) {
                self.selection = self.order.clone();
                self.dialog = Dialog::Range;
            }
        } else if tool(
            ui,
            pos2(x + 335., y),
            ph::BOOKMARK,
            "Sections and play order",
            !self.order.is_empty(),
        ) {
            self.selection = self.order.clone();
            self.dialog = Dialog::Range;
        }
        for (i, (icon, tip, factor)) in [
            (ph::MINUS, "Zoom out", 1.6),
            (ph::PLUS, "Zoom in", 0.6),
            (ph::CORNERS_OUT, "Fit song   0", 0.),
        ]
        .into_iter()
        .enumerate()
        {
            if tool(ui, pos2(right - 137. + i as f32 * 34., y), icon, tip, false) {
                if factor == 0. {
                    self.canvas.fit(s);
                } else {
                    let f = (self.position as f64 - self.canvas.from) / self.canvas.span;
                    // Zoom out as far as the song and what has been scrolled into.
                    let reach = s.room.max((self.canvas.from + self.canvas.span) as u64);
                    self.canvas.zoom(
                        reach,
                        factor,
                        if (0.0..=1.0).contains(&f) { f } else { 0.5 },
                    );
                }
            }
        }
        p.rule(pos2(right - 47., y - 11.), pos2(right - 47., y + 11.), LINE);
        if tool(
            ui,
            pos2(right - 24., y),
            ph::SIDEBAR,
            "Show or hide agent and changes",
            self.agent.open,
        ) {
            self.agent.open = !self.agent.open;
        }
    }

    fn caption(&mut self, ui: &Ui, s: &Song, r: Rect) {
        let p = ui.painter();
        p.block(r, 0, PANEL);
        let t = &s.tracks[self.track];
        let y = r.center().y;
        let l = r.left() + 15.;
        let right = r.right();
        let tint = COLORS[self.track % COLORS.len()];
        if self.canvas.erasing() {
            let n = self.canvas.eraser.len();
            let label = match n {
                0 => "Sweep over notes or clips".to_owned(),
                1 => "Release to erase 1 item".to_owned(),
                n => format!("Release to erase {n} items"),
            };
            p.label(pos2(l, y), Align2::LEFT_CENTER, ph::ERASER, 18., ACCENT);
            p.bold(
                pos2(l + 27., y),
                Align2::LEFT_CENTER,
                &format!("{label}    ·    Esc to cancel"),
                13.,
                WHITE,
            );
            return;
        }
        if let Some([a, b]) = self.bounds(s) {
            if tool(
                ui,
                pos2(right - 25., y),
                ph::X,
                "Clear playback selection   Esc",
                false,
            ) {
                self.set_range(None);
            }
            let title = if !self.order.is_empty() {
                self.order.join("  →  ")
            } else {
                format!(
                    "{}  –  {}     ·     {} frames",
                    time(a, s.rate),
                    time(b, s.rate),
                    b - a
                )
            };
            p.with_clip_rect(rect(l, r.top(), r.width() - 225., r.height()))
                .bold(pos2(l, y), Align2::LEFT_CENTER, &title, 13., ACCENT);
            if self.range.is_some()
                && button(
                    ui,
                    rect(right - 196., y - 15., 145., 30.),
                    ph::BOOKMARK,
                    "Name section",
                    false,
                )
            {
                self.name.clear();
                self.dialog = Dialog::Section;
            }
            return;
        }
        let mut info = match self.canvas.tool {
            Tool::Select if self.playing && !self.playing_file => {
                "Click or drag the ruler to seek     ·     Home returns to the start"
            }
            Tool::Select => "Double-click to add a note     ·     Drag the ruler to select time",
            Tool::Draw => "Draw from left to right    ·    Right-drag to erase",
            Tool::Hand => "Drag to pan     ·     Wheel to zoom     ·     0 to fit the song",
            Tool::Range => "Drag across any sounds to select a passage",
        }
        .to_string();
        if t.instrument.is_none() {
            info = if self.canvas.tool == Tool::Draw {
                "Drag audio to move it    ·    Right-drag to erase"
            } else {
                "Drag audio to move it    ·    Use the arrows to nudge by a frame"
            }
            .into();
        }
        let notes = self.canvas.notes(t);
        if let [n] = notes.as_slice() {
            info = format!(
                "{}     ·     {} – {} frames     ·     Velocity {}",
                note_name(n.pitch),
                n.start,
                n.end,
                n.velocity
            );
        } else if !notes.is_empty() {
            info = format!(
                "{} notes    ·    Drag to move together    ·    ←  →  nudge one frame",
                notes.len()
            );
        }
        if let Some(clip) = t
            .clips
            .iter()
            .find(|c| self.canvas.clip.as_ref() == Some(&c.id))
        {
            info = format!("{}    ·    {} – {} frames", clip.name, clip.start, clip.end);
            if clip.speed != 1. {
                info = format!("Speed {}×    ·    {info}", clip.speed);
            }
        }
        p.label(
            pos2(l, y),
            Align2::LEFT_CENTER,
            icon(self.track, t.instrument.is_some()),
            18.,
            tint,
        );
        p.with_clip_rect(rect(l + 23., r.top(), r.width() - 48., r.height()))
            .label(
                pos2(l + 27., y),
                Align2::LEFT_CENTER,
                &info,
                13.,
                rgb(0xbbbcc7),
            );
    }

    pub fn field(&mut self, ui: &Ui, s: &Song, r: Rect) {
        self.toolbar(ui, s, rect(r.left(), r.top(), r.width(), 48.));
        let body = rect(r.left(), r.top() + 49., r.width(), r.height() - 96.);
        let field = rect(
            body.left() + 43.,
            body.top(),
            body.width() - 58.,
            body.height(),
        );
        let mut tracks: Vec<usize> = s
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, t)| self.visible(*i) && !t.clips.is_empty())
            .map(|(i, _)| i)
            .collect();
        if tracks.len() > 4 {
            let first = tracks
                .iter()
                .position(|i| *i == self.track)
                .unwrap_or(0)
                .saturating_sub(3);
            tracks = tracks[first..first + 4].to_vec();
        }
        let count = tracks.len();
        let h = (body.height() * 0.24 / count.max(1) as f32).clamp(28., 82.);
        let audio_y = field.bottom() - h * count as f32;
        let roll = rect(
            field.left(),
            field.top() + 36.,
            field.width(),
            audio_y - field.top() - 41.,
        );
        let audio = tracks
            .into_iter()
            .enumerate()
            .map(|(j, i)| {
                (
                    i,
                    rect(field.left(), audio_y + j as f32 * h, field.width(), h),
                )
            })
            .collect();
        let v = View {
            field,
            roll,
            layers: (0..s.tracks.len())
                .filter(|&i| i != self.track && self.visible(i))
                .chain(std::iter::once(self.track))
                .collect(),
            audio,
            from: self.canvas.from,
            span: self.canvas.span,
            high: self.canvas.high,
            row: roll.height() / self.canvas.rows as f32,
        };
        #[cfg(test)]
        {
            self.probes.field = v.field;
            if let Some(note) = s
                .tracks
                .iter()
                .find_map(|t| t.note_index("hit").map(|j| &t.notes[j]))
            {
                self.probes.note = v.note(note).center();
            }
            if let Some((_, band)) = v.audio.iter().find(|(i, _)| s.tracks[*i].id == "backing") {
                self.probes.clip = v.clip(*band, 0, 24000).center();
            }
            if let Some((i, band)) = v.audio.iter().find(|(i, _)| s.tracks[*i].name == "double") {
                let clip = &s.tracks[*i].clips[0];
                self.probes.imported_clip = v.clip(*band, clip.start, clip.end).center();
            }
        }
        self.interact_field(ui, s, &v);
        self.paint_field(ui, s, body, &v);
        self.caption(ui, s, rect(r.left(), r.bottom() - 46., r.width(), 46.));
    }
}

pub fn time(frame: u64, rate: u64) -> String {
    let t = frame.saturating_mul(1000) / rate;
    format!("{:02}:{:02}.{:03}", t / 60000, (t / 1000) % 60, t % 1000)
}

mod paint;
pub use paint::Overview;

#[cfg(test)]
mod tests {
    use super::*;
    fn note(start: u64, end: u64, pitch: i32) -> Note {
        Note {
            id: String::new(),
            start,
            end,
            pitch,
            velocity: 77,
        }
    }

    #[test]
    fn fast_primary_drag_is_recognized_with_or_without_a_frame_after_press() {
        let start = pos2(40., 50.);
        let end = pos2(90., 30.);
        let button = |pos, pressed| InputEvent::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        for split in [false, true] {
            let ctx = Context::default();
            let mut canvas = Canvas::default();
            let mut frame = |events| {
                let mut drag = None;
                let _ = ctx.run(
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            let response = ui.interact(
                                rect(20., 20., 100., 100.),
                                Id::new("music"),
                                Sense::click_and_drag(),
                            );
                            drag = canvas.short_drag(&response);
                        });
                    },
                );
                drag
            };
            frame(vec![InputEvent::PointerMoved(start)]);
            let mut events = vec![button(start, true)];
            if split {
                assert!(frame(std::mem::take(&mut events)).is_none());
            }
            events.extend([InputEvent::PointerMoved(end), button(end, false)]);
            assert_eq!(frame(events), Some(start));
            assert!(frame(vec![]).is_none());
            assert!(frame(vec![button(end, true), button(end, false)]).is_none());
        }
    }

    #[test]
    fn pointer_path_ends_at_release_even_with_later_motion_in_the_frame() {
        let end = pos2(35., 20.);
        for button in [
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
        ] {
            let pointer = |pressed, pos| InputEvent::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let events = [
                InputEvent::PointerMoved(pos2(75., 10.)),
                pointer(true, pos2(20., 20.)),
                InputEvent::PointerMoved(pos2(30., 20.)),
                pointer(false, end),
                InputEvent::PointerMoved(pos2(80., 5.)),
            ];
            for frame in [&events[..], &events[2..]] {
                let (moves, released) = pointer_path(frame, button);
                assert_eq!(moves, &events[2..3]);
                assert_eq!(released, Some(end));
            }
        }
    }

    #[test]
    fn ruler_seeks_during_playback_and_preserves_stopped_selection() {
        let view = View {
            field: rect(20., 10., 500., 280.),
            roll: rect(20., 50., 500., 240.),
            layers: vec![],
            audio: vec![],
            from: 500.,
            span: 1000.,
            high: 72,
            row: 10.,
        };
        let head = pos2(270., 36.);
        let ruler = pos2(70., 26.);
        let notes = pos2(70., 90.);
        assert!(view.seek_handle(head, 1000, false, Tool::Select));
        assert!(!view.seek_handle(head, 1000, false, Tool::Range));
        assert!(!view.seek_handle(ruler, 1000, false, Tool::Select));
        assert!(view.seek_handle(ruler, 1000, true, Tool::Select));
        assert_eq!(view.frame(ruler.x, 2000), 600);
        assert!(!view.seek_handle(notes, 1000, true, Tool::Select));
        assert!(view.seek_handle(notes, 1000, true, Tool::Range));
    }

    #[test]
    fn free_is_exact_and_guides_follow_the_tempo_past_the_end() -> anyhow::Result<()> {
        // A sixteenth is 6000 frames at 120 BPM and 12000 from beat 4 at 60.
        let grid = crate::bridge::Grid::new(48000, &json!([[0, 120], [4, 60]]))?;
        assert_eq!(grid.snap(6100, Canvas::default().snap), 6100);
        assert_eq!(grid.snap(6100, 1), 6000);
        assert_eq!(grid.snap(6100, 2), 12000);
        assert_eq!((grid.frame(16), grid.frame(17)), (96000, 108000));
        assert_eq!((grid.index(107999), grid.index(108000)), (16, 17));
        assert_eq!(grid.snap(103000, 1), 108000);
        // The same exact lines continue far past the end of any song.
        let far = grid.frame(400_000);
        assert_eq!(far, 96000 + 99_996 * 48000);
        assert_eq!(grid.index(far + 11999), 400_000);
        assert_eq!(grid.snap(far + 6001, 1), far + 12000);
        assert_eq!(grid.snap(far + 6001, 4), far);
        Ok(())
    }

    #[test]
    fn phrase_keeps_its_offsets_at_the_edges() {
        let n = [note(12, 79, 66), note(70, 139, 120)];
        let left = translate(&n, 200, -40, -80);
        assert_eq!((left[0].start, left[1].start), (0, 58));
        assert_eq!((left[0].pitch, left[1].pitch), (0, 54));
        let right = translate(&n, 200, 100, 12);
        assert_eq!((right[0].end, right[1].end), (140, 200));
        assert_eq!((right[0].pitch, right[1].pitch), (73, 127));
        assert_eq!(translate(&n, 200, 1, 0)[0].end, 80);
    }

    #[test]
    fn fast_and_slow_diagonals_match_and_stop_at_the_pointer() {
        let mut notes = vec![note(7, 97, 65)];
        let mut slow = notes.clone();
        let mut tail = 7;
        ink(&mut notes, &mut tail, 1007, 60, false);
        assert_eq!(notes.len(), 6);
        assert_eq!(notes.last().unwrap().start, 907);
        assert_eq!(notes.last().unwrap().end, 1007);
        tail = 7;
        for i in 1..=5 {
            ink(&mut slow, &mut tail, 7 + i * 200, 65 - i as i32, false);
        }
        assert!(notes == slow);
        assert!(notes.windows(2).all(|p| p[0].end == p[1].start));
    }

    #[test]
    fn zoom_handles_short_songs_and_retains_cursor_time() {
        let mut c = Canvas {
            span: 1000.,
            ..Canvas::default()
        };
        c.zoom(1000, 0.5, 0.8);
        assert_eq!(c.from + c.span * 0.8, 800.);
        c.zoom(1000, 16., 0.5);
        assert_eq!((c.from, c.span), (0., 1000.));
        c.zoom(3, 0.1, 0.5);
        assert_eq!((c.from, c.span), (0., 3.));
    }
}
