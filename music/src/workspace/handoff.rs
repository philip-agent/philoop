//! Immutable revisions, including unarranged Philoop graphs.
use super::{
    arrange, check_files, object, revision, revision::publish_access, root, staged_file, string,
    view,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

fn keys(a: &Value, b: &Value) -> BTreeSet<String> {
    a.as_object()
        .into_iter()
        .chain(b.as_object())
        .flat_map(|m| m.keys())
        .filter(|k| !crate::score::same(a.get(*k), b.get(*k)))
        .cloned()
        .collect()
}
pub fn diff(a: &Value, b: &Value) -> Value {
    let mut changes = json!({"before":a["id"],"after":b["id"]});
    let x = crate::time::timing_extension(&a["score"]);
    let y = crate::time::timing_extension(&b["score"]);
    for k in ["files", "decision"] {
        changes[k] = json!(keys(&a[k], &b[k]));
    }
    let mut score = keys(&a["score"], &b["score"]);
    score.extend(keys(&x, &y));
    changes["score"] = json!(score);
    for k in [
        "regions",
        "clips",
        "takes",
        "tracks",
        "notes",
        "instruments",
        "effects",
    ] {
        let mut rows = keys(&a["score"][k], &b["score"][k]);
        rows.extend(keys(&x[k], &y[k]));
        changes[k] = json!(rows);
    }
    let (p, q) = (&a["project"], &b["project"]);
    for k in ["nodes", "metadata"] {
        changes[k] = json!(keys(&p[k], &q[k]));
    }
    if x != y {
        let mut metadata = keys(&p["metadata"], &q["metadata"]);
        metadata.insert("arrangement".into());
        changes["metadata"] = json!(metadata);
    }
    let mut graph = keys(p, q);
    graph.remove("nodes");
    graph.remove("metadata");
    changes["graph"] = json!(graph);
    changes
}

pub(super) fn save(path: &Path, r: &Value, shared: bool) -> Result<Value> {
    let parent = if r["op"] == "branch" {
        revision(&path.canonicalize()?, Some(&r["expected"]), false)?
    } else {
        Value::Null
    };
    let dest = if parent.is_null() {
        path.to_owned()
    } else {
        let out = Path::new(string(r, "out")?);
        ensure!(
            root(out)? == root(&path.canonicalize()?)?,
            "branch must be a sibling"
        );
        out.to_owned()
    };
    let mut graph = crate::program::editable_graph(r.get("project").unwrap_or(&parent["project"]))?;
    if let Some(score) = r.get("score") {
        let mut score = score.clone();
        crate::program::normalize_score(&mut score)?;
        graph = arrange(&graph, &score)?;
    }
    crate::arrange::validate(&graph)?;
    let mut pins = parent["files"].clone();
    if let Some(m) = r.get("files") {
        for (name, digest) in object(m)? {
            ensure!(
                pins.get(name).is_none_or(|v| v == digest),
                "changed input {name}"
            );
            pins[name] = digest.clone();
        }
    }
    let files = check_files(&graph, &root(&dest)?, &pins)?;
    publish_access(
        &dest,
        &view(graph, files)?,
        &parent["id"],
        r.get("decision").unwrap_or(&json!({})),
        shared,
    )
}

fn filename(s: &str) -> Result<&str> {
    ensure!(
        Path::new(s).file_name() == Some(s.as_ref())
            && !s.contains(['/', '\\', ':'])
            && !s.eq_ignore_ascii_case("session.json"),
        "expected sibling revision file"
    );
    Ok(s)
}
pub fn open_session(dir: &Path) -> Result<Vec<Value>> {
    let dir = dir.canonicalize()?;
    let index: Value = serde_json::from_slice(&fs::read(dir.join("session.json"))?)?;
    ensure!(
        index["format"] == "philoop.session/1" && index.get("version").is_none(),
        "unsupported index"
    );
    let mut names = BTreeSet::new();
    let mut views = vec![];
    for entry in index["revisions"]
        .as_array()
        .context("expected revisions")?
    {
        ensure!(
            entry.get("format").is_none() && entry.get("version").is_none(),
            "unexpected session entry format"
        );
        let name = filename(string(entry, "project")?)?;
        ensure!(names.insert(name), "duplicate revision");
        let path = dir.join(name).canonicalize()?;
        ensure!(path.parent() == Some(&dir), "revision escapes session");
        views.push(revision(&path, Some(&entry["id"]), false)?);
    }
    ensure!(!views.is_empty(), "empty session");
    Ok(views)
}

pub fn export_session(entries: &[Value], out: &Path) -> Result<Value> {
    export_access(entries, out, false)
}

pub(super) fn export_access(entries: &[Value], out: &Path, shared: bool) -> Result<Value> {
    super::graph::editable(out)?;
    ensure!(!entries.is_empty(), "expected revisions");
    let staging = tempfile::tempdir_in(root(out)?)?;
    let dir = staging.path();
    let mut index = vec![];
    let mut assets = BTreeMap::new();
    for e in entries {
        let path = Path::new(string(e, "path")?).canonicalize()?;
        let name = filename(
            path.file_name()
                .and_then(|s| s.to_str())
                .context("revision name")?,
        )?;
        let v = revision(&path, Some(&e["id"]), false)?;
        for (key, hash) in object(&v["files"])? {
            if let Some(prev) = assets.insert(key.clone(), hash.clone()) {
                ensure!(prev == *hash, "conflicting versions of input {key}");
                continue;
            }
            let dest = dir.join(key);
            fs::create_dir_all(dest.parent().context("asset parent")?)?;
            let base = root(&path)?;
            let src = base.join(key).canonicalize()?;
            ensure!(src.starts_with(base), "input escapes root");
            std::io::copy(&mut fs::File::open(src)?, &mut fs::File::create_new(dest)?)?;
        }
        let saved = publish_access(&dir.join(name), &v, &v["parent"], &v["decision"], shared)?;
        ensure!(saved["id"] == v["id"], "revision changed");
        index.push(json!({"project":name,"id":v["id"]}));
    }
    let manifest = json!({"format":"philoop.session/1","revisions":index});
    let mut file = staged_file(dir, shared)?;
    serde_json::to_writer(&mut file, &manifest)?;
    file.persist_noclobber(dir.join("session.json"))?;
    open_session(dir)?;
    fs::create_dir(out)?;
    for item in fs::read_dir(dir)? {
        let item = item?;
        if item.file_name() != "session.json" {
            fs::rename(item.path(), out.join(item.file_name()))?;
        }
    }
    fs::rename(dir.join("session.json"), out.join("session.json"))?;
    Ok(manifest)
}
