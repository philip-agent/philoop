//! Save As must never publish a song that another save can unpin.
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
    // An opaque attachment uses the same pin loop without executing a plug-in.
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
fn save_as_rollback_cannot_remove_the_winners_sample() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = song(&dir.path().join("a"))?;
    let b = song(&dir.path().join("b"))?;
    let dest = dir.path().join("Winner.phlp");
    // Pause A with its sample in place. Before the fix B won here,
    // then A's rollback removed the sample B had just adopted.
    let peer = dest.clone();
    AFTER_ASSETS.set(Some(Box::new(move || {
        assert!(peer.parent().unwrap().join(SAMPLE).exists());
        let result = save_workspace(&b, &peer, false, true);
        assert_eq!(result.is_ok(), peer.exists());
        if let Err(err) = result {
            assert!(err.to_string().contains("Try again"), "{err:#}");
        }
        Ok(())
    })));
    let first = save_workspace(&a, &dest, false, true);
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
        let err = save_workspace(&src, &peer, false, true).unwrap_err();
        assert!(err.to_string().contains("Try again"), "{err:#}");
        bail!("interrupted after staging")
    })));
    let err = save_workspace(&a, &first, false, true).unwrap_err();
    assert_eq!(err.to_string(), "interrupted after staging");
    assert_eq!(fs::read_dir(root)?.count(), 2);
    save_workspace(&b, &second, false, true)?;
    let saved = fs::read(&second)?;
    AFTER_ASSETS.set(Some(Box::new(|| bail!("failed after reuse"))));
    assert!(save_workspace(&a, &first, false, true).is_err());
    assert!(!first.exists());
    assert_eq!(fs::read(&second)?, saved);
    check_song(&b, &second)?;
    save_workspace(&a, &first, false, true)?;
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
    assert!(save_workspace(&src, &dest, false, true).is_err());
    assert_eq!(fs::read(&sample)?, b"pre-existing");
    assert!(!root.join("Plugins").exists());
    fs::remove_file(&sample)?;
    let replacement = sample.clone();
    AFTER_ASSETS.set(Some(Box::new(move || {
        fs::write(replacement, b"replacement")?;
        bail!("failed after replacement")
    })));
    let err = save_workspace(&src, &dest, false, true).unwrap_err();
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
        save_workspace(
            &root.join("a/source.phlp"),
            &root.join("Lost.phlp"),
            false,
            true,
        )?;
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
    save_workspace(&src, &dest, false, true)?;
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
    assert!(save_workspace(&src, &dest, false, true).is_err());
    assert_eq!(fs::read(&marker)?, b"unrelated");
    fs::write(&marker, b"")?;
    save_workspace(&src, &dest, false, true)?;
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
            save_workspace(&b, &second, false, true)
        });
        start.wait();
        save_workspace(&a, &first, false, true)?;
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
            save_workspace(path, &dest, false, true)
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
