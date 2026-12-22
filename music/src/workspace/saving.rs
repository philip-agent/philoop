use super::*;
use crate::{Output, Session, Stop};
use std::{cell::Cell, fs, sync::Barrier, thread};

type Hook = Box<dyn FnOnce() -> Result<()>>;
thread_local! {
    static AFTER_ASSETS: Cell<Option<Hook>> = const { Cell::new(None) };
}

pub(super) fn after_assets() -> Result<()> {
    AFTER_ASSETS.take().map_or(Ok(()), |hook| hook())
}

const SAMPLE: &str = "Samples/SharedKick.wav";
const PLUGIN: &str = "Plugins/Shared.pact";

fn song(dir: &Path) -> Result<PathBuf> {
    let db = dir.join("source.phlp");
    fs::create_dir_all(dir.join("Samples"))?;
    let sample = dir.join(SAMPLE);
    let mut writer = hound::WavWriter::create(
        &sample,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for i in 0..1024 {
        writer.write_sample(16000_i16 - i * 15)?;
    }
    writer.finalize()?;
    fs::create_dir(dir.join("Plugins"))?;
    fs::write(dir.join(PLUGIN), b"synthetic bundle")?;
    project(
        &db,
        json!({"op":"create","files":{(SAMPLE):philoop_engine::batch::sha(&sample)?,
        (PLUGIN):philoop_engine::batch::sha(&dir.join(PLUGIN))?},
        "project":{"format":"philoop.graph/1","rate":48000,"frames":1,"output":"silence",
        "attachments":{"bundle":PLUGIN},"nodes":{"silence":{"op":"patch","graph":{
            "nodes":{"zero":{"op":"control","value":0}},"outputs":["zero","zero"]}}}},
        "score":{"tracks":{"backing":{}},"takes":{"kick":SAMPLE},
        "clips":{"hit":{"take":"kick","span":[0,1024]}}}}),
    )?;
    Ok(db)
}

fn check_song(src: &Path, dest: &Path) -> Result<()> {
    let mix = |path: &Path| {
        let v = project(path, json!({"op":"inspect"}))?;
        render(
            path,
            v["token"].as_str().unwrap(),
            0,
            1024,
            Registry::default(),
        )
    };
    let expected = mix(src)?;
    assert!(expected.iter().flatten().any(|x| *x != 0.));
    assert_eq!(mix(dest)?, expected);
    for pin in [SAMPLE, PLUGIN] {
        assert_eq!(
            fs::read(dest.parent().unwrap().join(pin))?,
            fs::read(src.parent().unwrap().join(pin))?
        );
    }
    let mut session = Session::open_native(dest, "listener", Stop::default())?;
    session.prepare(128, Output::Manual, Registry::default())?;
    session.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(session.pull(1024)?, expected);
    Ok(())
}

#[test]
fn only_the_verified_song_can_be_saved_again() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let original = song(&dir.path().join("song"))?;
    let left = dir.path().join("left.phlp");
    let right = dir.path().join("right.phlp");
    let mut first = SavedSong::open(&original, &left)?;
    let mut second = SavedSong::open(&original, &right)?;
    let edit = |path: &Path, gain: f64| -> Result<Value> {
        let current = project(path, json!({"op":"inspect"}))?;
        project(
            path,
            json!({"op":"edit","actor":"musician","expected":current["token"],
            "edits":[{"path":["tracks","backing","gain"],"value":gain}]}),
        )
    };
    let a = edit(&left, 0.5)?;
    let b = edit(&right, 0.25)?;
    assert_eq!(a["token"], b["token"]);
    assert_ne!(a["digest"], b["digest"]);
    assert_eq!(first.save()?["digest"], a["digest"]);
    let saved = fs::read(&original)?;
    assert!(
        second.save().is_err(),
        "a stale save must not replace another writer's song"
    );
    assert_eq!(fs::read(&original)?, saved);
    assert_eq!(
        project(&right, json!({"op":"inspect"}))?["digest"],
        b["digest"]
    );
    let next = edit(&left, 0.75)?;
    assert_eq!(first.save()?["digest"], next["digest"]);
    check_song(&left, &original)
}

#[test]
fn generated_edits_restore_the_score_and_audio_after_reopening() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let original = song(&dir.path().join("song"))?;
    let working = dir.path().join("working.phlp");
    let reopened = dir.path().join("reopened.phlp");
    let mut save = SavedSong::open(&original, &working)?;
    let mut view = project(&working, json!({"op":"inspect"}))?;
    let audio = |path: &Path, v: &Value| {
        render(
            path,
            v["token"].as_str().unwrap(),
            0,
            1024,
            Registry::default(),
        )
    };
    let mut history = vec![(view["score"].clone(), audio(&working, &view)?)];
    for (step, start) in [1, 127, 128, 129, 255, 256, 257, 511]
        .into_iter()
        .enumerate()
    {
        let gain = (1 + step * 5 % 8) as f64 / 8.;
        let pan = (step * 3 % 8) as f64 / 8. - 0.5;
        let mut expected = view["score"].clone();
        expected["clips"]["hit"]["span"] = json!([start, 1024]);
        expected["tracks"]["backing"]["gain"] = json!(gain);
        expected["tracks"]["backing"]["pan"] = json!(pan);
        let edits = json!([
            {"path":["clips","hit","span"],"value":[start,1024]},
            {"path":["tracks","backing","gain"],"value":gain},
            {"path":["tracks","backing","pan"],"value":pan}
        ]);
        view = project(
            &working,
            json!({
                "op":"edit", "actor":"musician", "expected":view["token"], "edits":edits
            }),
        )
        .with_context(|| format!("step {step}, {edits}"))?;
        assert_eq!(view["score"], expected, "step {step}, {edits}");
        let mix = audio(&working, &view)?;
        assert_eq!(
            mix.iter().position(|frame| *frame != [0.; 2]),
            Some(start),
            "step {step}"
        );
        history.push((expected, mix));
    }
    save.save()?;
    SavedSong::open(&original, &reopened)?;
    check_song(&working, &reopened)?;
    view = project(&reopened, json!({"op":"inspect"}))?;
    assert_eq!(view["score"], history.last().unwrap().0);
    let undo = (0..history.len() - 1).rev().map(|i| ("undo", i));
    let redo = (1..history.len()).map(|i| ("redo", i));
    for (op, i) in undo.chain(redo) {
        view = project(
            &reopened,
            json!({
                "op":op,"actor":"musician","expected":view["token"],"global":true
            }),
        )
        .with_context(|| format!("{op} to checkpoint {i}"))?;
        let (expected, mix) = &history[i];
        assert_eq!(&view["score"], expected, "{op} to checkpoint {i}");
        ensure!(
            audio(&reopened, &view)? == *mix,
            "{op} changed the sound of checkpoint {i}"
        );
    }
    Ok(())
}

#[test]
fn a_different_workspace_at_the_same_working_path_cannot_replace_a_song() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let original = song(&dir.path().join("song"))?;
    let other = song(&dir.path().join("other"))?;
    let working = dir.path().join("working.phlp");
    let copy = dir.path().join("copy.phlp");
    let mut opened = SavedSong::open(&original, &working)?;
    let (_, mut saved_as) = save_as(&working, &copy)?;
    let before = fs::read(&original)?;
    let copied = fs::read(&copy)?;
    let ours = fs::read(&working)?;
    let theirs = fs::read(&other)?;
    fs::write(&working, &theirs)?;
    for target in [&mut opened, &mut saved_as] {
        let err = target.save().unwrap_err();
        assert!(err.to_string().contains("working copy"), "{err:#}");
    }
    assert_eq!(fs::read(&working)?, theirs);
    assert_eq!(fs::read(&original)?, before);
    assert_eq!(fs::read(&copy)?, copied);
    fs::write(&working, ours)?;
    opened.save()?;
    saved_as.save()?;
    Ok(())
}

#[test]
fn replacing_the_destination_during_save_preserves_the_new_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let src = song(&dir.path().join("a"))?;
    let dest = dir.path().join("Song.phlp");
    let (_, mut saved) = save_as(&src, &dest)?;
    let other = dest.clone();
    AFTER_ASSETS.set(Some(Box::new(move || {
        fs::write(other, b"another writer")?;
        Ok(())
    })));
    assert!(saved.save().is_err());
    assert!(AFTER_ASSETS.take().is_none());
    assert_eq!(fs::read(&dest)?, b"another writer");
    assert!(saved.save().is_err());
    assert_eq!(fs::read(&dest)?, b"another writer");
    Ok(())
}

#[test]
fn save_as_rollback_cannot_remove_the_winners_sample() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = song(&dir.path().join("a"))?;
    let b = song(&dir.path().join("b"))?;
    let dest = dir.path().join("Winner.phlp");
    let peer = dest.clone();
    AFTER_ASSETS.set(Some(Box::new(move || {
        assert!(peer.parent().unwrap().join(SAMPLE).exists());
        let result = save_as(&b, &peer);
        assert_eq!(result.is_ok(), peer.exists());
        if let Err(err) = result {
            assert!(err.to_string().contains("Try again"), "{err:#}");
        }
        Ok(())
    })));
    let first = save_as(&a, &dest);
    assert!(AFTER_ASSETS.take().is_none());
    check_song(&a, &dest)?;
    first?;
    Ok(())
}

#[test]
fn another_song_can_retry_after_rollback_and_reuse_committed_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let a = song(&root.join("a"))?;
    let b = song(&root.join("b"))?;
    let first = root.join("First.phlp");
    let second = root.join("Second.phlp");
    let peer = second.clone();
    let src = b.clone();
    AFTER_ASSETS.set(Some(Box::new(move || {
        let err = save_as(&src, &peer).unwrap_err();
        assert!(err.to_string().contains("Try again"), "{err:#}");
        bail!("interrupted after staging")
    })));
    let err = save_as(&a, &first).unwrap_err();
    assert_eq!(err.to_string(), "interrupted after staging");
    assert_eq!(fs::read_dir(root)?.count(), 2);
    save_as(&b, &second)?;
    let saved = fs::read(&second)?;
    AFTER_ASSETS.set(Some(Box::new(|| bail!("failed after reuse"))));
    assert!(save_as(&a, &first).is_err());
    assert!(!first.exists());
    assert_eq!(fs::read(&second)?, saved);
    check_song(&b, &second)?;
    save_as(&a, &first)?;
    check_song(&a, &first)?;
    check_song(&b, &second)
}

#[test]
fn rollback_preserves_conflicting_and_replaced_inputs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let src = song(&root.join("a"))?;
    let dest = root.join("Copy.phlp");
    let sample = root.join(SAMPLE);
    fs::create_dir(root.join("Samples"))?;
    fs::write(&sample, b"pre-existing")?;
    assert!(save_as(&src, &dest).is_err());
    assert_eq!(fs::read(&sample)?, b"pre-existing");
    assert!(!root.join("Plugins").exists());
    fs::remove_file(&sample)?;
    let replacement = sample.clone();
    AFTER_ASSETS.set(Some(Box::new(move || {
        fs::write(replacement, b"replacement")?;
        bail!("failed after replacement")
    })));
    let err = save_as(&src, &dest).unwrap_err();
    assert!(format!("{err:#}").contains("failed after replacement"));
    assert_eq!(fs::read(sample)?, b"replacement");
    assert!(!root.join("Plugins").exists() && !dest.exists());
    Ok(())
}

#[test]
fn process_exit_after_staging_releases_the_folder() -> Result<()> {
    const CHILD: &str = "PHILOOP_TEST_EXIT_AFTER_ASSETS";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        AFTER_ASSETS.set(Some(Box::new(|| std::process::exit(73))));
        save_as(&root.join("a/source.phlp"), &root.join("Lost.phlp"))?;
        bail!("missed exit");
    }
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    song(&root.join("a"))?;
    let src = song(&root.join("b"))?;
    let status = philoop_engine::helper(std::env::current_exe()?)
        .args([
            "--exact",
            "workspace::saving::process_exit_after_staging_releases_the_folder",
        ])
        .env(CHILD, root)
        .env("TMP", root)
        .env("TEMP", root)
        .env("TMPDIR", root)
        .status()?;
    assert_eq!(status.code(), Some(73));
    assert!(!root.join("Lost.phlp").exists());
    assert!(root.join(SAMPLE).exists() && root.join(PLUGIN).exists());
    let dest = root.join("Winner.phlp");
    save_as(&src, &dest)?;
    check_song(&src, &dest)
}

#[cfg(windows)]
#[test]
fn existing_folder_markers_are_never_removed_or_truncated() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let src = song(&root.join("a"))?;
    let dest = root.join("Winner.phlp");
    let marker = root.join(".philoop-assets.saving");
    fs::write(&marker, b"unrelated")?;
    assert!(save_as(&src, &dest).is_err());
    assert_eq!(fs::read(&marker)?, b"unrelated");
    fs::write(&marker, b"")?;
    save_as(&src, &dest)?;
    assert_eq!(fs::read(marker)?, b"");
    check_song(&src, &dest)
}

#[test]
fn simultaneous_saves_to_distinct_names_share_the_same_assets() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = song(&dir.path().join("a"))?;
    let b = song(&dir.path().join("b"))?;
    let first = dir.path().join("First.phlp");
    let second = dir.path().join("Second.phlp");
    let start = Barrier::new(2);
    thread::scope(|scope| -> Result<()> {
        let peer = scope.spawn(|| {
            start.wait();
            save_as(&b, &second)
        });
        start.wait();
        save_as(&a, &first)?;
        peer.join().unwrap()?;
        Ok(())
    })?;
    check_song(&a, &first)?;
    check_song(&b, &second)
}

#[test]
fn synchronized_save_as_keeps_the_winner_playable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = song(&dir.path().join("a"))?;
    let b = song(&dir.path().join("b"))?;
    let originals = || {
        [&a, &b].map(|path| {
            (
                fs::read(path).unwrap(),
                fs::read(path.parent().unwrap().join(SAMPLE)).unwrap(),
                fs::read(path.parent().unwrap().join(PLUGIN)).unwrap(),
            )
        })
    };
    let before = originals();
    let mut failures = vec![];
    for trial in 0..24 {
        let folder = tempfile::tempdir()?;
        let dest = folder.path().join("Winner.phlp");
        let start = Barrier::new(2);
        let save = |path: &Path| {
            start.wait();
            save_as(path, &dest)
        };
        let (left, right) = thread::scope(|scope| {
            let other = scope.spawn(|| save(&b));
            (save(&a), other.join().unwrap())
        });
        assert_ne!(left.is_ok(), right.is_ok(), "{left:?} {right:?}");
        assert_eq!(originals(), before);
        if let Err(e) = check_song(if left.is_ok() { &a } else { &b }, &dest) {
            failures.push((trial, e));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
    Ok(())
}
