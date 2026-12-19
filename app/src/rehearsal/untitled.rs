//! Philoop starts like FL Studio, with an untitled song that needs no file
//! until its first save. Each desktop uses its own home, never the real one.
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
    d.app.untitled.clone().expect("an untitled song")
}

/// Wait until another untitled song than `old` is open.
fn renewed(d: &mut Desktop, old: &Path) {
    d.wait(|a| !a.opening() && !a.reloading && a.untitled.as_deref().is_some_and(|f| f != old));
    d.frame(vec![]);
    d.check();
}

/// One committed edit, a new tempo.
fn edit(d: &mut Desktop) {
    let t = token(d);
    d.app.page_write(json!({"op":"tempo","bpm":90}));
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
    assert_eq!(song.title, "Untitled");
    assert_eq!(song.bpm, "140");
    assert_eq!(song.meter, philoop_music::Meter::default());
    let unsaved = d.dir.path().join("Unsaved").canonicalize().unwrap();
    assert_eq!(folder.parent(), Some(unsaved.as_path()));
    assert_eq!(song.workspace, folder.join("Untitled.sqlite"));
    assert!(folder.join("Untitled - original.json").is_file());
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
    // Each launch starts a song of its own.
    let other = Studio::launch(
        &Context::default(),
        None,
        Some(d.dir.path().to_owned()),
        Output::Manual,
    )
    .unwrap();
    assert!(other.creating.as_ref().is_some_and(|f| *f != folder));
    // A song named on the command line opens instead.
    let named = Studio::launch(
        &Context::default(),
        Some(folder.join("Untitled.sqlite").into_os_string()),
        Some(d.dir.path().to_owned()),
        Output::Manual,
    )
    .unwrap();
    assert!(named.creating.is_none());
    d.space();
    d.wait(|a| a.playing && !a.pending());
    d.space();
    d.frame(vec![]);
}

#[test]
fn an_untitled_song_without_edits_leaves_nothing_behind() {
    let mut d = launch();
    let first = folder(&d);
    // New replaces it at once, and its folder goes once the new song opens.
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
    // Closing the window takes the last one with it.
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
    edit(&mut d);
    // Ask like FL Studio. Cancel keeps the song as it was.
    d.key(Key::N, Modifiers::COMMAND);
    assert!(d.app.dialog == Dialog::Unsaved(Next::New));
    press(&mut d, "unsaved-cancel");
    assert!(d.app.dialog == Dialog::None);
    assert_eq!(d.app.untitled.as_ref(), Some(&first));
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
    // Opening another song asks the same question.
    let second = folder(&d);
    edit(&mut d);
    let saved = tempfile::tempdir().unwrap();
    let other = saved.path().join("Other.sqlite");
    philoop::Desk::default()
        .request(&json!({"op":"new","path":other,"bpm":100}), false)
        .unwrap();
    d.app.send(json!({"op":"open","path":other}));
    assert!(matches!(d.app.dialog, Dialog::Unsaved(Next::Send(_))));
    press(&mut d, "unsaved-discard");
    d.wait(|a| !a.opening() && !a.reloading && a.untitled.is_none());
    assert!(!second.exists());
    let song = d.app.song.as_ref().unwrap();
    assert_eq!((song.title.as_str(), song.bpm.as_str()), ("Other", "100"));
}

#[test]
fn closing_asks_before_an_edited_untitled_song_goes() {
    let mut d = launch();
    let song = folder(&d);
    edit(&mut d);
    assert!(d.draw_frame(vec![], true), "closed without asking");
    assert!(d.app.dialog == Dialog::Unsaved(Next::Close));
    press(&mut d, "unsaved-cancel");
    assert!(song.join("Untitled.sqlite").is_file());
    assert!(d.draw_frame(vec![], true), "closed without asking");
    assert!(click_closes(&mut d, "unsaved-discard"));
    assert!(!song.exists());
}

#[test]
fn save_moves_an_untitled_song_and_it_plays_in_its_new_place() {
    let mut d = launch();
    let folder = folder(&d);
    // A Kick Sampler, a kick in Pattern 1 and its clip on the Playlist, and
    // a take an agent made beside the song.
    for cmd in [
        json!({"op":"add_channel","kind":"sampler","voice":"Kick"}),
        json!({"op":"notes","pattern":"pattern-1","set":{"one":
            {"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":110}}}),
        json!({"op":"place","pattern":"pattern-1","track":1,"tick":0}),
    ] {
        let t = token(&d);
        d.app.page_write(cmd);
        pages::settle(&mut d, &t);
    }
    let mut agent = philoop::Desk::default();
    let take = folder.join("Untitled - Agent.sqlite");
    agent
        .request(
            &json!({"op":"open","path":folder.join("Untitled.sqlite")}),
            false,
        )
        .unwrap();
    agent
        .request(
            &json!({"op":"branch_take","path":take,"token":token(&d)}),
            false,
        )
        .unwrap();
    // A name that is taken refuses the save and moves nothing.
    let dest = tempfile::tempdir().unwrap();
    std::fs::write(dest.path().join("Groove - original.json"), b"taken").unwrap();
    d.app.probes.save_path = Some(dest.path().join("Groove.sqlite"));
    d.key(Key::S, Modifiers::COMMAND);
    let error = d.wait_for_error();
    assert!(error.contains("already exists"), "{error}");
    d.app.dialog = Dialog::None;
    d.wait(|a| !a.opening() && !a.reloading && a.control.as_ref().is_some_and(|c| c.ready));
    assert_eq!(d.app.untitled.as_ref(), Some(&folder));
    assert!(folder.join("Untitled.sqlite").is_file());
    assert_eq!(
        std::fs::read(dest.path().join("Groove - original.json")).unwrap(),
        b"taken"
    );
    // Like FL Studio's first save: choose a name and the song moves there.
    std::fs::remove_file(dest.path().join("Groove - original.json")).unwrap();
    d.app.probes.save_path = Some(dest.path().join("Groove"));
    d.key(Key::S, Modifiers::COMMAND);
    let dest = dest.path().canonicalize().unwrap();
    let path = dest.join("Groove.sqlite");
    d.wait(|a| {
        !a.opening()
            && !a.reloading
            && a.song.as_ref().is_some_and(|s| s.workspace == path)
            && a.control.as_ref().is_some_and(|c| c.ready)
    });
    d.frame(vec![]);
    d.check();
    assert!(d.app.untitled.is_none());
    assert!(!folder.exists());
    let song = d.app.song.as_ref().unwrap();
    assert_eq!(song.title, "Groove");
    assert!(dest.join("Groove - original.json").is_file());
    assert!(!dest.join("Untitled - original.json").exists());
    // The agent's take still finds the song under its new name.
    let links = philoop_music::take_links(&dest.join("Untitled - Agent.sqlite")).unwrap();
    assert_eq!(links[0]["name"], "Groove.sqlite");
    // It plays there as a fresh render does, and keeps its history.
    let v = philoop::snapshot(&path, None).unwrap();
    let reference = philoop_music::render(
        &path,
        v["token"].as_str().unwrap(),
        0,
        9600,
        philoop::starter::registry(),
    )
    .unwrap();
    assert!(reference.iter().any(|f| f[0].abs() > 0.01));
    d.space();
    d.wait(|a| a.playing && !a.pending());
    compare(&d.pull(9600), &reference);
    d.space();
    assert!(d.app.pages.can_reverse(true));
    // Saving again keeps today's Save: a separate version beside the song.
    let version = dest.join("Groove - version.json");
    d.app.probes.save_path = Some(version.clone());
    d.key(Key::S, Modifiers::COMMAND);
    d.wait(|a| a.status.contains("Groove - version.json"));
    assert!(version.is_file());
    // A saved song closes without a question.
    assert!(!d.draw_frame(vec![], true));
    assert!(path.is_file());
}

#[test]
fn save_from_the_close_question_saves_then_closes() {
    let mut d = launch();
    let folder = folder(&d);
    edit(&mut d);
    let dest = tempfile::tempdir().unwrap();
    let path = dest.path().canonicalize().unwrap().join("Kept.sqlite");
    d.app.probes.save_path = Some(path.clone());
    assert!(d.draw_frame(vec![], true));
    press(&mut d, "unsaved-save");
    // The window closes once the song is safe in its new place.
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
    assert!(!folder.exists());
    assert_eq!(
        philoop::snapshot(&path, None).unwrap()["score"]["tempo"],
        json!([[0, 90]])
    );
}
