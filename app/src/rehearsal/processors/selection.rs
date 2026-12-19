//! Compare the musician's actual Space path to the same saved agent window.
//! Only the known local examples and their explicit fixture edits are built.
use super::*;
use base64::Engine;

fn start(long: bool) -> (Desktop, Desk, Value) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut agent = Desk::default();
    let first = request(&mut agent, json!({"op":"new","path":path,"bpm":153}));
    let mut voice = processor(
        "01",
        include_str!("../../templates/rush.json"),
        json!({"edge":0.67,"level":0.58}),
    );
    let mut fx = processor(
        "filt",
        include_str!("../../templates/bloom.json"),
        json!({"drive":0.61}),
    );
    voice["voices"] = json!(3);
    voice["release"] = json!(321);
    voice["spec"]["source"] = json!(field_text(&voice["spec"]["source"])
        .replace("0.42f", "col()")
        .replace("0.75f", "0.91f"));
    voice["dependencies"] = json!({"colour":"static float col(void){return 0.46f;}"});
    fx["spec"]["source"] =
        json!(field_text(&fx["spec"]["source"]).replace("5 * drive", "4 * drive"));
    fx["dependencies"] = json!({});
    for v in [&mut voice, &mut fx] {
        let reviewed = request(
            &mut agent,
            json!({"op":"digest","spec":v["spec"],"dependencies":v["dependencies"]}),
        );
        v["authorized_digest"] = reviewed["digest"].clone();
    }
    let mut notes = json!({});
    for (id, pitch, start) in [("one", 61, 375), ("bright", 68, 4801), ("hush", 59, 22911)] {
        notes[id] = json!({"instrument":"01","pitch":pitch,"velocity":94,"span":[start,if long{1500000}else{start+10671}]});
    }
    let built = request(
        &mut agent,
        json!({"op":"change","token":first["token"],"processors":[voice,fx],"edits":[
            {"path":["tracks","backing"],"value":{"instruments":["01"],"effects":["filt"]}},
            {"path":["tracks","1"],"value":{}},
            {"path":["playlist","channels","01"],"value":{"name":"Rush","position":1,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
            {"path":["notes"],"value":notes},
            {"path":["regions"],"value":{"release":[15472,16720],"body":[5520,16128]}}
        ]}),
    );
    let mut d = desktop(dir);
    request(&mut agent, json!({"op":"open","path":d.workspace()}));
    for approved in built["identities"].as_array().unwrap() {
        d.app.send(json!({"op":"authorize","identity":approved}));
        d.saved();
    }
    (d, agent, built["token"].clone())
}

fn stop(d: &mut Desktop) {
    if d.app.playing {
        d.space();
    }
    assert!(!d.app.playing);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    d.frame(vec![]);
}

#[test]
#[ignore = "trusted C and Faust builds for in-song release and sustain comparisons"]
fn selection_matches_the_saved_song() {
    compare_visits(false);
}

#[test]
#[ignore = "trusted C and Faust builds for revision changes queued between callbacks"]
fn selection_between_audio_pulls() {
    compare_visits(true);
}

fn compare_visits(queued: bool) {
    let (mut d, mut agent, token) = start(false);
    let full = hear(&mut d);
    // Cut exports each passage exactly.
    d.app.tail = philoop_music::length::Tail::Cut;
    let mut order = vec![];
    for (lo, hi) in [(15472, 16720), (5520, 16128)] {
        let expected = &full[lo..hi];
        let peak = expected
            .iter()
            .flatten()
            .map(|v| v.abs())
            .fold(0., f32::max);
        assert!(peak > 0.1);
        d.app.set_range(Some([lo as u64, hi as u64]));
        for _ in 0..2 {
            d.space();
            let selected = d.pull(hi - lo);
            compare(&selected, expected);
            assert!(selected == expected);
            stop(&mut d);
            assert_eq!(d.status()["token"], token);
        }
        let wav = d.dir.path().join(format!("passage-{lo}.wav"));
        d.export_wav(wav.clone());
        d.wait(|a| !a.exporting);
        assert!(hound::WavReader::open(&wav)
            .unwrap()
            .samples::<f32>()
            .map(Result::unwrap)
            .eq(expected.iter().flatten().copied()));
        let heard = request(
            &mut agent,
            json!({"op":"listen","token":token,"arguments":{"windows":[{"start":lo,"stop":hi}]}}),
        );
        let raw = base64::engine::general_purpose::STANDARD
            .decode(field_text(&heard["content"][1]["data"]))
            .unwrap();
        assert!(hound::WavReader::new(&raw[..])
            .unwrap()
            .samples::<i16>()
            .map(Result::unwrap)
            .eq(expected
                .iter()
                .flatten()
                .map(|v| (v * 32768.).round() as i16)));
        eprintln!(
            "selection {lo}..{hi} peak {peak}, exact saved desktop, WAV and quantized listening"
        );
        order.extend_from_slice(expected);
    }
    d.app.set_range(None);
    d.app.order = vec!["release".into(), "body".into(), "release".into()];
    d.app.position = 15472;
    d.app.repeat = true;
    order.extend_from_slice(&full[15472..16720]);
    d.space();
    // Jumps between sections restore the song there. At the loop point the
    // voices keep releasing, so the first section carries on as the song
    // does after frame 16720.
    let mut again = full[16720..17968].to_vec();
    again.extend_from_slice(&order[1248..]);
    assert!(d.pull(order.len() * 2) == [order.as_slice(), again.as_slice()].concat());
    d.app.jump(6012, false);
    assert!(d.pull(512) == full[6012..6524]);
    // Master's fader, as the Mixer sets it: one edit.
    d.app
        .fl_edit(json!({"op":"insert","insert":"master","gain":0.5}));
    d.saved();
    assert!(d.app.playing);
    let epoch = d.status()["epoch"].clone();
    if !queued {
        assert!(d.pull(128).iter().flatten().any(|v| v.abs() > 0.001));
    }
    d.app
        .fl_edit(json!({"op":"arrange","edits":[{"path":["notes","hush","pitch"],"value":60}]}));
    d.saved();
    assert!(d.app.playing);
    if !queued {
        d.pull(128);
    }
    d.app
        .send(json!({"op":"nudge","kind":"notes","ids":["bright"],"dx":0,"dy":1}));
    d.saved();
    assert!(d.app.playing);
    assert_eq!(d.status()["epoch"], epoch);
    let view = request(&mut agent, json!({"op":"inspect"}));
    let changed = philoop_music::render(
        &d.workspace(),
        &field_text(&view["token"]),
        15472,
        16720,
        agent.grants.registry(),
    )
    .unwrap();
    d.pull(16128 - 6012 - 512 - if queued { 0 } else { 256 });
    let updated = d.pull(1248);
    eprintln!(
        "First sample after wrap with queued edits = {queued}: {} vs {}",
        updated[0][0], changed[0][0]
    );
    compare(&updated, &changed);
    assert!(updated == changed);
    let peer = request(
        &mut agent,
        json!({"op":"edit","token":view["token"],"edits":[{"path":["notes","one","pitch"],"value":67}]}),
    );
    d.wait(|a| a.playing && a.song.as_ref().unwrap().token == peer["token"]);
    assert_eq!(d.status()["epoch"], epoch);
    stop(&mut d);
}

#[test]
#[ignore = "trusted C and Faust builds for long native start and cancellation"]
fn selection_late_and_superseded() {
    let (mut d, mut agent, token) = start(true);
    d.space();
    d.pull(128);
    stop(&mut d);
    d.app.set_range(Some([1440000, 1444096]));
    d.space();
    thread::sleep(Duration::from_millis(12));
    d.frame(vec![]);
    assert!(d.app.status.contains("Preparing"), "{}", d.app.status);
    let start = Instant::now();
    d.space();
    let ui = start.elapsed();
    stop(&mut d);
    eprintln!(
        "Stop during 30s preparation, UI {ui:?}, silent owner {:?}",
        start.elapsed()
    );
    d.space();
    thread::sleep(Duration::from_millis(12));
    // An independent editor commits during pre-roll. The explicit checked
    // agent batch performs its own full-song admission, so exercise the
    // ordinary native edit here to control the timing of the collision.
    let peer = philoop_music::project(&d.workspace(),
        json!({"op":"edit","expected":token,"actor":"peer","edits":[{"path":["notes","bright","pitch"],"value":66}]}),
    ).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while d.app.reloading || d.app.playing || d.app.song.as_ref().unwrap().token != peer["token"] {
        d.frame(vec![]);
        d.check();
        assert!(
            Instant::now() < deadline,
            "peer start wasn't superseded {}",
            d.status()
        );
        thread::sleep(Duration::from_millis(2));
    }
    stop(&mut d);
    d.space();
    thread::sleep(Duration::from_millis(12));
    d.app
        .send(json!({"op":"nudge","kind":"notes","ids":["one"],"dx":0,"dy":1}));
    d.saved();
    assert!(!d.app.playing);
    stop(&mut d);
    let view = request(&mut agent, json!({"op":"inspect"}));
    assert_eq!(view["score"]["notes"]["one"]["pitch"], 62);
    let path = d.workspace();
    let expected = philoop_music::render(
        &path,
        &field_text(&view["token"]),
        1440000,
        1440512,
        agent.grants.registry(),
    )
    .unwrap();
    for mode in ["cold", "repeat"] {
        let start = Instant::now();
        d.space();
        let heard = d.pull(512);
        eprintln!(
            "30s selection, {mode} through first 512 frames {:?}",
            start.elapsed()
        );
        assert!(heard == expected);
        stop(&mut d);
    }
    let resume = d.pause_control();
    d.app.set_range(Some([1100000, 1104096]));
    d.space();
    d.app.jump(1440000, true);
    resume.send(()).unwrap();
    assert!(d.pull(512) == expected);
    stop(&mut d);
    let resume = d.pause_control();
    d.app.set_range(Some([1100000, 1104096]));
    d.space();
    d.space();
    d.space();
    d.space();
    resume.send(()).unwrap();
    stop(&mut d);
    let resume = d.pause_control();
    d.space();
    d.app.set_range(Some([900000, 901024]));
    assert!(!d.app.playing);
    resume.send(()).unwrap();
    stop(&mut d);
    // Switching projects also invalidates a still-queued selection.
    let resume = d.pause_control();
    d.space();
    let fresh = d.dir.path().join("next.sqlite");
    d.app.send(json!({"op":"new","path":fresh}));
    assert!(!d.app.playing);
    resume.send(()).unwrap();
    d.wait(|a| !a.opening());
    assert_eq!(d.app.song.as_ref().unwrap().title, "next");
    assert!(!d.app.playing && !d.inspect(|s| s.prepared()));
}

#[test]
#[ignore = "build trusted C and Faust fixture and a reviewed dependency edit"]
fn review_route_level_and_edit_a_dependency() {
    let (mut d, mut agent, _) = start(false);
    let open = |d: &mut Desktop| {
        d.app.send(json!({"op":"source"}));
        d.saved();
        for _ in 0..6 {
            d.frame(vec![]);
        }
        assert!(d.app.dialog == Dialog::Sources);
    };
    let full = hear(&mut d);
    open(&mut d);
    let main = d.app.bench.source.clone();
    assert!(main.contains("col()"));
    d.app.dialog = Dialog::None;
    d.app.select_insert("1");
    open(&mut d);
    assert_ne!(d.app.bench.source, main);
    d.app.dialog = Dialog::None;
    d.app.select_insert("backing");
    open(&mut d);
    assert_eq!(d.app.bench.source, main);
    let slider = d.app.bench.level.unwrap();
    d.click(pos2(slider.left() + 28., slider.center().y));
    let (button, enabled) = d.app.bench.save_controls.unwrap();
    assert!(enabled);
    d.click(button.center());
    d.saved();
    assert!(d.app.bench.error.is_empty(), "{}", d.app.bench.error);
    let adjusted = request(&mut agent, json!({"op":"inspect"}));
    let voice = &adjusted["score"]["instruments"]["01"];
    assert_ne!(voice["params"]["level"], 0.58);
    assert_ne!(hear(&mut d), full);
    open(&mut d);
    d.click(d.app.bench.header.unwrap().center());
    for _ in 0..10 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.dependency.unwrap().center());
    d.key(Key::A, Modifiers::COMMAND);
    let text = "static float col(void){return 0.22f;}";
    d.frame(vec![Input::Paste(text.into())]);
    d.click(d.app.bench.header.unwrap().center());
    for _ in 0..12 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.save.unwrap().center());
    d.saved();
    assert!(d.app.bench.error.is_empty(), "{}", d.app.bench.error);
    let revised = request(&mut agent, json!({"op":"inspect"}));
    let node = &revised["score"]["instruments"]["01"];
    assert_eq!(node["dependencies"]["colour"], text);
    assert_eq!(node["spec"]["source"], main);
    assert_ne!(node["identity"], voice["identity"]);
    for key in ["params", "voices", "release"] {
        assert_eq!(node[key], voice[key]);
    }
}

#[test]
fn rounded_peer_time_and_pitch_edit_preserve_the_recorded_onset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut agent = Desk::default();
    let first = request(&mut agent, json!({"op":"new","bpm":120,"path":path}));
    let keys = dir.path().join("Keys.wav");
    super::super::fixture::write_sound(&keys, "Keys").unwrap();
    let first = request(
        &mut agent,
        json!({"op":"add_channel","token":first["token"],"file":keys}),
    );
    let wav = dir.path().join("pulse.wav");
    fs::write(
        &wav,
        philoop::listen::wav(48000, &[[0.375; 2]; 1024], false).unwrap(),
    )
    .unwrap();
    let imported = request(
        &mut agent,
        json!({"op":"import","path":wav,"start":0,"token":first["token"]}),
    );
    let id = imported["score"]["clips"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    // Binary64 rounds this to 0.0088125, across the half-frame boundary.
    let beat: Value = serde_json::from_str("0.0088124999999999992").unwrap();
    // At 120 BPM a tick is 25 frames, so tick 60 starts at frame 1500,
    // past the clip's [211, 500] span and inside [1400, 3000].
    let saved = request(
        &mut agent,
        json!({"op":"edit","token":imported["token"],"edits":[
            {"path":["clips",id,"span"],"value":[{"beat":beat},500]},
            {"path":["playlist","patterns","pattern-1","events","later"],
             "value":{"channel":"keys","tick":60,"duration":240,"velocity":86,"pitch":64}},
            {"path":["playlist","placements","pattern-1.1"],
             "value":{"pattern":"pattern-1","tick":0,"track":2}}
        ]}),
    );
    let mut d = desktop(dir);
    request(&mut agent, json!({"op":"open","path":d.workspace()}));
    let original = hear(&mut d);
    assert_eq!(original.iter().position(|s| s[0] != 0.), Some(211));
    let neutral = json!({"path":["clips",id,"span"],"value":[{"beat":0.0088125},500]});
    let mixed = request(
        &mut agent,
        json!({"op":"edit","token":saved["token"],"edits":[
            neutral,
            {"path":["playlist","patterns","pattern-1","events","later","pitch"],"value":69}
        ]}),
    );
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == mixed["token"]);
    let after = hear(&mut d);
    assert_eq!(original[..1024], after[..1024]);
    assert_ne!(original[1400..3000], after[1400..3000]);
    // Let go of the clip where it is, as a drag on the Playlist that ends
    // where it began: the onset keeps its spelling, and nothing is saved.
    d.app
        .fl_edit(json!({"op":"arrange","edits":[{"path":["clips",id,"span"],"frames":[211,500]}]}));
    d.saved();
    let viewed = request(&mut agent, json!({"op":"inspect"}));
    assert_eq!(viewed["token"], mixed["token"]);
    assert_eq!(viewed["score"]["clips"][&id]["span"][0]["beat"], beat);
    let undone = request(
        &mut agent,
        json!({"op":"undo","token":mixed["token"],"checked":saved["digest"]}),
    );
    let no_op = request(
        &mut agent,
        json!({"op":"edit","token":undone["token"],"edits":[neutral]}),
    );
    assert_eq!(no_op["token"], undone["token"]);
    assert_eq!(
        request(&mut agent, json!({"op":"inspect"}))["can_redo"],
        true
    );
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == undone["token"]);
    d.save_song();
    drop(d.app);
    let mut reopened = desktop(d.dir);
    request(&mut agent, json!({"op":"open","path":reopened.workspace()}));
    assert!(hear(&mut reopened) == original);
    let redone = request(
        &mut agent,
        json!({"op":"redo","token":undone["token"],"checked":mixed["digest"]}),
    );
    reopened.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == redone["token"]);
    assert!(hear(&mut reopened) == after);
    eprintln!("Exact onset 211 preserved through mixed decimal edit, desktop release, neutral edit, Undo, reopen and Redo");
}
