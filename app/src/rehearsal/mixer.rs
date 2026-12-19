//! The Mixer's rehearsals through the real Studio frame: FL Studio's
//! strips and track inspector, live rides that save one edit on release,
//! effect slots and their bypass, each heard sample for sample against
//! fresh renders.
use super::pages::{self, at, click, menu, motion::Film, saved, settle, token};
use super::*;
use crate::windows::Win;

/// After Hours with the Mixer in front, as F9 brings it. By default it
/// sits behind the Playlist and the Agent.
fn open() -> Desktop {
    let mut d = pages::open();
    front(&mut d);
    d
}

fn front(d: &mut Desktop) {
    d.app.open_window(Win::Mixer);
    d.frame(vec![]);
    d.frame(vec![]);
}

fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

/// The score as the desktop shows it, saved or not.
fn score(d: &Desktop) -> &Value {
    &data(d).score
}

fn effects(d: &Desktop, insert: &str) -> Value {
    score(d)["tracks"][insert]["effects"].clone()
}

/// Every text the next frame paints.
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

fn shows(d: &mut Desktop, text: &str) -> bool {
    texts(d).iter().any(|t| t == text)
}

/// Holds SQLite's writer lock, so saves wait.
fn lock_writer(d: &Desktop) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(d.dir.path().join("test.sqlite")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db
}

/// Drags a knob or fader by `delta` and lets go.
fn drag(d: &mut Desktop, key: &str, delta: Vec2) {
    let a = at(d, key);
    d.motion(a);
    d.button(a, true);
    d.motion(a + delta);
    d.button(a + delta, false);
    d.frame(vec![]);
    d.check();
}

/// Frames enough that the next click is not a double click.
fn pause(d: &mut Desktop) {
    for _ in 0..24 {
        d.frame(vec![]);
    }
}

fn right_click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = at(d, key);
    d.motion(at);
    for pressed in [true, false] {
        d.frame(vec![Input::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
    d.frame(vec![]);
    d.check();
}

fn mod_click(d: &mut Desktop, key: &str, modifiers: Modifiers) {
    d.frame(vec![]);
    let pos = at(d, key);
    d.app.probes.modifiers = modifiers;
    d.motion(pos);
    for pressed in [true, false] {
        d.frame(vec![
            Input::PointerMoved(pos),
            Input::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            },
        ]);
    }
    d.app.probes.modifiers = Modifiers::NONE;
    d.frame(vec![]);
    d.check();
}

fn ctrl_click(d: &mut Desktop, key: &str) {
    mod_click(d, key, Modifiers::CTRL);
}

fn shift_click(d: &mut Desktop, key: &str) {
    mod_click(d, key, Modifiers::SHIFT);
}

fn shift_wheel(d: &mut Desktop, key: &str, lines: f32) {
    d.frame(vec![]);
    let pos = at(d, key);
    d.app.probes.modifiers = Modifiers::SHIFT;
    d.motion(pos);
    d.frame(vec![
        Input::PointerMoved(pos),
        Input::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0., lines),
            modifiers: Modifiers::SHIFT,
        },
    ]);
    d.app.probes.modifiers = Modifiers::NONE;
    d.frame(vec![]);
    d.check();
}

/// Opens a slot's ▸ menu and picks an item: an effect, `delete`, `up` or
/// `down`.
fn slot_menu(d: &mut Desktop, slot: usize, item: &str) {
    pause(d);
    click(d, &format!("mixer-slot-menu-{slot}"));
    // Egui places a new menu in the frame after it opens.
    d.frame(vec![]);
    d.frame(vec![]);
    click(d, &format!("mixer-item-{item}"));
}

/// A click that saves one edit.
fn clicks(d: &mut Desktop, key: &str) {
    let t = token(d);
    click(d, key);
    settle(d, &t);
}

fn undo(d: &mut Desktop) {
    let t = token(d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(d, &t);
}

fn redo(d: &mut Desktop) {
    let t = token(d);
    d.key(Key::Y, Modifiers::COMMAND);
    settle(d, &t);
}

/// Plays enough passes of a loop that the echoes of earlier passes settle.
fn settle_loop(d: &mut Desktop, len: usize) {
    d.pull(len * 40);
}

#[test]
fn an_insert_in_the_mixer_is_selected_and_names_the_window() {
    let mut d = open();
    click(&mut d, "mixer-4");
    assert_eq!(d.app.fl.insert, "4");
    assert!(shows(&mut d, "Mixer - Glass Keys (4)"));
    // Sound source and controls shows the selected insert's sound.
    let s = d.app.song.as_ref().unwrap();
    assert_eq!(s.tracks[d.app.track(s)].instrument.as_deref(), Some("keys"));
}

#[test]
fn the_mixer_shows_master_sixteen_inserts_and_the_selected_inspector() {
    let mut d = open();
    let t = token(&d);
    let shown = texts(&mut d);
    // Master, then Insert 1 to 16: the song's names, else FL Studio's.
    let mut want = vec!["Mixer - Master", "M", "Master", "Kick", "Ripple Arp"];
    let numbers: Vec<String> = (1..=16).map(|n| n.to_string()).collect();
    let unused: Vec<String> = (8..=16).map(|n| format!("Insert {n}")).collect();
    want.extend(numbers.iter().map(String::as_str));
    want.extend(unused.iter().map(String::as_str));
    // Master's inspector: nothing plays straight into it, ten empty
    // slots, and it plays out.
    let slots: Vec<String> = (1..=10).map(|n| format!("Slot {n}")).collect();
    want.extend(slots.iter().map(String::as_str));
    want.extend(["(none)", "Out 1 - Out 2"]);
    for text in want {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    assert!(!shown.iter().any(|t| t == "17" || t == "Insert 17"));
    // A click selects Glass Keys' insert, and the inspector shows its
    // channel, its Colour filter in slot 1 and its route to Master.
    click(&mut d, "mixer-4");
    let shown = texts(&mut d);
    for text in [
        "Mixer - Glass Keys (4)",
        "Glass Keys",
        "colour",
        "Slot 2",
        "→ Master",
    ] {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    assert!(!shown.iter().any(|t| t == "Slot 1"));
    // The hint bar names what the pointer is on.
    d.motion(at(&d, "mixer-fader-4"));
    assert!(shows(&mut d, "Glass Keys (4) - Volume -0.9 dB"));
    d.motion(at(&d, "mixer-route-4"));
    assert!(shows(&mut d, "Glass Keys (4) → Master"));
    // Like FL Studio's Auto select linked modules, selecting a channel
    // selects its insert.
    d.app.select_channel("kick");
    assert!(shows(&mut d, "Mixer - Kick (1)"));
    // An insert the song has not made yet stays selected, and shows FL
    // Studio's defaults.
    click(&mut d, "mixer-9");
    pause(&mut d);
    assert_eq!(d.app.fl.insert, "9");
    assert!(shows(&mut d, "Mixer - Insert 9"));
    // + persists Insert 17 via set_inserts and selects it, without making a
    // track row until edited.
    let before_add = token(&d);
    click(&mut d, "mixer-add");
    settle(&mut d, &before_add);
    pause(&mut d);
    assert_eq!(d.app.fl.insert, "17");
    assert_eq!(score(&d)["playlist"]["inserts"], 17);
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Insert 17"));
    assert!(shown.iter().any(|t| t == "Mixer - Insert 17"));
    assert!(score(&d)["tracks"].get("17").is_none());
    undo(&mut d);
    assert!(score(&d)["playlist"].get("inserts").is_none());
    let settled_t = token(&d);
    // Selecting a channel selects its insert again.
    d.app.select_channel("keys");
    pause(&mut d);
    assert_eq!(d.app.fl.insert, "4");
    // FL Studio opens an effect from its name in the slot. Philoop opens
    // the insert's Sound source and controls, and Esc closes it.
    click(&mut d, "mixer-slot-1");
    d.wait(|a| a.dialog == Dialog::Sources && !a.bench.busy);
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(token(&d), settled_t);
    assert_ne!(t, settled_t);
}

#[test]
fn a_new_songs_sampler_plays_straight_into_master() {
    // FL Studio's empty project: the Sampler on Master, sixteen unused
    // inserts.
    let mut d = super::untitled::launch();
    front(&mut d);
    assert!(shows(&mut d, "Mixer - Master"));
    assert!(shows(&mut d, "Insert 16"));
    d.motion(at(&d, "mixer-input"));
    assert!(shows(&mut d, "Input: Sampler"));
    d.motion(at(&d, "mixer-output"));
    assert!(shows(&mut d, "Output: Out 1 - Out 2"));
    click(&mut d, "mixer-3");
    d.motion(at(&d, "mixer-input"));
    assert!(shows(&mut d, "Input: (none)"));
    d.motion(at(&d, "mixer-output"));
    assert!(shows(&mut d, "Output: → Master"));
}

#[test]
fn a_strip_mutes_solos_pans_and_renames_with_one_edit_each() {
    let mut d = open();
    let before = score(&d)["tracks"].clone();
    let original = d.reference();
    // A click mutes the Snare's insert.
    clicks(&mut d, "mixer-mute-2");
    assert_eq!(score(&d)["tracks"]["2"]["mute"], true);
    pause(&mut d);
    // A right click solos the Hat's insert via FL 2026 solo-by-muting:
    // the other inserts mute while Hat and Master play on.
    let t = token(&d);
    right_click(&mut d, "mixer-mute-3");
    settle(&mut d, &t);
    assert_ne!(score(&d)["tracks"]["3"]["mute"], true);
    assert_eq!(score(&d)["tracks"]["1"]["mute"], true);
    assert_eq!(score(&d)["tracks"]["2"]["mute"], true);
    assert_ne!(score(&d)["tracks"]["backing"]["mute"], true);
    assert_eq!(score(&d)["playlist"]["solo_insert_owners"], json!(["3"]));
    d.motion(at(&d, "mixer-mute-1"));
    let lit = "Click to mute, right-click or Ctrl+click to solo";
    assert!(shows(
        &mut d,
        &format!("Kick (1) - Silenced by a solo · {lit}")
    ));
    d.motion(at(&d, "mixer-mute-backing"));
    assert!(shows(&mut d, &format!("Master - On · {lit}")));
    pause(&mut d);
    // Ctrl+click unsolos it, restoring prior mute states (Snare stays muted).
    let t = token(&d);
    ctrl_click(&mut d, "mixer-mute-3");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["1"]["mute"], false);
    assert_eq!(score(&d)["tracks"]["2"]["mute"], true);
    assert!(score(&d)["playlist"].get("solo_insert_owners").is_none());
    // The pan knob turns right as it is dragged up: one edit on release.
    let t = token(&d);
    drag(&mut d, "mixer-pan-1", vec2(0., -40.));
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["1"]["pan"].as_f64().unwrap() > 0.3);
    // Rename from the strip's right-click menu. Enter keeps the name.
    right_click(&mut d, "mixer-5");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-rename");
    d.frame(vec![]);
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![Input::Text("Pads".into())]);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["5"]["name"], "Pads");
    assert!(shows(&mut d, "Pads"));
    // Esc keeps the old one.
    pause(&mut d);
    let t = token(&d);
    right_click(&mut d, "mixer-5");
    d.frame(vec![]);
    click(&mut d, "mixer-item-rename");
    d.frame(vec![]);
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![Input::Text("Other".into())]);
    d.key(Key::Escape, Modifiers::NONE);
    pause(&mut d);
    assert_eq!(token(&d), t);
    assert_eq!(score(&d)["tracks"]["5"]["name"], "Pads");
    // An insert the song has not made yet is made by its first change:
    // a mute, then a fader, which has nothing to preview.
    clicks(&mut d, "mixer-mute-12");
    assert_eq!(score(&d)["tracks"]["12"], json!({"mute":true}));
    let t = token(&d);
    drag(&mut d, "mixer-fader-13", vec2(0., 30.));
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["13"]["gain"].as_f64().unwrap() < 0.5);
    assert_eq!(d.app.fl.insert, "13");
    // Each gesture was one edit.
    for _ in 0..7 {
        undo(&mut d);
    }
    assert_eq!(score(&d)["tracks"], before);
    assert!(d.reference() == original);
}

#[test]
fn effect_slots_choose_delete_move_and_bypass_like_fl_studio() {
    let mut d = open();
    let path = d.dir.path().join("test.sqlite");
    let saved_score = || philoop::snapshot(&path, None).unwrap()["score"].clone();
    let before = saved_score();
    let original = d.reference();
    click(&mut d, "mixer-4");
    // An empty slot's ▸ chooses an effect, which goes in the next slot.
    for (slot, kind) in [(2, "gain"), (3, "lowpass")] {
        let t = token(&d);
        slot_menu(&mut d, slot, kind);
        settle(&mut d, &t);
    }
    assert_eq!(effects(&d, "4"), json!(["colour", "gain", "lowpass"]));
    assert!(shows(&mut d, "lowpass"));
    // The light bypasses Colour, which keeps its slot.
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-1");
    assert_eq!(effects(&d, "4"), json!(["gain", "lowpass"]));
    assert_eq!(score(&d)["playlist"]["bypassed"], json!({"colour":["4",0]}));
    assert!(shows(&mut d, "colour"));
    // Move up and Move down step past a bypassed effect too.
    let t = token(&d);
    slot_menu(&mut d, 3, "up");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["lowpass", "gain"]));
    let t = token(&d);
    slot_menu(&mut d, 1, "down");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["lowpass", "gain"]));
    assert_eq!(score(&d)["playlist"]["bypassed"], json!({"colour":["4",1]}));
    // Lit again, Colour plays from slot 2.
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-2");
    assert_eq!(effects(&d, "4"), json!(["lowpass", "colour", "gain"]));
    assert!(score(&d)["playlist"].get("bypassed").is_none());
    // Delete takes an effect out of its slot and the song, bypassed too.
    let t = token(&d);
    slot_menu(&mut d, 3, "delete");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["lowpass", "colour"]));
    assert!(score(&d)["effects"].get("gain").is_none());
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-1");
    let t = token(&d);
    slot_menu(&mut d, 1, "delete");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["colour"]));
    assert!(score(&d)["effects"].get("lowpass").is_none());
    assert!(score(&d)["playlist"].get("bypassed").is_none());
    // Each was one edit: as many Ctrl+Z bring back the song as it was.
    for _ in 0..9 {
        undo(&mut d);
    }
    assert_eq!(saved_score(), before);
    assert!(d.reference() == original);
}

#[test]
fn cancelled_fader_drag_or_return_to_origin_does_not_commit() {
    let mut d = open();
    let t = token(&d);
    let a = at(&d, "mixer-fader-4");
    let b = a + vec2(0., 40.);
    for cancel in [false, true] {
        d.motion(a);
        d.button(a, true);
        d.motion(b);
        if cancel {
            d.key(Key::Escape, Modifiers::NONE);
            d.button(b, false);
        } else {
            d.motion(a);
            d.button(a, false);
        }
        d.wait(|s| !s.bridge.unsettled() && !s.reloading && !s.pending());
        pause(&mut d);
        assert!(d.app.pages.history(true).is_none());
        assert!(d.app.gesture.is_none());
        assert_eq!(token(&d), t);
        assert_eq!(score(&d)["tracks"]["4"]["gain"], 0.9);
    }
    // A drag let go away from where it began saves once, and the cap
    // stays where the pointer left it.
    d.motion(a);
    d.button(a, true);
    d.motion(b);
    d.button(b, false);
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["4"]["gain"].as_f64().unwrap() < 0.5);
    assert!((at(&d, "mixer-fader-4").y - b.y).abs() < 0.5);
}

#[test]
fn late_ride_under_writer_lock() {
    let mut film = Film("ride", 0);
    let mut d = open();
    let original = d.reference();
    let before = token(&d);
    let a = at(&d, "mixer-fader-1");
    let start = 672000;
    d.app
        .send(json!({"op":"play","visits":[[start,start+8192]],"repeat":true}));
    d.wait(|s| !s.control.as_ref().unwrap().preparing());
    let lock = lock_writer(&d);
    compare(&d.pull(128), &original[start..start + 128]);
    d.motion(a);
    d.button(a, true);
    film.snap(
        &mut d,
        "Kick fader held on the last bar. SQLite writer delayed.",
    );
    let mut at = start + 128;
    for y in [36., -24., 14.] {
        let t = Instant::now();
        d.motion(a + vec2(0., y));
        let audio = d.pull(512);
        let reference = &original[at..at + 512];
        let first = audio
            .iter()
            .zip(reference)
            .position(|(a, b)| (a[0] - b[0]).abs() > 1e-5);
        eprintln!(
            "Manual pointer {y} first changed sample {first:?} block returned {:?}",
            t.elapsed()
        );
        assert!(first.is_some(), "silent gesture");
        film.snap(&mut d, &format!("Pointer {y:+} px. Heard before release."));
        at += 512;
    }
    d.key(Key::Escape, Modifiers::NONE);
    d.button(a, false);
    d.pull(512);
    at += 512;
    compare(&d.pull(256), &original[at..at + 256]);
    film.snap(
        &mut d,
        "Esc restores the saved level while the writer is still blocked.",
    );
    assert_eq!(token(&d), before);
    pause(&mut d);
    drag(&mut d, "mixer-fader-1", vec2(0., 30.));
    assert_eq!(token(&d), before);
    drop(lock);
    settle(&mut d, &before);
    film.snap(&mut d, "Another ride released and saved once.");
    assert_eq!(token(&d).rsplit('.').next(), Some("1"));
    let after = d.reference();
    assert!(original != after);
    // Its one edit undoes and redoes across a reopen.
    for (op, expected) in [("undo", &original), ("redo", &after)] {
        let current = token(&d);
        d.app
            .send(json!({"op":"open","path":d.dir.path().join("test.sqlite")}));
        d.wait(|s| !s.opening() && !s.bridge.unsettled());
        d.app.send(json!({"op":op}));
        settle(&mut d, &current);
        assert!(&d.reference() == expected);
    }
}

#[test]
fn pending_rides_hold_across_confirmations() {
    for first in ["mixer-fader-1", "mixer-fader-backing"] {
        let mut d = open();
        let lock = lock_writer(&d);
        drag(&mut d, first, vec2(0., 30.));
        let gain = score(&d)["tracks"]["1"]["gain"].clone();
        d.app
            .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
        d.wait(|s| !s.control.as_ref().unwrap().preparing());
        settle_loop(&mut d, 4096);
        let prior = d.pull(4096);
        let a = at(&d, "mixer-fader-1");
        d.motion(a);
        d.button(a, true);
        for y in [10., -22., 22., -25.] {
            d.motion(a + vec2(0., y));
        }
        let held = d.pull(4096);
        assert!(held[128..] != prior[128..]);
        drop(lock);
        saved(&mut d);
        // The held fader outlives the confirmation of the one before.
        assert!(d.app.gesture.is_some());
        let confirmed = d.pull(4096);
        compare(&confirmed[128..], &held[128..]);
        d.key(Key::Escape, Modifiers::NONE);
        d.button(a, false);
        let cancelled = d.pull(4096);
        compare(&cancelled[128..], &prior[128..]);
        assert_eq!(score(&d)["tracks"]["1"]["gain"], gain);
        assert!(token(&d).ends_with(".1"));
    }
}

#[test]
fn pending_rides_rejected_while_held() {
    let mut d = open();
    d.app
        .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
    d.wait(|s| !s.control.as_ref().unwrap().preparing());
    settle_loop(&mut d, 4096);
    let reference = d.pull(4096);
    let db = rusqlite::Connection::open(d.dir.path().join("test.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_write BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'synthetic rejection'); END; BEGIN IMMEDIATE").unwrap();
    drag(&mut d, "mixer-fader-1", vec2(0., 30.));
    let a = at(&d, "mixer-fader-1");
    d.motion(a);
    d.button(a, true);
    d.motion(a + vec2(0., -25.));
    assert!(d.pull(4096)[128..] != reference[128..]);
    drop(db);
    saved(&mut d);
    d.button(a, false);
    assert!(d.app.gesture.is_none());
    assert!(!d.app.unconfirmed.is_empty());
    assert!(token(&d).ends_with(".0"));
    compare(&d.pull(4096)[128..], &reference[128..]);
}

#[test]
fn escape_cancels_ride_in_actual_selected_loop() {
    for pending in [false, true] {
        let mut d = open();
        let path = d.dir.path().join("test.sqlite");
        let v = philoop_music::project_with_registry(
            &path,
            json!({"op":"preview","expected":token(&d),"start":672000,"stop":676096,
                "targets":["score/stem/1","score/stem/backing"]}),
            philoop::starter::registry(),
        )
        .unwrap();
        // The Kick's insert before its fader.
        let kick: Vec<[f32; 2]> =
            serde_json::from_value(v["targets"]["score/stem/1"].clone()).unwrap();
        let range = Some([672000, 676096]);
        d.app.set_range(range);
        d.app.repeat = true;
        d.space();
        d.wait(|a| a.playing && !a.control.as_ref().unwrap().preparing());
        // The kick sounds the same in every pass. Once the echoes of the
        // Glass keys settle, the rest of the mix repeats as well.
        settle_loop(&mut d, 4096);
        let settled = d.pull(4096);
        let gain = score(&d)["tracks"]["1"]["gain"].as_f64().unwrap() as f32;
        let lock = lock_writer(&d);
        if pending {
            drag(&mut d, "mixer-fader-1", vec2(0., 30.));
        }
        d.pull(128);
        let to = score(&d)["tracks"]["1"]["gain"].as_f64().unwrap() as f32;
        let a = at(&d, "mixer-fader-1");
        d.motion(a);
        d.button(a, true);
        d.motion(a + vec2(0., -25.));
        let from = d.app.gesture.as_ref().unwrap().1["edits"][0]["value"]
            .as_f64()
            .unwrap() as f32;
        assert!(from > to + 0.25);
        d.pull(256);
        let epoch = d.status()["epoch"].clone();
        d.key(Key::Escape, Modifiers::NONE);
        d.button(a + vec2(0., -25.), false);
        let actual = d.pull(4096);
        let expected: Vec<[f32; 2]> = (0..4096)
            .map(|i| {
                let j = (384 + i) % 4096;
                let level = from + (to - from) * (i + 1).min(64) as f32 / 64.;
                std::array::from_fn(|c| kick[j][c] * level + (settled[j][c] - kick[j][c] * gain))
            })
            .collect();
        eprintln!(
            "Escape pending={pending} kick {from} -> {to} range {:?} epoch {epoch} clock {}",
            d.app.range,
            d.status()["frame"]
        );
        compare(&actual, &expected);
        assert_eq!(d.app.range, range);
        assert!(d.app.playing && d.app.repeat);
        assert_eq!(d.status()["epoch"], epoch);
        assert_eq!(d.status()["frame"], 672384);
        drop(lock);
        saved(&mut d);
        assert!(token(&d).ends_with(if pending { ".1" } else { ".0" }));
    }
}

#[test]
fn mixer_and_graph_remain_interactive_across_receipts() {
    let mut d = open();
    click(&mut d, "mixer-4");
    let lock = lock_writer(&d);
    // Each click and drag shows at once while its save waits.
    click(&mut d, "mixer-mute-backing");
    assert_eq!(score(&d)["tracks"]["backing"]["mute"], true);
    click(&mut d, "mixer-mute-backing");
    assert_eq!(score(&d)["tracks"]["backing"]["mute"], false);
    drag(&mut d, "mixer-fader-backing", vec2(0., 16.));
    let gain = score(&d)["tracks"]["backing"]["gain"].clone();
    assert!(gain.as_f64().unwrap() < 1.);
    // Glass Keys' pan turns live, and stays held while the saves land.
    let a = at(&d, "mixer-pan-4");
    d.motion(a);
    d.button(a, true);
    let mut levels = std::collections::BTreeSet::new();
    for dy in [8., 14., 22., 36., 49.] {
        d.motion(a - vec2(0., dy));
        let held = &d.app.gesture.as_ref().unwrap().1["edits"][0];
        assert_eq!(held["path"], json!(["tracks", "4", "pan"]));
        levels.insert(held["value"].to_string());
    }
    assert!(levels.len() >= 4, "Rendered pans {levels:?}");
    assert_eq!(score(&d)["tracks"]["4"]["pan"], 0.);
    let old = token(&d);
    drop(lock);
    settle(&mut d, &old);
    assert!(d.app.gesture.is_some());
    let to = a - vec2(0., 65.);
    d.motion(to);
    d.button(to, false);
    d.frame(vec![]);
    let pan = score(&d)["tracks"]["4"]["pan"].clone();
    assert!(pan.as_f64().unwrap() > 0.5);
    // The slots: bypass and reconnect Colour, then two gain stages.
    pause(&mut d);
    click(&mut d, "mixer-slot-light-1");
    assert_eq!(effects(&d, "4"), json!([]));
    pause(&mut d);
    click(&mut d, "mixer-slot-light-1");
    slot_menu(&mut d, 2, "gain");
    d.wait(|a| {
        !a.pending()
            && data_of(a).score["tracks"]["4"]["effects"]
                .as_array()
                .map_or(0, Vec::len)
                == 2
    });
    slot_menu(&mut d, 3, "gain");
    d.wait(|a| {
        !a.pending()
            && data_of(a).score["tracks"]["4"]["effects"]
                .as_array()
                .map_or(0, Vec::len)
                == 3
    });
    let chain = effects(&d, "4");
    d.space();
    saved(&mut d);
    d.wait(|s| {
        s.playing && s.control.as_ref().unwrap().received == s.control.as_ref().unwrap().sent
    });
    assert_eq!(effects(&d, "4"), chain);
    assert_eq!(score(&d)["tracks"]["backing"]["gain"], gain);
    assert_eq!(score(&d)["tracks"]["4"]["pan"], pan);
    compare(&d.pull(12000), &d.reference()[..12000]);
    d.space();
    for count in [2, 1, 0, 1] {
        d.key(Key::Z, Modifiers::COMMAND);
        saved(&mut d);
        assert_eq!(effects(&d, "4").as_array().unwrap().len(), count);
    }
    d.key(Key::Z, Modifiers::COMMAND);
    saved(&mut d);
    assert_eq!(score(&d)["tracks"]["4"]["pan"], 0.);
    assert_eq!(score(&d)["tracks"]["backing"]["gain"], gain);
}

fn data_of(a: &Studio) -> &bridge::Pages {
    a.song.as_ref().unwrap().pages.as_ref().unwrap()
}

#[test]
fn continued_control_input_during_a_checked_save_is_retained() {
    let mut d = open();
    // Glass Keys' insert in the Mixer, then its sound.
    click(&mut d, "mixer-4");
    menu(&mut d, "OPTIONS", "sound-source");
    d.wait(|a| a.dialog == Dialog::Sources && a.bench.bass.is_some());
    for _ in 0..5 {
        d.frame(vec![]);
    }
    let bass = d.app.bench.bass.unwrap().center();
    d.click(bass);
    d.frame(vec![]);
    let lock = lock_writer(&d);
    let top = d.app.bench.text.unwrap().min;
    d.click(d.app.bench.save_controls.unwrap().0.center());
    assert!(d.app.bench.busy);
    d.frame(vec![]);
    assert_eq!(top, d.app.bench.text.unwrap().min);
    let next = d
        .frame_output(vec![], false)
        .shapes
        .into_iter()
        .find_map(|s| match s.shape {
            Shape::Text(t) if t.galley.text() == "Pad" => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .unwrap();
    d.click(next);
    d.frame(vec![]);
    let (save, enabled) = d.app.bench.save_controls.unwrap();
    assert!(!enabled);
    d.click(save.center());
    assert!(d.app.bench.busy);
    drop(lock);
    saved(&mut d);
    assert!(d.app.dialog == Dialog::Sources);
    assert!(d.app.bench.save_controls.unwrap().1);
    assert_eq!(score(&d)["instruments"]["keys"]["params"]["voice"], "Bass");
    d.click(d.app.bench.save_controls.unwrap().0.center());
    saved(&mut d);
    assert_eq!(score(&d)["instruments"]["keys"]["params"]["voice"], "Pad");
}

#[test]
fn gain_stage_matches_the_channels_at_the_insert() {
    let mut d = open();
    // A mono recording alone on insert 9.
    let path = d.dir.path().join("Mono.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..2400 {
        wav.write_sample(4096i16).unwrap();
    }
    wav.finalize().unwrap();
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":path,"start":0,"track":3,"insert":9}));
    settle(&mut d, &t);
    let original = d.reference();
    // A gain stage on the stereo Glass Keys is stereo, and on the mono
    // recording's insert mono, the second as well.
    for (insert, slot, width) in [("4", 2, 2), ("9", 1, 1), ("9", 2, 1)] {
        click(&mut d, &format!("mixer-{insert}"));
        assert!(shows(
            &mut d,
            if insert == "9" { "Mono" } else { "Glass Keys" }
        ));
        let t = token(&d);
        slot_menu(&mut d, slot, "gain");
        settle(&mut d, &t);
        let chain = effects(&d, insert);
        let id = chain.as_array().unwrap().last().unwrap().as_str().unwrap();
        let graph = &score(&d)["effects"][id]["graph"];
        assert_eq!(graph["outputs"].as_array().unwrap().len(), width);
        assert_eq!(graph["nodes"]["Gain"]["value"], 1.);
        assert!(d.reference() == original);
    }
}

#[test]
fn patch_moves_and_automation_keep_the_running_mix() {
    let mut d = open();
    click(&mut d, "mixer-4");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    let epoch = d.status()["epoch"].clone();
    let first = d.reference();
    compare(&d.pull(256), &first[..256]);
    // A gain stage at unity joins Glass Keys' chain while it plays.
    let previous = token(&d);
    slot_menu(&mut d, 2, "gain");
    settle(&mut d, &previous);
    assert_eq!(epoch, d.status()["epoch"]);
    compare(&d.pull(1024), &first[256..1280]);
    let chain = effects(&d, "4");
    assert_eq!(chain[0], "colour");
    // Colour's light, off and on twice while the writer waits.
    let prior = token(&d);
    let db = lock_writer(&d);
    for _ in 0..2 {
        pause(&mut d);
        click(&mut d, "mixer-slot-light-1");
        pause(&mut d);
        click(&mut d, "mixer-slot-light-1");
        assert_eq!(effects(&d, "4"), chain);
    }
    drop(db);
    settle(&mut d, &prior);
    assert_eq!(effects(&d, "4"), chain);
    eprintln!("Rapid reroute state {}", d.status());
    assert_eq!(epoch, d.status()["epoch"]);
    compare(&d.pull(1024), &first[1280..2304]);
    // A change to Colour's automation plays on without a restart.
    let t = token(&d);
    d.app.fl_edit(json!({"op":"arrange","edits":[{"path":["effects","colour","graph","nodes","Brightness","events"],"value":[{"frame":4096,"value":240,"ramp":256}]}]}));
    settle(&mut d, &t);
    let after = d.reference();
    assert!(first[4096..12288] != after[4096..12288]);
    compare(&d.pull(12288 - 2304), &after[2304..12288]);
    // A patch that cannot play is refused and the mix runs on.
    let old = token(&d);
    d.app
        .fl_edit(json!({"op":"edit_patch","id":"colour","graph":{}}));
    saved(&mut d);
    assert_eq!(old, token(&d));
    assert_eq!(epoch, d.status()["epoch"]);
    compare(&d.pull(8192), &after[12288..20480]);
}

/// A new song with a WAV through insert 1, as a recording dropped on the
/// Playlist plays through the insert chosen for it: a pulse at frames 64
/// to 96, or a steady tone. SONG plays it, and the Mixer is in front with
/// insert 1 selected.
fn signal(pulse: bool) -> (Desktop, Vec<[f32; 2]>) {
    let dir = tempfile::tempdir().unwrap();
    let mut desk = philoop::Desk::default();
    desk.request(
        &json!({"op":"new","path":dir.path().join("test.sqlite"),"playlist":true,"bpm":120}),
        false,
    )
    .unwrap();
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":dir.path().join("test.sqlite")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|s| !s.opening() && s.song.is_some() && !s.reloading);
    d.frame(vec![]);
    let x: Vec<[f32; 2]> = (0..16384)
        .map(|i| {
            if pulse {
                if (64..96).contains(&i) {
                    [0.5, -0.25]
                } else {
                    [0.; 2]
                }
            } else {
                [
                    (i as f32 * 0.051).cos() * 0.25,
                    (i as f32 * 0.036).sin() * 0.375,
                ]
            }
        })
        .collect();
    let wav = d.dir.path().join("Probe.wav");
    std::fs::write(&wav, philoop::listen::wav(48000, &x, false).unwrap()).unwrap();
    let t = token(&d);
    d.app
        .fl_edit_later(json!({"op":"import","path":wav,"start":0,"insert":1}));
    settle(&mut d, &t);
    compare(&d.reference()[..x.len()], &x);
    // FL Studio's empty project opened in PAT. L plays the song.
    d.key(Key::L, Modifiers::NONE);
    assert_eq!(d.app.fl.mode, crate::fl::Mode::Song);
    front(&mut d);
    click(&mut d, "mixer-1");
    (d, x)
}

/// An echo, 512 frames with feedback 0.5, then a gain of 0.5 in insert
/// 1's slots 1 and 2.
fn rack(d: &mut Desktop) {
    let delay = json!({"op":"patch","graph":{"nodes":{"L":{"op":"input","channel":0},"R":{"op":"input","channel":1},"Left":{"op":"delay","input":"L","frames":512,"feedback":0.5},"Right":{"op":"delay","input":"R","frames":512,"feedback":0.5}},"outputs":["Left","Right"]}});
    let amp = json!({"op":"patch","graph":{"nodes":{"L":{"op":"input","channel":0},"R":{"op":"input","channel":1},"Gain":{"op":"control","value":0.5},"Left":{"op":"mul","a":"L","b":"Gain"},"Right":{"op":"mul","a":"R","b":"Gain"}},"outputs":["Left","Right"]}});
    let t = token(d);
    d.app.fl_edit(json!({"op":"arrange","edits":[
        {"path":["effects","echo"],"value":delay},
        {"path":["effects","amp"],"value":amp},
        {"path":["tracks","1","effects"],"value":["echo","amp"]}
    ]}));
    settle(d, &t);
    assert!(shows(d, "echo") && shows(d, "amp"));
}

fn play_probe(d: &mut Desktop) -> Value {
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.status()["epoch"].clone()
}

fn lab_peak(a: &[[f32; 2]], b: &[[f32; 2]]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .map(|(x, y)| (x - y).abs())
        .fold(0f32, f32::max)
}

fn lab_clock(d: &Desktop, e: &Value, n: usize) {
    assert!(d.app.playing);
    let state = d.status();
    assert_eq!(state["epoch"], *e);
    assert_eq!(state["frame"], n);
    assert_eq!(state["gaps"], 0)
}

/// The rack's echo and amp over input that runs on from pass to pass, as
/// Repeat plays it. A bypassed echo passes the dry signal and rings on
/// with silence as its input.
fn racked(input: impl IntoIterator<Item = ([f32; 2], bool)>) -> Vec<[f32; 2]> {
    let mut ring = [[0f32; 2]; 512];
    let (mut cursor, mut filled) = (0, 0);
    input
        .into_iter()
        .map(|(x, connected)| {
            let delayed = if filled == ring.len() {
                ring[cursor]
            } else {
                filled += 1;
                [0.; 2]
            };
            let heard = if connected { x } else { [0.; 2] };
            ring[cursor] = std::array::from_fn(|c| heard[c] + delayed[c] * 0.5);
            cursor = (cursor + 1) % ring.len();
            (if connected { delayed } else { x }).map(|v| v * 0.5)
        })
        .collect()
}

fn tail(i: usize) -> [f32; 2] {
    if i % 512 >= 64 && i % 512 < 96 && i >= 512 {
        let g = 0.5f32.powi((i / 512 - 1) as i32);
        [0.5 * g, -0.25 * g]
    } else {
        [0.; 2]
    }
}

#[test]
fn lab_echo() {
    let (mut d, _) = signal(true);
    rack(&mut d);
    let e = play_probe(&mut d);
    let mut actual = d.pull(256);
    // Slot 1's Move down puts the echo after the amp while it rings.
    let t = token(&d);
    slot_menu(&mut d, 1, "down");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "1"), json!(["amp", "echo"]));
    actual.extend(d.pull(4096 - 256));
    lab_clock(&d, &e, 4096);
    let expected: Vec<_> = (0..4096).map(tail).collect();
    let live = lab_peak(&actual, &expected);
    let offline = d.reference();
    eprintln!(
        "delay order after pulse, expected retained peak .5, live {} offline {} max err {live}",
        actual[576][0], offline[576][0]
    );
    assert_eq!(offline[576][0], 0.25);
    assert!(live < 2e-6)
}

#[test]
fn lab_bypass() {
    let (mut d, _) = signal(true);
    rack(&mut d);
    let e = play_probe(&mut d);
    let mut actual = d.pull(256);
    let mut movie = Film("bypass", 0);
    movie.snap(
        &mut d,
        "One pulse at frame 64   |   Now at frame 256   |   512-frame delay",
    );
    // Slot 1's light bypasses the echo.
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-1");
    movie.snap(
        &mut d,
        "Bypass at frame 256   |   Continue on silent source",
    );
    actual.extend(d.pull(1280));
    lab_clock(&d, &e, 1536);
    assert!(actual.iter().flatten().all(|x| *x == 0.));
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-1");
    movie.snap(
        &mut d,
        "Reconnected at frame 1536   |   Next clocked echo at 1600",
    );
    actual.extend(d.pull(4096 - 1536));
    lab_clock(&d, &e, 4096);
    let offline = d.reference();
    let first = actual.iter().position(|s| s[0] != 0.);
    let peak = actual.iter().map(|s| s[0].abs()).fold(0f32, f32::max);
    let clocked = lab_peak(&actual[1536..], &offline[1536..4096]);
    eprintln!("muted 256..1536, first nonzero after return {first:?}, peak {peak}, error vs running delay {clocked}");
    assert!(clocked < 2e-6, "old audio moved in time");
    assert_eq!(first, Some(1600));
    assert_eq!(peak, 0.0625);
}

#[test]
fn rack_bypass_wrap_does_not_capture_the_dry_hit() {
    let (mut d, x) = signal(true);
    rack(&mut d);
    d.app.set_range(Some([0, 2048]));
    d.app.repeat = true;
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    let epoch = d.status()["epoch"].clone();
    let original = d.reference();
    compare(&d.pull(1800), &original[..1800]);
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-1");
    let bypass = d.pull(400);
    let mut dry = vec![[0.; 2]; 400];
    for i in 0..152 {
        dry[248 + i] = x[i].map(|v| v * 0.5);
    }
    compare(&bypass, &dry);
    lab_clock(&d, &epoch, 152);
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-1");
    // The echo of the first pass rings on through the loop point, but the
    // hit played while the echo was bypassed never reaches it.
    let x = &x;
    let pass = |from: usize, to: usize, connected: bool| (from..to).map(move |i| (x[i], connected));
    let expected = racked(
        pass(0, 1800, true)
            .chain(pass(1800, 2048, false))
            .chain(pass(0, 152, false))
            .chain(pass(152, 2048, true))
            .chain(pass(0, 1700, true)),
    );
    compare(&expected[..1800], &original[..1800]);
    compare(&expected[1800..2200], &dry);
    let returned = d.pull(1896);
    assert!(returned.iter().flatten().any(|v| *v != 0.));
    assert!(returned[424..456].iter().all(|v| v[0].abs() < 0.02));
    compare(&returned, &expected[2200..4096]);
    compare(&d.pull(1700), &expected[4096..]);
    lab_clock(&d, &epoch, 1700);
}

#[test]
fn private_loop_bypass_cancel_and_commit() {
    let (mut d, x) = signal(true);
    rack(&mut d);
    let path = d.dir.path().join("test.sqlite");
    let mut desk = philoop::Desk::default();
    let opened = desk
        .request(&json!({"op":"open","path":path}), false)
        .unwrap();
    let token = &opened["token"];
    let wet = d.reference();
    assert!(wet[4096..8192].iter().flatten().any(|x| x.abs() > 0.00001));
    // Each pass continues the echo of the one before. A cancelled
    // audition leaves the echo and its history in place.
    let x = &x;
    let pass = |from: usize| (from..8192).map(move |i| (x[i], true));
    let looped = racked(
        pass(0)
            .chain(pass(4096))
            .chain(pass(4096))
            .chain(pass(4096)),
    );
    compare(&looped[..8192], &wet[..8192]);
    desk.request(
        &json!({"op":"start_monitor","token":token,"visits":[[4096,8192]],"repeat":true}),
        false,
    )
    .unwrap();
    let pull = |desk: &mut philoop::Desk, t: &Value, n| -> Vec<[f32; 2]> {
        let v = desk
            .request(&json!({"op":"pull","token":t,"frames":n}), false)
            .unwrap();
        assert_eq!(v["state"]["epoch"], 0);
        serde_json::from_value(v["audio"].clone()).unwrap()
    };
    compare(&pull(&mut desk, token, 4096), &wet[4096..8192]);
    compare(&pull(&mut desk, token, 2791), &looped[8192..10983]);
    for action in ["cancel", "commit"] {
        // The agent auditions insert 1 without its echo, privately.
        desk.request(&json!({"op":"audition","gesture":action,"token":token,"edits":[{"path":["tracks","1","effects"],"value":["amp"]}]}),false).unwrap();
        assert_eq!(philoop::snapshot(&path, None).unwrap()["token"], *token);
        let result = desk
            .request(&json!({"op":action,"gesture":action,"token":token}), false)
            .unwrap();
        if action == "cancel" {
            compare(&pull(&mut desk, token, 1305), &looped[10983..12288]);
            compare(&pull(&mut desk, token, 4096), &looped[12288..16384]);
            compare(&pull(&mut desk, token, 2791), &looped[16384..19175]);
        } else {
            let saved = &result["token"];
            assert_ne!(saved, token);
            let dry = philoop_music::render(
                &path,
                saved.as_str().unwrap(),
                4096,
                8192,
                desk.grants.registry(),
            )
            .unwrap();
            assert_ne!(dry, wet[4096..8192]);
            compare(&pull(&mut desk, saved, 1305), &dry[2791..]);
            compare(&pull(&mut desk, saved, 4096), &dry);
            // The musician's Mixer follows: the echo is bypassed in its
            // slot, and its light brings it back there.
            d.wait(|a| a.song.as_ref().unwrap().token == *saved && !a.reloading);
            d.frame(vec![]);
            assert_eq!(effects(&d, "1"), json!(["amp"]));
            assert_eq!(score(&d)["playlist"]["bypassed"], json!({"echo":["1",0]}));
            assert!(shows(&mut d, "echo") && shows(&mut d, "Slot 3"));
            clicks(&mut d, "mixer-slot-light-1");
            assert_eq!(effects(&d, "1"), json!(["echo", "amp"]));
            assert!(d.reference()[4096..8192] == wet[4096..8192]);
        }
    }
}

#[test]
fn late_selection_refreshes_after_bypass() {
    for reconnect in [false, true] {
        let (mut d, x) = signal(false);
        rack(&mut d);
        d.app.set_range(Some([4096, 8192]));
        d.app.repeat = true;
        let mut film = Film(
            if reconnect {
                "reconnect"
            } else {
                "bypass-late"
            },
            0,
        );
        let epoch = play_probe(&mut d);
        let full = d.reference();
        // From the song's history at frame 4096, each pass continues the
        // echo of the one before.
        let x = &x;
        let pass = |from: usize| (from..8192).map(move |i| (x[i], true));
        let looped = racked(pass(0).chain(pass(4096)).chain(pass(4096)));
        compare(&looped[..8192], &full[..8192]);
        compare(&d.pull(4096), &full[4096..8192]);
        compare(&d.pull(2791), &looped[8192..10983]);
        lab_clock(&d, &epoch, 6887);
        film.snap(
            &mut d,
            "Second pass · frame 6887 · the first pass still echoes",
        );
        pause(&mut d);
        clicks(&mut d, "mixer-slot-light-1");
        let dry = d.reference();
        assert!(full[4096..8192] != dry[4096..8192]);
        lab_clock(&d, &epoch, 6887);
        film.snap(&mut d, "Bypass echo · clock stays at frame 6887");
        if reconnect {
            pause(&mut d);
            clicks(&mut d, "mixer-slot-light-1");
        }
        let new = d.reference();
        let remaining = d.pull(1305);
        compare(
            &remaining,
            if reconnect {
                &looped[10983..12288]
            } else {
                &dry[6887..8192]
            },
        );
        lab_clock(&d, &epoch, 4096);
        // A bypassed echo stays out of the next pass. A reconnected one
        // kept its history and rings on.
        compare(
            &d.pull(4096),
            if reconnect {
                &looped[12288..]
            } else {
                &new[4096..8192]
            },
        );
        lab_clock(&d, &epoch, 4096);
        film.snap(
            &mut d,
            "Next pass · matches the echo played straight through",
        );
    }
}

#[test]
fn lab_automate() {
    let (mut d, x) = signal(false);
    rack(&mut d);
    let e = play_probe(&mut d);
    let mut a = d.pull(1024);
    let mut expected = vec![[0.; 2]; 8192];
    let mut delayed = vec![[0.; 2]; 8192];
    for i in 512..8192 {
        for c in 0..2 {
            delayed[i][c] = x[i - 512][c] + delayed[i - 512][c] * 0.5;
            let amp = if i < 1536 {
                0.5
            } else if i < 3584 {
                0.5 + 0.25 * ((i - 1535).min(1024) as f32 / 1024.)
            } else {
                0.75 - 0.625 * ((i - 3583).min(512) as f32 / 512.)
            };
            expected[i][c] = delayed[i][c] * amp
        }
    }
    let t = token(&d);
    d.app.fl_edit(json!({"op":"arrange","edits":[{"path":["effects","amp","graph","nodes","Gain","events"],"value":[{"frame":1536,"value":0.75,"ramp":1024},{"frame":3584,"value":0.125,"ramp":512}]}]}));
    settle(&mut d, &t);
    a.extend(d.pull(1024));
    lab_clock(&d, &e, 2048);
    // Slot 2's light, off and on twice while the writer waits.
    let lock = lock_writer(&d);
    for _ in 0..2 {
        pause(&mut d);
        click(&mut d, "mixer-slot-light-2");
        pause(&mut d);
        click(&mut d, "mixer-slot-light-2");
    }
    drop(lock);
    saved(&mut d);
    eprintln!(
        "4 rapid edits epoch {} token {} rack {}",
        e,
        token(&d),
        effects(&d, "1")
    );
    a.extend(d.pull(8192 - 2048));
    lab_clock(&d, &e, 8192);
    let offline = d.reference();
    let err = lab_peak(&a, &expected);
    eprintln!("delay plus automation and rapid reroutes: max err live {err}");
    assert!(err < 2e-6);
    compare(&offline[..8192], &expected)
}

#[test]
fn reviewer_double() {
    let mut d = open();
    d.app
        .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
    d.wait(|s| !s.control.as_ref().unwrap().preparing());
    d.pull(128);
    // Two rides of the Kick's fader, the second held while the first
    // waits for the writer.
    let lock = lock_writer(&d);
    drag(&mut d, "mixer-fader-1", vec2(0., 30.));
    let first = score(&d)["tracks"]["1"]["gain"].as_f64().unwrap();
    d.pull(128);
    pause(&mut d);
    let a = at(&d, "mixer-fader-1");
    d.motion(a);
    d.button(a, true);
    let p = a + vec2(0., -25.);
    d.motion(p);
    let out = d.inspect(|s| s.pull(128)).unwrap();
    d.app.receive();
    eprintln!(
        "second drag held, status {} | preview {:?} | peak {} | pending {}",
        d.app.status,
        d.app.gesture,
        out.iter().flatten().copied().fold(0f32, f32::max),
        d.app.pages.saves.active()
    );
    d.check();
    d.button(p, false);
    drop(lock);
    saved(&mut d);
    let second = score(&d)["tracks"]["1"]["gain"].as_f64().unwrap();
    assert!(second > first);
    assert!(token(&d).ends_with(".2"));
    // Each is its own edit, undone in turn after a reopen.
    for expected in [first, 0.76] {
        let old = token(&d);
        d.app
            .send(json!({"op":"open","path":d.dir.path().join("test.sqlite")}));
        d.wait(|s| !s.opening() && !s.bridge.unsettled());
        d.app.send(json!({"op":"undo"}));
        settle(&mut d, &old);
        let actual = score(&d)["tracks"]["1"]["gain"].as_f64().unwrap();
        eprintln!("reopened undo gain {actual}");
        assert_eq!(actual, expected);
    }
}

#[test]
fn musician_can_reverse_a_private_route_after_takeover() {
    let mut d = open();
    let path = d.dir.path().join("test.sqlite");
    let base = philoop::snapshot(&path, None).unwrap();
    let mut client = philoop::Desk::default();
    let mut call = |q: Value| client.request(&q, false).unwrap();
    call(json!({"op":"open","path":path}));
    let pair = call(json!({"op":"fork","paired":true,"token":base["token"]}));
    let peer = pair["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["role"] == "agent")
        .unwrap();
    let agent = path.with_file_name(peer["name"].as_str().unwrap());
    let before = call(json!({"op":"open","path":agent}));
    let head = &before["token"];
    // The agent takes Glass Keys' Colour filter out, privately, and keeps
    // it: a bypass in its slot.
    call(json!({"op":"start_monitor","token":head,"visits":[[4096,8192]],"repeat":true}));
    call(
        json!({"op":"audition","token":head,"gesture":"dry","edits":[{"path":["tracks","4","effects"],"value":[]}]}),
    );
    let dry = call(json!({"op":"commit","token":head,"gesture":"dry"}));
    call(json!({"op":"stop_monitor","token":dry["token"]}));
    assert_ne!(dry["digest"], before["digest"]);
    for (key, want) in [(Key::Z, &before), (Key::Y, &dry)] {
        d.app.send(json!({"op":"open","take":true,"path":agent}));
        d.wait(|a| !a.opening() && !a.reloading && !a.bridge.unsettled());
        d.frame(vec![]);
        if key == Key::Z {
            // The musician sees it in the Mixer, Colour bypassed in slot 1.
            front(&mut d);
            click(&mut d, "mixer-4");
            assert_eq!(effects(&d, "4"), json!([]));
            assert!(shows(&mut d, "colour"));
        }
        let prior = token(&d);
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &prior);
        assert_eq!(
            philoop::snapshot(&agent, None).unwrap()["digest"],
            want["digest"]
        );
        assert_eq!(
            philoop::snapshot(&path, None).unwrap()["digest"],
            base["digest"]
        );
        assert_eq!(
            philoop::snapshot(
                std::path::Path::new(pair["workspace"].as_str().unwrap()),
                None
            )
            .unwrap()["digest"],
            pair["digest"]
        );
    }
}

#[test]
fn film_the_mixer() {
    // A still of the Mixer in front with After Hours playing, its meters
    // up, for review with PHILOOP_TRACE_DIR.
    let mut d = open();
    click(&mut d, "mixer-4");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.pull(4800);
    d.wait(|a| a.fl_level_insert("4")[0] > 0.01 && a.fl_level_insert("1")[0] > 0.01);
    assert!(d.app.fl_level_insert("backing")[0] > 0.01);
    d.frame(vec![Input::PointerGone]);
    Film("fl-mixer", 0).snap(&mut d, "");
    d.space();
}

#[test]
fn current_column_shows_3db_scale_and_follows_selected_insert() {
    let mut d = open();
    let shown = texts(&mut d);
    // C (Current) header and FL Studio's exact 3 dB scale ticks.
    for tick in ["C", "3", "0", "6", "12", "18", "24", "36", "48"] {
        assert!(
            shown.iter().any(|t| t == tick),
            "missing {tick} in {shown:?}"
        );
    }
    let _ = at(&d, "mixer-current");
    let _ = at(&d, "mixer-meter-current");
    // Hovering the C meter names whichever insert is selected.
    click(&mut d, "mixer-1");
    d.motion(at(&d, "mixer-meter-current"));
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t.starts_with("Current (Kick (1)) - ")));
    click(&mut d, "mixer-4");
    d.motion(at(&d, "mixer-meter-current"));
    let shown = texts(&mut d);
    assert!(shown
        .iter()
        .any(|t| t.starts_with("Current (Glass Keys (4)) - ")));
    // Live audio drives the currently selected insert's meter.
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.pull(4800);
    d.wait(|a| a.fl_level_insert("4")[0] > 0.01);
    d.space();
}

#[test]
fn persistent_insert_count_insert_delete_reorder_and_trim_up_to_500() {
    let mut d = open();
    let original = d.reference();
    // Titlebar `+` inserts 1 track right after the selected insert (2 -> inserts at 3).
    click(&mut d, "mixer-2");
    let t = token(&d);
    click(&mut d, "mixer-tool-insert");
    settle(&mut d, &t);
    assert_eq!(score(&d)["playlist"]["inserts"], 17);
    assert_eq!(d.app.fl.insert, "3");
    assert_eq!(score(&d)["tracks"]["4"]["name"], "Hat");
    assert_eq!(score(&d)["tracks"]["5"]["name"], "Glass Keys");
    // Alt+Right reorders the selected insert right; Alt+Left moves it back.
    click(&mut d, "mixer-4");
    let t = token(&d);
    d.key(Key::ArrowRight, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(d.app.fl.insert, "5");
    assert_eq!(score(&d)["tracks"]["5"]["name"], "Hat");
    assert_eq!(score(&d)["tracks"]["4"]["name"], "Glass Keys");
    let t = token(&d);
    d.key(Key::ArrowLeft, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(d.app.fl.insert, "4");
    assert_eq!(score(&d)["tracks"]["4"]["name"], "Hat");
    // Delete removes the empty inserted track 3 and shifts Hat back to 3.
    click(&mut d, "mixer-3");
    let t = token(&d);
    d.key(Key::Delete, Modifiers::NONE);
    settle(&mut d, &t);
    assert!(score(&d)["playlist"].get("inserts").is_none());
    assert_eq!(score(&d)["tracks"]["3"]["name"], "Hat");
    assert_eq!(score(&d)["tracks"]["4"]["name"], "Glass Keys");
    // Trim unused tracks shrinks persistent inserts from 16 down to 7 (highest used).
    right_click(&mut d, "mixer-4");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-trim");
    settle(&mut d, &t);
    assert_eq!(score(&d)["playlist"]["inserts"], 7);
    assert_eq!(data(&d).view.inserts, 7);
    // Persistent scaling all the way up to 500 inserts.
    let t = token(&d);
    d.app.fl_edit(json!({"op":"set_inserts","count":500}));
    settle(&mut d, &t);
    assert_eq!(data(&d).view.inserts, 500);
    assert_eq!(score(&d)["playlist"]["inserts"], 500);
    // Undo all 6 edits back to original.
    for _ in 0..6 {
        undo(&mut d);
    }
    assert_eq!(data(&d).view.inserts, 16);
    assert!(d.reference() == original);
}

#[test]
fn fixed_25_fx_slots_replace_mix_knob_shift_wheel_and_shortcuts() {
    let mut d = open();
    click(&mut d, "mixer-4");
    // Place Gain into exact fixed Slot 5, leaving Slots 2..4 empty.
    let t = token(&d);
    slot_menu(&mut d, 5, "gain");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["colour", "gain"]));
    assert_eq!(score(&d)["playlist"]["fx"]["gain"]["slot"], 4);
    let shown = texts(&mut d);
    for empty in ["Slot 2", "Slot 3", "Slot 4"] {
        assert!(shown.iter().any(|s| s == empty), "missing {empty}");
    }
    // Single-undo Replace in Slot 5 (gain -> lowpass).
    pause(&mut d);
    click(&mut d, "mixer-slot-menu-5");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "mixer-item-replace");
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-replace-lowpass");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["colour", "lowpass"]));
    assert_eq!(score(&d)["playlist"]["fx"]["lowpass"]["slot"], 4);
    assert!(score(&d)["effects"].get("gain").is_none());
    // One undo puts Gain back in Slot 5; redo puts Lowpass back.
    undo(&mut d);
    assert_eq!(effects(&d, "4"), json!(["colour", "gain"]));
    redo(&mut d);
    assert_eq!(effects(&d, "4"), json!(["colour", "lowpass"]));
    // Per-slot wet/dry mix knob on Slot 5.
    let t = token(&d);
    drag(&mut d, "mixer-slot-mix-5", vec2(0., 80.));
    settle(&mut d, &t);
    let mix = score(&d)["playlist"]["fx"]["lowpass"]["mix"]
        .as_f64()
        .unwrap();
    assert!((0.0..0.8).contains(&mix), "mix={mix}");
    // Shift+wheel up over Slot 5 moves Lowpass to Slot 4.
    let t = token(&d);
    shift_wheel(&mut d, "mixer-slot-5", 1.0);
    settle(&mut d, &t);
    assert_eq!(score(&d)["playlist"]["fx"]["lowpass"]["slot"], 3);
    // Number key `1` toggles Slot 1 bypass off and back on.
    let t = token(&d);
    d.key(Key::Num1, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["lowpass"]));
    let t = token(&d);
    d.key(Key::Num1, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["colour", "lowpass"]));
    // `Ctrl+1` solos Slot 1 (bypasses Slot 4).
    let t = token(&d);
    d.key(Key::Num1, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["colour"]));
    assert_eq!(score(&d)["playlist"]["bypassed"]["lowpass"][0], "4");
    // `Ctrl+\`` enables all occupied slots 1..10 in one edit.
    let t = token(&d);
    d.key(Key::Backtick, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(effects(&d, "4"), json!(["colour", "lowpass"]));
    assert!(score(&d)["playlist"].get("bypassed").is_none());
}

#[test]
fn track_eq_and_strip_dsp_controls_are_audible_and_resettable() {
    let mut d = open();
    let original = d.reference();
    click(&mut d, "mixer-4");
    // 3-band Track EQ: boost Low dB, sweep Mid Hz, adjust High width.
    let t = token(&d);
    drag(&mut d, "mixer-eq-db-0", vec2(0., -18.));
    settle(&mut d, &t);
    let eq0 = score(&d)["tracks"]["4"]["eq"][0]["db"].as_f64().unwrap();
    assert!(eq0 > 2.0, "eq0={eq0}");
    let t = token(&d);
    drag(&mut d, "mixer-eq-hz-1", vec2(0., -30.));
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["4"]["eq"][1]["hz"].as_f64().unwrap() > 1600.0);
    let t = token(&d);
    drag(&mut d, "mixer-eq-width-2", vec2(0., -40.));
    settle(&mut d, &t);
    assert!(
        score(&d)["tracks"]["4"]["eq"][2]["width"].as_f64().unwrap()
            > philoop_music::playlist::DEFAULT_EQ_WIDTH + 0.05
    );
    assert!(d.reference() != original);
    // Right-click EQ curve -> Reset EQ.
    right_click(&mut d, "mixer-eq-curve");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-reset-eq");
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["4"].get("eq").is_none());
    // Strip DSP controls: stereo separation, reverse polarity, swap L/R,
    // master FX enable lightbulb, and track delay samples.
    let t = token(&d);
    drag(&mut d, "mixer-sep-4", vec2(0., -45.));
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["4"]["stereo_sep"].as_f64().unwrap() > 0.2);
    clicks(&mut d, "mixer-invert-4");
    assert_eq!(score(&d)["tracks"]["4"]["invert_phase"], true);
    clicks(&mut d, "mixer-swap-4");
    assert_eq!(score(&d)["tracks"]["4"]["swap_stereo"], true);
    clicks(&mut d, "mixer-fx-enable-4");
    assert_eq!(score(&d)["tracks"]["4"]["fx_enabled"], false);
    // Delay menu: 10 ms = 480 samples at 48 kHz.
    click(&mut d, "mixer-delay-4");
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-delay-10ms");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["4"]["delay_samples"], 480);
    // Live monitor output matches a fresh reference render sample for sample.
    let reference = d.reference();
    assert!(reference != original);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(4800), &reference[..4800]);
    d.space();
    // Reset track to default from strip right-click menu.
    right_click(&mut d, "mixer-4");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-reset");
    settle(&mut d, &t);
    let row = &score(&d)["tracks"]["4"];
    assert!(row.get("stereo_sep").is_none());
    assert!(row.get("invert_phase").is_none());
    assert!(row.get("swap_stereo").is_none());
    assert!(row.get("delay_samples").is_none());
    assert!(row.get("effects").is_none());
}

#[test]
fn interactive_dag_sends_sidechain_cycle_rejection_dock_and_separator() {
    let mut d = open();
    // Select Kick (1) and click route arrow on Insert 8 to add a send.
    click(&mut d, "mixer-1");
    let t = token(&d);
    click(&mut d, "mixer-route-8");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["1"]["sends"]["8"], 1.0);
    assert_eq!(score(&d)["tracks"]["1"]["sends"]["backing"], 1.0);
    // Drag the send-level knob on Insert 8 down.
    let t = token(&d);
    drag(&mut d, "mixer-send-8", vec2(0., 60.));
    settle(&mut d, &t);
    let sg = score(&d)["tracks"]["1"]["sends"]["8"].as_f64().unwrap();
    assert!(sg > 0.0 && sg < 0.9, "send gain={sg}");
    // Right-click Insert 9's route arrow -> Sidechain to this track (0.0).
    right_click(&mut d, "mixer-route-9");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-route-sidechain");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["1"]["sends"]["9"], 0.0);
    // Right-click Insert 8's route arrow -> Route to this track only.
    right_click(&mut d, "mixer-route-8");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-route-only");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["1"]["sends"], json!({"8": 1.0}));
    // Select Insert 8 and attempt to route 8 -> 1 (cycle): rejected cleanly.
    click(&mut d, "mixer-8");
    let before = token(&d);
    click(&mut d, "mixer-route-1");
    pause(&mut d);
    assert_eq!(token(&d), before);
    assert!(d.app.status.contains("cycle"), "status={}", d.app.status);
    assert!(d.app.dialog == Dialog::None);
    // Ctrl+Alt+L on Insert 8 selects Mixer inserts routed into 8 (Insert 1).
    d.key(Key::L, Modifiers::COMMAND | Modifiers::ALT);
    d.frame(vec![]);
    assert_eq!(d.app.fl.insert, "1");
    // Dock Left, Dock Right, and Separator via strip right-click menu.
    right_click(&mut d, "mixer-1");
    d.frame(vec![]);
    click(&mut d, "mixer-item-dock");
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-dock-left");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["1"]["dock"], "left");

    right_click(&mut d, "mixer-2");
    d.frame(vec![]);
    click(&mut d, "mixer-item-dock");
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-dock-right");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["2"]["dock"], "right");

    right_click(&mut d, "mixer-3");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-separator");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["3"]["separator"], true);

    // Visual order: Left-docked (1) < Middle (3) < Right-docked (2).
    assert!(at(&d, "mixer-1").x < at(&d, "mixer-3").x);
    assert!(at(&d, "mixer-3").x < at(&d, "mixer-2").x);
}

#[test]
fn multiselect_navigation_alt_solo_lock_channel_routing_and_layout_keys() {
    let mut d = open();
    // Home -> Master, Right -> 1, Down -> 5 (+4), Up -> 1 (-4), Left -> Master.
    click(&mut d, "mixer-4");
    d.key(Key::Home, Modifiers::NONE);
    assert_eq!(d.app.fl.insert, "backing");
    d.key(Key::ArrowRight, Modifiers::NONE);
    assert_eq!(d.app.fl.insert, "1");
    d.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(d.app.fl.insert, "5");
    d.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(d.app.fl.insert, "1");
    d.key(Key::ArrowLeft, Modifiers::NONE);
    assert_eq!(d.app.fl.insert, "backing");
    // Multi-select: Ctrl+click adds inserts; S solos all selected inserts together.
    click(&mut d, "mixer-1");
    ctrl_click(&mut d, "mixer-3");
    let t = token(&d);
    d.key(Key::S, Modifiers::NONE);
    settle(&mut d, &t);
    assert_ne!(score(&d)["tracks"]["1"]["mute"], true);
    assert_ne!(score(&d)["tracks"]["3"]["mute"], true);
    assert_eq!(score(&d)["tracks"]["2"]["mute"], true);
    // Press S again to unsolo.
    let t = token(&d);
    d.key(Key::S, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["2"]["mute"], false);
    // Shift+click mute light locks Insert 2 so soloing Insert 1 keeps Insert 2 unmuted.
    let t = token(&d);
    shift_click(&mut d, "mixer-mute-2");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["2"]["locked"], true);
    click(&mut d, "mixer-1");
    let t = token(&d);
    d.key(Key::S, Modifiers::NONE);
    settle(&mut d, &t);
    assert_ne!(score(&d)["tracks"]["1"]["mute"], true);
    assert_ne!(score(&d)["tracks"]["2"]["mute"], true);
    assert_eq!(score(&d)["tracks"]["3"]["mute"], true);
    let t = token(&d);
    d.key(Key::S, Modifiers::NONE);
    settle(&mut d, &t);
    // Alt+S keeps upstream sources feeding the soloed insert (1 -> 8 -> Master).
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"route_insert","insert":"1","mode":"only","target":"8","gain":1.0}));
    settle(&mut d, &t);
    click(&mut d, "mixer-8");
    let t = token(&d);
    d.key(Key::S, Modifiers::ALT);
    settle(&mut d, &t);
    assert_ne!(score(&d)["tracks"]["8"]["mute"], true);
    assert_ne!(score(&d)["tracks"]["1"]["mute"], true);
    assert_eq!(score(&d)["tracks"]["3"]["mute"], true);
    let t = token(&d);
    d.key(Key::S, Modifiers::ALT);
    settle(&mut d, &t);
    // Ctrl+L routes selected Channel rack channel to current Mixer insert;
    // Alt+L selects the channel routed to the current insert;
    // Ctrl+Shift+L routes channels sequentially starting from current insert.
    d.app.fl.channel = "kick".into();
    click(&mut d, "mixer-10");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(score(&d)["playlist"]["samplers"]["kick"]["track"], "10");
    d.app.fl.channel = "snare".into();
    d.key(Key::L, Modifiers::ALT);
    assert_eq!(d.app.fl.channel, "kick");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND | Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(score(&d)["playlist"]["samplers"]["kick"]["track"], "10");
    assert_eq!(score(&d)["playlist"]["samplers"]["snare"]["track"], "11");
    assert_eq!(score(&d)["playlist"]["samplers"]["hat"]["track"], "12");
    // Ctrl+A selects all visible inserts; Ctrl+Enter hides & shows inspector;
    // Shift+Enter flips compact vs wide strip width.
    d.key(Key::A, Modifiers::COMMAND);
    let compact_dx = at(&d, "mixer-2").x - at(&d, "mixer-1").x;
    d.key(Key::Enter, Modifiers::SHIFT);
    d.frame(vec![]);
    let wide_dx = at(&d, "mixer-2").x - at(&d, "mixer-1").x;
    assert!(
        wide_dx > compact_dx + 8.,
        "compact={compact_dx} wide={wide_dx}"
    );
    d.key(Key::Enter, Modifiers::SHIFT);
    d.frame(vec![]);
    d.key(Key::Enter, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(!shows(&mut d, "Slot 1"));
    d.key(Key::Enter, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(shows(&mut d, "Slot 1"));
}
