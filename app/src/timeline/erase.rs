use super::*;
use eframe::egui::Event as InputEvent;
use std::collections::BTreeSet;

/// Hide hits immediately and keep them hidden until the session accepts the change.
#[derive(Default)]
pub(super) struct Eraser {
    last: Option<Pos2>,
    pub(super) notes: BTreeSet<String>,
    pub(super) clips: BTreeSet<String>,
}

impl Eraser {
    pub(super) fn active(&self) -> bool {
        self.last.is_some()
    }

    pub(super) fn len(&self) -> usize {
        self.notes.len() + self.clips.len()
    }

    fn begin(&mut self, song: &Song, point: Pos2, hit: Hit) {
        self.last = Some(point);
        // A stationary click removes just the top hit, as in the selection tool.
        match hit {
            Hit::Note(i, j, _) => {
                self.notes.insert(song.tracks[i].notes[j].id.clone());
            }
            Hit::Clip(i, j) => {
                self.clips.insert(song.tracks[i].clips[j].id.clone());
            }
            Hit::Empty => {}
        }
    }

    fn sweep(&mut self, song: &Song, v: &View, point: Pos2) {
        let Some(from) = self.last.replace(point) else {
            return;
        };
        if point == from {
            return;
        }
        // The bounds limit the ray to this pointer segment. Testing the line
        // as well keeps a diagonal from clearing the whole enclosing box.
        let bounds = Rect::from_two_pos(from, point);
        let direction = (point - from).normalized();
        let crossed =
            |r: Rect| r.is_positive() && bounds.intersects(r) && r.intersects_ray(from, direction);
        if bounds.intersects(v.roll) {
            for &i in &v.layers {
                for note in v.candidates(song, i, bounds.left(), bounds.right()) {
                    if crossed(v.note_target(note)) {
                        self.notes.insert(note.id.clone());
                    }
                }
            }
        }
        for &(i, band) in &v.audio {
            if bounds.intersects(band) {
                for clip in &song.tracks[i].clips {
                    if crossed(v.clip(band, clip.start, clip.end).intersect(band)) {
                        self.clips.insert(clip.id.clone());
                    }
                }
            }
        }
    }

    fn finish(&mut self) -> Option<Value> {
        self.last = None;
        (self.len() > 0).then(|| json!({"op":"erase","notes":self.notes,"clips":self.clips}))
    }
}

impl Canvas {
    pub(super) fn erase_input(
        &mut self,
        s: &Song,
        v: &View,
        response: &Response,
    ) -> (bool, Option<Value>) {
        if self.tool != Tool::Draw || self.drag.is_some() || !response.enabled() {
            if self.eraser.active() {
                self.cancel_erase();
            }
            return (false, None);
        }
        let can_start = response.is_pointer_button_down_on()
            || response.hovered()
            || response.secondary_clicked();
        // A cancelled stroke can still produce egui's click on release.
        let mut handled = self.eraser.active() || response.secondary_clicked();
        let mut command = None;
        // Read the ordered events, including short strokes entirely inside one
        // display frame. Ignore movement before the press and after release.
        response.ctx.input(|input| {
            for event in &input.events {
                match *event {
                    InputEvent::PointerButton {
                        button: PointerButton::Secondary,
                        pressed: true,
                        pos,
                        ..
                    } if can_start && v.field.contains(pos) && pos.y >= v.roll.top() => {
                        self.cancel_erase();
                        let hit = v.hit(s, pos);
                        self.eraser.begin(s, pos, hit);
                        handled = true;
                    }
                    InputEvent::PointerMoved(pos) if self.eraser.active() => {
                        self.eraser.sweep(s, v, pos);
                    }
                    InputEvent::PointerButton {
                        button: PointerButton::Secondary,
                        pressed: false,
                        pos,
                        ..
                    } if self.eraser.active() => {
                        self.eraser.sweep(s, v, pos);
                        command = self.eraser.finish();
                        break;
                    }
                    InputEvent::WindowFocused(false) | InputEvent::PointerGone
                        if self.eraser.active() =>
                    {
                        self.cancel_erase();
                        break;
                    }
                    _ => {}
                }
            }
        });
        if self.eraser.active() {
            response.ctx.set_cursor_icon(CursorIcon::Crosshair);
        }
        (handled, command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use InputEvent::PointerMoved as moved;

    fn setup() -> (Song, View, Canvas) {
        let note = |id: &str, start: u64, pitch: i32| json!({"id":id, "start":start, "end":start + 2, "pitch":pitch, "velocity":80});
        let mut song: Song = serde_json::from_value(json!({
            "title":"Test", "workspace":"test.sqlite", "token":"a", "rate":48000,
            "frames":200, "room":200, "horizon":400, "bpm":"100", "undo":false, "redo":false,
            "grid":[48000, 400, null], "regions":[], "tracks":[
                {"id":"one", "name":"Keys", "gain":1, "pan":0, "mute":false, "solo":false,
                 "notes":[note("a",20,65),note("b",80,65),note("off",20,61)],
                 "clips":[{"id":"wave","start":140,"end":190,"name":"A","wave":[]}]},
                {"id":"two", "name":"Bass", "gain":1, "pan":0, "mute":false, "solo":false,
                 "notes":[note("under",20,65)],"clips":[]}
            ]
        }))
        .unwrap();
        song.reindex();
        let view = View {
            field: rect(20., 20., 200., 180.),
            roll: rect(20., 60., 200., 100.),
            layers: vec![1, 0],
            audio: vec![(0, rect(20., 170., 200., 30.))],
            from: 0.,
            span: 200.,
            high: 67,
            row: 10.,
        };
        (
            song,
            view,
            Canvas {
                tool: Tool::Draw,
                ..Default::default()
            },
        )
    }

    fn right(pos: Pos2, pressed: bool) -> InputEvent {
        InputEvent::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn frame(
        ctx: &Context,
        canvas: &mut Canvas,
        s: &Song,
        v: &View,
        events: Vec<InputEvent>,
    ) -> Option<Value> {
        let mut edit = None;
        let _ = ctx.run(
            RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let r = ui.interact(v.field, Id::new("music"), Sense::click_and_drag());
                    edit = canvas.erase_input(s, v, &r).1;
                });
            },
        );
        edit
    }

    #[test]
    fn fast_sweep_from_empty_space_previews_then_commits_once() {
        let (s, mut v, mut c) = setup();
        v.layers = vec![0];
        let ctx = Context::default();
        let start = pos2(24., 85.);
        let end = pos2(190., 85.);
        let audio = pos2(190., 180.);
        frame(&ctx, &mut c, &s, &v, vec![moved(start)]);
        assert!(frame(&ctx, &mut c, &s, &v, vec![right(start, true)]).is_none());
        assert!(c.dragging());
        assert!(frame(
            &ctx,
            &mut c,
            &s,
            &v,
            vec![moved(end), moved(start), moved(end)]
        )
        .is_none());
        assert_eq!(c.eraser.len(), 2);
        let cmd = frame(
            &ctx,
            &mut c,
            &s,
            &v,
            vec![right(audio, false), moved(pos2(41., 125.))],
        );
        assert_eq!(
            cmd,
            Some(json!({"op":"erase","notes":["a","b"],"clips":["wave"]}))
        );
        assert!(!c.dragging());
        c.refresh(&s.tracks[0]);
        assert_eq!(c.eraser.len(), 0);
    }

    #[test]
    fn selection_box_cannot_reach_notes_outside_the_roll() {
        let (mut s, v, _) = setup();
        let note = &mut s.tracks[0].notes[0];
        let from = pos2(v.x(10), v.y(65));
        let to = pos2(v.x(80), v.y(55));
        assert!(v.box_hits(from, to, note));
        assert!(!v.box_hits(to, from, note));
        note.pitch = 56;
        assert!(!v.box_hits(from, to, note));
    }

    #[test]
    fn hit_follows_the_visible_note_even_when_ids_sort_in_reverse() {
        let (mut s, v, _) = setup();
        let notes = &mut s.tracks[0].notes;
        notes[0].start = 40;
        notes[0].end = 80;
        notes[1].start = 0;
        notes[1].end = 100;
        s.reindex();
        let pt = pos2(v.x(50), v.y(65));
        assert!(matches!(v.hit(&s, pt), Hit::Note(0, 0, _)));
        s.tracks[0].notes[1].start = 40;
        s.reindex();
        assert!(matches!(v.hit(&s, pt), Hit::Note(0, 1, _)));
    }

    #[test]
    fn erasing_a_long_note_repairs_pick_and_time_indexes_for_the_displaced_note() {
        let (mut s, v, _) = setup();
        s.tracks[0].notes[0].end = 160;
        s.tracks[0].notes[2].start = 80;
        s.tracks[0].notes[2].end = 82;
        s.tracks[0].notes[2].pitch = 65;
        s.reindex();
        assert_eq!(s.tracks[0].longest(), 140);
        for id in ["a", "off"] {
            s.reconcile(crate::session::Change {
                kind: "notes".into(),
                id: id.into(),
                object: Value::Null,
            })
            .unwrap();
            let t = &s.tracks[0];
            assert_eq!(t.longest(), 2);
            assert!(t.note_index(id).is_none());
            assert_eq!(t.visible(0, s.frames).count(), t.notes.len());
            let top = if id == "a" { "off" } else { "b" };
            assert!(
                matches!(v.hit(&s, pos2(v.x(81), v.y(65))), Hit::Note(0, j, _) if t.notes[j].id == top)
            );
        }
    }

    #[test]
    fn click_hits_the_top_note_and_cancel_discards_the_preview() {
        let (s, v, mut c) = setup();
        let ctx = Context::default();
        let at = pos2(41., 85.);
        frame(&ctx, &mut c, &s, &v, vec![moved(at)]);
        assert_eq!(
            frame(
                &ctx,
                &mut c,
                &s,
                &v,
                vec![right(at, true), right(at, false)]
            ),
            Some(json!({"op":"erase","notes":["a"],"clips":[]}))
        );
        c.refresh(&s.tracks[0]);
        frame(&ctx, &mut c, &s, &v, vec![right(at, true)]);
        assert!(c.eraser.notes.contains("a"));
        c.clear();
        assert!(frame(&ctx, &mut c, &s, &v, vec![right(at, false)]).is_none());
        assert_eq!(c.eraser.len(), 0);
    }

    #[test]
    fn diagonal_only_hits_the_line_and_other_tools_ignore_right_drags() {
        let (s, v, mut c) = setup();
        let ctx = Context::default();
        let start = pos2(21., 65.);
        let end = pos2(110., 154.);
        frame(&ctx, &mut c, &s, &v, vec![moved(start)]);
        let stroke = vec![right(start, true), moved(end), right(end, false)];
        assert_eq!(
            frame(&ctx, &mut c, &s, &v, stroke.clone()),
            Some(json!({"op":"erase","notes":["a","under"],"clips":[]}))
        );
        c.refresh(&s.tracks[0]);
        c.tool = Tool::Select;
        assert!(frame(&ctx, &mut c, &s, &v, stroke).is_none());
    }
}
