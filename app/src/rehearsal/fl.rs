//! FL Studio's workspace through the real frame: the toolbar and its menus,
//! the windows and their keys, PAT/SONG and Space, detached windows, the
//! layout across launches, the browser and the songs it refuses.
use super::pages::{self, at, click, menu, settle, token};
use super::*;
use crate::fl::Mode;
use crate::windows::Win;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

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

fn data(d: &Desktop) -> &bridge::Pages {
    d.app.song.as_ref().unwrap().pages.as_ref().unwrap()
}

/// Where the next frame paints `text`, as a hand finds a button by its label.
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

/// A short stereo WAV at the song's rate.
fn wav(path: &std::path::Path, frames: usize) {
    std::fs::write(
        path,
        philoop::listen::wav(48000, &vec![[0.25, -0.25]; frames], false).unwrap(),
    )
    .unwrap();
}

const WINDOWS: [Win; 4] = [Win::Playlist, Win::ChannelRack, Win::PianoRoll, Win::Mixer];

#[test]
fn launch_shows_fl_studios_workspace_with_an_untitled_song() {
    let mut d = super::untitled::launch();
    // Every window is open, the browser on the left opens on Instruments (with
    // no empty agent session yet), and the Piano roll is in front.
    assert!(d.app.fl.browser.open);
    assert_eq!(d.app.fl.browser.label, crate::fl::Label::Instruments);
    assert!(d.app.agent.sessions().is_empty());
    let w = &d.app.fl.windows;
    for win in &WINDOWS {
        assert!(w.is_visible(win), "{win:?}");
    }
    assert_eq!(w.focused(), Some(&Win::PianoRoll));
    // FL Studio's empty project: PAT, Pattern 1, the Sampler and Master.
    assert_eq!(d.app.fl.mode, Mode::Pattern);
    assert_eq!(
        (
            d.app.fl.pattern.as_str(),
            d.app.fl.channel.as_str(),
            d.app.fl.insert.as_str()
        ),
        ("pattern-1", "sampler", "backing")
    );
    let shown = texts(&mut d);
    for text in [
        "FILE",
        "EDIT",
        "ADD",
        "PATTERNS",
        "VIEW",
        "OPTIONS",
        "HELP",
        "140",
        ".000",
        "0:00:00",
        "Pattern 1",
        "Untitled",
        "Playlist - Arrangement › Pattern 1",
        "Channel rack",
        "Piano roll - Sampler",
        "Mixer - Master",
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
    assert!(!shown.iter().any(|t| t == "Send"));
    // No footer: the status shows in the hint bar, under the menus.
    let hint = at(&d, "hint-bar");
    assert!(hint.y < crate::fl::TOP && hint.x < 400., "{hint:?}");
}

#[test]
fn film_the_fl_workspace() {
    // Stills of the default workspace for review, with PHILOOP_TRACE_DIR.
    let mut d = super::untitled::launch();
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-skeleton", 0).snap(&mut d, "");
    let mut d = pages::open();
    d.frame(vec![Input::PointerGone]);
    pages::motion::Film("fl-skeleton-song", 0).snap(&mut d, "");
}

#[test]
fn the_file_menu_reaches_its_actions() {
    let mut d = super::untitled::launch();
    let first = d.app.working.as_ref().unwrap().dir().to_owned();
    // New replaces an untitled song without edits at once.
    menu(&mut d, "FILE", "new");
    d.wait(|a| {
        !a.opening() && !a.reloading && a.working.as_ref().is_some_and(|w| w.dir() != first)
    });
    // Open… asks the picker, here the probe, and asks to trust a song.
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
    // Export WAV… asks what follows the end.
    menu(&mut d, "FILE", "export");
    assert!(d.app.dialog == Dialog::Export);
    d.key(Key::Escape, Modifiers::NONE);
    // Copy song path.
    menu(&mut d, "FILE", "copy-path");
    assert_eq!(d.app.status, "Copied song path");
    // Takes submenu no longer exists in FILE, nor does a demo song.
    assert!(!d.app.pages.probes.contains_key("item-takes"));
    assert!(!d.app.pages.probes.contains_key("item-demo"));
    // Trust and open opens the song Open… chose.
    d.app.probes.open_path = Some(path.clone());
    menu(&mut d, "FILE", "open");
    (0..3).for_each(|_| d.frame(vec![]));
    let trust = text_at(&mut d, "Trust and open");
    d.click(trust);
    d.wait(|a| !a.opening() && !a.reloading && a.song.as_ref().unwrap().title == "Other");
    // Edit, then FILE › Save writes directly to Other.phlp with no picker.
    let t = token(&d);
    d.app.page_write(json!({"op":"tempo","bpm":115}));
    settle(&mut d, &t);
    assert!(d.app.dirty());
    menu(&mut d, "FILE", "save");
    d.wait(|a| !a.saving && !a.bridge.unsettled() && !a.dirty());
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["score"]["tempo"],
        json!([[0, 115]])
    );
    // Save as… saves a standalone copy under the new name and keeps editing it.
    let copy = path.with_file_name("Copy.phlp");
    d.app.probes.save_path = Some(copy.clone());
    menu(&mut d, "FILE", "save-as");
    d.wait(|a| !a.saving && !a.bridge.unsettled() && a.song.as_ref().unwrap().title == "Copy");
    assert!(copy.is_file());
    // Close closes the window, as the OS's close button does.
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
fn the_edit_add_and_patterns_menus_make_one_edit_each() {
    let mut d = super::untitled::launch();
    // ADD › Channel › Sampler adds an empty Sampler at the end of the rack,
    // on Master. Philoop has no built-in instruments.
    click(&mut d, "menu-ADD");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "item-channel");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "item-channel-Sampler");
    d.wait(|a| !a.pending() && data_of(a).view.rack.len() == 2);
    let added = &data(&d).view.rack[1];
    assert_eq!(
        (
            added.id.as_str(),
            added.sampler,
            added.sample.as_deref(),
            added.insert.as_str()
        ),
        ("sampler-2", true, None, "backing")
    );
    // ADD › Pattern makes the next empty pattern current.
    let t = token(&d);
    menu(&mut d, "ADD", "add-pattern");
    settle(&mut d, &t);
    assert_eq!(d.app.fl.pattern, "pattern-2");
    // ADD › Marker marks the song position.
    let t = token(&d);
    menu(&mut d, "ADD", "marker");
    settle(&mut d, &t);
    assert_eq!(data(&d).playlist.markers.get("Marker 1"), Some(&0));
    // EDIT › Undo and Redo.
    let t = token(&d);
    menu(&mut d, "EDIT", "undo");
    settle(&mut d, &t);
    assert!(data(&d).playlist.markers.is_empty());
    let t = token(&d);
    menu(&mut d, "EDIT", "redo");
    settle(&mut d, &t);
    assert!(data(&d).playlist.markers.contains_key("Marker 1"));
    // PATTERNS › New, Clone, Rename and Delete act on the current pattern.
    let t = token(&d);
    menu(&mut d, "PATTERNS", "pattern-new");
    settle(&mut d, &t);
    assert_eq!(d.app.fl.pattern, "pattern-3");
    let t = token(&d);
    menu(&mut d, "PATTERNS", "pattern-clone");
    settle(&mut d, &t);
    assert_eq!(pages_name(&d), "Pattern 3 #2");
    menu(&mut d, "PATTERNS", "pattern-rename");
    assert!(d.app.dialog == Dialog::Rename);
    (0..3).for_each(|_| d.frame(vec![]));
    let t = token(&d);
    d.app.name = "Hook".into();
    click(&mut d, "rename-apply");
    settle(&mut d, &t);
    assert_eq!(pages_name(&d), "Hook");
    // F2 renames too.
    d.key(Key::F2, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::Rename);
    d.key(Key::Escape, Modifiers::NONE);
    let t = token(&d);
    let gone = d.app.fl.pattern.clone();
    menu(&mut d, "PATTERNS", "pattern-delete");
    settle(&mut d, &t);
    assert!(!data(&d).playlist.patterns.contains_key(&gone));
    // The current pattern falls back to the first.
    assert_eq!(d.app.fl.pattern, "pattern-1");
}

fn data_of(a: &Studio) -> &bridge::Pages {
    a.song.as_ref().unwrap().pages.as_ref().unwrap()
}

/// The current pattern's name.
fn pages_name(d: &Desktop) -> String {
    crate::fl::pattern_name(data(d), &d.app.fl.pattern).to_owned()
}

#[test]
fn the_view_options_and_help_menus_reach_their_windows_and_dialogs() {
    let mut d = pages::open();
    // VIEW shows, raises and hides each window, as its key does.
    menu(&mut d, "VIEW", "view-Mixer");
    assert_eq!(d.app.fl.windows.focused(), Some(&Win::Mixer));
    menu(&mut d, "VIEW", "view-Mixer");
    assert!(!d.app.fl.windows.is_visible(&Win::Mixer));
    menu(&mut d, "VIEW", "close-all");
    assert!(WINDOWS.iter().all(|w| !d.app.fl.windows.is_visible(w)));
    menu(&mut d, "VIEW", "default-layout");
    assert!(WINDOWS.iter().all(|w| d.app.fl.windows.is_visible(w)));
    // Arrange windows › Into workspace brings a detached window back.
    d.app.fl.windows.detach(&Win::Mixer);
    assert!(d.app.fl.windows.is_detached(&Win::Mixer));
    click(&mut d, "menu-VIEW");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "item-arrange");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "item-into-workspace");
    assert!(!d.app.fl.windows.is_detached(&Win::Mixer));
    // OPTIONS.
    menu(&mut d, "OPTIONS", "project-settings");
    assert!(d.app.dialog == Dialog::Settings);
    d.key(Key::Escape, Modifiers::NONE);
    menu(&mut d, "OPTIONS", "harness");
    assert!(d.app.dialog == Dialog::Harness);
    d.key(Key::Escape, Modifiers::NONE);
    // HELP.
    menu(&mut d, "HELP", "about");
    assert!(d.app.dialog == Dialog::About);
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::None);
}

#[test]
fn f5_f6_f7_f9_and_the_toolbar_buttons_toggle_windows() {
    let mut d = super::untitled::launch();
    for (key, win, button) in [
        (Key::F5, Win::Playlist, "button-Playlist"),
        (Key::F6, Win::ChannelRack, "button-Channel rack"),
        (Key::F7, Win::PianoRoll, "button-Piano roll"),
        (Key::F9, Win::Mixer, "button-Mixer"),
    ] {
        // A window behind comes to the front, the one in front hides, and
        // a hidden one shows.
        let other = WINDOWS.iter().find(|w| **w != win).unwrap().clone();
        d.app.fl.windows.raise(&other);
        d.key(key, Modifiers::NONE);
        assert_eq!(d.app.fl.windows.focused(), Some(&win), "{win:?}");
        d.key(key, Modifiers::NONE);
        assert!(!d.app.fl.windows.is_visible(&win), "{win:?}");
        d.key(key, Modifiers::NONE);
        assert_eq!(d.app.fl.windows.focused(), Some(&win), "{win:?}");
        // The toolbar's button does the same.
        click(&mut d, button);
        assert!(!d.app.fl.windows.is_visible(&win), "{win:?}");
        click(&mut d, button);
        assert_eq!(d.app.fl.windows.focused(), Some(&win), "{win:?}");
    }
}

#[test]
fn alt_f8_view_and_the_toolbar_button_show_and_hide_the_browser() {
    let mut d = super::untitled::launch();
    assert!(texts(&mut d).iter().any(|t| t == "Audio effects"));
    let beside = d.app.fl.windows.rect(&Win::Playlist).unwrap();
    // FL Studio's Alt+F8 hides it, and the windows take its room.
    d.key(Key::F8, Modifiers::ALT);
    assert!(!d.app.fl.browser.open);
    assert!(!texts(&mut d).iter().any(|t| t == "Audio effects"));
    let wider = d.app.fl.windows.rect(&Win::Playlist).unwrap();
    assert!(wider.left() < beside.left() && wider.width() > beside.width());
    // VIEW › Browser brings it back with the label it showed.
    menu(&mut d, "VIEW", "view-Browser");
    assert!(d.app.fl.browser.open);
    assert!(texts(&mut d).iter().any(|t| t == "Audio effects"));
    assert_eq!(d.app.fl.windows.rect(&Win::Playlist), Some(beside));
    // So does the toolbar's button, after hiding it.
    click(&mut d, "button-Browser");
    assert!(!d.app.fl.browser.open);
    click(&mut d, "button-Browser");
    assert!(d.app.fl.browser.open);
    assert!(texts(&mut d).iter().any(|t| t == "Audio effects"));
}

#[test]
fn the_layout_survives_a_restart_through_settings_json() {
    let home = tempfile::tempdir().unwrap();
    let settings = home.path().join("settings.json");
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
    // F9 raises the Mixer and hides it, Enter fills the workspace with
    // the Playlist, and Alt+F8 hides the browser.
    d.key(Key::F9, Modifiers::NONE);
    d.key(Key::F9, Modifiers::NONE);
    d.key(Key::Enter, Modifiers::NONE);
    d.key(Key::F8, Modifiers::ALT);
    let saved: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
    let layout = saved["windows"]["windows"].as_array().unwrap();
    assert_eq!(layout.len(), 4);
    assert_eq!(saved["browser"]["open"], false);
    d.frame(vec![]);
    let playlist = d.app.fl.windows.rect(&Win::Playlist);
    drop(d);
    let mut again = start(home.path());
    assert!(!again.app.fl.browser.open);
    let w = &again.app.fl.windows;
    assert!(!w.is_visible(&Win::Mixer));
    assert_eq!(w.state(&Win::Playlist), Some(windows::State::Maximized));
    assert_eq!(w.focused(), Some(&Win::Playlist));
    again.frame(vec![]);
    assert_eq!(again.app.fl.windows.rect(&Win::Playlist), playlist);
    // A damaged layout gives way to the default.
    std::fs::write(&settings, br#"{"windows":{"windows":"bad"}}"#).unwrap();
    let fresh = start(home.path());
    assert!(fresh.app.fl.windows.is_visible(&Win::Mixer));
}

#[test]
fn pat_loops_the_current_pattern_and_song_plays_the_song() {
    let mut d = pages::open();
    let song = d.reference();
    // The fixture song has clips on the Playlist, so it opens in SONG. L switches
    // to PAT, and Space loops the current pattern on its own through the
    // mixer, as a render of the pattern alone does.
    assert_eq!(d.app.fl.mode, Mode::Song);
    d.app.select_pattern("glass");
    d.key(Key::L, Modifiers::NONE);
    assert_eq!(d.app.fl.mode, Mode::Pattern);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    assert_eq!(d.app.looping.as_deref(), Some("glass"));
    let alone = d.pattern_loop("glass", 96000 * 2);
    compare(&d.pull(96000 * 2), &alone);
    assert_ne!(alone[..2048], song[..2048]);
    // The clock counts the pattern's own time, and the song position stays.
    d.pull(48000);
    d.wait(|a| a.loop_frame == 48000);
    assert!(texts(&mut d).iter().any(|t| t == "0:01:00"));
    assert_eq!(d.app.position, 0);
    // Choosing another pattern while it plays loops that one from its start.
    click(&mut d, "pattern-menu");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "pattern-item-pocket");
    assert_eq!(d.app.fl.pattern, "pocket");
    d.wait(|s| s.looping.as_deref() == Some("pocket") && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(48000), &d.pattern_loop("pocket", 48000));
    // L while playing plays the song from its position, and back.
    d.key(Key::L, Modifiers::NONE);
    d.wait(|s| s.playing && s.looping.is_none() && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(48000), &song[..48000]);
    d.key(Key::L, Modifiers::NONE);
    d.wait(|s| s.looping.as_deref() == Some("pocket") && !s.control.as_ref().unwrap().preparing());
    compare(&d.pull(4800), &d.pattern_loop("pocket", 4800));
    // A click on PAT/SONG switches too. Space stops.
    click(&mut d, "patsong");
    assert_eq!(d.app.fl.mode, Mode::Song);
    d.wait(|s| s.playing && s.looping.is_none());
    d.space();
    assert!(!d.app.playing);
}

#[test]
fn the_pattern_selectors_plus_and_menu_choose_the_current_pattern() {
    let mut d = super::untitled::launch();
    assert!(texts(&mut d).iter().any(|t| t == "Pattern 1"));
    // + makes the next empty pattern, current at once.
    let t = token(&d);
    click(&mut d, "pattern-plus");
    assert_eq!(d.app.fl.pattern, "pattern-2");
    settle(&mut d, &t);
    assert!(texts(&mut d).iter().any(|t| t == "Pattern 2"));
    let t = token(&d);
    click(&mut d, "pattern-plus");
    settle(&mut d, &t);
    assert_eq!(d.app.fl.pattern, "pattern-3");
    // The menu lists the patterns, and a click makes one current.
    click(&mut d, "pattern-menu");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "pattern-item-pattern-1");
    assert_eq!(d.app.fl.pattern, "pattern-1");
    // Undo takes Pattern 3 away. The selection falls back when its pattern
    // goes.
    d.app.select_pattern("pattern-3");
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    settle(&mut d, &t);
    assert_eq!(d.app.fl.pattern, "pattern-1");
}

#[test]
fn a_song_without_a_playlist_is_refused_and_left_as_it_was() {
    let mut d = pages::open();
    let plain = d.dir.path().join("Plain.phlp");
    philoop::Desk::default()
        .request(&json!({"op":"new","playlist":false,"path":plain}), false)
        .unwrap();
    let before = std::fs::read(&plain).unwrap();
    // SQLite's own -wal and -shm files come and go with a reader.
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
    // Non-`.phlp` files, including `.json` and legacy `.sqlite`, are refused
    // without touching their directory.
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
    // The song that was open stays.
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
    let target = d.app.fl.windows.rect(&Win::Playlist).unwrap().center();
    d.files(Some(target), std::slice::from_ref(&song), true);
    assert!(matches!(d.app.dialog, Dialog::Open(ref p, _) if p == &song));
    d.frame(vec![]);
    click(&mut d, "open-confirm");
    d.wait(|a| !a.opening() && !a.reloading && a.song.as_ref().unwrap().title == "Dropped");
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "112");
}

/// Input for detached windows' OS windows, by viewport, which a stand-in
/// for the OS hands each one's pass, as eframe does.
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
    let gone = [Win::Mixer, Win::ChannelRack];
    for win in &gone {
        d.app.fl.windows.detach(win);
    }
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
    // Space typed into the detached Mixer plays Pattern 1, as in the main
    // window, and Space again stops.
    send(&Win::Mixer, tap(Key::Space, Modifiers::NONE));
    d.frame(vec![]);
    assert!(d.app.playing);
    assert_eq!(d.app.looping.as_deref(), Some("pattern-1"));
    send(&Win::Mixer, tap(Key::Space, Modifiers::NONE));
    d.frame(vec![]);
    assert!(!d.app.playing);
    // L there switches to SONG, and Ctrl+Z undoes.
    send(&Win::Mixer, tap(Key::L, Modifiers::NONE));
    d.frame(vec![]);
    assert_eq!(d.app.fl.mode, Mode::Song);
    let t = token(&d);
    d.app.fl_edit(json!({"op":"tempo","bpm":100}));
    settle(&mut d, &t);
    let t = token(&d);
    send(&Win::Mixer, tap(Key::Z, Modifiers::COMMAND));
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
    // On the detached Channel rack, off its Sampler's row, it becomes a new
    // Sampler playing it.
    drop_on(&Win::ChannelRack);
    send(&Win::ChannelRack, vec![Input::PointerMoved(pos2(40., 96.))]);
    d.frame(vec![]);
    d.wait(|a| !a.pending() && data_of(a).view.rack.len() == 2);
    let sampler = &data(&d).view.rack[1];
    assert!(sampler.sampler && sampler.sample.is_some());
    // On the Playlist in the workspace it becomes an audio clip there.
    let playlist = d.on(&Win::Playlist);
    d.files(Some(playlist), std::slice::from_ref(&take), true);
    d.wait(|a| !a.pending() && data_of(a).view.audio.len() == 1);
    assert_eq!(data(&d).view.audio[0].lane, 1);
    // VIEW › Arrange windows › Into workspace brings them all back.
    click(&mut d, "menu-VIEW");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "item-arrange");
    d.frame(vec![]);
    d.frame(vec![]);
    click(&mut d, "item-into-workspace");
    for win in &gone {
        assert!(!d.app.fl.windows.is_detached(win), "{win:?}");
    }
}

#[test]
fn meters_move_while_the_song_plays_and_fall_to_zero_after_stop() {
    let mut d = pages::open();
    assert_eq!(d.app.fl_level_insert("backing"), [0.; 2]);
    d.space();
    d.wait(|s| s.playing && !s.control.as_ref().unwrap().preparing());
    d.pull(9600);
    // The kick on bar 1 shows on Master, its insert and its channel.
    d.wait(|a| a.fl_level_insert("backing")[0] > 0.01);
    assert!(d.app.fl_level_insert("1").iter().any(|l| *l > 0.01));
    assert!(d.app.fl_level_channel("kick").iter().any(|l| *l > 0.01));
    d.space();
    assert!(!d.app.playing);
    // Stopped, the session reads silence at once, and the meters fall to it.
    let levels = d.inspect(|s| s.levels());
    assert!(levels
        .inserts
        .values()
        .chain(levels.channels.values())
        .all(|l| *l == [0.; 2]));
    d.wait(|a| a.fl_level_insert("backing") == [0.; 2] && a.fl_level_channel("kick") == [0.; 2]);
}
