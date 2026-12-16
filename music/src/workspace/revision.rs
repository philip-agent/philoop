//! Seal and verify the editable graph. Declaration-only inspection never reads assets.
use super::{root, string};
use crate::{
    arrange::{arrange, digest, object, rows, validate},
    evidence,
};
use anyhow::{ensure, Context, Result};
use philoop_engine::batch::project as graph;
use serde_json::{json, Value};
use std::{collections::BTreeSet, io::Write, path::Path};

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
    let score = &v["score"];
    for (take, recipe) in rows(&score["playlist"], "recipes")? {
        let output = string(&score["takes"], take)?;
        ensure!(
            valid_hash(&recipe["renderer"]) && valid_hash(&recipe["digest"]),
            "Invalid print identity"
        );
        {
            let hash = &recipe["output_sha256"];
            ensure!(
                valid_hash(hash) && files[output] == *hash,
                "Printed output changed: {take}"
            );
        }
        for (name, pin) in rows(recipe, "inputs")? {
            ensure!(
                valid_hash(pin) && files[name] == *pin,
                "Printed input changed: {name}"
            );
        }
    }
    v["file_names"] = json!(graph::files(&p));
    v["project_sha256"] = if v["timing"].is_null() {
        json!(digest(&p)?)
    } else {
        json!(digest(&json!({"project":p,"timing":v["timing"]}))?)
    };
    v["project"] = p;
    Ok(v)
}
pub(super) fn revision(path: &Path, expected: Option<&Value>, inspect: bool) -> Result<Value> {
    let mut p: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let original = digest(&p)?;
    let r = p["metadata"]["philoop"].clone();
    let sealed = p["format"] == "philoop.revision/1";
    ensure!(
        sealed == p["metadata"].get("philoop").is_some(),
        "missing or misplaced revision seal"
    );
    if sealed {
        let exact = timing(&p)?;
        ensure!(
            r["format"] == "philoop.revision/1"
                && object(&r)?.len() == 6
                && r.get("timing") == Some(&exact),
            "invalid revision or exact beat timing"
        );
        ensure!(
            r["decision"].is_object()
                && (r.get("parent") == Some(&Value::Null) || valid_hash(&r["parent"]))
                && valid_hash(&r["id"]),
            "invalid revision"
        );
        ensure!(
            object(&r["files"])?.values().all(valid_hash)
                && object(&r["files"])?
                    .keys()
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>()
                    == graph::files(&p),
            "incomplete revision pins"
        );
        p["metadata"]["philoop"]
            .as_object_mut()
            .unwrap()
            .remove("id");
        ensure!(
            r["id"] == digest(&p)? && expected.is_none_or(|id| id == &r["id"]),
            "unexpected revision id or revision contents changed"
        );
        p["metadata"].as_object_mut().unwrap().remove("philoop");
        p["format"] = json!("philoop.graph/1");
    } else {
        ensure!(inspect, "expected a sealed Philoop revision");
    }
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
    if !inspect {
        check_files(&p, &root(path)?, &r["files"])?;
    }
    let mut v = view(p, r["files"].clone())?;
    if sealed {
        v["project_sha256"] = json!(original);
    }
    for k in ["id", "parent", "decision"] {
        v[k] = r[k].clone();
    }
    Ok(v)
}
pub(super) fn publish(path: &Path, v: &Value, parent: &Value, decision: &Value) -> Result<Value> {
    publish_access(path, v, parent, decision, false)
}
pub(super) fn publish_access(
    path: &Path,
    v: &Value,
    parent: &Value,
    decision: &Value,
    shared: bool,
) -> Result<Value> {
    graph::editable(path)?;
    ensure!(decision.is_object(), "decision must be an object");
    let mut p = v["project"].clone();
    ensure!(
        p.get("metadata").is_none_or(Value::is_object) && p["metadata"].get("philoop").is_none(),
        "expected editable project"
    );
    p["format"] = json!("philoop.revision/1");
    p["metadata"]["philoop"] = json!({"format":"philoop.revision/1","parent":parent,"decision":decision,"files":v["files"],"timing":timing(&p)?});
    p["metadata"]["philoop"]["id"] = json!(digest(&p)?);
    let mut file = super::staged_file(&root(path)?, shared)?;
    serde_json::to_writer(&mut file, &p)?;
    file.flush()?;
    let verified = revision(file.path(), Some(&p["metadata"]["philoop"]["id"]), false)?;
    file.persist_noclobber(path)?;
    Ok(verified)
}
