//! A shared request applies only to newly created workspace and revision files.
use anyhow::Result;
use endpin_session::{project, render, starter, Registry};
use serde_json::{json, Value};
use std::{fs, path::Path};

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
fn new_shared_origin_publish_branch_and_handoff_leave_existing_files_alone() -> Result<()> {
    let d = tempfile::tempdir()?;
    let root = d.path();
    let db = root.join("session.sqlite");
    let source = root.join("Starter.rs");
    fs::write(&source, starter::SOURCE)?;
    let ordinary = root.join("ordinary");
    fs::write(&ordinary, "new file")?;
    let before = fs::metadata(&source)?.permissions();
    let beat: Value = serde_json::from_str("0.000187499999999999999")?;
    let v = project(
        &db,
        json!({"op":"create","shared":true,"frames":1024,
            "files":{"Starter.rs":airlathe_core::batch::sha(&source)?},"score":{
            "tracks":{"backing":{"instruments":["01"]}},
            "instruments":{"01":{"op":"native","source":"Starter.rs","params":{"voice":"Keys","delay":20000}}},
            "notes":{"n":{"instrument":"01","pitch":69,"velocity":110,"span":[{"beat":beat},512]}}
        }}),
    )?;
    let origin = fs::read_dir(root)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .unwrap();
    let snapshot = root.join("saved.json");
    let a = project(
        &db,
        json!({"op":"publish","expected":v["token"],"shared":true,"out":snapshot}),
    )?;
    let branch = root.join("branch.json");
    project(
        &snapshot,
        json!({"op":"branch","expected":a["id"],"out":branch,"shared":true}),
    )?;
    let other = root.join("other.json");
    project(
        &other,
        json!({"op":"save_revision","project":a["project"],"files":a["files"],"shared":true}),
    )?;
    let copy = root.join("handoff");
    project(
        &copy,
        json!({"op":"export_session","revisions":[{"path":snapshot,"id":a["id"]}],"shared":true}),
    )?;
    let saved = copy.join("saved.json");
    let reopened = copy.join("new.sqlite");
    let b = project(
        &saved,
        json!({"op":"checkout","expected":a["id"],"out":reopened,"shared":true}),
    )?;
    assert_eq!(b["score"], v["score"]);
    assert_eq!(
        render(
            &db,
            v["token"].as_str().unwrap(),
            0,
            1024,
            Registry::default()
        )?,
        render(
            &reopened,
            b["token"].as_str().unwrap(),
            0,
            1024,
            Registry::default()
        )?
    );
    for path in [
        &db,
        &origin,
        &snapshot,
        &other,
        &branch,
        &saved,
        &copy.join("session.json"),
        &reopened,
    ] {
        same_access(path, &ordinary)?;
    }
    assert!(project(
        &db,
        json!({"op":"publish","expected":v["token"],"shared":true,"out":source})
    )
    .is_err());
    assert_eq!(before, fs::metadata(&source)?.permissions());
    assert_eq!(fs::read_to_string(&source)?, starter::SOURCE);
    Ok(())
}
