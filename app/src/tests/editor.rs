use super::pages::{self, at, click, menu, settle, token};
use super::*;
use crate::editor::Pane;
use crate::windows::Win;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

fn data(d: &Desktop) -> &authoring_bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

fn text_at(d: &mut Desktop, text: &str) -> Pos2 {
    d.frame_output(vec![], false)
        .shapes
        .into_iter()
        .find_map(|s| match s.shape {
            Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing {text}"))
}

fn wav(path: &std::path::Path, frames: usize) {
    std::fs::write(
        path,
        philoop::listen::wav(48000, &vec![[0.25, -0.25]; frames], false).unwrap(),
    )
    .unwrap();
}

#[test]
fn dock_launch_shows_playlist_above_mixer_without_window_buttons() {
    let mut d = super::untitled::launch();
    assert_eq!(
        d.app.editor.browser.label,
        crate::editor::Label::Instruments
    );
    assert!(d.app.agent.sessions().is_empty());
    let divider = at(&d, "dock-divider");
    assert!(at(&d, "playlist-header").y < divider.y);
    assert!(at(&d, "mixer-body").y > divider.y);
    assert!((960. - divider.y - (960. - crate::editor::TOP) * 0.4).abs() < 3.);
    assert!(at(&d, "browser-toggle").x < at(&d, "tab-Mixer").x);
    for name in ["Playlist", "Piano roll", "Mixer", "Browser"] {
        let button = format!("button-{name}");
        assert!(controls::probe(&d.app.ctx, &button).is_none());
        assert!(!d.app.pages.probes.contains_key(&button));
    }
    assert_eq!(d.app.editor.track, "sampler");
    assert_eq!(d.app.editor.tracks, ["sampler".to_owned()].into());
    assert_eq!(d.app.editor.clip, None);
    let shown = texts(&mut d);
    for text in [
        "FILE",
        "EDIT",
        "ADD",
        "VIEW",
        "OPTIONS",
        "HELP",
        "140",
        ".000",
        "0:00:00",
        "Untitled",
        "Agents",
        "New session",
        "Categories",
        "Instruments",
        "Audio effects",
        "Places",
        "Current project",
    ] {
        assert!(shown.iter().any(|t| t == text), "{text} in {shown:?}");
    }
    for removed in ["Send", "Channel rack", "End"] {
        assert!(!shown.iter().any(|t| t == removed));
    }
    for title in ["Playlist", "Piano roll", "Mixer"] {
        assert!(
            shown.iter().any(|t| t.starts_with(title)),
            "{title} in {shown:?}"
        );
    }
    let hint = at(&d, "hint-bar");
    assert!(hint.y < crate::editor::TOP && hint.x < 400., "{hint:?}");
}

#[test]
fn film_the_fl_workspace() {
    let mut d = super::untitled::launch();
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-skeleton", 0).snap(&mut d, "");
    let mut d = pages::open();
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-skeleton-song", 0).snap(&mut d, "");
    d.app.open_clip("keys.1");
    d.key(Key::F8, Modifiers::ALT);
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-docked-roll", 0).snap(&mut d, "");
}

#[test]
fn the_file_menu_reaches_its_actions() {
    let mut d = super::untitled::launch();
    let first = d.app.working.as_ref().unwrap().dir().to_owned();
    menu(&mut d, "FILE", "new");
    d.wait(|a| {
        !a.opening() && !a.reloading && a.working.as_ref().is_some_and(|w| w.dir() != first)
    });
    let other = tempfile::tempdir().unwrap();
    let path = other.path().join("Other.phlp");
    philoop::Desk::default()
        .request(&json!({"op":"new","path":path}), false)
        .unwrap();
    d.app.probes.open_path = Some(path.clone());
    menu(&mut d, "FILE", "open");
    assert!(matches!(d.app.dialog, Dialog::Open(..)));
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::None);
    menu(&mut d, "FILE", "export");
    assert!(d.app.dialog == Dialog::Export);
    d.key(Key::Escape, Modifiers::NONE);
    menu(&mut d, "FILE", "copy-path");
    assert_eq!(d.app.status, "Copied song path");
    assert!(!d.app.pages.probes.contains_key("item-takes"));
    assert!(!d.app.pages.probes.contains_key("item-demo"));
    d.app.probes.open_path = Some(path.clone());
    menu(&mut d, "FILE", "open");
    (0..3).for_each(|_| d.frame(vec![]));
    let trust = text_at(&mut d, "Trust and open");
    d.click(trust);
    d.wait(|a| !a.opening() && !a.reloading && a.song.as_ref().unwrap().title == "Other");
    let t = token(&d);
    d.app.edit(json!({"op":"tempo","bpm":115}));
    settle(&mut d, &t);
    assert!(d.app.dirty());
    menu(&mut d, "FILE", "save");
    d.wait(|a| !a.saving && !a.bridge.unsettled() && !a.dirty());
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["score"]["tempo"],
        json!([[0, 115]])
    );
    let copy = path.with_file_name("Copy.phlp");
    d.app.probes.save_path = Some(copy.clone());
    menu(&mut d, "FILE", "save-as");
    d.wait(|a| !a.saving && !a.bridge.unsettled() && a.song.as_ref().unwrap().title == "Copy");
    assert!(copy.is_file());
    click(&mut d, "menu-FILE");
    d.frame(vec![]);
    d.frame(vec![]);
    let close = at(&d, "item-close");
    d.motion(close);
    d.button(close, true);
    let output = d.frame_output(
        vec![Input::PointerButton {
            pos: close,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        false,
    );
    assert!(output.viewport_output[&ViewportId::ROOT]
        .commands
        .iter()
        .any(|c| matches!(c, ViewportCommand::Close)));
}

#[test]
fn the_edit_and_add_menus_make_one_edit_each() {
    use philoop_music::playlist::Kind;
    let mut d = super::untitled::launch();
    let t = token(&d);
    menu(&mut d, "ADD", "instrument-track");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "item-instrument-Sampler");
    settle(&mut d, &t);
    let added = &data(&d).view.tracks[1];
    assert_eq!(added.id, "sampler-2");
    assert_eq!(added.output, "backing");
    let plugin = added.instrument.as_ref().unwrap();
    assert!(plugin.sampler && plugin.sample.is_none());
    for (key, kind) in [("audio-track", Kind::Audio), ("bus", Kind::Bus)] {
        let t = token(&d);
        menu(&mut d, "ADD", key);
        settle(&mut d, &t);
        assert_eq!(data(&d).view.tracks.last().unwrap().kind, kind);
    }
    assert_eq!(data(&d).view.tracks.len(), 4);
    let t = token(&d);
    menu(&mut d, "ADD", "marker");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.markers.get("Marker 1"), Some(&0));
    let t = token(&d);
    menu(&mut d, "EDIT", "undo");
    settle(&mut d, &t);
    assert!(data(&d).playlist.markers.is_empty());
    let t = token(&d);
    menu(&mut d, "EDIT", "redo");
    settle(&mut d, &t);
    assert!(data(&d).playlist.markers.contains_key("Marker 1"));
}

#[test]
fn add_lists_indexed_pact_instruments_after_the_sampler() {
    let mut d = super::untitled::launch();
    let library = tempfile::tempdir().unwrap();
    let source = r#"plugin "Chime" { id: "org.philoop.test.chime", kind: instrument, voices: 4, tail: 0, }
        voice { fn render(note: Note) -> (f32, f32) { let y = note.velocity * 0.1; (y, y) } }
        fn process(l: f32, r: f32) -> (f32, f32) { (l, r) }"#;
    let plugin = philoop_engine::pact::lang::compile(source).unwrap();
    std::fs::write(
        library.path().join("bells.pact"),
        serde_json::to_vec(&plugin.bundle).unwrap(),
    )
    .unwrap();
    d.app.editor.browser.folders.push(library.path().to_owned());
    d.wait(|s| s.pages.probes.contains_key("browser-item-bells.pact"));
    let t = token(&d);
    menu(&mut d, "ADD", "instrument-track");
    d.frame(vec![]);
    d.frame(vec![]);
    assert!(at(&d, "item-instrument-Chime").y > at(&d, "item-instrument-Sampler").y);
    click(&mut d, "item-instrument-Chime");
    settle(&mut d, &t);
    let row = &data(&d).view.tracks[1];
    assert_eq!(row.instrument.as_ref().unwrap().label, "Chime");
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.tracks.len(), 1);
}

#[test]
fn f2_renames_the_track_in_both_views_and_the_clip_in_the_roll() {
    let mut d = pages::open();
    d.app.select_track("keys");
    for (window, label) in [
        (Pane::Mixer, "Rhodes"),
        (Pane::Playlist, "Tines"),
        (Pane::PianoRoll, "Hook"),
    ] {
        if window == Pane::PianoRoll {
            d.app.open_clip("keys.1");
        } else {
            d.app.show_pane(window);
        }
        d.frame(vec![]);
        d.key(Key::F2, Modifiers::NONE);
        assert!(d.app.editor.rename.target.is_some());
        let t = token(&d);
        d.app.editor.rename.text = label.into();
        d.app.editor.rename.color = Some("#5882ba".into());
        d.key(Key::Enter, Modifiers::NONE);
        settle(&mut d, &t);
        let view = &data(&d).view;
        if window == Pane::PianoRoll {
            let clip = view.clips.iter().find(|c| c.id == "keys.1").unwrap();
            assert_eq!(clip.name, label);
            assert_eq!(clip.color.as_deref(), Some("#5882ba"));
            assert_eq!(view.tracks[3].name, "Tines");
        } else {
            assert_eq!(view.tracks[3].name, label);
            assert_eq!(view.tracks[3].strip.color.as_deref(), Some("#5882ba"));
        }
    }
}

fn data_of(a: &Studio) -> &authoring_bridge::Pages {
    a.song.as_ref().unwrap().pages.as_ref().unwrap()
}

#[test]
fn the_view_options_and_help_menus_reach_their_windows_and_dialogs() {
    let mut d = pages::open();
    menu(&mut d, "VIEW", "view-Piano roll");
    assert_eq!(d.app.active_pane(), Some(Pane::PianoRoll));
    menu(&mut d, "VIEW", "view-Mixer");
    assert_eq!(d.app.active_pane(), Some(Pane::Mixer));
    menu(&mut d, "VIEW", "view-Mixer");
    assert!(d.app.editor.bottom.collapsed);
    d.app.open_instrument("keys");
    d.frame(vec![]);
    let keys = Win::Instrument("keys".into());
    assert!(d.app.editor.windows.is_visible(&keys));
    menu(&mut d, "VIEW", "close-all");
    assert!(!d.app.editor.windows.is_visible(&keys));
    assert!(d.app.editor.bottom.collapsed);
    menu(&mut d, "VIEW", "default-layout");
    assert!(!d.app.editor.bottom.collapsed);
    assert!(at(&d, "mixer-body").y > at(&d, "dock-divider").y);
    menu(&mut d, "OPTIONS", "project-settings");
    assert!(d.app.dialog == Dialog::Settings);
    d.key(Key::Escape, Modifiers::NONE);
    menu(&mut d, "OPTIONS", "harness");
    assert!(d.app.dialog == Dialog::Harness);
    d.key(Key::Escape, Modifiers::NONE);
    menu(&mut d, "HELP", "about");
    assert!(d.app.dialog == Dialog::About);
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::None);
}

#[test]
fn dock_keys_and_tabs_show_switch_and_collapse_the_lower_pane() {
    let mut d = super::untitled::launch();
    let original = token(&d);
    let split = at(&d, "dock-divider");
    for key in [Key::F4, Key::F5, Key::F6, Key::Enter, Key::Tab] {
        d.key(key, Modifiers::NONE);
        assert_eq!(at(&d, "dock-divider"), split);
        assert_eq!(token(&d), original);
    }
    for (key, tab, body) in [
        (Key::F7, "tab-Piano roll", "roll-body"),
        (Key::F9, "tab-Mixer", "mixer-body"),
    ] {
        d.key(key, Modifiers::NONE);
        d.frame(vec![]);
        assert!(at(&d, body).y > split.y);
        d.key(key, Modifiers::NONE);
        d.frame(vec![]);
        assert!(at(&d, tab).y > 930.);
        d.key(key, Modifiers::NONE);
        d.frame(vec![]);
        assert_eq!(at(&d, "dock-divider"), split);
        d.key(key, Modifiers::NONE);
        d.frame(vec![]);
        click(&mut d, tab);
        d.frame(vec![]);
        assert_eq!(at(&d, "dock-divider"), split);
    }
    click(&mut d, "tab-Piano roll");
    d.frame(vec![]);
    assert_eq!(d.app.active_pane(), Some(Pane::PianoRoll));
    assert!(at(&d, "roll-body").y > split.y);
}

#[test]
fn dock_headers_keep_each_panes_menu_and_only_plugins_offer_detach() {
    let mut d = pages::open();
    let upper = d.app.editor.playlist_rect.min + vec2(17., 13.);
    let lower = at(&d, "tab-Piano roll") + vec2(59., 0.);
    for (pane, arrow, item) in [
        (Pane::Playlist, upper, "playlist-enable-groups"),
        (Pane::Mixer, lower, "mixer-menu-rename"),
        (Pane::PianoRoll, lower, "roll-menu-scale"),
    ] {
        if pane == Pane::PianoRoll {
            click(&mut d, "tab-Piano roll");
        }
        d.click(arrow);
        d.frame(vec![]);
        let shown = texts(&mut d);
        assert_eq!(d.app.active_pane(), Some(pane));
        assert!(at(&d, item).y > 0.);
        assert!(!shown.iter().any(|t| t == "Detached"));
        d.key(Key::Escape, Modifiers::NONE);
        d.frame(vec![]);
    }
}

#[test]
fn opening_a_clip_allows_a_session_reply_on_the_next_frame() {
    let mut d = pages::open();
    d.app.open_clip("keys.1");

    d.app.play();
    let control = d.app.control.as_ref().unwrap();
    let sent = control.sent;
    assert!(control.received < sent);
    d.inspect(|_| ());
    d.frame(vec![]);
    d.check();
    assert_eq!(d.app.control.as_ref().unwrap().received, sent);
    assert!(d.app.playing());
    assert_eq!(d.app.editor.clip.as_deref(), Some("keys.1"));
    assert_eq!(d.app.active_pane(), Some(Pane::PianoRoll));

    let instrument = Win::Instrument("keys".into());
    let effect = Win::Effect("colour".into());
    d.app.open_window(instrument.clone());
    d.app.open_window(effect.clone());
    d.frame(vec![]);
    assert!(d.app.editor.windows.is_visible(&instrument));
    assert!(d.app.editor.windows.is_visible(&effect));
    d.app.song_position(96_000);
    d.inspect(|_| ());
    d.frame(vec![]);
    d.check();
    let control = d.app.control.as_ref().unwrap();
    assert_eq!(control.received, control.sent);
    assert!(d.app.playing());
    d.space();
}

#[test]
fn dock_clicks_route_rename_between_panes_and_a_floating_plugin() {
    use crate::editor::RenameTarget;
    let mut d = pages::open();
    d.app.open_clip("keys.1");
    d.frame(vec![]);
    let plugin = Win::Instrument("keys".into());
    d.app.open_window(plugin.clone());
    d.frame(vec![]);
    d.frame(vec![]);
    let header = d.app.editor.windows.rect(&plugin).unwrap().center_top() + vec2(0., 13.);
    for (at, pane, target) in [
        (
            at(&d, "playlist-header"),
            Some(Pane::Playlist),
            Some(RenameTarget::Track("keys".into())),
        ),
        (header, None, None),
        (
            d.app.editor.bottom_rect.right_top() + vec2(-28., 13.),
            Some(Pane::PianoRoll),
            Some(RenameTarget::Clip("keys.1".into())),
        ),
        (
            at(&d, "tab-Mixer"),
            Some(Pane::Mixer),
            Some(RenameTarget::Track("keys".into())),
        ),
    ] {
        d.click(at);
        assert_eq!(d.app.active_pane(), pane);
        assert!(d.app.editor.windows.is_visible(&plugin));
        d.key(Key::F2, Modifiers::NONE);
        assert_eq!(d.app.editor.rename.target, target);
        if target.is_some() {
            d.key(Key::Escape, Modifiers::NONE);
            d.frame(vec![]);
        }
    }
    d.key(Key::F12, Modifiers::NONE);
    assert!(!d.app.editor.windows.is_visible(&plugin));
    assert_eq!(d.app.active_pane(), Some(Pane::Mixer));
    click(&mut d, "track-instrument-keys");
    assert!(d.app.editor.windows.is_visible(&plugin));
    click(&mut d, "track-instrument-keys");
    assert!(!d.app.editor.windows.is_visible(&plugin));
}

#[test]
fn dock_browser_button_alt_f8_and_view_share_the_same_rail() {
    let mut d = super::untitled::launch();
    let button = at(&d, "browser-toggle");
    let beside = at(&d, "tab-Mixer");
    assert!(texts(&mut d).iter().any(|t| t == "Audio effects"));
    click(&mut d, "browser-toggle");
    assert!(!texts(&mut d).iter().any(|t| t == "Audio effects"));
    assert_eq!(at(&d, "browser-toggle"), button);
    assert!(at(&d, "tab-Mixer").x + 100. < beside.x);
    click(&mut d, "browser-toggle");
    assert!(texts(&mut d).iter().any(|t| t == "Audio effects"));
    assert_eq!(at(&d, "tab-Mixer"), beside);
    d.key(Key::F8, Modifiers::ALT);
    assert!(!texts(&mut d).iter().any(|t| t == "Audio effects"));
    menu(&mut d, "VIEW", "view-Browser");
    assert!(texts(&mut d).iter().any(|t| t == "Audio effects"));
}

#[test]
fn dock_drag_and_layout_survive_restart_and_old_windows_fall_back_once() {
    let home = tempfile::tempdir().unwrap();
    let settings = home.path().join("settings.json");
    let start = || {
        let app = Studio::launch(
            &Context::default(),
            None,
            Some(home.path().to_owned()),
            Output::Manual,
        )
        .unwrap();
        let mut d = Desktop {
            app,
            dir: tempfile::tempdir().unwrap(),
        };
        d.app.restore_settings(settings.clone());
        d.wait(|a| !a.opening() && a.song.is_some() && !a.reloading);
        d.frame(vec![]);
        d
    };
    let mut d = start();
    let before = at(&d, "dock-divider");
    let after = before - vec2(0., 103.);
    d.motion(before);
    d.button(before, true);
    d.motion(after);
    d.button(after, false);
    d.frame(vec![]);
    assert_eq!(at(&d, "dock-divider"), after);
    d.key(Key::F7, Modifiers::NONE);
    d.key(Key::F7, Modifiers::NONE);
    d.key(Key::F8, Modifiers::ALT);
    d.app.open_instrument("sampler");
    d.frame(vec![]);
    let plugin = Win::Instrument("sampler".into());
    let rect = d.app.editor.windows.rect(&plugin);
    drop(d);
    let saved: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    assert_eq!(saved["windows"]["bottom"]["tab"], "PianoRoll");
    let mut again = start();
    assert!(again.app.editor.windows.is_visible(&plugin));
    assert_eq!(again.app.editor.windows.rect(&plugin), rect);
    assert!(at(&again, "tab-Piano roll").y > 930.);
    assert!(!texts(&mut again).iter().any(|t| t == "Audio effects"));
    again.key(Key::F12, Modifiers::NONE);
    click(&mut again, "tab-Piano roll");
    again.frame(vec![]);
    assert_eq!(at(&again, "dock-divider").y, after.y);
    assert!(at(&again, "roll-body").y > after.y);
    drop(again);
    let mut old = saved;
    old["windows"].as_object_mut().unwrap().remove("bottom");
    old["windows"]["windows"][0]["win"] = json!("Playlist");
    std::fs::write(&settings, serde_json::to_vec(&old).unwrap()).unwrap();
    let restored = start();
    assert_eq!(at(&restored, "dock-divider").y, before.y);
    assert!(at(&restored, "mixer-body").y > before.y);
    let repaired: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    assert!(repaired["windows"]["windows"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(
        serde_json::from_value::<crate::editor::WorkspaceLayout>(repaired["windows"].clone())
            .is_ok()
    );
    drop(restored);
    std::fs::write(&settings, br#"{"windows":{"windows":"bad"}}"#).unwrap();
    let fresh = start();
    assert_eq!(at(&fresh, "dock-divider"), before);
}

#[test]
fn draft_tracks_follow_the_mix_and_reuse_the_saved_waveform() {
    let mut d = pages::open();
    let t = token(&d);
    d.app
        .edit(json!({"op":"clone_track","track":"keys","id":"echo"}));
    d.app.show_release();
    let view = &data(&d).view;
    assert_eq!(view.tracks[4].id, "echo");
    assert_eq!(view.sampler_waves["echo"], view.sampler_waves["keys"]);
    assert_eq!(d.app.song.as_ref().unwrap().tracks[5].id, "echo");
    settle(&mut d, &t);
    let t = token(&d);
    d.app
        .edit(json!({"op":"group_tracks","tracks":["keys","echo"],"id":"bus"}));
    d.app.show_release();
    assert_eq!(data(&d).view.tracks[3].id, "bus");
    assert_eq!(d.app.song.as_ref().unwrap().tracks[4].id, "bus");
    settle(&mut d, &t);
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(data(&d).view.tracks[3].id, "keys");
}

#[test]
fn removing_a_track_forgets_its_clip_focus_and_instrument() {
    let mut d = pages::open();
    d.app.open_clip("keys.1");
    d.app.open_instrument("keys");
    d.frame(vec![]);
    assert!(d
        .app
        .editor
        .windows
        .is_visible(&Win::Instrument("keys".into())));
    let t = token(&d);
    d.app.edit(json!({"op":"delete_track","track":"keys"}));
    settle(&mut d, &t);
    assert!(d.app.editor.windows.instruments().is_empty());
    assert_eq!(d.app.editor.clip, None);
    assert_eq!(d.app.editor.focus, crate::editor::Focus::None);
    assert_eq!(d.app.editor.track, "kick");
    assert_eq!(d.app.editor.tracks, ["kick".to_owned()].into());
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert!(data(&d).playlist.placements.contains_key("keys.1"));
    assert!(d.app.editor.clip.is_none());
}

#[test]
fn a_song_without_a_playlist_is_refused_and_left_as_it_was() {
    let mut d = pages::open();
    let plain = d.dir.path().join("Plain.phlp");
    philoop::Desk::default()
        .request(&json!({"op":"new","playlist":false,"path":plain}), false)
        .unwrap();
    let before = std::fs::read(&plain).unwrap();
    let listing = |d: &Desktop| -> Vec<_> {
        std::fs::read_dir(d.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| !n.ends_with("-wal") && !n.ends_with("-shm"))
            .collect()
    };
    d.app.send(json!({"op":"open","path":plain}));
    let error = d.wait_for_error();
    assert!(error.contains("This song has no Playlist"), "{error}");
    d.app.dialog = Dialog::None;
    d.wait(|a| !a.opening() && !a.bridge.unsettled());
    let bogus = d.dir.path().join("Plain.json");
    std::fs::write(&bogus, b"{}").unwrap();
    let legacy = d.dir.path().join("Legacy.sqlite");
    std::fs::copy(&plain, &legacy).unwrap();
    let files = listing(&d);
    for wrong in [&bogus, &legacy] {
        d.app.send(json!({"op":"open","path":wrong}));
        let error = d.wait_for_error();
        assert!(error.contains(".phlp"), "{wrong:?}: {error}");
        d.app.dialog = Dialog::None;
        d.wait(|a| !a.opening() && !a.bridge.unsettled());
    }
    assert_eq!(std::fs::read(&plain).unwrap(), before);
    assert_eq!(listing(&d), files);
    let open = &d.app.song.as_ref().unwrap().workspace;
    assert_eq!(open.file_name().unwrap(), "test.phlp");
}

#[test]
fn dropping_a_phlp_song_opens_it_after_confirmation() {
    let mut d = pages::open();
    let other = tempfile::tempdir().unwrap();
    let song = other.path().join("Dropped.phlp");
    philoop::Desk::default()
        .request(&json!({"op":"new","bpm":112,"path":song}), false)
        .unwrap();
    let target = d.app.editor.playlist_rect.center();
    d.files(Some(target), std::slice::from_ref(&song), true);
    assert!(matches!(d.app.dialog, Dialog::Open(ref p, _) if p == &song));
    d.frame(vec![]);
    click(&mut d, "open-confirm");
    d.wait(|a| !a.opening() && !a.reloading && a.song.as_ref().unwrap().title == "Dropped");
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "112");
}

#[derive(Default)]
struct Os {
    events: HashMap<ViewportId, Vec<Input>>,
    files: HashMap<ViewportId, Vec<DroppedFile>>,
}

fn play(ctx: &Context, os: &Rc<RefCell<Os>>) {
    ctx.set_embed_viewports(false);
    let os = os.clone();
    Context::set_immediate_viewport_renderer(move |ctx, viewport| {
        let id = viewport.ids.this;
        let size = viewport.builder.inner_size.unwrap_or(vec2(800., 600.));
        let at = viewport.builder.position.unwrap_or_default();
        let (events, files) = {
            let mut os = os.borrow_mut();
            (
                os.events.remove(&id).unwrap_or_default(),
                os.files.remove(&id).unwrap_or_default(),
            )
        };
        let info = ViewportInfo {
            parent: Some(ViewportId::ROOT),
            title: viewport.builder.title.clone(),
            native_pixels_per_point: Some(1.),
            inner_rect: Some(Rect::from_min_size(at, size)),
            outer_rect: Some(Rect::from_min_size(at, size)),
            focused: Some(true),
            ..Default::default()
        };
        let raw = RawInput {
            viewport_id: id,
            viewports: std::iter::once((id, info)).collect(),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            dropped_files: files,
            focused: true,
            ..Default::default()
        };
        let mut ui = viewport.viewport_ui_cb;
        let _ = ctx.run(raw, |ctx| ui(ctx));
    });
}

#[test]
fn detached_windows_take_keys_and_drops_as_the_main_window_does() {
    let mut d = super::untitled::launch();
    let os = Rc::new(RefCell::new(Os::default()));
    play(&d.app.ctx, &os);
    d.app.open_instrument("sampler");
    let plugin = Win::Instrument("sampler".into());
    d.app.editor.windows.detach(&plugin);
    for _ in 0..3 {
        d.frame(vec![]);
    }
    let send = |win: &Win, events: Vec<Input>| {
        os.borrow_mut()
            .events
            .entry(win.viewport())
            .or_default()
            .extend(events)
    };
    let tap = |key, modifiers| {
        [true, false]
            .map(|pressed| Input::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            })
            .to_vec()
    };
    send(&plugin, tap(Key::Space, Modifiers::NONE));
    d.frame(vec![]);
    assert!(d.app.playing());
    send(&plugin, tap(Key::Space, Modifiers::NONE));
    d.frame(vec![]);
    assert!(!d.app.playing());
    let t = token(&d);
    d.app.edit(json!({"op":"tempo","bpm":100}));
    settle(&mut d, &t);
    let t = token(&d);
    send(&plugin, tap(Key::Z, Modifiers::COMMAND));
    d.frame(vec![]);
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "140");
    let take = d.dir.path().join("Riff.wav");
    wav(&take, 4800);
    let drop_on = |win: &Win| {
        os.borrow_mut()
            .files
            .entry(win.viewport())
            .or_default()
            .push(DroppedFile {
                path: Some(take.clone()),
                ..Default::default()
            })
    };
    drop_on(&plugin);
    send(&plugin, vec![Input::PointerMoved(pos2(40., 96.))]);
    d.frame(vec![]);
    d.wait(|a| {
        !a.pending()
            && data_of(a).view.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .sample
                .is_some()
    });
    d.app.show_pane(Pane::Playlist);
    d.frame(vec![]);
    let playlist = d.app.editor.playlist_rect.center();
    d.files(Some(playlist), std::slice::from_ref(&take), true);
    d.wait(|a| !a.pending() && data_of(a).view.audio.len() == 1);
    assert_eq!(data(&d).view.audio[0].track, data(&d).view.tracks[1].id);
    send(&plugin, tap(Key::F7, Modifiers::NONE));
    d.frame(vec![]);
    assert_eq!(d.app.active_pane(), Some(Pane::PianoRoll));
    send(&plugin, tap(Key::F12, Modifiers::NONE));
    d.frame(vec![]);
    assert!(!d.app.editor.windows.is_visible(&plugin));
}

#[test]
fn meters_move_while_the_song_plays_and_fall_to_zero_after_stop() {
    let mut d = pages::open();
    assert_eq!(d.app.fl_level_track("backing"), [0.; 2]);
    d.space();
    d.wait(|s| s.playing());
    d.pull(9600);
    d.wait(|a| a.fl_level_track("backing")[0] > 0.01);
    assert_eq!(d.app.fl_level_track("pad"), [0.; 2]);
    assert!(d.app.fl_level_track("kick").iter().any(|l| *l > 0.01));
    d.space();
    assert!(!d.app.playing());
    let levels = d.inspect(|s| s.levels());
    assert!(levels.tracks.values().all(|l| *l == [0.; 2]));
    for _ in 0..180 {
        d.frame(vec![]);
    }
    assert_eq!(d.app.fl_level_track("backing"), [0.; 2]);
    assert_eq!(d.app.fl_level_track("kick"), [0.; 2]);
}

#[test]
fn stale_rename_and_type_value_popups_close_when_target_disappears() {
    let mut d = pages::open();
    d.app.show_pane(Pane::Playlist);
    d.app.select_track("snare");
    d.frame(vec![]);
    d.key(Key::F2, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(
        d.app.editor.rename.target,
        Some(crate::editor::RenameTarget::Track("snare".into()))
    );
    let t = token(&d);
    d.app.edit(json!({"op":"delete_track","track":"snare"}));
    settle(&mut d, &t);
    assert_eq!(
        d.app.editor.rename.target, None,
        "Rename & color popup must close when its track is deleted"
    );

    d.app.open_clip("kick.1");
    d.frame(vec![]);
    d.key(Key::F2, Modifiers::NONE);
    d.frame(vec![]);
    assert_eq!(
        d.app.editor.rename.target,
        Some(crate::editor::RenameTarget::Clip("kick.1".into()))
    );
    let t = token(&d);
    d.app.edit(json!({"op":"delete_clip","clip":"kick.1"}));
    settle(&mut d, &t);
    assert_eq!(
        d.app.editor.rename.target, None,
        "Rename & color popup must close when its clip is deleted"
    );

    use crate::editor::{Parameter, TypeValue};
    d.app.editor.type_value = Some(TypeValue::new(Parameter::Gain("hat".into()), "Gain", 1.));
    let t = token(&d);
    d.app.edit(json!({"op":"delete_track","track":"hat"}));
    settle(&mut d, &t);
    assert!(
        d.app.editor.type_value.is_none(),
        "Type in value popup must close when its track is deleted"
    );

    let t = token(&d);
    d.app
        .edit(json!({"op":"add_track","kind":"bus","id":"room","name":"Room"}));
    settle(&mut d, &t);
    let t = token(&d);
    d.app.edit(json!({"op":"send","track":"keys","to":"room"}));
    settle(&mut d, &t);
    d.app.editor.type_value = Some(TypeValue::new(
        Parameter::Send("keys".into(), "room".into()),
        "Send",
        1.,
    ));
    let t = token(&d);
    d.app
        .edit(json!({"op":"send","track":"keys","to":"room","remove":true}));
    settle(&mut d, &t);
    assert!(
        d.app.editor.type_value.is_none(),
        "Type in value popup must close when its send is removed"
    );

    d.app.editor.type_value = Some(TypeValue::new(Parameter::Mix("colour".into()), "Mix", 1.));
    let t = token(&d);
    d.app
        .edit(json!({"op":"remove_effect","track":"keys","slot":1}));
    settle(&mut d, &t);
    assert!(
        d.app.editor.type_value.is_none(),
        "Type in value popup must close when its effect is removed"
    );
}

#[test]
fn opening_another_song_clears_copied_clips_with_mixer_focused() {
    let mut d = pages::open();
    d.app.show_pane(Pane::Playlist);
    d.frame(vec![]);
    let file = d.dir.path().join("copyme.wav");
    wav(&file, 12000);
    let t = token(&d);
    d.app.edit(json!({"op":"import","path":file,"start":0}));
    settle(&mut d, &t);
    d.key(Key::A, Modifiers::COMMAND);
    d.key(Key::C, Modifiers::COMMAND);
    assert!(!d.app.editor.clipboard.clips.is_empty());
    assert!(!d.app.editor.clipboard.audio_clips.is_empty());

    d.app.show_pane(Pane::Mixer);
    d.frame(vec![]);
    d.save_song();
    let ws1 = d.workspace();
    let song2 = d.dir.path().join("other.phlp");
    let mut desk = philoop::Desk::default();
    desk.request(&json!({"op":"new","path":song2,"playlist":true}), false)
        .unwrap();
    d.app.send(json!({"op":"open","path":song2}));
    d.wait(|a| !a.opening() && a.song.as_ref().is_some_and(|s| s.workspace != ws1) && !a.reloading);
    assert!(
        d.app.editor.clipboard.clips.is_empty() && d.app.editor.clipboard.audio_clips.is_empty(),
        "fl_opened must clear copied MIDI and audio clips on song switch"
    );
}

#[test]
fn ctrl_alt_shortcuts_do_not_trigger_save_open_new_or_history() {
    let mut d = super::untitled::launch();
    let t = token(&d);
    d.app.edit(json!({"op":"tempo","bpm":110}));
    settle(&mut d, &t);
    assert!(d.app.dirty());
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "110");

    let target = d.dir.path().join("should-not-save.phlp");
    d.app.probes.save_path = Some(target.clone());
    d.app.probes.open_path = Some(target.clone());

    let cmd_alt = Modifiers::COMMAND | Modifiers::ALT;
    d.key(Key::S, cmd_alt);
    d.frame(vec![]);
    assert!(
        !d.app.saving && !target.exists() && d.app.saved_path.is_none(),
        "Ctrl+Alt+S must not trigger Save"
    );

    d.key(Key::S, cmd_alt | Modifiers::SHIFT);
    d.frame(vec![]);
    assert!(
        !d.app.saving && !target.exists() && d.app.saved_path.is_none(),
        "Ctrl+Alt+Shift+S must not trigger Save As"
    );

    d.key(Key::N, cmd_alt);
    d.frame(vec![]);
    assert!(
        matches!(d.app.dialog, Dialog::None),
        "Ctrl+Alt+N must not trigger New"
    );

    d.key(Key::O, cmd_alt);
    d.frame(vec![]);
    assert!(
        matches!(d.app.dialog, Dialog::None),
        "Ctrl+Alt+O must not trigger Open"
    );

    d.key(Key::Z, cmd_alt);
    for _ in 0..6 {
        d.frame(vec![]);
    }
    assert_eq!(
        d.app.song.as_ref().unwrap().bpm,
        "110",
        "Ctrl+Alt+Z must not trigger Undo"
    );

    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "140");

    d.key(Key::Y, cmd_alt);
    d.key(Key::Z, cmd_alt | Modifiers::SHIFT);
    for _ in 0..6 {
        d.frame(vec![]);
    }
    assert_eq!(
        d.app.song.as_ref().unwrap().bpm,
        "140",
        "Ctrl+Alt+Y and Ctrl+Alt+Shift+Z must not trigger Redo"
    );
}
