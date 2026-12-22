//! The browser through the real frame: agent sessions under Agents, sounds
//! and effects under Categories loaded by a double-click or a drag onto a
//! window, folders added to Places with their samples, the current
//! project, search, files dropped on it and what it keeps for the next
//! launch.
use super::pages::{at, click, double_click, menu, saved};
use super::*;
use crate::fl::Label;
use crate::windows::Win;

/// Every text the next frame paints.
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

/// Whether the browser paints the text, as other windows show the same
/// names.
fn lists(d: &mut Desktop, text: &str) -> bool {
    let browser = d.app.fl.browser.rect;
    d.frame_output(vec![], false).shapes.iter().any(|s| {
        matches!(&s.shape, Shape::Text(t) if t.galley.text() == text && browser.contains(t.pos))
    })
}

fn data(d: &Desktop) -> &bridge::Pages {
    data_of(&d.app)
}

fn data_of(a: &Studio) -> &bridge::Pages {
    a.song.as_ref().unwrap().pages.as_ref().unwrap()
}

/// A short stereo WAV at the song's rate.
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

/// A reply that ran, as the harness would report it.
fn answered(d: &mut Desktop, request: &str, reply: &str) {
    d.app
        .agent
        .post(&json!({"harness":"Codex","model":"GPT-6.3 Astra",
        "stdin":json!({"request":request}).to_string(),"listening":{}}));
    d.app.agent.started();
    d.app.agent.finished(agent::Finished {
        reply: Some(reply.into()),
        success: Some(true),
        ..Default::default()
    });
}

/// Synthetic harness catalog for exercising the New session modal without
/// relying on local installations.
fn sample_catalog() -> bridge::Catalog {
    bridge::Catalog {
        items: vec![
            bridge::Provider {
                id: "agy".into(),
                name: "Antigravity".into(),
                model: "gemini-helium".into(),
                model_name: "Gemini Helium".into(),
                effort: "high".into(),
                custom_model: false,
                models: vec![
                    bridge::ModelOption {
                        id: "gemini-4-neon".into(),
                        name: "Gemini Neon".into(),
                        efforts: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                        default_effort: "high".into(),
                    },
                    bridge::ModelOption {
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
            bridge::Provider {
                id: "codex".into(),
                name: "Codex".into(),
                model: "gpt-6.3-astra".into(),
                model_name: "GPT-6.3 Astra".into(),
                effort: String::new(),
                custom_model: false,
                models: vec![bridge::ModelOption {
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
    // Launch starts on Instruments with zero sessions and no empty chat UI.
    assert_eq!(d.app.fl.browser.label, Label::Instruments);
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

    // Clicking New session opens the configuration modal without creating a
    // session. Clicking outside on the backdrop dismisses it cleanly (and
    // closes any open inner popover first without dismissing the modal).
    click(&mut d, "browser-new-session");
    assert!(d.app.dialog == Dialog::NewSession);
    assert!(d.app.agent.sessions().is_empty());
    assert_eq!(d.app.fl.browser.label, Label::Instruments);
    d.wait(|a| !a.bridge.unsettled());
    d.frame(vec![]);
    // Click outside dismisses the modal.
    let outside = pos2(40., 40.);
    d.motion(outside);
    d.button(outside, true);
    d.button(outside, false);
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::None);
    assert!(d.app.agent.sessions().is_empty());

    // Opening the inner Harness popover and clicking outside closes ONLY the
    // popover first; a second click outside dismisses the modal.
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
    assert_eq!(d.app.fl.browser.label, Label::Instruments);

    // Creating a session from the modal picks harness, model and reasoning
    // effort inside the unified Harness popover, lists it under Agents and
    // opens its chat UI.
    d.wait(|a| !a.bridge.unsettled());
    d.app.agent.detected(sample_catalog());
    click(&mut d, "browser-new-session");
    d.frame(vec![]);
    // Closed trigger shows only the harness name, not the model/effort summary.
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
    // Esc closes the unified popover first without dismissing the modal,
    // hiding the model/effort summary again.
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::NewSession);
    assert!(!shows(&mut d, "·  Gemini Neon  ·  XHigh"));
    click(&mut d, "new-session-create");
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(d.app.fl.browser.label, Label::Session);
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
    // Once a message is sent, the session goes by its first message.
    assert!(shows(&mut d, "Tighten the kick"));
    assert!(shows(&mut d, "The kick is tighter."));
    d.app.agent.write("And brighter");

    // Creating a second session via search inside the unified popover, a
    // different effort and a custom name leaves the first session's provider,
    // conversation and draft intact.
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

    // Switching back shows the first session with its own provider and draft.
    click(&mut d, &format!("browser-session-{first}"));
    assert_eq!(d.app.agent.draft(), ("And brighter", 2));
    assert_eq!(
        d.app.agent.shown().unwrap().provider.as_ref().unwrap().id,
        "agy"
    );
    assert!(shows(&mut d, "The kick is tighter."));
    // Choosing a category leaves the session; clicking its row brings it back.
    click(&mut d, "browser-audio effects");
    assert!(!shows(&mut d, "Send"));
    click(&mut d, &format!("browser-session-{second}"));
    assert_eq!(d.app.agent.shown().unwrap().id, second);
    assert_eq!(d.app.agent.draft(), ("Round the bass", 0));

    // Offline (file-only) sessions can be created even without a harness,
    // including via Ctrl+Enter without focusing a text field (windows behind
    // the modal must not steal Ctrl+Enter).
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

    // Deleting sessions removes them; deleting the last returns to Instruments.
    for id in [third, second] {
        right_click(&mut d, &format!("browser-session-{id}"));
        click(&mut d, &format!("browser-delete-session-{id}"));
    }
    assert_eq!(d.app.agent.sessions().len(), 1);
    assert_eq!(d.app.agent.shown().unwrap().id, first);
    assert_eq!(d.app.fl.browser.label, Label::Session);
    right_click(&mut d, &format!("browser-session-{first}"));
    click(&mut d, &format!("browser-delete-session-{first}"));
    assert!(d.app.agent.sessions().is_empty());
    assert!(d.app.agent.shown().is_none());
    assert_eq!(d.app.fl.browser.label, Label::Instruments);
    assert!(!shows(&mut d, "Send"));

    // Another song starts with no sessions on Instruments.
    d.app.create_session("Temp".into(), None);
    d.frame(vec![]);
    assert_eq!(d.app.fl.browser.label, Label::Session);
    menu(&mut d, "FILE", "new");
    d.wait(|a| a.agent.sessions().is_empty() && !a.opening() && !a.reloading);
    d.frame(vec![]);
    assert_eq!(d.app.fl.browser.label, Label::Instruments);
    assert_eq!(d.app.agent.draft(), ("", 0));
}

fn front(d: &mut Desktop, pane: crate::fl::Pane) {
    d.app.show_pane(pane);
    d.app.fl.bottom.height = Some(if pane == crate::fl::Pane::Mixer {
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
    d.wait(|a| a.playing && !a.pending());
    compare(&d.pull(4800), &expected[..4800]);
    d.space();
}

#[test]
fn instruments_and_effects_load_by_double_click_or_a_drag_onto_a_window() {
    let mut d = super::untitled::launch();
    front(&mut d, crate::fl::Pane::Playlist);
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

    front(&mut d, crate::fl::Pane::Mixer);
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
    front(&mut d, crate::fl::Pane::Playlist);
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
        d.app.fl_edit_later(json!({"op":"add_track","kind":kind}));
        saved(&mut d);
        let t = super::pages::token(&d);
        let lane = d.app.playlist_spot(8, 1200.);
        load(&mut d, "Sampler", lane);
        assert_eq!(d.app.status, "Instruments go on instrument tracks");
        assert_eq!(super::pages::token(&d), t);
        undo(&mut d);
    }
}

/// Stop after the worker's last epoch check, before the engine admits the
/// start. Inspection runs on the same queue, after the worker sends replies.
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
            assert!(d.app.playing_file);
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
    assert!(!d.app.playing);
    assert_eq!(d.pull(128), vec![[0.; 2]; 128]);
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
    assert!(d.app.playing && !d.app.playing_file);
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
    // Add folder… asks for a folder, here the probe, and shows it.
    d.app.probes.folder_path = Some(library.path().to_owned());
    click(&mut d, "browser-add-folder");
    assert_eq!(
        d.app.fl.browser.label,
        Label::Folder(library.path().to_owned())
    );
    // Its folders, then its audio files, without their extensions. Files
    // Philoop can't load stay out, as FL Studio's browser hides them.
    assert!(shows(&mut d, "Loops") && shows(&mut d, "Kick 808"));
    assert!(!shows(&mut d, "Notes") && !shows(&mut d, "Beat"));
    click(&mut d, "browser-item-Loops");
    assert!(shows(&mut d, "Beat"));
    // A click previews a sample while the song is stopped.
    click(&mut d, "browser-item-Kick 808.wav");
    assert!(d.app.playing && d.app.playing_file);
    d.app.stop();
    // Finish the preview click before starting a separate double-click.
    // A preview can still be settling when the file edit is queued.
    let ctx = d.app.ctx.clone();
    let next_click =
        ctx.input(|i| i.time) + ctx.options(|o| o.input_options.max_double_click_delay);
    while ctx.input(|i| i.time) <= next_click {
        d.frame(vec![]);
    }
    assert_eq!(d.app.fl.track, "sampler");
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
    front(&mut d, crate::fl::Pane::Playlist);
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

    // Remove from sidebar forgets the folder and leaves it as it was.
    right_click(&mut d, "browser-folder-0");
    click(&mut d, "browser-remove-folder-0");
    assert!(d.app.fl.browser.folders.is_empty());
    assert_eq!(d.app.fl.browser.label, Label::Project);
    let after: Vec<_> = std::fs::read_dir(library.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(after, before);
    // A missing folder stays listed and says so.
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
    assert_eq!(d.app.fl.track, "pad");
    double_click(&mut d, "browser-track-pad");
    assert!(d.app.fl.windows.is_visible(&Win::Instrument("pad".into())));
    // Changes lists this session's edits, newest first.
    assert!(shows(&mut d, "Edits to this song will appear here."));
    let t = super::pages::token(&d);
    d.app
        .fl_edit(json!({"op":"track","track":"pad","gain":0.5}));
    super::pages::settle(&mut d, &t);
    assert!(shows(&mut d, "Local edit"));
    // A group folds.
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
    // Ctrl+F puts the keys in the search field, even with the browser
    // hidden.
    d.key(Key::F8, Modifiers::ALT);
    assert!(!d.app.fl.browser.visible());
    d.key(Key::F, Modifiers::COMMAND);
    d.frame(vec![]);
    assert!(d.app.fl.browser.visible());
    d.frame(vec![Input::Text("sampler".into())]);
    assert_eq!(d.app.fl.browser.search, "sampler");
    // It finds the session, the Sampler category, the song's Sampler track
    // and, once the folders are read, the sample deep in Places, each with
    // where it is from.
    d.wait(|a| a.fl.browser.search == "sampler" && !a.opening());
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
    // A found item loads as it would from its label.
    double_click(&mut d, "browser-item-Sampler");
    d.wait(|a| !a.pending() && data_of(a).view.tracks.len() == 2);
    // Esc in the field clears the search, and the label shows again.
    click(&mut d, "browser-search");
    d.key(Key::Escape, Modifiers::NONE);
    d.frame(vec![]);
    assert!(d.app.fl.browser.search.is_empty());
    assert!(!shows(&mut d, "Sampler Room"));
    // A found session shows when clicked.
    let session = d.app.agent.shown().unwrap().id;
    d.app.create_session("Other".into(), None);
    d.frame(vec![]);
    click(&mut d, "browser-search");
    d.frame(vec![Input::Text("punchier".into())]);
    click(&mut d, &format!("browser-found-session-{session}"));
    assert_eq!(d.app.agent.shown().unwrap().id, session);
    assert!(d.app.fl.browser.search.is_empty());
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
    let browser = d.app.fl.browser.rect;
    let inside = pos2(browser.right() - 60., browser.center().y);
    // Audio dropped on the shown session joins its message.
    d.files(Some(inside), std::slice::from_ref(&take), true);
    d.frame(vec![]);
    assert_eq!(d.app.agent.notes().len(), 1);
    // A folder dropped on the browser joins Places, as in FL Studio and
    // Ableton, and shows.
    d.files(Some(inside), &[folder.path().to_owned()], true);
    d.frame(vec![]);
    assert_eq!(d.app.fl.browser.folders, [folder.path().to_owned()]);
    assert_eq!(
        d.app.fl.browser.label,
        Label::Folder(folder.path().to_owned())
    );
    // With a folder shown, audio dropped there attaches nothing.
    d.files(Some(inside), std::slice::from_ref(&take), true);
    d.frame(vec![]);
    click(&mut d, &format!("browser-session-{session}"));
    assert_eq!(d.app.agent.notes().len(), 1);
    // A drop the system gave no position joins the shown session.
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
    // Dragging the browser's right edge widens it, and the line between its
    // panes widens the sidebar.
    let width = d.app.fl.browser.rect.width();
    let edge = at(&d, "browser-edge");
    drag(&mut d, edge, edge + vec2(60., 0.));
    assert_eq!(d.app.fl.browser.rect.width(), width + 60.);
    let split = at(&d, "browser-split");
    drag(&mut d, split, split + vec2(20., 0.));
    let sidebar = at(&d, "browser-split").x - d.app.fl.browser.rect.left();
    click(&mut d, "browser-audio effects");
    drop(d);
    let mut again = start(home.path());
    assert_eq!(again.app.fl.browser.folders, [library.path().to_owned()]);
    assert_eq!(again.app.fl.browser.label, Label::Effects);
    assert_eq!(again.app.fl.browser.rect.width(), width + 60.);
    assert_eq!(
        at(&again, "browser-split").x - again.app.fl.browser.rect.left(),
        sidebar
    );
    // VIEW › Default layout puts the browser back as it first was.
    menu(&mut again, "VIEW", "default-layout");
    again.frame(vec![]);
    assert_eq!(again.app.fl.browser.rect.width(), width);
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
    let initial = d.app.fl.browser.rect.width();
    let beside = d.app.fl.playlist_rect;
    let edge = at(&d, "browser-edge");
    let y = edge.y;

    // Drag left past minimum width (300): it snaps and holds at 300 until
    // crossing half of minimum width (150), where it collapses to the left
    // rail and widens the workspace.
    d.motion(edge);
    d.button(edge, true);
    d.motion(pos2(360., y));
    d.frame(vec![]);
    assert!(!d.app.fl.browser.collapsed);
    assert_eq!(d.app.fl.browser.rect.width(), 360.);
    // Past minimum width (300) but above half (150): snapped at 300.
    d.motion(pos2(220., y));
    d.frame(vec![]);
    assert!(!d.app.fl.browser.collapsed);
    assert_eq!(d.app.fl.browser.rect.width(), 300.);
    // Past half of minimum width (150): collapses to the thin left rail.
    d.motion(pos2(120., y));
    d.frame(vec![]);
    assert!(d.app.fl.browser.collapsed);
    assert!(d.app.fl.browser.rect.width() <= 36.);
    assert!(!d.app.fl.browser.shows_session());
    assert!(!shows(&mut d, "Audio effects"));
    let expanded = d.app.fl.playlist_rect;
    assert!(expanded.left() < beside.left() && expanded.width() > beside.width());
    // Reversing right within the same drag snaps back open at 300, then
    // grows smoothly past 300.
    d.motion(pos2(200., y));
    d.frame(vec![]);
    assert!(!d.app.fl.browser.collapsed);
    assert_eq!(d.app.fl.browser.rect.width(), 300.);
    d.motion(pos2(120., y));
    d.frame(vec![]);
    assert!(d.app.fl.browser.collapsed);
    d.button(pos2(120., y), false);
    d.frame(vec![]);
    assert!(d.app.fl.browser.collapsed);

    // A WAV dropped on the thin collapsed rail is ignored.
    let take = d.dir.path().join("Rail.wav");
    wav(&take);
    d.files(
        Some(d.app.fl.browser.rect.center()),
        std::slice::from_ref(&take),
        true,
    );
    d.frame(vec![]);
    assert!(d.app.agent.notes().is_empty());

    // Collapsed state survives a restart.
    drop(d);
    let mut again = start(home.path());
    assert!(again.app.fl.browser.collapsed);
    assert!(again.app.fl.browser.rect.width() <= 36.);

    // Right-clicking the collapsed rail toggles back to the pre-collapse
    // width, and right-clicking again collapses it back, as FL Studio's
    // "Right-click: Alternate size" does.
    right_click(&mut again, "browser-edge");
    assert!(!again.app.fl.browser.collapsed);
    assert_eq!(again.app.fl.browser.rect.width(), initial);
    assert!(shows(&mut again, "Audio effects"));
    right_click(&mut again, "browser-edge");
    assert!(again.app.fl.browser.collapsed);

    // Dragging right from the collapsed rail stays collapsed below 150,
    // snaps open at 300 past 150, and resizes smoothly past 300.
    let rail = at(&again, "browser-edge");
    again.motion(rail);
    again.button(rail, true);
    again.motion(pos2(100., y));
    again.frame(vec![]);
    assert!(again.app.fl.browser.collapsed);
    again.motion(pos2(200., y));
    again.frame(vec![]);
    assert!(!again.app.fl.browser.collapsed);
    assert_eq!(again.app.fl.browser.rect.width(), 300.);
    again.motion(pos2(380., y));
    again.frame(vec![]);
    assert_eq!(again.app.fl.browser.rect.width(), 380.);
    again.button(pos2(380., y), false);
    again.frame(vec![]);
    assert_eq!(again.app.fl.browser.rect.width(), 380.);

    // Right-clicking after dragging out from collapsed collapses it again;
    // then Alt+F8 and Ctrl+F both bring a collapsed browser back open.
    right_click(&mut again, "browser-edge");
    assert!(again.app.fl.browser.collapsed);
    again.key(Key::F8, Modifiers::ALT);
    again.frame(vec![]);
    assert!(again.app.fl.browser.visible());
    assert_eq!(again.app.fl.browser.rect.width(), 380.);
    right_click(&mut again, "browser-edge");
    assert!(again.app.fl.browser.collapsed);
    again.key(Key::F, Modifiers::COMMAND);
    again.frame(vec![]);
    assert!(again.app.fl.browser.visible());
    assert_eq!(again.app.fl.browser.rect.width(), 380.);
    // VIEW › Default layout resets collapsed and width.
    right_click(&mut again, "browser-edge");
    assert!(again.app.fl.browser.collapsed);
    menu(&mut again, "VIEW", "default-layout");
    again.frame(vec![]);
    assert!(again.app.fl.browser.visible());
    assert_eq!(again.app.fl.browser.rect.width(), initial);
}

#[test]
fn film_the_browser() {
    // Stills of the browser for review, with PHILOOP_TRACE_DIR: a session
    // with a reply, Audio effects, the fixture song's current project, a
    // Places folder and a search.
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
    film.snap(&mut d, "");
    click(&mut d, "browser-audio effects");
    d.frame(vec![Input::PointerGone]);
    film.snap(&mut d, "");
    click(&mut d, "browser-project");
    d.frame(vec![Input::PointerGone]);
    film.snap(&mut d, "");
    let library = tempfile::tempdir().unwrap();
    let loops = library.path().join("Loops");
    std::fs::create_dir(&loops).unwrap();
    wav(&library.path().join("Kick 808.wav"));
    wav(&loops.join("Beat.wav"));
    d.app.add_place(library.path().to_owned());
    click(&mut d, "browser-item-Loops");
    d.frame(vec![Input::PointerGone]);
    film.snap(&mut d, "");
    click(&mut d, "browser-search");
    d.frame(vec![Input::Text("kick".into())]);
    d.frame(vec![Input::PointerGone]);
    film.snap(&mut d, "");
}
