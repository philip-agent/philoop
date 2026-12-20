//! A shared request applies only to newly created workspace and saved files.
use anyhow::Result;
use philoop_music::{project, render, save_workspace, Registry};
use serde_json::{json, Value};
use std::{fs, path::Path};

/// A synthetic mono take: a rising ramp at 48 kHz.
fn take(path: &Path) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for i in 0..1024 {
        w.write_sample((i + 1) as f32 / 1024.)?;
    }
    w.finalize()?;
    Ok(())
}

fn same_access(path: &Path, reference: &Path) -> Result<()> {
    let permissions = fs::metadata(path)?.permissions();
    let expected = fs::metadata(reference)?.permissions();
    assert_eq!(permissions.readonly(), expected.readonly());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            permissions.mode() & 0o777,
            expected.mode() & 0o777,
            "{}",
            path.display()
        );
    }
    Ok(())
}

#[test]
fn new_shared_workspace_and_saved_copy_leave_existing_files_alone() -> Result<()> {
    let d = tempfile::tempdir()?;
    let root = d.path();
    let db = root.join("session.phlp");
    let source = root.join("take.wav");
    take(&source)?;
    let bytes = fs::read(&source)?;
    let ordinary = root.join("ordinary");
    fs::write(&ordinary, "new file")?;
    let before = fs::metadata(&source)?.permissions();
    let beat: Value = serde_json::from_str("0.000187499999999999999")?;
    let v = project(
        &db,
        json!({"op":"create","shared":true,
            "files":{"take.wav":philoop_engine::batch::sha(&source)?},"score":{
            "tracks":{"backing":{}},
            "takes":{"t":"take.wav"},
            "clips":{"n":{"take":"t","span":[{"beat":beat},512]}}
        }}),
    )?;
    // No loose origin JSON files are created beside the workspace.
    assert!(fs::read_dir(root)?
        .filter_map(|e| e.ok())
        .all(|e| e.path().extension().is_none_or(|x| x != "json")));

    let copy_dir = tempfile::tempdir()?;
    let copy_ordinary = copy_dir.path().join("ordinary");
    fs::write(&copy_ordinary, "new file")?;
    let reopened = copy_dir.path().join("saved.phlp");
    let b = save_workspace(&db, &reopened, false, true)?;
    assert_eq!(b["score"], v["score"]);
    let heard = render(
        &db,
        v["token"].as_str().unwrap(),
        0,
        1024,
        Registry::default(),
    )?;
    assert!(heard.iter().flatten().any(|x| *x != 0.));
    assert_eq!(
        heard,
        render(
            &reopened,
            b["token"].as_str().unwrap(),
            0,
            1024,
            Registry::default()
        )?
    );
    same_access(&db, &ordinary)?;
    same_access(&reopened, &copy_ordinary)?;
    same_access(&copy_dir.path().join("take.wav"), &copy_ordinary)?;

    // Refuses to clobber an occupied file when overwrite is false.
    assert!(save_workspace(&db, &source, false, true).is_err());
    assert_eq!(before, fs::metadata(&source)?.permissions());
    assert_eq!(fs::read(&source)?, bytes);

    // Overwriting an existing saved song succeeds atomically and preserves access.
    let edited = project(
        &db,
        json!({"op":"edit","actor":"musician","expected":v["token"],"edits":[
            {"path":["tracks","backing","gain"],"value":0.5}
        ]}),
    )?;
    let updated = save_workspace(&db, &reopened, true, true)?;
    assert_eq!(updated["token"], edited["token"]);
    assert_eq!(updated["score"]["tracks"]["backing"]["gain"], 0.5);
    same_access(&reopened, &copy_ordinary)?;

    // A rollback journal beside the song belongs to another writer or a
    // crash. SQLite would roll it back onto a new file, so saving over the
    // song stops and leaves both as they were.
    let journal = copy_dir.path().join("saved.phlp-journal");
    fs::write(&journal, b"another writer's journal")?;
    let saved = fs::read(&reopened)?;
    assert!(save_workspace(&db, &reopened, true, true).is_err());
    assert_eq!(fs::read(&reopened)?, saved);
    assert_eq!(fs::read(&journal)?, b"another writer's journal");
    Ok(())
}
