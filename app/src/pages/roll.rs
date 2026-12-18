//! The Piano Roll docked below the Playlist tracks, modeled on FL Studio's.
//! A keyboard runs down the left and a bar ruler along the top. Each note
//! shows its name and velocity, the draw tool's mouse gestures edit the
//! notes, and a velocity lane underneath works like FL Studio's event editor.
use super::dock::Intent;
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// The keyboard's width.
const KEYS: f32 = 72.;
/// The bar ruler's height.
const RULER: f32 = 22.;
/// One key's row, about as tall as FL Studio's.
const ROW: f32 = 16.;
/// The velocity lane's height.
const LANE: f32 = 64.;
/// Selected notes turn red, as in FL Studio.
const PICKED: Color32 = rgb(0xe48e90);
/// A pad you hold down with the mouse lights up orange, as in FL Studio.
const LIT: Color32 = rgb(0xeb6d12);
/// How far the black keys reach across the keyboard, as in FL Studio.
const BLACK: f32 = 0.65;
/// FL Studio's keys darken toward their left ends. Each C is darker, and a
/// key you hold down lights up orange, paler on a white key.
const IVORY: [Color32; 2] = [rgb(0xbdc1c8), rgb(0xedf1f8)];
const OCTAVE: [Color32; 2] = [rgb(0x9da1a8), rgb(0xccd0d7)];
const EBONY: [Color32; 2] = [rgb(0x292a2c), rgb(0x4f5052)];
const LIT_IVORY: [Color32; 2] = [rgb(0xdea367), rgb(0xffd397)];
const LIT_EBONY: [Color32; 2] = [rgb(0xda5c01), rgb(0xfd7f24)];
/// How loud a new note is until a note is touched.
const LOUD: u8 = 100;
/// The part of each end of a note that resizes it instead of moving it.
const EDGE: f32 = 6.;
const WHITE_ROW: Color32 = rgb(0x2a2c33);
const BLACK_ROW: Color32 = rgb(0x222328);

/// FL Studio's snap choices. Line follows the finest grid line on screen,
/// so zooming in gives finer placement.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Snap {
    #[default]
    Line,
    Off,
    Quarter,
    Half,
    Step,
    Beat,
    Bar,
}

impl Snap {
    pub(super) const ALL: [Self; 7] = [
        Self::Line,
        Self::Off,
        Self::Quarter,
        Self::Half,
        Self::Step,
        Self::Beat,
        Self::Bar,
    ];
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Line => "Line",
            Self::Off => "(none)",
            Self::Quarter => "1/4 step",
            Self::Half => "1/2 step",
            Self::Step => "Step",
            Self::Beat => "Beat",
            Self::Bar => "Bar",
        }
    }
    /// Ticks between snap points at this zoom.
    fn ticks(self, cell: f32, meter: Meter) -> u64 {
        match self {
            Self::Line => lines(cell, meter)[0],
            Self::Off => 1,
            Self::Quarter => STEP / 4,
            Self::Half => STEP / 2,
            Self::Step => STEP,
            Self::Beat => meter.pulse(),
            Self::Bar => meter.bar(),
        }
    }
}

/// The grid lines at this zoom, finest first. Quarter and half steps, steps,
/// beats and bars each show once they are far enough apart to aim at.
fn lines(cell: f32, meter: Meter) -> Vec<u64> {
    let wide: Vec<u64> = [STEP / 4, STEP / 2, STEP, meter.pulse(), meter.bar()]
        .into_iter()
        .filter(|t| *t as f32 * cell / STEP as f32 >= 14.)
        .collect();
    if wide.is_empty() {
        vec![meter.bar()]
    } else {
        wide
    }
}

/// The nearest multiple of a snap.
fn nearest(ticks: f64, unit: u64) -> i64 {
    ((ticks / unit as f64).round() * unit as f64) as i64
}

/// Keep a value at or below `high`, then at or above `low`, so a note that
/// already runs past the clip's end never inverts the range.
fn within(value: i64, low: i64, high: i64) -> i64 {
    value.min(high).max(low)
}

#[derive(Clone, Copy, PartialEq)]
enum Zone {
    Body,
    Start,
    End,
}

/// Which part of a note a press grabbed. A drum hit has no length to change.
fn zone(r: Rect, at: Pos2, drums: bool) -> Zone {
    if drums || r.width() < 10. {
        return Zone::Body;
    }
    let edge = EDGE.min(r.width() / 4.);
    if at.x >= r.right() - edge {
        Zone::End
    } else if at.x <= r.left() + edge {
        Zone::Start
    } else {
        Zone::Body
    }
}

/// Where ticks and pitches sit on screen.
#[derive(Clone, Copy)]
struct Roll {
    x: f32,
    y: f32,
    cell: f32,
    drums: bool,
}

impl Roll {
    fn at(&self, tick: u64) -> f32 {
        self.x + tick as f32 * self.cell / STEP as f32
    }
    fn tick(&self, x: f32) -> f64 {
        f64::from((x - self.x) / self.cell) * STEP as f64
    }
    fn ticks(&self, dx: f32) -> f64 {
        f64::from(dx / self.cell) * STEP as f64
    }
    fn top(&self, pitch: u8) -> f32 {
        self.y + f32::from(127 - pitch) * ROW
    }
    fn pitch(&self, y: f32) -> u8 {
        (127. - ((y - self.y) / ROW).floor()).clamp(0., 127.) as u8
    }
    /// A sampler plays one-shots, so a drum hit shows at most a step long.
    fn note(&self, n: &Hit) -> Rect {
        let span = if self.drums {
            n.duration.min(STEP)
        } else {
            n.duration
        };
        let left = self.at(n.tick);
        Rect::from_min_max(
            pos2(left, self.top(n.pitch) + 1.),
            pos2(
                (self.at(n.tick + span) - 1.).max(left + 5.),
                self.top(n.pitch) + ROW - 1.,
            ),
        )
    }
}

/// The open MIDI clip and what plays it.
pub(super) struct Open<'a> {
    pub(super) id: &'a str,
    pub(super) pattern: &'a Pattern,
    /// The track whose instrument or sampler plays the clip.
    pub(super) track: Option<&'a str>,
    pub(super) sampler: Option<&'a philoop_music::playlist::Sampler>,
    pub(super) color: Color32,
    /// Where the selected copy starts in the song, if one is selected. Only
    /// a pressed note uses it, to sound at the tempo there.
    pub(super) offset: Option<u64>,
    /// The whole docked editor, which takes the keyboard after a click.
    pub(super) dock: Rect,
}

/// What a finished gesture writes.
enum Commit {
    None,
    Add(Hit),
    Change(BTreeMap<String, Option<Hit>>),
    Copy(BTreeMap<String, Hit>),
}

/// FL Studio draws a note with its name and a velocity bar along its bottom.
fn paint_note(p: &Painter, r: Rect, n: &Hit, fill: Color32, outline: Color32) {
    p.block(r, 3, fill);
    p.outline(r, 3, outline);
    let ink = blend(fill, DARK, 0.78);
    if r.width() >= 26. {
        p.with_clip_rect(r.intersect(p.clip_rect())).label(
            r.left_top() + vec2(3., 0.5),
            Align2::LEFT_TOP,
            &style::note_name(i32::from(n.pitch)),
            10.,
            ink,
        );
    }
    if r.width() >= 9. {
        let w = (r.width() - 4.) * f32::from(n.velocity) / 127.;
        p.block(
            Rect::from_min_size(pos2(r.left() + 2., r.bottom() - 3.5), vec2(w, 2.)),
            0,
            blend(fill, DARK, 0.5),
        );
    }
}

fn black(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

/// Where a white key's wide end reaches, top and bottom. As on a piano, it
/// runs halfway into each black key beside it.
fn reach(g: &Roll, pitch: u8) -> (f32, f32) {
    let top = g.top(pitch);
    let up = if pitch < 127 && black(pitch + 1) {
        top - ROW / 2.
    } else {
        top
    };
    let down = if pitch > 0 && black(pitch - 1) {
        top + ROW * 1.5
    } else {
        top + ROW
    };
    (up, down)
}

/// The key at a point on the keyboard. Past the black keys' ends, each
/// white key widens around them, so a press there plays the white key.
fn key_at(g: &Roll, keys: Rect, at: Pos2) -> u8 {
    let pitch = g.pitch(at.y);
    if g.drums || !black(pitch) || at.x < keys.left() + keys.width() * BLACK {
        pitch
    } else if at.y < g.top(pitch) + ROW / 2. {
        pitch + 1
    } else {
        pitch - 1
    }
}

/// A rectangle shaded between the colors at its corners, top then bottom.
fn shade(p: &Painter, r: Rect, [top, bottom]: [[Color32; 2]; 2]) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(r.left_top(), top[0]);
    mesh.colored_vertex(r.right_top(), top[1]);
    mesh.colored_vertex(r.left_bottom(), bottom[0]);
    mesh.colored_vertex(r.right_bottom(), bottom[1]);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    p.add(Shape::mesh(mesh));
}

/// A piano keyboard, or for a sampler a list of its pads, as in FL Studio.
/// Each white key is notched around the black keys beside it, and the key
/// the mouse holds down lights up in its whole shape.
fn paint_keys(
    p: &Painter,
    g: &Roll,
    keys: Rect,
    sampler: Option<&philoop_music::playlist::Sampler>,
    hover: Option<u8>,
    held: Option<u8>,
) {
    p.block(keys, 0, PANEL);
    let hi = g.pitch(keys.top());
    let lo = g.pitch(keys.bottom() - 0.5);
    if let Some(sampler) = sampler {
        for pitch in lo..=hi {
            let top = g.top(pitch);
            let row = Rect::from_min_max(pos2(keys.left(), top), pos2(keys.right(), top + ROW));
            // FL Studio's list view names a drum kit's pads.
            let pad = sampler.pads.get(&pitch);
            p.block(
                row.shrink2(vec2(0., 0.5)),
                0,
                if held == Some(pitch) {
                    LIT
                } else if hover == Some(pitch) {
                    LINE
                } else {
                    rgb(0x26272c)
                },
            );
            let name = pad.map_or_else(
                || style::note_name(i32::from(pitch)),
                |pad| {
                    format!(
                        "{} {}",
                        style::note_name(i32::from(pitch)),
                        pad.take.split(" · ").next().unwrap_or(&pad.take)
                    )
                },
            );
            p.with_clip_rect(row.intersect(keys)).label(
                pos2(row.left() + 6., row.center().y),
                Align2::LEFT_CENTER,
                &name,
                11.,
                if pad.is_some() { WHITE } else { QUIET },
            );
        }
        return;
    }
    let notch = keys.left() + keys.width() * BLACK;
    let across =
        |[left, right]: [Color32; 2], x: f32| blend(left, right, (x - keys.left()) / keys.width());
    // White keys, including those whose wide ends reach into view.
    for pitch in lo.saturating_sub(1)..=hi.saturating_add(1).min(127) {
        if black(pitch) {
            continue;
        }
        let colors = if held == Some(pitch) {
            LIT_IVORY
        } else if pitch % 12 == 0 {
            OCTAVE
        } else {
            IVORY
        };
        // Between the black keys, a white key is as tall as its row.
        let top = g.top(pitch);
        let narrow = [colors[0], across(colors, notch)];
        let row = Rect::from_min_max(pos2(keys.left(), top), pos2(notch, top + ROW));
        shade(p, row, [narrow, narrow]);
        // Past them it widens, shaded darker toward its edges like FL Studio's.
        let (up, down) = reach(g, pitch);
        let middle = (up + down) / 2.;
        let wide = [across(colors, notch), colors[1]];
        let rim = wide.map(|c| blend(c, Color32::BLACK, 0.03));
        let upper = Rect::from_min_max(pos2(notch, up), pos2(keys.right(), middle));
        let lower = Rect::from_min_max(pos2(notch, middle), pos2(keys.right(), down));
        shade(p, upper, [rim, wide]);
        shade(p, lower, [wide, rim]);
        if matches!(pitch % 12, 0 | 5) {
            // A line where two white keys meet, darker below each C.
            let line = if pitch % 12 == 0 {
                rgb(0x9c9fa5)
            } else {
                rgb(0xb7bbc0)
            };
            let y = top + ROW;
            p.rule(pos2(keys.left(), y), pos2(keys.right(), y), line);
        }
        if pitch % 12 == 0 {
            // FL Studio labels each C on its wide end.
            p.label(
                pos2(keys.right() - 4., middle),
                Align2::RIGHT_CENTER,
                &style::note_name(i32::from(pitch)),
                10.,
                rgb(0x34415b),
            );
        }
    }
    // Black keys fill their own rows, over the white keys' narrow parts.
    for pitch in (lo..=hi).filter(|p| black(*p)) {
        let colors = if held == Some(pitch) {
            LIT_EBONY
        } else {
            EBONY
        };
        let top = g.top(pitch);
        let key = Rect::from_min_max(pos2(keys.left(), top), pos2(notch, top + ROW));
        shade(p, key, [colors, colors]);
    }
    p.rule(
        keys.right_top() - vec2(1., 0.),
        keys.right_bottom() - vec2(1., 0.),
        rgb(0x7b7f86),
    );
    p.rule(keys.right_top(), keys.right_bottom(), DARK);
}

impl Studio {
    /// FL Studio's Piano Roll for the open MIDI clip.
    pub(super) fn piano_roll(&mut self, ui: &mut Ui, s: &Song, d: &Pages, open: Open) {
        let Open {
            id,
            pattern,
            track,
            sampler,
            color,
            offset,
            dock,
        } = open;
        let drums = sampler.is_some();
        let length = pattern.length.max(1);
        let steps = length.div_ceil(STEP);
        // Focus follows the click, as between FL Studio's windows, and a
        // gesture keeps the meaning of the keys held when it began.
        ui.input(|i| {
            for event in &i.events {
                if let eframe::egui::Event::PointerButton {
                    pos,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    self.pages.press_mods = *modifiers;
                    self.pages.roll_focus = dock.contains(*pos);
                }
            }
        });
        let fit = ((ui.available_width() - KEYS - 18.) / steps as f32).max(16.);
        let cell = (fit * self.pages.roll_zoom.exp2()).clamp(2., 512.);
        let meter = s.meter;
        let grid = lines(cell, meter);
        // Hold Alt to place freely, as in FL Studio.
        let unit = if ui.input(|i| i.modifiers.alt) {
            1
        } else {
            self.pages.snap.ticks(cell, meter)
        };
        let epoch = self.pages.gesture_epoch;
        let base = self.pages.template.unwrap_or(Hit {
            tick: 0,
            duration: STEP,
            pitch: 60,
            velocity: LOUD,
            pan: 0,
        });
        let mut scroll = ScrollArea::both()
            .id_salt(("notes", id, false))
            .auto_shrink([false, false])
            .drag_to_scroll(false);
        // A clip opens on the keys that show the most of its notes, centered
        // on them, and an empty clip on middle C. Until you scroll, the view
        // follows the editor's size, which starts small as a window opens.
        let visited = ui.id().with(("visited", id));
        let full = ui.available_height();
        let view = full - RULER - if full >= RULER + LANE + 90. { LANE } else { 0. };
        let opened = ui.data(|m| m.get_temp::<(f32, f32)>(visited));
        let area = ui.make_persistent_id(Id::new(("notes", id, false)));
        let scrolled = opened.is_some_and(|(_, at)| {
            scroll_area::State::load(ui.ctx(), area).is_some_and(|s| (s.offset.y - at).abs() > 0.5)
        });
        if !scrolled && opened.is_none_or(|(size, _)| (size - view).abs() >= ROW) {
            let rows = (view / ROW).floor().max(1.) as u8;
            let pitches: Vec<u8> = pattern.events.values().map(|n| n.pitch).collect();
            let center = pitches
                .iter()
                .map(|&low| {
                    let inside = || {
                        pitches
                            .iter()
                            .filter(move |p| (low..low.saturating_add(rows)).contains(*p))
                    };
                    let high = inside().max().copied().unwrap_or(low);
                    (
                        inside().count(),
                        f32::from(low) + f32::from(high - low) / 2.,
                    )
                })
                .max_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)))
                .map_or(60., |(_, center)| center);
            let at = ((127. - center) * ROW + ROW / 2. - view / 2.).max(0.);
            scroll = scroll.vertical_scroll_offset(at);
            ui.data_mut(|m| m.insert_temp(visited, (view, at)));
        }
        // Ctrl+wheel zooms around the pointer, applied as the next frame starts.
        let anchor = ui.id().with(("roll-anchor", id));
        if let Some(x) = ui.data_mut(|m| m.remove_temp::<f32>(anchor)) {
            scroll = scroll.horizontal_scroll_offset(x);
        }
        scroll.show(ui, |ui| {
            let (area, _) = ui.allocate_exact_size(
                vec2(KEYS + steps as f32 * cell + 12., RULER + 128. * ROW + LANE),
                Sense::hover(),
            );
            let view = ui.clip_rect();
            // The keyboard, the ruler and the lane stay in view while the
            // notes scroll, as in FL Studio.
            let lane_h = if view.height() >= RULER + LANE + 90. {
                LANE
            } else {
                0.
            };
            let g = Roll {
                x: area.left() + KEYS,
                y: area.top() + RULER,
                cell,
                drums,
            };
            let left = area.left().max(view.left());
            let top = area.top().max(view.top());
            let bottom = view.bottom() - lane_h;
            let body =
                Rect::from_min_max(pos2(left + KEYS, top + RULER), pos2(view.right(), bottom));
            let keys = Rect::from_min_max(pos2(left, top + RULER), pos2(left + KEYS, bottom));
            let ruler = Rect::from_min_max(pos2(left + KEYS, top), pos2(view.right(), top + RULER));
            let lane = Rect::from_min_max(pos2(left + KEYS, bottom), view.right_bottom());
            let end = g.at(length);
            let pointer = ui.input(|i| i.pointer.latest_pos());
            let zoom = ui.input(|i| i.zoom_delta());
            if zoom != 1. {
                if let Some(at) = pointer.filter(|p| view.contains(*p) && p.x > keys.right()) {
                    let steps_in = (at.x - g.x) / cell;
                    self.pages.roll_zoom = (self.pages.roll_zoom + zoom.log2()).clamp(-4., 6.);
                    let next = (fit * self.pages.roll_zoom.exp2()).clamp(2., 512.);
                    let x = (view.left() + KEYS + steps_in * next - at.x).max(0.);
                    ui.data_mut(|m| m.insert_temp(anchor, x));
                }
            }

            // The grid: darker rows for black keys, then lines for snap
            // points, steps, beats and bars.
            let p = ui.painter().with_clip_rect(body);
            p.block(body, 0, rgb(0x1c1d22));
            let hi = g.pitch(body.top());
            let lo = g.pitch(body.bottom() - 0.5);
            for pitch in lo..=hi {
                let y = g.top(pitch);
                p.block(
                    Rect::from_min_max(pos2(g.x, y), pos2(end, y + ROW)),
                    0,
                    if black(pitch) { BLACK_ROW } else { WHITE_ROW },
                );
                p.rule(
                    pos2(g.x, y + ROW),
                    pos2(end, y + ROW),
                    if pitch % 12 == 0 { DARK } else { rgb(0x1f2025) },
                );
            }
            let fine = grid[0];
            let first = g.tick(body.left()).max(0.) as u64 / fine * fine;
            let last = (g.tick(body.right()).max(0.) as u64).min(length);
            for t in (first..=last).step_by(fine as usize) {
                let x = g.at(t);
                let line = if t % meter.bar() == 0 {
                    rgb(0x5d606c)
                } else if t % meter.pulse() == 0 {
                    rgb(0x454852)
                } else if t % STEP == 0 {
                    rgb(0x373942)
                } else {
                    rgb(0x30323a)
                };
                p.rule(pos2(x, body.top()), pos2(x, body.bottom()), line);
            }

            // Everything the pointer can grab, bottom to top.
            let blank = ui.interact(
                body,
                self.pages.drag_id(ui, s, ("roll", id)),
                Sense::click_and_drag(),
            );
            self.pages.probe("roll", body.center());
            let mut hits = Vec::new();
            for (key, n) in &pattern.events {
                let r = g.note(n);
                let target = r.intersect(body);
                if !target.is_positive() {
                    continue;
                }
                let hit = ui.interact(
                    target,
                    self.pages.drag_id(ui, s, ("hit", id, key)),
                    Sense::click_and_drag(),
                );
                self.pages.probe(&format!("hit-{key}"), target.center());
                self.pages
                    .probe(&format!("end-{key}"), pos2(r.right() - 2., r.center().y));
                self.pages
                    .probe(&format!("start-{key}"), pos2(r.left() + 2., r.center().y));
                if let Some(at) = hit.hover_pos() {
                    if zone(r, at, drums) != Zone::Body {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                    }
                }
                hits.push((key, n, r, hit));
            }
            // A drag along the keys plays each one it reaches, a glissando
            // as in FL Studio, so the keyboard stays held until you let go.
            let piano = ui.interact(
                keys,
                self.pages.drag_id(ui, s, ("keys", id)),
                Sense::click_and_drag(),
            );
            self.pages.probe("ruler", ruler.center());
            let velocity = (lane_h > 0.).then(|| {
                let r = ui.interact(
                    lane,
                    self.pages.drag_id(ui, s, ("lane", id)),
                    Sense::click_and_drag(),
                );
                self.pages.probe("lane", lane.center());
                r
            });

            let mods = self.pages.press_mods;
            let picks: Vec<String> = self
                .pages
                .picks()
                .into_iter()
                .filter(|k| pattern.events.contains_key(k))
                .collect();
            // How the gesture under way would leave the notes.
            let mut shown: BTreeMap<String, Option<Hit>> = BTreeMap::new();
            let mut added: Vec<Hit> = Vec::new();
            let mut boxed: Option<(Rect, BTreeSet<String>)> = None;
            let mut commit = Commit::None;
            // The note the mouse holds down, which plays and lights its key.
            let mut holding: Option<Hit> = None;
            // The last snap point inside the clip, so a note pushed past
            // its end stays on the grid.
            let last_tick = ((length - 1) / unit * unit) as i64;
            // Like FL Studio's draw tool, a note appears where you press and
            // follows the pointer until you let go. With Shift, the drag sets
            // its length.
            let draw = |from: Pos2, now: Pos2, stretch: bool| {
                let start = nearest(g.tick(from.x), unit).clamp(0, last_tick) as u64;
                if stretch {
                    let end = nearest(g.tick(now.x), unit).clamp(start as i64 + 1, length as i64);
                    Hit {
                        tick: start,
                        duration: (end as u64 - start).max(unit.min(length - start)),
                        pitch: g.pitch(from.y),
                        ..base
                    }
                } else {
                    let shift = nearest(g.ticks(now.x - from.x), unit);
                    let tick = (start as i64 + shift).clamp(0, last_tick) as u64;
                    Hit {
                        tick,
                        duration: base.duration.clamp(1, length - tick),
                        pitch: g.pitch(now.y),
                        ..base
                    }
                }
            };

            // A press on a note touches it: new notes copy it, and a note
            // outside the selection becomes the selection.
            for (key, n, r, hit) in &hits {
                if hit.drag_started_by(PointerButton::Primary) && !mods.command {
                    let grabbed = ui
                        .input(|i| i.pointer.press_origin())
                        .map_or(Zone::Body, |at| zone(*r, at, drums));
                    ui.data_mut(|m| m.insert_temp(hit.id.with("zone"), grabbed));
                    self.pages.template = Some(**n);
                    if !self.pages.picked(key) {
                        self.pages.pick([(*key).clone()]);
                    }
                }
                if hit.clicked() {
                    self.pages.template = Some(**n);
                    if mods.command || mods.shift {
                        self.pages.toggle(key);
                    } else {
                        self.pages.pick([(*key).clone()]);
                    }
                }
                // A right-click removes only the note under the pointer.
                if hit.secondary_clicked() {
                    self.change_hit(d, key, None, Intent::EraseOne);
                }
            }
            let held = std::iter::once((None, &blank))
                .chain(hits.iter().enumerate().map(|(i, h)| (Some(i), &h.3)))
                .find(|(_, r)| {
                    r.dragged_by(PointerButton::Primary)
                        || r.drag_stopped_by(PointerButton::Primary)
                });
            if let Some((which, response)) = held {
                let moved = displacement(response);
                let now = pointer.unwrap_or_default();
                let from = now - moved;
                let done = response.drag_stopped_by(PointerButton::Primary);
                if mods.command {
                    // Ctrl+drag draws a selection box. Add Shift to extend it.
                    let area = Rect::from_two_pos(from, now);
                    let mut inside: BTreeSet<String> = hits
                        .iter()
                        .filter(|h| h.2.intersects(area))
                        .map(|h| h.0.clone())
                        .collect();
                    if mods.shift {
                        inside.extend(picks.iter().cloned());
                    }
                    if done {
                        let first = picks.iter().find(|k| inside.contains(*k)).cloned();
                        self.pages
                            .pick(first.into_iter().chain(inside.iter().cloned()));
                    }
                    boxed = Some((area, inside));
                } else if let Some(i) = which {
                    let (_, n, _, hit) = &hits[i];
                    let grabbed = ui
                        .data(|m| m.get_temp::<Zone>(hit.id.with("zone")))
                        .unwrap_or(Zone::Body);
                    let keys: Vec<String> = self
                        .pages
                        .picks()
                        .into_iter()
                        .filter(|k| pattern.events.contains_key(k))
                        .collect();
                    let dt = g.ticks(moved.x);
                    let least = unit.clamp(1, length);
                    let mut notes = BTreeMap::new();
                    match grabbed {
                        Zone::Body => {
                            // Notes jump between snap points and keep their
                            // distance from the grid, so a played feel survives.
                            // The whole selection stays inside the clip, moving
                            // by whole snaps even where the clip stops it.
                            let (mut early, mut late) = (i64::MIN, i64::MAX);
                            let (mut low, mut high) = (i64::MIN, i64::MAX);
                            for k in &keys {
                                let m = &pattern.events[k];
                                early = early.max(-((m.tick / unit * unit) as i64));
                                late = late.min(
                                    ((length - 1).saturating_sub(m.tick) / unit * unit) as i64,
                                );
                                low = low.max(-i64::from(m.pitch));
                                high = high.min(127 - i64::from(m.pitch));
                            }
                            let dt = nearest(dt, unit).clamp(early, late.max(early));
                            let dp = (-(moved.y / ROW).round() as i64).clamp(low, high.max(low));
                            holding = Some(Hit {
                                pitch: (i64::from(n.pitch) + dp) as u8,
                                ..**n
                            });
                            for k in &keys {
                                let mut m = pattern.events[k];
                                m.tick = (m.tick as i64 + dt) as u64;
                                m.pitch = (i64::from(m.pitch) + dp) as u8;
                                notes.insert(k.clone(), m);
                            }
                            // With Shift held from the start, the drag copies
                            // the notes and leaves the originals, as in FL Studio.
                            if mods.shift {
                                added.extend(notes.values().copied());
                                if done && (dt != 0 || dp != 0) {
                                    let copies = std::mem::take(&mut notes).into_values();
                                    commit =
                                        Commit::Copy(copies.map(|m| (fresh_id(), m)).collect());
                                }
                            } else {
                                shown.extend(notes.iter().map(|(k, m)| (k.clone(), Some(*m))));
                                if done && (dt != 0 || dp != 0) {
                                    let moves = std::mem::take(&mut notes).into_iter();
                                    commit =
                                        Commit::Change(moves.map(|(k, m)| (k, Some(m))).collect());
                                }
                            }
                        }
                        Zone::End => {
                            // The end lands on a snap point. Every selected note
                            // grows or shrinks by the same amount.
                            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                            let old = (n.tick + n.duration) as i64;
                            let new = within(
                                nearest(old as f64 + dt, unit),
                                (n.tick + least.min(n.duration)) as i64,
                                (length as i64).max(old),
                            );
                            for k in &keys {
                                let mut m = pattern.events[k];
                                let stop = m.tick + m.duration;
                                m.duration = within(
                                    m.duration as i64 + new - old,
                                    least.min(m.duration) as i64,
                                    (length.max(stop) - m.tick) as i64,
                                ) as u64;
                                notes.insert(k.clone(), m);
                            }
                        }
                        Zone::Start => {
                            // Trim the start and keep the end, as FL Studio does
                            // when resizing from the left.
                            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                            let end = n.tick + n.duration;
                            let new = nearest(n.tick as f64 + dt, unit)
                                .clamp(0, end.saturating_sub(least) as i64);
                            for k in &keys {
                                let mut m = pattern.events[k];
                                let stop = m.tick + m.duration;
                                let tick = (m.tick as i64 + new - n.tick as i64)
                                    .clamp(0, stop.saturating_sub(least.min(m.duration)) as i64)
                                    as u64;
                                m.duration = stop - tick;
                                m.tick = tick;
                                notes.insert(k.clone(), m);
                            }
                        }
                    }
                    if grabbed != Zone::Body {
                        holding = Some(**n);
                        shown.extend(notes.iter().map(|(k, m)| (k.clone(), Some(*m))));
                        if done {
                            if let Some(m) = notes.get(hits[i].0) {
                                self.pages.template = Some(*m);
                            }
                            commit = Commit::Change(
                                notes.into_iter().map(|(k, m)| (k, Some(m))).collect(),
                            );
                        }
                    }
                } else {
                    let note = draw(from, now, mods.shift);
                    added.push(note);
                    holding = Some(note);
                    if done {
                        commit = Commit::Add(note);
                    }
                }
            } else if blank.is_pointer_button_down_on()
                && ui.input(|i| i.pointer.primary_down())
                && !mods.command
            {
                if let Some(now) = pointer {
                    let note = draw(now, now, false);
                    added.push(note);
                    holding = Some(note);
                }
            }
            if blank.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                // FL Studio lets go of the selection when you click empty space.
                if !mods.command {
                    self.pages.pick(Vec::new());
                }
            }
            if blank.clicked() {
                if mods.command {
                    self.pages.pick(Vec::new());
                } else if let Some(at) = blank.interact_pointer_pos() {
                    let note = draw(at, at, false);
                    holding = holding.or(Some(note));
                    commit = Commit::Add(note);
                }
            }
            if blank.secondary_clicked() {
                self.pages.pick(Vec::new());
            }

            // A right-drag removes every note it crosses, as one edit.
            let swiping = blank.drag_started_by(PointerButton::Secondary)
                || hits
                    .iter()
                    .any(|h| h.3.drag_started_by(PointerButton::Secondary));
            if swiping {
                // Start from the press, which a quick drag may already be past.
                let origin = ui.input(|i| i.pointer.press_origin());
                self.pages.swipe = Some((epoch, BTreeSet::new(), origin));
            }
            if self.pages.swipe.as_ref().is_some_and(|w| w.0 != epoch) {
                self.pages.swipe = None;
            }
            if let Some((_, crossed, last)) = &mut self.pages.swipe {
                if ui.input(|i| i.pointer.secondary_down()) {
                    if let Some(now) = pointer {
                        let from = last.unwrap_or(now);
                        let samples = ((now - from).length() / 3.).ceil().max(1.) as usize;
                        for i in 0..=samples {
                            let at = from + (now - from) * (i as f32 / samples as f32);
                            crossed.extend(
                                hits.iter()
                                    .filter(|h| h.2.contains(at))
                                    .map(|h| h.0.clone()),
                            );
                        }
                        *last = Some(now);
                    }
                    shown.extend(crossed.iter().map(|k| (k.clone(), None)));
                } else {
                    let gone: BTreeMap<String, Option<Hit>> =
                        crossed.iter().map(|k| (k.clone(), None)).collect();
                    self.pages.swipe = None;
                    if !gone.is_empty() {
                        commit = Commit::Change(gone);
                    }
                }
            }

            // Like FL Studio, pressing a note or key plays it and lights its
            // key until you let go, and a drag to another pitch plays that
            // one. The keyboard plays a note like the one you would draw.
            let down = ui.input(|i| i.pointer.primary_down());
            let held_on = |r: &Response| (r.is_pointer_button_down_on() && down) || r.clicked();
            if holding.is_none() && !mods.command {
                holding = hits.iter().find(|h| held_on(&h.3)).map(|h| *h.1);
                if holding.is_none() && held_on(&piano) {
                    holding = pointer.map(|at| Hit {
                        tick: 0,
                        pitch: key_at(&g, keys, at),
                        ..base
                    });
                }
            }
            let sounding = holding.map(|n| n.pitch);
            let again = ui.input(|i| i.pointer.primary_pressed());
            if sounding != self.pages.held || (again && sounding.is_some()) {
                if let Some(n) = holding {
                    self.audition(track, offset, n);
                }
                self.pages.held = sounding;
            }

            // Ctrl+click a key to select every note of that pitch.
            let hover = piano.hover_pos().map(|at| key_at(&g, keys, at));
            if piano.clicked() && mods.command {
                if let Some(pitch) = hover {
                    let same = pattern
                        .events
                        .iter()
                        .filter(|(_, n)| n.pitch == pitch)
                        .map(|(k, _)| k.clone());
                    if mods.shift {
                        let mut all = picks.clone();
                        all.extend(same.filter(|k| !picks.contains(k)));
                        self.pages.pick(all);
                    } else {
                        self.pages.pick(same);
                    }
                }
            }
            // Drag across the velocity lane to set each stem it crosses. With
            // a selection, only selected notes change. Alt+click restores the
            // default, and with Shift every crossed stem takes the same value.
            let mut level = None;
            if let Some(response) = &velocity {
                let value = |y: f32| {
                    ((lane.bottom() - 4. - y) / (lane.height() - 10.) * 127.)
                        .round()
                        .clamp(1., 127.) as u8
                };
                let pool: Vec<(&String, Hit)> = pattern
                    .events
                    .iter()
                    .filter(|(k, _)| picks.is_empty() || picks.contains(*k))
                    .map(|(k, n)| (k, shown.get(k).copied().flatten().unwrap_or(*n)))
                    .collect();
                if self.pages.paint.as_ref().is_some_and(|w| w.0 != epoch) {
                    self.pages.paint = None;
                }
                let down =
                    response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
                if down && self.pages.paint.is_none() {
                    self.pages.paint = Some((epoch, BTreeMap::new(), None));
                }
                if let (Some((_, painted, last)), Some(now)) = (&mut self.pages.paint, pointer) {
                    if down {
                        let v = if mods.alt { LOUD } else { value(now.y) };
                        let from = last.unwrap_or(now);
                        let (a, b) = (from.x.min(now.x) - 3., from.x.max(now.x) + 3.);
                        let mut crossed: Vec<&String> = pool
                            .iter()
                            .filter(|(_, m)| (a..=b).contains(&g.at(m.tick)))
                            .map(|(k, _)| *k)
                            .collect();
                        if crossed.is_empty() && last.is_none() {
                            // A click between stems picks the nearest stem
                            // whose note sounds there, and any chord on it.
                            let t = g.tick(now.x);
                            let under = pool
                                .iter()
                                .filter(|(_, m)| {
                                    (m.tick as f64) <= t && t < (m.tick + m.duration) as f64
                                })
                                .map(|(_, m)| m.tick)
                                .max();
                            crossed = pool
                                .iter()
                                .filter(|(_, m)| Some(m.tick) == under)
                                .map(|(k, _)| *k)
                                .collect();
                        }
                        for k in crossed {
                            painted.insert(k.clone(), v);
                        }
                        if mods.shift {
                            painted.values_mut().for_each(|x| *x = v);
                        }
                        *last = Some(now);
                        level = Some((now, v));
                    }
                }
                if !down {
                    if let Some((_, painted, _)) = self.pages.paint.take() {
                        let notes: BTreeMap<String, Option<Hit>> = painted
                            .iter()
                            .filter_map(|(k, v)| {
                                let n = pattern.events.get(k)?;
                                (n.velocity != *v)
                                    .then(|| (k.clone(), Some(Hit { velocity: *v, ..*n })))
                            })
                            .collect();
                        if let Some(v) = painted.values().last() {
                            self.pages.template = Some(Hit {
                                velocity: *v,
                                ..base
                            });
                        }
                        if !notes.is_empty() {
                            commit = Commit::Change(notes);
                        }
                    }
                }
            }
            let painted = self.pages.paint.as_ref().map(|w| w.1.clone());

            // The notes as the gesture leaves them, selected ones on top.
            let hovered: BTreeSet<&String> =
                hits.iter().filter(|h| h.3.hovered()).map(|h| h.0).collect();
            let chosen: BTreeSet<String> = match &boxed {
                Some((_, set)) => set.clone(),
                None => self.pages.picks().into_iter().collect(),
            };
            let picked = |key: &String| chosen.contains(key);
            let silent = |pitch: u8| sampler.is_some_and(|s| !s.pads.contains_key(&pitch));
            let current: Vec<(&String, Hit)> = pattern
                .events
                .iter()
                .filter_map(|(k, n)| {
                    let mut m = match shown.get(k) {
                        Some(Some(m)) => *m,
                        Some(None) => return None,
                        None => *n,
                    };
                    if let Some(v) = painted.as_ref().and_then(|p| p.get(k)) {
                        m.velocity = *v;
                    }
                    Some((k, m))
                })
                .collect();
            for selected in [false, true] {
                for (key, m) in current.iter().filter(|(k, _)| picked(k) == selected) {
                    let r = g.note(m);
                    if !r.intersects(body) {
                        continue;
                    }
                    let fill = if selected {
                        PICKED
                    } else if silent(m.pitch) {
                        LINE
                    } else {
                        color
                    };
                    let fill = if hovered.contains(key) {
                        blend(fill, WHITE, 0.25)
                    } else {
                        fill
                    };
                    let outline = if selected {
                        WHITE
                    } else {
                        blend(fill, DARK, 0.55)
                    };
                    paint_note(&p, r, m, fill, outline);
                }
            }
            for m in &added {
                let fill = if mods.shift && held.is_some_and(|h| h.0.is_some()) {
                    PICKED
                } else {
                    color
                };
                paint_note(&p, g.note(m), m, fill, WHITE);
            }
            if let Some((area, _)) = &boxed {
                p.block(*area, 0, Color32::from_rgba_unmultiplied(228, 142, 144, 28));
                p.outline(*area, 0, PICKED);
            }

            // The keyboard, the ruler and the lane sit above the notes.
            let kp = ui.painter().with_clip_rect(keys);
            paint_keys(&kp, &g, keys, sampler, hover, self.pages.held);
            // The clip's own bars, from 1 at its start, as in FL Studio. Which
            // copy is selected, or where it sits in the song, never matters.
            let rp = ui.painter().with_clip_rect(ruler);
            rp.block(ruler, 0, HEADER);
            let bar = meter.bar();
            let first = g.tick(ruler.left()).max(0.) as u64 / meter.pulse() * meter.pulse();
            let last = (g.tick(ruler.right()).max(0.) as u64).min(length);
            for t in (first..=last).step_by(meter.pulse() as usize) {
                let x = g.at(t);
                if t % bar == 0 {
                    rp.rule(pos2(x, ruler.top() + 4.), pos2(x, ruler.bottom()), QUIET);
                    let number = t / bar + 1;
                    self.pages
                        .probe(&format!("roll-bar-{number}"), pos2(x, ruler.center().y));
                    rp.bold(
                        pos2(x + 4., ruler.center().y),
                        Align2::LEFT_CENTER,
                        &number.to_string(),
                        12.,
                        WHITE,
                    );
                } else {
                    rp.rule(pos2(x, ruler.bottom() - 6.), pos2(x, ruler.bottom()), QUIET);
                }
            }
            let corner = Rect::from_min_max(pos2(left, top), pos2(left + KEYS, top + RULER));
            ui.painter().with_clip_rect(corner).block(corner, 0, HEADER);
            if lane_h > 0. {
                let lp = ui.painter().with_clip_rect(lane);
                lp.block(lane, 0, rgb(0x1a1b20));
                lp.rule(lane.left_top(), lane.right_top(), DARK);
                for share in [0.25, 0.5, 0.75, 1.] {
                    let y = lane.bottom() - 4. - (lane.height() - 10.) * share;
                    lp.rule(pos2(lane.left(), y), pos2(lane.right(), y), rgb(0x24252b));
                }
                // FL Studio's stems: a line up to each note's velocity, a
                // small circle on top and a tail as long as the note.
                for selected in [false, true] {
                    for (key, m) in current.iter().filter(|(k, _)| picked(k) == selected) {
                        let x = g.at(m.tick);
                        if x < lane.left() - 4. || x > lane.right() + 4. {
                            continue;
                        }
                        let y = lane.bottom()
                            - 4.
                            - (lane.height() - 10.) * f32::from(m.velocity) / 127.;
                        let ink = if selected {
                            PICKED
                        } else if silent(m.pitch) {
                            QUIET
                        } else {
                            color
                        };
                        let tail = g.note(m).right().max(x + 4.);
                        lp.rule(pos2(x + 3., y), pos2(tail, y), blend(ink, DARK, 0.4));
                        lp.line_segment(
                            [pos2(x, lane.bottom()), pos2(x, y)],
                            Stroke::new(2_f32, ink),
                        );
                        lp.circle_filled(pos2(x, y), 3., rgb(0x1a1b20));
                        lp.circle_stroke(pos2(x, y), 3., Stroke::new(1.5_f32, ink));
                        self.pages.probe(&format!("stem-{key}"), pos2(x, y));
                    }
                }
                if let Some((at, v)) = level {
                    lp.bold(
                        pos2(at.x + 8., (at.y - 8.).max(lane.top() + 8.)),
                        Align2::LEFT_CENTER,
                        &v.to_string(),
                        12.,
                        WHITE,
                    );
                }
                let label =
                    Rect::from_min_max(pos2(left, bottom), pos2(left + KEYS, view.bottom()));
                let tp = ui.painter().with_clip_rect(label);
                tp.block(label, 0, PANEL);
                tp.label(
                    pos2(label.left() + 8., label.top() + 12.),
                    Align2::LEFT_CENTER,
                    "Velocity",
                    12.,
                    QUIET,
                );
            }

            // The playhead, while any copy of the clip plays.
            if let Some(t) = self.editor_playhead(d, id) {
                let x = g.x + (t / STEP as f64) as f32 * cell;
                self.pages.probe("editor-cursor", pos2(x, top));
                ui.painter()
                    .with_clip_rect(Rect::from_min_max(pos2(left + KEYS, top), view.max))
                    .rule(pos2(x, top), pos2(x, view.bottom()), ACCENT);
            }

            match commit {
                Commit::None => {}
                Commit::Add(note) => {
                    self.pages.template = Some(note);
                    self.change_hit(d, &fresh_id(), Some(note), Intent::Insert);
                }
                Commit::Change(notes) => self.change_hits(d, notes),
                Commit::Copy(notes) => {
                    self.pages.pick(notes.keys().cloned());
                    self.insert_notes(d, notes);
                }
            }
        });
        if self.pages.roll_focus && !ui.ctx().wants_keyboard_input() {
            self.roll_keys(ui, d, pattern, unit);
        }
    }

    /// FL Studio's keys for the selected notes: Delete removes them, Ctrl+A
    /// and Ctrl+D select all or none, Shift+arrows move them by a semitone
    /// or a snap and Ctrl+Up or Down by an octave.
    fn roll_keys(&mut self, ui: &Ui, d: &Pages, pattern: &Pattern, unit: u64) {
        let (all, none, delete, dt, dp) = ui.input_mut(|i| {
            let mut count =
                |mods, key| i64::try_from(i.count_and_consume_key(mods, key)).unwrap_or(0);
            let octave =
                count(Modifiers::COMMAND, Key::ArrowUp) - count(Modifiers::COMMAND, Key::ArrowDown);
            let semitone =
                count(Modifiers::SHIFT, Key::ArrowUp) - count(Modifiers::SHIFT, Key::ArrowDown);
            let later =
                count(Modifiers::SHIFT, Key::ArrowRight) - count(Modifiers::SHIFT, Key::ArrowLeft);
            let all = count(Modifiers::COMMAND, Key::A) > 0;
            let none = count(Modifiers::COMMAND, Key::D) > 0;
            let delete =
                count(Modifiers::NONE, Key::Delete) + count(Modifiers::NONE, Key::Backspace) > 0;
            (all, none, delete, later, octave * 12 + semitone)
        });
        if all {
            self.pages.pick(pattern.events.keys().cloned());
        }
        if none {
            self.pages.pick(Vec::new());
        }
        let picks: Vec<String> = self
            .pages
            .picks()
            .into_iter()
            .filter(|k| pattern.events.contains_key(k))
            .collect();
        if picks.is_empty() {
            return;
        }
        if delete {
            self.change_hits(d, picks.into_iter().map(|k| (k, None)).collect());
            return;
        }
        if dt == 0 && dp == 0 {
            return;
        }
        let dt = dt * unit as i64;
        let mut notes = BTreeMap::new();
        for k in picks {
            let mut m = pattern.events[&k];
            let tick = m.tick as i64 + dt;
            let pitch = i64::from(m.pitch) + dp;
            if !(0..pattern.length as i64).contains(&tick) || !(0..128).contains(&pitch) {
                self.status = "Move the whole selection inside the MIDI clip.".into();
                return;
            }
            m.tick = tick as u64;
            m.pitch = pitch as u8;
            notes.insert(k, Some(m));
        }
        self.change_hits(d, notes);
    }

    /// Hear a note through the track that plays the clip, as FL Studio plays
    /// a note or key you click. The selected copy places it in the song.
    fn audition(&mut self, track: Option<&str>, offset: Option<u64>, note: Hit) {
        let (Some(track), Some(epoch)) = (track, self.note_epoch()) else {
            return;
        };
        if self.reloading || self.pages.needs_refresh {
            return;
        }
        let note = Hit {
            tick: offset.unwrap_or(0) + note.tick,
            ..note
        };
        self.send(json!({"op":"play_note","track":track,"note":note,"reference_epoch":epoch}));
    }

    /// Add new notes as one edit, such as copies of a selection.
    fn insert_notes(&mut self, d: &Pages, notes: BTreeMap<String, Hit>) {
        let Some(placement) = self.edit_scope(d) else {
            return;
        };
        match d.playlist.insert_edits(
            &self.pages.pattern,
            placement.as_deref(),
            notes,
            &fresh_id(),
        ) {
            Ok(edits) if !edits.is_empty() => self.arrange(edits),
            Ok(_) => {}
            Err(err) => self.status = err.to_string(),
        }
    }
}
