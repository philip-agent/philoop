use anyhow::Result;
use philoop_music::{project, render, Registry};
use serde_json::{json, Value};
use std::fs;

#[test]
fn disconnected_choices_stay_editable_and_require_approval_when_routed() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.sqlite");
    let v = project(
        &db,
        json!({"op":"create","frames":4096,"score":{"tracks":{"keys":{"instruments":["bell"]}},"instruments":{"bell":{"op":"stock"}},"notes":{"n":{"instrument":"bell","pitch":64,"velocity":100,"span":[0,512]}}}}),
    )?;
    let hear = |v: &Value| {
        render(
            &db,
            v["token"].as_str().unwrap(),
            0,
            4096,
            Registry::default(),
        )
    };
    let before = hear(&v)?;
    let route = |v: &Value, ids: Value| {
        project(
            &db,
            json!({"op":"edit","actor":"writer","expected":v["token"],
        "playable":true,"edits":[{"path":["tracks","keys","instruments"],"value":ids}]}),
        )
    };
    let parked = route(&v, json!([]))?;
    assert_eq!(parked["score"]["notes"], v["score"]["notes"]);
    assert!(hear(&parked)?.iter().all(|x| *x == [0.; 2]));
    let graph = project(&db, json!({"op":"play_graph","expected":parked["token"]}))?;
    assert!(graph["project"]["nodes"]
        .get("score/instrument/bell")
        .is_none());
    assert!(parked["project"]["nodes"]
        .get("score/instrument/bell")
        .is_some());
    assert!(project(
        &db,
        json!({"op":"play_graph","expected":parked["token"],"targets":["score/instrument/bell"]})
    )
    .is_err());
    let active = route(&parked, json!(["bell"]))?;
    assert_eq!(hear(&active)?, before);
    assert!(project(&db, json!({"op":"play_graph","expected":active["token"]})).is_err());

    let source = d.path().join("alternative.rs");
    fs::write(&source, "private implementation")?;
    let choice = project(
        &db,
        json!({"op":"edit","actor":"writer","expected":active["token"],"playable":true,
        "files":{"alternative.rs":philoop_engine::batch::sha(&source)?},"edits":[
        {"path":["instruments","other"],"value":{"op":"native","source":"alternative.rs"}},
        {"path":["notes","copy"],"value":{"instrument":"other","pitch":60,"velocity":90,"span":[0,512]}}]}),
    )?;
    assert_eq!(hear(&choice)?, before);
    assert!(route(&choice, json!(["bell", "other"])).is_err());
    assert_eq!(hear(&choice)?, before);
    fs::write(source, "changed")?;
    assert!(hear(&choice).is_err());
    Ok(())
}
