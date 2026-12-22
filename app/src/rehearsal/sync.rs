//! A peer's committed score remains authoritative even if playback rejects it.
use super::*;

impl Desktop {
    fn followed(&self, sequence: u32, stereo: bool) {
        let state = self.status();
        let song = self.app.song.as_ref().unwrap();
        assert_eq!(state["token"], song.token);
        assert!(song.token.ends_with(&format!(".{sequence}")));
        assert_eq!(state["blocked"], false);
        assert_eq!(state["pending"], 0);
        assert_eq!(state["version"], state["saved"]);
        assert!(!self.app.reloading && !self.app.pending());
        assert_eq!(self.app.save_label, "Saved");

        assert!(self.app.unconfirmed.is_empty());
        let one = song.tracks.iter().find(|t| t.id == "tape").unwrap();
        assert_eq!(one.gain, 0.3);
        assert_eq!(
            self.inspect(|s| s.object("tracks", "tape")["value"]["gain"].clone()),
            0.3
        );
        assert_eq!(one.clips.iter().any(|c| c.id == "stereo"), stereo);
    }

    fn wait_for_layout(&mut self, sequence: u32) {
        let suffix = format!(".{sequence}");
        self.wait(|app| !app.reloading && app.song.as_ref().unwrap().token.ends_with(&suffix));
    }

    /// Like FL Studio, the song plays on through the peer's change, from
    /// `from` where it was, as the repaired song.
    fn plays_on_repaired(&mut self, from: usize, mono_end: usize) {
        assert!(self.app.playing && self.inspect(|s| s.prepared()));
        let heard = self.pull(512 - from);
        for (i, [left, right]) in heard.into_iter().enumerate() {
            let frame = from + i;
            // Swap the mixed channels, then apply the externally saved gain.
            let expected = if frame < mono_end {
                [0.3, 0.225]
            } else {
                [0.225, 0.15]
            };
            assert!(
                (left - expected[0]).abs() < 1e-6 && (right - expected[1]).abs() < 1e-6,
                "frame {frame} gave [{left}, {right}]"
            );
        }
    }
}

#[test]
fn unavailable_workspace_reports_once_until_verified_reopen_or_switch() {
    let mut d = Desktop::open("0", Output::Manual);
    let first = d.dir.path().join("test.phlp");
    let second = d.dir.path().join("other.phlp");
    let moved = d.dir.path().join("unavailable.phlp");
    // Philoop blocks the disconnected writer. Recovery is an explicit
    // verified reopen, never a silent retry of an uncertain write.
    for (i, path) in [&first, &first, &second].into_iter().enumerate() {
        if i > 0 {
            let cmd = if i == 1 {
                json!({"op":"open","path":path})
            } else {
                json!({"op":"new","path":path})
            };
            d.app.send(cmd);
            d.wait(|app| !app.opening() && app.control.is_some());
            assert_eq!(d.status()["blocked"], false);
        }
        let ws = d.workspace();
        let token = d.status()["token"].clone();
        std::fs::rename(&ws, &moved).unwrap();
        let failure = d.wait_for_error();
        assert!(!failure.is_empty());
        assert_eq!(d.status()["blocked"], true);
        assert_eq!(d.app.save_label, "Save unconfirmed");
        d.app.dialog = Dialog::None;
        for _ in 0..4 {
            thread::sleep(Duration::from_millis(55));
            d.frame(vec![]);
            d.check();
            assert!(d.app.failures.waiting.is_empty());
        }
        assert!(!ws.exists());
        std::fs::rename(&moved, &ws).unwrap();
        assert_eq!(philoop::snapshot(&ws, None).unwrap()["token"], token);
    }
}

#[test]
fn structural_reset_replaces_the_complete_display_before_replay() {
    let mut d = Desktop::open("layout", Output::Manual);
    d.space();
    assert_eq!(d.pull(128)[0], [1., 0.75]);
    fixtures::edit(
        &d.workspace(),
        json!([
         {"path":["tracks","tape","gain"],"value":0.3},
         {"path":["tracks","tape","name"],"value":"Swapped"},
         {"path":["clips","mono","span"],"value":[0,256]},
         {"path":["regions"],"value":{"intro":[0,256]}},
         {"path":["tracks","reference"]},
         {"path":["tracks","return"],"value":{"kind":"bus","position":1,"name":"Return"}}
        ]),
    )
    .unwrap();
    d.wait_for_layout(1);
    d.followed(1, true);
    let song = d.app.song.as_ref().unwrap();
    assert_eq!(
        song.tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        ["backing", "tape", "return"]
    );
    let one = &song.tracks[1];
    assert_eq!(one.name, "Swapped");
    assert_eq!(one.clips.len(), 2);
    assert_eq!(one.clips.iter().find(|c| c.id == "mono").unwrap().end, 256);
    assert_eq!(song.regions.len(), 1);
    let region = &song.regions[0];
    assert_eq!((&*region.name, region.start, region.end), ("intro", 0, 256));
    d.caught_up();
    d.plays_on_repaired(128, 256);
}

#[test]
fn invalid_peer_layout_cannot_partially_commit_gain() {
    let mut d = Desktop::open("layout", Output::Manual);
    d.space();
    assert_eq!(d.pull(128)[0], [1., 0.75]);
    let gain = json!({"path":["tracks","tape","gain"],"value":0.3});
    let path = d.workspace();
    let before = philoop::snapshot(&path, None).unwrap();
    // A mono clip plays on both channels of a stereo track, so an output
    // to a track that isn't a bus is the invalid layout here.
    let error = fixtures::edit(
        &path,
        json!([gain,{"path":["tracks","tape","output"],"value":"reference"}]),
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("isn't a bus"), "{error:#}");
    assert_eq!(philoop::snapshot(&path, None).unwrap(), before);
    fixtures::edit(&path, json!([gain])).unwrap();
    d.wait_for_layout(1);
    d.followed(1, true);
    assert!((d.pull(128)[127][0] - 0.3).abs() < 1e-6);
}

#[test]
fn desk_refresh_never_fails_with_stale_token_during_concurrent_writes() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Barrier,
    };

    let mut d = pages::open();
    // Make one musician edit first so the undo stack is non-empty and must
    // stay consistent across every concurrent agent edit.
    d.grab();
    d.ride("backing", 0.5);
    d.let_go("backing", 0.5);
    d.saved();
    let expected_undo = d.app.pages.history(true).unwrap();

    let ws = d.workspace();
    let mut desk = philoop::Desk::default();
    desk.request(&json!({"op":"open","path":ws}), false)
        .unwrap();

    let start = Arc::new(Barrier::new(2));
    let done = Arc::new(AtomicBool::new(false));
    let writer_ws = ws.clone();
    let writer_start = start.clone();
    let writer_done = done.clone();
    let writer = thread::spawn(move || {
        writer_start.wait();
        let mut token = philoop::snapshot(&writer_ws, None).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        for i in 1..=60u32 {
            let gain = 0.25 + (i % 10) as f64 * 0.05;
            let res = philoop_music::project(
                &writer_ws,
                json!({
                    "op": "edit",
                    "actor": "agent",
                    "expected": token,
                    "edits": [{"path": ["tracks", "kick", "gain"], "value": gain}]
                }),
            )
            .unwrap();
            token = res["token"].as_str().unwrap().to_owned();
        }
        writer_done.store(true, Ordering::Release);
        token
    });

    start.wait();
    let mut refreshes = 0usize;
    while !done.load(Ordering::Acquire) || refreshes < 2 {
        let reply = desk
            .request(&json!({"op":"refresh"}), true)
            .expect("refresh must read score and history atomically");
        assert_eq!(reply["song"]["history"][0], json!([expected_undo]));
        assert_eq!(reply["song"]["history"][1], json!([]));
        refreshes += 1;
    }
    let final_token = writer.join().unwrap();
    let final_reply = desk.request(&json!({"op":"refresh"}), true).unwrap();
    assert_eq!(final_reply["song"]["token"], final_token);
    assert_eq!(final_reply["song"]["history"][0], json!([expected_undo]));
}

#[test]
fn external_refresh_requests_coalesce_and_follow_a_burst_without_errors() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    let mut d = Desktop::open("basic", Output::Manual);
    // Repeated refresh triggers while one is already in flight must coalesce
    // instead of piling up redundant refresh jobs in the authoring queue.
    for _ in 0..10 {
        d.app.refresh_projection();
    }
    let mut refresh_events = 0usize;
    let deadline = Instant::now() + Duration::from_secs(10);
    while d.app.reloading || d.app.bridge.unsettled() {
        assert!(Instant::now() < deadline, "coalesced refresh timed out");
        while let Ok(ev) = d.app.bridge.events.try_recv() {
            if ev.refresh {
                refresh_events += 1;
            }
            d.app.event(ev);
        }
        d.frame(vec![]);
        thread::sleep(Duration::from_millis(2));
    }
    d.check();
    assert_eq!(
        refresh_events, 1,
        "expected coalesced refreshes to send 1 job, got {refresh_events}"
    );

    // Now drive a real burst of external agent edits while the desktop ticks.
    let ws = d.workspace();
    let done = Arc::new(AtomicBool::new(false));
    let writer_ws = ws.clone();
    let writer_done = done.clone();
    let writer = thread::spawn(move || {
        let mut token = philoop::snapshot(&writer_ws, None).unwrap()["token"]
            .as_str()
            .unwrap()
            .to_owned();
        for i in 1..=30u32 {
            let gain = if i == 30 {
                0.25
            } else {
                0.3 + (i % 5) as f64 * 0.1
            };
            let res = philoop_music::project(
                &writer_ws,
                json!({
                    "op": "edit",
                    "actor": "agent",
                    "expected": token,
                    "edits": [{"path": ["tracks", "backing", "gain"], "value": gain}]
                }),
            )
            .unwrap();
            token = res["token"].as_str().unwrap().to_owned();
        }
        writer_done.store(true, Ordering::Release);
        token
    });

    while !done.load(Ordering::Acquire) {
        d.frame(vec![]);
        d.check();
        thread::sleep(Duration::from_millis(2));
    }
    let final_token = writer.join().unwrap();
    d.wait(|a| {
        !a.reloading
            && !a.bridge.unsettled()
            && a.song.as_ref().is_some_and(|s| s.token == final_token)
    });
    d.check();
    assert!(!d.app.pages.needs_refresh);
    assert!(d.app.pages.failed.is_empty(), "{}", d.app.pages.failed);
    assert_eq!(d.app.song.as_ref().unwrap().tracks[0].gain, 0.25);
    d.space();
    compare(&d.pull(128), &d.reference()[..128]);
}

#[test]
fn failed_refresh_banner_clears_on_recovery_while_preserving_unconfirmed_edits() {
    let mut d = Desktop::open("basic", Output::Manual);
    let mut failed = bridge::Event::default();
    failed.refresh = true;
    failed.error = Some("temporary read failure".into());
    d.app.event(failed);
    assert!(d.app.pages.needs_refresh);
    assert!(!d.app.pages.failed.is_empty());
    assert!(matches!(d.app.dialog, Dialog::Error(_)));
    d.app.dialog = Dialog::None;

    // A successful refresh clears both the stale flag and the refresh banner.
    d.app.refresh_projection();
    d.wait(|a| !a.reloading && !a.bridge.unsettled());
    d.check();
    assert!(!d.app.pages.needs_refresh);
    assert!(d.app.pages.failed.is_empty(), "{}", d.app.pages.failed);
    d.space();
    compare(&d.pull(128), &d.reference()[..128]);
    d.space();

    // If unconfirmed edits exist, recovering from a failed refresh must not
    // erase the reminder to review them.
    d.app.unconfirmed.push(json!({"edit": {"op": "tempo"}}));
    let mut failed = bridge::Event::default();
    failed.refresh = true;
    failed.error = Some("temporary read failure".into());
    d.app.event(failed);
    assert!(d.app.pages.needs_refresh);
    d.app.dialog = Dialog::None;
    d.app.refresh_projection();
    d.wait(|a| !a.reloading && !a.bridge.unsettled());
    d.check();
    assert!(!d.app.pages.needs_refresh);
    assert!(
        d.app.pages.failed.contains("Review unconfirmed edits"),
        "{}",
        d.app.pages.failed
    );
}

#[test]
fn closing_defers_queued_refreshes_until_close_is_cancelled() {
    let mut d = Desktop::open("basic", Output::Manual);
    d.app.closing = true;
    d.app.refresh_projection();
    assert!(d.app.reloading);
    assert!(
        !d.app.bridge.unsettled(),
        "closing must not dispatch new refresh jobs"
    );
    // Once close is no longer pending, the deferred refresh runs and settles.
    d.app.closing = false;
    d.frame(vec![]);
    d.wait(|a| !a.reloading && !a.bridge.unsettled());
    d.check();
    assert!(!d.app.reloading);
}

#[test]
fn deferred_file_edits_are_accepted_once_or_explicitly_unconfirmed() {
    let mut failures = vec![];
    for reason in ["refresh", "busy", "changed"] {
        let mut d = Desktop::open("basic", Output::Manual);
        let command = json!({"op":"add_track","kind":"audio","id":"queued"});
        let initial = d.app.song.as_ref().unwrap().token.clone();
        match reason {
            "refresh" => d.app.pages.needs_refresh = true,
            "busy" => d.app.control.as_mut().unwrap().pending += 1,
            _ => {
                d.grab();
                d.app.pages.cancel_drag();
            }
        }
        d.app.fl_edit_later(command.clone());
        if reason == "busy" {
            d.app.control.as_mut().unwrap().pending -= 1;
        }
        d.app.pages.needs_refresh = false;
        if reason == "changed" {
            d.button(HOLD, false);
        }
        d.app.refresh_projection();
        d.wait(|a| !a.reloading && !a.pending() && !a.bridge.unsettled());
        d.frame(vec![]);
        d.saved();
        let song = d.app.song.as_ref().unwrap();
        let changed = song.token != initial;
        let failed = d
            .app
            .unconfirmed
            .iter()
            .filter(|v| v["edit"] == command)
            .count();
        eprintln!(
            "{reason} changed={changed} failed={failed} banner={} status={}",
            d.app.pages.failed, d.app.status
        );
        if usize::from(changed) + failed != 1 {
            failures.push(reason);
        }
        if failed > 0 {
            assert!(d.app.pages.failed.contains("Review unconfirmed edits"));
        }
        if reason == "changed" {
            assert!(!changed);
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
