//! Exercise the actual typed template buttons, text pane and control slider.
use super::*;

fn panel(d: &mut Desktop) {
    d.app.send(json!({"op":"source"}));
    d.saved();
    assert!(d.app.dialog == Dialog::Sources);
    d.frame(vec![]);
    d.frame(vec![]);
}
fn click_build(d: &mut Desktop) {
    d.frame(vec![]);
    d.frame(vec![]);
    d.click(d.app.bench.save.unwrap().center());
    d.saved();
}
fn follow(d: &mut Desktop, agent: &mut Desk) -> Value {
    d.saved();
    assert!(d.app.bench.error.is_empty(), "{}", d.app.bench.error);
    let view = request(agent, json!({"op":"inspect"}));
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == view["token"]);
    d.frame(vec![]);
    // A Playlist song's controls stay open after a save, showing it.
    if d.app.dialog == Dialog::Sources {
        d.key(Key::Escape, Modifiers::NONE);
    }
    if let Dialog::Error(e) = &d.app.dialog {
        panic!("{e}");
    }
    assert!(d.app.dialog == Dialog::None);
    view
}

#[test]
#[ignore = "explicit authoring with a trusted Philoop Python compiler"]
fn typed_python_panel() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut agent = Desk::default();
    let new = request(&mut agent, json!({"op":"new","bpm":108,"path":path}));
    let new = request(
        &mut agent,
        json!({"op":"add_channel","token":new["token"],"kind":"instrument","voice":"Glass Keys","id":"01"}),
    );
    let mut d = desktop(dir);
    request(&mut agent, json!({"op":"open","path":d.workspace()}));
    let old_source = field_text(&new["score"]["instruments"]["01"]["source"]);
    let starter_file = path.parent().unwrap().join(&old_source);
    let old_bytes = fs::read(&starter_file).unwrap();
    let note = request(
        &mut agent,
        json!({"op":"edit","token":new["token"],"edits":[{"path":["notes","attack"],"value":{"pitch":58,"instrument":"01","span":[2400,24000],"velocity":104}}]}),
    );
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == note["token"]);
    let starter = hear(&mut d);
    panel(&mut d);
    assert_eq!(d.app.bench.source.as_bytes(), old_bytes);
    d.click(d.app.bench.python_instrument.unwrap().center());
    let original = include_str!("../../templates/flare.py");
    assert_eq!(d.app.bench.source, original);
    let file = d.dir.path().join("original.py");
    fs::write(&file, original).unwrap();
    d.app.send(json!({"op":"read_python","path":file}));
    d.saved();
    assert_eq!(d.app.bench.source, original);
    click_build(&mut d);
    let built = follow(&mut d, &mut agent);
    assert_eq!(
        built["score"]["instruments"]["01"]["spec"]["source"],
        original
    );
    let voice = hear(&mut d);
    assert_ne!(voice, starter);
    assert!(voice[..2400].iter().all(|s| *s == [0.; 2]));
    panel(&mut d);
    let invalid = "# test only\nimport numpy as np\n";
    d.app.bench.source = invalid.into();
    click_build(&mut d);
    assert!(
        d.app.bench.error.contains("processor.py:2:1")
            && d.app.bench.error.contains("import numpy as np"),
        "{}",
        d.app.bench.error
    );
    assert_eq!(d.app.bench.source, invalid);
    // The author typed a math-italic x. The compiler resolves it as x,
    // but the diagnostic and retained file must quote the original glyph.
    let duplicate = "def tick(rate: float, x: float, \u{1d465}: float) -> float:\r\n    return x";
    d.app.bench.source = duplicate.into();
    click_build(&mut d);
    assert!(
        d.app
            .bench
            .error
            .contains("processor.py:1:33: duplicate argument '\u{1d465}'"),
        "{}",
        d.app.bench.error
    );
    assert_eq!(d.app.bench.source, duplicate);
    assert_eq!(
        request(&mut agent, json!({"op":"inspect"}))["token"],
        built["token"]
    );
    d.app.dialog = Dialog::None;
    d.frame(vec![]);
    assert_eq!(hear(&mut d), voice);
    panel(&mut d);
    let edited = original.replace("0.54", "0.35");
    d.app.bench.source = edited.clone();
    click_build(&mut d);
    let changed = follow(&mut d, &mut agent);
    let source = request(&mut agent, json!({"op":"source","token":changed["token"]}));
    let saved = source["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "01")
        .unwrap();
    assert_eq!(saved["node"]["spec"]["source"], edited);
    let dry = hear(&mut d);
    assert_ne!(voice, dry);
    panel(&mut d);
    d.click(d.app.bench.python_insert.unwrap().center());
    let insert = include_str!("../../templates/veil.py");
    assert_eq!(d.app.bench.source, insert);
    click_build(&mut d);
    let effect = follow(&mut d, &mut agent);
    let id = field_text(&effect["score"]["tracks"]["backing"]["effects"][0]);
    assert_eq!(effect["score"]["effects"][&id]["spec"]["source"], insert);
    let wet = hear(&mut d);
    assert_ne!(wet, dry);
    // A stateful one-pole filter must retain the previous sample's energy.
    let mut memory = 0.;
    for (input, output) in dry.iter().zip(&wet) {
        memory += 0.06 * (input[0] - memory);
        let reference = input[0] + 0.35 * (memory - input[0]);
        assert!((output[0] - reference).abs() < 1e-5);
    }
    panel(&mut d);
    assert_eq!(d.app.bench.source, insert);
    let slider = d.app.bench.slider.unwrap();
    d.click(pos2(slider.left() + 75., slider.center().y));
    d.click(d.app.bench.save_controls.unwrap().0.center());
    let adjusted = follow(&mut d, &mut agent);
    assert_ne!(
        adjusted["score"]["effects"][&id]["params"]["drive"],
        effect["score"]["effects"][&id]["params"]["drive"]
    );
    assert_eq!(
        adjusted["score"]["effects"][&id]["identity"],
        effect["score"]["effects"][&id]["identity"]
    );
    let pcm = hear(&mut d);
    assert_ne!(pcm, wet);
    // Space plays the whole song, which ends on the bar line after the
    // note: one four-beat bar at 108 BPM.
    let song = hear_song(&mut d);
    assert_eq!(song.len(), 106667);
    assert!(song.starts_with(&pcm));
    for grant in adjusted["authorizations"].as_array().unwrap() {
        // Only the two explicitly built, reviewed templates in this test.
        assert!(
            grant == &changed["score"]["instruments"]["01"]["identity"]
                || grant == &effect["score"]["effects"][&id]["identity"]
        );
        request(
            &mut agent,
            json!({"op":"authorize","identity":grant,"token":adjusted["token"]}),
        );
    }
    let wave = d.dir.path().join("typed.wav");
    request(
        &mut agent,
        json!({"op":"export","token":adjusted["token"],"path":wave}),
    );
    // What rings after the end faded long before it, so the export holds
    // exactly the song as heard.
    assert!(hound::WavReader::open(wave)
        .unwrap()
        .samples::<f32>()
        .map(Result::unwrap)
        .eq(song.iter().flatten().copied()));
    d.space();
    d.pull(4096);
    d.space();
    d.wait(|a| !a.playing);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
    assert_eq!(d.status()["playing"], false);
    assert_eq!(fs::read(starter_file).unwrap(), old_bytes);
    assert_eq!(fs::read(file).unwrap(), original.as_bytes());
    let texts: Vec<_> = fs::read_dir(d.workspace().parent().unwrap())
        .unwrap()
        .flatten()
        .map(|p| p.path())
        .filter(|p| p.to_string_lossy().ends_with(".draft.0.py"))
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    for text in [original, &edited, invalid, duplicate, insert] {
        assert!(texts.iter().any(|s| s == text));
    }
    eprintln!("Python (typed) panel compiled Flare and Veil, rejected NumPy at 2:1 and verbatim duplicate name at 1:33, preserved {} .py drafts, compared 48000 filter frames and matched WAV",texts.len());
}

#[test]
fn starter_panel_changes_timbre_without_building_and_undo_restores_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut agent = Desk::default();
    let first = request(&mut agent, json!({"op":"new","bpm":108,"path":path}));
    let first = request(
        &mut agent,
        json!({"op":"add_channel","token":first["token"],"kind":"instrument","voice":"Glass Keys","id":"01"}),
    );
    let original = request(
        &mut agent,
        json!({"op":"edit","token":first["token"],"edits":[
            {"path":["notes","n"],"value":{"pitch":57,"velocity":96,"instrument":"01","span":[128,8000]}}
        ]}),
    );
    let mut d = desktop(dir);
    request(&mut agent, json!({"op":"open","path":d.workspace()}));
    let keys = hear(&mut d);
    panel(&mut d);
    assert_eq!(d.app.bench.source, philoop::starter::SOURCE);
    d.click(d.app.bench.bass.unwrap().center());
    d.frame(vec![]);
    let (rect, enabled) = d.app.bench.save_controls.unwrap();
    assert!(enabled);
    d.click(rect.center());
    let changed = follow(&mut d, &mut agent);
    assert_eq!(
        changed["score"]["instruments"]["01"]["params"]["voice"],
        "Bass"
    );
    assert_eq!(changed["files"], original["files"]);
    assert_ne!(keys, hear(&mut d));
    let undo = d.app.bench.undo.clone().unwrap();
    d.app.send(json!({"op":"processor_undo","target":undo}));
    let restored = follow(&mut d, &mut agent);
    assert_eq!(restored["score"], original["score"]);
    assert_eq!(keys, hear(&mut d));
}

#[test]
fn long_diagnostics_never_move_the_source_text() {
    use super::super::pages::open;
    let mut d = open();
    d.app.select_channel("keys");
    panel(&mut d);
    d.click(d.app.bench.python_instrument.unwrap().center());
    for _ in 0..4 {
        d.frame(vec![]);
    }
    let top = d.app.bench.text.unwrap().min;
    // Each failed build names a fresh temporary draft, so the message is cut
    // at a different point. A cut that fills the strip can round past its
    // edge, and the dialog keeps any width it gains.
    let chars = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    for n in 0..256u64 {
        let id = n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let tmp: String = (0..6)
            .map(|i| chars[(id >> (i * 6)) as usize % chars.len()] as char)
            .collect();
        d.app.bench.error = format!(
            r#"Draft retained at \\?\C:\Users\runneradmin\AppData\Local\Temp\.tmp{tmp}\philoop-{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}.draft.json: instruments/01 "python" build failed"#,
            id as u32,
            (id >> 32) as u16,
            (id >> 48) & 0xfff,
            (id >> 20) & 0xfff,
            id.rotate_left(17) & 0xffff_ffff_ffff,
        );
        for _ in 0..3 {
            d.frame(vec![]);
        }
        assert_eq!(top, d.app.bench.text.unwrap().min, "{}", d.app.bench.error);
    }
}

#[test]
#[ignore = "reviewed typed template and matching trusted compiler"]
fn typed_python_build_keeps_new_input_on_success_and_failure() {
    use super::super::pages::{open, saved, token};
    let mut d = open();
    d.app.select_channel("keys");
    d.app.send(json!({"op":"source"}));
    saved(&mut d);
    for _ in 0..4 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.python_instrument.unwrap().center());
    for _ in 0..4 {
        d.frame(vec![]);
    }
    for invalid in [true, false] {
        let old = token(&d);
        d.app.bench.source = if invalid {
            "import numpy".into()
        } else {
            include_str!("../../templates/flare.py").into()
        };
        let original = d.app.bench.source.clone();
        for _ in 0..4 {
            d.frame(vec![]);
        }
        let top = d.app.bench.text.unwrap().min;
        let (tx, rx) = std::sync::mpsc::channel();
        let original_events = std::mem::replace(&mut d.app.bridge.events, rx);
        d.click(d.app.bench.save.unwrap().center());
        assert!(d.app.bench.busy);
        d.frame(vec![]);
        assert_eq!(top, d.app.bench.text.unwrap().min);
        d.click(top + vec2(6., 10.));
        d.frame(vec![Input::Text("123".into())]);
        let draft = d.app.bench.source.clone();
        assert_ne!(draft, original);
        tx.send(
            original_events
                .recv_timeout(Duration::from_secs(60))
                .unwrap(),
        )
        .unwrap();
        d.frame(vec![]);
        d.app.bridge.events = original_events;
        saved(&mut d);
        assert!(d.app.dialog == Dialog::Sources);
        assert_eq!(draft, d.app.bench.source);
        assert_eq!(top, d.app.bench.text.unwrap().min);
        d.frame(vec![Input::Text("4".into())]);
        assert!(d.app.bench.source.contains("1234"));
        if invalid {
            assert_eq!(token(&d), old);
            assert!(d.app.bench.error.contains("Draft retained"));
        } else {
            assert!(d.app.bench.error.is_empty(), "{}", d.app.bench.error);
            assert_ne!(token(&d), old);
            let view = philoop::snapshot(&d.workspace(), None).unwrap();
            assert_eq!(
                view["score"]["instruments"]["keys"]["spec"]["source"],
                original
            );
        }
    }
}
