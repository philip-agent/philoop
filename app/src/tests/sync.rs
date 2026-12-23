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

    fn plays_on_repaired(&mut self, from: usize, mono_end: usize) {
        assert!(self.app.playing() && self.inspect(|s| s.prepared()));
        let heard = self.pull(512 - from);
        for (i, [left, right]) in heard.into_iter().enumerate() {
            let frame = from + i;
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
    let mut failed = authoring_bridge::Event::default();
    failed.refresh = true;
    failed.error = Some("temporary read failure".into());
    d.app.event(failed);
    assert!(d.app.pages.needs_refresh);
    assert!(!d.app.pages.failed.is_empty());
    assert!(matches!(d.app.dialog, Dialog::Error(_)));
    d.app.dialog = Dialog::None;

    d.app.refresh_projection();
    d.wait(|a| !a.reloading && !a.bridge.unsettled());
    d.check();
    assert!(!d.app.pages.needs_refresh);
    assert!(d.app.pages.failed.is_empty(), "{}", d.app.pages.failed);
    d.space();
    compare(&d.pull(128), &d.reference()[..128]);
    d.space();

    d.app.unconfirmed.push(json!({"edit": {"op": "tempo"}}));
    let mut failed = authoring_bridge::Event::default();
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
    d.app.closing = false;
    d.frame(vec![]);
    d.wait(|a| !a.reloading && !a.bridge.unsettled());
    d.check();
    assert!(!d.app.reloading);
}

#[test]
fn a_new_bus_and_its_send_are_queued_together_without_previewing_either() {
    let mut d = super::pages::open();
    fn score(d: &Desktop) -> &Value {
        &d.app.song.as_ref().unwrap().pages.as_ref().unwrap().score
    }
    let before = score(&d).clone();
    assert!(d.app.edit(Edit::Marker {
        name: "Intro",
        tick: 0
    }));
    assert!(d.app.edit(Edit::SendToNewBus("kick")));
    assert!(
        !d.app.edit(json!({"op":"track","track":"kick","mute":true})),
        "a preview must wait for every queued file edit"
    );
    d.app.show_release();
    assert_eq!(score(&d)["playlist"]["markers"]["Intro"], 0);
    assert_eq!(score(&d)["tracks"], before["tracks"]);
    assert!(!d.app.status.contains("Checking edit"));
    d.saved();
    assert_eq!(score(&d)["tracks"]["kick"]["sends"]["bus-1"], 1.0);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    assert!(score(&d)["tracks"]["bus-1"].is_object());
    assert!(score(&d)["tracks"]["kick"]["sends"]["bus-1"].is_null());
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    assert_eq!(score(&d)["tracks"], before["tracks"]);
    d.key(Key::Z, Modifiers::COMMAND);
    d.saved();
    assert_eq!(score(&d), &before);
}

#[test]
fn only_committed_gains_reach_a_deferred_song_start() {
    #[derive(Clone, Copy, Debug)]
    enum Release {
        Commit,
        Cancel,
        ReturnToOrigin,
    }
    #[derive(Clone, Copy, Debug)]
    enum Transport {
        Continue,
        Stop,
        Restart,
    }

    let mut d = Desktop::open("basic", Output::Manual);
    let original = d.render(256);
    let gain = crate::editor::Parameter::Gain("backing".into());
    let mut saved = 1.;
    let mut revision = 0;
    let mut case = 0_u32;
    for release in [Release::Commit, Release::Cancel, Release::ReturnToOrigin] {
        for transport in [Transport::Continue, Transport::Stop, Transport::Restart] {
            for play_while_held in [true, false] {
                case += 1;
                let tick = u64::from(case) * 96;
                let value = f64::from(case) / 32.;
                eprintln!(
                    "Case {case} {release:?} {transport:?} play_while_held={play_while_held}"
                );
                assert!(d.app.edit(Edit::Marker { name: "Cue", tick }));
                revision += 1;
                gain.hold(&mut d.app, value);
                assert!(d.app.gesture.is_some());
                if play_while_held {
                    d.app.play();
                }
                match release {
                    Release::Commit => {
                        assert!(gain.finish(&mut d.app, saved, value));
                        saved = value;
                        revision += 1;
                    }
                    Release::Cancel => d.app.cancel_preview(),
                    Release::ReturnToOrigin => assert!(!gain.finish(&mut d.app, saved, saved)),
                }
                assert!(d.app.gesture.is_none());
                if !play_while_held {
                    d.app.play();
                }
                assert!(d.app.play_pending());
                match transport {
                    Transport::Continue => {}
                    Transport::Stop => d.app.stop(),
                    Transport::Restart => {
                        d.app.stop();
                        d.app.play();
                    }
                }
                d.saved();
                let snapshot = philoop::snapshot(&d.workspace(), None).unwrap();
                assert_eq!(snapshot["score"]["playlist"]["markers"]["Cue"], tick);
                assert_eq!(snapshot["score"]["tracks"]["backing"]["gain"], saved);
                assert!(super::pages::token(&d).ends_with(&format!(".{revision}")));
                assert!(!d.app.play_pending());
                let audio = d.pull(256);
                if matches!(transport, Transport::Stop) {
                    assert!(!d.app.playing());
                    assert!(audio.iter().all(|v| *v == [0.; 2]));
                } else {
                    assert!(d.app.playing_song());
                    let expected = original[128..]
                        .iter()
                        .map(|frame| frame.map(|v| v * saved as f32))
                        .collect::<Vec<_>>();
                    compare(&audio[128..], &expected);
                    d.app.stop();
                }
            }
        }
    }
}

#[test]
fn mixer_changes_must_use_the_same_control_for_preview_and_save() {
    let mut d = super::pages::open();
    let before = super::pages::token(&d);
    for command in [
        json!({"op":"track","track":"kick","pan":0.5}),
        json!({"op":"arrange","edits":[{"path":["tracks","kick","pan"],"value":0.5}]}),
    ] {
        assert!(!d.app.edit(command));
        assert!(d.app.status.contains("Parameter"));
    }
    let pan = crate::editor::Parameter::Pan("kick".into());
    pan.hold(&mut d.app, 1.25);
    assert_eq!(d.app.gesture.as_ref().unwrap().held(), (&pan, 1.));
    let gain = crate::editor::Parameter::Gain("kick".into());
    assert!(!gain.finish(&mut d.app, 1., 0.25));
    assert!(d.app.gesture.is_none());
    pan.hold(&mut d.app, 0.5);
    assert!(!pan.finish(&mut d.app, 0., f64::INFINITY));
    assert!(d.app.gesture.is_none());
    assert!(!d.app.pages.saves.active());
    assert_eq!(super::pages::token(&d), before);
}

#[test]
fn submitting_a_control_always_ends_its_preview() {
    let mut d = super::pages::open();
    let level = crate::editor::Parameter::Gain("kick".into());
    let initial = super::pages::token(&d);
    for blocked in [true, false] {
        level.hold(&mut d.app, 0.25);
        assert!(d.app.gesture.is_some());
        d.app.pages.needs_refresh = blocked;
        assert_eq!(level.finish(&mut d.app, 1., 0.25), !blocked);
        assert!(d.app.gesture.is_none());
        d.app.pages.needs_refresh = false;
        d.saved();
        assert_eq!(super::pages::token(&d) == initial, blocked);
    }
}

#[test]
fn a_rejected_new_bus_request_retains_both_steps_in_order() {
    let mut d = super::pages::open();
    d.app.pages.needs_refresh = true;
    assert!(!d.app.edit(Edit::SendToNewBus("kick")));
    let edits = &d.app.unconfirmed;
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0]["edit"]["op"], "add_track");
    assert_eq!(edits[1]["edit"]["op"], "send");
    assert_eq!(edits[1]["edit"]["to"], edits[0]["edit"]["id"]);
    assert!(!d.app.pending());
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
        d.app.edit(command.clone());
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
