use anyhow::Result;
use philoop_music::{project, project_with_registry, render, Effect, Processor, Registry, Voice};
use serde_json::{json, Value};
use std::{fs, sync::Arc};

/// A caller-supplied test instrument. Each note holds its velocity as a level.
struct Bell;
struct Held(f32);
impl Voice for Held {
    fn sample(&self, _: u64) -> [f32; 2] {
        [self.0; 2]
    }
}
impl Processor for Bell {
    fn voice(
        &self,
        _: &Value,
        _: &str,
        note: &Value,
        _: [u64; 2],
        _: u32,
        _: u64,
    ) -> Result<(Arc<dyn Voice>, u64)> {
        let velocity = note["velocity"].as_f64().unwrap_or_default();
        Ok((Arc::new(Held(velocity as f32 / 127.)), 0))
    }
    fn effect(&self, _: &Value, _: u32, _: u64) -> Result<Option<Box<dyn Effect>>> {
        Ok(None)
    }
}

#[test]
fn disconnected_choices_stay_editable_and_require_approval_when_routed() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.sqlite");
    let bell = d.path().join("bell.rs");
    fs::write(&bell, "caller-supplied test bell")?;
    let digest = philoop_engine::batch::sha(&bell)?;
    let mut registry = Registry::default();
    registry.register(&digest, Arc::new(Bell));
    let v = project(
        &db,
        json!({"op":"create","files":{"bell.rs":digest},"score":{"tracks":{"keys":{"instruments":["bell"]}},"instruments":{"bell":{"op":"native","source":"bell.rs"}},"notes":{"n":{"instrument":"bell","pitch":64,"velocity":100,"span":[0,512]}}}}),
    )?;
    let hear = |v: &Value| render(&db, v["token"].as_str().unwrap(), 0, 4096, registry.clone());
    let before = hear(&v)?;
    assert!(before.iter().any(|x| x[0] != 0.));
    let route = |v: &Value, ids: Value| {
        project_with_registry(
            &db,
            json!({"op":"edit","actor":"writer","expected":v["token"],
        "playable":true,"edits":[{"path":["tracks","keys","instruments"],"value":ids}]}),
            registry.clone(),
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
    let choice = project_with_registry(
        &db,
        json!({"op":"edit","actor":"writer","expected":active["token"],"playable":true,
        "files":{"alternative.rs":philoop_engine::batch::sha(&source)?},"edits":[
        {"path":["instruments","other"],"value":{"op":"native","source":"alternative.rs"}},
        {"path":["notes","copy"],"value":{"instrument":"other","pitch":60,"velocity":90,"span":[0,512]}}]}),
        registry.clone(),
    )?;
    assert_eq!(hear(&choice)?, before);
    let unapproved = route(&choice, json!(["bell", "other"])).unwrap_err();
    assert!(
        format!("{unapproved:#}").contains("no native processor registered"),
        "{unapproved:#}"
    );
    assert_eq!(hear(&choice)?, before);
    fs::write(source, "changed")?;
    assert!(hear(&choice).is_err());
    Ok(())
}
