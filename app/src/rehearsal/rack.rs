//! The Channel rack's rehearsals: each row's light, knobs, mixer track,
//! channel button, selector and steps through the real frame, the small
//! Piano roll for notes that are not steps, the + menu, drops and keys.
use super::pages::{self, at, click, saved, settle, token};
use super::*;
use crate::windows::Win;
use philoop_music::playlist::{Note, STEP};

fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

/// Every text the next frame paints.
pub(super) fn texts(d: &mut Desktop) -> Vec<String> {
    d.frame_output(vec![], false)
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

fn events(d: &Desktop, pattern: &str) -> std::collections::BTreeMap<String, Note> {
    data(d).playlist.patterns[pattern].events.clone()
}

/// The channel's notes in a pattern, by tick.
fn ticks(d: &Desktop, pattern: &str, channel: &str) -> Vec<u64> {
    let mut ticks: Vec<u64> = events(d, pattern)
        .values()
        .filter(|n| n.channel == channel)
        .map(|n| n.tick)
        .collect();
    ticks.sort();
    ticks
}

fn row<'a>(d: &'a Desktop, id: &str) -> &'a philoop::RackRow {
    data(d).view.rack.iter().find(|c| c.id == id).unwrap()
}

/// Let egui's double-click window pass, so the next click stands alone.
fn pause(d: &mut Desktop) {
    for _ in 0..24 {
        d.frame(vec![]);
    }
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

fn right_click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = at(d, key);
    d.motion(at);
    press(d, at, PointerButton::Secondary, true, Modifiers::NONE);
    press(d, at, PointerButton::Secondary, false, Modifiers::NONE);
    d.frame(vec![]);
}

fn ctrl_click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = at(d, key);
    d.app.probes.modifiers = Modifiers::COMMAND;
    d.motion(at);
    press(d, at, PointerButton::Primary, true, Modifiers::COMMAND);
    press(d, at, PointerButton::Primary, false, Modifiers::COMMAND);
    d.app.probes.modifiers = Modifiers::NONE;
    d.frame(vec![]);
}

fn shift_click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = at(d, key);
    d.app.probes.modifiers = Modifiers::SHIFT;
    d.motion(at);
    press(d, at, PointerButton::Primary, true, Modifiers::SHIFT);
    press(d, at, PointerButton::Primary, false, Modifiers::SHIFT);
    d.app.probes.modifiers = Modifiers::NONE;
    d.frame(vec![]);
}

/// Right-clicks a channel button and chooses an item of its menu.
fn menu_item(d: &mut Desktop, channel: &str, item: &str) {
    d.app
        .pages
        .probes
        .retain(|k, _| !k.starts_with("rack-menu-"));
    right_click(d, &format!("rack-button-{channel}"));
    d.frame(vec![]);
    click(d, &format!("rack-menu-{item}"));
}

pub(super) fn lock_writer(d: &Desktop) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(d.workspace()).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    db
}

/// Drags the Channel rack's corner as a musician does in FL Studio, so
/// it is `width` by `height` points.
pub(super) fn grow(d: &mut Desktop, width: f32, height: f32) {
    d.frame(vec![]);
    let r = d.app.fl.windows.rect(&Win::ChannelRack).unwrap();
    let from = r.max - vec2(3., 3.);
    let to = r.min + vec2(width, height) - vec2(3., 3.);
    // Alt keeps the edges from snapping to the windows beside the rack.
    d.app.probes.modifiers = Modifiers::ALT;
    d.motion(from);
    d.button(from, true);
    // Out past the drag threshold first, so a small resize is a drag too.
    d.motion(from + vec2(40., 40.));
    d.motion(to);
    d.button(to, false);
    d.app.probes.modifiers = Modifiers::NONE;
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let now = d.app.fl.windows.rect(&Win::ChannelRack).unwrap();
    assert!(
        (now.width() - width).abs() < 2. && (now.height() - height).abs() < 2.,
        "{now:?}"
    );
}

/// After Hours with Pocket current and a rack showing all its channels.
fn pocket() -> Desktop {
    let mut d = pages::open();
    d.app.select_pattern("pocket");
    grow(&mut d, 640., 270.);
    d
}

/// What a channel's C5 sounds like on its own, through a separate session.
fn auditioned(d: &Desktop, channel: &str, frames: usize) -> Vec<[f32; 2]> {
    let path = d.workspace();
    let mut s = Session::open_native(&path, "check", philoop_music::Stop::default()).unwrap();
    s.prepare_audition(128, Output::Manual).unwrap();
    let note = Note {
        channel: channel.into(),
        tick: 0,
        duration: STEP,
        pitch: 60,
        velocity: 100,
        pan: 0,
        ..Default::default()
    };
    let registry = philoop::starter::registry();
    assert!(s.audition_note(0, &note, &registry).unwrap());
    let audio = s.pull(frames).unwrap();
    assert!(audio.iter().any(|x| x[0].abs() > 0.01));
    audio
}

/// A short stereo WAV at the song's rate.
fn wav(path: &std::path::Path, frames: usize) {
    std::fs::write(
        path,
        philoop::listen::wav(48000, &vec![[0.25, -0.25]; frames], false).unwrap(),
    )
    .unwrap();
}

#[test]
fn each_row_is_laid_out_as_in_fl_studio() {
    let mut d = super::untitled::launch();
    // FL Studio's empty project: one Sampler on Master, "---".
    d.frame(vec![]);
    let shown = texts(&mut d);
    for text in ["Channel rack", "Sampler", "---"] {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    let mut d = pocket();
    let rack: Vec<String> = data(&d).view.rack.iter().map(|c| c.id.clone()).collect();
    assert_eq!(
        rack,
        ["kick", "snare", "hat", "keys", "pad", "bass", "pluck"]
    );
    let mut last = f32::MIN;
    for id in &rack {
        // The light, pan, volume, mixer track, button, selector, then the
        // steps, left to right on one row.
        let parts = [
            format!("rack-light-{id}"),
            format!("rack-pan-{id}"),
            format!("rack-volume-{id}"),
            format!("rack-track-{id}"),
            format!("rack-button-{id}"),
            format!("rack-select-{id}"),
            format!("steps-{id}-0"),
        ];
        let points: Vec<Pos2> = parts.iter().map(|k| at(&d, k)).collect();
        for pair in points.windows(2) {
            assert!(pair[0].x < pair[1].x, "{id}: {points:?}");
            assert!((pair[0].y - pair[1].y).abs() < 1., "{id}: {points:?}");
        }
        // The rows go down in rack order.
        assert!(points[0].y > last, "{id}");
        last = points[0].y;
    }
    // Each channel's mixer track: 1 to 7, as After Hours routes them.
    let shown = texts(&mut d);
    for (name, insert) in [("Kick", "1"), ("Glass Keys", "4"), ("Ripple Arp", "7")] {
        assert!(shown.iter().any(|t| t == name), "{name}");
        assert!(shown.iter().any(|t| t == insert), "{insert}");
    }
    // At standard 16-step width a one-bar pattern shows sixteen steps; widening
    // the rack dynamically reveals more steps, and a longer pattern scrolls.
    grow(&mut d, 400., 270.);
    d.app.pages.probes.clear();
    controls::clear_probes(&d.app.ctx);
    d.frame(vec![]);
    assert!(controls::probe(&d.app.ctx, "steps-kick-15").is_some());
    assert!(controls::probe(&d.app.ctx, "steps-kick-16").is_none());
    grow(&mut d, 640., 270.);
    d.app.pages.probes.clear();
    controls::clear_probes(&d.app.ctx);
    d.frame(vec![]);
    assert!(controls::probe(&d.app.ctx, "steps-kick-16").is_some());
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"notes","pattern":"pocket","set":{"late":
        {"channel":"hat","tick":47 * STEP,"duration":STEP,"pitch":60,"velocity":90}}}));
    settle(&mut d, &t);
    let first = at(&d, "steps-hat-0");
    let last = at(&d, "steps-hat-47");
    assert!((last.x - first.x - 47. * 13.).abs() < 0.5);
    assert!(controls::probe(&d.app.ctx, "steps-hat-48").is_none());
    // Three bars do not fit the window: each arrow click scrolls a beat,
    // until the last step shows.
    let rack = d.app.fl.windows.rect(&Win::ChannelRack).unwrap();
    assert!(last.x > rack.right());
    let button = at(&d, "rack-button-hat");
    click(&mut d, "rack-scroll-right");
    let after = at(&d, "steps-hat-0").x;
    assert!((first.x - after - 52.).abs() < 0.5, "{} {after}", first.x);
    for _ in 0..4 {
        pause(&mut d);
        click(&mut d, "rack-scroll-right");
    }
    let last = at(&d, "steps-hat-47");
    assert!(last.x < rack.right() - 8., "{last:?} {rack:?}");
    // The knobs and buttons stay where they are.
    assert_eq!(at(&d, "rack-button-hat"), button);
    pause(&mut d);
    click(&mut d, "rack-scroll-left");
    assert!(at(&d, "steps-hat-47").x > last.x);
}

#[test]
fn steps_light_clear_and_paint_one_edit_each_and_loop_as_rendered() {
    let mut d = pocket();
    assert_eq!(ticks(&d, "pocket", "kick"), [0, 1440, 2400]);
    // A click lights a step: a C5 one step long at velocity 100.
    let t = token(&d);
    click(&mut d, "steps-kick-2");
    settle(&mut d, &t);
    let lit: Vec<Note> = events(&d, "pocket")
        .values()
        .filter(|n| n.channel == "kick" && n.tick == 2 * STEP)
        .cloned()
        .collect();
    assert_eq!(
        lit.iter()
            .map(|n| (n.duration, n.pitch, n.velocity, n.pan))
            .collect::<Vec<_>>(),
        [(STEP, 60, 100, 0)]
    );
    // A right click clears one.
    let t = token(&d);
    pause(&mut d);
    right_click(&mut d, "steps-kick-6");
    settle(&mut d, &t);
    assert_eq!(ticks(&d, "pocket", "kick"), [0, 480, 2400]);
    // A drag paints the first step's new state over the steps it crosses,
    // as one edit.
    let t = token(&d);
    pause(&mut d);
    let from = at(&d, "steps-snare-0");
    let to = at(&d, "steps-snare-7");
    d.motion(from);
    d.button(from, true);
    d.motion(from + (to - from) * 0.5);
    d.motion(to);
    assert_eq!(token(&d), t);
    d.button(to, false);
    settle(&mut d, &t);
    let snare: Vec<u64> = (0..8).map(|i| i * STEP).chain([12 * STEP]).collect();
    assert_eq!(ticks(&d, "pocket", "snare"), snare);
    // Esc drops a stroke in progress.
    pause(&mut d);
    let t = token(&d);
    let (from, to) = (at(&d, "steps-hat-1"), at(&d, "steps-hat-5"));
    d.motion(from);
    d.button(from, true);
    d.motion(to);
    d.key(Key::Escape, Modifiers::NONE);
    d.button(to, false);
    (0..10).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    assert_eq!(ticks(&d, "pocket", "hat").len(), 8);
    // PAT loops the pattern as a render of it alone does.
    d.key(Key::L, Modifiers::NONE);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(96000), &d.pattern_loop("pocket", 96000));
    d.space();
    // Each gesture undoes on its own.
    for want in [vec![0, 480, 2400], vec![0, 480, 1440, 2400]] {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
        if want.len() == 3 {
            assert_eq!(ticks(&d, "pocket", "snare"), [960, 2880]);
        }
        assert_eq!(ticks(&d, "pocket", "kick"), want);
    }
}

#[test]
fn the_step_sequencer_shows_every_note_the_piano_roll_does() {
    let mut d = pocket();
    // A grace note a quarter step before the snare on step 4, a kick a
    // quarter step early, and a hat at another pitch.
    let t = token(&d);
    let mut early = events(&d, "pocket")["kick-6"].clone();
    early.tick -= STEP / 4;
    let mut high = events(&d, "pocket")["hat-2"].clone();
    high.pitch = 72;
    d.app.fl_edit(json!({"op":"notes","pattern":"pocket","set":{
        "flam":{"channel":"snare","tick":4 * STEP - STEP / 4,"duration":STEP,"pitch":60,"velocity":60},
        "kick-6":early,
        "hat-2":high,
    }}));
    settle(&mut d, &t);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    let probes = &d.app.pages.probes;
    // The snare and the kick show a small Piano roll with every note,
    // where their steps were. A step is any C5-long note on the grid, so
    // the hat keeps its steps.
    for id in ["snare", "kick"] {
        assert!(probes.contains_key(&format!("rack-preview-{id}")), "{id}");
    }
    assert!(!probes.contains_key("rack-preview-hat"));
    for note in ["snare-4", "snare-12", "flam"] {
        assert!(
            probes.contains_key(&format!("rack-note-snare-{note}")),
            "{note}"
        );
    }
    let step = |i: u64| at(&d, "steps-hat-0").x - 5.5 + i as f32 * 13.;
    let (flam, hit) = (
        probes["rack-note-snare-flam"].x,
        probes["rack-note-snare-snare-4"].x,
    );
    assert!(flam < hit && hit - flam < 13., "{flam} {hit}");
    assert!((hit - step(4)).abs() < 2.5, "{hit} {}", step(4));
    let kick = probes["rack-note-kick-kick-6"].x;
    assert!(kick < step(6) && step(6) - kick < 13., "{kick}");
    pages::motion::Film("steps", 0).snap(&mut d, "A flam and an early kick show as notes");
    // A click on the small Piano roll opens the Piano roll on its channel.
    click(&mut d, "rack-preview-snare");
    assert_eq!(d.app.fl.channel, "snare");
    assert_eq!(d.app.fl.windows.focused(), Some(&Win::PianoRoll));
    // Fill each 4 steps puts the snare back on steps, flam and all, as one
    // edit, and one Undo brings both hits back.
    let t = token(&d);
    menu_item(&mut d, "snare", "fill-4");
    settle(&mut d, &t);
    assert_eq!(ticks(&d, "pocket", "snare"), [0, 960, 1920, 2880]);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("rack-preview-snare"));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    let back = events(&d, "pocket");
    assert!(back.contains_key("flam") && back.contains_key("snare-4"));
}

#[test]
fn a_peer_hit_survives_a_step_click_started_on_an_empty_cell() {
    let mut d = pocket();
    let cell = at(&d, "steps-kick-8");
    let old = token(&d);
    let mut peer = philoop::Desk::default();
    peer.request(&json!({"op":"open","path":d.workspace()}), false)
        .unwrap();
    d.motion(cell);
    d.button(cell, true);
    let written = peer
        .request(
            &json!({"op":"notes","token":old,"pattern":"pocket","set":{"peer":
                {"channel":"kick","tick":8 * STEP,"duration":STEP,"pitch":60,"velocity":118}}}),
            false,
        )
        .unwrap();
    settle(&mut d, &old);
    d.button(cell, false);
    saved(&mut d);
    let after = peer.request(&json!({"op":"inspect"}), false).unwrap();
    assert_eq!(after["token"], written["token"]);
    let peer = &after["score"]["playlist"]["patterns"]["pocket"]["events"];
    assert_eq!(peer["peer"]["velocity"], 118);
    assert_eq!(ticks(&d, "pocket", "kick"), [0, 1440, 1920, 2400]);
    assert!(d.app.pages.history(true).is_none());
}

#[test]
fn a_peer_between_receipts_cannot_receive_our_queued_tail() {
    let mut d = pocket();
    let (tx, rx) = std::sync::mpsc::channel();
    let original = std::mem::replace(&mut d.app.bridge.events, rx);
    for step in [1, 2, 3] {
        pause(&mut d);
        click(&mut d, &format!("steps-kick-{step}"));
    }
    let first = original.recv_timeout(Duration::from_secs(10)).unwrap();
    let token = first.receipt.as_ref().unwrap()["token"].clone();
    let path = d.workspace();
    let mut peer = philoop::Desk::default();
    peer.request(&json!({"op":"open","path":path}), false)
        .unwrap();
    let peer = peer
        .request(
            &json!({"op":"notes","token":token,"pattern":"pocket","set":{"peer":
                {"channel":"snare","tick":9 * STEP,"duration":STEP,"pitch":60,"velocity":111}}}),
            false,
        )
        .unwrap();
    d.wait(|s| peer["token"] == s.song.as_ref().unwrap().token);
    tx.send(first).unwrap();
    d.frame(vec![]);
    d.app.bridge.events = original;
    saved(&mut d);
    // The peer's hit and our first stay. The two queued after it never
    // reach the peer's revision, and wait for review.
    assert_eq!(events(&d, "pocket")["peer"].velocity, 111);
    assert_eq!(events(&d, "pocket").len(), 15);
    assert_eq!(d.app.pages.history(true).as_deref(), token.as_str());
    assert_eq!(d.app.unconfirmed.len(), 2);
    assert!(d.app.display_status().contains("Check edits"));
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["token"],
        peer["token"]
    );
    assert!(d.draw_frame(vec![], true));
    assert!(d.app.dialog == Dialog::Recovery);
    d.key(Key::Escape, Modifiers::NONE);
    pause(&mut d);
    click(&mut d, "steps-kick-5");
    saved(&mut d);
    assert_eq!(events(&d, "pocket").len(), 16);
}

#[test]
fn clicks_started_while_waiting_for_the_score_do_not_apply_after_refresh() {
    let mut d = pocket();
    let cell = at(&d, "steps-kick-8");
    let old = token(&d);
    d.motion(cell);
    // The interval between the follower reporting a token and the full
    // score arriving with that same token.
    d.app.reloading = true;
    d.button(cell, true);
    d.app.refresh_projection();
    d.wait(|s| !s.reloading && !s.bridge.unsettled());
    d.button(cell, false);
    d.saved();
    assert_eq!(old, token(&d));
    assert!(d.app.pages.history(true).is_none());
}

#[test]
fn rapid_taps_with_a_delayed_follower() {
    let mut d = pocket();
    let resume = d.pause_control();
    let start = Instant::now();
    click(&mut d, "steps-kick-8");
    eprintln!(
        "First tap {:?} status {}",
        start.elapsed(),
        d.app.display_status()
    );
    d.wait(|s| !s.bridge.unsettled());
    assert!(!d.app.editing_paused());
    assert_eq!(d.app.status, "Song opened");
    // Each tap shows at once while the follower waits.
    for step in [9, 11, 12] {
        pause(&mut d);
        click(&mut d, &format!("steps-kick-{step}"));
    }
    let shown = events(&d, "pocket").len();
    resume.send(()).unwrap();
    d.saved();
    assert_eq!(shown, 17);
    assert_eq!(events(&d, "pocket").len(), 17);
}

#[test]
fn a_step_is_heard_in_every_clip_of_its_pattern_until_one_is_made_unique() {
    const BAR: usize = 96000;
    let mut d = pocket();
    let original = d.reference();
    // A kick on step 9 of Pocket plays in all eight of its clips.
    let t = token(&d);
    click(&mut d, "steps-kick-8");
    settle(&mut d, &t);
    let shared = d.reference();
    assert!(shared[..BAR] != original[..BAR]);
    assert!(shared[7 * BAR..8 * BAR] != original[7 * BAR..8 * BAR]);
    // Made unique, as the Playlist's clip menu does, the last clip keeps
    // its own copy, and a step in the copy changes only that clip.
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"make_unique","placement":"pocket.8","id":"ending"}));
    settle(&mut d, &t);
    d.app.select_pattern("ending");
    pause(&mut d);
    let t = token(&d);
    click(&mut d, "steps-snare-14");
    settle(&mut d, &t);
    assert_eq!(ticks(&d, "pocket", "snare"), [960, 2880]);
    assert_eq!(ticks(&d, "ending", "snare"), [960, 2880, 3360]);
    let changed = d.reference();
    assert!(changed[..7 * BAR] == shared[..7 * BAR]);
    assert!(changed[7 * BAR..8 * BAR] != shared[7 * BAR..8 * BAR]);
    // The song plays it as rendered.
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(4096), &changed[..4096]);
    d.space();
    saved(&mut d);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(d.reference() == shared);
    let t = token(&d);
    d.key(Key::Y, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(d.reference() == changed);
}

#[test]
fn the_mute_light_mutes_and_solos_like_fl_studio() {
    let mut d = pocket();
    let original = d.reference();
    let mutes = |d: &Desktop| -> Vec<bool> { data(d).view.rack.iter().map(|c| c.mute).collect() };
    let plain = mutes(&d);
    assert_eq!(plain, [false; 7]);
    // A click mutes, as one edit, and the song renders without the kick.
    let t = token(&d);
    click(&mut d, "rack-light-kick");
    settle(&mut d, &t);
    assert_eq!((row(&d, "kick").mute, row(&d, "kick").solo), (true, false));
    let muted = d.reference();
    assert!(muted != original);
    // Shift+click locks Velvet Pad so solo-by-muting leaves it untouched.
    let t = token(&d);
    pause(&mut d);
    shift_click(&mut d, "rack-light-pad");
    settle(&mut d, &t);
    assert!(row(&d, "pad").locked && !row(&d, "pad").mute);
    // Right-click solos the hat via solo-by-muting: only hat and locked pad
    // remain unmuted, and no legacy solo flag is set.
    let t = token(&d);
    pause(&mut d);
    right_click(&mut d, "rack-light-hat");
    settle(&mut d, &t);
    assert!(data(&d).view.rack.iter().all(|c| !c.solo));
    assert_eq!(mutes(&d), [true, true, false, true, false, true, true]);
    // A click on a muted channel lets it play alongside the soloed one.
    let t = token(&d);
    pause(&mut d);
    click(&mut d, "rack-light-snare");
    settle(&mut d, &t);
    assert!(!row(&d, "snare").mute && !row(&d, "hat").mute && !row(&d, "pad").mute);
    // Ctrl+click solos the snare alone (keeping locked pad unmuted).
    let t = token(&d);
    pause(&mut d);
    ctrl_click(&mut d, "rack-light-snare");
    settle(&mut d, &t);
    assert_eq!(mutes(&d), [true, false, true, true, false, true, true]);
    // Right-clicking the only unlocked playing channel unsolos and restores
    // the saved mute mask (kick muted again, all others unmuted).
    let t = token(&d);
    pause(&mut d);
    right_click(&mut d, "rack-light-snare");
    settle(&mut d, &t);
    assert_eq!(mutes(&d), [true, false, false, false, false, false, false]);
    assert!(d.reference() == muted);
    // Shift+click unlocks Velvet Pad.
    let t = token(&d);
    pause(&mut d);
    shift_click(&mut d, "rack-light-pad");
    settle(&mut d, &t);
    assert!(!row(&d, "pad").locked);
    // Undo steps back through each gesture cleanly to the original mix.
    for _ in 0..7 {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
    }
    assert_eq!(mutes(&d), plain);
    assert!(!row(&d, "pad").locked);
    assert!(d.reference() == original);
}

#[test]
fn the_knobs_ride_live_and_save_once_and_esc_puts_them_back() {
    use philoop_music::mixer::{
        default_channel_volume, fl_volume_gain, DEFAULT_CHANNEL_VOLUME_NORM,
    };
    let mut d = pocket();
    let default_vol = default_channel_volume();
    assert!((row(&d, "kick").volume - default_vol).abs() < 1e-9);
    let original = d.reference();
    d.app.position = 0;
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(4800), &original[..4800]);
    // Down a quarter of the knob's travel along FL's volume taper: the kick is
    // heard quieter while held, and nothing saves until the button comes up.
    let t = token(&d);
    let knob = at(&d, "rack-volume-kick");
    d.motion(knob);
    d.button(knob, true);
    d.motion(knob + vec2(0., 25.));
    d.motion(knob + vec2(0., 50.));
    assert_eq!(token(&d), t);
    let held = d.pull(9600);
    assert!(held != original[4800..14400]);
    d.button(knob + vec2(0., 50.), false);
    settle(&mut d, &t);
    let volume = row(&d, "kick").volume;
    let expected = fl_volume_gain(DEFAULT_CHANNEL_VOLUME_NORM - 0.25);
    assert!((volume - expected).abs() < 0.02, "{volume} vs {expected}");
    d.space();
    // Esc during a turn of the pan puts it back and saves nothing.
    pause(&mut d);
    let t = token(&d);
    let pan = at(&d, "rack-pan-snare");
    d.motion(pan);
    d.button(pan, true);
    d.motion(pan - vec2(0., 40.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(pan - vec2(0., 40.), false);
    (0..20).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    assert_eq!(row(&d, "snare").pan, 0.);
    // A double click resets the volume to FL's 78% default, as one edit.
    pause(&mut d);
    let t = token(&d);
    pages::double_click(&mut d, "rack-volume-kick");
    settle(&mut d, &t);
    assert!((row(&d, "kick").volume - default_vol).abs() < 1e-9);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!((row(&d, "kick").volume - volume).abs() < 1e-9);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(d.reference() == original);
}

#[test]
fn the_mixer_track_selector_drags_to_an_insert_and_types_master() {
    let mut d = pocket();
    // Up two steps of four points: Kick goes from insert 1 to 3, as one
    // edit when the button comes up.
    let t = token(&d);
    let selector = at(&d, "rack-track-kick");
    d.motion(selector - vec2(6., 0.));
    d.button(selector - vec2(6., 0.), true);
    d.motion(selector - vec2(6., 4.));
    d.motion(selector - vec2(6., 8.));
    assert_eq!(token(&d), t);
    d.button(selector - vec2(6., 8.), false);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").insert, "3");
    // Esc keeps it there.
    pause(&mut d);
    let t = token(&d);
    d.button(selector - vec2(6., 0.), true);
    d.motion(selector - vec2(6., 20.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(selector - vec2(6., 20.), false);
    (0..20).for_each(|_| d.frame(vec![]));
    assert_eq!((token(&d), row(&d, "kick").insert.as_str()), (t, "3"));
    // Typing "---" sends it to Master.
    pause(&mut d);
    let t = token(&d);
    let left = selector - vec2(6., 0.);
    d.motion(left);
    for pressed in [true, false, true, false] {
        d.button(left, pressed);
    }
    d.frame(vec![]);
    d.frame(vec![Input::Text("---".into())]);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").insert, "backing");
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "---"));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").insert, "3");
}

#[test]
fn the_channel_button_opens_previews_and_has_fl_studios_menu() {
    let mut d = pocket();
    let kick = Win::Channel("kick".into());
    // A click opens the channel's window and selects it with its insert.
    click(&mut d, "rack-button-kick");
    d.frame(vec![]);
    assert!(d.app.fl.windows.is_visible(&kick));
    assert_eq!(
        (d.app.fl.channel.as_str(), d.app.fl.insert.as_str()),
        ("kick", "1")
    );
    assert_eq!(d.app.fl.focus, crate::fl::Focus::Channel("kick".into()));
    // A click again closes it.
    pause(&mut d);
    click(&mut d, "rack-button-kick");
    d.frame(vec![]);
    assert!(!d.app.fl.windows.is_visible(&kick));
    // Ctrl+click plays its C5 through the channel, and opens nothing.
    pause(&mut d);
    let t = token(&d);
    ctrl_click(&mut d, "rack-button-snare");
    compare(&d.pull(4800), &auditioned(&d, "snare", 4800));
    assert!(!d.app.fl.windows.is_visible(&Win::Channel("snare".into())));
    assert_eq!(token(&d), t);
    // Piano roll opens the Piano roll on the channel.
    pause(&mut d);
    menu_item(&mut d, "hat", "piano-roll");
    assert_eq!(d.app.fl.channel, "hat");
    assert_eq!(d.app.fl.windows.focused(), Some(&Win::PianoRoll));
    // Rename, color… opens the shared popup; Enter saves, Esc cancels.
    pause(&mut d);
    menu_item(&mut d, "kick", "rename");
    assert_eq!(
        d.app.fl.rename.target,
        Some(crate::fl::RenameTarget::Channel("kick".into()))
    );
    d.frame(vec![]);
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![Input::Text("Big Kick".into())]);
    let t = token(&d);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").name, "Big Kick");
    pause(&mut d);
    menu_item(&mut d, "kick", "rename");
    d.frame(vec![]);
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![Input::Text("Nope".into())]);
    let t = token(&d);
    d.key(Key::Escape, Modifiers::NONE);
    (0..10).for_each(|_| d.frame(vec![]));
    assert_eq!((token(&d), row(&d, "kick").name.as_str()), (t, "Big Kick"));
    // Clone: a copy right after it with its sample and settings, one edit,
    // selected once it arrives.
    pause(&mut d);
    let t = token(&d);
    menu_item(&mut d, "kick", "clone");
    settle(&mut d, &t);
    let rack: Vec<&str> = data(&d).view.rack.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(rack[..3], ["kick", "big-kick-2", "snare"]);
    let copy = row(&d, "big-kick-2");
    assert_eq!(
        (
            copy.name.as_str(),
            copy.sample.as_deref(),
            copy.insert.as_str()
        ),
        ("Big Kick #2", Some("Kick"), "1")
    );
    d.frame(vec![]);
    assert_eq!(d.app.fl.channel, "big-kick-2");
    // Cloning an instrument works too via clone_channel.
    pause(&mut d);
    let t = token(&d);
    menu_item(&mut d, "keys", "clone");
    settle(&mut d, &t);
    let keys_copy = row(&d, "glass-keys-2");
    assert_eq!(
        (
            keys_copy.name.as_str(),
            keys_copy.sampler,
            keys_copy.insert.as_str()
        ),
        ("Glass Keys #2", false, "4")
    );
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(data(&d).view.rack.iter().all(|c| c.id != "glass-keys-2"));
    // Fill each 4 steps lights steps 1, 5, 9 and 13 and puts out the rest.
    pause(&mut d);
    let t = token(&d);
    menu_item(&mut d, "kick", "fill-4");
    settle(&mut d, &t);
    assert_eq!(ticks(&d, "pocket", "kick"), [0, 960, 1920, 2880]);
    // Delete takes the channel and its notes in one edit.
    pause(&mut d);
    let t = token(&d);
    menu_item(&mut d, "kick", "delete");
    settle(&mut d, &t);
    assert!(data(&d).view.rack.iter().all(|c| c.id != "kick"));
    assert!(ticks(&d, "pocket", "kick").is_empty());
    // Undo brings each back in turn.
    for check in [4, 3, 2] {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
        match check {
            4 => assert_eq!(ticks(&d, "pocket", "kick"), [0, 960, 1920, 2880]),
            3 => assert_eq!(ticks(&d, "pocket", "kick"), [0, 1440, 2400]),
            _ => assert!(data(&d).view.rack.iter().all(|c| c.id != "big-kick-2")),
        }
    }
}

#[test]
fn the_selector_and_up_down_choose_the_channel_the_piano_roll_shows() {
    let mut d = pocket();
    click(&mut d, "rack-select-pad");
    assert_eq!(
        (d.app.fl.channel.as_str(), d.app.fl.insert.as_str()),
        ("pad", "5")
    );
    assert_eq!(d.app.fl.focus, crate::fl::Focus::Channel("pad".into()));
    assert_eq!(d.app.fl.windows.focused(), Some(&Win::ChannelRack));
    // Up and Down while the rack has the keyboard.
    d.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(d.app.fl.channel, "keys");
    for _ in 0..5 {
        d.key(Key::ArrowDown, Modifiers::NONE);
    }
    assert_eq!(
        (d.app.fl.channel.as_str(), d.app.fl.insert.as_str()),
        ("pluck", "7")
    );
    d.frame(vec![]);
    let shown = texts(&mut d);
    assert!(shown
        .iter()
        .any(|t| t.contains("Ripple Arp") && t.contains("Piano roll")));
    // Not while another window has it.
    d.app.open_window(Win::Mixer);
    d.frame(vec![]);
    d.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(d.app.fl.channel, "pluck");
}

#[test]
fn the_plus_adds_a_channel_at_the_end_and_selects_it() {
    let mut d = super::untitled::launch();
    for (item, id, sampler) in [("Glass Keys", "glass-keys", false), ("Kick", "kick", true)] {
        click(&mut d, "rack-add");
        d.frame(vec![]);
        d.frame(vec![]);
        click(&mut d, &format!("rack-add-{item}"));
        d.wait(|a| !a.pending() && !a.reloading && a.fl.channel == id);
        let rack = &data(&d).view.rack;
        let last = rack.last().unwrap();
        assert_eq!((last.id.as_str(), last.sampler), (id, sampler));
        assert_eq!(last.insert, "backing");
    }
    assert_eq!(row(&d, "kick").sample.as_deref(), Some("Kick"));
    // The window menu adds one too.
    d.app.pages.probes.clear();
    click(&mut d, "rack-select-sampler");
    d.frame(vec![]);
    let r = d.app.fl.windows.rect(&Win::ChannelRack).unwrap();
    let arrow = pos2(r.left() + 17., r.top() + 13.);
    d.motion(arrow);
    d.button(arrow, true);
    d.button(arrow, false);
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "rack-menu-add-Snare");
    d.wait(|a| !a.pending() && !a.reloading && a.fl.channel == "snare");
    assert_eq!(data(&d).view.rack.len(), 4);
}

#[test]
fn drops_load_a_samplers_row_or_make_a_new_sampler() {
    let mut d = pocket();
    let take = d.dir.path().join("Clap.wav");
    wav(&take, 2400);
    // On the Kick's row it becomes the Kick's sample.
    let kick = at(&d, "rack-button-kick") + vec2(140., 0.);
    d.files(Some(kick), std::slice::from_ref(&take), true);
    d.wait(|a| {
        !a.pending()
            && !a.reloading
            && a.song.as_ref().unwrap().pages.as_ref().unwrap().view.rack[0]
                .sample
                .as_deref()
                == Some("Clap")
    });
    assert_eq!(data(&d).view.rack.len(), 7);
    // On Glass Keys' row, an instrument, and below the rows, a new Sampler
    // at the end, selected.
    let shaker = d.dir.path().join("Shaker.wav");
    wav(&shaker, 1200);
    let keys = at(&d, "rack-button-keys");
    d.files(Some(keys), std::slice::from_ref(&shaker), true);
    d.wait(|a| !a.pending() && !a.reloading && a.fl.channel == "shaker");
    let rack = d.app.fl.windows.rect(&Win::ChannelRack).unwrap();
    let below = pos2(rack.left() + 120., rack.bottom() - 12.);
    d.files(Some(below), std::slice::from_ref(&shaker), true);
    d.wait(|a| !a.pending() && !a.reloading && a.fl.channel == "shaker-2");
    let last = data(&d).view.rack.last().unwrap().clone();
    assert!(last.sampler && last.sample.is_some());
    assert_eq!(data(&d).view.rack.len(), 9);

    // Dropping a 44.1 kHz stereo WAV below the rows (re-querying the
    // auto-sized rack rect) preserves its native sample rate like FL Studio
    // and adds a playable Sampler without failing.
    let pack = d.dir.path().join("Bright Pop Key (@pack).wav");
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
    for i in 0..4410usize {
        let s =
            ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin() * 12_000.0) as i16;
        w.write_sample(s).unwrap();
        w.write_sample(s).unwrap();
    }
    w.finalize().unwrap();
    d.frame(vec![]);
    let rack = d.app.fl.windows.rect(&Win::ChannelRack).unwrap();
    let below = pos2(rack.left() + 120., rack.bottom() - 12.);
    d.files(Some(below), std::slice::from_ref(&pack), true);
    d.wait(|a| !a.pending() && !a.reloading && a.fl.channel == "bright-pop-key-pack");
    assert!(d.app.pages.failed.is_empty(), "{}", d.app.pages.failed);
    assert!(d.app.unconfirmed.is_empty());
    assert_eq!(data(&d).view.rack.len(), 10);
    let smp = &data(&d).playlist.samplers["bright-pop-key-pack"];
    assert_eq!((smp.frames, smp.rate), (4410, Some(44_100)));

    // Dropping in the gap between Kick (row 0) and Snare (row 1) inserts a new
    // Sampler right between them, matching FL Studio's DropPosIndicator.
    let between_file = d.dir.path().join("Perc.wav");
    wav(&between_file, 1600);
    d.frame(vec![]);
    let kick_btn = at(&d, "rack-button-kick");
    let snare_btn = at(&d, "rack-button-snare");
    let gap = pos2(kick_btn.x, (kick_btn.y + snare_btn.y) * 0.5);
    d.files(Some(gap), std::slice::from_ref(&between_file), true);
    d.wait(|a| !a.pending() && !a.reloading && a.fl.channel == "perc");
    let ids: Vec<String> = data(&d).view.rack.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids[0], "kick");
    assert_eq!(ids[1], "perc");
    assert_eq!(ids[2], "snare");
}

#[test]
fn the_selector_lights_while_its_channel_plays() {
    let mut d = pocket();
    d.key(Key::L, Modifiers::NONE);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.pull(4800);
    d.wait(|a| a.fl_level_channel("kick")[0] > 0.01);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(d.app.pages.probes.contains_key("rack-active-kick"));
    // Glass Keys plays nothing in Pocket.
    assert!(!d.app.pages.probes.contains_key("rack-active-keys"));
    d.space();
    d.wait(|a| a.fl_level_channel("kick") == [0.; 2]);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("rack-active-kick"));
}

#[test]
fn multi_select_reorder_route_and_clone_shortcuts() {
    let mut d = pocket();
    let order =
        |d: &Desktop| -> Vec<String> { data(d).view.rack.iter().map(|c| c.id.clone()).collect() };
    // Plain click kick, Shift+click hat selects contiguous range [kick, snare, hat].
    click(&mut d, "rack-select-kick");
    pause(&mut d);
    shift_click(&mut d, "rack-select-hat");
    // Alt+Down reorders all three selected channels down by one slot.
    let t = token(&d);
    d.key(Key::ArrowDown, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(
        order(&d),
        ["keys", "kick", "snare", "hat", "pad", "bass", "pluck"]
    );
    // Alt+Up brings them back to the top.
    let t = token(&d);
    d.key(Key::ArrowUp, Modifiers::ALT);
    settle(&mut d, &t);
    assert_eq!(
        order(&d),
        ["kick", "snare", "hat", "keys", "pad", "bass", "pluck"]
    );
    // Ctrl+click toggles hat out of selection, leaving [kick, snare].
    pause(&mut d);
    ctrl_click(&mut d, "rack-select-hat");
    // Ctrl+L routes both selected channels to the current Mixer insert (10).
    d.app.select_insert("10");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(
        (
            row(&d, "kick").insert.as_str(),
            row(&d, "snare").insert.as_str()
        ),
        ("10", "10")
    );
    assert_eq!(row(&d, "hat").insert, "3");
    // Ctrl+Shift+L routes selected channels sequentially starting from insert 12.
    d.app.select_insert("12");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND | Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(
        (
            row(&d, "kick").insert.as_str(),
            row(&d, "snare").insert.as_str()
        ),
        ("12", "13")
    );
    // When on Master, Ctrl+Shift+L starts at insert 1.
    d.app.select_insert("backing");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND | Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(
        (
            row(&d, "kick").insert.as_str(),
            row(&d, "snare").insert.as_str()
        ),
        ("1", "2")
    );
    // Double-click selector selects all 7 channels; routing via Ctrl+L confirms all selected.
    pause(&mut d);
    pages::double_click(&mut d, "rack-select-kick");
    d.app.select_insert("9");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(data(&d).view.rack.iter().all(|c| c.insert == "9"));
    // Second double-click deselects back to single (kick alone).
    pause(&mut d);
    pages::double_click(&mut d, "rack-select-kick");
    d.app.select_insert("1");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").insert, "1");
    assert_eq!(row(&d, "snare").insert, "9");
    // Alt+C clones both a Sampler (kick) and an instrument (keys).
    let t = token(&d);
    d.key(Key::C, Modifiers::ALT);
    settle(&mut d, &t);
    assert!(data(&d)
        .view
        .rack
        .iter()
        .any(|c| c.id == "kick-2" && c.sampler));
    pause(&mut d);
    click(&mut d, "rack-select-keys");
    let t = token(&d);
    d.key(Key::C, Modifiers::ALT);
    settle(&mut d, &t);
    assert!(data(&d)
        .view
        .rack
        .iter()
        .any(|c| c.id == "glass-keys-2" && !c.sampler));
}

#[test]
fn step_clipboard_shift_digit_mute_unmute_all_and_home_shortcuts() {
    let mut d = pocket();
    click(&mut d, "rack-select-kick");
    assert_eq!(ticks(&d, "pocket", "kick"), [0, 1440, 2400]);
    // Ctrl+C copies kick steps; select snare and Ctrl+V pastes them onto snare.
    d.key(Key::C, Modifiers::COMMAND);
    assert_eq!(d.app.fl.clipboard.steps.len(), 3);
    pause(&mut d);
    click(&mut d, "rack-select-snare");
    let t = token(&d);
    d.key(Key::V, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(ticks(&d, "pocket", "snare"), [0, 1440, 2400]);
    // Shift+Right rotates snare steps right by one step; Shift+Left rotates back.
    let t = token(&d);
    d.key(Key::ArrowRight, Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(ticks(&d, "pocket", "snare"), [240, 1680, 2640]);
    let t = token(&d);
    d.key(Key::ArrowLeft, Modifiers::SHIFT);
    settle(&mut d, &t);
    assert_eq!(ticks(&d, "pocket", "snare"), [0, 1440, 2400]);
    // Ctrl+X cuts snare steps cleanly.
    let t = token(&d);
    d.key(Key::X, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(ticks(&d, "pocket", "snare").is_empty());
    // Digit 1 toggles mute on channel 1 (kick); Ctrl+2 solos channel 2 (snare).
    let t = token(&d);
    d.key(Key::Num1, Modifiers::NONE);
    settle(&mut d, &t);
    assert!(row(&d, "kick").mute);
    let t = token(&d);
    d.key(Key::Num2, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(!row(&d, "snare").mute && row(&d, "kick").mute && row(&d, "pad").mute);
    // Lock muted Velvet Pad, then Ctrl+` unmutes every unlocked channel while
    // leaving locked Velvet Pad muted.
    let t = token(&d);
    pause(&mut d);
    shift_click(&mut d, "rack-light-pad");
    settle(&mut d, &t);
    assert!(row(&d, "pad").locked && row(&d, "pad").mute);
    let t = token(&d);
    d.key(Key::Backtick, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(row(&d, "pad").mute);
    for id in ["kick", "snare", "hat", "keys", "bass", "pluck"] {
        assert!(!row(&d, id).mute, "{id} should be unmuted");
    }
    // Home resets horizontal step scroll to 0.
    let t = token(&d);
    d.app
        .fl_edit(json!({"op":"notes","pattern":"pocket","set":{"late":
        {"channel":"hat","tick":47 * STEP,"duration":STEP,"pitch":60,"velocity":90}}}));
    settle(&mut d, &t);
    let origin_x = at(&d, "steps-hat-0").x;
    click(&mut d, "rack-scroll-right");
    assert!(at(&d, "steps-hat-0").x < origin_x - 20.);
    d.key(Key::Home, Modifiers::NONE);
    d.frame(vec![]);
    assert!((at(&d, "steps-hat-0").x - origin_x).abs() < 0.5);
    // Delete key deletes the selected channel when focused.
    pause(&mut d);
    click(&mut d, "rack-select-pluck");
    let t = token(&d);
    d.key(Key::Delete, Modifiers::NONE);
    settle(&mut d, &t);
    assert!(data(&d).view.rack.iter().all(|c| c.id != "pluck"));
}

#[test]
fn graph_editor_main_swing_and_pattern_length_controls() {
    let mut d = pocket();
    click(&mut d, "rack-select-kick");
    // Ctrl+K opens the inline Graph editor drawer.
    d.key(Key::K, Modifiers::COMMAND);
    for _ in 0..4 {
        d.frame(vec![]);
    }
    assert!(d.app.pages.probes.contains_key("graph-tab-velocity"));
    assert!(d.app.pages.probes.contains_key("graph-bar-0"));
    // Clicking low on bar 0 lowers kick-0's velocity in one edit.
    let bar0 = at(&d, "graph-bar-0");
    let low = bar0 + vec2(0., 30.);
    let t = token(&d);
    d.motion(low);
    d.button(low, true);
    d.button(low, false);
    settle(&mut d, &t);
    let vel = events(&d, "pocket")["kick-0"].velocity;
    assert!((1..50).contains(&vel), "velocity={vel}");
    // Switching to Pan and clicking high on bar 0 pans kick-0 right.
    click(&mut d, "graph-tab-pan");
    let high = at(&d, "graph-bar-0") - vec2(0., 30.);
    let t = token(&d);
    d.motion(high);
    d.button(high, true);
    d.button(high, false);
    settle(&mut d, &t);
    let pan = events(&d, "pocket")["kick-0"].pan;
    assert!(pan > 40, "pan={pan}");
    // Esc cancels a Graph editor drag without saving.
    click(&mut d, "graph-tab-pitch");
    let t = token(&d);
    let top = at(&d, "graph-bar-0") - vec2(0., 32.);
    d.motion(top);
    d.button(top, true);
    d.key(Key::Escape, Modifiers::NONE);
    d.button(top, false);
    (0..5).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    assert_eq!(events(&d, "pocket")["kick-0"].pitch, 60);
    // Main swing knob: vertical drag up raises swing, Esc cancels without
    // saving, and double-click resets to 0%.
    pause(&mut d);
    let knob = at(&d, "rack-swing");
    let t = token(&d);
    d.motion(knob);
    d.button(knob, true);
    d.motion(knob - vec2(0., 70.));
    d.button(knob - vec2(0., 70.), false);
    settle(&mut d, &t);
    let raised = data(&d).view.swing;
    assert!(raised > 0.25 && raised <= 1.0, "swing={raised}");
    // Esc cancels a swing knob drag.
    pause(&mut d);
    let t = token(&d);
    d.motion(knob);
    d.button(knob, true);
    d.motion(knob - vec2(0., 40.));
    d.key(Key::Escape, Modifiers::NONE);
    d.button(knob - vec2(0., 40.), false);
    (0..5).for_each(|_| d.frame(vec![]));
    assert_eq!(token(&d), t);
    assert!((data(&d).view.swing - raised).abs() < 1e-6);
    // Double-click resets the swing knob to 0%.
    pause(&mut d);
    let t = token(&d);
    pages::double_click(&mut d, "rack-swing");
    settle(&mut d, &t);
    assert!(data(&d).view.swing.abs() < 1e-6);
    // Pattern length box right-click menu switches between explicit steps and Auto.
    right_click(&mut d, "rack-pattern-length");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "rack-patlen-2");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.patterns["pocket"].length_steps, Some(32));
    pause(&mut d);
    right_click(&mut d, "rack-pattern-length");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "rack-patlen-auto");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.patterns["pocket"].length_steps, None);
    // Step / Piano roll overview toggle shows mini Piano roll for step channels.
    click(&mut d, "rack-overview-toggle");
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(d.app.pages.probes.contains_key("rack-preview-kick"));
    click(&mut d, "rack-overview-toggle");
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("rack-preview-kick"));
    // Cut itself menu item assigns a free cut group and toggles off again.
    pause(&mut d);
    let t = token(&d);
    menu_item(&mut d, "hat", "cut-itself");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "hat").cut_self, row(&d, "hat").cut_by),
        (Some(1), Some(1))
    );
    pause(&mut d);
    let t = token(&d);
    menu_item(&mut d, "hat", "cut-itself");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "hat").cut_self, row(&d, "hat").cut_by),
        (None, None)
    );
}

#[test]
fn filter_groups_create_assign_rename_delete_and_filter_rows() {
    let mut d = pocket();
    // Default filter is All: all 7 channels are shown.
    assert!(d.app.pages.probes.contains_key("rack-filter"));
    assert!(d.app.pages.probes.contains_key("rack-button-kick"));
    assert!(d.app.pages.probes.contains_key("rack-button-keys"));

    // Right-click the filter selector -> Add filter group… -> create "Drums".
    right_click(&mut d, "rack-filter");
    d.frame(vec![]);
    click(&mut d, "rack-filter-add");
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    d.frame(vec![Input::Text("Drums".into())]);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.filter_groups, vec!["Drums"]);
    // Active view switched to the new empty "Drums" group, so existing rows are hidden.
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("rack-button-kick"));

    // Switch back to All via the filter dropdown.
    click(&mut d, "rack-filter");
    d.frame(vec![]);
    click(&mut d, "rack-filter-all");
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(d.app.pages.probes.contains_key("rack-button-kick"));
    assert!(d.app.pages.probes.contains_key("rack-button-keys"));

    // Select Kick and Snare, press Alt+G (Group selected…) -> assign to "Drums".
    click(&mut d, "rack-select-kick");
    pause(&mut d);
    shift_click(&mut d, "rack-select-snare");
    d.key(Key::G, Modifiers::ALT);
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    d.frame(vec![Input::Text("Drums".into())]);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    // Only Kick and Snare are visible in "Drums".
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(d.app.pages.probes.contains_key("rack-button-kick"));
    assert!(d.app.pages.probes.contains_key("rack-button-snare"));
    assert!(!d.app.pages.probes.contains_key("rack-button-hat"));
    assert!(!d.app.pages.probes.contains_key("rack-button-keys"));

    // PageUp cycles back to Unsorted (showing Hat & instruments, hiding Kick & Snare).
    d.key(Key::PageUp, Modifiers::NONE);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(!d.app.pages.probes.contains_key("rack-button-kick"));
    assert!(d.app.pages.probes.contains_key("rack-button-hat"));
    assert!(d.app.pages.probes.contains_key("rack-button-keys"));

    // PageDown returns to "Drums".
    d.key(Key::PageDown, Modifiers::NONE);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(d.app.pages.probes.contains_key("rack-button-kick"));
    assert!(!d.app.pages.probes.contains_key("rack-button-keys"));

    // Right-click filter selector -> Rename filter group… -> rename "Drums" to "Kit".
    right_click(&mut d, "rack-filter");
    d.frame(vec![]);
    click(&mut d, "rack-filter-rename");
    d.frame(vec![]);
    d.frame(vec![]);
    let t = token(&d);
    d.key(Key::A, Modifiers::COMMAND);
    d.key(Key::Backspace, Modifiers::NONE);
    d.frame(vec![Input::Text("Kit".into())]);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.filter_groups, vec!["Kit"]);
    assert_eq!(row(&d, "kick").group.as_deref(), Some("Kit"));
    assert_eq!(row(&d, "snare").group.as_deref(), Some("Kit"));

    // Middle-click on filter selector also opens Rename for the active custom group.
    let fpos = at(&d, "rack-filter");
    d.motion(fpos);
    d.frame(vec![Input::PointerButton {
        pos: fpos,
        button: PointerButton::Middle,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    d.frame(vec![Input::PointerButton {
        pos: fpos,
        button: PointerButton::Middle,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    d.frame(vec![]);
    let t = token(&d);
    d.key(Key::A, Modifiers::COMMAND);
    d.frame(vec![Input::Text("Perc".into())]);
    d.key(Key::Enter, Modifiers::NONE);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.filter_groups, vec!["Perc"]);
    assert_eq!(row(&d, "kick").group.as_deref(), Some("Perc"));
    assert_eq!(row(&d, "snare").group.as_deref(), Some("Perc"));

    // Right-click filter selector -> Delete filter group: removes "Perc", keeps
    // all 7 channels, moves Kick & Snare back to Unsorted, and switches to All.
    right_click(&mut d, "rack-filter");
    d.frame(vec![]);
    let t = token(&d);
    click(&mut d, "rack-filter-delete");
    settle(&mut d, &t);
    assert!(data(&d).view.filter_groups.is_empty());
    assert_eq!(data(&d).view.rack.len(), 7);
    assert_eq!(row(&d, "kick").group, None);
    assert_eq!(row(&d, "snare").group, None);
    d.app.pages.probes.clear();
    d.frame(vec![]);
    assert!(d.app.pages.probes.contains_key("rack-button-kick"));
    assert!(d.app.pages.probes.contains_key("rack-button-keys"));
}

#[test]
fn film_the_channel_rack() {
    // Stills of the Channel rack for review with PHILOOP_TRACE_DIR: FL
    // Studio's empty project, as in Philip's FL, then After Hours with
    // Pocket's steps and with Glass's notes.
    let mut d = super::untitled::launch();
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-rack-empty", 0).snap(&mut d, "");
    let mut d = pocket();
    d.app.select_channel("kick");
    d.frame(vec![Input::PointerGone]);
    let mut film = pages::motion::Film("fl-rack", 0);
    film.snap(&mut d, "");
    d.app.select_pattern("glass");
    d.frame(vec![Input::PointerGone]);
    film.snap(&mut d, "");
}
