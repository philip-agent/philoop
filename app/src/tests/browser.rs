use super::pages::{at, click, double_click, menu, saved};
use super::*;
use crate::editor::Label;
use crate::windows::Win;

fn texts(d: &mut Desktop) -> Vec<String> {
    d.frame_output(vec![], false)
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

fn shows(d: &mut Desktop, text: &str) -> bool {
    texts(d).iter().any(|t| t == text)
}

fn lists(d: &mut Desktop, text: &str) -> bool {
    let browser = d.app.editor.browser.rect;
    d.frame_output(vec![], false).shapes.iter().any(|s| {
        matches!(&s.shape, Shape::Text(t) if t.galley.text() == text && browser.contains(t.pos))
    })
}

fn data(d: &Desktop) -> &authoring_bridge::Pages {
    data_of(&d.app)
}

fn data_of(a: &Studio) -> &authoring_bridge::Pages {
    a.song.as_ref().unwrap().pages.as_ref().unwrap()
}

fn wav(path: &std::path::Path) {
    std::fs::write(
        path,
        philoop::listen::wav(48000, &vec![[0.25, -0.25]; 4800], false).unwrap(),
    )
    .unwrap();
}

fn drag_to(d: &mut Desktop, from: Pos2, to: Pos2) {
    d.frame(vec![]);
    d.motion(from);
    d.button(from, true);
    for i in 1..=10 {
        d.motion(from + (to - from) * (i as f32 / 10.));
    }
}

fn drag(d: &mut Desktop, from: Pos2, to: Pos2) {
    drag_to(d, from, to);
    d.button(to, false);
    d.frame(vec![]);
    d.check();
}

fn right_click(d: &mut Desktop, key: &str) {
    d.frame(vec![]);
    let at = at(d, key);
    d.motion(at);
    for pressed in [true, false] {
        d.frame(vec![Input::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
    d.frame(vec![]);
    d.frame(vec![]);
    d.check();
}

fn answered(d: &mut Desktop, request: &str, reply: &str) {
    d.app
        .agent
        .post(&json!({"harness":"Codex","model":"GPT-6.3 Astra",
        "stdin":json!({"request":request}).to_string(),"listening":{}}));
    d.app.agent.started();
    d.app.agent.finished(assistant::Finished {
        reply: Some(reply.into()),
        success: Some(true),
        ..Default::default()
    });
}

fn sample_catalog() -> authoring_bridge::Catalog {
    authoring_bridge::Catalog {
        items: vec![
            authoring_bridge::Provider {
                id: "agy".into(),
                name: "Antigravity".into(),
                model: "gemini-helium".into(),
                model_name: "Gemini Helium".into(),
                effort: "high".into(),
                custom_model: false,
                models: vec![
                    authoring_bridge::ModelOption {
                        id: "gemini-4-neon".into(),
                        name: "Gemini Neon".into(),
                        efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                        default_effort: "high".into(),
                    },
                    authoring_bridge::ModelOption {
                        id: "gemini-helium".into(),
                        name: "Gemini Helium".into(),
                        efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                        default_effort: "high".into(),
                    },
                ],
                custom_efforts: vec!["".into(), "low".into(), "high".into()],
                install_url: None,
                package: String::new(),
                entry: Some("/app/agy".into()),
                managed: false,
                occupied: false,
            },
            authoring_bridge::Provider {
                id: "codex".into(),
                name: "Codex".into(),
                model: "gpt-6.3-astra".into(),
                model_name: "GPT-6.3 Astra".into(),
                effort: String::new(),
                custom_model: false,
                models: vec![authoring_bridge::ModelOption {
                    id: "gpt-6.3-astra".into(),
                    name: "GPT-6.3 Astra".into(),
                    efforts: vec!["".into(), "low".into(), "medium".into(), "high".into()],
                    default_effort: String::new(),
                }],
                custom_efforts: vec!["".into(), "low".into(), "high".into()],
                install_url: None,
                package: "@openai/codex".into(),
                entry: Some("/app/codex".into()),
                managed: false,
                occupied: false,
            },
        ],
        ..Default::default()
    }
}

#[test]
fn agent_sessions_live_under_agents_with_their_own_drafts() {
    let mut d = super::untitled::launch();
    assert_eq!(d.app.editor.browser.label, Label::Instruments);
    assert!(d.app.agent.sessions().is_empty());
    assert!(d.app.agent.shown().is_none());
    assert!(shows(&mut d, "New session") && !shows(&mut d, "Send"));
    let split_x = at(&d, "browser-split").x;
    let sidebar_new = d
        .frame_output(vec![], false)
        .shapes
        .iter()
        .filter(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "New session" && t.pos.x < split_x))
        .count();
    assert_eq!(sidebar_new, 1, "expected one New session row in sidebar");

    click(&mut d, "browser-new-session");
    assert!(d.app.dialog == Dialog::NewSession);
    assert!(d.app.agent.sessions().is_empty());
    assert_eq!(d.app.editor.browser.label, Label::Instruments);
    d.wait(|a| !a.bridge.unsettled());
    d.frame(vec![]);
    let outside = pos2(40., 40.);
    d.motion(outside);
    d.button(outside, true);
    d.button(outside, false);
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::None);
    assert!(d.app.agent.sessions().is_empty());

    click(&mut d, "browser-new-session");
    d.frame(vec![]);
    click(&mut d, "new-session-harness");
    d.frame(vec![]);
    assert!(d
        .app
        .ctx
        .memory(|m| m.is_popup_open(Id::new("new-session-harness-popup"))));
    d.motion(outside);
    d.button(outside, true);
    d.button(outside, false);
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::NewSession);
    assert!(!d
        .app
        .ctx
        .memory(|m| m.is_popup_open(Id::new("new-session-harness-popup"))));
    click(&mut d, "new-session-cancel");
    assert!(d.app.dialog == Dialog::None);
    assert!(d.app.agent.sessions().is_empty());
    assert_eq!(d.app.editor.browser.label, Label::Instruments);

    d.wait(|a| !a.bridge.unsettled());
    d.app.agent.detected(sample_catalog());
    click(&mut d, "browser-new-session");
    d.frame(vec![]);
    assert!(!shows(&mut d, "·  Gemini Helium  ·  High"));
    click(&mut d, "new-session-harness");
    d.frame(vec![]);
    assert!(shows(&mut d, "·  Gemini Helium  ·  High"));
    click(&mut d, "new-session-harness-agy");
    d.frame(vec![]);
    click(&mut d, "new-session-model-gemini-4-neon");
    d.frame(vec![]);
    click(&mut d, "new-session-effort-xhigh");
    d.frame(vec![]);
    assert!(shows(&mut d, "·  Gemini Neon  ·  XHigh"));
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::NewSession);
    assert!(!shows(&mut d, "·  Gemini Neon  ·  XHigh"));
    click(&mut d, "new-session-create");
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(d.app.editor.browser.label, Label::Session);
    assert_eq!(d.app.agent.sessions().len(), 1);
    let first = d.app.agent.shown().unwrap().id;
    let first_provider = d.app.agent.shown().unwrap().provider.as_ref().unwrap();
    assert_eq!(first_provider.id, "agy");
    assert_eq!(first_provider.model, "gemini-4-neon");
    assert_eq!(first_provider.effort, "xhigh");
    assert!(shows(&mut d, "Send"));
    assert!(shows(&mut d, "Antigravity · Gemini Neon"));
    answered(
        &mut d,
        "Tighten the kick\nand the snare",
        "The kick is tighter.",
    );
    assert!(shows(&mut d, "Tighten the kick"));
    assert!(shows(&mut d, "The kick is tighter."));
    d.app.agent.write("And brighter");

    click(&mut d, "browser-new-session");
    d.frame(vec![]);
    click(&mut d, "new-session-harness");
    d.frame(vec![]);
    click(&mut d, "new-session-search");
    d.frame(vec![Input::Text("astra".into())]);
    d.frame(vec![]);
    click(&mut d, "new-session-search-codex-gpt-6.3-astra");
    d.frame(vec![]);
    click(&mut d, "new-session-effort-low");
    d.frame(vec![]);
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    click(&mut d, "new-session-name");
    d.frame(vec![Input::Text("Bass mix".into())]);
    d.key(Key::Enter, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(d.app.agent.sessions().len(), 2);
    let second = d.app.agent.shown().unwrap().id;
    assert_ne!(first, second);
    assert_eq!(d.app.agent.draft(), ("", 0));
    assert!(shows(&mut d, "Bass mix"));
    assert!(!shows(&mut d, "The kick is tighter."));
    let second_provider = d.app.agent.shown().unwrap().provider.as_ref().unwrap();
    assert_eq!(second_provider.id, "codex");
    assert_eq!(second_provider.effort, "low");
    d.app.agent.write("Round the bass");

    click(&mut d, &format!("browser-session-{first}"));
    assert_eq!(d.app.agent.draft(), ("And brighter", 2));
    assert_eq!(
        d.app.agent.shown().unwrap().provider.as_ref().unwrap().id,
        "agy"
    );
    assert!(shows(&mut d, "The kick is tighter."));
    click(&mut d, "browser-audio effects");
    assert!(!shows(&mut d, "Send"));
    click(&mut d, &format!("browser-session-{second}"));
    assert_eq!(d.app.agent.shown().unwrap().id, second);
    assert_eq!(d.app.agent.draft(), ("Round the bass", 0));

    click(&mut d, "browser-new-session");
    d.frame(vec![]);
    click(&mut d, "new-session-harness");
    d.frame(vec![]);
    click(&mut d, "new-session-harness-offline");
    d.frame(vec![]);
    d.key(Key::Enter, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::None);
    assert!(d.app.range.is_none());
    let third = d.app.agent.shown().unwrap().id;
    assert!(d.app.agent.shown().unwrap().provider.is_none());
    assert!(shows(&mut d, "Offline session"));

    for id in [third, second] {
        right_click(&mut d, &format!("browser-session-{id}"));
        click(&mut d, &format!("browser-delete-session-{id}"));
    }
    assert_eq!(d.app.agent.sessions().len(), 1);
    assert_eq!(d.app.agent.shown().unwrap().id, first);
    assert_eq!(d.app.editor.browser.label, Label::Session);
    right_click(&mut d, &format!("browser-session-{first}"));
    click(&mut d, &format!("browser-delete-session-{first}"));
    assert!(d.app.agent.sessions().is_empty());
    assert!(d.app.agent.shown().is_none());
    assert_eq!(d.app.editor.browser.label, Label::Instruments);
    assert!(!shows(&mut d, "Send"));

    d.app.create_session("Temp".into(), None);
    d.frame(vec![]);
    assert_eq!(d.app.editor.browser.label, Label::Session);
    menu(&mut d, "FILE", "new");
    d.wait(|a| a.agent.sessions().is_empty() && !a.opening() && !a.reloading);
    d.frame(vec![]);
    assert_eq!(d.app.editor.browser.label, Label::Instruments);
    assert_eq!(d.app.agent.draft(), ("", 0));
}

fn front(d: &mut Desktop, pane: crate::editor::Pane) {
    d.app.show_pane(pane);
    d.app.editor.bottom.height = Some(if pane == crate::editor::Pane::Mixer {
        525.
    } else {
        180.
    });
    for _ in 0..3 {
        d.frame(vec![]);
    }
}

fn load(d: &mut Desktop, name: &str, to: Pos2) {
    let from = at(d, &format!("browser-item-{name}"));
    drag(d, from, to);
    saved(d);
}

fn undo(d: &mut Desktop) {
    let t = super::pages::token(d);
    d.key(Key::Z, Modifiers::COMMAND);
    super::pages::settle(d, &t);
}

fn hear(d: &mut Desktop) {
    let expected = d.reference();
    d.space();
    d.wait(|a| a.playing() && !a.pending());
    compare(&d.pull(4800), &expected[..4800]);
    d.space();
}

#[test]
fn instruments_and_effects_load_by_double_click_or_a_drag_onto_a_window() {
    let mut d = super::untitled::launch();
    front(&mut d, crate::editor::Pane::Playlist);
    assert!(lists(&mut d, "Sampler"));
    double_click(&mut d, "browser-item-Sampler");
    saved(&mut d);
    assert_eq!(data(&d).view.tracks[1].id, "sampler-2");
    undo(&mut d);
    let to = d.app.playlist_spot(2, 400.);
    let before = super::pages::token(&d);
    let from = at(&d, "browser-item-Sampler");
    drag_to(&mut d, from, to);
    d.key(Key::Escape, Modifiers::NONE);
    d.button(to, false);
    saved(&mut d);
    assert_eq!(super::pages::token(&d), before);
    assert_eq!(data(&d).view.tracks.len(), 1);
    load(&mut d, "Sampler", to);
    assert_eq!(data(&d).view.tracks.len(), 2);
    assert_eq!(d.app.song.as_ref().unwrap().tracks[2].id, "sampler-2");
    undo(&mut d);
    load(&mut d, "Sampler", pos2(400., 800.));
    assert_eq!(data(&d).view.tracks.len(), 1);

    front(&mut d, crate::editor::Pane::Mixer);
    let empty = at(&d, "mixer-empty");
    load(&mut d, "Sampler", empty);
    assert_eq!(data(&d).view.tracks.len(), 2);
    undo(&mut d);
    d.app.select_track("backing");
    click(&mut d, "browser-audio effects");
    let slot = at(&d, "mixer-slot-3");
    load(&mut d, "lowpass", slot);
    assert_eq!(
        data(&d).view.master.slots[2].as_ref().unwrap().id,
        "lowpass"
    );
    double_click(&mut d, "browser-item-gain");
    saved(&mut d);
    assert_eq!(data(&d).view.master.slots[0].as_ref().unwrap().id, "gain");
    undo(&mut d);
    load(&mut d, "gain", slot);
    assert_eq!(data(&d).view.master.slots[2].as_ref().unwrap().id, "gain");
    undo(&mut d);
    undo(&mut d);
    assert!(data(&d).view.master.slots.iter().all(Option::is_none));
}

#[test]
fn pact_and_sampler_drops_replace_only_the_instrument_and_respect_track_kind() {
    let mut d = super::pages::open();
    front(&mut d, crate::editor::Pane::Playlist);
    let library = tempfile::tempdir().unwrap();
    for (file, source) in [
        (
            "pulse.pact",
            r#"plugin "Pulse" { id: "org.philoop.test.pulse", kind: instrument, voices: 4, tail: 0, }
          voice { fn render(note: Note) -> (f32, f32) { let y = note.velocity * 0.1; (y, y) } }
          fn process(l: f32, r: f32) -> (f32, f32) { (l, r) }"#,
        ),
        (
            "half.pact",
            r#"plugin "Half" { id: "org.philoop.test.half", kind: effect, }
          fn process(l: f32, r: f32) -> (f32, f32) { (l*0.5, r*0.5) }"#,
        ),
    ] {
        let compiled = philoop_engine::pact::lang::compile(source).unwrap();
        std::fs::write(
            library.path().join(file),
            serde_json::to_vec(&compiled.bundle).unwrap(),
        )
        .unwrap();
    }
    wav(&library.path().join("Clap.wav"));
    d.app.add_place(library.path().to_owned());
    d.frame(vec![]);
    let to = d.app.playlist_spot(8, 100.);
    load(&mut d, "pulse.pact", to);
    assert_eq!(data(&d).view.tracks[7].name, "Pulse");
    assert_eq!(
        d.app.song.as_ref().unwrap().tracks[8].id,
        data(&d).view.tracks[7].id
    );
    undo(&mut d);
    let original = d.reference();
    let to = d.app.playlist_spot(4, 1200.);
    load(&mut d, "pulse.pact", to);
    let keys = &data(&d).view.tracks[3];
    assert_eq!(keys.instrument.as_ref().unwrap().label, "Pulse");
    assert_eq!(keys.strip.effects[0].0, "colour");
    assert_eq!(data(&d).view.clips.len(), 32);
    assert_ne!(original, d.reference());
    hear(&mut d);
    let header = at(&d, "track-keys");
    load(&mut d, "half.pact", header);
    assert_eq!(data(&d).view.tracks[3].strip.effects.len(), 2);
    hear(&mut d);
    undo(&mut d);
    load(&mut d, "Clap.wav", header);
    assert!(data(&d).view.tracks[3]
        .instrument
        .as_ref()
        .unwrap()
        .sample
        .is_some());
    hear(&mut d);
    undo(&mut d);
    click(&mut d, "browser-instruments");
    load(&mut d, "Sampler", header);
    assert!(data(&d).view.tracks[3].instrument.as_ref().unwrap().sampler);
    assert_eq!(data(&d).view.clips.len(), 32);
    hear(&mut d);
    undo(&mut d);
    undo(&mut d);
    assert_eq!(original, d.reference());

    for kind in ["bus", "audio"] {
        d.app.edit(json!({"op":"add_track","kind":kind}));
        saved(&mut d);
        let t = super::pages::token(&d);
        let lane = d.app.playlist_spot(8, 1200.);
        load(&mut d, "Sampler", lane);
        assert_eq!(d.app.status, "Instruments go on instrument tracks");
        assert_eq!(super::pages::token(&d), t);
        undo(&mut d);
    }
}

fn interrupt_start(
    d: &mut Desktop,
    start: impl FnOnce(&mut Desktop),
    replace: impl FnOnce(&mut Desktop),
) {
    let (reached, paused) = std::sync::mpsc::channel();
    let (resume, release) = std::sync::mpsc::channel();
    let control = d.app.control.as_ref().unwrap();
    let epoch = control.epoch();
    control.before_start_for_test(move || {
        reached.send(()).unwrap();
        let _ = release.recv_timeout(Duration::from_secs(15));
    });
    start(d);
    paused.recv_timeout(Duration::from_secs(15)).unwrap();
    replace(d);
    assert!(d.app.control.as_ref().unwrap().epoch() > epoch);
    resume.send(()).unwrap();
    d.inspect(|_| ());
    d.frame(vec![]);
}

#[test]
fn double_click_loads_the_sample_while_its_preview_is_starting() {
    let mut d = super::untitled::launch();
    let folder = tempfile::tempdir().unwrap();
    wav(&folder.path().join("Kick.wav"));
    d.app.probes.folder_path = Some(folder.path().to_owned());
    click(&mut d, "browser-add-folder");
    let before = super::pages::token(&d);
    interrupt_start(
        &mut d,
        |d| {
            click(d, "browser-item-Kick.wav");
            assert!(d.app.playing_file());
        },
        |d| click(d, "browser-item-Kick.wav"),
    );
    d.check();
    super::pages::settle(&mut d, &before);
    assert!(data(&d).view.tracks[0]
        .instrument
        .as_ref()
        .unwrap()
        .sample
        .is_some());
    assert!(!d.app.playing());
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
}

fn preview_files(d: &Desktop) -> (PathBuf, PathBuf) {
    let sample = d.dir.path().join("sample.wav");
    let note = d.dir.path().join("note.wav");
    wav(&sample);
    std::fs::write(
        &note,
        philoop::listen::wav(48000, &vec![[0.5, 0.5]; 4800], false).unwrap(),
    )
    .unwrap();
    (sample, note)
}

#[test]
fn a_blocked_file_start_cannot_outlive_the_last_preview_or_note_command() {
    #[derive(Clone, Copy, Debug)]
    enum Command {
        Sample,
        Note,
        Stop,
        StopNote,
        ExpireSample,
    }
    use Command::*;

    let mut d = super::untitled::launch();
    let (sample, note) = preview_files(&d);
    let issue = |d: &mut Desktop, command| match command {
        Sample => d.app.preview_sample(&sample),
        Note => d.app.play_audio_note(note.clone()),
        Stop => d.app.stop(),
        StopNote => d.app.stop_audio_note(),
        ExpireSample => d.app.tick_preview(Instant::now() + Duration::from_secs(6)),
    };
    for blocked in [Sample, Note] {
        for replacement in [Sample, Note, Stop] {
            for last in [Sample, Note, Stop, StopNote, ExpireSample] {
                let trace = [blocked, replacement, last];
                eprintln!("Blocked start {trace:?}");
                interrupt_start(
                    &mut d,
                    |d| issue(d, blocked),
                    |d| {
                        issue(d, replacement);
                        issue(d, last);
                    },
                );
                let (expected, playing_note) = match (replacement, last) {
                    (_, Sample) | (Sample, StopNote) => (Some([0.25, -0.25]), None),
                    (_, Note) | (Note, ExpireSample) => (Some([0.5, 0.5]), Some(note.as_path())),
                    _ => (None, None),
                };
                let audio = d.pull(128);
                assert_eq!(d.app.playing_file(), expected.is_some(), "{trace:?}");
                assert_eq!(
                    d.app.audio_note().map(|(file, _)| file),
                    playing_note,
                    "{trace:?}"
                );
                assert!(
                    audio.iter().all(|&v| v == expected.unwrap_or_default()),
                    "{trace:?}"
                );
                d.app.stop();
            }
        }
    }
}

#[test]
fn preview_timeout_and_note_controls_belong_only_to_the_current_file() {
    let mut d = super::untitled::launch();
    let (sample, note) = preview_files(&d);
    d.app.preview_sample(&sample);
    assert_eq!(d.pull(128), vec![[0.25, -0.25]; 128]);
    d.app.play_audio_note(note.clone());
    d.app.tick_preview(Instant::now() + Duration::from_secs(6));
    assert_eq!(d.app.audio_note().unwrap().0, note);
    assert_eq!(d.pull(128), vec![[0.5, 0.5]; 128]);
    d.app.preview_sample(&sample);
    assert!(d.app.audio_note().is_none());
    d.app.stop_audio_note();
    assert_eq!(d.pull(128), vec![[0.25, -0.25]; 128]);
    d.app.tick_preview(Instant::now() + Duration::from_secs(6));
    assert!(!d.app.playing());
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
}

#[test]
fn preview_cannot_replace_a_song_and_stop_cancels_its_deferred_start() {
    let mut d = super::pages::open();
    let sample = d.dir.path().join("Kick.wav");
    wav(&sample);
    let before = super::pages::token(&d);
    assert!(d.app.edit(json!({"op":"track","track":"keys","mute":true})));
    d.app.play();
    assert!(d.app.play_pending());
    d.app.preview_sample(&sample);
    assert!(d.app.playing_song() && d.app.play_pending());
    d.app.stop();
    super::pages::settle(&mut d, &before);
    assert!(
        !d.app.play_pending() && !d.app.playing(),
        "stop must cancel the queued start"
    );
    assert!(!d.inspect(|s| s.status()["playing"] == true));
}

#[test]
fn stop_and_play_replace_an_in_flight_song_start() {
    let mut d = super::pages::open();
    let expected = d.reference();
    interrupt_start(&mut d, Desktop::space, |d| {
        d.space();
        d.space();
    });
    d.check();
    assert!(d.app.playing() && !d.app.playing_file());
    compare(&d.pull(4800), &expected[..4800]);
}

#[test]
fn a_real_wav_error_still_surfaces_when_stop_races_the_preview() {
    let mut d = super::untitled::launch();
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Broken.wav"), b"invalid WAV contents").unwrap();
    d.app.probes.folder_path = Some(folder.path().to_owned());
    click(&mut d, "browser-add-folder");
    interrupt_start(
        &mut d,
        |d| click(d, "browser-item-Broken.wav"),
        |d| d.app.stop(),
    );
    assert!(matches!(&d.app.dialog, Dialog::Error(e) if e.contains("expected RIFF WAV")));
}

#[test]
fn a_folder_added_to_places_lists_its_audio_to_preview_and_load() {
    let mut d = super::untitled::launch();
    let library = tempfile::tempdir().unwrap();
    let loops = library.path().join("Loops");
    std::fs::create_dir(&loops).unwrap();
    wav(&library.path().join("Kick 808.wav"));
    wav(&loops.join("Beat.wav"));
    std::fs::write(library.path().join("Notes.txt"), b"not audio").unwrap();
    let before: Vec<_> = std::fs::read_dir(library.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    d.app.probes.folder_path = Some(library.path().to_owned());
    click(&mut d, "browser-add-folder");
    assert_eq!(
        d.app.editor.browser.label,
        Label::Folder(library.path().to_owned())
    );
    assert!(shows(&mut d, "Loops") && shows(&mut d, "Kick 808"));
    assert!(!shows(&mut d, "Notes") && !shows(&mut d, "Beat"));
    click(&mut d, "browser-item-Loops");
    assert!(shows(&mut d, "Beat"));
    click(&mut d, "browser-item-Kick 808.wav");
    assert!(d.app.playing() && d.app.playing_file());
    d.app.stop();
    let ctx = d.app.ctx.clone();
    let next_click =
        ctx.input(|i| i.time) + ctx.options(|o| o.input_options.max_double_click_delay);
    while ctx.input(|i| i.time) <= next_click {
        d.frame(vec![]);
    }
    assert_eq!(d.app.editor.track, "sampler");
    let t = super::pages::token(&d);
    double_click(&mut d, "browser-item-Kick 808.wav");
    super::pages::settle(&mut d, &t);
    assert!(data(&d).view.tracks[0]
        .instrument
        .as_ref()
        .unwrap()
        .sample
        .is_some());
    undo(&mut d);
    for (key, count, audio) in [
        ("new-sampler", 2, 0),
        ("new-audio", 2, 1),
        ("selected", 1, 0),
    ] {
        right_click(&mut d, "browser-item-Kick 808.wav");
        click(&mut d, &format!("browser-open-{key}"));
        saved(&mut d);
        assert_eq!(data(&d).view.tracks.len(), count);
        assert_eq!(data(&d).view.audio.len(), audio);
        if audio == 0 {
            assert!(data(&d).view.tracks[count - 1]
                .instrument
                .as_ref()
                .unwrap()
                .sample
                .is_some());
        }
        undo(&mut d);
    }
    front(&mut d, crate::editor::Pane::Playlist);
    let refused = d.app.playlist_spot(1, 100.);
    load(&mut d, "Beat.wav", refused);
    assert_eq!(d.app.status, "Audio clips go on audio tracks");
    assert!(data(&d).view.audio.is_empty());
    let to = d.app.playlist_spot(2, 4000.);
    load(&mut d, "Beat.wav", to);
    assert_eq!(data(&d).view.audio.len(), 1);
    let start = data(&d).view.audio[0].start;
    assert!(start > 0);
    let to = d.app.playlist_spot(2, 100.);
    load(&mut d, "Kick 808.wav", to);
    assert_eq!(data(&d).view.audio[0].start, 0);
    assert_eq!(data(&d).view.audio[1].track, data(&d).view.audio[0].track);
    hear(&mut d);
    undo(&mut d);
    let track = data(&d).view.audio[0].track.clone();
    d.app.select_track(&track);
    d.app.song_position(start);
    double_click(&mut d, "browser-item-Kick 808.wav");
    saved(&mut d);
    assert_eq!(data(&d).view.audio[1].start, start);
    assert_eq!(data(&d).view.tracks.len(), 3);
    undo(&mut d);
    undo(&mut d);

    right_click(&mut d, "browser-folder-0");
    click(&mut d, "browser-remove-folder-0");
    assert!(d.app.editor.browser.folders.is_empty());
    assert_eq!(d.app.editor.browser.label, Label::Project);
    let after: Vec<_> = std::fs::read_dir(library.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(after, before);
    let gone = library.path().join("Gone");
    d.app.add_place(gone.clone());
    assert!(shows(&mut d, "This folder is missing"));
    assert!(!gone.exists());
}

#[test]
fn the_current_project_lists_tracks_and_changes() {
    let mut d = super::pages::open();
    click(&mut d, "browser-project");
    for name in ["Tracks", "Changes", "Keys", "Kick", "Pad"] {
        assert!(lists(&mut d, name), "{name}");
    }
    click(&mut d, "browser-track-pad");
    assert_eq!(d.app.editor.track, "pad");
    double_click(&mut d, "browser-track-pad");
    assert!(d
        .app
        .editor
        .windows
        .is_visible(&Win::Instrument("pad".into())));
    assert!(shows(&mut d, "Edits to this song will appear here."));
    let t = super::pages::token(&d);
    crate::editor::Parameter::Gain("pad".into()).finish(&mut d.app, 1., 0.5);
    super::pages::settle(&mut d, &t);
    assert!(shows(&mut d, "Local edit"));
    click(&mut d, "browser-item-Tracks");
    assert!(!lists(&mut d, "Kick"));
}

#[test]
fn ctrl_f_searches_sessions_instruments_the_project_and_places() {
    let mut d = super::untitled::launch();
    let library = tempfile::tempdir().unwrap();
    let deep = library.path().join("Drums").join("Acoustic");
    std::fs::create_dir_all(&deep).unwrap();
    wav(&deep.join("Sampler Room.wav"));
    d.app.add_place(library.path().to_owned());
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    answered(&mut d, "Make the sampler punchier", "Done.");
    d.key(Key::F8, Modifiers::ALT);
    assert!(!d.app.editor.browser.visible());
    d.key(Key::F, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(d.app.editor.browser.visible());
    d.frame(vec![Input::Text("sampler".into())]);
    assert_eq!(d.app.editor.browser.search, "sampler");
    d.wait(|a| a.editor.browser.search == "sampler" && !a.opening());
    let start = Instant::now();
    while !shows(&mut d, "Sampler Room") {
        assert!(start.elapsed() < Duration::from_secs(30));
        thread::sleep(Duration::from_millis(5));
    }
    for text in [
        "Make the sampler punchier",
        "Agents",
        "Sampler",
        "Instruments",
        "Current project",
        "Sampler Room",
    ] {
        assert!(shows(&mut d, text), "{text}");
    }
    assert!(!shows(&mut d, "Lowpass"));
    double_click(&mut d, "browser-item-Sampler");
    d.wait(|a| !a.pending() && data_of(a).view.tracks.len() == 2);
    click(&mut d, "browser-search");
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    assert!(d.app.editor.browser.search.is_empty());
    assert!(!shows(&mut d, "Sampler Room"));
    let session = d.app.agent.shown().unwrap().id;
    d.app.create_session("Other".into(), None);
    d.frame(vec![]);
    click(&mut d, "browser-search");
    d.frame(vec![Input::Text("punchier".into())]);
    click(&mut d, &format!("browser-found-session-{session}"));
    assert_eq!(d.app.agent.shown().unwrap().id, session);
    assert!(d.app.editor.browser.search.is_empty());
}

#[test]
fn files_dropped_on_the_browser_join_the_session_or_places() {
    let mut d = super::untitled::launch();
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    let session = d.app.agent.shown().unwrap().id;
    let take = d.dir.path().join("Hum.wav");
    wav(&take);
    let folder = tempfile::tempdir().unwrap();
    let browser = d.app.editor.browser.rect;
    let inside = pos2(browser.right() - 60., browser.center().y);
    d.files(Some(inside), std::slice::from_ref(&take), true);
    d.frame(vec![]);
    assert_eq!(d.app.agent.notes().len(), 1);
    d.files(Some(inside), &[folder.path().to_owned()], true);
    d.frame(vec![]);
    assert_eq!(d.app.editor.browser.folders, [folder.path().to_owned()]);
    assert_eq!(
        d.app.editor.browser.label,
        Label::Folder(folder.path().to_owned())
    );
    d.files(Some(inside), std::slice::from_ref(&take), true);
    d.frame(vec![]);
    click(&mut d, &format!("browser-session-{session}"));
    assert_eq!(d.app.agent.notes().len(), 1);
    d.files(None, std::slice::from_ref(&take), true);
    d.frame(vec![]);
    assert_eq!(d.app.agent.notes().len(), 2);
}

#[test]
fn the_browser_keeps_its_places_width_and_label_across_launches() {
    let home = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    let start = |home: &std::path::Path| {
        let app = Studio::launch(
            &Context::default(),
            None,
            Some(home.to_owned()),
            Output::Manual,
        )
        .unwrap();
        let mut d = Desktop {
            app,
            dir: tempfile::tempdir().unwrap(),
        };
        d.app.restore_settings(home.join("settings.json"));
        d.wait(|a| !a.opening() && a.song.is_some() && !a.reloading);
        d.frame(vec![]);
        d
    };
    let mut d = start(home.path());
    d.app.probes.folder_path = Some(library.path().to_owned());
    click(&mut d, "browser-add-folder");
    let width = d.app.editor.browser.rect.width();
    let edge = at(&d, "browser-edge");
    drag(&mut d, edge, edge + vec2(60., 0.));
    assert_eq!(d.app.editor.browser.rect.width(), width + 60.);
    let split = at(&d, "browser-split");
    drag(&mut d, split, split + vec2(20., 0.));
    let sidebar = at(&d, "browser-split").x - d.app.editor.browser.rect.left();
    click(&mut d, "browser-audio effects");
    drop(d);
    let mut again = start(home.path());
    assert_eq!(
        again.app.editor.browser.folders,
        [library.path().to_owned()]
    );
    assert_eq!(again.app.editor.browser.label, Label::Effects);
    assert_eq!(again.app.editor.browser.rect.width(), width + 60.);
    assert_eq!(
        at(&again, "browser-split").x - again.app.editor.browser.rect.left(),
        sidebar
    );
    menu(&mut again, "VIEW", "default-layout");
    again.frame(vec![]);
    assert_eq!(again.app.editor.browser.rect.width(), width);
}

#[test]
fn dragging_the_browser_snaps_collapses_and_restores_like_fl_studio() {
    let home = tempfile::tempdir().unwrap();
    let start = |home: &std::path::Path| {
        let app = Studio::launch(
            &Context::default(),
            None,
            Some(home.to_owned()),
            Output::Manual,
        )
        .unwrap();
        let mut d = Desktop {
            app,
            dir: tempfile::tempdir().unwrap(),
        };
        d.app.restore_settings(home.join("settings.json"));
        d.wait(|a| !a.opening() && a.song.is_some() && !a.reloading);
        d.frame(vec![]);
        d
    };
    let mut d = start(home.path());
    let initial = d.app.editor.browser.rect.width();
    let beside = d.app.editor.playlist_rect;
    let edge = at(&d, "browser-edge");
    let y = edge.y;

    d.motion(edge);
    d.button(edge, true);
    d.motion(pos2(360., y));
    d.frame(vec![]);
    assert!(!d.app.editor.browser.collapsed);
    assert_eq!(d.app.editor.browser.rect.width(), 360.);
    d.motion(pos2(220., y));
    d.frame(vec![]);
    assert!(!d.app.editor.browser.collapsed);
    assert_eq!(d.app.editor.browser.rect.width(), 300.);
    d.motion(pos2(120., y));
    d.frame(vec![]);
    assert!(d.app.editor.browser.collapsed);
    assert!(d.app.editor.browser.rect.width() <= 36.);
    assert!(!d.app.editor.browser.shows_session());
    assert!(!shows(&mut d, "Audio effects"));
    let expanded = d.app.editor.playlist_rect;
    assert!(expanded.left() < beside.left() && expanded.width() > beside.width());
    d.motion(pos2(200., y));
    d.frame(vec![]);
    assert!(!d.app.editor.browser.collapsed);
    assert_eq!(d.app.editor.browser.rect.width(), 300.);
    d.motion(pos2(120., y));
    d.frame(vec![]);
    assert!(d.app.editor.browser.collapsed);
    d.button(pos2(120., y), false);
    d.frame(vec![]);
    assert!(d.app.editor.browser.collapsed);

    let take = d.dir.path().join("Rail.wav");
    wav(&take);
    d.files(
        Some(d.app.editor.browser.rect.center()),
        std::slice::from_ref(&take),
        true,
    );
    d.frame(vec![]);
    assert!(d.app.agent.notes().is_empty());

    drop(d);
    let mut again = start(home.path());
    assert!(again.app.editor.browser.collapsed);
    assert!(again.app.editor.browser.rect.width() <= 36.);

    right_click(&mut again, "browser-edge");
    assert!(!again.app.editor.browser.collapsed);
    assert_eq!(again.app.editor.browser.rect.width(), initial);
    assert!(shows(&mut again, "Audio effects"));
    right_click(&mut again, "browser-edge");
    assert!(again.app.editor.browser.collapsed);

    let rail = at(&again, "browser-edge");
    again.motion(rail);
    again.button(rail, true);
    again.motion(pos2(100., y));
    again.frame(vec![]);
    assert!(again.app.editor.browser.collapsed);
    again.motion(pos2(200., y));
    again.frame(vec![]);
    assert!(!again.app.editor.browser.collapsed);
    assert_eq!(again.app.editor.browser.rect.width(), 300.);
    again.motion(pos2(380., y));
    again.frame(vec![]);
    assert_eq!(again.app.editor.browser.rect.width(), 380.);
    again.button(pos2(380., y), false);
    again.frame(vec![]);
    assert_eq!(again.app.editor.browser.rect.width(), 380.);

    right_click(&mut again, "browser-edge");
    assert!(again.app.editor.browser.collapsed);
    again.key(Key::F8, Modifiers::ALT);
    again.frame(vec![]);
    assert!(again.app.editor.browser.visible());
    assert_eq!(again.app.editor.browser.rect.width(), 380.);
    right_click(&mut again, "browser-edge");
    assert!(again.app.editor.browser.collapsed);
    again.key(Key::F, Modifiers::COMMAND);
    again.frame(vec![]);
    assert!(again.app.editor.browser.visible());
    assert_eq!(again.app.editor.browser.rect.width(), 380.);
    right_click(&mut again, "browser-edge");
    assert!(again.app.editor.browser.collapsed);
    menu(&mut again, "VIEW", "default-layout");
    again.frame(vec![]);
    assert!(again.app.editor.browser.visible());
    assert_eq!(again.app.editor.browser.rect.width(), initial);
}

#[test]
fn film_the_browser() {
    let mut d = super::pages::open();
    d.app.create_session(String::new(), None);
    d.frame(vec![]);
    answered(
        &mut d,
        "Make the kick punchier",
        "I raised the **Kick** track's volume by 2 dB.",
    );
    d.frame(vec![Input::PointerGone]);
    let mut film = super::pages::motion::Film("browser", 0);
    assert_eq!(d.app.editor.browser.label, Label::Session);
    film.snap(&mut d, "");
    click(&mut d, "browser-audio effects");
    d.frame(vec![Input::PointerGone]);
    assert_eq!(d.app.editor.browser.label, Label::Effects);
    film.snap(&mut d, "");
    click(&mut d, "browser-project");
    d.frame(vec![Input::PointerGone]);
    assert_eq!(d.app.editor.browser.label, Label::Project);
    film.snap(&mut d, "");
    let library = d.dir.path().join("Sample library");
    let loops = library.join("Loops");
    std::fs::create_dir_all(&loops).unwrap();
    wav(&library.join("Kick 808.wav"));
    wav(&loops.join("Beat.wav"));
    d.app.add_place(library);
    click(&mut d, "browser-item-Loops");
    d.frame(vec![Input::PointerGone]);
    film.snap(&mut d, "");
    click(&mut d, "browser-search");
    d.frame(vec![Input::Text("kick".into())]);
    d.frame(vec![Input::PointerGone]);
    film.snap(&mut d, "");
}
