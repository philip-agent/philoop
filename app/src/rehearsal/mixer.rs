//! The Mixer's rehearsals through the real Studio frame: FL Studio's
//! strips and track inspector, live rides that save one edit on release,
//! effect slots and their bypass, each heard sample for sample against
//! fresh renders.
use super::pages::{self, at, click, motion::Film, saved, settle, token};
use super::*;

/// The fixture song with the browser collapsed and the Mixer focused.
fn open() -> Desktop {
    let mut d = pages::open();
    d.app.fl.browser.collapsed = true;
    front(&mut d);
    d
}

fn front(d: &mut Desktop) {
    d.app.fl.bottom.height = Some(525.);
    d.app.show_pane(crate::fl::Pane::Mixer);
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

fn effects(d: &Desktop, track: &str) -> Value {
    score(d)["tracks"][track]["effects"].clone()
}

fn shows(d: &mut Desktop, text: &str) -> bool {
    texts(d).iter().any(|t| t == text)
}

/// Holds SQLite's writer lock, so saves wait.
fn lock_writer(d: &Desktop) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(d.workspace()).unwrap();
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

pub(super) fn right_click(d: &mut Desktop, key: &str) {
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

pub(super) fn undo(d: &mut Desktop) {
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

/// Listen to the same passage through the desktop and a fresh reader.
pub(super) fn hear(d: &mut Desktop) -> Vec<[f32; 2]> {
    let expected = d.render(8192);
    play_probe(d);
    let live = d.pull(expected.len());
    compare(&live, &expected);
    d.app.stop();
    d.wait(|s| !s.playing && !s.pending());
    live
}

fn track<'a>(d: &'a Desktop, id: &str) -> &'a philoop::TrackView {
    data(d).view.tracks.iter().find(|t| t.id == id).unwrap()
}

fn choose(d: &mut Desktop, menu: &str, item: &str) {
    pause(d);
    click(d, menu);
    d.frame(vec![]);
    d.frame(vec![]);
    clicks(d, item);
}

fn strip_order(d: &mut Desktop, ids: &[&str]) {
    d.app.pages.probes.clear();
    d.frame(vec![]);
    let mut x = at(d, "mixer-current").x;
    for id in std::iter::once("backing").chain(ids.iter().copied()) {
        let next = at(d, &format!("mixer-{id}")).x;
        assert!(next > x, "{id} at {next} after {x}");
        x = next;
    }
    if !data(d).view.tracks.iter().any(|t| t.folded) {
        assert_eq!(data(d).view.tracks.len(), ids.len());
    }
    for row in &data(d).view.tracks {
        assert_eq!(
            d.app
                .pages
                .probes
                .contains_key(&format!("mixer-{}", row.id)),
            ids.contains(&row.id.as_str()),
            "visibility of {} in {ids:?}",
            row.id
        );
    }
    assert!(!d.app.pages.probes.contains_key("mixer-1"));
}

fn group(d: &mut Desktop, first: &str, second: &str) {
    click(d, &format!("mixer-{first}"));
    ctrl_click(d, &format!("mixer-{second}"));
    let old = token(d);
    d.key(Key::G, Modifiers::COMMAND);
    settle(d, &old);
}

#[test]
fn nested_strips_fold_selection_and_inspector_follow_and_undo_after_reopen() {
    let mut d = open();
    let dry = hear(&mut d);
    group(&mut d, "kick", "hat");
    group(&mut d, "bus-1", "snare");
    let all = [
        "bus-2", "bus-1", "kick", "hat", "snare", "keys", "pad", "bass", "pluck",
    ];
    strip_order(&mut d, &all);
    let top = at(&d, "mixer-bus-2").y;
    let inner = at(&d, "mixer-bus-1").y;
    let member = at(&d, "mixer-kick").y;
    assert!(top < inner && inner < member);
    assert_eq!(at(&d, "mixer-snare").y, inner);
    assert_eq!(at(&d, "mixer-keys").y, top);
    assert_eq!(at(&d, "mixer-pan-kick").y, at(&d, "mixer-pan-keys").y);
    assert!(!d.app.pages.probes.contains_key("mixer-fold-kick"));
    // Dragging an outer bus into its own member would make a loop.
    let old = token(&d);
    let to = at(&d, "mixer-bus-1") - at(&d, "mixer-bus-2");
    drag(&mut d, "mixer-bus-2", to);
    assert!(!d.app.pending());
    assert_eq!(token(&d), old);
    click(&mut d, "mixer-kick");
    clicks(&mut d, "mixer-fold-bus-1");
    let inner_folded = ["bus-2", "bus-1", "snare", "keys", "pad", "bass", "pluck"];
    strip_order(&mut d, &inner_folded);
    assert_eq!(d.app.fl.track, "bus-1");
    assert!(shows(&mut d, "Mixer - Bus 1"));
    assert!(shows(&mut d, "Kick, Hat"));
    assert!(shows(&mut d, "+2"));
    clicks(&mut d, "mixer-fold-bus-2");
    let folded = ["bus-2", "keys", "pad", "bass", "pluck"];
    strip_order(&mut d, &folded);
    assert!(d.app.pages.probes.contains_key("track-keys"));
    assert!(!d.app.pages.probes.contains_key("track-kick"));
    assert_eq!(d.app.fl.track, "bus-2");
    assert!(shows(&mut d, "Bus 1, Snare"));
    assert!(shows(&mut d, "+2")); // Direct members, not all four descendants.
    assert!(!d.app.pages.probes.contains_key("mixer-fold-bus-1"));
    d.key(Key::ArrowRight, Modifiers::NONE);
    assert_eq!(d.app.fl.track, "keys");
    assert!(shows(&mut d, "Mixer - Keys"));
    shift_click(&mut d, "mixer-bus-2");
    assert_eq!(
        d.app.fl.tracks,
        ["keys".to_string(), "bus-2".to_string()].into()
    );
    d.key(Key::A, Modifiers::COMMAND);
    assert_eq!(d.app.fl.tracks, folded.map(str::to_owned).into());
    compare(&hear(&mut d), &dry);
    d.save_song();
    d.app
        .send(json!({"op":"open","path":d.dir.path().join("test.phlp")}));
    d.wait(|a| !a.opening() && !a.bridge.unsettled());
    front(&mut d);
    strip_order(&mut d, &folded);
    assert!(track(&d, "bus-2").folded && track(&d, "bus-1").folded);
    undo(&mut d);
    strip_order(&mut d, &inner_folded);
    clicks(&mut d, "mixer-fold-bus-1");
    strip_order(&mut d, &all);
    undo(&mut d);
    strip_order(&mut d, &inner_folded);
    undo(&mut d);
    strip_order(&mut d, &all);
    // The same fold belongs to the song in both panes.
    clicks(&mut d, "track-fold-bus-2");
    strip_order(&mut d, &folded);
    clicks(&mut d, "mixer-fold-bus-2");
    strip_order(&mut d, &all);
    assert!(d.app.pages.probes.contains_key("track-kick"));
    compare(&hear(&mut d), &dry);
}

#[test]
fn nested_outputs_from_strip_header_drop_and_menu_move_with_the_audio() {
    let mut d = open();
    let before = score(&d).clone();
    let dry = hear(&mut d);
    right_click(&mut d, "mixer-kick");
    choose(&mut d, "mixer-item-add", "mixer-add-bus");
    assert!(!d.app.pages.probes.contains_key("mixer-fold-bus-1"));
    clicks(&mut d, "mixer-mute-bus-1");
    // Drop the strip number onto an empty bus, then add another member via Output.
    let to = at(&d, "mixer-bus-1") - at(&d, "mixer-kick");
    let old = token(&d);
    drag(&mut d, "mixer-kick", to);
    assert_eq!(track(&d, "kick").parent.as_deref(), Some("bus-1"));
    settle(&mut d, &old);
    strip_order(
        &mut d,
        &[
            "snare", "hat", "keys", "pad", "bass", "pluck", "bus-1", "kick",
        ],
    );
    let no_kick = hear(&mut d);
    assert_ne!(no_kick, dry);
    // The final row can still move out of a muted parent and back via Undo.
    let old = token(&d);
    d.key(Key::ArrowRight, Modifiers::ALT);
    settle(&mut d, &old);
    assert_eq!(track(&d, "kick").output, "backing");
    compare(&hear(&mut d), &dry);
    undo(&mut d);
    compare(&hear(&mut d), &no_kick);
    choose(&mut d, "mixer-output-keys", "mixer-route-bus-1");
    strip_order(
        &mut d,
        &[
            "snare", "hat", "pad", "bass", "pluck", "bus-1", "kick", "keys",
        ],
    );
    assert!(at(&d, "mixer-keys").y > at(&d, "mixer-bus-1").y);
    let no_keys = hear(&mut d);
    assert_ne!(no_keys, no_kick);
    right_click(&mut d, "mixer-kick");
    choose(&mut d, "mixer-item-output", "mixer-route-backing");
    strip_order(
        &mut d,
        &[
            "snare", "hat", "pad", "bass", "pluck", "bus-1", "keys", "kick",
        ],
    );
    assert_eq!(track(&d, "kick").output, "backing");
    assert_eq!(at(&d, "mixer-kick").y, at(&d, "mixer-bus-1").y);
    assert_ne!(hear(&mut d), no_keys);
    undo(&mut d);
    compare(&hear(&mut d), &no_keys);
    undo(&mut d);
    compare(&hear(&mut d), &no_kick);
    for _ in 0..3 {
        undo(&mut d);
    }
    assert_eq!(score(&d), &before);
    compare(&hear(&mut d), &dry);
}

#[test]
fn nested_keyboard_moves_count_hidden_rows_and_deleting_a_bus_promotes_its_members() {
    let mut d = open();
    let dry = hear(&mut d);
    group(&mut d, "kick", "snare");
    group(&mut d, "bus-1", "hat");
    let grouped = score(&d).clone();
    clicks(&mut d, "mixer-fold-bus-1");
    // Hat's preceding model row is Snare, even though Snare is hidden.
    click(&mut d, "mixer-hat");
    let old = token(&d);
    d.key(Key::ArrowLeft, Modifiers::ALT);
    settle(&mut d, &old);
    assert_eq!(track(&d, "hat").output, "bus-1");
    assert_eq!(d.app.fl.track, "bus-1");
    strip_order(&mut d, &["bus-2", "bus-1", "keys", "pad", "bass", "pluck"]);
    assert!(shows(&mut d, "+3"));
    clicks(&mut d, "mixer-fold-bus-1");
    strip_order(
        &mut d,
        &[
            "bus-2", "bus-1", "kick", "hat", "snare", "keys", "pad", "bass", "pluck",
        ],
    );
    // Move the whole inner bus out. Its members keep their order.
    let old = token(&d);
    d.key(Key::ArrowRight, Modifiers::ALT);
    settle(&mut d, &old);
    assert_eq!(track(&d, "bus-1").output, "backing");
    assert_eq!(at(&d, "mixer-bus-1").y, at(&d, "mixer-bus-2").y);
    strip_order(
        &mut d,
        &[
            "bus-2", "keys", "bus-1", "kick", "hat", "snare", "pad", "bass", "pluck",
        ],
    );
    compare(&hear(&mut d), &dry);
    undo(&mut d);
    right_click(&mut d, "mixer-bus-1");
    clicks(&mut d, "mixer-item-delete-track");
    strip_order(
        &mut d,
        &[
            "bus-2", "kick", "hat", "snare", "keys", "pad", "bass", "pluck",
        ],
    );
    for id in ["kick", "hat", "snare"] {
        assert_eq!(track(&d, id).output, "bus-2");
        assert_eq!(track(&d, id).depth, 1);
    }
    compare(&hear(&mut d), &dry);
    for _ in 0..4 {
        undo(&mut d);
    }
    assert_eq!(score(&d), &grouped);
}

#[test]
fn master_and_one_strip_per_track_follow_add_move_delete_and_undo() {
    let mut d = open();
    let ids = ["kick", "snare", "hat", "keys", "pad", "bass", "pluck"];
    strip_order(&mut d, &ids);
    click(&mut d, "mixer-backing");
    assert_eq!(d.app.fl.track, "backing");
    d.app.pages.probes.clear();
    assert!(shows(&mut d, "Mixer - Master"));
    assert!(shows(&mut d, "Kick, Snare, Hat, Keys, Pad, Bass, Pluck"));
    assert!(!d.app.pages.probes.contains_key("mixer-add-send"));
    let original = score(&d).clone();
    right_click(&mut d, "mixer-kick");
    choose(&mut d, "mixer-item-add", "mixer-add-audio");
    let mut all = ids.to_vec();
    all.push("audio-1");
    strip_order(&mut d, &all);
    click(&mut d, "mixer-audio-1");
    assert_eq!(track(&d, "audio-1").strip.gain, 1.);
    assert_eq!(track(&d, "audio-1").strip.pan, 0.);
    for key in [Key::ArrowLeft, Key::ArrowRight] {
        let t = token(&d);
        d.key(key, Modifiers::ALT);
        settle(&mut d, &t);
        all.swap(6, 7);
        strip_order(&mut d, &all);
        assert_eq!(d.app.fl.track, "audio-1");
    }
    right_click(&mut d, "mixer-audio-1");
    clicks(&mut d, "mixer-item-delete-track");
    strip_order(&mut d, &ids);
    assert!(!d.app.pages.probes.contains_key("mixer-audio-1"));
    for _ in 0..4 {
        undo(&mut d);
    }
    assert_eq!(score(&d), &original);
}

#[test]
fn mixer_keys_jump_four_strips_and_solo_only_the_current_selection() {
    let mut d = open();
    let original = hear(&mut d);
    click(&mut d, "mixer-kick");
    d.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(d.app.fl.track, "pad");
    d.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(d.app.fl.track, "kick");
    d.key(Key::Home, Modifiers::NONE);
    assert_eq!(d.app.fl.track, "backing");
    d.key(Key::A, Modifiers::COMMAND);
    assert_eq!(d.app.fl.track, "kick");
    assert_eq!(d.app.fl.tracks.len(), 7);
    assert!(!d.app.fl.tracks.contains("backing"));

    let t = token(&d);
    d.key(Key::S, Modifiers::NONE);
    settle(&mut d, &t);
    for track in &data(&d).view.tracks {
        assert_eq!(track.solo, track.id == "kick");
        assert_eq!(track.heard, track.solo);
    }
    assert_ne!(hear(&mut d), original);
    undo(&mut d);
    compare(&hear(&mut d), &original);
}

#[test]
fn mixer_navigation_layout_and_separator_follow_the_selected_track() {
    let mut d = open();
    click(&mut d, "mixer-kick");
    let compact = at(&d, "mixer-snare").x - at(&d, "mixer-kick").x;
    d.key(Key::ArrowRight, Modifiers::NONE);
    assert_eq!(d.app.fl.track, "snare");
    assert!(shows(&mut d, "Mixer - Snare"));
    d.key(Key::Enter, Modifiers::SHIFT);
    d.frame(vec![]);
    let wide = at(&d, "mixer-snare").x - at(&d, "mixer-kick").x;
    assert!(wide > compact);
    d.key(Key::Enter, Modifiers::COMMAND);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("mixer-input"));
    d.key(Key::Enter, Modifiers::COMMAND);
    assert!(shows(&mut d, "Sends"));
    right_click(&mut d, "mixer-snare");
    clicks(&mut d, "mixer-item-separator");
    assert!(track(&d, "snare").separator);
    assert!(at(&d, "mixer-snare").x - at(&d, "mixer-kick").x > wide);
    undo(&mut d);
    assert!(!track(&d, "snare").separator);
    assert_eq!(at(&d, "mixer-snare").x - at(&d, "mixer-kick").x, wide);
}

#[test]
fn group_selected_tracks_and_route_buses_without_feedback() {
    let mut d = open();
    let before = score(&d).clone();
    let sound = hear(&mut d);
    click(&mut d, "mixer-kick");
    shift_click(&mut d, "mixer-hat");
    ctrl_click(&mut d, "mixer-snare");
    assert_eq!(
        d.app.fl.tracks,
        ["kick".to_string(), "hat".to_string()].into()
    );
    let t = token(&d);
    d.key(Key::G, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.tracks[0].id, "bus-1");
    assert_eq!(track(&d, "bus-1").strip.inputs, ["kick", "hat"]);
    assert_eq!(track(&d, "snare").output, "backing");
    compare(&hear(&mut d), &sound);
    choose(&mut d, "mixer-output-bus-1", "mixer-route-new");
    assert_eq!(track(&d, "bus-1").output, "bus-2");
    click(&mut d, "mixer-snare");
    choose(&mut d, "mixer-output", "mixer-route-bus-1");
    assert_eq!(track(&d, "bus-1").strip.inputs, ["kick", "hat", "snare"]);
    compare(&hear(&mut d), &sound);
    click(&mut d, "mixer-bus-2");
    // Both the output and send selectors disable self and upstream targets.
    let t = token(&d);
    for menu in ["mixer-output", "mixer-add-send"] {
        click(&mut d, menu);
        d.frame(vec![]);
        d.frame(vec![]);
        for target in ["bus-1", "bus-2"] {
            click(&mut d, &format!("mixer-route-{target}"));
            assert_eq!(token(&d), t);
            assert!(!d.app.pending());
        }
        d.key(Key::Escape, Modifiers::NONE);
    }
    choose(&mut d, "mixer-output-snare", "mixer-route-backing");
    assert_eq!(track(&d, "snare").output, "backing");
    for _ in 0..4 {
        undo(&mut d);
    }
    assert_eq!(score(&d), &before);
}

#[test]
fn post_and_pre_sends_follow_mute_solo_and_undo() {
    let mut d = open();
    let before = score(&d).clone();
    let original = hear(&mut d);
    choose(&mut d, "mixer-output-kick", "mixer-route-new");
    assert_eq!(track(&d, "kick").output, "bus-1");
    click(&mut d, "mixer-kick");
    let t = token(&d);
    click(&mut d, "mixer-add-send");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "mixer-route-new");
    d.wait(|a| data_of(a).score["tracks"]["kick"]["sends"]["bus-2"] == 1.);
    settle(&mut d, &t);
    let send = &track(&d, "kick").sends[0];
    assert_eq!(send.gain, 1.);
    assert!(!send.pre);
    assert_eq!(track(&d, "bus-2").strip.inputs, ["kick"]);
    assert_eq!(track(&d, "bus-2").members, 0);
    assert!(!d.app.pages.probes.contains_key("mixer-fold-bus-2"));
    let doubled = hear(&mut d);
    assert!(doubled != original);
    play_probe(&mut d);
    compare(&d.pull(128), &doubled[..128]);
    let t = token(&d);
    let a = at(&d, "mixer-send-bus-2");
    d.motion(a);
    d.button(a, true);
    let b = a + vec2(0., 38.);
    d.motion(b);
    assert_eq!(
        d.app.gesture.as_ref().unwrap().1["edits"][0]["path"],
        json!(["tracks", "kick", "sends", "bus-2"])
    );
    let held = d.pull(2048);
    assert_eq!(token(&d), t);
    d.button(b, false);
    settle(&mut d, &t);
    assert!((0.01..1.).contains(&track(&d, "kick").sends[0].gain));
    // Beyond the real-time smoothing ramp the held level already sounds
    // like the saved send, and releasing it keeps playback in sync.
    let committed = d.render(4096);
    compare(&held[128..], &committed[256..2176]);
    compare(&d.pull(1920), &committed[2176..]);
    d.app.stop();
    let post = hear(&mut d);
    assert!(post != doubled);
    clicks(&mut d, "mixer-pre-bus-2");
    assert!(track(&d, "kick").sends[0].pre);
    let pre = hear(&mut d);
    assert!(pre != post);
    clicks(&mut d, "mixer-solo-kick");
    for id in ["kick", "bus-1", "bus-2"] {
        assert!(track(&d, id).heard);
    }
    assert!(!track(&d, "hat").heard);
    let solo = hear(&mut d);
    assert!(solo != pre && solo.iter().flatten().any(|s| s.abs() > 0.01));
    // The extra post-fader copy at unity isolated the dry kick. With
    // only Kick soloed we hear that path plus the return before its fader.
    let kick = track(&d, "kick");
    let factor = (1. + kick.sends[0].gain / kick.strip.gain) as f32;
    let paths: Vec<_> = doubled
        .iter()
        .zip(&original)
        .map(|(a, b)| std::array::from_fn(|i| (a[i] - b[i]) * factor))
        .collect();
    compare(&solo, &paths);
    clicks(&mut d, "mixer-mute-kick");
    assert!(hear(&mut d).iter().flatten().all(|s| *s == 0.));
    undo(&mut d);
    compare(&hear(&mut d), &solo);
    let t = token(&d);
    ctrl_click(&mut d, "mixer-solo-hat");
    settle(&mut d, &t);
    assert!(track(&d, "hat").solo && track(&d, "kick").solo);
    assert!(hear(&mut d) != solo);
    let t = token(&d);
    ctrl_click(&mut d, "mixer-solo-kick");
    settle(&mut d, &t);
    assert!(track(&d, "hat").solo && !track(&d, "kick").solo);
    let t = token(&d);
    right_click(&mut d, "mixer-mute-kick");
    settle(&mut d, &t);
    assert!(!track(&d, "hat").solo && track(&d, "kick").solo);
    compare(&hear(&mut d), &solo);
    click(&mut d, "mixer-kick");
    clicks(&mut d, "mixer-remove-bus-2");
    assert!(track(&d, "kick").sends.is_empty());
    assert!(hear(&mut d) != solo);
    choose(&mut d, "mixer-add-send", "mixer-route-bus-2");
    assert!(!track(&d, "kick").sends[0].pre);
    for _ in 0..11 {
        undo(&mut d);
    }
    assert_eq!(score(&d), &before);
    compare(&hear(&mut d), &original);
}

#[test]
fn master_fx_and_eq_are_audible_and_undoable() {
    let mut d = open();
    let before = score(&d).clone();
    let dry = hear(&mut d);
    click(&mut d, "mixer-backing");
    let t = token(&d);
    slot_menu(&mut d, 1, "lowpass");
    settle(&mut d, &t);
    assert_eq!(data(&d).view.master.slots.len(), 25);
    assert_eq!(effects(&d, "backing"), json!(["lowpass"]));
    let wet = hear(&mut d);
    assert!(wet != dry);
    let t = token(&d);
    drag(&mut d, "mixer-eq-db-0", vec2(0., -15.));
    settle(&mut d, &t);
    assert!(data(&d).view.master.eq[0].db > 1.);
    assert!(hear(&mut d) != wet);
    undo(&mut d);
    compare(&hear(&mut d), &wet);
    undo(&mut d);
    assert_eq!(score(&d), &before);
    compare(&hear(&mut d), &dry);
}

#[test]
fn a_strip_mutes_pans_and_renames_with_one_edit_each() {
    let mut d = open();
    let before = score(&d)["tracks"].clone();
    let original = d.reference();
    clicks(&mut d, "mixer-mute-snare");
    assert!(track(&d, "snare").strip.mute);

    // The pan knob turns right as it is dragged up: one edit on release.
    let t = token(&d);
    drag(&mut d, "mixer-pan-kick", vec2(0., -40.));
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["kick"]["pan"].as_f64().unwrap() > 0.3);
    // Rename from the strip's right-click menu. Enter keeps the name.
    right_click(&mut d, "mixer-pad");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-rename");
    d.frame(vec![]);
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![Input::Text("Pads".into())]);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["pad"]["name"], "Pads");
    assert!(shows(&mut d, "Pads"));
    // Esc keeps the old one.
    pause(&mut d);
    let t = token(&d);
    right_click(&mut d, "mixer-pad");
    d.frame(vec![]);
    click(&mut d, "mixer-item-rename");
    d.frame(vec![]);
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![Input::Text("Other".into())]);
    d.key(Key::Escape, Modifiers::NONE);
    pause(&mut d);
    assert_eq!(token(&d), t);
    assert_eq!(score(&d)["tracks"]["pad"]["name"], "Pads");
    // Each gesture was one edit.
    for _ in 0..3 {
        undo(&mut d);
    }
    assert_eq!(score(&d)["tracks"], before);
    assert!(d.reference() == original);
}

#[test]
fn effect_slots_choose_delete_move_and_bypass_like_fl_studio() {
    let mut d = open();
    let path = d.workspace();
    let saved_score = || philoop::snapshot(&path, None).unwrap()["score"].clone();
    let before = saved_score();
    let original = d.reference();
    click(&mut d, "mixer-keys");
    // An empty slot's ▸ chooses an effect, which goes in the next slot.
    for (slot, kind) in [(2, "gain"), (3, "lowpass")] {
        let t = token(&d);
        slot_menu(&mut d, slot, kind);
        settle(&mut d, &t);
    }
    assert_eq!(effects(&d, "keys"), json!(["colour", "gain", "lowpass"]));
    assert!(shows(&mut d, "lowpass"));
    // The light bypasses Colour, which keeps its slot.
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-1");
    assert_eq!(effects(&d, "keys"), json!(["gain", "lowpass"]));
    assert_eq!(
        score(&d)["playlist"]["bypassed"],
        json!({"colour":["keys",0]})
    );
    assert!(shows(&mut d, "colour"));
    // Move up and Move down step past a bypassed effect too.
    let t = token(&d);
    slot_menu(&mut d, 3, "up");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "keys"), json!(["lowpass", "gain"]));
    let t = token(&d);
    slot_menu(&mut d, 1, "down");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "keys"), json!(["lowpass", "gain"]));
    assert_eq!(
        score(&d)["playlist"]["bypassed"],
        json!({"colour":["keys",1]})
    );
    // Lit again, Colour plays from slot 2.
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-2");
    assert_eq!(effects(&d, "keys"), json!(["lowpass", "colour", "gain"]));
    assert!(score(&d)["playlist"].get("bypassed").is_none());
    // Delete takes an effect out of its slot and the song, bypassed too.
    let t = token(&d);
    slot_menu(&mut d, 3, "delete");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "keys"), json!(["lowpass", "colour"]));
    assert!(score(&d)["effects"].get("gain").is_none());
    pause(&mut d);
    clicks(&mut d, "mixer-slot-light-1");
    let t = token(&d);
    slot_menu(&mut d, 1, "delete");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "keys"), json!(["colour"]));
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
    let a = at(&d, "mixer-fader-keys");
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
        assert_eq!(score(&d)["tracks"]["keys"]["gain"], fixture::fader(0.9));
    }
    // A drag let go away from where it began saves once, and the cap
    // stays where the pointer left it.
    d.motion(a);
    d.button(a, true);
    d.motion(b);
    d.button(b, false);
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["keys"]["gain"].as_f64().unwrap() < 0.5);
    assert!((at(&d, "mixer-fader-keys").y - b.y).abs() < 0.5);
}

#[test]
fn late_ride_under_writer_lock() {
    let mut film = Film("ride", 0);
    let mut d = open();
    let original = d.reference();
    let before = token(&d);
    let a = at(&d, "mixer-fader-kick");
    let start = 672000;
    // Like a DAW, the range starts at once at its left edge, as a fresh
    // session plays it.
    let fresh = d.looped([start, start + 8192], 8192);
    d.app
        .send(json!({"op":"play","visits":[[start,start+8192]],"repeat":true}));
    let lock = lock_writer(&d);
    compare(&d.pull(128), &fresh[..128]);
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
        let reference = &fresh[(at - start) as usize..][..512];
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
    compare(&d.pull(256), &fresh[(at - start) as usize..][..256]);
    film.snap(
        &mut d,
        "Esc restores the saved level while the writer is still blocked.",
    );
    assert_eq!(token(&d), before);
    pause(&mut d);
    drag(&mut d, "mixer-fader-kick", vec2(0., 30.));
    assert_eq!(token(&d), before);
    drop(lock);
    settle(&mut d, &before);
    film.snap(&mut d, "Another ride released and saved once.");
    assert_eq!(token(&d).rsplit('.').next(), Some("1"));
    let after = d.reference();
    assert!(original != after);
    // Its one edit undoes and redoes across a reopen after saving.
    d.save_song();
    for (op, expected) in [("undo", &original), ("redo", &after)] {
        let current = token(&d);
        d.app
            .send(json!({"op":"open","path":d.dir.path().join("test.phlp")}));
        d.wait(|s| !s.opening() && !s.bridge.unsettled());
        d.app.send(json!({"op":op}));
        settle(&mut d, &current);
        assert!(&d.reference() == expected);
        d.save_song();
    }
}

#[test]
fn pending_rides_hold_across_confirmations() {
    for first in ["mixer-fader-kick", "mixer-fader-backing"] {
        let mut d = open();
        let lock = lock_writer(&d);
        drag(&mut d, first, vec2(0., 30.));
        let gain = score(&d)["tracks"]["kick"]["gain"].clone();
        d.app
            .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
        settle_loop(&mut d, 4096);
        let prior = d.pull(4096);
        let a = at(&d, "mixer-fader-kick");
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
        assert_eq!(score(&d)["tracks"]["kick"]["gain"], gain);
        assert!(token(&d).ends_with(".1"));
    }
}

#[test]
fn pending_rides_rejected_while_held() {
    let mut d = open();
    d.app
        .send(json!({"op":"play","visits":[[672000,676096]],"repeat":true}));
    settle_loop(&mut d, 4096);
    let reference = d.pull(4096);
    let db = rusqlite::Connection::open(d.workspace()).unwrap();
    db.execute_batch("CREATE TRIGGER fail_write BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'synthetic rejection'); END; BEGIN IMMEDIATE").unwrap();
    drag(&mut d, "mixer-fader-kick", vec2(0., 30.));
    let a = at(&d, "mixer-fader-kick");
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
        let path = d.workspace();
        let v = philoop_music::project_with_registry(
            &path,
            json!({"op":"preview","expected":token(&d),"start":672000,"stop":676096,
                "targets":["score/stem/kick","score/stem/backing"]}),
            philoop_music::Registry::default(),
        )
        .unwrap();
        // The Kick's track before its fader.
        let kick: Vec<[f32; 2]> =
            serde_json::from_value(v["targets"]["score/stem/kick"].clone()).unwrap();
        let range = Some([672000, 676096]);
        d.app.set_range(range);
        d.app.repeat = true;
        d.space();
        d.wait(|a| a.playing);
        // The kick sounds the same in every pass. Once the Colour filter
        // on Keys' track settles, the rest of the mix repeats as well.
        settle_loop(&mut d, 4096);
        let settled = d.pull(4096);
        let gain = score(&d)["tracks"]["kick"]["gain"].as_f64().unwrap() as f32;
        let lock = lock_writer(&d);
        if pending {
            drag(&mut d, "mixer-fader-kick", vec2(0., 30.));
        }
        d.pull(128);
        let to = score(&d)["tracks"]["kick"]["gain"].as_f64().unwrap() as f32;
        let a = at(&d, "mixer-fader-kick");
        d.motion(a);
        d.button(a, true);
        d.motion(a + vec2(0., -25.));
        let from = d.app.gesture.as_ref().unwrap().1["edits"][0]["value"]
            .as_f64()
            .unwrap() as f32;
        assert!(from > to + 0.05);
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
    click(&mut d, "mixer-keys");
    let lock = lock_writer(&d);
    // Each click and drag shows at once while its save waits.
    click(&mut d, "mixer-mute-backing");
    assert_eq!(score(&d)["tracks"]["backing"]["mute"], true);
    click(&mut d, "mixer-mute-backing");
    assert!(!data(&d).view.master.mute);
    drag(&mut d, "mixer-fader-backing", vec2(0., 16.));
    let gain = score(&d)["tracks"]["backing"]["gain"].clone();
    assert!(gain.as_f64().unwrap() < 1.);
    // Keys' pan turns live, and stays held while the saves land.
    let a = at(&d, "mixer-pan-keys");
    d.motion(a);
    d.button(a, true);
    let mut levels = std::collections::BTreeSet::new();
    for dy in [8., 14., 22., 36., 49.] {
        d.motion(a - vec2(0., dy));
        let held = &d.app.gesture.as_ref().unwrap().1["edits"][0];
        assert_eq!(held["path"], json!(["tracks", "keys", "pan"]));
        levels.insert(held["value"].to_string());
    }
    assert!(levels.len() >= 4, "Rendered pans {levels:?}");
    assert_eq!(track(&d, "keys").strip.pan, 0.);
    let old = token(&d);
    drop(lock);
    settle(&mut d, &old);
    assert!(d.app.gesture.is_some());
    let to = a - vec2(0., 65.);
    d.motion(to);
    d.button(to, false);
    d.frame(vec![]);
    let pan = score(&d)["tracks"]["keys"]["pan"].clone();
    assert!(pan.as_f64().unwrap() > 0.5);
    // The slots: bypass and reconnect Colour, then two gain stages.
    pause(&mut d);
    click(&mut d, "mixer-slot-light-1");
    assert_eq!(effects(&d, "keys"), json!([]));
    pause(&mut d);
    click(&mut d, "mixer-slot-light-1");
    slot_menu(&mut d, 2, "gain");
    d.wait(|a| {
        !a.pending()
            && data_of(a).score["tracks"]["keys"]["effects"]
                .as_array()
                .map_or(0, Vec::len)
                == 2
    });
    slot_menu(&mut d, 3, "gain");
    d.wait(|a| {
        !a.pending()
            && data_of(a).score["tracks"]["keys"]["effects"]
                .as_array()
                .map_or(0, Vec::len)
                == 3
    });
    let chain = effects(&d, "keys");
    d.space();
    saved(&mut d);
    d.wait(|s| {
        s.playing && s.control.as_ref().unwrap().received == s.control.as_ref().unwrap().sent
    });
    assert_eq!(effects(&d, "keys"), chain);
    assert_eq!(score(&d)["tracks"]["backing"]["gain"], gain);
    assert_eq!(score(&d)["tracks"]["keys"]["pan"], pan);
    compare(&d.pull(12000), &d.reference()[..12000]);
    d.space();
    for count in [2, 1, 0, 1] {
        d.key(Key::Z, Modifiers::COMMAND);
        saved(&mut d);
        assert_eq!(effects(&d, "keys").as_array().unwrap().len(), count);
    }
    d.key(Key::Z, Modifiers::COMMAND);
    saved(&mut d);
    assert_eq!(track(&d, "keys").strip.pan, 0.);
    assert_eq!(score(&d)["tracks"]["backing"]["gain"], gain);
}

fn data_of(a: &Studio) -> &bridge::Pages {
    a.song.as_ref().unwrap().pages.as_ref().unwrap()
}

#[test]
fn gain_stage_matches_the_track_width() {
    let mut d = open();
    // A mono recording alone on a new audio track.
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
        .fl_edit_later(json!({"op":"import","path":path,"start":0}));
    settle(&mut d, &t);
    let original = d.reference();
    // Playlist tracks sum in stereo before effects. Even the mono recording
    // enters both sides of the first gain stage and stays stereo at the next.
    for (track, slot) in [("keys", 2), ("mono", 1), ("mono", 2)] {
        click(&mut d, &format!("mixer-{track}"));
        assert!(shows(&mut d, if track == "mono" { "Mono" } else { "Keys" }));
        let t = token(&d);
        slot_menu(&mut d, slot, "gain");
        settle(&mut d, &t);
        let chain = effects(&d, track);
        let id = chain.as_array().unwrap().last().unwrap().as_str().unwrap();
        let graph = &score(&d)["effects"][id]["graph"];
        assert_eq!(graph["outputs"].as_array().unwrap().len(), 2);
        assert_eq!(graph["nodes"]["left"]["channel"], 0);
        assert_eq!(graph["nodes"]["right"]["channel"], 1);
        assert_eq!(graph["nodes"]["Gain"]["value"], 1.);
        assert!(d.reference() == original);
    }
}

#[test]
fn patch_moves_and_automation_keep_the_running_mix() {
    let mut d = open();
    click(&mut d, "mixer-keys");
    d.space();
    d.wait(|s| s.playing);
    let epoch = d.status()["epoch"].clone();
    let first = d.reference();
    compare(&d.pull(256), &first[..256]);
    // A gain stage at unity joins Keys' chain while it plays.
    let previous = token(&d);
    slot_menu(&mut d, 2, "gain");
    settle(&mut d, &previous);
    assert_eq!(epoch, d.status()["epoch"]);
    compare(&d.pull(1024), &first[256..1280]);
    let chain = effects(&d, "keys");
    assert_eq!(chain[0], "colour");
    // Colour's light, off and on twice while the writer waits.
    let prior = token(&d);
    let db = lock_writer(&d);
    for _ in 0..2 {
        pause(&mut d);
        click(&mut d, "mixer-slot-light-1");
        pause(&mut d);
        click(&mut d, "mixer-slot-light-1");
        assert_eq!(effects(&d, "keys"), chain);
    }
    drop(db);
    settle(&mut d, &prior);
    assert_eq!(effects(&d, "keys"), chain);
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
/// A recording imported onto its own audio track. A pulse at frames 64 to
/// 96, or a steady tone, through Probe's strip.
fn signal(pulse: bool) -> (Desktop, Vec<[f32; 2]>) {
    let dir = tempfile::tempdir().unwrap();
    let mut desk = philoop::Desk::default();
    desk.request(
        &json!({"op":"new","path":dir.path().join("test.phlp"),"playlist":true,"bpm":120}),
        false,
    )
    .unwrap();
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":dir.path().join("test.phlp")}),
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
        .fl_edit_later(json!({"op":"import","path":wav,"start":0}));
    settle(&mut d, &t);
    compare(&d.reference()[..x.len()], &x);
    front(&mut d);
    click(&mut d, "mixer-probe");
    (d, x)
}

/// An echo, 512 frames with feedback 0.5, then a gain of 0.5 in Probe's slots 1 and 2.
fn rack(d: &mut Desktop) {
    let delay = json!({"op":"patch","graph":{"nodes":{"L":{"op":"input","channel":0},"R":{"op":"input","channel":1},"Left":{"op":"delay","input":"L","frames":512,"feedback":0.5},"Right":{"op":"delay","input":"R","frames":512,"feedback":0.5}},"outputs":["Left","Right"]}});
    let amp = json!({"op":"patch","graph":{"nodes":{"L":{"op":"input","channel":0},"R":{"op":"input","channel":1},"Gain":{"op":"control","value":0.5},"Left":{"op":"mul","a":"L","b":"Gain"},"Right":{"op":"mul","a":"R","b":"Gain"}},"outputs":["Left","Right"]}});
    let t = token(d);
    d.app.fl_edit(json!({"op":"arrange","edits":[
        {"path":["effects","echo"],"value":delay},
        {"path":["effects","amp"],"value":amp},
        {"path":["tracks","probe","effects"],"value":["echo","amp"]}
    ]}));
    settle(d, &t);
    assert!(shows(d, "echo") && shows(d, "amp"));
}

fn play_probe(d: &mut Desktop) -> Value {
    d.space();
    d.wait(|s| s.playing);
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
    assert_eq!(effects(&d, "probe"), json!(["amp", "echo"]));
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
    d.wait(|s| s.playing);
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
    let path = d.workspace();
    let mut desk = philoop::Desk::default();
    let opened = desk
        .request(&json!({"op":"open","path":path}), false)
        .unwrap();
    let token = &opened["token"];
    let wet = d.reference();
    assert!(wet[4096..8192].iter().flatten().any(|x| x.abs() > 0.00001));
    compare(&racked((0..8192).map(|i| (x[i], true))), &wet[..8192]);
    // Like a DAW, the first pass starts at once at frame 4096 with a fresh
    // echo. Each pass continues the echo of the one before. A cancelled
    // audition leaves the echo and its history in place.
    let x = &x;
    let pass = || (4096..8192).map(move |i| (x[i], true));
    let looped = racked(pass().chain(pass()).chain(pass()).chain(pass()));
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
    compare(&pull(&mut desk, token, 4096), &looped[..4096]);
    compare(&pull(&mut desk, token, 2791), &looped[4096..6887]);
    for action in ["cancel", "commit"] {
        // The agent auditions Probe without its echo, privately.
        desk.request(&json!({"op":"audition","gesture":action,"token":token,"edits":[{"path":["tracks","probe","effects"],"value":["amp"]}]}),false).unwrap();
        assert_eq!(philoop::snapshot(&path, None).unwrap()["token"], *token);
        let result = desk
            .request(&json!({"op":action,"gesture":action,"token":token}), false)
            .unwrap();
        if action == "cancel" {
            compare(&pull(&mut desk, token, 1305), &looped[6887..8192]);
            compare(&pull(&mut desk, token, 4096), &looped[8192..12288]);
            compare(&pull(&mut desk, token, 2791), &looped[12288..15079]);
        } else {
            let saved = &result["token"];
            assert_ne!(saved, token);
            let dry = philoop_music::render(
                &path,
                saved.as_str().unwrap(),
                4096,
                8192,
                philoop_music::Registry::default(),
            )
            .unwrap();
            assert_ne!(dry, wet[4096..8192]);
            compare(&pull(&mut desk, saved, 1305), &dry[2791..]);
            compare(&pull(&mut desk, saved, 4096), &dry);
            // The musician's Mixer follows: the echo is bypassed in its
            // slot, and its light brings it back there.
            d.wait(|a| a.song.as_ref().unwrap().token == *saved && !a.reloading);
            d.frame(vec![]);
            assert_eq!(effects(&d, "probe"), json!(["amp"]));
            assert_eq!(
                score(&d)["playlist"]["bypassed"],
                json!({"echo":["probe",0]})
            );
            assert!(shows(&mut d, "echo") && shows(&mut d, "Slot 3"));
            clicks(&mut d, "mixer-slot-light-1");
            assert_eq!(effects(&d, "probe"), json!(["echo", "amp"]));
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
        compare(&racked((0..8192).map(|i| (x[i], true))), &full[..8192]);
        // Like a DAW, the first pass starts at once at frame 4096 with a
        // fresh echo, and each pass continues the echo of the one before.
        let x = &x;
        let pass = || (4096..8192).map(move |i| (x[i], true));
        let looped = racked(pass().chain(pass()).chain(pass()));
        compare(&d.pull(4096), &looped[..4096]);
        compare(&d.pull(2791), &looped[4096..6887]);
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
                &looped[6887..8192]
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
                &looped[8192..]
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
        effects(&d, "probe")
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
    d.pull(128);
    // Two rides of the Kick's fader, the second held while the first
    // waits for the writer.
    let lock = lock_writer(&d);
    drag(&mut d, "mixer-fader-kick", vec2(0., 30.));
    let first = score(&d)["tracks"]["kick"]["gain"].as_f64().unwrap();
    d.pull(128);
    pause(&mut d);
    let a = at(&d, "mixer-fader-kick");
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
    let second = score(&d)["tracks"]["kick"]["gain"].as_f64().unwrap();
    assert!(second > first);
    assert!(token(&d).ends_with(".2"));
    // Each is its own edit, undone in turn after saving and reopening.
    d.save_song();
    for expected in [first, fixture::fader(0.76)] {
        let old = token(&d);
        d.app
            .send(json!({"op":"open","path":d.dir.path().join("test.phlp")}));
        d.wait(|s| !s.opening() && !s.bridge.unsettled());
        d.app.send(json!({"op":"undo"}));
        settle(&mut d, &old);
        let actual = score(&d)["tracks"]["kick"]["gain"].as_f64().unwrap();
        eprintln!("reopened undo gain {actual}");
        assert_eq!(actual, expected);
        d.save_song();
    }
}

#[test]
fn film_the_mixer() {
    // A still of the Mixer in front with the fixture song playing, its
    // meters up, for review with PHILOOP_TRACE_DIR.
    let mut d = open();
    click(&mut d, "mixer-keys");
    d.space();
    d.wait(|s| s.playing);
    d.pull(4800);
    d.wait(|a| a.fl_level_track("keys")[0] > 0.01 && a.fl_level_track("kick")[0] > 0.01);
    assert!(d.app.fl_level_track("backing")[0] > 0.01);
    d.frame(vec![Input::PointerGone]);
    Film("fl-mixer", 0).snap(&mut d, "");
    d.space();
}

#[test]
fn current_column_shows_3db_scale_and_follows_selected_track() {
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
    // Hovering the C meter names whichever track is selected.
    click(&mut d, "mixer-kick");
    d.motion(at(&d, "mixer-meter-current"));
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t.starts_with("Current (Kick) - ")));
    click(&mut d, "mixer-keys");
    d.motion(at(&d, "mixer-meter-current"));
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t.starts_with("Current (Keys) - ")));
    // Live audio drives the currently selected track's meter.
    d.space();
    d.wait(|s| s.playing);
    d.pull(4800);
    d.wait(|a| a.fl_level_track("keys")[0] > 0.01);
    d.space();
}

#[test]
fn fixed_25_fx_slots_replace_mix_knob_shift_wheel_and_shortcuts() {
    let mut d = open();
    let before = score(&d).clone();
    click(&mut d, "mixer-keys");
    // Place Gain into exact fixed Slot 5, leaving Slots 2..4 empty.
    let t = token(&d);
    slot_menu(&mut d, 5, "gain");
    settle(&mut d, &t);
    assert_eq!(effects(&d, "keys"), json!(["colour", "gain"]));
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
    assert_eq!(effects(&d, "keys"), json!(["colour", "lowpass"]));
    assert_eq!(score(&d)["playlist"]["fx"]["lowpass"]["slot"], 4);
    assert!(score(&d)["effects"].get("gain").is_none());
    // One undo puts Gain back in Slot 5; redo puts Lowpass back.
    undo(&mut d);
    assert_eq!(effects(&d, "keys"), json!(["colour", "gain"]));
    redo(&mut d);
    assert_eq!(effects(&d, "keys"), json!(["colour", "lowpass"]));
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
    assert_eq!(effects(&d, "keys"), json!(["lowpass"]));
    let t = token(&d);
    d.key(Key::Num1, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(effects(&d, "keys"), json!(["colour", "lowpass"]));
    // `Ctrl+1` solos Slot 1 (bypasses Slot 4).
    let t = token(&d);
    d.key(Key::Num1, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(effects(&d, "keys"), json!(["colour"]));
    assert_eq!(score(&d)["playlist"]["bypassed"]["lowpass"][0], "keys");
    // `Ctrl+\`` enables all occupied slots 1..10 in one edit.
    let t = token(&d);
    d.key(Key::Backtick, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(effects(&d, "keys"), json!(["colour", "lowpass"]));
    assert!(score(&d)["playlist"].get("bypassed").is_none());
    for _ in 0..8 {
        undo(&mut d);
    }
    assert_eq!(score(&d), &before);
}

#[test]
fn track_eq_and_strip_dsp_controls_are_audible_and_resettable() {
    let mut d = open();
    let before = score(&d).clone();
    let original = d.reference();
    click(&mut d, "mixer-keys");
    // 3-band Track EQ: boost Low dB, sweep Mid Hz, adjust High width.
    let t = token(&d);
    drag(&mut d, "mixer-eq-db-0", vec2(0., -18.));
    settle(&mut d, &t);
    let eq0 = score(&d)["tracks"]["keys"]["eq"][0]["db"].as_f64().unwrap();
    assert!(eq0 > 2.0, "eq0={eq0}");
    let t = token(&d);
    drag(&mut d, "mixer-eq-hz-1", vec2(0., -30.));
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["keys"]["eq"][1]["hz"].as_f64().unwrap() > 1600.0);
    let t = token(&d);
    drag(&mut d, "mixer-eq-width-2", vec2(0., -40.));
    settle(&mut d, &t);
    assert!(
        score(&d)["tracks"]["keys"]["eq"][2]["width"]
            .as_f64()
            .unwrap()
            > philoop_music::playlist::DEFAULT_EQ_WIDTH + 0.05
    );
    assert!(d.reference() != original);
    // Right-click EQ curve -> Reset EQ.
    right_click(&mut d, "mixer-eq-curve");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-reset-eq");
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["keys"].get("eq").is_none());
    // Strip DSP controls: stereo separation, reverse polarity, swap L/R,
    // master FX enable lightbulb, and track delay samples.
    let t = token(&d);
    drag(&mut d, "mixer-sep-keys", vec2(0., -45.));
    settle(&mut d, &t);
    assert!(score(&d)["tracks"]["keys"]["stereo_sep"].as_f64().unwrap() > 0.2);
    clicks(&mut d, "mixer-invert-keys");
    assert_eq!(score(&d)["tracks"]["keys"]["invert_phase"], true);
    clicks(&mut d, "mixer-swap-keys");
    assert_eq!(score(&d)["tracks"]["keys"]["swap_stereo"], true);
    clicks(&mut d, "mixer-fx-enable-keys");
    assert_eq!(score(&d)["tracks"]["keys"]["fx_enabled"], false);
    // Delay menu: 10 ms = 480 samples at 48 kHz.
    click(&mut d, "mixer-delay-keys");
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-delay-10ms");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["keys"]["delay_samples"], 480);
    // Live monitor output matches a fresh reference render sample for sample.
    let reference = d.reference();
    assert!(reference != original);
    d.space();
    d.wait(|s| s.playing);
    compare(&d.pull(4800), &reference[..4800]);
    d.space();
    // Reset track to default from strip right-click menu.
    right_click(&mut d, "mixer-keys");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "mixer-item-reset");
    settle(&mut d, &t);
    let row = &score(&d)["tracks"]["keys"];
    assert!(row.get("stereo_sep").is_none());
    assert!(row.get("invert_phase").is_none());
    assert!(row.get("swap_stereo").is_none());
    assert!(row.get("delay_samples").is_none());
    assert!(row.get("effects").is_none());
    for _ in 0..10 {
        undo(&mut d);
    }
    assert_eq!(score(&d), &before);
    compare(&hear(&mut d), &original[..8192]);
}

#[test]
fn exclusive_solo_toggles_off_from_button_right_click_and_key() {
    let mut d = open();
    let original = d.reference();

    // 1. Exclusive click on S solos Snare; clicking S again turns solo off.
    let t = token(&d);
    click(&mut d, "mixer-solo-snare");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["snare"]["solo"], true);
    let t = token(&d);
    click(&mut d, "mixer-solo-snare");
    settle(&mut d, &t);
    assert!(
        data(&d).view.tracks.iter().all(|r| !r.solo && r.heard),
        "second click on Mixer S should unsolo"
    );
    compare(&hear(&mut d), &original[..8192]);

    // 2. Right-click on mute light solos exclusively; second right-click unsolos.
    let t = token(&d);
    right_click(&mut d, "mixer-mute-snare");
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["snare"]["solo"], true);
    let t = token(&d);
    right_click(&mut d, "mixer-mute-snare");
    settle(&mut d, &t);
    assert!(
        data(&d).view.tracks.iter().all(|r| !r.solo && r.heard),
        "second right-click on Mixer mute light should unsolo"
    );

    // 3. Pressing S key on selected track solos exclusively; pressing S again unsolos.
    click(&mut d, "mixer-snare");
    let t = token(&d);
    d.key(Key::S, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(score(&d)["tracks"]["snare"]["solo"], true);
    let t = token(&d);
    d.key(Key::S, Modifiers::NONE);
    settle(&mut d, &t);
    assert!(
        data(&d).view.tracks.iter().all(|r| !r.solo && r.heard),
        "second S keypress in Mixer should unsolo"
    );

    // 4. With two tracks soloed via Ctrl+click, exclusive click narrows to one,
    // then a second exclusive click unsolos all.
    let t = token(&d);
    click(&mut d, "mixer-solo-snare");
    settle(&mut d, &t);
    let t = token(&d);
    ctrl_click(&mut d, "mixer-solo-kick");
    settle(&mut d, &t);
    assert_eq!(data(&d).view.tracks.iter().filter(|r| r.solo).count(), 2);
    let t = token(&d);
    click(&mut d, "mixer-solo-snare");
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
    click(&mut d, "mixer-solo-snare");
    settle(&mut d, &t);
    assert!(data(&d).view.tracks.iter().all(|r| !r.solo));
    compare(&hear(&mut d), &original[..8192]);
}

#[test]
fn delay_dialog_closes_when_target_track_is_deleted() {
    let mut d = open();
    click(&mut d, "mixer-delay-snare");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "mixer-delay-custom");
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(
        shows(&mut d, "Track delay (samples)"),
        "custom delay dialog should open"
    );
    // Delete snare while the delay dialog is open.
    let t = token(&d);
    d.app.fl_edit(json!({"op":"delete_track","track":"snare"}));
    settle(&mut d, &t);
    d.frame(vec![]);
    assert!(
        !shows(&mut d, "Track delay (samples)"),
        "delay dialog must close when its track is deleted"
    );
    // Pressing Enter afterwards must not send a failing edit for deleted snare.
    d.key(Key::Enter, Modifiers::NONE);
    saved(&mut d);
    assert!(d.app.unconfirmed.is_empty());
    assert!(d.app.pages.failed.is_empty());
}

#[test]
fn space_plays_immediately_while_send_eq_and_fx_mix_rides_save() {
    let mut d = open();
    // Create a bus and send Keys to it so send, EQ and FX-mix controls are all live on Keys.
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"add_track","kind":"bus","id":"room","name":"Room"}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"send","track":"keys","to":"room"}));
    settle(&mut d, &t);
    click(&mut d, "mixer-keys");

    for (label, probe, delta) in [
        ("send", "mixer-send-room", vec2(0., 60.)),
        ("track_eq", "mixer-eq-db-0", vec2(0., -18.)),
        ("effect_mix", "mixer-slot-mix-1", vec2(0., 70.)),
    ] {
        // Hold SQLite writer lock so the ride's save stays in flight when Space is pressed.
        let lock = lock_writer(&d);
        drag(&mut d, probe, delta);
        assert!(
            d.app.pages.saves.active() && d.app.pages.saves.riding,
            "{label}: ride save should be in flight under writer lock"
        );
        d.space();
        assert!(
            d.app.pages.saves.play.is_none(),
            "{label}: Space must not stall behind an in-flight ride save"
        );
        d.wait(|s| s.playing);
        let live = d.pull(4800);
        d.space();
        drop(lock);
        saved(&mut d);
        compare(&live, &d.reference()[..4800]);
    }
}
