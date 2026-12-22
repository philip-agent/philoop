use super::pages::{self, at, click, settle, token};
use super::*;
use crate::editor::Focus;
use crate::windows::Win;

const BAR: u64 = 96000;
const TICKS: f64 = 3840.;

fn data(d: &Desktop) -> &authoring_bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

fn open() -> Desktop {
    let mut d = pages::open();
    front(&mut d);
    d
}

fn front(d: &mut Desktop) {
    d.app.show_pane(crate::editor::Pane::Playlist);
    d.app.editor.bottom.height = Some(165.);
    for _ in 0..3 {
        d.frame(vec![]);
    }
}

fn spot(d: &Desktop, track: u16, tick: f64) -> Pos2 {
    d.app.playlist_spot(track, tick)
}
fn ruler(d: &Desktop, tick: f64) -> Pos2 {
    d.app.playlist_ruler_spot(tick)
}

trait Hand {
    fn pause(&mut self);
    fn tap(&mut self, at: Pos2);
    fn tap_with(&mut self, at: Pos2, keys: Modifiers);
    fn sweep(&mut self, from: Pos2, to: Pos2, keys: Modifiers);
    fn right(&mut self, at: Pos2, pressed: bool);
    fn right_click(&mut self, at: Pos2);
    fn right_sweep(&mut self, from: Pos2, to: Pos2, keys: Modifiers);
    fn rename_to(&mut self, name: &str);
}

impl Hand for Desktop {
    fn pause(&mut self) {
        for _ in 0..24 {
            self.frame(vec![]);
        }
    }
    fn tap(&mut self, at: Pos2) {
        self.pause();
        self.motion(at);
        self.button(at, true);
        self.button(at, false);
        self.frame(vec![]);
    }
    fn tap_with(&mut self, at: Pos2, keys: Modifiers) {
        self.app.probes.modifiers = keys;
        self.tap(at);
        self.app.probes.modifiers = Modifiers::NONE;
    }
    fn sweep(&mut self, from: Pos2, to: Pos2, keys: Modifiers) {
        self.pause();
        self.app.probes.modifiers = keys;
        self.motion(from);
        self.button(from, true);
        self.motion(from + (to - from) * 0.5);
        self.motion(to);
        self.button(to, false);
        self.frame(vec![]);
        self.app.probes.modifiers = Modifiers::NONE;
    }
    fn right(&mut self, at: Pos2, pressed: bool) {
        self.frame(vec![
            Input::PointerMoved(at),
            Input::PointerButton {
                pos: at,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    fn right_click(&mut self, at: Pos2) {
        self.pause();
        self.right(at, true);
        self.right(at, false);
        self.frame(vec![]);
    }
    fn right_sweep(&mut self, from: Pos2, to: Pos2, keys: Modifiers) {
        self.pause();
        self.app.probes.modifiers = keys;
        self.motion(from);
        self.right(from, true);
        self.motion(from + (to - from) * 0.5);
        self.motion(to);
        self.right(to, false);
        self.frame(vec![]);
        self.app.probes.modifiers = Modifiers::NONE;
    }
    fn rename_to(&mut self, name: &str) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
        *self.app.playlist_typing().expect("a rename field") = name.into();
        self.frame(vec![]);
        self.key(Key::Enter, Modifiers::NONE);
    }
}

fn on_track(d: &Desktop, row: u16) -> Vec<u64> {
    let track = &data(d).view.tracks[usize::from(row - 1)].id;
    data(d)
        .view
        .clips
        .iter()
        .filter(|c| c.track == *track)
        .map(|c| c.tick)
        .collect()
}

fn undo(d: &mut Desktop) {
    let old = token(d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(d, &old);
}

fn hear(d: &mut Desktop) {
    let expected = d.reference();
    d.space();
    playing(d);
    compare(&d.pull(4800), &expected[..4800]);
    d.space();
}

fn double(d: &mut Desktop, at: Pos2) {
    d.pause();
    d.motion(at);
    for down in [true, false, true, false] {
        d.button(at, down);
    }
    d.frame(vec![]);
}

fn notes(d: &Desktop, clip: &str) -> usize {
    data(d)
        .view
        .clips
        .iter()
        .find(|c| c.id == clip)
        .unwrap()
        .notes
}

fn remove_note(d: &mut Desktop, clip: &str) {
    let old = token(d);
    d.app
        .fl_edit(json!({"op":"notes","clip":clip,"remove":["kick-0"]}));
    settle(d, &old);
    assert_eq!(notes(d, clip), 2);
}

#[test]
fn duplicate_and_shift_drag_copy_the_notes_and_only_linked_copies_follow_edits() {
    let mut d = open();
    let from = spot(&d, 1, TICKS / 2.);
    let to = spot(&d, 5, TICKS / 2.);
    let initial = d.reference();
    let t = token(&d);
    d.sweep(from, to, Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5), [0]);
    let copy = data(&d)
        .view
        .clips
        .iter()
        .find(|c| c.track == "pad")
        .unwrap()
        .id
        .clone();
    assert_eq!(d.app.editor.focus, Focus::Clip(copy.clone()));
    assert_eq!(d.app.editor.track, "pad");
    assert_ne!(initial, d.reference());
    hear(&mut d);
    remove_note(&mut d, &copy);
    assert_eq!(notes(&d, "kick.1"), 3);
    hear(&mut d);
    undo(&mut d);
    undo(&mut d);
    assert_eq!(d.reference(), initial);
    for (key, mods, linked) in [
        (Key::D, Modifiers::COMMAND, false),
        (Key::B, Modifiers::COMMAND, false),
        (Key::D, Modifiers::COMMAND | Modifiers::ALT, true),
    ] {
        d.tap(spot(&d, 1, 7.5 * TICKS));
        assert_eq!(d.app.playlist_picked(), ["kick.8"]);
        let t = token(&d);
        d.key(key, mods);
        settle(&mut d, &t);
        assert_eq!(on_track(&d, 1).last(), Some(&30720));
        assert_eq!(d.app.playlist_picked(), ["kick.9"]);
        assert_eq!(d.app.editor.focus, Focus::Clip("kick.9".into()));
        assert_eq!(data(&d).playlist.linked("kick.8"), linked);
        assert_eq!(data(&d).playlist.linked("kick.9"), linked);
        remove_note(&mut d, "kick.9");
        assert_eq!(notes(&d, "kick.8"), if linked { 2 } else { 3 });
        let frames = BAR as usize + 4800;
        let expected = d.played(7 * BAR, frames);
        d.app.song_position(7 * BAR);
        d.space();
        playing(&mut d);
        compare(&d.pull(frames), &expected);
        d.space();
        d.app.song_position(0);
        undo(&mut d);
        if linked {
            let t = token(&d);
            d.tap(spot(&d, 1, 8.5 * TICKS));
            d.key(Key::V, Modifiers::COMMAND | Modifiers::SHIFT);
            settle(&mut d, &t);
            assert!(!data(&d).playlist.linked("kick.8"));
            remove_note(&mut d, "kick.9");
            assert_eq!(notes(&d, "kick.8"), 3);
            undo(&mut d);
            undo(&mut d);
            assert!(data(&d).playlist.linked("kick.8"));
        }
        undo(&mut d);
        assert_eq!(on_track(&d, 1).len(), 8);
    }
}

#[test]
fn double_click_on_a_clip_or_an_empty_lane_opens_one_clip() {
    let mut d = open();
    d.key(Key::F9, Modifiers::NONE);
    d.frame(vec![]);
    assert!(at(&d, "tab-Piano roll").y > 930.);
    let hit = spot(&d, 1, TICKS / 2.);
    double(&mut d, hit);
    d.frame(vec![]);
    assert!(at(&d, "roll-body").y > at(&d, "dock-divider").y);
    assert_eq!(d.app.editor.clip.as_deref(), Some("kick.1"));
    assert_eq!(d.app.active_pane(), Some(crate::editor::Pane::PianoRoll));
    front(&mut d);
    let t = token(&d);
    let at = spot(&d, 5, 1100.);
    double(&mut d, at);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5), [960]);
    assert_eq!(d.app.editor.track, "pad");
    assert_eq!(d.app.editor.clip.as_deref(), Some("pad.1"));
    assert_eq!(d.app.active_pane(), Some(crate::editor::Pane::PianoRoll));
    assert_eq!(notes(&d, "pad.1"), 0);
    undo(&mut d);
    assert!(on_track(&d, 5).is_empty());
}

#[test]
fn paint_crosses_four_bars_as_one_edit() {
    let mut d = open();
    d.key(Key::B, Modifiers::NONE);
    let t = token(&d);
    d.sweep(
        spot(&d, 5, 100.),
        spot(&d, 5, 3. * TICKS + 200.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5), [0, 3840, 7680, 11520]);
    for c in data(&d).view.clips.iter().filter(|c| c.track == "pad") {
        assert_eq!((c.notes, c.length, c.linked), (0, 3840, false));
    }
    undo(&mut d);
    assert!(on_track(&d, 5).is_empty());
}

fn texts(d: &mut Desktop) -> Vec<String> {
    d.frame_output(vec![], false)
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

fn lock_writer(d: &Desktop) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(d.workspace()).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db
}

fn playing(d: &mut Desktop) {
    d.wait(|s| s.playing && !s.pending());
}

fn wav(path: &std::path::Path, frames: usize, level: f32) {
    std::fs::write(
        path,
        philoop::listen::wav(48000, &vec![[level; 2]; frames], false).unwrap(),
    )
    .unwrap();
}

#[test]
fn the_title_tools_and_snap_work_like_fl_studio() {
    let mut d = open();
    assert!(texts(&mut d).iter().any(|t| t == "Playlist - Arrangement"));
    assert_eq!(d.app.playlist_mode(), ("Draw", "Line"));
    for (key, tool) in [
        (Key::B, "Paint"),
        (Key::D, "Delete"),
        (Key::E, "Select"),
        (Key::P, "Draw"),
    ] {
        d.key(key, Modifiers::NONE);
        assert_eq!(d.app.playlist_mode().0, tool);
    }
    click(&mut d, "playlist-paint");
    assert_eq!(d.app.playlist_mode().0, "Paint");
    click(&mut d, "playlist-draw");
    assert_eq!(d.app.playlist_mode().0, "Draw");
    click(&mut d, "playlist-snap");
    d.frame(vec![]);
    click(&mut d, "playlist-snap-bar");
    assert_eq!(d.app.playlist_mode().1, "Bar");
    let t = token(&d);
    d.tap(spot(&d, 5, 2. * TICKS + 2000.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5), [7680]);
    let t = token(&d);
    d.tap_with(spot(&d, 6, 1234.), Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 6), [1234]);
    d.app.show_pane(crate::editor::Pane::Mixer);
    d.frame(vec![]);
    d.key(Key::D, Modifiers::NONE);
    assert_eq!(d.app.playlist_mode().0, "Draw");
}

#[test]
fn draw_clicks_snap_and_drags_move_empty_clips() {
    let mut d = open();
    let t = token(&d);
    d.tap(spot(&d, 5, 1000.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5), [960]);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(on_track(&d, 5).is_empty());
    let t = token(&d);
    d.sweep(spot(&d, 7, 100.), spot(&d, 5, 4000.), Modifiers::NONE);
    settle(&mut d, &t);
    assert!(on_track(&d, 7).is_empty());
    assert_eq!(on_track(&d, 5), [3840]);
    let t = token(&d);
    d.pause();
    let from = spot(&d, 6, 100.);
    d.motion(from);
    d.button(from, true);
    d.motion(from + vec2(40., 0.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(from + vec2(60., 0.), false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    assert!(on_track(&d, 6).is_empty());
}

#[test]
fn drag_a_clip_in_time_and_across_tracks_and_shift_drag_copies_it() {
    let mut d = open();
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    let t = token(&d);
    let from = spot(&d, 2, TICKS / 2.);
    d.sweep(from, from + vec2(bar, 2. * 54.), Modifiers::NONE);
    settle(&mut d, &t);
    let moved = &data(&d).playlist.placements["snare.1"];
    assert_eq!((moved.tick, moved.track.as_str()), (3840, "keys"));
    assert_eq!(on_track(&d, 2).first().copied(), Some(3840));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    let back = &data(&d).playlist.placements["snare.1"];
    assert_eq!((back.tick, back.track.as_str()), (0, "snare"));
    let t = token(&d);
    let from = spot(&d, 2, 3. * TICKS + TICKS / 2.);
    d.sweep(from, from + vec2(2., 54.), Modifiers::NONE);
    settle(&mut d, &t);
    let down = &data(&d).playlist.placements["snare.4"];
    assert_eq!((down.tick, down.track.as_str()), (11520, "hat"));
    let t = token(&d);
    let from = spot(&d, 2, TICKS + TICKS / 2.);
    d.sweep(from, from + vec2(0., 3. * 54.), Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["snare.2"].track, "snare");
    assert_eq!(on_track(&d, 5), [3840]);
    let t = token(&d);
    d.pause();
    let from = spot(&d, 1, TICKS / 2.);
    d.motion(from);
    d.button(from, true);
    d.motion(from + vec2(30., 80.));
    d.key(Key::Escape, Modifiers::NONE);
    d.motion(from + vec2(60., 120.));
    d.button(from + vec2(60., 120.), false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    let kept = &data(&d).playlist.placements["kick.1"];
    assert_eq!((kept.tick, kept.track.as_str()), (0, "kick"));
}

#[test]
fn right_click_deletes_and_a_right_drag_or_the_delete_tool_sweeps_several() {
    let mut d = open();
    let t = token(&d);
    d.right_click(spot(&d, 2, TICKS / 2.));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("snare.1"));
    assert!(!data(&d).playlist.patterns.contains_key("snare.1"));
    let t = token(&d);
    let (from, to) = (spot(&d, 1, 1.5 * TICKS), spot(&d, 1, 3.5 * TICKS));
    d.pause();
    d.right(from, true);
    d.frame(vec![Input::PointerMoved(from + (to - from) * 0.5)]);
    d.frame(vec![Input::PointerMoved(to)]);
    d.right(to, false);
    d.frame(vec![]);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1), [0, 15360, 19200, 23040, 26880]);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1).len(), 8);
    let t = token(&d);
    d.pause();
    d.right(from, true);
    d.frame(vec![Input::PointerMoved(to)]);
    d.key(Key::Escape, Modifiers::NONE);
    d.right(to, false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    d.key(Key::D, Modifiers::NONE);
    let t = token(&d);
    d.tap(spot(&d, 2, 7.5 * TICKS));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("snare.8"));
    let t = token(&d);
    d.sweep(
        spot(&d, 2, 4.5 * TICKS),
        spot(&d, 2, 6.5 * TICKS),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2), [3840, 7680, 11520]);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2).len(), 6);
}

#[test]
fn ctrl_drag_box_selects_for_the_agent_and_delete_removes_the_selection() {
    let mut d = open();
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    d.sweep(
        spot(&d, 1, 1.5 * TICKS) - vec2(0., 20.),
        spot(&d, 2, 2.5 * TICKS),
        Modifiers::COMMAND,
    );
    let mut picked = d.app.playlist_picked();
    picked.sort();
    assert_eq!(picked, ["kick.2", "kick.3", "snare.2", "snare.3"]);
    assert_eq!(d.app.editor.focus, Focus::Clip("kick.2".into()));
    assert!(texts(&mut d).iter().any(|t| t == "Clip selected"));
    let t = token(&d);
    let from = spot(&d, 1, 2.5 * TICKS);
    d.sweep(from, from + vec2(0., 4. * 54.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5), [3840, 7680]);
    assert_eq!(on_track(&d, 6), [3840, 7680]);
    let t = token(&d);
    d.key(Key::Delete, Modifiers::NONE);
    settle(&mut d, &t);
    assert!(on_track(&d, 5).is_empty() && on_track(&d, 6).is_empty());
    assert!(d.app.playlist_picked().is_empty());
    assert_eq!(d.app.editor.focus, Focus::None);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5).len(), 2);
    d.key(Key::E, Modifiers::NONE);
    d.tap(spot(&d, 1, 0.5 * TICKS));
    assert_eq!(d.app.playlist_picked(), ["kick.1"]);
    d.tap_with(spot(&d, 2, 0.5 * TICKS), Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked(), ["kick.1", "snare.1"]);
    assert_eq!(d.app.editor.focus, Focus::Clip("kick.1".into()));
    d.tap_with(spot(&d, 1, 0.5 * TICKS), Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked(), ["snare.1"]);
    assert_eq!(d.app.editor.focus, Focus::Clip("snare.1".into()));
    d.tap(spot(&d, 9, 0.5 * TICKS));
    assert!(d.app.playlist_picked().is_empty());
    assert_eq!(d.app.editor.focus, Focus::None);
    d.app.focus(Focus::Track("kick".into()));
    d.tap(spot(&d, 9, 0.5 * TICKS));
    assert_eq!(d.app.editor.focus, Focus::Track("kick".into()));
}

#[test]
fn clip_menu_actions_address_the_clicked_clip() {
    let mut d = open();
    for (key, linked) in [("duplicate", false), ("linked", true)] {
        click(&mut d, "clip-menu-kick.8");
        let t = token(&d);
        click(&mut d, &format!("clip-menu-{key}"));
        settle(&mut d, &t);
        assert_eq!(on_track(&d, 1).len(), 9);
        assert_eq!(data(&d).playlist.linked("kick.8"), linked);
        if linked {
            click(&mut d, "clip-menu-kick.9");
            let t = token(&d);
            click(&mut d, "clip-menu-unlink");
            settle(&mut d, &t);
            assert!(!data(&d).playlist.linked("kick.9"));
            undo(&mut d);
        }
        undo(&mut d);
    }
    click(&mut d, "clip-menu-kick.1");
    click(&mut d, "clip-menu-rename");
    let t = token(&d);
    d.rename_to("Ending");
    settle(&mut d, &t);
    assert_eq!(data(&d).view.clips[0].name, "Ending");
    undo(&mut d);
    click(&mut d, "clip-menu-kick.1");
    click(&mut d, "clip-menu-color");
    let t = token(&d);
    d.app.editor.rename.color = Some("#226699".into());
    d.rename_to("Kick");
    settle(&mut d, &t);
    assert_eq!(data(&d).view.clips[0].color.as_deref(), Some("#226699"));
    undo(&mut d);
    click(&mut d, "clip-menu-kick.1");
    let t = token(&d);
    click(&mut d, "clip-menu-mute");
    settle(&mut d, &t);
    assert!(data(&d).view.clips[0].mute);
    hear(&mut d);
    undo(&mut d);
    click(&mut d, "clip-menu-kick.1");
    let t = token(&d);
    click(&mut d, "clip-menu-delete");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.patterns.contains_key("kick.1"));
    undo(&mut d);
    d.key(Key::F9, Modifiers::NONE);
    d.frame(vec![]);
    assert!(d.app.editor.bottom.collapsed);
    click(&mut d, "clip-menu-kick.1");
    click(&mut d, "clip-menu-edit");
    assert!(!d.app.editor.bottom.collapsed);
    assert_eq!(d.app.editor.clip.as_deref(), Some("kick.1"));
    assert_eq!(d.app.active_pane(), Some(crate::editor::Pane::PianoRoll));
}

fn output_menu(d: &mut Desktop, id: &str) {
    d.right_click(at(d, &format!("track-{id}")));
    d.motion(at(d, "track-menu-output"));
    d.pause();
}

fn headers(d: &Desktop, rows: &[(&str, usize)]) {
    let x = at(d, &format!("track-{}", rows[0].0)).x;
    let step = at(
        d,
        &format!("track-{}", rows.iter().find(|r| r.1 == 1).unwrap().0),
    )
    .x - x;
    assert!(step > 0.);
    for (i, (id, depth)) in rows.iter().enumerate() {
        let p = at(d, &format!("track-{id}"));
        assert!((p.x - (x + *depth as f32 * step)).abs() < 1., "{id}");
        assert!((p.y - spot(d, i as u16 + 1, 0.).y).abs() < 22., "{id}");
    }
}

fn nested_drums() -> Desktop {
    let mut d = open();
    for op in [
        json!({"op":"group_tracks","id":"drums","tracks":["kick","snare","hat"]}),
        json!({"op":"group_tracks","id":"kit","tracks":["kick","snare"]}),
        json!({"op":"track","track":"kit","gain":0.25}),
    ] {
        let old = token(&d);
        d.app.fl_edit(op);
        settle(&mut d, &old);
    }
    d
}

fn fold(d: &mut Desktop, bus: &str) {
    let old = token(d);
    click(d, &format!("track-fold-{bus}"));
    settle(d, &old);
}

#[test]
fn nested_folds_hide_the_whole_branch_and_survive_save_reopen_and_undo() {
    let mut d = nested_drums();
    headers(
        &d,
        &[
            ("drums", 0),
            ("kit", 1),
            ("kick", 2),
            ("snare", 2),
            ("hat", 1),
            ("keys", 0),
        ],
    );
    d.tap_with(spot(&d, 3, TICKS / 2.), Modifiers::COMMAND);
    assert_eq!(d.app.playlist_picked(), ["kick.1"]);
    fold(&mut d, "kit");
    assert!(d.app.playlist_picked().is_empty());
    assert_eq!(d.app.editor.track, "kit");
    assert_eq!(d.app.editor.focus, Focus::Track("kit".into()));
    headers(&d, &[("drums", 0), ("kit", 1), ("hat", 1), ("keys", 0)]);
    assert!(texts(&mut d).iter().any(|s| s == "2 tracks"));
    fold(&mut d, "drums");
    d.app.pages.probes.clear();
    d.frame(vec![]);
    for key in [
        "track-kit",
        "track-kick",
        "track-snare",
        "track-hat",
        "clip-menu-kick.1",
    ] {
        assert!(!d.app.pages.probes.contains_key(key), "{key}");
    }
    d.tap(at(&d, "track-drums"));
    d.tap_with(at(&d, "track-keys"), Modifiers::SHIFT);
    assert_eq!(d.app.editor.tracks, ["drums".into(), "keys".into()].into());
    d.tap_with(spot(&d, 2, TICKS / 2.), Modifiers::COMMAND);
    assert_eq!(d.app.playlist_picked(), ["keys.1"]);
    d.key(Key::A, Modifiers::COMMAND);
    let picked = d.app.playlist_picked();
    assert_eq!(picked.len(), 8);
    assert!(picked.iter().all(|id| id.starts_with("keys.")));
    hear(&mut d);
    d.save_song();
    let Desktop { app, dir } = d;
    drop(app);
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":dir.path().join("test.phlp"),"work_root":dir.path().join("Working")}),
        Output::Manual,
    ).unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|s| !s.opening() && s.song.is_some());
    front(&mut d);
    assert!(data(&d).view.tracks[0].folded);
    assert!(!d.app.pages.probes.contains_key("track-kit"));
    fold(&mut d, "drums");
    headers(&d, &[("drums", 0), ("kit", 1), ("hat", 1), ("keys", 0)]);
    fold(&mut d, "kit");
    headers(
        &d,
        &[
            ("drums", 0),
            ("kit", 1),
            ("kick", 2),
            ("snare", 2),
            ("hat", 1),
        ],
    );
    undo(&mut d);
    headers(&d, &[("drums", 0), ("kit", 1), ("hat", 1), ("keys", 0)]);
    undo(&mut d);
    assert!(data(&d).view.tracks[0].folded);
    hear(&mut d);
}

#[test]
fn nested_folds_leave_draw_and_file_drops_on_the_visible_lanes() {
    let mut d = nested_drums();
    fold(&mut d, "drums");
    let old = token(&d);
    d.tap(spot(&d, 3, 100.));
    settle(&mut d, &old);
    assert_eq!(on_track(&d, 7), [0]);
    undo(&mut d);
    let path = d.dir.path().join("take.wav");
    wav(&path, 4800, 0.125);
    for tick in [0., TICKS] {
        let old = token(&d);
        d.files(Some(spot(&d, 6, tick)), std::slice::from_ref(&path), true);
        settle(&mut d, &old);
        assert_eq!(data(&d).view.tracks.len(), 10);
        assert_eq!(
            data(&d).view.audio.last().unwrap().track,
            data(&d).view.tracks[9].id
        );
    }
    assert_eq!(data(&d).view.audio.len(), 2);
    hear(&mut d);
    let id = &data(&d).view.tracks[9].id;
    let header = at(&d, &format!("track-{id}"));
    d.sweep(header, at(&d, "track-drums"), Modifiers::NONE);
    pages::saved(&mut d);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    for audio in &data(&d).view.audio {
        assert!(!d
            .app
            .pages
            .probes
            .contains_key(&format!("audio-{}", audio.id)));
    }
    assert_eq!(data(&d).view.tracks[5].output, "drums");
    hear(&mut d);
    undo(&mut d);
    assert_eq!(
        at(&d, &format!("audio-{}", data(&d).view.audio[0].id)).y,
        spot(&d, 6, 0.).y
    );
    undo(&mut d);
    undo(&mut d);
}

#[test]
fn nested_master_and_delete_keep_sibling_order_and_undo_restores_the_route() {
    let mut d = nested_drums();
    let original = d.reference();
    output_menu(&mut d, "kick");
    click(&mut d, "track-menu-output-backing");
    pages::saved(&mut d);
    headers(
        &d,
        &[
            ("drums", 0),
            ("kit", 1),
            ("snare", 2),
            ("hat", 1),
            ("kick", 0),
            ("keys", 0),
        ],
    );
    assert_eq!(data(&d).view.tracks[4].output, "backing");
    assert_ne!(original[..4800], d.reference()[..4800]);
    hear(&mut d);
    undo(&mut d);
    fold(&mut d, "kit");
    d.right_click(at(&d, "track-kit"));
    click(&mut d, "track-menu-delete");
    pages::saved(&mut d);
    headers(
        &d,
        &[
            ("drums", 0),
            ("kick", 1),
            ("snare", 1),
            ("hat", 1),
            ("keys", 0),
        ],
    );
    assert_eq!(data(&d).view.tracks[1].output, "drums");
    hear(&mut d);
    undo(&mut d);
    assert!(data(&d).view.tracks[1].folded);
    assert_eq!(data(&d).view.tracks[2].output, "kit");
    assert_eq!(original[..4800], d.reference()[..4800]);
    hear(&mut d);
}

#[test]
fn nested_header_drops_and_keys_count_folded_members_and_move_whole_buses() {
    let mut d = nested_drums();
    let old = token(&d);
    d.sweep(at(&d, "track-drums"), at(&d, "track-kit"), Modifiers::NONE);
    pages::saved(&mut d);
    assert_eq!(token(&d), old);
    let snare = at(&d, "track-snare");
    d.sweep(snare, snare + vec2(0., 22.), Modifiers::NONE);
    pages::saved(&mut d);
    assert_eq!(token(&d), old);
    let from = at(&d, "track-keys");
    d.sweep(from, at(&d, "track-kit"), Modifiers::NONE);
    pages::saved(&mut d);
    assert_eq!(data(&d).view.tracks[4].id, "keys");
    assert_eq!(data(&d).view.tracks[4].output, "kit");
    hear(&mut d);
    undo(&mut d);
    let before =
        |d: &Desktop, row| pos2(from.x, (spot(d, row, 0.).y + spot(d, row - 1, 0.).y) / 2.);
    d.sweep(from, before(&d, 4), Modifiers::NONE);
    pages::saved(&mut d);
    headers(
        &d,
        &[
            ("drums", 0),
            ("kit", 1),
            ("kick", 2),
            ("keys", 2),
            ("snare", 2),
            ("hat", 1),
        ],
    );
    hear(&mut d);
    undo(&mut d);
    fold(&mut d, "kit");
    d.sweep(at(&d, "track-kit"), before(&d, 4), Modifiers::NONE);
    pages::saved(&mut d);
    headers(&d, &[("drums", 0), ("hat", 1), ("kit", 0), ("keys", 0)]);
    assert_eq!(data(&d).view.tracks[3].output, "kit");
    assert_eq!(data(&d).view.tracks[4].id, "snare");
    hear(&mut d);
    undo(&mut d);
    d.tap(at(&d, "track-hat"));
    let old = token(&d);
    d.key(Key::ArrowUp, Modifiers::ALT);
    settle(&mut d, &old);
    assert_eq!(data(&d).view.tracks[3].id, "hat");
    assert_eq!(data(&d).view.tracks[3].output, "kit");
    headers(&d, &[("drums", 0), ("kit", 1), ("keys", 0)]);
    hear(&mut d);
    undo(&mut d);
    d.tap(at(&d, "track-kit"));
    let old = token(&d);
    d.key(Key::ArrowDown, Modifiers::ALT);
    settle(&mut d, &old);
    headers(&d, &[("drums", 0), ("hat", 1), ("kit", 0), ("keys", 0)]);
    hear(&mut d);
    undo(&mut d);
}

#[test]
fn headers_select_group_and_move_tracks_with_their_strips() {
    let mut d = open();
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"group_tracks","id":"mix","tracks":["kick","snare","hat"]}));
    settle(&mut d, &t);
    d.tap(at(&d, "track-kick"));
    d.tap_with(at(&d, "track-hat"), Modifiers::SHIFT);
    assert_eq!(d.app.editor.tracks.len(), 3);
    d.tap_with(at(&d, "track-snare"), Modifiers::COMMAND);
    assert_eq!(
        d.app.editor.tracks,
        ["kick".to_owned(), "hat".to_owned()].into()
    );
    let t = token(&d);
    d.key(Key::G, Modifiers::COMMAND);
    settle(&mut d, &t);
    let tracks = &data(&d).view.tracks;
    assert_eq!(tracks[1].kind, philoop_music::playlist::Kind::Bus);
    assert_eq!(tracks[1].output, "mix");
    assert_eq!(tracks[2].output, tracks[1].id);
    assert_eq!(tracks[3].output, tracks[1].id);
    assert_eq!(tracks[4].output, "mix");
    let bus = tracks[1].id.clone();
    headers(
        &d,
        &[
            ("mix", 0),
            (&bus, 1),
            ("kick", 2),
            ("hat", 2),
            ("snare", 1),
            ("keys", 0),
        ],
    );
    hear(&mut d);
    let t = token(&d);
    d.tap(spot(&d, 1, TICKS / 2.));
    d.sweep(
        spot(&d, 3, TICKS / 2.),
        spot(&d, 2, TICKS / 2.),
        Modifiers::NONE,
    );
    pages::saved(&mut d);
    assert_eq!(token(&d), t);
    undo(&mut d);
    undo(&mut d);
    assert_eq!(data(&d).view.tracks[0].id, "kick");
    d.tap(at(&d, "track-snare"));
    for (key, index) in [(Key::ArrowUp, 0), (Key::ArrowDown, 1)] {
        let t = token(&d);
        d.key(key, Modifiers::ALT);
        settle(&mut d, &t);
        assert_eq!(data(&d).view.tracks[index].id, "snare");
        assert_eq!(d.app.song.as_ref().unwrap().tracks[index + 1].id, "snare");
        assert_eq!(d.app.editor.track, "snare");
    }
    undo(&mut d);
    undo(&mut d);
    let t = token(&d);
    d.key(Key::B, Modifiers::COMMAND | Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.tracks[2].name, "Snare #2");
    assert_eq!(on_track(&d, 3).len(), 8);
    assert!(!data(&d).playlist.linked("snare.1"));
    hear(&mut d);
    undo(&mut d);
    d.right_click(at(&d, "track-snare"));
    click(&mut d, "track-menu-rename");
    let t = token(&d);
    d.rename_to("Rim");
    settle(&mut d, &t);
    assert_eq!(data(&d).view.tracks[1].name, "Rim");
    undo(&mut d);
    d.right_click(at(&d, "track-snare"));
    let t = token(&d);
    click(&mut d, "track-menu-delete");
    settle(&mut d, &t);
    assert_eq!(data(&d).view.tracks[1].id, "hat");
    assert!(!data(&d).playlist.placements.contains_key("snare.1"));
    hear(&mut d);
    undo(&mut d);
    d.tap(at(&d, "track-instrument-snare"));
    assert!(d
        .app
        .editor
        .windows
        .is_visible(&Win::Instrument("snare".into())));
}

#[test]
fn add_menu_and_output_choices_only_offer_routes_without_feedback() {
    let mut d = open();
    click(&mut d, "playlist-add-track");
    click(&mut d, "track-menu-add-bus");
    pages::saved(&mut d);
    let target = data(&d).view.tracks[7].id.clone();
    assert!(!d
        .app
        .pages
        .probes
        .contains_key(&format!("track-fold-{target}")));
    d.sweep(
        at(&d, "track-kick"),
        at(&d, &format!("track-{target}")),
        Modifiers::NONE,
    );
    pages::saved(&mut d);
    assert_eq!(data(&d).view.tracks[7].output, target);
    hear(&mut d);
    undo(&mut d);
    output_menu(&mut d, "kick");
    click(&mut d, &format!("track-menu-output-{target}"));
    pages::saved(&mut d);
    assert_eq!(data(&d).view.tracks[7].output, target);
    assert!(at(&d, "track-kick").x > at(&d, &format!("track-{target}")).x);
    hear(&mut d);
    output_menu(&mut d, "kick");
    click(&mut d, "track-menu-output-new");
    pages::saved(&mut d);
    let bus = data(&d).view.tracks[7].id.clone();
    assert_eq!(data(&d).view.tracks[7].output, target);
    assert_eq!(data(&d).view.tracks[8].output, bus);
    hear(&mut d);
    let old = token(&d);
    output_menu(&mut d, &target);
    click(&mut d, &format!("track-menu-output-{bus}"));
    pages::saved(&mut d);
    assert_eq!(token(&d), old);
    assert_eq!(data(&d).view.tracks[6].output, "backing");
    d.key(Key::Escape, Modifiers::NONE);
    d.key(Key::Escape, Modifiers::NONE);
    undo(&mut d);
    undo(&mut d);
    undo(&mut d);
    assert_eq!(data(&d).view.tracks.len(), 7);
}

#[test]
fn header_instrument_menu_keeps_clips_and_effects() {
    let mut d = open();
    let original = d.reference();
    d.right_click(at(&d, "track-keys"));
    d.motion(at(&d, "track-menu-instrument"));
    d.pause();
    click(&mut d, "track-menu-sampler");
    pages::saved(&mut d);
    let track = &data(&d).view.tracks[3];
    assert!(track.instrument.as_ref().unwrap().sample.is_none());
    assert_eq!(track.strip.effects[0].0, "colour");
    assert_eq!(on_track(&d, 4).len(), 8);
    assert_ne!(original, d.reference());
    hear(&mut d);
    undo(&mut d);
    assert_eq!(original, d.reference());
}

#[test]
fn duplicate_a_phrase_after_its_end_then_unlink_both_sides_together() {
    let mut d = open();
    d.sweep(
        spot(&d, 1, 6.5 * TICKS),
        spot(&d, 2, 7.5 * TICKS),
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.playlist_picked().len(), 4);
    d.key(Key::D, Modifiers::COMMAND | Modifiers::ALT);
    pages::saved(&mut d);
    for row in [1, 2] {
        assert_eq!(on_track(&d, row)[8..], [30720, 34560]);
    }
    for id in [
        "kick.7", "kick.8", "kick.9", "kick.10", "snare.7", "snare.8", "snare.9", "snare.10",
    ] {
        assert!(data(&d).playlist.linked(id));
        assert!(at(&d, &format!("clip-linked-{id}")).is_finite());
    }
    d.key(Key::A, Modifiers::COMMAND);
    d.key(Key::V, Modifiers::COMMAND | Modifiers::SHIFT);
    pages::saved(&mut d);
    assert!(data(&d).view.clips.iter().all(|c| !c.linked));
    undo(&mut d);
    assert!(data(&d).playlist.linked("kick.7"));
    undo(&mut d);
    assert_eq!(data(&d).view.clips.len(), 32);
}

#[test]
fn header_mute_and_solo_are_independent_and_reversible() {
    let mut d = open();
    let before = d.reference();
    let t = token(&d);
    d.tap(at(&d, "track-mute-kick"));
    settle(&mut d, &t);
    assert!(data(&d).view.tracks[0].strip.mute);
    assert_ne!(d.reference(), before);
    hear(&mut d);
    for (id, mods, expected) in [
        ("snare", Modifiers::NONE, vec!["snare"]),
        ("hat", Modifiers::COMMAND, vec!["snare", "hat"]),
        ("snare", Modifiers::COMMAND, vec!["hat"]),
        ("keys", Modifiers::NONE, vec!["keys"]),
    ] {
        let t = token(&d);
        d.tap_with(at(&d, &format!("track-solo-{id}")), mods);
        settle(&mut d, &t);
        let solo: Vec<_> = data(&d)
            .view
            .tracks
            .iter()
            .filter(|t| t.solo)
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(solo, expected);
        hear(&mut d);
    }
    let t = token(&d);
    d.right_click(at(&d, "track-mute-snare"));
    settle(&mut d, &t);
    assert!(data(&d).view.tracks[1].solo);
    assert!(!data(&d).view.tracks[3].solo);
    assert!(data(&d).view.tracks[0].strip.mute);
    for _ in 0..6 {
        undo(&mut d);
    }
    assert_eq!(d.reference(), before);
}
#[test]
fn markers_add_rename_move_and_delete() {
    let mut d = open();
    d.tap(ruler(&d, 2. * TICKS));
    assert_eq!(d.app.position, 2 * BAR);
    let t = token(&d);
    d.key(Key::T, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.markers.get("Marker 1"), Some(&7680));
    d.right_click(at(&d, "marker-Turn"));
    d.frame(vec![]);
    click(&mut d, "marker-rename");
    let t = token(&d);
    d.rename_to("Chorus");
    settle(&mut d, &t);
    let markers = &data(&d).playlist.markers;
    assert_eq!(
        (markers.get("Chorus"), markers.get("Turn")),
        (Some(&15360), None)
    );
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    let t = token(&d);
    let held = at(&d, "marker-Chorus");
    d.sweep(held, held + vec2(2. * bar, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.markers["Chorus"], 23040);
    let t = token(&d);
    d.pause();
    let held = at(&d, "marker-Chorus");
    d.motion(held);
    d.button(held, true);
    d.motion(held - vec2(bar, 0.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(held - vec2(bar, 0.), false);
    (0..30).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    d.tap(at(&d, "marker-Chorus"));
    assert_eq!(d.app.position, 6 * BAR);
    d.right_click(at(&d, "marker-Chorus"));
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "marker-delete");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.markers.contains_key("Chorus"));
    d.right_click(ruler(&d, 3. * TICKS));
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "ruler-add-marker");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.markers.get("Marker 2"), Some(&11520));
}

#[test]
fn scrolling_reaches_the_drop_area_and_ctrl_wheel_zooms_around_the_pointer() {
    let mut d = open();
    for _ in 0..12 {
        let t = token(&d);
        d.app
            .fl_edit_later(json!({"op":"add_track","kind":"instrument"}));
        settle(&mut d, &t);
    }
    d.motion(spot(&d, 3, TICKS));
    for _ in 0..8 {
        d.frame(vec![Input::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0., -4000.),
            modifiers: Modifiers::NONE,
        }]);
        (0..20).for_each(|_| d.frame(vec![]));
    }
    let last = at(&d, "playlist-add-track");
    let window = d.app.editor.playlist_rect;
    assert!(window.contains(last), "{last:?}");
    let t = token(&d);
    d.tap(spot(&d, 19, 100.));
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 19), [0]);
    let thumb = at(&d, "playlist-vthumb");
    d.sweep(thumb, thumb - vec2(0., 2000.), Modifiers::NONE);
    d.app.pages.probes.remove("track-kick");
    d.frame(vec![]);
    assert!((at(&d, "track-kick").y - spot(&d, 1, 0.).y).abs() < 22.);
    let (zoom, _) = d.app.playlist_zoom();
    let under = spot(&d, 2, 5. * TICKS);
    d.motion(under);
    d.frame(vec![Input::Zoom(2.)]);
    d.frame(vec![]);
    assert_eq!(d.app.playlist_zoom().0, 2. * zoom);
    assert!((spot(&d, 2, 5. * TICKS).x - under.x).abs() < 0.01);
    d.frame(vec![Input::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0., -400.),
        modifiers: Modifiers::SHIFT,
    }]);
    (0..20).for_each(|_| d.frame(vec![]));
    assert!(spot(&d, 2, 5. * TICKS).x < under.x - 300.);
}

#[test]
fn ctrl_l_loops_the_selected_clips_as_a_song_range() {
    let mut d = open();
    let file = d.dir.path().join("sound.wav");
    wav(&file, 24007, 0.125);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":3 * BAR}));
    settle(&mut d, &t);
    d.key(Key::E, Modifiers::NONE);
    d.tap(at(&d, "audio-sound"));
    d.tap_with(spot(&d, 1, 1.5 * TICKS), Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked().len(), 2);
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND);
    let range = [BAR, 3 * BAR + 24007];
    assert_eq!(d.app.range, Some(range));
    assert_eq!(d.app.position, BAR);
    assert!(d.app.repeat);
    assert_eq!(token(&d), t);
    let n = (range[1] - range[0]) as usize;
    let expected = d.looped(range, 2 * n);
    compare(&expected[..n], &d.played(range[0], n));
    d.space();
    playing(&mut d);
    compare(&d.pull(2 * n), &expected);
    d.space();
    d.tap(spot(&d, 5, 0.5 * TICKS));
    assert!(d.app.playlist_picked().is_empty());
    d.tap(ruler(&d, 2. * TICKS));
    d.key(Key::L, Modifiers::COMMAND);
    assert_eq!(d.app.range, Some(range));
    assert_eq!(d.app.position, 2 * BAR);
    undo(&mut d);
    assert!(data(&d).view.audio.is_empty());
    d.tap(spot(&d, 2, 3.5 * TICKS));
    d.tap_with(spot(&d, 1, 0.5 * TICKS), Modifiers::SHIFT);
    click(&mut d, "repeat");
    d.key(Key::L, Modifiers::COMMAND);
    assert_eq!(d.app.range, Some([0, 4 * BAR]));
    assert_eq!(d.app.position, 0);
    assert!(!d.app.repeat);
}

#[test]
fn the_playlist_ruler_clips_and_stop_work_like_fl_studio() {
    let mut d = open();
    let [one, two, three, four, five] = [0., 1., 2., 3., 4.].map(|bar| ruler(&d, bar * TICKS));
    let one = one + vec2(2., 0.);
    d.sweep(two, four, Modifiers::NONE);
    assert_eq!(d.app.range, None);
    assert_eq!(d.app.position, 3 * BAR);
    d.sweep(two, four, Modifiers::COMMAND);
    assert_eq!(d.app.range, Some([BAR, 3 * BAR]));
    assert_eq!(d.app.position, BAR);
    d.tap(three);
    assert_eq!(d.app.position, 2 * BAR);
    d.tap(five);
    assert_eq!(d.app.position, 2 * BAR);
    d.tap(one);
    assert_eq!(d.app.position, BAR);
    assert_eq!(d.app.range, Some([BAR, 3 * BAR]));
    d.space();
    playing(&mut d);
    d.tap(three);
    assert_eq!(d.app.range, Some([BAR, 3 * BAR]));
    d.pause();
    for _ in 0..2 {
        d.button(three, true);
        d.button(three, false);
    }
    d.frame(vec![]);
    assert_eq!(d.app.range, None);
    assert!(d.app.playing);
    playing(&mut d);
    d.sweep(two, four, Modifiers::COMMAND);
    assert!(d.app.range.is_some());
    d.tap_with(three, Modifiers::COMMAND);
    assert_eq!(d.app.range, None);
    assert!(d.app.playing);
    d.space();
    assert!(!d.app.playing);
    d.tap(four);
    assert_eq!(d.app.position, 3 * BAR);
    d.space();
    playing(&mut d);
    d.pull(4800);
    d.space();
    assert!(!d.app.playing);
    assert_eq!(d.app.position, 3 * BAR);
    d.sweep(two, four, Modifiers::COMMAND);
    d.tap(three);
    d.space();
    playing(&mut d);
    d.pull(4800);
    d.space();
    assert_eq!(d.app.position, 2 * BAR);
    assert_eq!(d.app.range, Some([BAR, 3 * BAR]));
    let t = token(&d);
    d.right_click(spot(&d, 1, TICKS / 2.));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("kick.1"));
    let width = |d: &Desktop| ruler(d, TICKS).x - ruler(d, 0.).x;
    let before = width(&d);
    let under = spot(&d, 3, 2. * TICKS);
    d.motion(under);
    d.frame(vec![Input::Zoom(1.5)]);
    d.frame(vec![]);
    assert!(
        (width(&d) - before * 1.5).abs() < 0.01,
        "{before} {}",
        width(&d)
    );
    assert!((spot(&d, 3, 2. * TICKS).x - under.x).abs() < 0.01);
}

#[test]
fn dragging_the_ruler_while_playing_moves_the_song_as_it_goes() {
    let mut d = Desktop::open("basic", Output::Manual);
    front(&mut d);
    let r = d.reference();
    d.space();
    playing(&mut d);
    compare(&d.pull(1000), &r[..1000]);
    let [two, three, four] = [240., 480., 720.].map(|tick| ruler(&d, tick));
    d.pause();
    d.app.probes.modifiers = Modifiers::ALT;
    d.motion(three);
    d.button(three, true);
    assert_eq!(d.app.position, 12000);
    compare(&d.pull(500), &r[12000..12500]);
    d.motion(two);
    assert_eq!(d.app.position, 6000);
    compare(&d.pull(500), &r[6000..6500]);
    d.motion(four);
    compare(&d.pull(500), &r[18000..18500]);
    d.button(four, false);
    d.frame(vec![]);
    compare(&d.pull(500), &r[18500..19000]);
    d.pause();
    d.motion(two);
    d.button(two, true);
    compare(&d.pull(500), &r[6000..6500]);
    d.button(two, false);
    d.frame(vec![]);
    d.app.probes.modifiers = Modifiers::NONE;
    compare(&d.pull(500), &r[6500..7000]);
    assert!(d.app.playing);
    d.space();
    assert_eq!(d.app.position, 6000);
}

#[test]
fn a_sample_dropped_while_playing_plays_on_from_where_the_song_is() {
    let mut d = open();
    d.space();
    playing(&mut d);
    let at = BAR + 4800;
    d.pull(at as usize);
    let row = data(&d).view.tracks.len() + 1;
    let loop_wav = d.dir.path().join("Loop.wav");
    wav(&loop_wav, 4800, 0.25);
    let t = token(&d);
    d.files(
        Some(spot(&d, row as u16, 1.5 * TICKS)),
        std::slice::from_ref(&loop_wav),
        true,
    );
    settle(&mut d, &t);
    d.caught_up();
    assert!(d.app.playing);
    assert_eq!(d.status()["frame"], at);
    let r = d.reference();
    let heard = d.pull(48000);
    compare(&heard[64..], &r[at as usize + 64..][..48000 - 64]);
    let clip = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.track == data(&d).view.tracks[row - 1].id)
        .unwrap();
    assert!((at..at + 48000).contains(&clip.start), "{}", clip.start);
    assert!(d.app.playing);
    d.wait(|a| a.position == at + 48000);
    d.space();
    assert_eq!(d.app.position, 0);
}

#[test]
fn changing_the_playing_loop_follows_the_new_range_through_wrap() {
    let mut d = open();
    let echo = json!({"op":"patch","graph":{"nodes":{
        "left":{"op":"input","channel":0},
        "right":{"op":"input","channel":1},
        "wet_l":{"op":"delay","input":"left","frames":18000,"feedback":0.5},
        "wet_r":{"op":"delay","input":"right","frames":18000,"feedback":0.5},
        "Left":{"op":"add","a":"left","b":"wet_l"},
        "Right":{"op":"add","a":"right","b":"wet_r"}
    },"outputs":["Left","Right"]}});
    let t = token(&d);
    d.app.fl_edit(json!({"op":"arrange","edits":[
        {"path":["effects","echo"],"value":echo},
        {"path":["tracks","keys","effects"],"value":["colour","echo"]}
    ]}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app.fl_edit(json!({"op":"delete_clip","clip":"keys.8"}));
    settle(&mut d, &t);
    let reference = d.reference();
    assert_ne!(reference[..2048], reference[672000..674048]);
    d.sweep(
        ruler(&d, 7. * TICKS),
        ruler(&d, 8. * TICKS),
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.range, Some([7 * BAR, 8 * BAR]));
    d.app.repeat = true;
    d.space();
    playing(&mut d);
    let looped = d.looped([672000, 768000], 98048);
    compare(&d.pull(96000), &looped[..96000]);
    assert_ne!(looped[96000..], looped[..2048]);
    compare(&d.pull(2048), &looped[96000..]);
    let (from, to) = (ruler(&d, TICKS), ruler(&d, 2. * TICKS));
    d.pause();
    d.app.probes.modifiers = Modifiers::COMMAND;
    d.motion(from);
    d.button(from, true);
    d.motion(to);
    assert_eq!(d.app.range, Some([7 * BAR, 8 * BAR]));
    d.button(to, false);
    d.app.probes.modifiers = Modifiers::NONE;
    assert_eq!(d.app.range, Some([BAR, 2 * BAR]));
    compare(
        &d.pull(2048),
        &d.moved([672000, 768000], 98048, [BAR, 2 * BAR], 2048),
    );
    d.space();
}

#[test]
fn exact_range_uses_the_tempo_change_inside_a_step() {
    let mut d = open();
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["tempo"],"value":[[0,120],["1/8",240]]},
        {"path":["playlist","placements","kick.1","tick"],"value":120}
    ]}));
    settle(&mut d, &t);
    assert_eq!(data(&d).view.bounds["kick.1"], [3000, 51000]);
    let eighth = spot(&d, 1, 120.).x - spot(&d, 1, 0.).x;
    let beat = spot(&d, 1, 960.).x - spot(&d, 1, 0.).x;
    assert!((8. * eighth - beat).abs() < 0.01);
    d.tap_with(spot(&d, 1, 1920.), Modifiers::COMMAND);
    assert_eq!(d.app.editor.focus, Focus::Clip("kick.1".into()));
    assert!(texts(&mut d).iter().any(|t| t == "00:00.062 – 00:01.062"));
    d.motion(spot(&d, 1, 0.));
    d.frame(vec![Input::Zoom(8.)]);
    d.frame(vec![]);
    d.sweep(
        ruler(&d, 0.) + vec2(1., 0.),
        ruler(&d, 240.),
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.range, Some([0, 4500]));
    assert_eq!(d.app.editor.focus, Focus::None);
    assert!(texts(&mut d).iter().any(|t| t == "00:00.000 – 00:00.093"));
    d.app.repeat = true;
    d.space();
    playing(&mut d);
    compare(&d.pull(9000), &d.looped([0, 4500], 9000));
    d.space();
}

#[test]
fn playlist_miniatures_follow_the_tempo_map_and_ruler() {
    let mut d = open();
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["tempo"],"value":[[0,120],[2,240]]}
    ]}));
    settle(&mut d, &t);
    let view = &data(&d).view;
    assert_eq!(view.bounds["hat.1"], [0, 72000]);
    assert!(view.miniatures["hat.1"].contains(&(48000, 51000, 60)));
    d.frame(vec![]);
    let hat = at(&d, "mini-hat.1-hat-8");
    let third = ruler(&d, 1920.);
    assert!((hat.x - third.x).abs() < 0.01, "{hat:?} {third:?}");
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    assert!((2. * (third.x - ruler(&d, 0.).x) - bar).abs() < 0.01);
    d.tap(third + vec2(1., 0.));
    assert_eq!(d.app.position, 48000);
    d.frame(vec![]);
    assert!((at(&d, "playhead").x - third.x).abs() < 0.01);
    d.tap(ruler(&d, TICKS + 1920.));
    assert_eq!(d.app.position, 96000);
}

#[test]
fn a_new_song_grows_while_it_plays_and_the_timeline_runs_on() {
    let dir = tempfile::tempdir().unwrap();
    let app = Studio::start(
        &Context::default(),
        json!({"op":"new","playlist":true,"bpm":120,"path":dir.path().join("test.phlp")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|app| !app.opening() && app.song.is_some() && !app.reloading);
    front(&mut d);
    let song = d.app.song.as_ref().unwrap();
    assert_eq!((song.frames, song.room), (BAR, 16 * BAR));
    assert!(d.app.repeat);
    d.app.repeat = false;
    let kick = d.dir.path().join("Kick.wav");
    fixture::write_sound(&kick, "Kick").unwrap();
    d.app
        .fl_edit_later(json!({"op":"instrument","track":"sampler","file":kick}));
    d.saved();
    let t = token(&d);
    d.tap(spot(&d, 1, 100.));
    settle(&mut d, &t);
    d.app
        .fl_edit(json!({"op":"notes","clip":"sampler.1","set":{"last":
        {"tick":3600,"duration":240,"pitch":60,"velocity":110}}}));
    d.saved();
    assert_eq!(on_track(&d, 1), [0]);
    assert_eq!(d.app.song.as_ref().unwrap().frames, BAR);
    d.tap(ruler(&d, 0.) + vec2(1., 0.));
    d.space();
    playing(&mut d);
    let mut heard = d.pull(BAR as usize);
    let t = token(&d);
    d.sweep(
        spot(&d, 1, TICKS / 2.),
        spot(&d, 1, 8.5 * TICKS),
        Modifiers::SHIFT,
    );
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().frames, 9 * BAR);
    assert!(d.app.playing);
    heard.extend(d.pull(10 * BAR as usize));
    let expected = d.render(11 * BAR);
    let kick = (8 * BAR + 15 * 6000) as usize;
    assert!(expected[kick..kick + 4800].iter().any(|f| f[0] != 0.));
    compare(&heard, &expected);
    assert!(d.app.playing);
    d.space();
    d.saved();
    let room = d.app.song.as_ref().unwrap().room;
    d.motion(spot(&d, 3, 2. * TICKS));
    for _ in 0..4 {
        d.frame(vec![Input::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(-800., 0.),
            modifiers: Modifiers::NONE,
        }]);
        (0..20).for_each(|_| d.frame(vec![]));
    }
    let scrolled = d.app.playlist_zoom().1;
    assert!(
        scrolled > 2. * room as f64 / BAR as f64 * TICKS,
        "{scrolled}"
    );
    d.tap(ruler(&d, scrolled + 4. * TICKS + 10.));
    let start = d.app.position;
    assert!(start > 2 * room, "{start}");
    d.space();
    playing(&mut d);
    compare(&d.pull(4800), &d.render(start + 4800)[start as usize..]);
    d.space();
    d.saved();
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().frames, BAR);
    assert_eq!(d.app.position, start);
}

#[test]
fn overlapping_clips_share_their_track_row() {
    let mut d = open();
    let heads = ["snare", "hat", "keys"].map(|n| at(&d, &format!("track-{n}")));
    let beat = ruler(&d, 960.).x - ruler(&d, 0.).x;
    let t = token(&d);
    let from = spot(&d, 4, 7. * TICKS + 1920.);
    d.sweep(from, from - vec2(beat, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let last = &data(&d).playlist.placements["keys.8"];
    assert_eq!((last.tick, last.track.as_str()), (25920, "keys"));
    assert_eq!(at(&d, "clip-keys.8").y, at(&d, "clip-keys.7").y);
    assert_eq!(
        ["snare", "hat", "keys"].map(|n| at(&d, &format!("track-{n}"))),
        heads
    );
    let left = spot(&d, 4, 25920.).x;
    let shapes = d.frame_output(vec![], false).shapes;
    let body = shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Rect(r) if (r.rect.left() - left).abs() < 0.5 && r.rect.height() > 40. => {
                Some(r.fill)
            }
            _ => None,
        })
        .expect("the last Keys clip");
    assert!(body.a() < 128, "{body:?}");
    assert!(at(&d, "mini-keys.7-key4").x >= left - 0.5);
}

#[test]
fn drop_audio_on_a_track() {
    let mut d = open();
    let path = d.dir.path().join("Loop.wav");
    let mut writer = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..4800 {
        writer.write_sample(2048i16).unwrap();
    }
    writer.finalize().unwrap();
    let strips = d.app.song.as_ref().unwrap().tracks.len();
    let t = token(&d);
    d.files(Some(spot(&d, 1, TICKS)), std::slice::from_ref(&path), true);
    pages::saved(&mut d);
    assert_eq!(token(&d), t);
    assert_eq!(d.app.status, "Audio clips go on audio tracks");
    d.files(
        Some(at(&d, "track-kick")),
        std::slice::from_ref(&path),
        true,
    );
    settle(&mut d, &t);
    assert_ne!(
        data(&d).view.tracks[0]
            .instrument
            .as_ref()
            .unwrap()
            .sample
            .as_deref(),
        Some("kick")
    );
    assert_eq!(on_track(&d, 1).len(), 8);
    hear(&mut d);
    undo(&mut d);
    let t = token(&d);
    d.files(
        Some(spot(&d, 8, TICKS + 500.)),
        std::slice::from_ref(&path),
        true,
    );
    settle(&mut d, &t);
    let first = data(&d).view.audio[0].clone();
    assert_eq!((first.start, first.end), (BAR, BAR + 4800));
    assert_eq!(d.app.song.as_ref().unwrap().tracks.len(), strips + 1);
    let strip = &d.app.song.as_ref().unwrap().tracks[strips];
    assert_eq!(strip.id, first.track);
    assert!(!strip.clips[0].wave.is_empty());
    let t = token(&d);
    d.files(
        Some(spot(&d, 8, 2. * TICKS)),
        std::slice::from_ref(&path),
        true,
    );
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio[1].start, 2 * BAR);
    assert_eq!(data(&d).view.audio[1].track, first.track);
    undo(&mut d);
    let t = token(&d);
    d.sweep(
        spot(&d, 1, TICKS / 2.),
        spot(&d, 8, TICKS / 2.),
        Modifiers::NONE,
    );
    let from = at(&d, &format!("audio-{}", first.id));
    d.sweep(from, spot(&d, 1, TICKS / 2.), Modifiers::NONE);
    pages::saved(&mut d);
    assert_eq!(token(&d), t);
    let reference = d.reference();
    d.tap(ruler(&d, 0.));
    d.space();
    playing(&mut d);
    d.pull(BAR as usize);
    compare(&d.pull(9600), &reference[BAR as usize..][..9600]);
    d.space();
}

#[test]
fn an_audio_clip_moves_copies_and_deletes_like_a_midi_clip() {
    let mut d = open();
    let file = d.dir.path().join("sound.wav");
    wav(&file, 24000, 0.125);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"add_track","kind":"audio","id":"target"}));
    settle(&mut d, &t);
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    let t = token(&d);
    let from = at(&d, "audio-sound");
    d.sweep(from, from + vec2(bar, 54.), Modifiers::NONE);
    settle(&mut d, &t);
    let moved = data(&d).view.audio[0].clone();
    assert_eq!(
        (moved.track.as_str(), moved.start, moved.end),
        ("target", BAR, BAR + 24000)
    );
    let t = token(&d);
    let from = at(&d, "audio-sound");
    d.sweep(from, from - vec2(0., 54.), Modifiers::SHIFT);
    settle(&mut d, &t);
    let copy = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.track == "sound")
        .cloned()
        .unwrap();
    assert_eq!((copy.take.as_str(), copy.start), ("sound", BAR));
    let t = token(&d);
    d.right_click(at(&d, &format!("audio-{}", copy.id)));
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio.len(), 1);
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    d.tap_with(at(&d, "audio-sound"), Modifiers::COMMAND);
    assert_eq!(d.app.editor.focus, Focus::Audio("sound".into()));
    assert!(texts(&mut d).iter().any(|t| t == "Audio clip selected"));
}

#[test]
fn audio_moves_close_and_reopen() {
    let mut d = open();
    let path = d.dir.path().join("test.phlp");
    let file = d.dir.path().join("sound.wav");
    wav(&file, 48000, 0.125);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"add_track","kind":"audio","id":"target"}));
    settle(&mut d, &t);
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    let lock = lock_writer(&d);
    let from = at(&d, "audio-sound");
    d.sweep(from, from + vec2(bar, 54.), Modifiers::NONE);
    assert_eq!(data(&d).score["clips"]["sound"]["track"], "target");
    let first = at(&d, "audio-sound");
    let end = first + vec2(bar, 0.);
    d.pause();
    d.motion(first);
    d.button(first, true);
    d.motion(end);
    assert!(d.close_and_release(end));
    assert!(d.app.closing);
    assert!(d.draw_frame(vec![], true));
    let before = at(&d, "audio-sound");
    assert!(before.x > first.x);
    drop(lock);
    d.saved();
    let expected = d.reference();
    assert!(d.draw_frame(vec![], true));
    assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
    (0..3).for_each(|_| d.frame(vec![]));
    click(&mut d, "unsaved-save");
    d.wait(|a| !a.saving && !a.bridge.unsettled() && !a.dirty());
    let Desktop { app, dir } = d;
    drop(app);
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":path,"work_root":dir.path().join("Working")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|s| !s.opening() && s.song.is_some());
    front(&mut d);
    assert_eq!(at(&d, "audio-sound"), before);
    let moved = &data(&d).view.audio[0];
    assert_eq!((moved.track.as_str(), moved.start), ("target", 2 * BAR));
    d.space();
    playing(&mut d);
    compare(&d.pull(240000), &expected[..240000]);
}

#[test]
fn delayed_writes_keep_each_gesture_and_undo_in_order() {
    let mut d = open();
    let old = token(&d);
    let lock = lock_writer(&d);
    let start = Instant::now();
    for bar in 0..4 {
        d.tap(spot(&d, 5, bar as f64 * TICKS + 100.));
    }
    assert_eq!(on_track(&d, 5), [0, 3840, 7680, 11520]);
    let beat = ruler(&d, 960.).x - ruler(&d, 0.).x;
    let from = spot(&d, 1, 7.5 * TICKS);
    d.sweep(from, from - vec2(beat, 0.), Modifiers::NONE);
    assert_eq!(data(&d).playlist.placements["kick.8"].tick, 25920);
    let from = spot(&d, 1, 7.5 * TICKS - 960.);
    d.sweep(from, from - vec2(beat, 0.), Modifiers::NONE);
    assert_eq!(data(&d).playlist.placements["kick.8"].tick, 24960);
    assert_eq!(old, token(&d));
    assert!(d.app.pending() && !d.app.editing_paused());
    eprintln!(
        "Four clicks and two moves while locked {:?}",
        start.elapsed()
    );
    d.key(Key::Z, Modifiers::COMMAND);
    d.key(Key::Z, Modifiers::COMMAND);
    d.key(Key::Y, Modifiers::COMMAND);
    d.space();
    assert!(d.app.playing);
    d.space();
    drop(lock);
    d.saved();
    assert_eq!(data(&d).playlist.placements["kick.8"].tick, 25920);
    assert_eq!(on_track(&d, 5), [0, 3840, 7680, 11520]);
    assert!(!d.app.playing);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    assert_eq!(d.status()["token"], token(&d));
    let db = rusqlite::Connection::open(d.workspace()).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM changes", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        9
    );
}

#[test]
fn rapid_taps_with_a_delayed_follower() {
    let mut d = open();
    let resume = d.pause_control();
    let start = Instant::now();
    d.tap(spot(&d, 5, 100.));
    eprintln!(
        "First click {:?} status {}",
        start.elapsed(),
        d.app.display_status()
    );
    d.wait(|s| !s.bridge.unsettled());
    assert!(!d.app.editing_paused());
    assert!(d.app.pages.failed.is_empty());
    for bar in 1..4 {
        d.tap(spot(&d, 5, bar as f64 * TICKS + 100.));
    }
    let shown = on_track(&d, 5);
    resume.send(()).unwrap();
    d.saved();
    assert_eq!(shown, [0, 3840, 7680, 11520]);
    assert_eq!(on_track(&d, 5), shown);
}

#[test]
fn clicks_started_while_waiting_for_the_score_do_not_apply_after_refresh() {
    let mut d = open();
    let at = spot(&d, 5, 100.);
    let old = token(&d);
    d.pause();
    d.motion(at);
    d.app.reloading = true;
    d.button(at, true);
    d.app.refresh_projection();
    d.wait(|s| !s.reloading && !s.bridge.unsettled());
    d.button(at, false);
    d.saved();
    assert_eq!(old, token(&d));
    assert!(d.app.pages.history(true).is_none());
    assert!(on_track(&d, 5).is_empty());
}

#[test]
fn playing_and_stopped_edits_follow_the_verified_score() {
    let mut d = open();
    let original = d.reference();
    d.space();
    playing(&mut d);
    compare(&d.pull(128), &original[..128]);
    let lock = lock_writer(&d);
    d.sweep(
        spot(&d, 1, 2.5 * TICKS),
        spot(&d, 5, 2.5 * TICKS),
        Modifiers::SHIFT,
    );
    d.sweep(
        spot(&d, 1, 3.5 * TICKS),
        spot(&d, 5, 3.5 * TICKS),
        Modifiers::SHIFT,
    );
    assert!(d.app.playing);
    compare(&d.pull(128), &original[128..256]);
    drop(lock);
    d.saved();
    let revised = d.reference();
    assert_ne!(original, revised);
    assert_eq!(d.app.playing, d.status()["playing"] == true);
    assert!(d.app.playing, "A Playlist edit keeps the transport running");
    compare(
        &d.pull(4 * BAR as usize - 256),
        &revised[256..4 * BAR as usize],
    );
    d.space();
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    let t = token(&d);
    let from = spot(&d, 5, 3.5 * TICKS);
    d.sweep(from, from + vec2(bar, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 5), [7680, 15360]);
    let moved = d.reference();
    assert_ne!(moved, revised);
    d.tap(ruler(&d, 0.));
    d.space();
    playing(&mut d);
    d.pull(3 * BAR as usize);
    compare(&d.pull(9600), &moved[3 * BAR as usize..][..9600]);
    d.space();
}

#[test]
fn space_plays_at_once_from_anywhere_like_a_daw() {
    let mut d = open();
    assert!(d.inspect(|s| s.prepared()));
    d.tap(ruler(&d, 6. * TICKS));
    d.space();
    assert!(!d.app.status.starts_with("Preparing"), "{}", d.app.status);
    playing(&mut d);
    compare(&d.pull(9600), &d.played(6 * BAR, 9600));
    d.space();
}

#[test]
fn film_the_playlist() {
    let mut d = open();
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-playlist", 0).snap(&mut d, "");
    let from = spot(&d, 1, 6.5 * TICKS);
    let bar = ruler(&d, TICKS).x - ruler(&d, 0.).x;
    d.motion(from);
    d.button(from, true);
    d.motion(from + vec2(bar / 2., 40.));
    d.motion(from + vec2(bar, 2. * 54.));
    pages::motion::Film("fl-playlist-drag", 0).snap(&mut d, "");
    d.key(Key::Escape, Modifiers::NONE);
    d.button(from + vec2(bar, 2. * 54.), false);
}

#[test]
fn mute_slip_slice_zoom_and_playback_tools_work_like_fl_studio() {
    let mut d = open();
    let original = d.reference();
    let beat_px = ruler(&d, 960.).x - ruler(&d, 0.).x;
    for (key, name) in [
        (Key::T, "Mute"),
        (Key::S, "Slip"),
        (Key::C, "Slice"),
        (Key::Z, "Zoom"),
        (Key::Y, "Playback"),
        (Key::P, "Draw"),
    ] {
        d.key(key, Modifiers::NONE);
        assert_eq!(d.app.playlist_mode().0, name);
    }
    click(&mut d, "playlist-mute");
    assert_eq!(d.app.playlist_mode().0, "Mute");
    let t = token(&d);
    d.tap(spot(&d, 1, TICKS / 2.));
    settle(&mut d, &t);
    assert!(data(&d).playlist.placements["kick.1"].mute);
    let muted_ref = d.reference();
    assert_ne!(muted_ref[..9600], original[..9600]);
    d.space();
    playing(&mut d);
    compare(&d.pull(9600), &muted_ref[..9600]);
    d.space();
    let t = token(&d);
    d.tap(spot(&d, 1, TICKS / 2.));
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements["kick.1"].mute);
    let t = token(&d);
    d.sweep(
        spot(&d, 2, 1.5 * TICKS),
        spot(&d, 2, 3.5 * TICKS),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert!(
        data(&d).playlist.placements["snare.2"].mute
            && data(&d).playlist.placements["snare.3"].mute
            && data(&d).playlist.placements["snare.4"].mute
    );
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements["snare.2"].mute);

    d.key(Key::S, Modifiers::NONE);
    let t = token(&d);
    let mid = spot(&d, 2, TICKS / 2.);
    d.sweep(mid, mid - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["snare.1"].offset, 960);
    let t = token(&d);
    d.sweep(mid, mid + vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["snare.1"].offset, 0);

    let file = d.dir.path().join("slip.wav");
    wav(&file, 48000, 0.25);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);
    let t = token(&d);
    let amid = spot(&d, 8, 960.);
    d.sweep(amid, amid - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio[0].offset, 24000);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio[0].offset, 0);

    d.key(Key::C, Modifiers::NONE);
    let t = token(&d);
    d.sweep(
        spot(&d, 1, 1920.) - vec2(0., 20.),
        spot(&d, 2, 1920.) + vec2(0., 20.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["kick.1"].length, Some(1920));
    assert_eq!(data(&d).playlist.placements["snare.1"].length, Some(1920));
    assert!(data(&d)
        .playlist
        .placements
        .values()
        .any(|p| p.pattern != "kick.1" && p.track == "kick" && p.tick == 1920 && p.offset == 1920));
    assert!(data(&d)
        .playlist
        .placements
        .values()
        .any(|p| p.pattern != "snare.1"
            && p.track == "snare"
            && p.tick == 1920
            && p.offset == 1920));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["kick.1"].length, None);

    let t = token(&d);
    d.right_sweep(
        spot(&d, 1, 960.) - vec2(0., 20.),
        spot(&d, 1, 960.) + vec2(0., 20.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let trimmed = &data(&d).playlist.placements["kick.1"];
    assert_eq!((trimmed.tick, trimmed.offset), (960, 960));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);

    let t = token(&d);
    d.sweep(
        spot(&d, 8, 960.) - vec2(0., 20.),
        spot(&d, 8, 960.) + vec2(0., 20.),
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(data(&d).view.audio.len(), 2);
    let left_a = data(&d).view.audio.iter().find(|a| a.start == 0).unwrap();
    let right_a = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.start == 24000)
        .unwrap();
    assert_eq!((left_a.end, left_a.offset), (24000, 0));
    assert_eq!((right_a.end, right_a.offset), (48000, 24000));

    d.key(Key::Z, Modifiers::NONE);
    let (z_before, _) = d.app.playlist_zoom();
    d.sweep(
        spot(&d, 1, TICKS) - vec2(0., 15.),
        spot(&d, 2, 2. * TICKS) + vec2(0., 15.),
        Modifiers::NONE,
    );
    let (z_after, scroll_after) = d.app.playlist_zoom();
    assert!(z_after > z_before * 2., "{z_before} -> {z_after}");
    assert!((scroll_after - TICKS).abs() < 200., "{scroll_after}");
    d.right_click(spot(&d, 1, 1.5 * TICKS));
    let (z_fit, scroll_fit) = d.app.playlist_zoom();
    assert!(z_fit < z_after && scroll_fit < 1., "{z_fit} {scroll_fit}");

    d.key(Key::Y, Modifiers::NONE);
    let p1 = spot(&d, 1, 2. * TICKS);
    let p2 = spot(&d, 1, 3. * TICKS);
    d.pause();
    d.motion(p1);
    d.button(p1, true);
    assert!(d.app.playing);
    assert_eq!(d.app.position, 2 * BAR);
    d.motion(p2);
    assert_eq!(d.app.position, 3 * BAR);
    d.button(p2, false);
    d.frame(vec![]);
    assert!(!d.app.playing);

    d.key(Key::P, Modifiers::NONE);
    d.pause();
    d.app.probes.modifiers = Modifiers::ALT;
    let aud = spot(&d, 1, TICKS);
    d.motion(aud);
    d.right(aud, true);
    assert!(d.app.playing);
    assert_eq!(d.app.position, BAR);
    d.right(aud, false);
    d.frame(vec![]);
    d.app.probes.modifiers = Modifiers::NONE;
    assert!(!d.app.playing);
}

#[test]
fn right_and_left_edge_clip_trimming_for_midi_and_audio_clips() {
    let mut d = open();
    let beat_px = ruler(&d, 960.).x - ruler(&d, 0.).x;
    let t = token(&d);
    let right_edge = spot(&d, 2, TICKS) - vec2(2., 0.);
    d.sweep(right_edge, right_edge - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let p = &data(&d).playlist.placements["snare.1"];
    assert_eq!((p.tick, p.offset, p.length), (0, 0, Some(2880)));

    assert!(d.app.editor.allow_left_resize);
    let t = token(&d);
    let left_edge = spot(&d, 2, 0.) + vec2(2., 0.);
    d.sweep(left_edge, left_edge + vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let p = &data(&d).playlist.placements["snare.1"];
    assert_eq!((p.tick, p.offset, p.length), (960, 960, Some(1920)));

    let t = token(&d);
    let left_edge = spot(&d, 2, 960.) + vec2(2., 0.);
    d.sweep(left_edge, left_edge - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let p = &data(&d).playlist.placements["snare.1"];
    assert_eq!((p.tick, p.offset, p.length), (0, 0, Some(2880)));

    let file = d.dir.path().join("trim.wav");
    wav(&file, 48000, 0.25);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);
    let t = token(&d);
    let a_right = spot(&d, 8, 1920.) - vec2(2., 0.);
    d.sweep(a_right, a_right - vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(
        (data(&d).view.audio[0].start, data(&d).view.audio[0].end),
        (0, 24000)
    );
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    let t = token(&d);
    let a_left = spot(&d, 8, 0.) + vec2(2., 0.);
    d.sweep(a_left, a_left + vec2(beat_px, 0.), Modifiers::NONE);
    settle(&mut d, &t);
    let a = &data(&d).view.audio[0];
    assert_eq!((a.start, a.end, a.offset), (24000, 48000, 24000));
}

#[test]
fn groups_merge_duplicate_clipboard_selection_and_space_operations() {
    let mut d = open();
    d.key(Key::E, Modifiers::NONE);
    d.tap(spot(&d, 1, TICKS / 2.));
    d.tap_with(spot(&d, 2, TICKS / 2.), Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked(), ["kick.1", "snare.1"]);
    let t = token(&d);
    d.key(Key::G, Modifiers::SHIFT);
    settle(&mut d, &t);
    let g1 = data(&d).playlist.placements["kick.1"].group.clone();
    let g2 = data(&d).playlist.placements["snare.1"].group.clone();
    assert!(g1.is_some() && g1 == g2);
    assert!(d.app.playlist_groups_enabled());
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.playlist_picked().is_empty());
    d.tap(spot(&d, 1, TICKS / 2.));
    assert_eq!(d.app.playlist_picked(), ["kick.1", "snare.1"]);
    d.key(Key::G, Modifiers::SHIFT | Modifiers::ALT);
    assert!(!d.app.playlist_groups_enabled());
    d.tap(spot(&d, 1, TICKS / 2.));
    assert_eq!(d.app.playlist_picked(), ["kick.1"]);
    d.key(Key::G, Modifiers::SHIFT | Modifiers::ALT);
    assert!(d.app.playlist_groups_enabled());
    let t = token(&d);
    d.key(Key::G, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.placements["kick.1"].group, None);
    assert_eq!(data(&d).playlist.placements["snare.1"].group, None);

    d.tap(spot(&d, 1, TICKS / 2.));
    d.key(Key::C, Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked(), ["kick.1"]);
    d.key(Key::I, Modifiers::SHIFT);
    assert_eq!(d.app.playlist_picked().len(), 31);
    d.key(Key::A, Modifiers::COMMAND);
    assert_eq!(d.app.playlist_picked().len(), 32);
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.playlist_picked().is_empty());

    d.tap(spot(&d, 1, 0.5 * TICKS));
    d.tap_with(spot(&d, 1, 1.5 * TICKS), Modifiers::SHIFT);
    let t = token(&d);
    d.key(Key::J, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(!data(&d).playlist.placements.contains_key("kick.1"));
    assert!(!data(&d).playlist.placements.contains_key("kick.2"));
    assert_eq!(on_track(&d, 1).len(), 7);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1).len(), 8);

    d.tap(spot(&d, 1, 7.5 * TICKS));
    let t = token(&d);
    d.key(Key::B, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1).len(), 9);
    assert_eq!(on_track(&d, 1).last().copied().unwrap(), 8 * 3840);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 1).len(), 8);

    d.tap(spot(&d, 2, 7.5 * TICKS));
    let t = token(&d);
    d.key(Key::X, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2).len(), 7);
    d.tap(ruler(&d, 8. * TICKS));
    let t = token(&d);
    d.key(Key::V, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2).last().copied().unwrap(), 8 * 3840);
    d.key(Key::C, Modifiers::COMMAND);
    d.tap(ruler(&d, 9. * TICKS));
    let t = token(&d);
    d.key(Key::V, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(on_track(&d, 2).last().copied().unwrap(), 9 * 3840);

    for _ in 0..3 {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
    }

    d.sweep(ruler(&d, TICKS), ruler(&d, 2. * TICKS), Modifiers::COMMAND);
    assert_eq!(d.app.range, Some([BAR, 2 * BAR]));
    let t = token(&d);
    d.key(Key::Insert, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(!on_track(&d, 1).contains(&3840));
    assert_eq!(data(&d).playlist.markers["Turn"], 19200);
    let t = token(&d);
    d.key(Key::Delete, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(on_track(&d, 1).contains(&3840));
    assert_eq!(data(&d).playlist.markers["Turn"], 15360);
}

#[test]
fn audio_clip_properties_and_quick_reverse_pitch_shortcuts() {
    let mut d = open();
    let file = d.dir.path().join("prop.wav");
    let ramp: Vec<[f32; 2]> = (0..48000)
        .map(|i| {
            let v = (i as f32 / 48000.) * 0.4;
            [v, v]
        })
        .collect();
    std::fs::write(&file, philoop::listen::wav(48000, &ramp, false).unwrap()).unwrap();
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);

    d.tap_with(at(&d, "audio-prop"), Modifiers::COMMAND);
    assert_eq!(d.app.playlist_picked(), ["prop"]);
    let t = token(&d);
    d.key(Key::Num9, Modifiers::NONE);
    settle(&mut d, &t);
    let a = &data(&d).view.audio[0];
    assert!(a.reverse && (a.speed + 1.0).abs() < 1e-9 && a.offset == 47999);
    let t = token(&d);
    d.key(Key::Num9, Modifiers::NONE);
    settle(&mut d, &t);
    let a = &data(&d).view.audio[0];
    assert!(!a.reverse && (a.speed - 1.0).abs() < 1e-9 && a.offset == 0);
    let t = token(&d);
    d.key(Key::Num8, Modifiers::NONE);
    settle(&mut d, &t);
    assert!((data(&d).view.audio[0].speed - 2.0_f64.powf(1.0 / 12.0)).abs() < 1e-9);
    let t = token(&d);
    d.key(Key::Num7, Modifiers::NONE);
    settle(&mut d, &t);
    assert!((data(&d).view.audio[0].speed - 1.0).abs() < 1e-9);

    d.pause();
    let pos = at(&d, "audio-prop");
    d.motion(pos);
    for pressed in [true, false, true, false] {
        d.button(pos, pressed);
    }
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.playlist_props_open());
    d.app.playlist_set_audio_props(-6.0, 50.0, 2, 0);
    click(&mut d, "clip-props-reverse");
    let t = token(&d);
    click(&mut d, "clip-props-ok");
    settle(&mut d, &t);
    assert!(!d.app.playlist_props_open());
    let a = &data(&d).view.audio[0];
    assert!(
        (a.gain - 10.0_f64.powf(-6.0 / 20.0)).abs() < 1e-5,
        "{}",
        a.gain
    );
    assert!((a.pan - 0.5).abs() < 1e-6, "{}", a.pan);
    assert!(a.reverse && a.offset == 47999);
    let expected_speed = -2.0_f64.powf(2.0 / 12.0);
    assert!(
        (a.speed - expected_speed).abs() < 1e-6,
        "{} vs {expected_speed}",
        a.speed
    );
}

#[test]
fn drop_native_rate_audio_on_playlist_and_edit_it() {
    let mut d = open();
    let pack = d.dir.path().join("Bright Pop Key (@pack).wav");
    {
        let mut w = hound::WavWriter::create(
            &pack,
            hound::WavSpec {
                channels: 2,
                sample_rate: 44_100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for i in 0..22_050usize {
            let s = ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin() * 12_000.0)
                as i16;
            w.write_sample(s).unwrap();
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
    }
    let t = token(&d);
    d.files(Some(spot(&d, 8, TICKS)), std::slice::from_ref(&pack), true);
    settle(&mut d, &t);
    assert!(d.app.pages.failed.is_empty(), "{}", d.app.pages.failed);
    assert!(d.app.unconfirmed.is_empty());
    let clip = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.start == BAR)
        .cloned()
        .unwrap();
    assert_eq!((clip.start, clip.end), (BAR, BAR + 24_000));
    assert_eq!((clip.source_frames, clip.source_rate), (22_050, 44_100));

    let reference = d.reference();
    d.tap(ruler(&d, 0.));
    d.space();
    playing(&mut d);
    d.pull(BAR as usize);
    compare(&d.pull(9600), &reference[BAR as usize..][..9600]);
    d.space();

    d.frame(vec![]);
    d.tap_with(at(&d, &format!("audio-{}", clip.id)), Modifiers::COMMAND);
    let t = token(&d);
    d.key(Key::Num9, Modifiers::NONE);
    settle(&mut d, &t);
    let rev = data(&d)
        .view
        .audio
        .iter()
        .find(|a| a.id == clip.id)
        .cloned()
        .unwrap();
    assert!(rev.reverse && rev.offset == 22_049, "offset={}", rev.offset);
}

fn light_is_lit(d: &mut Desktop, probe: &str) -> bool {
    let pos = at(d, probe);
    let halo = crate::controls::GREEN.gamma_multiply(0.16);
    let mut lit = false;
    let mut visit = |shape: &Shape| {
        if let Shape::Circle(c) = shape {
            if c.center.distance(pos) < 1.5 && c.fill == halo {
                lit = true;
            }
        }
    };
    for clipped in &d.frame_output(vec![], false).shapes {
        if let Shape::Vec(items) = &clipped.shape {
            for item in items {
                visit(item);
            }
        } else {
            visit(&clipped.shape);
        }
    }
    lit
}

#[test]
fn exclusive_solo_toggles_off_and_mute_light_matches_mixer_when_silenced() {
    let mut d = open();
    assert!(light_is_lit(&mut d, "track-mute-kick"));
    assert!(light_is_lit(&mut d, "track-mute-snare"));

    let t = token(&d);
    click(&mut d, "track-solo-snare");
    settle(&mut d, &t);
    assert!(data(&d)
        .view
        .tracks
        .iter()
        .any(|r| r.id == "snare" && r.solo));
    assert!(data(&d)
        .view
        .tracks
        .iter()
        .any(|r| r.id == "kick" && !r.heard));
    assert!(
        !light_is_lit(&mut d, "track-mute-kick"),
        "silenced track mute light in Playlist must turn off like Mixer"
    );
    assert!(light_is_lit(&mut d, "track-mute-snare"));

    let t = token(&d);
    click(&mut d, "track-solo-snare");
    settle(&mut d, &t);
    assert!(
        data(&d).view.tracks.iter().all(|r| !r.solo && r.heard),
        "second exclusive click on S should unsolo"
    );
    assert!(light_is_lit(&mut d, "track-mute-kick"));

    let t = token(&d);
    d.right_click(at(&d, "track-mute-snare"));
    settle(&mut d, &t);
    assert!(data(&d)
        .view
        .tracks
        .iter()
        .any(|r| r.id == "snare" && r.solo));
    let t = token(&d);
    d.right_click(at(&d, "track-mute-snare"));
    settle(&mut d, &t);
    assert!(
        data(&d).view.tracks.iter().all(|r| !r.solo && r.heard),
        "second right-click on mute light should unsolo"
    );

    let t = token(&d);
    click(&mut d, "track-solo-snare");
    settle(&mut d, &t);
    let t = token(&d);
    d.tap_with(at(&d, "track-solo-kick"), Modifiers::CTRL);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.tracks.iter().filter(|r| r.solo).count(), 2);
    let t = token(&d);
    click(&mut d, "track-solo-snare");
    settle(&mut d, &t);
    assert_eq!(
        data(&d)
            .view
            .tracks
            .iter()
            .filter(|r| r.solo)
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ["snare"]
    );
    let t = token(&d);
    click(&mut d, "track-solo-snare");
    settle(&mut d, &t);
    assert!(data(&d).view.tracks.iter().all(|r| !r.solo));
}

#[test]
fn stale_clip_menu_rename_and_props_clear_when_target_disappears() {
    let mut d = open();
    click(&mut d, "clip-menu-kick.1");
    click(&mut d, "clip-menu-rename");
    d.frame(vec![]);
    assert!(d.app.playlist_typing().is_some());
    let t = token(&d);
    d.app.fl_edit(json!({"op":"delete_clip","clip":"kick.1"}));
    settle(&mut d, &t);
    d.frame(vec![]);
    assert!(
        d.app.playlist_typing().is_none(),
        "inline clip rename must close when its clip is deleted"
    );
    assert!(d.app.unconfirmed.is_empty());
    assert!(d.app.pages.failed.is_empty());

    d.key(Key::E, Modifiers::NONE);
    d.right_click(spot(&d, 1, 1.5 * TICKS));
    d.frame(vec![]);
    assert!(texts(&mut d).iter().any(|t| t == "Open in Piano roll"));
    let t = token(&d);
    d.app.fl_edit(json!({"op":"delete_clip","clip":"kick.2"}));
    settle(&mut d, &t);
    d.frame(vec![]);
    assert!(
        !texts(&mut d).iter().any(|t| t == "Open in Piano roll"),
        "Select-tool clip context menu must close when its clip is deleted"
    );

    let file = d.dir.path().join("gone.wav");
    wav(&file, 24000, 0.25);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);
    let pos = at(&d, "audio-gone");
    double(&mut d, pos);
    d.frame(vec![]);
    assert!(d.app.playlist_props_open());
    let t = token(&d);
    d.app.fl_edit(json!({"op":"undo"}));
    settle(&mut d, &t);
    d.frame(vec![]);
    assert!(
        !d.app.playlist_props_open(),
        "audio Clip properties modal must close when its clip disappears"
    );
    assert!(d.app.unconfirmed.is_empty());
    assert!(d.app.pages.failed.is_empty());
}

#[test]
fn clipboard_paste_survives_deleted_track_and_clears_across_songs() {
    let mut d = open();
    d.key(Key::E, Modifiers::NONE);
    d.tap(spot(&d, 1, 0.5 * TICKS));
    d.tap_with(spot(&d, 2, 0.5 * TICKS), Modifiers::SHIFT);
    d.key(Key::C, Modifiers::COMMAND);
    let t = token(&d);
    d.app.fl_edit(json!({"op":"delete_track","track":"snare"}));
    settle(&mut d, &t);
    d.app.select_track("pad");
    d.frame(vec![]);
    d.tap(ruler(&d, 8. * TICKS));
    let t = token(&d);
    d.key(Key::V, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(d.app.unconfirmed.is_empty());
    assert!(d.app.pages.failed.is_empty());
    assert!(
        data(&d)
            .view
            .clips
            .iter()
            .any(|c| c.track == "kick" && c.tick == 8 * 3840),
        "surviving track's clip should paste cleanly"
    );
    assert!(
        data(&d)
            .view
            .clips
            .iter()
            .any(|c| c.track == "pad" && c.tick == 8 * 3840),
        "deleted track's copied clip should fall back to selected instrument track"
    );

    let file = d.dir.path().join("clip1.wav");
    wav(&file, 24000, 0.25);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);
    d.tap(at(&d, "audio-clip1"));
    d.key(Key::C, Modifiers::COMMAND);
    assert!(!d.app.editor.clipboard.audio_clips.is_empty());

    let ws1 = d.workspace();
    d.save_song();
    let song2 = d.dir.path().join("second.phlp");
    let mut desk = philoop::Desk::default();
    desk.request(&json!({"op":"new","path":song2,"playlist":true}), false)
        .unwrap();
    d.app.send(json!({"op":"open","path":song2}));
    d.wait(|s| !s.opening() && s.song.as_ref().is_some_and(|g| g.workspace != ws1) && !s.reloading);
    front(&mut d);
    let file2 = d.dir.path().join("clip2.wav");
    wav(&file2, 24000, 0.2);
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":file2,"start":0}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app.status.clear();
    d.key(Key::V, Modifiers::COMMAND);
    for _ in 0..8 {
        d.frame(vec![]);
    }
    assert_eq!(
        token(&d),
        t,
        "stale audio clipboard from song 1 must not paste in song 2"
    );
    assert!(
        d.app.editor.clipboard.audio_clips.is_empty() && d.app.editor.clipboard.clips.is_empty(),
        "Playlist clipboard must clear on song switch"
    );
    assert!(
        d.app.status.is_empty(),
        "unexpected paste error across songs: {}",
        d.app.status
    );
}

#[test]
fn playlist_track_selection_never_keeps_master_from_mixer() {
    let mut d = open();
    d.app.select_track("backing");
    d.frame(vec![]);
    assert!(d.app.editor.tracks.contains("backing"));

    d.tap_with(at(&d, "track-kick"), Modifiers::CTRL);
    assert!(
        !d.app.editor.tracks.contains("backing"),
        "Master must not remain in Playlist track selection: {:?}",
        d.app.editor.tracks
    );
    assert_eq!(d.app.editor.track, "kick");

    d.tap_with(at(&d, "track-kick"), Modifiers::CTRL);
    assert_eq!(d.app.editor.track, "kick");
    assert!(!d.app.editor.tracks.contains("backing"));

    d.app.select_track("backing");
    d.frame(vec![]);
    d.tap_with(at(&d, "track-snare"), Modifiers::SHIFT);
    assert!(!d.app.editor.tracks.contains("backing"));
    assert_eq!(d.app.editor.track, "snare");
}
