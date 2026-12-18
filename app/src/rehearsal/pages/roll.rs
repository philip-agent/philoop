//! The docked Piano Roll works like FL Studio's draw tool. Each gesture is
//! one edit, so one Undo reverses it.
use super::*;
use philoop_music::playlist::Note as Hit;

fn glass() -> Desktop {
    let mut d = open();
    // A taller editor, as a musician would drag it, shows the whole chord.
    let split = d.app.pages.probes["dock-split"];
    gesture(
        &mut d,
        split,
        split - vec2(0., 400.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    click(&mut d, "chord0");
    d
}
fn note(d: &Desktop, key: &str) -> Option<Hit> {
    data(d).playlist.patterns["chord"].events.get(key).copied()
}
fn press(d: &mut Desktop, at: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) {
    d.frame(vec![
        Input::PointerMoved(at),
        Input::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers,
        },
    ]);
}
/// Press, move in a few steps and let go, holding keys from the start.
fn gesture(d: &mut Desktop, from: Pos2, to: Pos2, button: PointerButton, modifiers: Modifiers) {
    d.motion(from);
    press(d, from, button, true, modifiers);
    for i in 1..=4 {
        d.motion(from + (to - from) * (i as f32 / 4.));
    }
    press(d, to, button, false, modifiers);
    d.frame(vec![]);
    d.check();
}
/// Points per sixteenth step, from the two-step Glass note's ends.
fn cell(d: &Desktop) -> f32 {
    let p = &d.app.pages.probes;
    (p["end-key4"].x - p["start-key4"].x + 5.) / 2.
}
/// Points per semitone, from the chord's F and C seven semitones apart.
fn row(d: &Desktop) -> f32 {
    let p = &d.app.pages.probes;
    (p["hit-key0"].y - p["hit-key1"].y) / 7.
}
fn undo(d: &mut Desktop) {
    let t = token(d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(d, &t);
}
fn picked(d: &Desktop) -> Vec<String> {
    let s = d.app.song.as_ref().unwrap();
    let scope = d.app.pages.selection(s, "backing");
    let Some(scope) = scope else {
        return Vec::new();
    };
    let mut keys: Vec<String> = match scope.get("events") {
        Some(all) => serde_json::from_value(all.clone()).unwrap(),
        None => vec![scope["event"].as_str().unwrap().to_owned()],
    };
    keys.sort();
    keys
}

#[test]
fn a_new_note_copies_the_last_note_touched() {
    let mut d = glass();
    motion::Film("roll", 0).snap(&mut d, "Glass in the FL Studio-style Piano Roll");
    // Touch the two-step note, then click earlier on its row.
    click(&mut d, "hit-key4");
    assert_eq!(picked(&d), ["key4"]);
    let at = pos2(
        d.app.pages.probes["hit-key0"].x,
        d.app.pages.probes["hit-key4"].y,
    );
    let t = token(&d);
    let before = d.reference();
    d.motion(at);
    d.button(at, true);
    // Like FL Studio, the note shows as soon as you press.
    motion::Film("roll", 1).snap(&mut d, "The new note shows while the button is down");
    d.button(at, false);
    settle(&mut d, &t);
    let events = &data(&d).playlist.patterns["chord"].events;
    assert_eq!(events.len(), 6);
    let (_, new) = events.iter().find(|(k, _)| !k.starts_with("key")).unwrap();
    assert_eq!((new.pitch, new.duration, new.velocity), (67, 480, 75));
    assert!(new.tick > 240 && new.tick < 2880, "{}", new.tick);
    assert_ne!(before, d.reference());
    // Clicking empty space lets go of the selection, as in FL Studio.
    assert!(picked(&d).is_empty());
    undo(&mut d);
    assert_eq!(data(&d).playlist.patterns["chord"].events.len(), 5);
}

#[test]
fn drag_a_note_to_move_it_or_its_ends_to_resize_it() {
    let mut d = glass();
    let (step, semitone) = (cell(&d), row(&d));
    // One step later and a semitone up. The note lands on the grid.
    let t = token(&d);
    drag(&mut d, "hit-key4", vec2(step + 3., -semitone));
    settle(&mut d, &t);
    let moved = note(&d, "key4").unwrap();
    assert_eq!((moved.tick, moved.pitch, moved.duration), (3120, 68, 480));
    assert_eq!(picked(&d), ["key4"]);
    // The right end grows by a step and stops at the clip's end.
    let t = token(&d);
    drag(&mut d, "end-key4", vec2(step * 3., 0.));
    settle(&mut d, &t);
    let longer = note(&d, "key4").unwrap();
    assert_eq!((longer.tick, longer.duration), (3120, 720));
    // The left end trims the start and keeps the end.
    let t = token(&d);
    drag(&mut d, "start-key4", vec2(step, 0.));
    settle(&mut d, &t);
    let trimmed = note(&d, "key4").unwrap();
    assert_eq!((trimmed.tick, trimmed.duration), (3360, 480));
    motion::Film("roll", 2).snap(&mut d, "Moved, lengthened and trimmed");
    // Each gesture is one edit.
    undo(&mut d);
    assert_eq!(note(&d, "key4"), Some(longer));
    undo(&mut d);
    assert_eq!(note(&d, "key4"), Some(moved));
    // A new note copies the last note touched, the trimmed one.
    let at = d.app.pages.probes["hit-key0"] + vec2(0., -semitone * 3.);
    let t = token(&d);
    d.motion(at);
    d.button(at, true);
    d.button(at, false);
    settle(&mut d, &t);
    let events = &data(&d).playlist.patterns["chord"].events;
    let new = events
        .iter()
        .find(|(k, _)| !k.starts_with("key"))
        .unwrap()
        .1;
    assert_eq!((new.pitch, new.duration), (56, 480));
}

#[test]
fn right_drag_removes_every_note_it_crosses() {
    let mut d = glass();
    let p = &d.app.pages.probes;
    let (top, bottom) = (p["hit-key3"], p["hit-key0"]);
    let t = token(&d);
    gesture(
        &mut d,
        top - vec2(0., 12.),
        pos2(top.x, bottom.y + 12.),
        PointerButton::Secondary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let events = &data(&d).playlist.patterns["chord"].events;
    assert_eq!(events.keys().collect::<Vec<_>>(), ["key4"]);
    // One edit removed all four, and one Undo brings them back.
    undo(&mut d);
    assert_eq!(data(&d).playlist.patterns["chord"].events.len(), 5);
    // A right-click removes just the note under the pointer.
    let t = token(&d);
    let at = d.app.pages.probes["hit-key2"];
    right_click(&mut d, at);
    settle(&mut d, &t);
    assert!(note(&d, "key2").is_none() && note(&d, "key1").is_some());
}

#[test]
fn ctrl_drag_selects_notes_for_the_keys() {
    let mut d = glass();
    let p = &d.app.pages.probes;
    let (high, low) = (p["hit-key2"], p["hit-key1"]);
    // Ctrl+drag a box over the two middle notes of the chord.
    gesture(
        &mut d,
        high + vec2(-20., -6.),
        low + vec2(20., 6.),
        PointerButton::Primary,
        Modifiers::COMMAND,
    );
    assert_eq!(picked(&d), ["key1", "key2"]);
    motion::Film("roll", 3).snap(&mut d, "Two selected notes turn red");
    // Shift+Up raises both a semitone as one edit, Ctrl+Up an octave.
    let t = token(&d);
    d.key(Key::ArrowUp, Modifiers::SHIFT);
    settle(&mut d, &t);
    let pitch = |d: &Desktop, key| note(d, key).unwrap().pitch;
    assert_eq!((pitch(&d, "key1"), pitch(&d, "key2")), (61, 65));
    let t = token(&d);
    d.key(Key::ArrowUp, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!((pitch(&d, "key1"), pitch(&d, "key2")), (73, 77));
    // Shift+Right moves them later by the snap.
    let t = token(&d);
    d.key(Key::ArrowRight, Modifiers::SHIFT);
    settle(&mut d, &t);
    assert!(note(&d, "key1").unwrap().tick > 14);
    // Delete removes the selection, and Undo restores it.
    let t = token(&d);
    d.key(Key::Delete, Modifiers::NONE);
    settle(&mut d, &t);
    assert!(note(&d, "key1").is_none() && note(&d, "key2").is_none());
    assert!(note(&d, "key0").is_some());
    undo(&mut d);
    assert_eq!(pitch(&d, "key1"), 73);
    // Ctrl+A selects every note and Ctrl+D none.
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![]);
    assert_eq!(picked(&d), ["key0", "key1", "key2", "key3", "key4"]);
    d.key(Key::D, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(picked(&d).is_empty());
}

#[test]
fn shift_drag_copies_the_notes() {
    let mut d = glass();
    let (step, semitone) = (cell(&d), row(&d));
    let from = d.app.pages.probes["hit-key4"];
    let t = token(&d);
    gesture(
        &mut d,
        from,
        from + vec2(-step * 4., semitone * 2.),
        PointerButton::Primary,
        Modifiers::SHIFT,
    );
    settle(&mut d, &t);
    let events = &data(&d).playlist.patterns["chord"].events;
    assert_eq!(events.len(), 6);
    assert_eq!(
        note(&d, "key4").map(|n| (n.tick, n.pitch)),
        Some((2880, 67))
    );
    let (copy, n) = events.iter().find(|(k, _)| !k.starts_with("key")).unwrap();
    assert_eq!((n.tick, n.pitch, n.duration), (1920, 65, 480));
    // The copy is the selection now.
    assert_eq!(picked(&d), std::slice::from_ref(copy));
    undo(&mut d);
    assert_eq!(data(&d).playlist.patterns["chord"].events.len(), 5);
}

#[test]
fn the_velocity_lane_sets_each_stem_it_crosses() {
    let mut d = glass();
    let stem = d.app.pages.probes["stem-key4"];
    let lane = d.app.pages.probes["lane"];
    let original = d.reference();
    // Drag the Glass note's stem up near the top of the lane.
    let t = token(&d);
    gesture(
        &mut d,
        pos2(stem.x, stem.y),
        pos2(stem.x + 1., lane.y - 26.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let louder = note(&d, "key4").unwrap().velocity;
    assert!(louder > 110, "{louder}");
    assert!(["key0", "key1", "key2", "key3"]
        .iter()
        .all(|k| note(&d, k).unwrap().velocity == 75));
    assert_ne!(original, d.reference());
    motion::Film("roll", 4).snap(&mut d, "A louder stem in the velocity lane");
    // Escape cancels a lane drag in progress.
    let stem = d.app.pages.probes["stem-key4"];
    d.motion(stem);
    d.button(stem, true);
    d.motion(stem + vec2(0., 30.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(stem + vec2(0., 30.), false);
    saved(&mut d);
    assert_eq!(note(&d, "key4").unwrap().velocity, louder);
    // A sweep across the chord's stems sets all four as one edit.
    let first = d.app.pages.probes["stem-key0"];
    let last = d.app.pages.probes["stem-key3"];
    let t = token(&d);
    gesture(
        &mut d,
        pos2(first.x - 4., lane.y + 20.),
        pos2(last.x + 4., lane.y + 20.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let soft = note(&d, "key0").unwrap().velocity;
    assert!(soft < 60, "{soft}");
    assert!(["key1", "key2", "key3"]
        .iter()
        .all(|k| note(&d, k).unwrap().velocity == soft));
    undo(&mut d);
    assert_eq!(note(&d, "key0").unwrap().velocity, 75);
}

#[test]
fn ctrl_click_a_key_for_its_notes() {
    let mut d = glass();
    let (left, low_f) = {
        let p = &d.app.pages.probes;
        (p["start-key0"].x - 2., p["hit-key0"].y)
    };
    // Ctrl+click the low F on the keyboard left of the grid.
    let key = pos2(left - 30., low_f);
    d.motion(key);
    press(
        &mut d,
        key,
        PointerButton::Primary,
        true,
        Modifiers::COMMAND,
    );
    press(
        &mut d,
        key,
        PointerButton::Primary,
        false,
        Modifiers::COMMAND,
    );
    d.frame(vec![]);
    assert_eq!(picked(&d), ["key0"]);
    // A plain click on a key changes nothing.
    d.motion(key);
    d.button(key, true);
    d.button(key, false);
    d.frame(vec![]);
    assert_eq!(picked(&d), ["key0"]);
    assert_eq!(data(&d).playlist.patterns["chord"].events.len(), 5);
}

#[test]
fn space_loops_the_open_clip_on_its_own() {
    let mut d = glass();
    let song = d.reference();
    // The song's playhead waits at bar 4.
    d.app.position = 96000 * 3;
    // Like FL Studio's pattern mode, Space loops the open clip by itself
    // through its track, from the clip's start.
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    assert_eq!(d.app.looping.as_deref(), Some("chord"));
    let alone = looped(&d, "chord", 96000 * 2);
    compare(&d.pull(96000 * 2), &alone);
    assert_ne!(alone[..2048], song[..2048]);
    // The song's playhead stays put while the editor counts the clip's time.
    d.pull(48000);
    d.wait(|app| app.loop_frame == 48000);
    d.frame(vec![]);
    assert!(d.app.status.contains("Looping Glass"), "{}", d.app.status);
    assert_eq!(d.app.position, 96000 * 3);
    let x = d.app.pages.probes["editor-cursor"].x;
    let half = d.app.pages.probes["roll-bar-1"].x + 8. * cell(&d);
    assert!((x - half).abs() < 0.5, "{x} {half}");
    // A note removed while it loops is gone from the next pass. As in FL
    // Studio, the pass before rings on into it, like a loop's second pass.
    let t = token(&d);
    let at = d.app.pages.probes["hit-key4"];
    right_click(&mut d, at);
    settle(&mut d, &t);
    assert!(note(&d, "key4").is_none());
    let at = d.status()["frame"].as_u64().unwrap() as usize;
    d.pull(96000 - at);
    compare(&d.pull(96000), &looped(&d, "chord", 96000 * 2)[96000..]);
    // Stopping leaves the song's playhead where it was. Let go of the
    // clip and Space plays the whole song from there.
    d.space();
    assert_eq!(d.app.position, 96000 * 3);
    let_go(&mut d, "chord0");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    assert_eq!(d.app.looping, None);
    let changed = d.reference();
    compare(&d.pull(2048), &changed[96000 * 3..][..2048]);
}

#[test]
fn playback_follows_the_clip_you_open_or_let_go() {
    let mut d = open();
    let song = d.reference();
    let started = |d: &mut Desktop| {
        d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    };
    // With no clip open, the song plays.
    d.space();
    started(&mut d);
    assert_eq!(d.app.looping, None);
    compare(&d.pull(48000), &song[..48000]);
    // Opening a clip mid-song loops it from its start, with no Stop.
    click(&mut d, "chord2");
    started(&mut d);
    assert_eq!(d.app.looping.as_deref(), Some("chord"));
    compare(&d.pull(48000), &looped(&d, "chord", 48000));
    // Opening another clip loops that one from its start.
    (0..30).for_each(|_| d.frame(vec![]));
    click(&mut d, "beat3");
    started(&mut d);
    assert_eq!(d.app.looping.as_deref(), Some("beat"));
    compare(&d.pull(48000), &looped(&d, "beat", 48000));
    // Letting go plays the song from its beginning.
    let_go(&mut d, "beat3");
    started(&mut d);
    assert_eq!(d.app.looping, None);
    assert!(d.app.playing);
    compare(&d.pull(48000), &song[..48000]);
}

#[test]
fn an_open_clip_loops_until_the_ruler_returns_to_the_song() {
    let mut d = open();
    let song = d.reference();
    let started = |d: &mut Desktop| {
        d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    };
    let apart = |d: &mut Desktop| (0..30).for_each(|_| d.frame(vec![]));
    // A range on the song leaves Space looping the open clip.
    d.app.set_range(Some([96000, 192000]));
    click(&mut d, "chord2");
    d.space();
    started(&mut d);
    assert_eq!(d.app.looping.as_deref(), Some("chord"));
    compare(&d.pull(48000), &looped(&d, "chord", 48000));
    // The ruler belongs to the song. A Ctrl+drag across it lets go of the
    // clip and plays the range it marks, with no Stop.
    let (from, to) = (d.app.pages.probes["bar-3"], d.app.pages.probes["bar-5"]);
    d.app.probes.modifiers = Modifiers::COMMAND;
    gesture(&mut d, from, to, PointerButton::Primary, Modifiers::COMMAND);
    d.app.probes.modifiers = Modifiers::NONE;
    started(&mut d);
    assert_eq!((d.app.open_clip(), d.app.looping.clone()), (None, None));
    let [start, end] = d.app.range.unwrap();
    assert!(
        start.abs_diff(192000) < 600 && end.abs_diff(384000) < 600,
        "{start} {end}"
    );
    compare(&d.pull(4096), &song[start as usize..][..4096]);
    d.space();
    // Select range lets go of a clip and plays its bars of the song.
    apart(&mut d);
    click(&mut d, "chord6");
    click(&mut d, "select-range");
    assert_eq!(d.app.open_clip(), None);
    assert_eq!(d.app.range, Some([576000, 672000]));
    d.space();
    started(&mut d);
    assert_eq!(d.app.looping, None);
    compare(&d.pull(4096), &song[576000..][..4096]);
    d.space();
    // Even when stopped, a click on the ruler lets go of the open clip, so
    // Space plays the song. A click before the range cues its start.
    apart(&mut d);
    click(&mut d, "chord1");
    assert_eq!(d.app.open_clip().as_deref(), Some("chord"));
    click(&mut d, "bar-2");
    assert_eq!(d.app.open_clip(), None);
    let at = d.app.position as usize;
    assert_eq!(at, 576000);
    d.space();
    started(&mut d);
    assert_eq!(d.app.looping, None);
    compare(&d.pull(4096), &song[at..][..4096]);
    d.space();
}

#[test]
fn a_double_click_keeps_the_looping_clip_and_its_notes() {
    let mut d = glass();
    // Select every note of Glass, then loop it.
    let p = &d.app.pages.probes;
    let (high, low) = (p["hit-key2"], p["hit-key1"]);
    gesture(
        &mut d,
        high + vec2(-20., -6.),
        low + vec2(20., 6.),
        PointerButton::Primary,
        Modifiers::COMMAND,
    );
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![]);
    let all = ["key0", "key1", "key2", "key3", "key4"];
    assert_eq!(picked(&d), all);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    let alone = looped(&d, "chord", 96000 * 2);
    compare(&d.pull(48000), &alone[..48000]);
    let mut heard = 48000;
    // Like opening a pattern in FL Studio, a double-click on a lit copy
    // shows the hidden editor, and so does one on the clip's name in the
    // list. The clip stays open with every note selected, the loop goes on
    // from where it was, and the song never plays in between.
    for key in ["chord3", "bank-chord"] {
        click(&mut d, "editor-toggle");
        d.app.pages.probes.remove("lane");
        (0..60).for_each(|_| d.frame(vec![]));
        assert!(!d.app.pages.probes.contains_key("lane"));
        let at = d.app.pages.probes[key];
        d.motion(at);
        for pressed in [true, false, true, false] {
            d.button(at, pressed);
            assert_eq!(d.app.looping.as_deref(), Some("chord"), "{key}");
        }
        (0..60).for_each(|_| d.frame(vec![]));
        assert_eq!(d.app.looping.as_deref(), Some("chord"), "{key}");
        assert!(d.app.pages.probes.contains_key("lane"), "{key}");
        assert_eq!(picked(&d), all, "{key}");
        compare(&d.pull(24000), &alone[heard..][..24000]);
        heard += 24000;
    }
    d.space();
}

#[test]
fn one_click_on_a_lit_copy_lets_go_once_no_second_click_can_follow() {
    let mut d = glass();
    let song = d.reference();
    let apart = |d: &mut Desktop| (0..60).for_each(|_| d.frame(vec![]));
    // A click on a lit copy waits out egui's double-click window, then lets
    // go. While stopped nothing else redraws the editor, so it asks to be
    // drawn again when the window ends and lets go with no further input.
    apart(&mut d);
    let at = d.app.pages.probes["chord5"];
    d.motion(at);
    d.button(at, true);
    let release = vec![
        Input::PointerMoved(at),
        Input::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ];
    for events in [release, vec![]] {
        let output = d.frame_output(events, false);
        let wait = output.viewport_output[&ViewportId::ROOT].repaint_delay;
        assert!(wait <= Duration::from_millis(300), "{wait:?}");
        assert_eq!(d.app.open_clip().as_deref(), Some("chord"));
    }
    (0..20).for_each(|_| d.frame(vec![]));
    assert_eq!(d.app.open_clip(), None);
    // While the clip loops, a click on a lit copy lets go the same way and
    // the song plays from its beginning.
    click(&mut d, "chord5");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    assert_eq!(d.app.looping.as_deref(), Some("chord"));
    d.pull(4096);
    apart(&mut d);
    click(&mut d, "chord2");
    assert_eq!(d.app.looping.as_deref(), Some("chord"));
    (0..20).for_each(|_| d.frame(vec![]));
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing() && s.looping.is_none());
    assert_eq!(d.app.open_clip(), None);
    compare(&d.pull(4096), &song[..4096]);
    d.space();
    // A key ends the wait at once, so Space right after the click plays
    // the song, never the clip.
    apart(&mut d);
    click(&mut d, "chord5");
    apart(&mut d);
    click(&mut d, "chord5");
    d.space();
    assert_eq!(d.app.open_clip(), None);
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    assert_eq!(d.app.looping, None);
    compare(&d.pull(4096), &song[..4096]);
    d.space();
    // So does a press anywhere else. A click right after it on an empty
    // spot of the clip's track starts a new clip there, as it does with no
    // clip open, rather than painting another copy of the clip let go.
    apart(&mut d);
    click(&mut d, "chord5");
    apart(&mut d);
    click(&mut d, "chord5");
    let t = token(&d);
    let p = &d.app.pages.probes;
    let empty = pos2(p["bar-9"].x + 20., p["head-backing"].y);
    scope::tap(&mut d, empty);
    settle(&mut d, &t);
    let list = &data(&d).playlist;
    let (id, place) = d.app.pages.selected_pattern();
    assert_ne!(id, "chord");
    assert_eq!(list.patterns[id].track, "backing");
    assert_eq!(list.placements[place].tick, 8 * 3840);
    let copies = list.placements.values().filter(|p| p.pattern == "chord");
    assert_eq!(copies.count(), 8);
}

#[test]
fn a_note_pushed_past_the_clip_end_stays_on_the_grid() {
    let mut d = glass();
    let step = cell(&d);
    // Dragged far past the clip's end, the two-step note stops at the last
    // snap point inside the clip.
    let t = token(&d);
    drag(&mut d, "hit-key4", vec2(step * 12., 0.));
    settle(&mut d, &t);
    let moved = note(&d, "key4").unwrap();
    assert!(
        moved.tick.is_multiple_of(60) && (3600..3840).contains(&moved.tick),
        "{}",
        moved.tick
    );
    // A note drawn in the clip's last sliver lands on the grid too.
    let t = token(&d);
    let end = d.app.pages.probes["roll-bar-1"].x + 16. * step;
    let at = pos2(end - 2., d.app.pages.probes["hit-key0"].y);
    d.motion(at);
    d.button(at, true);
    d.button(at, false);
    settle(&mut d, &t);
    let events = &data(&d).playlist.patterns["chord"].events;
    let (_, drawn) = events.iter().find(|(k, _)| !k.starts_with("key")).unwrap();
    assert!(
        drawn.tick.is_multiple_of(60) && (3600..3840).contains(&drawn.tick),
        "{}",
        drawn.tick
    );
}

#[test]
fn every_copy_shows_the_clip_from_its_first_bar() {
    let mut d = open();
    let split = d.app.pages.probes["dock-split"];
    gesture(
        &mut d,
        split,
        split - vec2(0., 400.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    // The copy in the song's third bar still counts from bar 1, like the
    // others, because it is the same clip.
    click(&mut d, "chord2");
    d.app
        .pages
        .probes
        .retain(|k, _| !k.starts_with("roll-bar-"));
    d.frame(vec![]);
    assert!(d.app.pages.probes.contains_key("roll-bar-1"));
    assert!(!d.app.pages.probes.contains_key("roll-bar-3"));
    // While any copy plays, the playhead shows how far into the clip it
    // is. Halfway through the sixth bar, the sixth copy is eight steps in.
    let cursor = |d: &mut Desktop, position| {
        d.app.pages.probes.remove("editor-cursor");
        d.app.position = position;
        d.frame(vec![]);
        d.app.pages.probes.get("editor-cursor").map(|p| p.x)
    };
    let start = d.app.pages.probes["roll-bar-1"].x;
    let step = cell(&d);
    let x = cursor(&mut d, 5 * 96000 + 48000).unwrap();
    assert!((x - (start + 8. * step)).abs() < 0.5, "{x}");
    // The ruler belongs to the clip, so a click there leaves the song alone.
    let ruler = pos2(start + 4. * step, d.app.pages.probes["ruler"].y);
    d.motion(ruler);
    d.button(ruler, true);
    d.button(ruler, false);
    d.frame(vec![]);
    assert_eq!(d.app.position, 5 * 96000 + 48000);
}

/// What a track plays for a note, heard through a separate session.
pub(super) fn played(d: &Desktop, track: &str, note: Hit, frames: usize) -> Vec<[f32; 2]> {
    let path = d.dir.path().join("test.sqlite");
    let mut s = Session::open_native(&path, "check", philoop_music::Stop::default()).unwrap();
    s.prepare_audition(128, Output::Manual).unwrap();
    let registry = philoop::starter::registry();
    assert!(s.audition_note(0, track, &note, &registry).unwrap());
    let audio = s.pull(frames).unwrap();
    assert!(audio.iter().any(|x| x[0].abs() > 0.01));
    audio
}

#[test]
fn a_note_or_key_you_press_plays_and_lights_up() {
    let mut d = glass();
    let semitone = row(&d);
    // Like FL Studio, pressing a note plays it through the track's
    // instrument and lights its key until you let go.
    let at = d.app.pages.probes["hit-key4"];
    let g = note(&d, "key4").unwrap();
    d.motion(at);
    d.button(at, true);
    assert_eq!(d.app.pages.held, Some(67));
    motion::Film("roll", 5).snap(&mut d, "A held note plays and lights its key");
    assert_eq!(d.pull(4800), played(&d, "backing", g, 4800));
    // Dragging it a semitone higher plays the new pitch.
    for i in 1..=4 {
        d.motion(at - vec2(0., semitone * i as f32 / 4.));
    }
    assert_eq!(d.app.pages.held, Some(68));
    assert_eq!(
        d.pull(4800),
        played(&d, "backing", Hit { pitch: 68, ..g }, 4800)
    );
    // Letting go stops the light, and Undo puts the note back.
    let t = token(&d);
    press(
        &mut d,
        at - vec2(0., semitone),
        PointerButton::Primary,
        false,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(d.app.pages.held, None);
    undo(&mut d);
    // A key plays a note like the one you would draw, the last one touched.
    let key = pos2(
        d.app.pages.probes["start-key0"].x - 32.,
        d.app.pages.probes["hit-key3"].y,
    );
    d.motion(key);
    d.button(key, true);
    assert_eq!(d.app.pages.held, Some(69));
    let template = Hit {
        tick: 0,
        pitch: 69,
        ..g
    };
    assert_eq!(d.pull(4800), played(&d, "backing", template, 4800));
    d.button(key, false);
    d.frame(vec![]);
    assert_eq!(d.app.pages.held, None);
    // The note rings out its length and release, then stops.
    d.pull(48000);
    // Ctrl+click selects that key's notes in silence.
    press(
        &mut d,
        key,
        PointerButton::Primary,
        true,
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.pages.held, None);
    press(
        &mut d,
        key,
        PointerButton::Primary,
        false,
        Modifiers::COMMAND,
    );
    d.frame(vec![]);
    assert_eq!(picked(&d), ["key3"]);
    assert!(d.pull(4800).iter().all(|x| *x == [0.; 2]));
    // During playback a press lights the key but never stops the song.
    d.space();
    d.pull(9600);
    let at = d.app.pages.probes["hit-key2"];
    d.motion(at);
    d.button(at, true);
    assert_eq!(d.app.pages.held, Some(64));
    d.button(at, false);
    d.pull(9600);
    let state = d.status();
    assert_eq!(
        (state["playing"].clone(), state["frame"].clone()),
        (json!(true), json!(19200))
    );
}

#[test]
fn hold_and_drag_along_the_keyboard_for_a_glissando() {
    let mut d = glass();
    let semitone = row(&d);
    let p = &d.app.pages.probes;
    // C5, the chord's second note, and the keyboard left of the grid.
    let (left, right, c5) = (
        p["start-key0"].x - 32.,
        p["start-key0"].x - 8.,
        p["hit-key1"].y,
    );
    let key = |pitch: u8| pos2(left, c5 - semitone * (f32::from(pitch) - 60.));
    // Before any note is touched, a key plays a loud sixteenth.
    let tone = |pitch| Hit {
        tick: 0,
        duration: philoop_music::playlist::STEP,
        pitch,
        velocity: 100,
        pan: 0,
    };
    d.motion(key(60));
    d.button(key(60), true);
    // Up a third and back down. Each key plays as the pointer reaches it.
    for pitch in [60, 61, 62, 63, 64, 63, 62] {
        d.motion(key(pitch));
        assert_eq!(d.app.pages.held, Some(pitch));
        assert_eq!(d.pull(2400), played(&d, "backing", tone(pitch), 2400));
    }
    // A held key stays lit, long after a click would have timed out.
    (0..90).for_each(|_| d.frame(vec![]));
    assert_eq!(d.app.pages.held, Some(62));
    motion::Film("roll", 6).snap(&mut d, "A held white key lights up notched");
    d.button(key(62), false);
    d.frame(vec![]);
    assert_eq!(d.app.pages.held, None);
    // Past the black keys' ends a white key widens, as on a piano, so the
    // upper half of C#5's row plays D5 there and the lower half C5.
    for (y, pitch) in [(c5 - semitone * 1.25, 62), (c5 - semitone * 0.75, 60)] {
        let at = pos2(right, y);
        d.motion(at);
        d.button(at, true);
        assert_eq!(d.app.pages.held, Some(pitch));
        d.button(at, false);
    }
    // Playing the keys changes no notes.
    assert_eq!(data(&d).playlist.patterns["chord"].events.len(), 5);
}

#[test]
fn the_view_follows_the_editor_size_until_you_scroll() {
    let mut d = glass();
    let shown = |d: &mut Desktop| {
        d.app.pages.probes.clear();
        d.frame(vec![]);
        ["key0", "key1", "key2", "key3", "key4"]
            .iter()
            .filter(|k| d.app.pages.probes.contains_key(&format!("hit-{k}")))
            .count()
    };
    assert_eq!(shown(&mut d), 5);
    // A shorter editor centers again on the keys with the most notes, as
    // when a window opens small and then grows.
    let split = d.app.pages.probes["dock-split"];
    gesture(
        &mut d,
        split,
        split + vec2(0., 300.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    assert_eq!(shown(&mut d), 4);
    // Once you scroll, the view stays where you put it.
    let unscrolled = d.app.pages.probes["hit-key2"].y;
    let at = d.app.pages.probes["roll"];
    d.frame(vec![
        Input::PointerMoved(at),
        Input::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0., -40.),
            modifiers: Modifiers::NONE,
        },
    ]);
    (0..30).for_each(|_| d.frame(vec![]));
    let before = d.app.pages.probes["hit-key2"].y;
    assert!(before < unscrolled, "{before} {unscrolled}");
    let split = d.app.pages.probes["dock-split"];
    gesture(
        &mut d,
        split,
        split + vec2(0., 60.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    d.frame(vec![]);
    assert_eq!(d.app.pages.probes["hit-key2"].y, before + 60.);
}

#[test]
fn a_looping_clip_starts_over_at_its_new_length() {
    let mut d = glass();
    let started = |d: &mut Desktop, length: u64| {
        d.wait(|s| {
            s.playing && !s.control.as_ref().unwrap().preparing() && s.loop_length == length
        });
    };
    d.space();
    started(&mut d, 3840);
    d.pull(4096);
    // Steps stops where the clip would lose a note. Glass's last note
    // starts in its 13th step.
    let at = d.app.pages.probes["clip-steps"];
    let t = token(&d);
    gesture(
        &mut d,
        at,
        at - vec2(200., 0.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.patterns["chord"].length, 13 * 240);
    // The loop starts over at the new length, with no Stop.
    started(&mut d, 13 * 240);
    assert_eq!(d.app.looping.as_deref(), Some("chord"));
    compare(&d.pull(78000 * 2), &looped(&d, "chord", 78000 * 2));
    // A copy sits in the song's last bar. Lengthened past the End, it makes
    // the song longer, and the loop starts over at the new length.
    let t = token(&d);
    gesture(
        &mut d,
        at,
        at + vec2(400., 0.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let length = data(&d).playlist.patterns["chord"].length;
    assert!(length > 16 * 240, "{length}");
    assert!(d.app.dialog == Dialog::None);
    assert!(d.app.song.as_ref().unwrap().frames > 8 * 96000);
    started(&mut d, length);
    compare(&d.pull(96000), &looped(&d, "chord", 96000));
    d.space();
}
