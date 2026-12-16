//! Real page input while a checked submission is waiting for its receipt.
use super::*;

fn source() -> Desktop {
    let mut d = open();
    for key in ["Controls", "Glass Keys", "Source"] {
        click(&mut d, key);
    }
    d
}

fn submit(d: &mut Desktop) -> rusqlite::Connection {
    let writer = lock_writer(d);
    d.app.pages.source = d.app.pages.source_saved.replace("3600.0", "3100.0");
    click(d, "apply");
    assert!(d.app.pending());
    writer
}

fn brightness(d: &Desktop) -> Value {
    data(d).score["effects"]["colour"]["graph"]["nodes"]["Brightness"]["value"].clone()
}

fn count(d: &Desktop) -> usize {
    data(d).playlist.patterns["beat"].events.len()
}

#[test]
fn taps_are_visible_before_apply_and_reverse_individually() {
    let mut d = source();
    let writer = submit(&mut d);
    let submitted = d.app.pages.source.clone();
    let draft = submitted.replace("3100.0", "2400.0");
    d.app.pages.source = draft.clone();
    click(&mut d, "Material");
    for (i, step) in [2, 3, 5].into_iter().enumerate() {
        click(&mut d, &format!("pad-38-{step}"));
        assert_eq!(count(&d), 14 + i);
    }
    assert_eq!(brightness(&d), 3600.);
    drop(writer);
    saved(&mut d);
    assert_eq!(brightness(&d), 3100.);
    assert_eq!(count(&d), 16);
    assert_eq!(d.app.pages.source_saved, submitted);
    assert_eq!(d.app.pages.source, draft);
    assert!(d.app.unconfirmed.is_empty());
    click(&mut d, "Source");
    click(&mut d, "apply");
    saved(&mut d);
    assert_eq!(brightness(&d), 2400.);
    click(&mut d, "Material");
    for (hits, level) in [
        (16, 3100.),
        (15, 3100.),
        (14, 3100.),
        (13, 3100.),
        (13, 3600.),
    ] {
        d.key(Key::Z, Modifiers::COMMAND);
        saved(&mut d);
        assert_eq!(count(&d), hits);
        assert_eq!(brightness(&d), level);
    }
}

#[test]
fn unrelated_fader_crosses_the_apply_receipt_and_undo_restores_only_gain() {
    let mut d = source();
    let writer = submit(&mut d);
    click(&mut d, "Controls");
    // The affected control cannot write a value from the old graph.
    drag(&mut d, "control", vec2(42., 0.));
    assert_eq!(brightness(&d), 3600.);
    let gain = data(&d).score["tracks"]["backing"]["gain"].clone();
    let epoch = d.app.pages.drag_epoch();
    let at = d.app.pages.probes["gain-backing"];
    d.motion(at);
    d.button(at, true);
    d.motion(at - vec2(14., 0.));
    drop(writer);
    saved(&mut d);
    assert_eq!(d.app.pages.drag_epoch(), epoch);
    assert_eq!(brightness(&d), 3100.);
    let end = at - vec2(39., 0.);
    d.motion(end);
    d.button(end, false);
    saved(&mut d);
    let changed = data(&d).score["tracks"]["backing"]["gain"].clone();
    assert_ne!(changed, gain);
    d.key(Key::Z, Modifiers::COMMAND);
    saved(&mut d);
    assert_eq!(data(&d).score["tracks"]["backing"]["gain"], gain);
    assert_eq!(brightness(&d), 3100.);
    d.key(Key::Y, Modifiers::COMMAND);
    saved(&mut d);
    assert_eq!(data(&d).score["tracks"]["backing"]["gain"], changed);
}

#[test]
fn failed_patch_is_reachable_off_page_and_close_requires_review() {
    let mut d = source();
    let old = token(&d);
    let (tx, rx) = std::sync::mpsc::channel();
    let actual = std::mem::replace(&mut d.app.bridge.events, rx);
    d.app.pages.source = "{}".into();
    click(&mut d, "apply");
    click(&mut d, "Material");
    tx.send(actual.recv_timeout(Duration::from_secs(5)).unwrap())
        .unwrap();
    d.frame(vec![]);
    d.app.bridge.events = actual;
    saved(&mut d);
    assert_eq!(token(&d), old);
    assert!(d.app.dialog == Dialog::None);
    assert_ne!(d.app.display_status(), "Shared edit received");
    assert!(d.frame_output(vec![], false).shapes.iter().any(|s| {
        matches!(&s.shape, Shape::Text(t) if t.galley.text().contains("Patch not applied"))
    }));
    d.app.pages.patch_area = None;
    click(&mut d, "review-patch");
    assert!(d.app.pages.patch_area.is_some());
    assert_eq!(d.app.pages.source, "{}");
    click(&mut d, "Material");
    d.app.pages.patch_area = None;
    assert!(d.draw_frame(vec![], true));
    d.frame(vec![]);
    assert!(d.app.pages.patch_area.is_some());
    assert_eq!(d.app.pages.source, "{}");
    assert!(d.app.pages.error.contains("not applied"));
    click(&mut d, "reload-patch");
    assert!(d.app.pages.error.is_empty());
    assert!(!d.draw_frame(vec![], true));
}

#[test]
fn failed_apply_keeps_later_typing_and_queued_gestures_for_recovery() {
    let mut d = source();
    let old = token(&d);
    let (tx, rx) = std::sync::mpsc::channel();
    let actual = std::mem::replace(&mut d.app.bridge.events, rx);
    d.app.pages.source = "{}".into();
    click(&mut d, "apply");
    d.app.pages.source = "{   }".into();
    click(&mut d, "Material");
    click(&mut d, "pad-38-2");
    assert_eq!(count(&d), 14);
    tx.send(actual.recv_timeout(Duration::from_secs(5)).unwrap())
        .unwrap();
    d.frame(vec![]);
    d.app.bridge.events = actual;
    saved(&mut d);
    assert_eq!(token(&d), old);
    assert_eq!(count(&d), 13);
    assert_eq!(d.app.pages.source, "{   }");
    assert_eq!(d.app.unconfirmed.len(), 2);
    assert_eq!(d.app.unconfirmed[0]["edit"]["submitted"], "{}");
    assert_eq!(d.app.unconfirmed[1]["edit"]["op"], "arrange");
    assert!(d.app.display_status().contains("Check edits"));
    assert!(d.draw_frame(vec![], true));
    click(&mut d, "reload-patch");
    assert!(d.draw_frame(vec![], true));
    assert!(d.app.dialog == Dialog::Recovery);
}

#[test]
fn peer_wins_against_apply_without_losing_the_draft_or_replaying_the_beats() {
    let mut d = source();
    let old = token(&d);
    let path = d.dir.path().join("test.sqlite");
    let resume = d.pause_control();
    let mut peer = philoop::Desk::default();
    peer.request(&json!({"op":"open","path":path}), false)
        .unwrap();
    let written = peer
        .request(
            &json!({"op":"arrange","token":old,"edits":[
                {"path":["tracks","backing","pan"],"value":0.25}
            ]}),
            false,
        )
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let actual = std::mem::replace(&mut d.app.bridge.events, rx);
    let draft = d.app.pages.source_saved.replace("3600.0", "3100.0");
    d.app.pages.source = draft.clone();
    for key in ["apply", "Material", "pad-38-2", "pad-38-3", "pad-38-5"] {
        click(&mut d, key);
    }
    assert_eq!(count(&d), 16);
    resume.send(()).unwrap();
    d.wait(|s| s.song.as_ref().unwrap().token == written["token"]);
    tx.send(actual.recv_timeout(Duration::from_secs(5)).unwrap())
        .unwrap();
    d.frame(vec![]);
    d.app.bridge.events = actual;
    saved(&mut d);
    assert_eq!(count(&d), 13);
    assert_eq!(brightness(&d), 3600.);
    assert_eq!(data(&d).score["tracks"]["backing"]["pan"], 0.25);
    assert_eq!(d.app.unconfirmed.len(), 3);
    assert!(d.app.pages.error.contains("not applied"));
    assert!(d.app.display_status().contains("Check edits"));
    assert!(d.draw_frame(vec![], true));
    assert_eq!(d.app.pages.source, draft);
    click(&mut d, "apply");
    assert!(!d.app.pending());
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["token"],
        written["token"]
    );
}

#[test]
fn source_inspection_waits_without_a_modal_and_follows_only_the_requested_track() {
    for page in ["Controls", "Source"] {
        let mut d = open();
        let writer = lock_writer(&d);
        for key in [
            "Material",
            "pad-38-2",
            "Controls",
            "Glass Keys",
            page,
            "inspect-sound",
        ] {
            click(&mut d, key);
        }
        assert!(d.app.pending() && !d.app.editing_paused());
        assert!(d.app.dialog == Dialog::None);
        if page == "Controls" {
            click(&mut d, "Velvet Pad");
        }
        drop(writer);
        saved(&mut d);
        assert_eq!(count(&d), 14);
        if page == "Controls" {
            assert!(d.app.dialog == Dialog::None);
        } else {
            assert!(d.app.dialog == Dialog::Sources);
            assert!(d.app.bench.bass.is_some());
        }
    }
}
