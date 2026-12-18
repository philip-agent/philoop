//! Drive the docked Piano Roll through the pointer and read the saved, verified handoff.
use super::*;

fn focus() -> Desktop {
    let mut d = open();
    for key in ["beat7", "Playlist", "piano", "hit-38-4"] {
        click(&mut d, key);
    }
    d
}
pub(super) fn label(d: &mut Desktop, s: &str) -> Pos2 {
    d.frame_output(vec![], false)
        .shapes
        .into_iter()
        .find_map(|shape| match shape.shape {
            Shape::Text(t) if t.galley.text().contains(s) => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {s}"))
}
pub(super) fn tap(d: &mut Desktop, p: Pos2) {
    d.motion(p);
    d.button(p, true);
    d.button(p, false);
    d.frame(vec![]);
    d.check()
}
// Choose every copy: a click on the clip's name lets go of the copy, the
// next picks the clip itself, and the hit is chosen again.
fn bank(d: &mut Desktop) {
    for _ in 0..2 {
        // A moment apart, so egui does not join the clicks.
        (0..30).for_each(|_| d.frame(vec![]));
        click(d, "bank-beat");
    }
    click(d, "hit-38-4");
}
fn handoff(shared: bool) {
    let mut d = focus();
    if shared {
        bank(&mut d);
    }
    let p = label(&mut d, "Save file");
    tap(&mut d, p - vec2(0., 80.));
    d.frame(vec![Input::Text("Soften this snare".into())]);
    tap(&mut d, p);
    click(&mut d, "Playlist");
    click(&mut d, "chord4");
    saved(&mut d);
    let q: Value =
        serde_json::from_slice(&std::fs::read(d.dir.path().join("request.json")).unwrap()).unwrap();
    let v = philoop::harness::verify_request(&d.dir.path().join("request.song.json"), &q).unwrap();
    assert_eq!(
        v["score"],
        philoop::snapshot(&d.dir.path().join("test.sqlite"), None).unwrap()["score"]
    );
    eprintln!(
        "Shared {shared} saved selection {} after moving to {}",
        q["selection"],
        d.app.song.as_ref().unwrap().tracks[d.app.track].id
    );
    assert_eq!(q["selection"]["event"], "38-4");
    assert_eq!(q["selection"]["pattern"], "beat");
    if shared {
        assert!(q["selection"].get("placement").is_none())
    } else {
        assert_eq!(q["selection"]["placement"], "beat7")
    }
}
#[test]
fn scope_occ() {
    handoff(false)
}
#[test]
fn scope_bank() {
    handoff(true)
}

fn gesture(control: &str, shared: bool) {
    let mut film = motion::Film(
        if shared {
            "shared"
        } else if control == "velocity" {
            "velocity"
        } else {
            "move"
        },
        0,
    );
    let mut d = focus();
    click(&mut d, "only-here");
    if shared {
        bank(&mut d);
    }
    let path = d.dir.path().join("test.sqlite");
    let original = d.reference();
    let before = philoop::snapshot(&path, None).unwrap();
    let delta = if control == "velocity" { -120. } else { 17. };
    let a = d.app.pages.probes[control];
    d.motion(a);
    d.button(a, true);
    film.snap(
        &mut d,
        if shared {
            "Shared pattern. All linked repeats."
        } else {
            "This hit only. Repeat eight."
        },
    );
    for n in 1..=5 {
        let to = a + vec2(delta * n as f32 / 5., 0.);
        d.motion(to);
        eprintln!("{control} pointer {n} at {to:?}");
        film.snap(&mut d, &format!("{control} movement {n} of 5"));
    }
    d.button(a + vec2(delta, 0.), false);
    settle(&mut d, before["token"].as_str().unwrap());
    let now = d.reference();
    let after = philoop::snapshot(&path, None).unwrap();
    assert!(token(&d).ends_with(".1"));
    let counts: Vec<_> = original
        .chunks(96000)
        .zip(now.chunks(96000))
        .map(|(x, y)| x.iter().zip(y).filter(|(a, b)| a != b).count())
        .collect();
    eprintln!("Shared {shared} {control} changed stereo frames {counts:?}");
    film.snap(
        &mut d,
        &format!("Changed stereo frames by repeat {counts:?}"),
    );
    assert_eq!(counts.len(), 8);
    let list = &data(&d).playlist;
    for (i, n) in counts.iter().enumerate() {
        let id = &list.placements[&format!("beat{i}")].pattern;
        assert_eq!(id == "beat", shared || i < 7);
        assert_eq!(*n > 0, shared || i == 7);
        let hit = list.patterns[id].events["38-4"];
        assert_eq!(
            hit.velocity != 105,
            control == "velocity" && (shared || i == 7)
        );
        assert_eq!(hit.tick != 960, control != "velocity" && (shared || i == 7));
    }
    for (key, view, expected) in [(Key::Z, &before, &original), (Key::Y, &after, &now)] {
        let t = token(&d);
        d.app.send(json!({"op":"open","path":path}));
        d.wait(|a| !a.opening() && !a.reloading && !a.bridge.unsettled());
        d.frame(vec![]);
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &t);
        assert_eq!(
            philoop::snapshot(&path, None).unwrap()["score"],
            view["score"]
        );
        compare(&d.reference(), expected);
    }
}
#[test]
fn scope_drag() {
    gesture("hit-38-4", false)
}
#[test]
fn scope_velocity() {
    gesture("velocity", false)
}
#[test]
fn scope_shared() {
    gesture("hit-38-4", true)
}

#[test]
fn scope_queued_drag_then_delete_follows_copy_through_navigation() {
    let mut d = focus();
    click(&mut d, "only-here");
    let before = token(&d);
    let lock = lock_writer(&d);
    drag(&mut d, "hit-38-4", vec2(17., 0.));
    let copy = data(&d).playlist.placements["beat7"].pattern.clone();
    assert_ne!(copy, "beat");
    assert_eq!(d.app.pages.selected_event(), "38-4");
    let p = label(&mut d, "Delete hit");
    tap(&mut d, p);
    click(&mut d, "Playlist");
    click(&mut d, "chord4");
    drop(lock);
    settle(&mut d, &before);
    assert!(token(&d).ends_with(".2"));
    let list = &data(&d).playlist;
    assert!(list.patterns["beat"].events.contains_key("38-4"));
    assert!(!list.patterns[&copy].events.contains_key("38-4"));
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(data(&d).playlist.patterns[&copy].events["38-4"].tick > 960);
}

fn chord_focus() -> Desktop {
    let mut d = open();
    for key in ["beat7", "Playlist", "piano", "hit-36-0", "select-chord"] {
        click(&mut d, key);
    }
    let s = d.app.song.as_ref().unwrap();
    assert_eq!(
        d.app.pages.selection(s, "kit").unwrap()["events"],
        json!(["36-0", "42-0"])
    );
    d
}

#[test]
fn scope_peer_replacement_cancels_chord_and_drag() {
    for interrupted in [false, true] {
        let mut d = chord_focus();
        let path = d.dir.path().join("test.sqlite");
        let mut peer = philoop::Desk::default();
        let old = peer
            .request(&json!({"op":"open","path":path}), false)
            .unwrap();
        let point = d.app.pages.probes["velocity"];
        if interrupted {
            d.motion(point);
            d.button(point, true);
            d.motion(point + vec2(-14., 0.));
        }
        let now=peer.request(&json!({"op":"arrange","token":old["token"],"edits":[
    {"path":["playlist","patterns","other"],"value":{"name":"Other","track":"03","length":3840,"events":{
      "36-0":{"tick":450,"duration":360,"velocity":60,"pitch":63},
      "42-0":{"tick":860,"duration":720,"velocity":81,"pitch":67}}}},
    {"path":["playlist","placements","other0"],"value":{"pattern":"other","tick":0}},
    {"path":["playlist","placements","beat7","pattern"],"value":"other"}
 ]}),false).unwrap();
        d.wait(|a| a.song.as_ref().unwrap().token == now["token"] && !a.reloading);
        d.frame(vec![]);
        if interrupted {
            d.button(point + vec2(-20., 0.), false);
        }
        saved(&mut d);
        assert!(d.app.pages.replaced && d.app.pages.selected_event().is_empty());
        assert!(d
            .app
            .pages
            .selection(d.app.song.as_ref().unwrap(), "03")
            .is_none());
        drag(&mut d, "velocity", vec2(-25., 0.));
        saved(&mut d);
        let mut reopened = philoop::Desk::default();
        let opened = reopened
            .request(&json!({"op":"open","path":path}), false)
            .unwrap();
        assert_eq!(opened["token"], now["token"]);
        assert_eq!(opened["score"], now["score"]);
        assert_eq!(
            opened["score"]["playlist"]["patterns"]["other"]["events"]["42-0"]["velocity"],
            81
        );
        assert_eq!(d.app.pages.history(true), None);
        click(&mut d, "Playlist");
        click(&mut d, "beat7");
        click(&mut d, "Playlist");
        assert!(!d.app.pages.replaced && d.app.pages.selected_event().is_empty());
    }
}

#[test]
fn scope_local_copy_and_reversal_keep_chord() {
    let mut d = chord_focus();
    click(&mut d, "only-here");
    let before = token(&d);
    drag(&mut d, "velocity", vec2(-24., 0.));
    settle(&mut d, &before);
    for key in [Key::Z, Key::Y] {
        let prior = token(&d);
        d.key(key, Modifiers::COMMAND);
        settle(&mut d, &prior);
        let scope = d
            .app
            .pages
            .selection(d.app.song.as_ref().unwrap(), "kit")
            .unwrap();
        assert_eq!(scope["events"], json!(["36-0", "42-0"]));
        assert_eq!(scope["pattern"] == "beat", key == Key::Z);
    }
}

#[test]
fn erase_one_member_keeps_the_other_audible() {
    for local in [true, false] {
        for (step, erased, survivor) in [
            (true, "38-4", "42-4"),
            (false, "38-4", "42-4"),
            (false, "42-4", "38-4"),
        ] {
            let mut d = focus();
            click(&mut d, "select-chord");
            if local {
                click(&mut d, "only-here");
            }
            let start = token(&d);
            if step {
                click(&mut d, "sequencer");
                click(&mut d, "pad-38-4");
            } else {
                let pos = d.app.pages.probes[&format!("hit-{erased}")];
                d.motion(pos);
                for pressed in [true, false] {
                    d.frame(vec![
                        Input::PointerMoved(pos),
                        Input::PointerButton {
                            pos,
                            button: PointerButton::Secondary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ]);
                }
            }
            settle(&mut d, &start);
            for key in [None, Some(Key::Z), Some(Key::Y)] {
                if let Some(key) = key {
                    let t = token(&d);
                    d.key(key, Modifiers::COMMAND);
                    settle(&mut d, &t);
                }
                let list = &data(&d).playlist;
                let p = &list.placements["beat7"].pattern;
                assert_eq!(p != "beat", local && key != Some(Key::Z));
                assert_eq!(
                    list.patterns[p].events.contains_key(erased),
                    key == Some(Key::Z)
                );
                assert!(list.patterns[p].events.contains_key(survivor));
                let scope = d
                    .app
                    .pages
                    .selection(d.app.song.as_ref().unwrap(), "kit")
                    .unwrap();
                assert_eq!(scope["event"], survivor);
                assert_eq!(scope["placement"], "beat7");
                assert!(scope.get("events").is_none());
            }
            click(&mut d, "Controls");
            click(&mut d, "Playlist");
            let path = d.dir.path().join("test.sqlite");
            let mut reopened = philoop::Desk::default();
            let current = reopened
                .request(&json!({"op":"open","path":path}), false)
                .unwrap();
            let scope = d
                .app
                .pages
                .selection(d.app.song.as_ref().unwrap(), "kit")
                .unwrap();
            let hear = |d: &philoop::Desk, v: &Value| {
                d.preview(v["token"].as_str().unwrap(), &json!([696000, 708000]))
                    .unwrap()
            };
            let with = hear(&reopened, &current);
            let without=reopened.request(&json!({"op":"set_hit","token":current["token"],"selection":scope,"action":"delete"}),false).unwrap();
            assert!(with != hear(&reopened, &without));
        }
    }
}
