//! The Piano roll through the real frame, as FL Studio's: its Draw, Paint,
//! Delete and Select tools, the snap and channel menus, ghost notes, the
//! velocity lane, its keys, the notes and keys you hear, its playhead in
//! PAT and SONG, and the agent's focus on selected notes. Each gesture is
//! one edit, so one Undo reverses it, and Esc cancels a drag.
use super::pages::{self, at, click, settle, token};
use super::*;
use crate::fl::{Focus, Mode};
use crate::windows::Win;
use philoop_music::playlist::{Note, STEP};
use std::collections::{BTreeMap, BTreeSet};

/// The fixture song's Glass on Keys, in a Piano roll filling the
/// workspace, as a musician would make it for room.
fn glass() -> Desktop {
    roll("glass", "keys")
}
fn roll(pattern: &str, channel: &str) -> Desktop {
    let mut d = pages::open();
    d.app.select_pattern(pattern);
    d.app.select_channel(channel);
    d.app.fl.windows.maximize(&Win::PianoRoll);
    d.frame(vec![]);
    d.frame(vec![]);
    d
}
fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}
fn events<'a>(d: &'a Desktop, pattern: &str) -> &'a BTreeMap<String, Note> {
    &data(d).playlist.patterns[pattern].events
}
fn note(d: &Desktop, key: &str) -> Option<Note> {
    events(d, "glass").get(key).cloned()
}
/// The one note of Glass that the fixture song did not have.
fn added(d: &Desktop) -> Note {
    let mut new = events(d, "glass")
        .iter()
        .filter(|(k, _)| !k.starts_with("key"))
        .map(|(_, n)| n.clone());
    let n = new.next().expect("a new note");
    assert!(new.next().is_none());
    n
}
fn length(d: &Desktop, pattern: &str) -> u64 {
    data(d)
        .view
        .patterns
        .iter()
        .find(|p| p.id == pattern)
        .unwrap()
        .length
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
fn drag(d: &mut Desktop, key: &str, delta: Vec2) {
    let a = at(d, key);
    gesture(d, a, a + delta, PointerButton::Primary, Modifiers::NONE);
}
fn right_click(d: &mut Desktop, at: Pos2) {
    for pressed in [true, false] {
        press(d, at, PointerButton::Secondary, pressed, Modifiers::NONE);
    }
    d.frame(vec![]);
}
/// Points per sixteenth, from the two-step Glass note's ends.
fn cell(d: &Desktop) -> f32 {
    (at(d, "end-key4").x - at(d, "start-key4").x + 5.) / 2.
}
/// Points per semitone, from the chord's F and C seven semitones apart.
fn row(d: &Desktop) -> f32 {
    (at(d, "hit-key0").y - at(d, "hit-key1").y) / 7.
}
/// The middle of a pitch's row, from C5's.
fn pitch_y(d: &Desktop, pitch: u8) -> f32 {
    at(d, "hit-key1").y - (f32::from(pitch) - 60.) * row(d)
}
fn undo(d: &mut Desktop) {
    let t = token(d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(d, &t);
}
fn notes_focus(pattern: &str, events: &[&str]) -> Focus {
    Focus::Notes {
        pattern: pattern.into(),
        events: events.iter().map(|e| e.to_string()).collect(),
    }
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

/// What the Keys Sampler plays for a pitch you press, as the Piano roll
/// plays a key or a note, heard through a separate session.
fn played(d: &Desktop, pitch: u8, frames: usize) -> Vec<[f32; 2]> {
    let path = d.workspace();
    let mut s = Session::open_native(&path, "check", philoop_music::Stop::default()).unwrap();
    s.prepare_audition(128, Output::Manual).unwrap();
    let note = Note {
        channel: "keys".into(),
        tick: 0,
        duration: STEP,
        pitch,
        velocity: 100,
        pan: 0,
        ..Default::default()
    };
    assert!(s
        .audition_note(0, &note, &philoop_music::Registry::default())
        .unwrap());
    let audio = s.pull(frames).unwrap();
    assert!(audio.iter().any(|x| x[0].abs() > 0.01));
    audio
}

#[test]
fn the_piano_roll_shows_the_selected_channel_in_the_current_pattern() {
    let mut d = roll("pocket", "snare");
    // Like FL Studio's "Piano roll - Snare ▸", with its notes from the
    // pattern's bar 1 and the other channels' notes dimmed behind them.
    assert!(texts(&mut d).iter().any(|t| t == "Piano roll - Snare"));
    let probes = &d.app.pages.probes;
    for key in [
        "hit-snare-4",
        "hit-snare-12",
        "ghost-kick-0",
        "ghost-hat-2",
        "roll-bar-1",
    ] {
        assert!(probes.contains_key(key), "{key}");
    }
    assert!(!probes.contains_key("ghost-snare-4") && !probes.contains_key("hit-hat-2"));
    // The ruler counts from the pattern's own start, beat by beat.
    let step = (at(&d, "end-snare-4").x - at(&d, "start-snare-4").x + 5.) / 1.;
    assert!((at(&d, "roll-bar-2").x - at(&d, "roll-bar-1").x - 16. * step).abs() < 0.5);
    // Another pattern and channel show their notes. C5 is MIDI 60.
    d.app.select_pattern("glass");
    d.app.select_channel("keys");
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Piano roll - Keys"));
    assert!(shown.iter().any(|t| t == "C5"));
    assert!(at(&d, "hit-key1").y > at(&d, "hit-key2").y);
}

#[test]
fn a_new_note_copies_the_last_note_touched() {
    let mut d = glass();
    pages::motion::Film("roll", 0).snap(&mut d, "Glass in FL Studio's Piano roll");
    // Touch the two-step note, then click earlier on its row.
    click(&mut d, "hit-key4");
    assert_eq!(d.app.roll_picked(), ["key4"]);
    // The selected note is what a request to the agent is about.
    assert_eq!(d.app.fl.focus, notes_focus("glass", &["key4"]));
    let at = pos2(at(&d, "hit-key0").x, at(&d, "hit-key4").y);
    let t = token(&d);
    let before = d.reference();
    d.motion(at);
    d.button(at, true);
    // Like FL Studio, the note shows as soon as you press.
    pages::motion::Film("roll", 1).snap(&mut d, "The new note shows while the button is down");
    d.button(at, false);
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 6);
    let new = added(&d);
    assert_eq!(
        (new.channel.as_str(), new.pitch, new.duration, new.velocity),
        ("keys", 67, 480, 75)
    );
    assert!(new.tick > 240 && new.tick < 2880, "{}", new.tick);
    assert_ne!(before, d.reference());
    // Clicking empty space lets go of the selection, as in FL Studio, and
    // of the agent's focus with it.
    assert!(d.app.roll_picked().is_empty());
    assert_eq!(d.app.fl.focus, Focus::None);
    undo(&mut d);
    assert_eq!(events(&d, "glass").len(), 5);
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
    assert_eq!(d.app.roll_picked(), ["key4"]);
    // The right end grows by three steps. Past the bar's end the pattern
    // grows by a bar, as FL Studio's automatic length does.
    let t = token(&d);
    drag(&mut d, "end-key4", vec2(step * 3., 0.));
    settle(&mut d, &t);
    let longer = note(&d, "key4").unwrap();
    assert_eq!((longer.tick, longer.duration), (3120, 1200));
    assert_eq!(length(&d, "glass"), 2 * 3840);
    // The left end trims the start and keeps the end.
    let t = token(&d);
    drag(&mut d, "start-key4", vec2(step, 0.));
    settle(&mut d, &t);
    let trimmed = note(&d, "key4").unwrap();
    assert_eq!((trimmed.tick, trimmed.duration), (3360, 960));
    pages::motion::Film("roll", 2).snap(&mut d, "Moved, lengthened and trimmed");
    // Each gesture is one edit.
    undo(&mut d);
    assert_eq!(note(&d, "key4"), Some(longer));
    undo(&mut d);
    assert_eq!(note(&d, "key4"), Some(moved));
    assert_eq!(length(&d, "glass"), 3840);
    // A new note copies the last note touched, the trimmed one.
    let at = at(&d, "hit-key0") + vec2(0., -semitone * 3.);
    let t = token(&d);
    d.click(at);
    settle(&mut d, &t);
    let new = added(&d);
    assert_eq!((new.pitch, new.duration), (56, 960));
}

#[test]
fn right_drag_removes_every_note_it_crosses() {
    let mut d = glass();
    let (top, bottom) = (at(&d, "hit-key3"), at(&d, "hit-key0"));
    let t = token(&d);
    gesture(
        &mut d,
        top - vec2(0., 12.),
        pos2(top.x, bottom.y + 12.),
        PointerButton::Secondary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").keys().collect::<Vec<_>>(), ["key4"]);
    // One edit removed all four, and one Undo brings them back.
    undo(&mut d);
    assert_eq!(events(&d, "glass").len(), 5);
    // A right-click removes just the note under the pointer.
    let t = token(&d);
    let at = at(&d, "hit-key2");
    right_click(&mut d, at);
    settle(&mut d, &t);
    assert!(note(&d, "key2").is_none() && note(&d, "key1").is_some());
}

#[test]
fn ctrl_drag_selects_notes_for_the_keys() {
    let mut d = glass();
    let (high, low) = (at(&d, "hit-key2"), at(&d, "hit-key1"));
    // Ctrl+drag a box over the two middle notes of the chord.
    gesture(
        &mut d,
        high + vec2(-20., -6.),
        low + vec2(20., 6.),
        PointerButton::Primary,
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.roll_picked(), ["key1", "key2"]);
    assert_eq!(d.app.fl.focus, notes_focus("glass", &["key1", "key2"]));
    pages::motion::Film("roll", 3).snap(&mut d, "Two selected notes turn red");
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
    // Shift+Right moves them later by the snap, a step here.
    let t = token(&d);
    d.key(Key::ArrowRight, Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key1").unwrap().tick, 14 + 240);
    // Delete removes the selection, and Undo restores it.
    let t = token(&d);
    d.key(Key::Delete, Modifiers::NONE);
    settle(&mut d, &t);
    assert!(note(&d, "key1").is_none() && note(&d, "key2").is_none());
    assert!(note(&d, "key0").is_some());
    assert_eq!(d.app.fl.focus, Focus::None);
    undo(&mut d);
    assert_eq!(pitch(&d, "key1"), 73);
    // Ctrl+A selects every note and Ctrl+D none.
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![]);
    assert_eq!(
        d.app.roll_picked(),
        ["key0", "key1", "key2", "key3", "key4"]
    );
    d.key(Key::D, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(d.app.roll_picked().is_empty());
    assert_eq!(d.app.fl.focus, Focus::None);
}

#[test]
fn shift_drag_copies_the_notes() {
    let mut d = glass();
    let (step, semitone) = (cell(&d), row(&d));
    let from = at(&d, "hit-key4");
    let t = token(&d);
    gesture(
        &mut d,
        from,
        from + vec2(-step * 4., semitone * 2.),
        PointerButton::Primary,
        Modifiers::SHIFT,
    );
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 6);
    assert_eq!(
        note(&d, "key4").map(|n| (n.tick, n.pitch)),
        Some((2880, 67))
    );
    let copy = added(&d);
    assert_eq!((copy.tick, copy.pitch, copy.duration), (1920, 65, 480));
    // The copy is the selection now.
    let id = events(&d, "glass")
        .iter()
        .find(|(k, _)| !k.starts_with("key"))
        .map(|(k, _)| k.clone())
        .unwrap();
    assert_eq!(d.app.roll_picked(), std::slice::from_ref(&id));
    assert_eq!(d.app.fl.focus, notes_focus("glass", &[id.as_str()]));
    undo(&mut d);
    assert_eq!(events(&d, "glass").len(), 5);
}

#[test]
fn the_velocity_lane_sets_each_stem_it_crosses() {
    let mut d = glass();
    let stem = at(&d, "stem-key4");
    let lane = at(&d, "lane");
    let original = d.reference();
    // Drag the Glass note's stem up to the top of the lane.
    let t = token(&d);
    gesture(
        &mut d,
        stem,
        pos2(stem.x + 1., lane.y - 44.),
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
    pages::motion::Film("roll", 4).snap(&mut d, "A louder stem in the velocity lane");
    // Esc cancels a lane drag in progress.
    let stem = at(&d, "stem-key4");
    d.motion(stem);
    d.button(stem, true);
    d.motion(stem + vec2(0., 30.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(stem + vec2(0., 30.), false);
    pages::saved(&mut d);
    assert_eq!(note(&d, "key4").unwrap().velocity, louder);
    // A sweep across the chord's stems sets all four as one edit.
    let first = at(&d, "stem-key0");
    let last = at(&d, "stem-key3");
    let t = token(&d);
    gesture(
        &mut d,
        pos2(first.x + 1., lane.y + 20.),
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
    // With notes selected, the lane edits only them, as in FL Studio.
    click(&mut d, "hit-key1");
    let t = token(&d);
    let end = at(&d, "stem-key4").x + 4.;
    gesture(
        &mut d,
        pos2(first.x + 1., lane.y + 20.),
        pos2(end, lane.y + 20.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(note(&d, "key1").unwrap().velocity, soft);
    for (key, velocity) in [("key0", 75), ("key2", 75), ("key3", 75), ("key4", louder)] {
        assert_eq!(note(&d, key).unwrap().velocity, velocity, "{key}");
    }
}

#[test]
fn ctrl_click_a_key_for_its_notes() {
    let mut d = glass();
    // Ctrl+click the low F, F4, on the keyboard left of the grid.
    let key = at(&d, "key-53");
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
    assert_eq!(d.app.roll_picked(), ["key0"]);
    assert_eq!(d.app.fl.focus, notes_focus("glass", &["key0"]));
    // A plain click on a key changes nothing.
    d.click(key);
    d.frame(vec![]);
    assert_eq!(d.app.roll_picked(), ["key0"]);
    assert_eq!(events(&d, "glass").len(), 5);
}

#[test]
fn a_note_or_key_you_press_plays_and_lights_up() {
    let mut d = glass();
    let semitone = row(&d);
    // Like FL Studio, pressing a note plays it through the channel and
    // lights its key until you let go.
    let at = at(&d, "hit-key4");
    d.motion(at);
    d.button(at, true);
    assert_eq!(d.app.roll_held(), Some(67));
    pages::motion::Film("roll", 5).snap(&mut d, "A held note plays and lights its key");
    assert_eq!(d.pull(4800), played(&d, 67, 4800));
    // Dragging it a semitone higher plays the new pitch.
    for i in 1..=4 {
        d.motion(at - vec2(0., semitone * i as f32 / 4.));
    }
    assert_eq!(d.app.roll_held(), Some(68));
    assert_eq!(d.pull(4800), played(&d, 68, 4800));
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
    assert_eq!(d.app.roll_held(), None);
    undo(&mut d);
    // A key plays its pitch.
    let key = pages::at(&d, "key-69");
    d.motion(key);
    d.button(key, true);
    assert_eq!(d.app.roll_held(), Some(69));
    assert_eq!(d.pull(4800), played(&d, 69, 4800));
    d.button(key, false);
    d.frame(vec![]);
    assert_eq!(d.app.roll_held(), None);
    // The Sampler plays its tone to the end, then stops.
    d.pull(48000);
    // Ctrl+click selects that key's notes in silence.
    press(
        &mut d,
        key,
        PointerButton::Primary,
        true,
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.roll_held(), None);
    press(
        &mut d,
        key,
        PointerButton::Primary,
        false,
        Modifiers::COMMAND,
    );
    d.frame(vec![]);
    assert_eq!(d.app.roll_picked(), ["key3"]);
    assert!(d.pull(4800).iter().all(|x| *x == [0.; 2]));
    // During playback a press lights the key but never stops the song.
    d.space();
    d.pull(9600);
    let at = pages::at(&d, "hit-key2");
    d.motion(at);
    d.button(at, true);
    assert_eq!(d.app.roll_held(), Some(64));
    d.button(at, false);
    d.pull(9600);
    let state = d.status();
    assert_eq!(
        (state["playing"].clone(), state["frame"].clone()),
        (json!(true), json!(19200))
    );
    d.space();
}

#[test]
fn hold_and_drag_along_the_keyboard_for_a_glissando() {
    let mut d = glass();
    let semitone = row(&d);
    let key = |d: &Desktop, pitch: u8| at(d, &format!("key-{pitch}"));
    d.motion(key(&d, 60));
    d.button(key(&d, 60), true);
    // Up a third and back down. Each key plays as the pointer reaches it.
    for pitch in [60, 61, 62, 63, 64, 63, 62] {
        d.motion(key(&d, pitch));
        assert_eq!(d.app.roll_held(), Some(pitch));
        assert_eq!(d.pull(2400), played(&d, pitch, 2400));
    }
    // A held key stays lit, long after a click would have timed out.
    (0..90).for_each(|_| d.frame(vec![]));
    assert_eq!(d.app.roll_held(), Some(62));
    pages::motion::Film("roll", 6).snap(&mut d, "A held white key lights up orange");
    d.button(key(&d, 62), false);
    d.frame(vec![]);
    assert_eq!(d.app.roll_held(), None);
    // Past the black keys' ends a white key widens, as on a piano, so the
    // upper half of C#5's row plays D5 there and the lower half C5.
    let (right, c5) = (at(&d, "roll-bar-1").x - 6., key(&d, 60).y);
    for (y, pitch) in [(c5 - semitone * 1.25, 62), (c5 - semitone * 0.75, 60)] {
        let at = pos2(right, y);
        d.motion(at);
        d.button(at, true);
        assert_eq!(d.app.roll_held(), Some(pitch));
        d.button(at, false);
    }
    // Playing the keys changes no notes.
    assert_eq!(events(&d, "glass").len(), 5);
}

#[test]
fn a_note_pushed_past_the_pattern_end_grows_it_on_the_grid() {
    let mut d = glass();
    let step = cell(&d);
    // In FL Studio a pattern is as long as the bars its notes reach. Pushed
    // twelve steps on, past the end, the note lands on the grid in bar 2
    // and Glass grows to two bars.
    let t = token(&d);
    drag(&mut d, "hit-key4", vec2(step * 12., 0.));
    settle(&mut d, &t);
    let moved = note(&d, "key4").unwrap();
    assert_eq!(moved.tick, 2880 + 12 * 240);
    assert_eq!(length(&d, "glass"), 2 * 3840);
    // A note drawn in bar 3 lands on the grid there too, and Glass grows
    // to three bars.
    let t = token(&d);
    let at = pos2(at(&d, "roll-bar-1").x + 33.3 * step, at(&d, "hit-key0").y);
    d.click(at);
    settle(&mut d, &t);
    let drawn = added(&d);
    assert_eq!(drawn.tick, 33 * 240);
    assert_eq!(length(&d, "glass"), 3 * 3840);
    // Undo takes Glass back to its bar, one gesture at a time.
    undo(&mut d);
    assert_eq!(length(&d, "glass"), 2 * 3840);
    undo(&mut d);
    assert_eq!(length(&d, "glass"), 3840);
}

#[test]
fn every_clip_shows_the_pattern_from_its_bar_1() {
    let mut d = glass();
    let bar1 = at(&d, "roll-bar-1");
    let step = cell(&d);
    assert!((at(&d, "roll-bar-2").x - bar1.x - 16. * step).abs() < 0.5);
    // Stopped, there is no playhead, even with the song's position inside
    // a clip of Glass, half way through its sixth bar.
    let start = 5 * 96000 + 48000;
    d.app.position = start;
    d.app.pages.probes.remove("roll-cursor");
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("roll-cursor"));
    // While the song plays, the playhead shows how far into that clip the
    // song is, counted from the pattern's bar 1: eight steps and on.
    assert_eq!(d.app.fl.mode, Mode::Song);
    d.space();
    d.wait(|s| s.playing);
    d.pull(4800);
    d.wait(|a| a.position > start);
    d.frame(vec![]);
    let x = at(&d, "roll-cursor").x;
    // At 120 BPM a tick is 25 frames.
    let into = (d.app.position - 5 * 96000) as f32 / 25.;
    let expected = bar1.x + into / 240. * step;
    assert!((x - expected).abs() < 0.5, "{x} {expected}");
    assert!(into > 8. * 240.);
    // Stop returns to where playback began. The ruler belongs to the
    // pattern, so a click there leaves the song alone.
    d.space();
    assert_eq!(d.app.position, start);
    let ruler = pos2(bar1.x + 4. * step, at(&d, "roll-ruler").y);
    d.click(ruler);
    d.frame(vec![]);
    assert_eq!(d.app.position, start);
    assert_eq!(d.app.fl.mode, Mode::Song);
}

#[test]
fn the_view_follows_the_window_size_until_you_scroll() {
    let mut d = pages::open();
    d.app.select_pattern("glass");
    d.app.select_channel("keys");
    let shown = |d: &mut Desktop| {
        d.app.pages.probes.clear();
        d.frame(vec![]);
        ["key0", "key1", "key2", "key3", "key4"]
            .iter()
            .filter(|k| d.app.pages.probes.contains_key(&format!("hit-{k}")))
            .count()
    };
    // The Piano roll opens on the notes.
    assert_eq!(shown(&mut d), 5);
    // A shorter window centers again on the keys with the most notes.
    let edge = |d: &Desktop| {
        let r = d.app.fl.windows.rect(&Win::PianoRoll).unwrap();
        pos2(r.center().x, r.bottom() - 2.)
    };
    let from = edge(&d);
    gesture(
        &mut d,
        from,
        from - vec2(0., 400.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    assert!(d.app.fl.windows.rect(&Win::PianoRoll).unwrap().height() < 340.);
    assert_eq!(shown(&mut d), 4);
    // Once you scroll, the view stays where you put it.
    let unscrolled = at(&d, "hit-key2").y;
    let inside = at(&d, "roll");
    d.frame(vec![
        Input::PointerMoved(inside),
        Input::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0., -40.),
            modifiers: Modifiers::NONE,
        },
    ]);
    (0..30).for_each(|_| d.frame(vec![]));
    let before = at(&d, "hit-key2").y;
    assert!(before < unscrolled, "{before} {unscrolled}");
    let from = edge(&d);
    gesture(
        &mut d,
        from,
        from + vec2(0., 60.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    d.frame(vec![]);
    assert_eq!(at(&d, "hit-key2").y, before);
}

#[test]
fn space_loops_the_pattern_on_its_own_in_pat() {
    let mut d = glass();
    let song = d.reference();
    // The song's position waits at bar 4.
    d.app.position = 96000 * 3;
    // In PAT, FL Studio's pattern mode, Space loops the pattern by itself
    // through the mixer, from its start.
    d.key(Key::L, Modifiers::NONE);
    assert_eq!(d.app.fl.mode, Mode::Pattern);
    d.space();
    d.wait(|s| s.playing);
    assert_eq!(d.app.looping.as_deref(), Some("glass"));
    let alone = d.pattern_loop("glass", 96000 * 2);
    compare(&d.pull(96000 * 2), &alone);
    assert_ne!(alone[..2048], song[..2048]);
    // The song's position stays put while the Piano roll's playhead counts
    // the pattern's own time: half a bar is eight steps.
    d.pull(48000);
    d.wait(|app| app.loop_frame == 48000);
    d.frame(vec![]);
    assert_eq!(d.app.position, 96000 * 3);
    let x = at(&d, "roll-cursor").x;
    let half = at(&d, "roll-bar-1").x + 8. * cell(&d);
    assert!((x - half).abs() < 0.5, "{x} {half}");
    // A note removed while it loops is gone from the next pass, which plays
    // as a loop's second pass does.
    let t = token(&d);
    let key4 = at(&d, "hit-key4");
    right_click(&mut d, key4);
    settle(&mut d, &t);
    assert!(note(&d, "key4").is_none());
    let frame = d.status()["frame"].as_u64().unwrap() as usize;
    d.pull(96000 - frame);
    compare(&d.pull(96000), &d.pattern_loop("glass", 96000 * 2)[96000..]);
    // Stopping leaves the song's position where it was, and in SONG Space
    // plays the song from there.
    d.space();
    assert_eq!(d.app.position, 96000 * 3);
    d.key(Key::L, Modifiers::NONE);
    d.space();
    d.wait(|s| s.playing);
    assert_eq!(d.app.looping, None);
    compare(&d.pull(2048), &d.played(96000 * 3, 2048));
    d.space();
}

#[test]
fn a_looping_pattern_keeps_its_place_at_its_new_length() {
    let mut d = glass();
    let started = |d: &mut Desktop, length: u64| {
        d.wait(|s| {
            s.playing
                && !s.pending()
                && s.looping.as_deref() == Some("glass")
                && s.loop_length == length
        });
        d.caught_up();
    };
    d.key(Key::L, Modifiers::NONE);
    d.space();
    started(&mut d, 3840);
    d.pull(4096);
    // The last note's end pulled into bar 2 makes Glass two bars long, as
    // FL Studio's automatic length does. The loop plays on from where it
    // is at its new length, with no Stop.
    let t = token(&d);
    let step = cell(&d);
    drag(&mut d, "end-key4", vec2(step * 3., 0.));
    settle(&mut d, &t);
    assert_eq!(length(&d, "glass"), 2 * 3840);
    started(&mut d, 2 * 3840);
    let longer = d.pattern_loop("glass", 4096 + 96000 * 2);
    compare(&d.pull(96000 * 2), &longer[4096..]);
    // Its clip in the song's last bar now reaches past the End, so the
    // song grows.
    assert!(d.app.song.as_ref().unwrap().frames > 8 * 96000);
    // Undo shortens it again, and the loop plays on at one bar.
    undo(&mut d);
    started(&mut d, 3840);
    let shorter = d.pattern_loop("glass", 4096 + 96000);
    compare(&d.pull(96000), &shorter[4096..]);
    d.space();
}

/// Like a DAW, the mix waits loaded on the open output: the song's as the
/// song opens, the pattern's once PAT is on, and still the pattern's after
/// Stop, so Space in PAT plays again at once.
#[test]
fn space_in_pat_plays_again_on_the_open_output() {
    let mut d = glass();
    let started = |d: &mut Desktop| {
        d.wait(|s| s.playing && !s.pending() && s.looping.as_deref() == Some("glass"))
    };
    let clock = |d: &Desktop| d.status()["output"].as_u64().unwrap();
    let ready = |d: &Desktop| d.inspect(|s| (s.prepared(), s.looping().map(String::from)));
    assert_eq!(ready(&d), (true, None));
    d.key(Key::L, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(ready(&d), (true, Some("glass".into())));
    d.space();
    started(&mut d);
    d.pull(4800);
    let before = clock(&d);
    d.space();
    d.frame(vec![]);
    assert_eq!(ready(&d), (true, Some("glass".into())));
    d.space();
    started(&mut d);
    compare(&d.pull(4800), &d.pattern_loop("glass", 4800));
    assert!(clock(&d) >= before + 4800, "the output started over");
    d.space();
}

#[test]
fn the_paint_delete_and_select_tools_work_like_fl_studios() {
    let mut d = glass();
    let step = cell(&d);
    let bar1 = at(&d, "roll-bar-1");
    // B picks the Paint tool. A drag along an empty row lays a line of
    // notes, each as long as the last note touched, here FL Studio's
    // default step, as one edit.
    d.key(Key::B, Modifiers::NONE);
    let from = pos2(bar1.x + step * 0.25, pitch_y(&d, 72));
    let t = token(&d);
    gesture(
        &mut d,
        from,
        from + vec2(step * 6.5, 4.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let line = |d: &Desktop, pitch| {
        let mut ticks: Vec<(u64, u64)> = events(d, "glass")
            .values()
            .filter(|n| n.pitch == pitch)
            .map(|n| (n.tick, n.duration))
            .collect();
        ticks.sort();
        ticks
    };
    assert_eq!(
        line(&d, 72),
        (0..7).map(|i| (i * 240, 240)).collect::<Vec<_>>()
    );
    undo(&mut d);
    assert!(line(&d, 72).is_empty());
    // With Shift it paints a monophonic line that follows the pointer up
    // and down and replaces the notes it covers: four steps rising from
    // C6 over the chord leave only its answer.
    let from = pos2(bar1.x + step * 0.25, pitch_y(&d, 72));
    let t = token(&d);
    d.motion(from);
    press(&mut d, from, PointerButton::Primary, true, Modifiers::SHIFT);
    for (steps, pitch) in [(0.875, 72), (1.875, 74), (2.875, 76)] {
        d.motion(pos2(from.x + step * steps, pitch_y(&d, pitch)));
    }
    let to = pos2(from.x + step * 2.875, pitch_y(&d, 76));
    press(&mut d, to, PointerButton::Primary, false, Modifiers::SHIFT);
    settle(&mut d, &t);
    let left: Vec<&String> = events(&d, "glass")
        .keys()
        .filter(|k| k.starts_with("key"))
        .collect();
    assert_eq!(left, ["key4"]);
    let mut laid: Vec<(u64, u8)> = events(&d, "glass")
        .iter()
        .filter(|(k, _)| !k.starts_with("key"))
        .map(|(_, n)| (n.tick, n.pitch))
        .collect();
    laid.sort();
    assert_eq!(laid, [(0, 72), (240, 72), (480, 74), (720, 76)]);
    undo(&mut d);
    assert_eq!(events(&d, "glass").len(), 5);
    // D picks the Delete tool: a click removes a note and a drag every
    // note it crosses, one edit each.
    d.key(Key::D, Modifiers::NONE);
    let t = token(&d);
    click(&mut d, "hit-key4");
    settle(&mut d, &t);
    assert!(note(&d, "key4").is_none());
    let (top, bottom) = (at(&d, "hit-key3"), at(&d, "hit-key0"));
    let t = token(&d);
    gesture(
        &mut d,
        top - vec2(0., 12.),
        pos2(top.x, bottom.y + 12.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert!(events(&d, "glass").is_empty());
    undo(&mut d);
    undo(&mut d);
    assert_eq!(events(&d, "glass").len(), 5);
    // E picks the Select tool: a drag from empty space draws a selection
    // box with no Ctrl, Shift adds to it, and a click on empty space lets
    // go. Nothing is drawn.
    d.key(Key::E, Modifiers::NONE);
    let empty = pos2(bar1.x + step * 9.5, pitch_y(&d, 70));
    let corner = pos2(bar1.x + step * 4., pitch_y(&d, 59));
    gesture(
        &mut d,
        empty,
        corner,
        PointerButton::Primary,
        Modifiers::NONE,
    );
    assert_eq!(d.app.roll_picked(), ["key1", "key2", "key3"]);
    let answer = at(&d, "hit-key4");
    gesture(
        &mut d,
        answer + vec2(step * 3., -12.),
        answer + vec2(-step * 0.5, 12.),
        PointerButton::Primary,
        Modifiers::SHIFT,
    );
    assert_eq!(d.app.roll_picked(), ["key1", "key2", "key3", "key4"]);
    d.click(empty);
    d.frame(vec![]);
    assert!(d.app.roll_picked().is_empty());
    assert_eq!(events(&d, "glass").len(), 5);
    // The title bar's tools do the same, as in FL Studio.
    click(&mut d, "roll-draw");
    let t = token(&d);
    d.click(empty);
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 6);
    click(&mut d, "roll-select");
    let before = token(&d);
    d.click(empty + vec2(step * 2., 0.));
    pages::saved(&mut d);
    assert_eq!(token(&d), before);
}

#[test]
fn ghost_notes_show_other_channels_and_a_double_right_click_swaps_to_one() {
    let mut d = roll("pocket", "snare");
    let hat = at(&d, "ghost-hat-2") - vec2(4., 0.);
    // A ghost note shows but stays as it is: a click there draws a Snare
    // note, and a right-click removes nothing.
    let t = token(&d);
    d.click(hat);
    settle(&mut d, &t);
    let pocket = events(&d, "pocket");
    let (_, new) = pocket
        .iter()
        .find(|(k, _)| !k.contains('-'))
        .expect("a new snare note");
    assert_eq!(
        (new.channel.as_str(), new.tick, new.pitch),
        ("snare", 480, 60)
    );
    assert_eq!(pocket["hat-2"].tick, 480);
    undo(&mut d);
    let count = events(&d, "pocket").len();
    // A moment apart, so egui does not join the clicks.
    let apart = |d: &mut Desktop| (0..30).for_each(|_| d.frame(vec![]));
    apart(&mut d);
    right_click(&mut d, hat);
    pages::saved(&mut d);
    assert_eq!(events(&d, "pocket").len(), count);
    // A double right-click on it swaps to its channel, as FL Studio does.
    apart(&mut d);
    d.motion(hat);
    for pressed in [true, false, true, false] {
        press(
            &mut d,
            hat,
            PointerButton::Secondary,
            pressed,
            Modifiers::NONE,
        );
    }
    d.frame(vec![]);
    assert_eq!(d.app.fl.channel, "hat");
    assert_eq!(d.app.fl.insert, "3");
    assert!(texts(&mut d).iter().any(|t| t == "Piano roll - Hat"));
    assert!(d.app.pages.probes.contains_key("hit-hat-2"));
    assert_eq!(events(&d, "pocket").len(), count);
}

#[test]
fn the_channel_menu_ticks_channels_with_notes_and_switches_the_roll() {
    let mut d = glass();
    // Bass joins Glass.
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"notes","pattern":"glass","set":{"low":
        {"channel":"bass","tick":0,"duration":3840,"pitch":53,"velocity":100}}}));
    settle(&mut d, &t);
    assert!(d.app.pages.probes.contains_key("ghost-low"));
    // The channel's name in the title opens the channel menu, which ticks
    // the channels with notes in the pattern.
    click(&mut d, "roll-channel");
    d.frame(vec![]);
    d.app
        .pages
        .probes
        .retain(|k, _| !k.starts_with("roll-tick-"));
    d.frame(vec![]);
    let probes = &d.app.pages.probes;
    for c in &data(&d).view.rack {
        assert!(
            probes.contains_key(&format!("roll-channel-{}", c.id)),
            "{}",
            c.id
        );
    }
    let ticked: BTreeSet<&str> = probes
        .keys()
        .filter_map(|k| k.strip_prefix("roll-tick-"))
        .collect();
    assert_eq!(ticked, BTreeSet::from(["bass", "keys"]));
    // Choosing Bass shows its notes, with Keys' as ghosts, and selects its
    // insert, as FL Studio does.
    click(&mut d, "roll-channel-bass");
    assert_eq!(d.app.fl.channel, "bass");
    assert_eq!(d.app.fl.insert, "6");
    assert!(texts(&mut d).iter().any(|t| t == "Piano roll - Bass"));
    let probes = &d.app.pages.probes;
    assert!(probes.contains_key("hit-low") && probes.contains_key("ghost-key0"));
}

#[test]
fn notes_snap_to_the_finest_line_or_the_snap_menu_and_alt_frees_them() {
    let mut d = glass();
    let row = pitch_y(&d, 72);
    let draw = |d: &mut Desktop, steps: f32| {
        let at = pos2(at(d, "roll-bar-1").x + steps * cell(d), row);
        let t = token(d);
        d.click(at);
        settle(d, &t);
        let tick = added(d).tick;
        undo(d);
        tick
    };
    // At this zoom the finest line is a step, so a note lands on the
    // nearest step.
    assert_eq!(draw(&mut d, 2.3), 480);
    // Zoomed in with Ctrl+wheel, half steps show, and Line follows them.
    let corner = pos2(at(&d, "roll-bar-1").x + 1., row);
    d.frame(vec![Input::PointerMoved(corner), Input::Zoom(2.)]);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!((cell(&d) - 32.).abs() < 0.01, "{}", cell(&d));
    assert_eq!(draw(&mut d, 2.3), 600);
    d.frame(vec![Input::PointerMoved(corner), Input::Zoom(0.5)]);
    d.frame(vec![]);
    d.frame(vec![]);
    // Alt places freely.
    d.app.probes.modifiers = Modifiers::ALT;
    let free = draw(&mut d, 2.3);
    d.app.probes.modifiers = Modifiers::NONE;
    assert!(free % 60 != 0 && free.abs_diff(552) <= 2, "{free}");
    // The snap menu's Bar puts the note on the nearest bar line.
    click(&mut d, "roll-snap");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "roll-snap-bar");
    assert_eq!(draw(&mut d, 25.), 2 * 3840);
    click(&mut d, "roll-snap");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "roll-snap-line");
    assert_eq!(draw(&mut d, 2.3), 480);
}

#[test]
fn esc_cancels_every_drag_in_the_piano_roll() {
    let mut d = glass();
    let original = events(&d, "glass").clone();
    let start = token(&d);
    let step = cell(&d);
    let cancel = |d: &mut Desktop, from: Pos2, to: Pos2, button, modifiers| {
        d.motion(from);
        press(d, from, button, true, modifiers);
        d.motion(from + (to - from) / 2.);
        d.motion(to);
        d.key(Key::Escape, Modifiers::NONE);
        d.motion(to + vec2(3., 3.));
        press(d, to + vec2(3., 3.), button, false, modifiers);
        (0..5).for_each(|_| d.frame(vec![]));
        pages::saved(d);
    };
    let primary = PointerButton::Primary;
    let empty = pos2(at(&d, "roll-bar-1").x + step * 9.5, pitch_y(&d, 70));
    // Moving a note, either end of it, drawing a new one, a right-drag
    // across the chord and a selection box.
    for (from, to, button, modifiers) in [
        (
            at(&d, "hit-key4"),
            vec2(step * 2., -20.),
            primary,
            Modifiers::NONE,
        ),
        (
            at(&d, "end-key4"),
            vec2(step * 2., 0.),
            primary,
            Modifiers::NONE,
        ),
        (
            at(&d, "start-key4"),
            vec2(-step, 0.),
            primary,
            Modifiers::NONE,
        ),
        (
            at(&d, "hit-key4"),
            vec2(-step * 3., 20.),
            primary,
            Modifiers::SHIFT,
        ),
        (empty, vec2(step * 3., 0.), primary, Modifiers::NONE),
        (
            at(&d, "hit-key3") - vec2(0., 12.),
            vec2(0., 300.),
            PointerButton::Secondary,
            Modifiers::NONE,
        ),
    ] {
        cancel(&mut d, from, from + to, button, modifiers);
        assert_eq!(token(&d), start);
    }
    let picked = d.app.roll_picked();
    cancel(
        &mut d,
        empty,
        empty - vec2(step * 8., -60.),
        primary,
        Modifiers::COMMAND,
    );
    assert_eq!(d.app.roll_picked(), picked);
    // A line of painted notes, a sweep of the Delete tool, a stem of the
    // velocity lane.
    d.key(Key::B, Modifiers::NONE);
    cancel(
        &mut d,
        empty,
        empty + vec2(step * 4., 0.),
        primary,
        Modifiers::NONE,
    );
    d.key(Key::D, Modifiers::NONE);
    let top = at(&d, "hit-key3") - vec2(0., 12.);
    cancel(&mut d, top, top + vec2(0., 300.), primary, Modifiers::NONE);
    d.key(Key::P, Modifiers::NONE);
    let stem = at(&d, "stem-key4");
    cancel(&mut d, stem, stem + vec2(0., 30.), primary, Modifiers::NONE);
    assert_eq!(token(&d), start);
    assert_eq!(events(&d, "glass"), &original);
    // After Esc the next gesture works as ever.
    let t = token(&d);
    drag(&mut d, "hit-key4", vec2(step + 3., 0.));
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().tick, 3120);
}

#[test]
fn a_peer_edit_during_a_drag_ends_the_drag_and_keeps_the_peers_notes() {
    let mut d = glass();
    let path = d.workspace();
    let step = cell(&d);
    let mut peer = philoop::Desk::default();
    let old = peer
        .request(&json!({"op":"open","path":path}), false)
        .unwrap();
    // Hold the answer and drag it on.
    let from = at(&d, "hit-key4");
    d.motion(from);
    d.button(from, true);
    d.motion(from + vec2(step * 2., 0.));
    // A peer lowers the chord's root while the note is held.
    let now = peer
        .request(
            &json!({"op":"notes","token":old["token"],"pattern":"glass","set":{"key0":
            {"channel":"keys","tick":0,"duration":2160,"pitch":52,"velocity":75}}}),
            false,
        )
        .unwrap();
    d.wait(|a| a.song.as_ref().unwrap().token == now["token"] && !a.reloading);
    d.motion(from + vec2(step * 3., 0.));
    d.button(from + vec2(step * 3., 0.), false);
    (0..5).for_each(|_| d.frame(vec![]));
    pages::saved(&mut d);
    // The drag ended with the new revision, which keeps the peer's edit.
    assert_eq!(token(&d), now["token"].as_str().unwrap());
    assert_eq!(note(&d, "key4").unwrap().tick, 2880);
    assert_eq!(note(&d, "key0").unwrap().pitch, 52);
    // The next drag works on the peer's revision.
    let t = token(&d);
    drag(&mut d, "hit-key4", vec2(step + 3., 0.));
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().tick, 3120);
    assert_eq!(note(&d, "key0").unwrap().pitch, 52);
}

#[test]
fn a_drag_back_to_where_it_began_makes_no_edit() {
    let mut d = glass();
    let original = events(&d, "glass").clone();
    let start = token(&d);
    let step = cell(&d);
    // Out and back: a note, its end and a stem in the velocity lane.
    for (key, out) in [
        ("hit-key4", vec2(step * 3., -40.)),
        ("end-key4", vec2(step * 2., 0.)),
        ("stem-key4", vec2(0., -30.)),
    ] {
        let from = at(&d, key);
        d.motion(from);
        d.button(from, true);
        for to in [from + out / 2., from + out, from + out / 2., from] {
            d.motion(to);
        }
        d.button(from, false);
        (0..5).for_each(|_| d.frame(vec![]));
        pages::saved(&mut d);
        assert_eq!(token(&d), start, "{key}");
    }
    assert_eq!(events(&d, "glass"), &original);
}

/// Drives a snare hit of Pocket in the Piano roll, its note or its stem in
/// the velocity lane, and films each movement when PHILOOP_TRACE_DIR is
/// set. Shared, the edit reaches all eight clips of Pocket. Otherwise FL
/// Studio's Make unique first gives the last clip its own copy, and only
/// the last bar changes. Undo and Redo after reopening the song give back
/// each score and its sound.
fn scope(control: &str, shared: bool) {
    let mut film = pages::motion::Film(
        if shared {
            "shared"
        } else if control == "velocity" {
            "velocity"
        } else {
            "move"
        },
        0,
    );
    let mut d = pages::open();
    if !shared {
        let t = token(&d);
        d.app
            .fl_edit(json!({"op":"make_unique","placement":"pocket.8","id":"pocket-8"}));
        settle(&mut d, &t);
    }
    let pattern = if shared { "pocket" } else { "pocket-8" };
    d.app.select_pattern(pattern);
    d.app.select_channel("snare");
    d.app.fl.windows.maximize(&Win::PianoRoll);
    d.frame(vec![]);
    d.frame(vec![]);
    let path = d.dir.path().join("test.phlp");
    let ws = d.workspace();
    let original = d.reference();
    let before = philoop::snapshot(&ws, None).unwrap();
    let step = (at(&d, "end-snare-4").x - at(&d, "start-snare-4").x + 5.) / 1.;
    let (a, delta) = if control == "velocity" {
        (at(&d, "stem-snare-4"), vec2(0., 40.))
    } else {
        (at(&d, "hit-snare-4"), vec2(step + 1., 0.))
    };
    d.motion(a);
    d.button(a, true);
    film.snap(
        &mut d,
        if shared {
            "Pocket, shared by all eight clips"
        } else {
            "Pocket #2, unique to the last clip"
        },
    );
    for n in 1..=5 {
        let to = a + delta * (n as f32 / 5.);
        d.motion(to);
        eprintln!("{control} pointer {n} at {to:?}");
        film.snap(&mut d, &format!("{control} movement {n} of 5"));
    }
    d.button(a + delta, false);
    settle(&mut d, before["token"].as_str().unwrap());
    let now = d.reference();
    let after = philoop::snapshot(&ws, None).unwrap();
    let counts: Vec<_> = original
        .chunks(96000)
        .zip(now.chunks(96000))
        .map(|(x, y)| x.iter().zip(y).filter(|(a, b)| a != b).count())
        .collect();
    eprintln!("Shared {shared} {control} changed stereo frames {counts:?}");
    film.snap(&mut d, &format!("Changed stereo frames by bar {counts:?}"));
    assert_eq!(counts.len(), 8);
    let list = &data(&d).playlist;
    for (i, n) in counts.iter().enumerate() {
        let id = &list.placements[&format!("pocket.{}", i + 1)].pattern;
        assert_eq!(id == "pocket", shared || i < 7);
        assert_eq!(*n > 0, shared || i == 7, "bar {}", i + 1);
        let hit = &list.patterns[id].events["snare-4"];
        assert_eq!(
            hit.velocity != 105,
            control == "velocity" && (shared || i == 7)
        );
        assert_eq!(hit.tick != 960, control != "velocity" && (shared || i == 7));
    }
    // One gesture is one edit, which Undo and Redo reverse after saving and reopening.
    d.save_song();
    for (key, view, expected) in [(Key::Z, &before, &original), (Key::Y, &after, &now)] {
        let t = token(&d);
        d.app.send(json!({"op":"open","path":path}));
        d.wait(|a| !a.opening() && !a.reloading && !a.bridge.unsettled());
        d.frame(vec![]);
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &t);
        d.save_song();
        assert_eq!(
            philoop::snapshot(&path, None).unwrap()["score"],
            view["score"]
        );
        compare(&d.reference(), expected);
    }
}
#[test]
fn scope_drag() {
    scope("hit", false)
}
#[test]
fn scope_velocity() {
    scope("velocity", false)
}
#[test]
fn scope_shared() {
    scope("hit", true)
}

#[test]
fn film_the_piano_roll() {
    // The fixture song's Glass on Keys with a Bass line as ghost notes and
    // the answer selected, in the default workspace and filling it, with
    // PHILOOP_TRACE_DIR set.
    let mut d = pages::open();
    let t = token(&d);
    d.app.fl_edit(json!({"op":"notes","pattern":"glass","set":{
        "low-1":{"channel":"bass","tick":0,"duration":1440,"pitch":53,"velocity":100},
        "low-2":{"channel":"bass","tick":1440,"duration":480,"pitch":48,"velocity":90},
        "low-3":{"channel":"bass","tick":1920,"duration":1920,"pitch":50,"velocity":100}}}));
    settle(&mut d, &t);
    d.app.select_pattern("glass");
    d.app.select_channel("keys");
    d.frame(vec![]);
    click(&mut d, "hit-key4");
    d.frame(vec![Input::PointerGone]);
    for key in ["ghost-low-1", "ghost-low-2", "ghost-low-3", "hit-key4"] {
        assert!(d.app.pages.probes.contains_key(key), "{key}");
    }
    pages::motion::Film("fl-roll", 0).snap(&mut d, "");
    d.app.fl.windows.maximize(&Win::PianoRoll);
    d.frame(vec![]);
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-roll", 1).snap(&mut d, "");
}

#[test]
fn mute_slice_paint_drums_zoom_playback_tools_and_alt_wheel_velocity() {
    let mut d = glass();
    let step = cell(&d);
    let bar1 = at(&d, "roll-bar-1");

    // T picks the Mute tool: click toggles a note's mute state, swipe mutes a chord.
    d.key(Key::T, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(d.app.roll_tool_name(), "Mute");
    let t = token(&d);
    click(&mut d, "hit-key4");
    settle(&mut d, &t);
    assert!(note(&d, "key4").unwrap().mute);
    let t = token(&d);
    click(&mut d, "hit-key4");
    settle(&mut d, &t);
    assert!(!note(&d, "key4").unwrap().mute);
    let (top, bottom) = (at(&d, "hit-key3"), at(&d, "hit-key0"));
    let t = token(&d);
    gesture(
        &mut d,
        top - vec2(0., 12.),
        pos2(top.x, bottom.y + 12.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    for k in ["key0", "key1", "key2", "key3"] {
        assert!(note(&d, k).unwrap().mute, "{k}");
    }
    undo(&mut d);
    for k in ["key0", "key1", "key2", "key3"] {
        assert!(!note(&d, k).unwrap().mute, "{k}");
    }

    // C picks the Slice tool: left-drag splits a crossed note into two;
    // right-drag slices and deletes the shorter piece.
    d.key(Key::C, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(d.app.roll_tool_name(), "Slice");
    let k4 = at(&d, "hit-key4");
    let t = token(&d);
    gesture(
        &mut d,
        pos2(k4.x, k4.y - 10.),
        pos2(k4.x, k4.y + 10.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 6);
    assert_eq!(note(&d, "key4").unwrap().duration, 240);
    let piece = added(&d);
    assert_eq!((piece.tick, piece.duration, piece.pitch), (3120, 240, 67));
    undo(&mut d);
    assert_eq!(events(&d, "glass").len(), 5);
    assert_eq!(note(&d, "key4").unwrap().duration, 480);

    // Right-drag slice across key0 (0..2160) at step 2 (tick 480) drops the shorter left piece.
    let cut_x = bar1.x + step * 2.;
    let k0_y = at(&d, "hit-key0").y;
    let t = token(&d);
    gesture(
        &mut d,
        pos2(cut_x, k0_y - 10.),
        pos2(cut_x, k0_y + 10.),
        PointerButton::Secondary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 5);
    let trimmed = note(&d, "key0").unwrap();
    assert_eq!((trimmed.tick, trimmed.duration), (480, 1680));
    undo(&mut d);
    assert_eq!(note(&d, "key0").unwrap().tick, 0);

    // N picks Paint drums: spaces notes by the snap grid on a single pitch row,
    // even after touching a 2-step note.
    d.key(Key::P, Modifiers::NONE);
    d.frame(vec![]);
    click(&mut d, "hit-key4");
    d.key(Key::N, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(d.app.roll_tool_name(), "Paint drums");
    let from = pos2(bar1.x + step * 0.25, pitch_y(&d, 72));
    let t = token(&d);
    gesture(
        &mut d,
        from,
        from + vec2(step * 3.5, 4.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let mut drums: Vec<(u64, u64)> = events(&d, "glass")
        .values()
        .filter(|n| n.pitch == 72)
        .map(|n| (n.tick, n.duration))
        .collect();
    drums.sort();
    assert_eq!(drums, [(0, 240), (240, 240), (480, 240), (720, 240)]);
    undo(&mut d);
    assert_eq!(events(&d, "glass").len(), 5);

    // Z picks the Zoom tool: dragging a box zooms in, right-click fits view.
    d.key(Key::Z, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(d.app.roll_tool_name(), "Zoom");
    let (z0, _) = d.app.roll_zoom();
    let (y68, y60) = (pitch_y(&d, 68), pitch_y(&d, 60));
    gesture(
        &mut d,
        pos2(bar1.x + step, y68),
        pos2(bar1.x + step * 5., y60),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    d.frame(vec![]);
    d.frame(vec![]);
    let (z1, _) = d.app.roll_zoom();
    assert!(z1 > z0, "{z1} <= {z0}");
    let inside = at(&d, "roll");
    right_click(&mut d, inside);
    d.frame(vec![]);
    d.frame(vec![]);
    assert_ne!(d.app.roll_zoom().0, z1);

    // Y picks the Playback tool: scrub auditions notes crossed; Alt+right-click auditions in any tool.
    d.key(Key::Y, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(d.app.roll_tool_name(), "Playback");
    let k4 = at(&d, "hit-key4");
    d.motion(k4);
    d.button(k4, true);
    assert_eq!(d.app.roll_held(), Some(67));
    assert!(d.pull(2400).iter().any(|x| x[0].abs() > 0.005));
    d.button(k4, false);
    d.frame(vec![]);
    assert_eq!(d.app.roll_held(), None);

    d.key(Key::P, Modifiers::NONE);
    d.frame(vec![]);
    press(&mut d, k4, PointerButton::Secondary, true, Modifiers::ALT);
    assert_eq!(d.app.roll_held(), Some(67));
    press(&mut d, k4, PointerButton::Secondary, false, Modifiers::ALT);
    d.frame(vec![]);
    assert_eq!(d.app.roll_held(), None);
    assert_eq!(events(&d, "glass").len(), 5);

    // Alt+wheel over a note adjusts velocity by ±4 per notch as one edit.
    let t = token(&d);
    d.frame(vec![
        Input::PointerMoved(k4),
        Input::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0., 1.),
            modifiers: Modifiers::ALT,
        },
    ]);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().velocity, 79);
    let t = token(&d);
    d.frame(vec![
        Input::PointerMoved(k4),
        Input::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0., -1.),
            modifiers: Modifiers::ALT,
        },
    ]);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().velocity, 75);
}

#[test]
fn note_properties_dialog_and_field_preservation_across_gestures() {
    let mut d = glass();
    let step = cell(&d);

    // Double-click a note to open Note properties, edit fine pitch, release,
    // pan, color group and mute, and accept as one edit.
    pages::double_click(&mut d, "hit-key4");
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.roll_has_note_prop());
    d.app.roll_set_note_prop(88, -40, 35, 96, 3, false);
    d.frame(vec![]);
    click(&mut d, "note-prop-color-6");
    click(&mut d, "note-prop-mute");
    let t = token(&d);
    click(&mut d, "note-prop-accept");
    settle(&mut d, &t);
    assert!(!d.app.roll_has_note_prop());

    let check_fields = |n: &Note| {
        assert_eq!(
            (n.velocity, n.pan, n.fine_pitch, n.release, n.color, n.mute),
            (88, -40, 35, 96, 5, true)
        );
    };
    check_fields(&note(&d, "key4").unwrap());

    // Move, resize and Shift+drag clone must preserve every extended note field.
    let t = token(&d);
    drag(&mut d, "hit-key4", vec2(step + 2., 0.));
    settle(&mut d, &t);
    let moved = note(&d, "key4").unwrap();
    assert_eq!(moved.tick, 3120);
    check_fields(&moved);

    let t = token(&d);
    drag(&mut d, "end-key4", vec2(step, 0.));
    settle(&mut d, &t);
    let resized = note(&d, "key4").unwrap();
    assert_eq!(resized.duration, 720);
    check_fields(&resized);

    let from = at(&d, "hit-key4");
    let t = token(&d);
    gesture(
        &mut d,
        from,
        from + vec2(-step * 2., 0.),
        PointerButton::Primary,
        Modifiers::SHIFT,
    );
    settle(&mut d, &t);
    let cloned = added(&d);
    assert_eq!(cloned.tick, 2640);
    check_fields(&cloned);
    undo(&mut d);

    // Esc cancels Note properties without saving.
    pages::double_click(&mut d, "hit-key4");
    d.frame(vec![]);
    assert!(d.app.roll_has_note_prop());
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    assert!(!d.app.roll_has_note_prop());

    // Ctrl+Alt+Home disables left-edge resizing so dragging start moves the note instead.
    d.key(Key::Home, Modifiers::COMMAND | Modifiers::ALT);
    d.frame(vec![]);
    assert!(!d.app.fl.allow_left_resize);
    let t = token(&d);
    drag(&mut d, "start-key4", vec2(step, 0.));
    settle(&mut d, &t);
    let moved_from_start = note(&d, "key4").unwrap();
    assert_eq!(
        (moved_from_start.tick, moved_from_start.duration),
        (3360, 720)
    );
    d.key(Key::Home, Modifiers::COMMAND | Modifiers::ALT);
    d.frame(vec![]);
    assert!(d.app.fl.allow_left_resize);
}

#[test]
fn control_lane_target_switching_and_divider_resize() {
    let mut d = glass();
    let initial_h = d.app.roll_lane_height();
    assert!(initial_h >= 140., "{initial_h}");

    // Drag the divider upward to make the Control lane taller, and Shift+Enter toggles compact.
    let div = at(&d, "roll-lane-divider");
    gesture(
        &mut d,
        div,
        div - vec2(0., 48.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    let taller = d.app.roll_lane_height();
    assert!(taller > initial_h + 15., "{taller} <= {initial_h}");
    d.key(Key::Enter, Modifiers::SHIFT);
    d.frame(vec![]);
    assert!(d.app.roll_lane_height() <= 70.);
    d.key(Key::Enter, Modifiers::SHIFT);
    d.frame(vec![]);
    assert!((d.app.roll_lane_height() - taller).abs() < 1.);

    let switch_target = |d: &mut Desktop, probe: &str| {
        click(d, "roll-control");
        d.frame(vec![]);
        d.frame(vec![]);
        click(d, probe);
        d.frame(vec![]);
    };

    // Switch to Pan: drag sets pan right, Alt+click resets to 0.
    switch_target(&mut d, "roll-control-pan");
    assert_eq!(d.app.roll_lane_target(), "pan");
    let stem = at(&d, "stem-key4");
    let lane = at(&d, "lane");
    let t = token(&d);
    gesture(
        &mut d,
        stem,
        pos2(stem.x + 1., lane.y - 40.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert!(note(&d, "key4").unwrap().pan > 20);
    let stem = at(&d, "stem-key4");
    let t = token(&d);
    press(&mut d, stem, PointerButton::Primary, true, Modifiers::ALT);
    press(&mut d, stem, PointerButton::Primary, false, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().pan, 0);

    // Switch to Fine pitch: drag raises cents, Alt+click resets to 0.
    switch_target(&mut d, "roll-control-fine-pitch");
    assert_eq!(d.app.roll_lane_target(), "fine-pitch");
    let stem = at(&d, "stem-key4");
    let lane = at(&d, "lane");
    let t = token(&d);
    gesture(
        &mut d,
        stem,
        pos2(stem.x + 1., lane.y - 40.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert!(note(&d, "key4").unwrap().fine_pitch > 200);
    let stem = at(&d, "stem-key4");
    let t = token(&d);
    press(&mut d, stem, PointerButton::Primary, true, Modifiers::ALT);
    press(&mut d, stem, PointerButton::Primary, false, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().fine_pitch, 0);

    // Switch to Release: drag raises release, Alt+click resets to 64.
    switch_target(&mut d, "roll-control-release");
    assert_eq!(d.app.roll_lane_target(), "release");
    let stem = at(&d, "stem-key4");
    let lane = at(&d, "lane");
    let t = token(&d);
    gesture(
        &mut d,
        stem,
        pos2(stem.x + 1., lane.y - 45.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    assert!(note(&d, "key4").unwrap().release > 85);
    let stem = at(&d, "stem-key4");
    let t = token(&d);
    press(&mut d, stem, PointerButton::Primary, true, Modifiers::ALT);
    press(&mut d, stem, PointerButton::Primary, false, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().release, 64);

    switch_target(&mut d, "roll-control-velocity");
    assert_eq!(d.app.roll_lane_target(), "velocity");
}

#[test]
fn clipboard_duplicate_and_quick_keyboard_operations() {
    let mut d = glass();

    // Shift+I inverts selection.
    click(&mut d, "hit-key4");
    assert_eq!(d.app.roll_picked(), ["key4"]);
    d.key(Key::I, Modifiers::SHIFT);
    d.frame(vec![]);
    assert_eq!(d.app.roll_picked(), ["key0", "key1", "key2", "key3"]);

    // Ctrl+C / Ctrl+X / Ctrl+V use the shared note clipboard.
    // Pause past egui's double-click window so clicking hit-key4 again selects
    // it instead of opening Note properties.
    for _ in 0..24 {
        d.frame(vec![]);
    }
    click(&mut d, "hit-key4");
    d.key(Key::C, Modifiers::COMMAND);
    d.frame(vec![]);
    assert_eq!(d.app.fl.clipboard.notes.len(), 1);
    let t = token(&d);
    d.key(Key::X, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(note(&d, "key4").is_none());
    let t = token(&d);
    d.key(Key::V, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 5);
    let pasted = added(&d);
    assert_eq!(
        (pasted.tick, pasted.duration, pasted.pitch),
        (2880, 480, 67)
    );
    undo(&mut d);
    undo(&mut d);
    assert!(note(&d, "key4").is_some());

    // Ctrl+B duplicates selected notes right after their end.
    for _ in 0..24 {
        d.frame(vec![]);
    }
    click(&mut d, "hit-key4");
    let t = token(&d);
    d.key(Key::B, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 6);
    let dup = added(&d);
    assert_eq!((dup.tick, dup.duration, dup.pitch), (3360, 480, 67));
    undo(&mut d);

    // Ctrl+Q / Shift+Q quantize off-grid strummed notes to the grid.
    d.key(Key::D, Modifiers::COMMAND);
    d.frame(vec![]);
    let t = token(&d);
    d.key(Key::Q, Modifiers::SHIFT);
    settle(&mut d, &t);
    for k in ["key0", "key1", "key2", "key3"] {
        assert_eq!(note(&d, k).unwrap().tick, 0, "{k}");
        assert_eq!(note(&d, k).unwrap().duration, 2160, "{k}");
    }
    undo(&mut d);
    let t = token(&d);
    d.key(Key::Q, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key2").unwrap().tick, 0);
    undo(&mut d);

    // Shift+D discards note lengths to the snap step.
    for _ in 0..24 {
        d.frame(vec![]);
    }
    click(&mut d, "hit-key4");
    let t = token(&d);
    d.key(Key::D, Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().duration, 240);
    undo(&mut d);

    // Ctrl+L quick legato extends key0 to meet key4's start.
    click(&mut d, "hit-key0");
    let k4 = at(&d, "hit-key4");
    press(&mut d, k4, PointerButton::Primary, true, Modifiers::SHIFT);
    press(&mut d, k4, PointerButton::Primary, false, Modifiers::SHIFT);
    d.frame(vec![]);
    assert_eq!(d.app.roll_picked(), ["key0", "key4"]);
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key0").unwrap().duration, 2880);
    undo(&mut d);

    // Ctrl+U quick chop slices key4 at every snap grid line, then Ctrl+G glues them back.
    for _ in 0..24 {
        d.frame(vec![]);
    }
    click(&mut d, "hit-key4");
    let t = token(&d);
    d.key(Key::U, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 6);
    assert_eq!(note(&d, "key4").unwrap().duration, 240);
    d.key(Key::D, Modifiers::COMMAND);
    d.frame(vec![]);
    let t = token(&d);
    d.key(Key::G, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(events(&d, "glass").len(), 5);
    assert_eq!(note(&d, "key4").unwrap().duration, 480);

    // Alt+M / Shift+Alt+M mute and unmute selected notes.
    for _ in 0..24 {
        d.frame(vec![]);
    }
    click(&mut d, "hit-key4");
    let t = token(&d);
    d.key(Key::M, Modifiers::ALT);
    settle(&mut d, &t);
    assert!(note(&d, "key4").unwrap().mute);
    let t = token(&d);
    d.key(Key::M, Modifiers::SHIFT | Modifiers::ALT);
    settle(&mut d, &t);
    assert!(!note(&d, "key4").unwrap().mute);

    // Note color swatch, Alt+C recolor, Shift+C select by color, Ctrl+Enter range, Alt+T marker, PgUp/PgDn zoom.
    click(&mut d, "roll-color");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "roll-color-3");
    assert_eq!(d.app.roll_active_color(), 2);
    let t = token(&d);
    d.key(Key::C, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(note(&d, "key4").unwrap().color, 2);
    d.key(Key::D, Modifiers::COMMAND);
    d.frame(vec![]);
    d.key(Key::C, Modifiers::SHIFT);
    d.frame(vec![]);
    assert_eq!(d.app.roll_picked(), ["key4"]);

    d.key(Key::Enter, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(d.app.range.is_some());

    let t = token(&d);
    d.key(Key::T, Modifiers::ALT);
    settle(&mut d, &t);
    assert!(data(&d).playlist.markers.contains_key("Marker 1"));

    let z_before = d.app.roll_zoom().0;
    d.key(Key::PageUp, Modifiers::NONE);
    d.frame(vec![]);
    assert!(d.app.roll_zoom().0 > z_before);
    d.key(Key::PageDown, Modifiers::NONE);
    d.frame(vec![]);
    assert!((d.app.roll_zoom().0 - z_before).abs() < 0.01);
}

#[test]
fn ghost_channels_editable_ghosts_and_scale_highlighting() {
    let mut d = roll("pocket", "snare");
    let step = (at(&d, "end-snare-4").x - at(&d, "start-snare-4").x + 5.) / 1.;
    assert!(d.app.roll_show_ghosts());
    assert!(!d.app.roll_editable_ghosts());
    assert!(!d.app.roll_scale_highlight());
    assert!(d.app.pages.probes.contains_key("ghost-hat-2"));

    // Alt+V toggles ghost channels off and back on.
    d.key(Key::V, Modifiers::ALT);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(!d.app.roll_show_ghosts());
    assert!(!d.app.pages.probes.contains_key("ghost-hat-2"));
    d.key(Key::V, Modifiers::ALT);
    d.frame(vec![]);
    assert!(d.app.roll_show_ghosts());
    assert!(d.app.pages.probes.contains_key("ghost-hat-2"));

    // Ctrl+Alt+V enables editable ghost notes: dragging a ghost edits it in its own channel.
    d.key(Key::V, Modifiers::COMMAND | Modifiers::ALT);
    d.frame(vec![]);
    assert!(d.app.roll_editable_ghosts());
    let hat = at(&d, "ghost-hat-2");
    let t = token(&d);
    gesture(
        &mut d,
        hat,
        hat + vec2(step + 2., 0.),
        PointerButton::Primary,
        Modifiers::NONE,
    );
    settle(&mut d, &t);
    let moved_hat = &events(&d, "pocket")["hat-2"];
    assert_eq!((moved_hat.channel.as_str(), moved_hat.tick), ("hat", 720));
    assert_eq!(d.app.fl.channel, "snare");
    undo(&mut d);
    assert_eq!(events(&d, "pocket")["hat-2"].tick, 480);

    // Double right-click on a ghost still swaps to its channel.
    (0..30).for_each(|_| d.frame(vec![]));
    let hat = at(&d, "ghost-hat-2");
    d.motion(hat);
    for pressed in [true, false, true, false] {
        press(
            &mut d,
            hat,
            PointerButton::Secondary,
            pressed,
            Modifiers::NONE,
        );
    }
    d.frame(vec![]);
    assert_eq!(d.app.fl.channel, "hat");

    // Alt+B toggles scale highlighting.
    d.key(Key::B, Modifiers::ALT);
    d.frame(vec![]);
    assert!(d.app.roll_scale_highlight());
    d.key(Key::B, Modifiers::ALT);
    d.frame(vec![]);
    assert!(!d.app.roll_scale_highlight());

    // Mouse wheel over the title / channel selector cycles channels in the rack.
    let title = at(&d, "roll-channel");
    let before_ch = d.app.fl.channel.clone();
    d.motion(title);
    d.frame(vec![
        Input::PointerMoved(title),
        Input::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0., -1.),
            modifiers: Modifiers::NONE,
        },
    ]);
    d.frame(vec![]);
    assert_ne!(d.app.fl.channel, before_ch);
}

#[test]
fn score_tool_dialogs_flip_strum_arpeggiate_quantize_and_scale_levels() {
    let mut d = glass();

    // Flip (Alt+Y): flip vertically mirrors pitches around selection midpoint as one edit.
    d.key(Key::Y, Modifiers::ALT);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.roll_has_score_tool());
    click(&mut d, "score-tool-flip-h");
    click(&mut d, "score-tool-flip-v");
    let t = token(&d);
    click(&mut d, "score-tool-accept");
    settle(&mut d, &t);
    assert!(!d.app.roll_has_score_tool());
    assert_eq!(
        (
            note(&d, "key0").unwrap().pitch,
            note(&d, "key3").unwrap().pitch,
            note(&d, "key4").unwrap().pitch
        ),
        (69, 53, 55)
    );
    undo(&mut d);
    assert_eq!(note(&d, "key0").unwrap().pitch, 53);

    // Quantize (Alt+Q): snaps strummed chord starts to 1/16 grid.
    d.key(Key::Q, Modifiers::ALT);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.roll_has_score_tool());
    let t = token(&d);
    click(&mut d, "score-tool-accept");
    settle(&mut d, &t);
    for k in ["key0", "key1", "key2", "key3"] {
        assert_eq!(note(&d, k).unwrap().tick, 0, "{k}");
    }
    undo(&mut d);
    assert_eq!(note(&d, "key3").unwrap().tick, 42);

    // Strum (Alt+S): offsets chord voices by 40 ticks ascending.
    d.key(Key::S, Modifiers::ALT);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.roll_has_score_tool());
    let t = token(&d);
    click(&mut d, "score-tool-accept");
    settle(&mut d, &t);
    assert_eq!(
        ["key0", "key1", "key2", "key3"].map(|k| note(&d, k).unwrap().tick),
        [0, 40, 80, 120]
    );
    undo(&mut d);

    // Arpeggiate (Alt+A): converts the chord into stepped arpeggio notes in one edit.
    d.key(Key::A, Modifiers::ALT);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.roll_has_score_tool());
    let t = token(&d);
    click(&mut d, "score-tool-accept");
    settle(&mut d, &t);
    assert!(events(&d, "glass").len() >= 10);
    undo(&mut d);
    assert_eq!(events(&d, "glass").len(), 5);

    // Scale levels (Alt+X): shifts velocity of every note by +20 in one edit.
    d.key(Key::X, Modifiers::ALT);
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(d.app.roll_has_score_tool());
    d.app.roll_set_scale_levels(1.0, 20);
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "score-tool-accept");
    settle(&mut d, &t);
    assert!(events(&d, "glass").values().all(|n| n.velocity == 95));
    undo(&mut d);
    assert!(events(&d, "glass").values().all(|n| n.velocity == 75));

    // Tools wrench menu opens dialogs too, and Esc cancels without editing.
    click(&mut d, "roll-tools");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "roll-tool-flam");
    d.frame(vec![]);
    assert!(d.app.roll_has_score_tool());
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    assert!(!d.app.roll_has_score_tool());
    assert_eq!(events(&d, "glass").len(), 5);
}
