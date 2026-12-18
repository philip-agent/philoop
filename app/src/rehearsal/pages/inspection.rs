//! Exercise the interval after the worker receives a source request.
use super::*;
use std::sync::mpsc::{channel, Receiver, Sender};

fn controls() -> Desktop {
    let mut d = open();
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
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
    data(d).playlist.patterns["beat"].events.len()
}

#[test]
fn a_real_slow_read_does_not_block_the_next_hit() {
    let mut d = open();
    click(&mut d, "Playlist");
    click(&mut d, "beat0");
    click(&mut d, "pad-38-2");
    saved(&mut d);
    assert_eq!(hits(&d), 14);
    for key in ["Controls", "Glass Keys"] {
        click(&mut d, key);
    }
    let db = rusqlite::Connection::open(d.dir.path().join("test.sqlite")).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    click(&mut d, "inspect-sound");
    assert!(d.app.bench.busy);
    click(&mut d, "Playlist");
    click(&mut d, "pad-38-3");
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
    let mut d = open();
    // Space loops the open clip, and its new hits play as it loops.
    click(&mut d, "Playlist");
    click(&mut d, "beat0");
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.pull(4096);
    let lock = lock_writer(&d);
    let (tx, rx) = hold(&mut d);
    for key in ["pad-38-2", "Controls", "Glass Keys", "inspect-sound"] {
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
    // The first new hit occurs after the playhead. Its receipt must
    // leave the clock running as the stale inspection arrives.
    assert!(d.app.playing);
    assert_eq!(d.status()["frame"], 4096);
    d.pull(4096);
    let lock = lock_writer(&d);
    click(&mut d, "Playlist");
    click(&mut d, "pad-38-3");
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
    let reference = looped(&d, "beat", 56704);
    assert_eq!(d.status()["frame"], 8704);
    compare(&d.pull(48000), &reference[8704..56704]);
    assert_eq!(d.status()["gaps"], 0);
    assert_eq!(d.status()["missed"], 0);
    d.space();
}

#[test]
fn inspection_waits_without_a_modal_and_follows_only_the_requested_track() {
    for switch in [true, false] {
        let mut d = open();
        let writer = lock_writer(&d);
        for key in [
            "Playlist",
            "beat0",
            "pad-38-2",
            "Controls",
            "Glass Keys",
            "inspect-sound",
        ] {
            click(&mut d, key);
        }
        assert!(d.app.pending() && !d.app.editing_paused());
        assert!(d.app.dialog == Dialog::None);
        if switch {
            click(&mut d, "Velvet Pad");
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
    let at = d.app.pages.probes["Velvet Pad"];
    d.motion(at);
    d.button(at, true);
    tx.send(read).unwrap();
    d.button(at, false);
    d.app.bridge.events = rx;
    saved(&mut d);
    assert_eq!(
        d.app.song.as_ref().unwrap().tracks[d.app.track].name,
        "Velvet Pad"
    );
    assert!(d.app.dialog == Dialog::None && !d.app.bench.busy);
}

#[test]
fn exiting_and_returning_or_clicking_again_cannot_revive_the_old_read() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let old = inspect(&mut d, &rx);
    click(&mut d, "Graph");
    click(&mut d, "Controls");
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
    d.app
        .send(json!({"op":"new","playlist":true,"demo":true,"bpm":120,"path":path}));
    d.check();
    let opened = next(&rx);
    assert!(opened.opened);
    tx.send(opened).unwrap();
    d.wait(|s| !s.opening() && !s.reloading);
    assert_eq!(
        d.app.song.as_ref().unwrap().workspace,
        path.canonicalize().unwrap()
    );
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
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
    let start = d.app.pages.probes["gain-backing"];
    d.motion(start);
    d.button(start, true);
    tx.send(read).unwrap();
    let end = start - vec2(32., 0.);
    d.motion(end);
    assert!(d.app.dialog == Dialog::None);
    d.app.bridge.events = rx;
    d.button(end, false);
    saved(&mut d);
    assert_ne!(data(&d).score["tracks"]["backing"]["gain"], 0.9);
    assert_ne!(token(&d), before);
    assert!(d.app.dialog == Dialog::Sources && d.app.bench.bass.is_some());
    assert!(d.app.bench.save_controls.is_some());
}

#[test]
fn a_peer_advance_invalidates_the_original_read() {
    let mut d = controls();
    let (tx, rx) = hold(&mut d);
    let read = inspect(&mut d, &rx);
    let path = d.dir.path().join("test.sqlite");
    let mut peer = philoop::Desk::default();
    peer.request(&json!({"op":"open","path":path}), false)
        .unwrap();
    let changed = peer
        .request(
            &json!({"op":"arrange","token":token(&d),"edits":[
                {"path":["tracks","backing","pan"],"value":0.25}
            ]}),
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
