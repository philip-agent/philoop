use super::*;

fn open() -> Desktop {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let app=Studio::start(&ctx,json!({"op":"new","demo":true,"playlist":true,"bpm":120,"path":dir.path().join("test.sqlite")}),Output::Manual).unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|app| !app.opening() && app.song.is_some() && !app.reloading);
    d.frame(vec![]);
    d
}
fn click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = *d
        .app
        .pages
        .probes
        .get(key)
        .unwrap_or_else(|| panic!("Missing {key}"));
    d.motion(at);
    d.button(at, true);
    d.button(at, false);
    d.frame(vec![]);
    d.check();
}
fn token(d: &Desktop) -> String {
    d.app.song.as_ref().unwrap().token.clone()
}
fn settle(d: &mut Desktop, old: &str) {
    d.wait(|s| {
        !s.bridge.unsettled()
            && !s.reloading
            && !s.pending()
            && s.song.as_ref().unwrap().token != old
    });
    d.frame(vec![]);
    d.check();
}
#[test]
fn edit_shared_repeat_through_both_views() {
    let mut d = open();
    let t = token(&d);
    click(&mut d, "beat7");
    click(&mut d, "Material");
    click(&mut d, "pad-38-8");
    settle(&mut d, &t);
    let shared = d.reference();
    let t = token(&d);
    click(&mut d, "piano");
    click(&mut d, "Playlist");
    click(&mut d, "clone");
    settle(&mut d, &t);
    let saved = d.app.song.as_ref().unwrap();
    let list = &saved.pages.as_ref().unwrap().playlist;
    let variation = &list.placements["beat7"].pattern;
    assert_ne!(variation, "beat");
    let id = list.patterns[variation]
        .events
        .iter()
        .find(|(_, n)| n.pitch == 38 && n.tick == 1920)
        .unwrap()
        .0
        .clone();
    let t = token(&d);
    click(&mut d, "Material");
    let at = d.app.pages.probes[&format!("hit-{id}")];
    d.motion(at);
    d.button(at, true);
    let to = at + vec2(13., 0.);
    d.motion(to);
    d.button(to, false);
    settle(&mut d, &t);
    let changed = d.reference();
    assert_eq!(shared[..720000], changed[..720000]);
    assert_ne!(shared[720000..], changed[720000..]);
    for page in ["Controls", "Graph", "Glass Keys", "Source", "Playlist"] {
        click(&mut d, page);
    }
    d.space();
    d.wait(|s| s.playing && !s.pending());
    compare(&d.pull(2048), &changed[..2048]);
    d.space();
    d.saved();
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), shared);
    let t = token(&d);
    d.key(Key::Y, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), changed);
}

#[test]
fn gain_stage_matches_the_channels_at_the_insert() {
    let mut d = open();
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
        .send(json!({"op":"import","path":path,"start":0,"lane":4}));
    settle(&mut d, &t);
    let original = d.reference();
    click(&mut d, "Graph");
    for (track, width) in [("Glass Keys", 2), ("Mono", 1), ("Mono", 1)] {
        click(&mut d, track);
        let t = token(&d);
        click(&mut d, "add-gain");
        settle(&mut d, &t);
        let s = d.app.song.as_ref().unwrap();
        let data = s.pages.as_ref().unwrap();
        let effects = data.tracks[&s.tracks[d.app.track].id]["effects"]
            .as_array()
            .unwrap();
        let id = effects.last().unwrap().as_str().unwrap();
        let graph = &data.effects[id]["graph"];
        assert_eq!(graph["outputs"].as_array().unwrap().len(), width);
        assert_eq!(graph["nodes"]["Gain"]["value"], 1.);
        assert_eq!(d.reference(), original);
    }
}

#[test]
fn drag_filter_and_draw_automation() {
    let mut d = open();
    let original = d.reference();
    click(&mut d, "Controls");
    click(&mut d, "Glass Keys");
    let t = token(&d);
    let at = d.app.pages.probes["control"];
    d.motion(at);
    d.button(at, true);
    let to = at + vec2(60., 0.);
    d.motion(to);
    d.button(to, false);
    settle(&mut d, &t);
    let first = d.reference();
    assert_ne!(first, original);
    let t = token(&d);
    click(&mut d, "automate");
    click(&mut d, "Brightness");
    settle(&mut d, &t);
    assert_ne!(d.reference(), first);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), first);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.reference(), original);
}

#[test]
fn peer_saves_during_drag_and_passive_inspection_are_safe() {
    let mut d = open();
    assert!(matches!(d.app.canvas.pick, timeline::Pick::None));
    click(&mut d, "beat7");
    click(&mut d, "select-range");
    assert!(matches!(d.app.canvas.pick, timeline::Pick::None));
    assert_eq!(d.app.range, Some([672000, 768000]));
    let from = d.app.pages.probes["beat7"];
    d.motion(from);
    d.button(from, true);
    let to = from + vec2(0., 136.);
    d.motion(to);
    let old = token(&d);
    let mut peer = philoop::Desk::default();
    peer.request(
        &json!({"op":"open","path":d.dir.path().join("test.sqlite")}),
        false,
    )
    .unwrap();
    let written = peer
        .request(
            &json!({"op":"arrange","token":old,"edits":[
                {"path":["playlist","placements","beat7","lane"],"value":3},
                {"path":["tracks","backing","pan"],"value":0.237},
                {"path":["playlist","patterns","chord","events","key0","duration"],"value":40000}
            ]}),
            false,
        )
        .unwrap();
    settle(&mut d, &old);
    d.button(to, false);
    d.saved();
    click(&mut d, "Controls");
    click(&mut d, "Playlist");
    click(&mut d, "chord0");
    click(&mut d, "Material");
    click(&mut d, "hit-key0");
    assert_eq!(d.app.pages.selected_event(), "key0");
    d.saved();
    let v = peer.request(&json!({"op":"inspect"}), false).unwrap();
    assert_eq!(v["token"], written["token"]);
    assert_eq!(v["score"]["playlist"]["placements"]["beat7"]["lane"], 3);
    assert!(d.app.pages.history(true).is_none());
}

#[test]
fn a_peer_hit_survives_a_step_click_started_on_an_empty_cell() {
    let mut d = open();
    click(&mut d, "beat7");
    click(&mut d, "Material");
    let at = d.app.pages.probes["pad-38-8"];
    let old = token(&d);
    let mut peer = philoop::Desk::default();
    peer.request(
        &json!({"op":"open","path":d.dir.path().join("test.sqlite")}),
        false,
    )
    .unwrap();
    d.motion(at);
    d.button(at, true);
    let written=peer.request(&json!({"op":"arrange","token":old,"edits":[
        {"path":["playlist","patterns","beat","events","peer"],"value":{"tick":1920,"duration":240,"pitch":38,"velocity":118}}
    ]}),false).unwrap();
    settle(&mut d, &old);
    d.button(at, false);
    d.saved();
    let after = peer.request(&json!({"op":"inspect"}), false).unwrap();
    assert_eq!(after["token"], written["token"]);
    assert_eq!(
        after["score"]["playlist"]["patterns"]["beat"]["events"]["peer"]["velocity"],
        118
    );
    assert!(d.app.pages.history(true).is_none());
}

#[test]
fn clicks_started_while_waiting_for_the_score_do_not_apply_after_refresh() {
    let mut d = open();
    click(&mut d, "beat7");
    click(&mut d, "Material");
    let at = d.app.pages.probes["pad-38-8"];
    let old = token(&d);
    d.motion(at);
    // Simulate the interval between the follower reporting a token and
    // the full score arriving with that same token.
    d.app.reloading = true;
    d.button(at, true);
    d.app.refresh_projection();
    d.wait(|s| !s.reloading && !s.bridge.unsettled());
    d.button(at, false);
    d.saved();
    assert_eq!(old, token(&d));
    assert!(d.app.pages.history(true).is_none());
}

#[test]
fn playlist_miniatures_follow_the_tempo_map_and_ruler() {
    let mut d = open();
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["tempo"],"value":[[0,120],[2,240]]}
    ]}));
    settle(&mut d, &t);
    let pages = d.app.song.as_ref().unwrap().pages.as_ref().unwrap();
    assert_eq!(pages.bounds["beat0"], [0, 72000]);
    assert!(pages.miniatures["beat0"].contains(&(48000, 51000, 42)));
    let p = &d.app.pages.probes;
    assert_eq!(p["grid-8"].x, p["mini-beat0-42-48000"].x);
    assert_ne!(p["grid-8"].x, (p["grid-0"].x + p["grid-16"].x) * 0.5);
}

#[test]
fn changing_the_playing_loop_follows_the_new_range_through_wrap() {
    let mut d = open();
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["playlist","placements","chord7"]}
    ]}));
    settle(&mut d, &t);
    let reference = d.reference();
    assert_ne!(reference[..2048], reference[672000..674048]);
    click(&mut d, "beat0");
    click(&mut d, "select-range");
    d.app.repeat = true;
    d.space();
    compare(&d.pull(2048), &reference[..2048]);
    click(&mut d, "beat7");
    click(&mut d, "select-range");
    assert_eq!(d.app.range, Some([672000, 768000]));
    compare(&d.pull(96000), &reference[672000..]);
    compare(&d.pull(2048), &reference[672000..674048]);
    let from = d.app.pages.probes["grid-16"];
    let to = d.app.pages.probes["grid-32"];
    d.motion(from);
    d.button(from, true);
    d.motion(to);
    assert_eq!(d.app.range, Some([672000, 768000]));
    d.button(to, false);
    let [start, end] = d.app.range.unwrap();
    assert!(start.abs_diff(96000) <= 1 && end.abs_diff(192000) <= 1);
    compare(&d.pull(2048), &reference[start as usize..][..2048]);
    d.space();
}

#[test]
fn exact_range_uses_the_tempo_change_inside_a_step() {
    let mut d = open();
    let t = token(&d);
    d.app.send(json!({"op":"arrange","edits":[
        {"path":["tempo"],"value":[[0,120],["1/8",240]]},
        {"path":["playlist","placements","beat0","tick"],"value":120}
    ]}));
    settle(&mut d, &t);
    click(&mut d, "beat0");
    click(&mut d, "select-range");
    assert_eq!(d.app.range, Some([3000, 51000]));
    click(&mut d, "Material");
    let first = d.app.pages.probes["pad-36-0"].x;
    let cell = d.app.pages.probes["pad-36-1"].x - first;
    assert!((d.app.pages.probes["material-cursor"].x - (first - cell * 0.5)).abs() < 0.01);
    d.app.position = 4500;
    d.frame(vec![]);
    assert!((d.app.pages.probes["material-cursor"].x - first).abs() < 0.01);
    for outside in [2999, 51000] {
        d.app.pages.probes.remove("material-cursor");
        d.app.position = outside;
        d.frame(vec![]);
        assert!(!d.app.pages.probes.contains_key("material-cursor"));
    }
    d.app.position = 3000;
    click(&mut d, "Playlist");
    let before = token(&d);
    click(&mut d, "clone");
    settle(&mut d, &before);
    assert_eq!(d.app.range, Some([3000, 51000]));
    assert!(matches!(d.app.canvas.pick, timeline::Pick::None));
}

#[test]
fn cancelled_velocity_drag_or_return_to_origin_does_not_commit() {
    let mut d = open();
    click(&mut d, "Material");
    click(&mut d, "piano");
    click(&mut d, "hit-38-4");
    let t = token(&d);
    let a = d.app.pages.probes["velocity"];
    // egui's integer DragValue uses four points per unit.
    let b = a + vec2(40., 0.);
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
        assert!(d.app.pages.history(true).is_none());
        assert_eq!(token(&d), t);
    }
    d.motion(a);
    d.button(a, true);
    d.motion(b);
    d.button(b, false);
    settle(&mut d, &t);
    let p = &d
        .app
        .song
        .as_ref()
        .unwrap()
        .pages
        .as_ref()
        .unwrap()
        .playlist;
    assert_eq!(p.patterns["beat"].events["38-4"].velocity, 115);
}
