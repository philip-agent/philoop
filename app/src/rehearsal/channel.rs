//! The channel settings windows' rehearsals: a Sampler's sample, Load…
//! and drops, the top row's light, knobs and mixer track, an instrument's
//! controls and Graph tab, and Sound source and controls… with the reads
//! it waits for.
use super::pages::{self, at, click, motion, saved, settle, token};
use super::rack::{grow, lock_writer, texts};
use super::*;
use crate::windows::Win;
use std::sync::mpsc::{channel, Receiver, Sender};

fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

fn row<'a>(d: &'a Desktop, id: &str) -> &'a philoop::RackRow {
    data(d).view.rack.iter().find(|c| c.id == id).unwrap()
}

fn open_window(d: &mut Desktop, id: &str) {
    d.app.open_window(Win::Channel(id.into()));
    for _ in 0..3 {
        d.frame(vec![]);
    }
}

fn drag(d: &mut Desktop, key: &str, by: Vec2) {
    d.frame(vec![]);
    let from = at(d, key);
    d.motion(from);
    d.button(from, true);
    d.motion(from + by);
    d.button(from + by, false);
    d.frame(vec![]);
    d.check();
}

/// A short stereo WAV at the song's rate.
fn wav(path: &std::path::Path, frames: usize) {
    std::fs::write(
        path,
        philoop::listen::wav(48000, &vec![[0.5, 0.5]; frames], false).unwrap(),
    )
    .unwrap();
}

#[test]
fn a_samplers_window_names_its_insert_and_takes_a_dropped_sample() {
    let mut d = super::untitled::launch();
    // FL Studio's empty project's Sampler, as FL titles it.
    open_window(&mut d, "sampler");
    let shown = texts(&mut d);
    for text in [
        "Sampler (Master)",
        "File",
        "(none)",
        "ON",
        "PAN",
        "VOL",
        "TRACK",
    ] {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    let mut d = pages::open();
    let hat = Win::Channel("hat".into());
    open_window(&mut d, "hat");
    // After Hours names each insert after its channel.
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Hat (Hat)"), "{shown:?}");
    // A WAV dropped on it becomes the Sampler's sample.
    let wav_path = d.dir.path().join("Ride.wav");
    wav(&wav_path, 2400);
    let r = d.app.fl.windows.rect(&hat).unwrap();
    let t = token(&d);
    d.files(Some(r.center()), &[wav_path], true);
    d.wait(|a| {
        !a.pending()
            && !a.reloading
            && a.song.as_ref().unwrap().token != t
            && sample_of(a) == Some("Ride".into())
    });
    // One edit, which Undo takes back.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(sample_of(&d.app).as_deref(), Some("Hat"));
}

fn sample_of(a: &Studio) -> Option<String> {
    let d = a.song.as_ref().unwrap().pages.as_ref().unwrap();
    d.view
        .rack
        .iter()
        .find(|c| c.id == "hat")
        .unwrap()
        .sample
        .clone()
}

#[test]
fn a_samplers_window_loads_a_sample_and_shows_its_length() {
    let mut d = pages::open();
    open_window(&mut d, "kick");
    let shown = texts(&mut d);
    for text in [
        "Kick (Kick)",
        "Kick",
        "Length 0.400 s · 19200 frames",
        "C5 plays the sample at its own pitch.",
    ] {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    // Load… asks for a WAV, here the test's, as one edit.
    let clap = d.dir.path().join("Clap.wav");
    wav(&clap, 12000);
    d.app.probes.wav_path = Some(clap);
    let t = token(&d);
    click(&mut d, "load-sample-kick");
    settle(&mut d, &t);
    saved(&mut d);
    assert_eq!(row(&d, "kick").sample.as_deref(), Some("Clap"));
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Length 0.250 s · 12000 frames"));
    // Its notes now play the clap, as a fresh render does.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").sample.as_deref(), Some("Kick"));
}

#[test]
fn the_top_row_mutes_rides_and_routes_like_the_rack() {
    use philoop_music::mixer::{
        default_channel_volume, fl_volume_gain, DEFAULT_CHANNEL_VOLUME_NORM,
    };
    let mut d = pages::open();
    open_window(&mut d, "snare");
    // The ON light mutes, as one edit.
    let t = token(&d);
    click(&mut d, "channel-light-snare");
    settle(&mut d, &t);
    assert!(row(&d, "snare").mute);
    // The volume knob rides live along FL's volume taper and saves on release.
    let t = token(&d);
    let knob = at(&d, "channel-volume-snare");
    d.motion(knob);
    d.button(knob, true);
    d.motion(knob + vec2(0., 20.));
    d.motion(knob + vec2(0., 40.));
    assert_eq!(token(&d), t);
    d.button(knob + vec2(0., 40.), false);
    settle(&mut d, &t);
    let expected = fl_volume_gain(DEFAULT_CHANNEL_VOLUME_NORM - 40. / 200.);
    assert!(
        (row(&d, "snare").volume - expected).abs() < 0.01,
        "{} vs {expected}",
        row(&d, "snare").volume
    );
    // TRACK drags to an insert, and the title follows it.
    let t = token(&d);
    let track = at(&d, "channel-track-snare") - vec2(8., 0.);
    d.motion(track);
    d.button(track, true);
    d.motion(track - vec2(0., 4.));
    d.motion(track - vec2(0., 12.));
    d.button(track - vec2(0., 12.), false);
    settle(&mut d, &t);
    assert_eq!(row(&d, "snare").insert, "5");
    let shown = texts(&mut d);
    assert!(shown.iter().any(|t| t == "Snare (Velvet Pad)"), "{shown:?}");
    for _ in 0..3 {
        let t = token(&d);
        d.key(Key::Z, Modifiers::COMMAND);
        settle(&mut d, &t);
    }
    let snare = row(&d, "snare");
    assert_eq!((snare.mute, snare.insert.as_str()), (false, "2"));
    assert!((snare.volume - default_channel_volume()).abs() < 1e-9);
}

#[test]
fn the_graph_tab_shows_the_signal_flow_and_edits_a_patch_control() {
    let mut d = pages::open();
    open_window(&mut d, "keys");
    click(&mut d, "tab-graph-keys");
    let shown = texts(&mut d);
    for text in [
        "Glass Keys",
        "native",
        "colour",
        "patch",
        "Master",
        "Stereo out",
    ] {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    let brightness = |d: &Desktop| {
        data(d).score["effects"]["colour"]["graph"]["nodes"]["Brightness"]["value"]
            .as_f64()
            .unwrap()
    };
    // A drag of the Colour lowpass's Brightness is one edit.
    let t = token(&d);
    drag(&mut d, "node-colour-Brightness", vec2(-50., 0.));
    settle(&mut d, &t);
    assert!((brightness(&d) - 3599.5).abs() < 0.01, "{}", brightness(&d));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(brightness(&d), 3600.);
    // The Controls tab shows the instrument's parameters.
    d.app.pages.probes.remove("inspect-sound");
    click(&mut d, "tab-controls-keys");
    assert!(d.app.pages.probes.contains_key("inspect-sound"));
}

#[test]
fn stock_default_release_pin_and_drag() {
    let mut d = pages::open();
    let prior = token(&d);
    d.app.page_write(json!({"op":"arrange","edits":[
        {"path":["tracks","8"],"value":{"instruments":["low"],"name":"Bass Synth"}},
        {"path":["instruments","low"],"value":{"op":"stock","params":{"attack":0.005}}},
        {"path":["playlist","channels","low"],"value":{"name":"Bass Synth","position":7,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
        {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["attack"]}},
        {"path":["playlist","patterns","riff"],"value":{"name":"Answer","events":{"root":
            {"channel":"low","tick":0,"duration":240,"velocity":100,"pitch":36}}}},
        {"path":["playlist","placements","line"],"value":{"pattern":"riff","tick":0,"track":3}}
    ]}));
    settle(&mut d, &prior);
    let path = d.dir.path().join("test.sqlite");
    let ws = d.workspace();
    let base = philoop::snapshot(&ws, None).unwrap();
    let original = d.reference();
    let mut film = motion::Film("panel", 0);
    // Its channel button opens its window, and selects it with its insert.
    grow(&mut d, 370., 290.);
    click(&mut d, "rack-button-low");
    assert_eq!(d.app.fl.insert, "8");
    film.snap(&mut d, "Bass Synth · tailored attack control");
    click(&mut d, "more-parameters");
    for _ in 0..15 {
        d.frame(vec![]);
    }
    let t = token(&d);
    assert_eq!(base["token"], t);
    assert!(original == d.reference());
    assert!(base["score"]["instruments"]["low"]["params"]
        .get("release")
        .is_none());
    film.snap(&mut d, "More parameters · defaults shown without edits");
    click(&mut d, "pin-release");
    settle(&mut d, &t);
    let pinned = philoop::snapshot(&ws, None).unwrap();
    assert_eq!(
        pinned["score"]["playlist"]["panels"]["low"]["pins"],
        json!(["attack", "release"])
    );
    assert_eq!(pinned["score"]["instruments"], base["score"]["instruments"]);
    assert!(original == d.reference());
    film.snap(&mut d, "Pinned release · identical full mix");
    let t = token(&d);
    drag(&mut d, "param-release", vec2(54., 0.));
    settle(&mut d, &t);
    let changed = d.reference();
    assert!(changed[..6000] == original[..6000]);
    assert!(changed[10800..13000] != original[10800..13000]);
    film.snap(
        &mut d,
        "Release lengthened · new tail audible after frame 10800",
    );
    d.save_song();
    for (key, want) in [(Key::Z, &original), (Key::Y, &changed), (Key::Z, &original)] {
        d.app.send(json!({"op":"open","path":path}));
        d.wait(|a| !a.opening() && !a.reloading && !a.bridge.unsettled());
        click(&mut d, "rack-button-low");
        assert!(d.app.fl.windows.is_visible(&Win::Channel("low".into())));
        let before = token(&d);
        eprintln!(
            "Reopened for {key:?}, undo {:?} redo {:?}",
            d.app.pages.history(true),
            d.app.pages.history(false)
        );
        assert!(d.app.pages.can_reverse(key == Key::Z));
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &before);
        assert!(d.reference() == *want);
        d.save_song();
    }
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["score"],
        pinned["score"]
    );
    eprintln!("Unwritten release exposed and pinned. Attack unchanged for 6000 frames. Undo and Redo matched all 768000 frames on reopen.");
}

#[test]
#[ignore = "Run explicitly with the reviewed typed compiler"]
fn typed_flare_default_control_on_real_panel() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut agent = philoop::Desk::default();
    let mut call = |cmd: Value| agent.request(&cmd, false).unwrap();
    let new = call(json!({"op":"new","path":path,"playlist":true,"bpm":120}));
    let spec = philoop::typed::template("instrument").unwrap();
    let typed: philoop_engine::processor::Spec = serde_json::from_value(spec.clone()).unwrap();
    let build =
        |id: &str| json!({"id":id,"spec":spec,"authorized_digest":typed.digest(),"params":{}});
    let channel = |name: &str, position: u64| json!({"name":name,"position":position,"volume":1.0,"pan":0.0,"mute":false,"solo":false});
    // Two Flare channels through one insert, each with its own panel.
    let built = call(
        json!({"op":"change","token":new["token"],"processors":[build("low"),build("bright")],"edits":[
            {"path":["tracks","1"],"value":{"name":"Two voices","instruments":["low","bright"]}},
            {"path":["playlist","channels","low"],"value":channel("Bass Synth", 1)},
            {"path":["playlist","channels","bright"],"value":channel("Answer", 2)},
            {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["edge"]}},
            {"path":["playlist","panels","bright"],"value":{"name":"Answer","pins":[]}},
            {"path":["playlist","patterns","phrase"],"value":{"name":"Phrase","events":{"x":
                {"channel":"low","tick":0,"duration":960,"pitch":43,"velocity":80}}}},
            {"path":["playlist","placements","first"],"value":{"pattern":"phrase","tick":0,"track":1}}
        ]}),
    );
    let opened = call(json!({"op":"inspect"}));
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":path,"work_root":dir.path().join("Working")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    let mut film = motion::Film("flare", 0);
    let enter = |d: &mut Desktop| {
        d.wait(|s| !s.opening() && !s.reloading && !s.bridge.unsettled());
        for id in built["identities"].as_array().unwrap() {
            d.app.send(json!({"op":"authorize","identity":id}));
            saved(d);
        }
        // Each channel's window, side by side.
        open_window(d, "low");
        open_window(d, "bright");
        let r = d
            .app
            .fl
            .windows
            .rect(&Win::Channel("bright".into()))
            .unwrap();
        let bar = pos2(r.center().x, r.top() + 13.);
        d.motion(bar);
        d.button(bar, true);
        d.motion(bar + vec2(20., 0.));
        d.motion(bar + vec2(460., 0.));
        d.button(bar + vec2(460., 0.), false);
        d.frame(vec![]);
    };
    let view = |d: &Desktop, id: &str| {
        let node = &data(d).score["instruments"][id];
        let projection = node.to_string();
        for key in ["source", "artifact", "dependencies", "compiler", "identity"] {
            assert!(!projection.contains(key), "{projection}");
        }
        let controls = philoop_music::playlist::instrument_controls(node);
        assert!(!controls.contains_key("freq") && !controls.contains_key("gate"));
        controls["edge"].as_f64().unwrap()
    };
    let hear = |d: &mut Desktop| {
        d.app.position = 0;
        d.space();
        d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
        let audio = d.pull(8192);
        d.space();
        saved(d);
        audio
    };
    enter(&mut d);
    assert!((view(&d, "low") - 0.3).abs() < 1e-6);
    assert!((view(&d, "bright") - 0.3).abs() < 1e-6);
    assert!(d.app.pages.probes.contains_key("param-low-edge"));
    let original = hear(&mut d);
    assert!(original.iter().flatten().any(|v| v.abs() > 0.01));
    film.snap(&mut d, "Agent-created Flare · pinned edge defaults to 0.3");
    click(&mut d, "more-bright");
    for _ in 0..15 {
        d.frame(vec![]);
    }
    assert!(d.app.pages.probes.contains_key("param-bright-edge"));
    assert_eq!(token(&d), opened["token"]);
    let t = token(&d);
    click(&mut d, "pin-bright-edge");
    settle(&mut d, &t);
    let pinned = call(json!({"op":"inspect"}));
    assert_eq!(
        pinned["score"]["instruments"],
        opened["score"]["instruments"]
    );
    assert_eq!(
        pinned["score"]["playlist"]["panels"]["bright"]["pins"],
        json!(["edge"])
    );
    assert!(hear(&mut d) == original);
    film.snap(
        &mut d,
        "Second sparse instrument pinned · both parameter maps still empty",
    );
    let t = token(&d);
    let lock = lock_writer(&d);
    drag(&mut d, "param-low-edge", vec2(43., 0.));
    assert!(d.app.pages.saves.active());
    let edge = view(&d, "low");
    assert!(edge > 0.3);
    assert!((view(&d, "bright") - 0.3).abs() < 1e-6);
    assert_eq!(token(&d), t);
    film.snap(
        &mut d,
        "Saving · edited edge shown while the second voice keeps its own default",
    );
    drop(lock);
    settle(&mut d, &t);
    let saved = call(json!({"op":"inspect"}));
    assert_eq!(saved["score"]["instruments"]["low"]["params"]["edge"], edge);
    assert_eq!(saved["score"]["instruments"]["bright"]["params"], json!({}));
    let changed = hear(&mut d);
    assert!(changed != original);
    let render = call(json!({"op":"preview","token":saved["token"],"start":0,"stop":8192}));
    let expected: Vec<[f32; 2]> =
        serde_json::from_value(render["targets"][render["target"].as_str().unwrap()].clone())
            .unwrap();
    compare(&changed, &expected);
    d.save_song();
    for (key, want) in [(Key::Z, &original), (Key::Y, &changed)] {
        d.app.send(json!({"op":"open","path":path}));
        enter(&mut d);
        let prior = token(&d);
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &prior);
        let shown = view(&d, "low");
        assert!((shown - if key == Key::Z { 0.3 } else { edge }).abs() < 1e-6);
        compare(&hear(&mut d), want);
        d.save_song();
        film.snap(
            &mut d,
            &format!("Reopened · Ctrl+{key:?} · edge {shown:.3} · 8192 reference frames match"),
        );
    }
}

// Sound source and controls… from Glass Keys' window: the interval after
// the worker receives a source request.

/// After Hours with Pocket current, a rack showing every channel and
/// Glass Keys' window beside it, on its Controls tab.
fn controls() -> Desktop {
    let mut d = pages::open();
    d.app.select_pattern("pocket");
    grow(&mut d, 370., 270.);
    open_window(&mut d, "keys");
    d
}

fn hold(d: &mut Desktop) -> (Sender<Event>, Receiver<Event>) {
    let (tx, rx) = channel();
    (tx, std::mem::replace(&mut d.app.bridge.events, rx))
}

fn next(rx: &Receiver<Event>) -> Event {
    rx.recv_timeout(Duration::from_secs(10)).unwrap()
}

fn inspect(d: &mut Desktop, rx: &Receiver<Event>) -> Event {
    click(d, "inspect-sound");
    assert!(d.app.bench.busy);
    let reply = next(rx);
    assert!(reply.studio.is_some() && reply.inspection_id.is_some());
    reply
}

fn hits(d: &Desktop) -> usize {
    data(d).playlist.patterns["pocket"].events.len()
}

#[test]
fn a_real_slow_read_does_not_block_the_next_hit() {
    let mut d = controls();
    click(&mut d, "steps-kick-2");
    saved(&mut d);
    assert_eq!(hits(&d), 14);
    let db = rusqlite::Connection::open(d.workspace()).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    click(&mut d, "inspect-sound");
    assert!(d.app.bench.busy);
    // Leaving Glass Keys' controls for its Graph tab drops the read, and the
    // next step shows at once.
    click(&mut d, "tab-graph-keys");
    click(&mut d, "steps-kick-3");
    assert_eq!(hits(&d), 15);
    assert!(!d.app.bench.busy && d.app.pending());
    drop(db);
    saved(&mut d);
    assert_eq!(hits(&d), 15);
    assert!(d.app.dialog == Dialog::None && d.app.unconfirmed.is_empty());
    d.key(Key::Z, Modifiers::COMMAND);
    saved(&mut d);
    assert_eq!(hits(&d), 14);
}

#[test]
fn leaving_after_dispatch_of_a_deferred_read_keeps_the_next_beat_during_play() {
    let mut d = controls();
    // PAT loops Pocket, and its new steps play as it loops.
    d.key(Key::L, Modifiers::NONE);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.pull(4096);
    let lock = lock_writer(&d);
    let (tx, rx) = hold(&mut d);
    for key in ["steps-kick-2", "tab-controls-keys", "inspect-sound"] {
        click(&mut d, key);
    }
    assert!(d.app.playing && !d.app.bench.busy);
    drop(lock);
    let saved_hit = next(&rx);
    assert!(saved_hit.direct);
    tx.send(saved_hit).unwrap();
    d.wait(|s| s.bench.busy);
    let read = next(&rx);
    assert!(read.studio.is_some());
    // The first new step comes after the playhead. Its receipt leaves the
    // clock running as the stale read arrives.
    assert!(d.app.playing);
    assert_eq!(d.status()["frame"], 4096);
    d.pull(4096);
    let lock = lock_writer(&d);
    click(&mut d, "tab-graph-keys");
    click(&mut d, "steps-kick-3");
    assert_eq!(hits(&d), 15);
    d.pull(512);
    tx.send(read).unwrap();
    d.frame(vec![]);
    assert!(d.app.playing && d.app.dialog == Dialog::None);
    drop(lock);
    d.app.bridge.events = rx;
    saved(&mut d);
    assert!(d.app.dialog == Dialog::None && d.app.playing);
    assert_eq!(hits(&d), 15);
    let reference = d.pattern_loop("pocket", 56704);
    assert_eq!(d.status()["frame"], 8704);
    compare(&d.pull(48000), &reference[8704..56704]);
    assert_eq!(d.status()["gaps"], 0);
    assert_eq!(d.status()["missed"], 0);
    d.space();
}

#[test]
fn inspection_waits_without_a_modal_and_follows_only_the_requested_track() {
    for switch in [true, false] {
        let mut d = controls();
        let writer = lock_writer(&d);
        for key in ["steps-kick-2", "inspect-sound"] {
            click(&mut d, key);
        }
        assert!(d.app.pending() && !d.app.editing_paused());
        assert!(d.app.dialog == Dialog::None);
        if switch {
            // Selecting Velvet Pad in the rack selects its insert instead.
            click(&mut d, "rack-select-pad");
        }
        drop(writer);
        saved(&mut d);
        assert_eq!(hits(&d), 14);
        if switch {
            assert!(d.app.dialog == Dialog::None);
        } else {
            assert!(d.app.dialog == Dialog::Sources);
            assert!(d.app.bench.bass.is_some());
        }
    }
}

#[test]
fn track_switch_on_the_reply_frame_wins() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let read = inspect(&mut d, &rx);
    let pad = at(&d, "rack-select-pad");
    d.motion(pad);
    d.button(pad, true);
    tx.send(read).unwrap();
    d.button(pad, false);
    d.app.bridge.events = rx;
    saved(&mut d);
    let s = d.app.song.as_ref().unwrap();
    assert_eq!(s.tracks[d.app.track(s)].name, "Velvet Pad");
    assert!(d.app.dialog == Dialog::None && !d.app.bench.busy);
}

#[test]
fn exiting_and_returning_or_clicking_again_cannot_revive_the_old_read() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let old = inspect(&mut d, &rx);
    click(&mut d, "tab-graph-keys");
    click(&mut d, "tab-controls-keys");
    let mut cancelled = inspect(&mut d, &rx);
    click(&mut d, "inspect-sound");
    assert!(!d.app.bench.busy);
    let active = inspect(&mut d, &rx);
    tx.send(old).unwrap();
    d.frame(vec![]);
    assert!(d.app.bench.busy && d.app.dialog == Dialog::None);
    tx.send(active).unwrap();
    d.frame(vec![]);
    assert!(!d.app.bench.busy && d.app.dialog == Dialog::Sources);
    let source = d.app.bench.source.clone();
    let status = d.app.status.clone();
    // A stale failure must not obscure a newer successful inspection.
    cancelled.studio = None;
    cancelled.studio_error = Some("stale failure".into());
    cancelled.status = Some("wrong status".into());
    tx.send(cancelled).unwrap();
    d.frame(vec![]);
    d.app.bridge.events = rx;
    assert!(d.app.bench.error.is_empty() && d.app.dialog == Dialog::Sources);
    assert_eq!(d.app.bench.source, source);
    assert_eq!(d.app.status, status);
    assert!(!d.app.bridge.unsettled());
}

#[test]
fn switching_project_allows_a_new_inspection_with_the_same_track_id() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let old = inspect(&mut d, &rx);
    let path = d.dir.path().join("another.sqlite");
    d.app.send(json!({
        "op": "new",
        "playlist": true,
        "demo": true,
        "bpm": 120,
        "path": path,
        "work_root": d.dir.path().join("Working"),
    }));
    d.check();
    let opened = next(&rx);
    assert!(opened.opened);
    tx.send(opened).unwrap();
    d.wait(|s| !s.opening() && !s.reloading);
    assert_eq!(d.app.saved_path, Some(path.canonicalize().unwrap()));
    // The new song's Glass Keys has the same ID and insert.
    open_window(&mut d, "keys");
    let new = inspect(&mut d, &rx);
    tx.send(old).unwrap();
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::None && d.app.bench.busy);
    tx.send(new).unwrap();
    d.frame(vec![]);
    d.app.bridge.events = rx;
    saved(&mut d);
    assert!(d.app.dialog == Dialog::Sources && d.app.bench.bass.is_some());
}

#[test]
fn close_drains_the_cancelled_read_without_opening_a_panel() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let read = inspect(&mut d, &rx);
    assert!(d.draw_frame(vec![], true));
    assert!(d.app.closing && !d.app.bench.busy);
    tx.send(read).unwrap();
    d.frame(vec![]);
    d.app.bridge.events = rx;
    assert!(!d.app.closing && d.app.dialog == Dialog::None);
    assert!(!d.draw_frame(vec![], true));
}

#[test]
fn a_held_fader_finishes_before_opening_the_updated_sound() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let read = inspect(&mut d, &rx);
    let before = token(&d);
    // Glass Keys' volume knob is held as the read arrives.
    let start = at(&d, "channel-volume-keys");
    d.motion(start);
    d.button(start, true);
    tx.send(read).unwrap();
    let end = start + vec2(0., 32.);
    d.motion(end);
    assert!(d.app.dialog == Dialog::None);
    d.app.bridge.events = rx;
    d.button(end, false);
    saved(&mut d);
    assert!(row(&d, "keys").volume < 1.);
    assert_ne!(token(&d), before);
    assert!(d.app.dialog == Dialog::Sources && d.app.bench.bass.is_some());
    assert!(d.app.bench.save_controls.is_some());
}

#[test]
fn a_peer_advance_invalidates_the_original_read() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let read = inspect(&mut d, &rx);
    let path = d.workspace();
    let mut peer = philoop::Desk::default();
    peer.request(&json!({"op":"open","path":path}), false)
        .unwrap();
    let changed = peer
        .request(
            &json!({"op":"insert","token":token(&d),"insert":"master","pan":0.25}),
            false,
        )
        .unwrap();
    d.wait(|s| s.song.as_ref().unwrap().token == changed["token"]);
    tx.send(read).unwrap();
    d.frame(vec![]);
    d.app.bridge.events = rx;
    saved(&mut d);
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(data(&d).score["tracks"]["backing"]["pan"], 0.25);
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["token"],
        changed["token"]
    );
}

#[test]
fn the_requested_read_still_reports_a_failure_and_can_be_retried() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let mut reply = inspect(&mut d, &rx);
    reply.studio = None;
    reply.studio_error = Some("read failed".into());
    tx.send(reply).unwrap();
    d.frame(vec![]);
    d.app.bridge.events = rx;
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("read failed")));
    assert!(!d.app.bench.busy && !d.app.bridge.unsettled());
    d.frame(vec![]);
    d.key(Key::Escape, Modifiers::NONE);
    click(&mut d, "inspect-sound");
    saved(&mut d);
    assert!(d.app.dialog == Dialog::Sources && d.app.bench.bass.is_some());
}

#[test]
fn sampler_waveform_dsp_toggles_trim_pitch_and_cut_itself() {
    let mut d = pages::open();
    open_window(&mut d, "kick");
    assert!(data(&d)
        .view
        .sampler_waves
        .get("kick")
        .is_some_and(|w| !w.is_empty()));
    let wave_center = at(&d, "sampler-wave-kick");
    let wave_balance = |d: &mut Desktop| -> (usize, f32, f32) {
        let mut count = 0usize;
        let (mut left_sum, mut right_sum) = (0.0f32, 0.0f32);
        let mut visit = |shape: &Shape| {
            if let Shape::LineSegment {
                points: [a, b],
                stroke,
            } = shape
            {
                if stroke.color == rgb(0xa8d4e6) && (a.x - b.x).abs() < 0.5 {
                    let h = (b.y - a.y).abs();
                    count += 1;
                    if a.x < wave_center.x {
                        left_sum += h;
                    } else {
                        right_sum += h;
                    }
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
        (count, left_sum, right_sum)
    };
    // Kick's transient sits at the start, so forward waveform is taller on the left.
    let (bars, left_h, right_h) = wave_balance(&mut d);
    assert!(bars >= 50, "expected drawn waveform bars, got {bars}");
    assert!(left_h > right_h * 1.5, "forward {left_h} vs {right_h}");
    // Reverse flips both Sampler state and the drawn waveform direction.
    let t = token(&d);
    click(&mut d, "sampler-reverse-kick");
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].reverse);
    let shown = texts(&mut d);
    assert!(shown.iter().any(|s| s.contains("REV")), "{shown:?}");
    let (_, rev_left, rev_right) = wave_balance(&mut d);
    assert!(
        rev_right > rev_left * 1.5,
        "reversed {rev_left} vs {rev_right}"
    );
    // Normalize, Swap stereo and Reverse polarity each persist via `sampler`.
    let t = token(&d);
    click(&mut d, "sampler-normalize-kick");
    settle(&mut d, &t);
    let s = &data(&d).playlist.samplers["kick"];
    assert!(s.normalize && s.normalize_gain > 1.1, "{s:?}");
    let t = token(&d);
    click(&mut d, "sampler-swap-kick");
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].swap_stereo);
    let t = token(&d);
    click(&mut d, "sampler-invert-kick");
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].invert_phase);
    // Start offset and Length trim knobs commit on release; right-click resets Length.
    let t = token(&d);
    drag(&mut d, "sampler-start-kick", vec2(0., -50.));
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].start > 4000);
    let t = token(&d);
    drag(&mut d, "sampler-length-kick", vec2(0., 50.));
    settle(&mut d, &t);
    assert!(data(&d).playlist.samplers["kick"].length.is_some());
    let len_pos = at(&d, "sampler-length-kick");
    let t = token(&d);
    d.motion(len_pos);
    for pressed in [true, false] {
        d.frame(vec![
            Input::PointerMoved(len_pos),
            Input::PointerButton {
                pos: len_pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.samplers["kick"].length, None);
    // Pitch knob shifts cents within the Pitch range; Range selector adjusts semitones.
    let t = token(&d);
    drag(&mut d, "sampler-pitch-kick", vec2(0., -50.));
    settle(&mut d, &t);
    let cents = data(&d).playlist.samplers["kick"].pitch_cents;
    assert!((90..=110).contains(&cents), "pitch_cents={cents}");
    let range_pos = at(&d, "sampler-pitch-range-kick") - vec2(8., 0.);
    let t = token(&d);
    d.motion(range_pos);
    d.button(range_pos, true);
    d.motion(range_pos - vec2(0., 4.));
    d.motion(range_pos - vec2(0., 8.));
    d.button(range_pos - vec2(0., 8.), false);
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.samplers["kick"].pitch_range, 4);
    // Cut itself assigns a free cut group and toggles back off.
    let t = token(&d);
    click(&mut d, "channel-cut-itself-kick");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "kick").cut_self, row(&d, "kick").cut_by),
        (Some(1), Some(1))
    );
    let t = token(&d);
    click(&mut d, "channel-cut-itself-kick");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "kick").cut_self, row(&d, "kick").cut_by),
        (None, None)
    );
    // Shift+click on ON light locks mute state.
    let light = at(&d, "channel-light-kick");
    let t = token(&d);
    d.app.probes.modifiers = Modifiers::SHIFT;
    d.motion(light);
    for pressed in [true, false] {
        d.frame(vec![
            Input::PointerMoved(light),
            Input::PointerButton {
                pos: light,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::SHIFT,
            },
        ]);
    }
    d.app.probes.modifiers = Modifiers::NONE;
    settle(&mut d, &t);
    assert!(row(&d, "kick").locked);
    // Ctrl+L while Channel settings is focused routes the channel to the current Mixer insert.
    d.app.select_insert("11");
    let t = token(&d);
    d.key(Key::L, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(row(&d, "kick").insert, "11");
    // Instrument channels share the Miscellaneous Cut & Swing strip too.
    open_window(&mut d, "keys");
    let t = token(&d);
    click(&mut d, "channel-cut-itself-keys");
    settle(&mut d, &t);
    assert_eq!(
        (row(&d, "keys").cut_self, row(&d, "keys").cut_by),
        (Some(1), Some(1))
    );
}

#[test]
fn film_the_channel_windows() {
    // A Sampler's window and an instrument's side by side, for review with
    // PHILOOP_TRACE_DIR.
    let mut d = pages::open();
    d.app.select_pattern("pocket");
    open_window(&mut d, "kick");
    open_window(&mut d, "keys");
    let r = d.app.fl.windows.rect(&Win::Channel("keys".into())).unwrap();
    let bar = pos2(r.center().x, r.top() + 13.);
    d.motion(bar);
    d.button(bar, true);
    d.motion(bar + vec2(20., 0.));
    d.motion(bar + vec2(420., -18.));
    d.button(bar + vec2(420., -18.), false);
    d.frame(vec![Input::PointerGone]);
    d.frame(vec![]);
    let moved = d.app.fl.windows.rect(&Win::Channel("keys".into())).unwrap();
    assert!(moved.left() > r.left() + 300., "{moved:?}");
    motion::Film("fl-channel", 0).snap(&mut d, "");
}
