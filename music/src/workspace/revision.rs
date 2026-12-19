//! Verify the editable graph and pinned workspace files.
use super::string;
use crate::{
    arrange::{arrange, digest, object, rows, validate},
    evidence,
};
use anyhow::{ensure, Context, Result};
use philoop_engine::batch::project as graph;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

pub(crate) fn valid_hash(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

pub(super) fn check_files(p: &Value, root: &Path, pins: &Value) -> Result<Value> {
    let mut active = json!({});
    for name in graph::files(p) {
        let expected = pins[name]
            .as_str()
            .with_context(|| format!("missing pin for {name}"))?;
        ensure!(
            evidence::verify(None, root, name, expected, &mut [0; 65536])?,
            "workspace input changed: {name}"
        );
        active[name] = json!(expected);
    }
    for (_, n) in rows(p, "nodes")? {
        if n["op"] == "plugin" {
            let path = Path::new(string(n, "path")?);
            ensure!(
                path.is_absolute()
                    && path.is_file()
                    && n["binary_sha256"] == philoop_engine::batch::sha(path)?,
                "plugin missing pin or changed"
            );
        }
    }
    Ok(active)
}

fn timing(p: &Value) -> Result<Value> {
    let extra = crate::time::timing_extension(&p["metadata"]["arrangement"]["score"]);
    Ok(if extra.is_null() {
        Value::Null
    } else {
        json!(digest(&extra)?)
    })
}

pub(super) fn view(p: Value, files: Value) -> Result<Value> {
    let mut identities = BTreeSet::new();
    let mut external_nodes = vec![];
    for (id, n) in rows(&p, "nodes")? {
        if n["op"] == "processor" {
            identities.insert(string(n, "identity")?);
        }
        if matches!(n["op"].as_str(), Some("native" | "plugin")) {
            external_nodes.push(id);
        }
    }
    let timing = timing(&p)?;
    let mut review = json!({"project":p,"files":files});
    if !timing.is_null() {
        review["timing"] = timing.clone();
    }
    let mut v = json!({"rate":p["rate"],"frames":p["frames"],"score":p["metadata"]["arrangement"].get("score").cloned().unwrap_or(json!({})),
    "authorizations":identities,"external_nodes":external_nodes,"digest":digest(&review)?,"files":files,"timing":timing});
    v["file_names"] = json!(graph::files(&p));
    v["project_sha256"] = if v["timing"].is_null() {
        json!(digest(&p)?)
    } else {
        json!(digest(&json!({"project":p,"timing":v["timing"]}))?)
    };
    v["project"] = p;
    Ok(v)
}

/// Validate the base `philoop.graph/1` JSON and its initial file pins stored
/// inside a workspace database.
pub(super) fn base_view(raw_project: &str, raw_files: &str) -> Result<Value> {
    let p: Value = serde_json::from_str(raw_project)?;
    let files: Value = serde_json::from_str(raw_files)?;
    ensure!(
        p["format"] == "philoop.graph/1"
            && p.get("metadata").is_none_or(Value::is_object)
            && p["metadata"].get("philoop").is_none(),
        "expected editable base graph"
    );
    ensure!(
        object(&files)?.values().all(valid_hash)
            && object(&files)?
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
                == graph::files(&p),
        "incomplete base file pins"
    );
    validate(&p)?;
    if let Some(a) = p["metadata"].get("arrangement") {
        ensure!(
            digest(&arrange(&p, &a["score"])?)? == digest(&p)?,
            "score differs from compiled nodes"
        );
    } else {
        ensure!(
            !object(&p["nodes"])?
                .values()
                .any(|n| matches!(n["op"].as_str(), Some("processor" | "native" | "stock"))),
            "processor requires arrangement"
        );
    }
    view(p, files)
}
