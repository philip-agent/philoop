//! Philoop starts like FL Studio, with an untitled song and explicit Save /
//! Save as…. Every open desktop song edits an isolated working copy so saved
//! files on disk stay untouched until the musician saves.
use super::*;
use pages::{click, token};
use std::path::Path;

/// Start the desktop with no song named, as a launch does. The desktop's
/// folder is Philoop's home.
pub(super) fn launch() -> Desktop {
    let home = tempfile::tempdir().unwrap();
    let app = Studio::launch(
        &Context::default(),
        None,
        Some(home.path().to_owned()),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir: home };
    d.wait(|a| !a.opening() && a.song.is_some() && !a.reloading);
    d.frame(vec![]);
    d.check();
    d
}

fn folder(d: &Desktop) -> PathBuf {
    d.app
        .working
        .as_ref()
        .expect("an isolated working copy")
        .dir()
        .to_owned()
}

/// Wait until a new working copy than `old` is open.
fn renewed(d: &mut Desktop, old: &Path) {
    d.wait(|a| !a.opening() && !a.reloading && a.working.as_ref().is_some_and(|w| w.dir() != old));
    d.frame(vec![]);
    d.check();
}

/// One committed edit, a new tempo.
fn edit_bpm(d: &mut Desktop, bpm: u32) {
    let t = token(d);
    d.app.page_write(json!({"op":"tempo","bpm":bpm}));
    pages::settle(d, &t);
}

/// Click a button in a dialog once the dialog has taken its place. egui
/// sizes a new window in its first frame and places it in the next.
fn press(d: &mut Desktop, key: &str) {
    (0..3).for_each(|_| d.frame(vec![]));
    click(d, key);
}

/// Press a dialog button and return whether that frame asked the window to
/// close.
fn click_closes(d: &mut Desktop, key: &str) -> bool {
    (0..3).for_each(|_| d.frame(vec![]));
    let at = d.app.pages.probes[key];
    d.motion(at);
    d.button(at, true);
    let output = d.frame_output(
        vec![Input::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        false,
    );
    output.viewport_output[&ViewportId::ROOT]
        .commands
        .iter()
        .any(|c| matches!(c, ViewportCommand::Close))
}

#[test]
fn a_launch_opens_a_new_untitled_song_at_140_bpm() {
    let mut d = launch();
    let folder = folder(&d);
    let song = d.app.song.as_ref().unwrap();
    // Like FL Studio, no question and no file first.
    assert!(d.app.dialog == Dialog::None);
    assert!(d.app.saved_path.is_none());
    assert!(!d.app.dirty());
    assert_eq!(song.title, "Untitled");
    assert_eq!(song.bpm, "140");
    assert_eq!(song.meter, philoop_music::Meter::default());
    let unsaved = d.dir.path().join("Unsaved").canonicalize().unwrap();
    assert_eq!(folder.parent(), Some(unsaved.as_path()));
    assert_eq!(song.workspace, folder.join("Untitled.sqlite"));
    // No loose revision or origin JSON files.
    assert!(std::fs::read_dir(&folder).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".json")));
    // FL Studio's empty project: one empty Sampler playing into Master and
    // an empty Pattern 1, with nothing on the Playlist.
    let pages = song.pages.as_ref().unwrap();
    let rack: Vec<_> = pages
        .view
        .rack
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.sampler,
                c.insert.as_str(),
                c.sample.clone(),
            )
        })
        .collect();
    assert_eq!(rack, [("Sampler", true, "backing", None)]);
    let patterns: Vec<_> = pages
        .view
        .patterns
        .iter()
        .map(|p| (p.name.as_str(), p.notes, p.clips))
        .collect();
    assert_eq!(patterns, [("Pattern 1", 0, 0)]);
    assert!(pages.view.clips.is_empty() && pages.view.audio.is_empty());
    assert!(pages.playlist.markers.is_empty());
    // The mixer has Master alone.
    assert_eq!(song.tracks.len(), 1);
    assert_eq!(song.tracks[0].name, "Master");
    // The tempo shows in the top bar.
    let tempo = d.app.pages.probes["tempo"];
    assert!(tempo.y < 66.);
    // Each launch starts its own working folder.
    let mut other = Desktop {
        app: Studio::launch(
            &Context::default(),
            None,
            Some(d.dir.path().to_owned()),
            Output::Manual,
        )
        .unwrap(),
        dir: tempfile::tempdir().unwrap(),
    };
    other.wait(|a| !a.opening() && a.song.is_some());
    assert_ne!(other.app.working.as_ref().unwrap().dir(), folder.as_path());
    drop(other);
    d.space();
    d.wait(|a| a.playing && !a.pending());
    d.space();
    d.frame(vec![]);
}

#[test]
fn an_untitled_song_without_edits_leaves_nothing_behind() {
    let mut d = launch();
    let first = folder(&d);
    // New replaces it at once, and its working folder goes once the new song opens.
    d.key(Key::N, Modifiers::COMMAND);
    renewed(&mut d, &first);
    assert!(d.app.dialog == Dialog::None);
    assert!(!first.exists());
    let second = folder(&d);
    assert!(second.join("Untitled.sqlite").is_file());
    // So does FILE › New.
    pages::menu(&mut d, "FILE", "new");
    renewed(&mut d, &second);
    assert!(!second.exists());
    // Closing the window takes the last working folder with it.
    let last = folder(&d);
    d.wait(|a| !a.close_pending());
    assert!(!d.draw_frame(vec![], true), "the window refused to close");
    assert!(!last.exists());
    assert_eq!(
        std::fs::read_dir(d.dir.path().join("Unsaved"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn new_asks_before_an_edited_untitled_song_goes() {
    let mut d = launch();
    let first = folder(&d);
    edit_bpm(&mut d, 90);
    assert!(d.app.dirty());
    // Undoing back to the saved digest makes it clean again.
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    pages::settle(&mut d, &t);
    assert!(!d.app.dirty());
    let t = token(&d);
    d.key(Key::Y, Modifiers::COMMAND);
    pages::settle(&mut d, &t);
    assert!(d.app.dirty());
    // Ask like FL Studio. Cancel keeps the song as it was.
    d.key(Key::N, Modifiers::COMMAND);
    assert!(d.app.dialog == Dialog::Unsaved(Next::New));
    press(&mut d, "unsaved-cancel");
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(folder(&d), first);
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "90");
    // Esc is Cancel too.
    d.key(Key::N, Modifiers::COMMAND);
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::None);
    assert!(first.join("Untitled.sqlite").is_file());
    // Don't save starts the new song and lets the edited one go.
    d.key(Key::N, Modifiers::COMMAND);
    press(&mut d, "unsaved-discard");
    renewed(&mut d, &first);
    assert!(!first.exists());
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "140");
    assert!(!d.app.dirty());
    // Opening another song asks the same question.
    let second = folder(&d);
    edit_bpm(&mut d, 90);
    let saved = tempfile::tempdir().unwrap();
    let other = saved.path().join("Other.sqlite");
    philoop::Desk::default()
        .request(&json!({"op":"new","path":other,"bpm":100}), false)
        .unwrap();
    d.app.send(json!({"op":"open","path":other}));
    assert!(matches!(d.app.dialog, Dialog::Unsaved(Next::Send(_))));
    press(&mut d, "unsaved-discard");
    d.wait(|a| !a.opening() && !a.reloading && a.saved_path.is_some());
    assert!(!second.exists());
    assert!(!d.app.dirty());
    let song = d.app.song.as_ref().unwrap();
    assert_eq!((song.title.as_str(), song.bpm.as_str()), ("Other", "100"));
}

#[test]
fn closing_asks_before_an_edited_untitled_song_goes() {
    let mut d = launch();
    let song = folder(&d);
    edit_bpm(&mut d, 90);
    assert!(d.draw_frame(vec![], true), "closed without asking");
    assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
    press(&mut d, "unsaved-cancel");
    assert!(song.join("Untitled.sqlite").is_file());
    assert!(d.draw_frame(vec![], true), "closed without asking");
    assert!(click_closes(&mut d, "unsaved-discard"));
    assert!(!song.exists());
}

#[test]
fn explicit_save_and_save_as_preserve_disk_until_saved_and_prompt_for_named_songs() {
    let mut d = launch();
    // A Kick Sampler, a kick in Pattern 1 and its clip on the Playlist.
    let kick = d.dir.path().join("Kick.wav");
    fixture::write_sound(&kick, "Kick").unwrap();
    for cmd in [
        json!({"op":"add_channel","file":kick}),
        json!({"op":"notes","pattern":"pattern-1","set":{"one":
            {"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":110}}}),
        json!({"op":"place","pattern":"pattern-1","track":1,"tick":0}),
    ] {
        let t = token(&d);
        d.app.page_write(cmd);
        pages::settle(&mut d, &t);
    }
    assert!(d.app.dirty());
    // A name that is already taken refuses first Save without clobbering it.
    let dest = tempfile::tempdir().unwrap();
    let taken = dest.path().join("Groove.sqlite");
    std::fs::write(&taken, b"taken").unwrap();
    d.app.probes.save_path = Some(taken.clone());
    d.key(Key::S, Modifiers::COMMAND);
    let error = d.wait_for_error();
    assert!(error.contains("Save song failed"), "{error}");
    d.app.dialog = Dialog::None;
    d.wait(|a| !a.saving && !a.bridge.unsettled());
    assert!(d.app.saved_path.is_none());
    assert!(d.app.dirty());
    assert_eq!(std::fs::read(&taken).unwrap(), b"taken");
    std::fs::remove_file(&taken).unwrap();

    // First Save chooses a name and writes a standalone song with no JSON sidecars.
    d.app.probes.save_path = Some(dest.path().join("Groove"));
    d.key(Key::S, Modifiers::COMMAND);
    d.wait(|a| !a.saving && !a.bridge.unsettled() && a.saved_path.is_some());
    d.frame(vec![]);
    d.check();
    let dest_dir = dest.path().canonicalize().unwrap();
    let groove = dest_dir.join("Groove.sqlite");
    assert_eq!(d.app.saved_path.as_ref(), Some(&groove));
    assert!(!d.app.dirty());
    assert_eq!(d.app.song.as_ref().unwrap().title, "Groove");
    assert!(groove.is_file());
    assert!(std::fs::read_dir(&dest_dir).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".json")));
    // It plays identically to a fresh render of the saved song and keeps Undo history.
    let v = philoop::snapshot(&groove, None).unwrap();
    let reference = philoop_music::render(
        &groove,
        v["token"].as_str().unwrap(),
        0,
        9600,
        philoop_music::Registry::default(),
    )
    .unwrap();
    assert!(reference.iter().any(|f| f[0].abs() > 0.01));
    d.space();
    d.wait(|a| a.playing && !a.pending());
    compare(&d.pull(9600), &reference);
    d.space();
    assert!(d.app.pages.can_reverse(true));

    // Editing a named song leaves Groove.sqlite on disk untouched until Ctrl+S.
    edit_bpm(&mut d, 95);
    assert!(d.app.dirty());
    assert_eq!(
        philoop::snapshot(&groove, None).unwrap()["score"]["tempo"],
        json!([[0, 140]])
    );
    // Closing a dirty named song asks "Save changes to Groove?".
    assert!(d.draw_frame(vec![], true), "closed dirty named song");
    assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
    press(&mut d, "unsaved-cancel");
    assert!(d.app.dialog == Dialog::None);

    // Ctrl+S on a named song overwrites Groove.sqlite with no file dialog.
    assert!(d.app.probes.save_path.is_none());
    d.save_song();
    assert!(!d.app.dirty());
    assert_eq!(
        philoop::snapshot(&groove, None).unwrap()["score"]["tempo"],
        json!([[0, 95]])
    );

    // Edit again and Save as… writes a standalone copy without changing Groove.sqlite.
    edit_bpm(&mut d, 110);
    let remix = dest_dir.join("Remix.sqlite");
    d.app.probes.save_path = Some(remix.clone());
    d.key(Key::S, Modifiers::COMMAND | Modifiers::SHIFT);
    d.wait(|a| !a.saving && !a.bridge.unsettled() && a.saved_path.as_ref() == Some(&remix));
    d.frame(vec![]);
    d.check();
    assert!(!d.app.dirty());
    assert_eq!(d.app.song.as_ref().unwrap().title, "Remix");
    assert_eq!(
        philoop::snapshot(&groove, None).unwrap()["score"]["tempo"],
        json!([[0, 95]])
    );
    assert_eq!(
        philoop::snapshot(&remix, None).unwrap()["score"]["tempo"],
        json!([[0, 110]])
    );

    // Unsaved edits to Remix followed by Close -> Don't save leave Remix.sqlite untouched.
    let work = folder(&d);
    edit_bpm(&mut d, 125);
    assert!(d.app.dirty());
    assert!(d.draw_frame(vec![], true));
    assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
    assert!(click_closes(&mut d, "unsaved-discard"));
    assert!(!work.exists());
    assert_eq!(
        philoop::snapshot(&remix, None).unwrap()["score"]["tempo"],
        json!([[0, 110]])
    );
}

#[test]
fn save_from_the_close_question_saves_then_closes() {
    let mut d = launch();
    let work = folder(&d);
    edit_bpm(&mut d, 90);
    let dest = tempfile::tempdir().unwrap();
    let path = dest.path().canonicalize().unwrap().join("Kept.sqlite");
    d.app.probes.save_path = Some(path.clone());
    assert!(d.draw_frame(vec![], true));
    press(&mut d, "unsaved-save");
    // The window closes once the song is safe on disk.
    let start = Instant::now();
    loop {
        let output = d.frame_output(vec![], false);
        if output.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(c, ViewportCommand::Close))
        {
            break;
        }
        d.check();
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "{}",
            d.app.status
        );
        thread::sleep(Duration::from_millis(1));
    }
    assert!(!work.exists());
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["score"]["tempo"],
        json!([[0, 90]])
    );
}
