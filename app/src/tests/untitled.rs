use super::*;
use pages::{click, token};
use std::path::Path;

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

fn renewed(d: &mut Desktop, old: &Path) {
    d.wait(|a| !a.opening() && !a.reloading && a.working.as_ref().is_some_and(|w| w.dir() != old));
    d.frame(vec![]);
    d.check();
}

fn edit_bpm(d: &mut Desktop, bpm: u32) {
    let t = token(d);
    d.app.edit(json!({"op":"tempo","bpm":bpm}));
    pages::settle(d, &t);
}

/// Click a button in a dialog once the dialog has taken its place. egui
/// sizes a new window in its first frame and places it in the next.
fn press(d: &mut Desktop, key: &str) {
    (0..3).for_each(|_| d.frame(vec![]));
    click(d, key);
}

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
    assert!(d.app.dialog == Dialog::None);
    assert!(d.app.saved_path.is_none());
    assert!(!d.app.dirty());
    assert_eq!(song.title, "Untitled");
    assert_eq!(song.bpm, "140");
    assert_eq!(song.meter, philoop_music::Meter::default());
    let unsaved = d.dir.path().join("Unsaved").canonicalize().unwrap();
    assert_eq!(folder.parent(), Some(unsaved.as_path()));
    assert_eq!(song.workspace, folder.join("Untitled.phlp"));
    assert!(std::fs::read_dir(&folder).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".json")));
    let pages = song.pages.as_ref().unwrap();
    assert_eq!(pages.view.tracks.len(), 1);
    let track = &pages.view.tracks[0];
    assert_eq!(track.name, "Sampler");
    assert_eq!(track.output, "backing");
    let sampler = track.instrument.as_ref().unwrap();
    assert!(sampler.sampler && sampler.sample.is_none());
    assert!(pages.playlist.patterns.is_empty());
    assert!(pages.view.clips.is_empty() && pages.view.audio.is_empty());
    assert!(pages.playlist.markers.is_empty());
    assert_eq!(song.tracks.len(), 2);
    assert_eq!(song.tracks[1].id, track.id);
    assert_eq!(song.tracks[0].name, "Master");
    let tempo = d.app.pages.probes["tempo"];
    assert!(tempo.y < 66.);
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
    d.wait(|a| a.playing() && !a.pending());
    d.space();
    d.frame(vec![]);
}

#[test]
fn an_untitled_song_without_edits_leaves_nothing_behind() {
    let mut d = launch();
    let first = folder(&d);
    d.key(Key::N, Modifiers::COMMAND);
    renewed(&mut d, &first);
    assert!(d.app.dialog == Dialog::None);
    assert!(!first.exists());
    let second = folder(&d);
    assert!(second.join("Untitled.phlp").is_file());
    pages::menu(&mut d, "FILE", "new");
    renewed(&mut d, &second);
    assert!(!second.exists());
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
    let t = token(&d);
    d.key(Key::Z, Modifiers::COMMAND);
    pages::settle(&mut d, &t);
    assert!(!d.app.dirty());
    let t = token(&d);
    d.key(Key::Y, Modifiers::COMMAND);
    pages::settle(&mut d, &t);
    assert!(d.app.dirty());
    d.key(Key::N, Modifiers::COMMAND);
    assert!(d.app.dialog == Dialog::Unsaved(Next::New));
    press(&mut d, "unsaved-cancel");
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(folder(&d), first);
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "90");
    d.key(Key::N, Modifiers::COMMAND);
    d.key(Key::Escape, Modifiers::NONE);
    assert!(d.app.dialog == Dialog::None);
    assert!(first.join("Untitled.phlp").is_file());
    d.key(Key::N, Modifiers::COMMAND);
    press(&mut d, "unsaved-discard");
    renewed(&mut d, &first);
    assert!(!first.exists());
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "140");
    assert!(!d.app.dirty());
    let second = folder(&d);
    edit_bpm(&mut d, 90);
    let saved = tempfile::tempdir().unwrap();
    let other = saved.path().join("Other.phlp");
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
    assert!(song.join("Untitled.phlp").is_file());
    assert!(d.draw_frame(vec![], true), "closed without asking");
    assert!(click_closes(&mut d, "unsaved-discard"));
    assert!(!song.exists());
}

#[test]
fn explicit_save_and_save_as_preserve_disk_until_saved_and_prompt_for_named_songs() {
    let mut d = launch();
    let kick = d.dir.path().join("Kick.wav");
    fixture::write_sound(&kick, "Kick").unwrap();
    for cmd in [
        json!({"op":"add_track","kind":"instrument","file":kick}),
        json!({"op":"add_clip","track":"kick","tick":0}),
        json!({"op":"notes","clip":"kick.1","set":{"one":
            {"tick":0,"duration":240,"pitch":60,"velocity":110}}}),
    ] {
        let t = token(&d);
        d.app.edit(cmd);
        pages::settle(&mut d, &t);
    }
    assert!(d.app.dirty());
    let dest = tempfile::tempdir().unwrap();
    let taken = dest.path().join("Groove").join("Groove.phlp");
    std::fs::create_dir(taken.parent().unwrap()).unwrap();
    std::fs::write(&taken, b"taken").unwrap();
    d.app.probes.save_path = Some(dest.path().join("Groove.phlp"));
    d.key(Key::S, Modifiers::COMMAND);
    let error = d.wait_for_error();
    assert!(error.contains("Save song failed"), "{error}");
    d.app.dialog = Dialog::None;
    d.wait(|a| !a.saving && !a.bridge.unsettled());
    assert!(d.app.saved_path.is_none());
    assert!(d.app.dirty());
    assert_eq!(std::fs::read(&taken).unwrap(), b"taken");
    std::fs::remove_file(&taken).unwrap();
    std::fs::remove_dir(taken.parent().unwrap()).unwrap();

    d.app.probes.save_path = Some(dest.path().join("Groove"));
    d.key(Key::S, Modifiers::COMMAND);
    d.wait(|a| !a.saving && !a.bridge.unsettled() && a.saved_path.is_some());
    d.frame(vec![]);
    d.check();
    let dest_dir = dest.path().canonicalize().unwrap();
    let groove = dest_dir.join("Groove").join("Groove.phlp");
    assert_eq!(d.app.saved_path.as_ref(), Some(&groove));
    assert!(!d.app.dirty());
    assert_eq!(d.app.song.as_ref().unwrap().title, "Groove");
    assert!(groove.is_file());
    assert!(std::fs::read_dir(groove.parent().unwrap())
        .unwrap()
        .all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".json")));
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
    d.wait(|a| a.playing() && !a.pending());
    compare(&d.pull(9600), &reference);
    d.space();
    assert!(d.app.pages.can_reverse(true));

    edit_bpm(&mut d, 95);
    assert!(d.app.dirty());
    assert_eq!(
        philoop::snapshot(&groove, None).unwrap()["score"]["tempo"],
        json!([[0, 140]])
    );
    assert!(d.draw_frame(vec![], true), "closed dirty named song");
    assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
    press(&mut d, "unsaved-cancel");
    assert!(d.app.dialog == Dialog::None);

    assert!(d.app.probes.save_path.is_none());
    d.save_song();
    assert!(!d.app.dirty());
    assert_eq!(
        philoop::snapshot(&groove, None).unwrap()["score"]["tempo"],
        json!([[0, 95]])
    );

    edit_bpm(&mut d, 110);
    let original = std::fs::read(&groove).unwrap();
    d.app.probes.save_path = Some(groove.clone());
    d.key(Key::S, Modifiers::COMMAND | Modifiers::SHIFT);
    let error = d.wait_for_error();
    assert!(error.contains("Save song failed"), "{error}");
    d.app.dialog = Dialog::None;
    d.wait(|a| !a.saving && !a.bridge.unsettled());
    assert_eq!(std::fs::read(&groove).unwrap(), original);
    assert_eq!(d.app.saved_path.as_ref(), Some(&groove));
    assert!(d.app.dirty());

    let remix = dest_dir.join("Remix.phlp");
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

fn leave_crash(home: &Path, title: &str, saved: Option<&Path>, bpm: u32) {
    let dir = philoop::untitled::root(home).join("crashed");
    std::fs::create_dir_all(&dir).unwrap();
    let song = dir.join(format!("{title}.phlp"));
    let mut desk = philoop::Desk::default();
    let opened = match saved {
        Some(saved) => {
            philoop::untitled::save_as(saved, &song).unwrap();
            desk.request(&json!({"op":"open","path":song}), false)
        }
        None => desk.request(&json!({"op":"new","path":song}), false),
    }
    .unwrap();
    let tempo = json!({"op":"tempo","token":opened["token"],"bpm":bpm});
    desk.request(&tempo, false).unwrap();
    let note = json!({"title":title,"saved":opened["digest"],"path":saved});
    std::fs::write(dir.join("session.lock"), note.to_string()).unwrap();
}

fn relaunch(d: &Desktop) -> Vec<String> {
    let projects = d.app.projects.as_deref();
    philoop::untitled::recover(&philoop::untitled::root(d.dir.path()), projects)
}

#[test]
fn revert_to_last_backup_brings_back_an_untitled_song_after_a_crash() {
    let mut d = launch();
    let projects = d.dir.path().join("Projects");
    d.app.projects = Some(projects.clone());
    let backups = projects.join("Backup");
    let fresh = folder(&d);
    pages::menu(&mut d, "FILE", "revert");
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(folder(&d), fresh);
    d.motion(HOLD);
    d.button(HOLD, true);
    d.button(HOLD, false);
    d.frame(vec![]);
    leave_crash(d.dir.path(), "Untitled", None, 90);
    assert_eq!(relaunch(&d), ["Untitled"]);
    assert!(fresh.exists());
    assert!(philoop::untitled::last_backup(&backups, "Untitled").is_some());
    pages::menu(&mut d, "FILE", "revert");
    renewed(&mut d, &fresh);
    assert!(!fresh.exists());
    let song = d.app.song.as_ref().unwrap();
    assert_eq!((song.title.as_str(), song.bpm.as_str()), ("Untitled", "90"));
    assert!(d.app.saved_path.is_none());
    assert!(d.app.dirty());
    assert!(philoop::untitled::last_backup(&backups, "Untitled").is_some());
    let dest = tempfile::tempdir().unwrap();
    let picked = dest.path().canonicalize().unwrap().join("Kept.phlp");
    d.app.probes.save_path = Some(picked.clone());
    d.save_song();
    let kept = picked.with_file_name("Kept").join("Kept.phlp");
    assert_eq!(d.app.saved_path.as_ref(), Some(&kept));
    assert!(!d.app.dirty());
    assert_eq!(
        philoop::snapshot(&kept, None).unwrap()["score"]["tempo"],
        json!([[0, 90]])
    );
}

#[test]
fn revert_keeps_a_saved_songs_file_and_asks_before_losing_changes() {
    let mut d = launch();
    let projects = d.dir.path().join("Projects");
    d.app.projects = Some(projects.clone());
    let dest = tempfile::tempdir().unwrap();
    let own = dest.path().canonicalize().unwrap().join("Groove");
    std::fs::create_dir(&own).unwrap();
    let groove = own.join("Groove.phlp");
    philoop::Desk::default()
        .request(&json!({"op":"new","path":groove,"bpm":100}), false)
        .unwrap();
    leave_crash(d.dir.path(), "Groove", Some(&groove), 120);
    assert_eq!(relaunch(&d), ["Groove"]);
    assert!(philoop::untitled::last_backup(&own.join("Backup"), "Groove").is_some());
    assert!(!projects.join("Backup").exists());
    d.app.send(json!({"op":"open","path":groove}));
    d.wait(|a| !a.opening() && !a.reloading && a.saved_path.is_some());
    d.frame(vec![]);
    d.check();
    edit_bpm(&mut d, 110);
    let edited = folder(&d);
    pages::menu(&mut d, "FILE", "revert");
    assert!(matches!(d.app.dialog, Dialog::Unsaved(Next::Send(_))));
    press(&mut d, "unsaved-cancel");
    assert_eq!(folder(&d), edited);
    assert_eq!(d.app.song.as_ref().unwrap().bpm, "110");
    pages::menu(&mut d, "FILE", "revert");
    press(&mut d, "unsaved-discard");
    renewed(&mut d, &edited);
    let song = d.app.song.as_ref().unwrap();
    assert_eq!((song.title.as_str(), song.bpm.as_str()), ("Groove", "120"));
    assert_eq!(d.app.saved_path.as_ref(), Some(&groove));
    assert!(d.app.dirty());
    assert_eq!(
        philoop::snapshot(&groove, None).unwrap()["score"]["tempo"],
        json!([[0, 100]])
    );
    d.save_song();
    assert!(!d.app.dirty());
    assert_eq!(
        philoop::snapshot(&groove, None).unwrap()["score"]["tempo"],
        json!([[0, 120]])
    );
    edit_bpm(&mut d, 115);
    std::fs::remove_file(&groove).unwrap();
    d.app.probes.save_path = Some(groove.clone());
    d.key(Key::S, Modifiers::COMMAND | Modifiers::SHIFT);
    d.wait(|a| !a.saving && !a.bridge.unsettled());
    d.check();
    assert!(!d.app.dirty());
    assert_eq!(
        philoop::snapshot(&groove, None).unwrap()["score"]["tempo"],
        json!([[0, 115]])
    );
}

#[test]
fn a_launch_says_once_where_the_last_sessions_unsaved_work_went() {
    for (kept, said) in [
        (
            "Untitled",
            "Kept your unsaved work: FILE › Revert to last backup",
        ),
        (
            "Groove",
            "Kept unsaved changes to Groove. Open, then Revert to last backup",
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut app = Studio::launch(
            &Context::default(),
            None,
            Some(home.path().to_owned()),
            Output::Manual,
        )
        .unwrap();
        app.kept = vec![kept.into()];
        let mut d = Desktop { app, dir: home };
        d.wait(|a| a.control.as_ref().is_some_and(|c| c.ready) && !a.opening());
        d.frame(vec![]);
        assert_eq!(d.app.status, said);
        assert!(d.app.kept.is_empty());
    }
}

#[test]
fn save_from_the_close_question_saves_then_closes() {
    let mut d = launch();
    let work = folder(&d);
    edit_bpm(&mut d, 90);
    let dest = tempfile::tempdir().unwrap();
    let picked = dest.path().canonicalize().unwrap().join("Kept.phlp");
    d.app.probes.save_path = Some(picked.clone());
    let path = picked.with_file_name("Kept").join("Kept.phlp");
    assert!(d.draw_frame(vec![], true));
    press(&mut d, "unsaved-save");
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
