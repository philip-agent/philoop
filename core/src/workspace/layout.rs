//! Channel constraints for native admission and live clip rerouting.
use super::string;
use crate::arrange::{names, object, rows};
use airlathe_core::{batch::project as graph, Wave};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
fn width(n: &Value) -> usize {
    match n["op"].as_str() {
        Some("processor" | "stock") => 2,
        Some("patch") => n["graph"]["outputs"].as_array().map_or(0, Vec::len),
        Some("native") => n["capabilities"]["channels"].as_u64().unwrap_or(0) as usize,
        _ => 0,
    }
}
fn layout(v: &Value, root: &Path) -> Result<Value> {
    let s = &v["score"];
    let mut result = json!({"tracks":{},"takes":{}});
    if s.get("tracks").is_none() {
        return Ok(result);
    }
    let mut headers = BTreeMap::new();
    let mut channels = |name: &str| {
        *headers
            .entry(name.to_string())
            .or_insert_with(|| Wave::open(&root.join(name)).map_or(0, |w| w.channels))
    };
    let mut widths = BTreeSet::from([0, 1, 2]);
    for (id, name) in rows(s, "takes")? {
        let w = channels(name.as_str().context("take path")?);
        widths.insert(w);
        result["takes"][id] = json!(w);
    }
    let mut source = |n: &Value| {
        if n["op"] == "sample" {
            channels(n["files"]["audio"].as_str().unwrap_or(""))
        } else {
            width(n)
        }
    };
    for id in std::iter::once("backing").chain(object(&s["tracks"])?.keys().map(String::as_str)) {
        let t = &s["tracks"][id];
        let mut fixed = names(t, "instruments")?
            .map(|k| source(&s["instruments"][k]))
            .collect::<Vec<_>>();
        if id == "backing" {
            fixed.push(source(&v["backing"]));
        }
        let mut errors = json!({});
        'next: for &w in widths.iter().chain(&fixed) {
            let mut current = w;
            for k in names(t, "effects")? {
                let fx = &s["effects"][k];
                if fx["op"] == "mix" {
                    continue;
                }
                if fx["op"] == "patch" {
                    for g in std::iter::once(&fx["graph"]).chain(
                        fx["edits"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|x| x.get("graph")),
                    ) {
                        for (_, n) in rows(g, "nodes")? {
                            if n["op"] == "backing"
                                || n["op"] == "input"
                                    && current != 0
                                    && n["channel"].as_u64().is_some_and(|c| c >= current as u64)
                            {
                                errors[w.to_string()]=json!(format!("score/effect/{k}: invalid graph input channel {} on track {id} with {current} input channel(s)",n["channel"]));
                                continue 'next;
                            }
                        }
                    }
                }
                current = width(fx);
            }
            if current > 2 {
                errors[w.to_string()] = json!(format!(
                    "score/stem/{id}: mix expects matched channels or mono"
                ));
            }
        }
        result["tracks"][id] = json!({"fixed":fixed,"errors":errors});
    }
    Ok(result)
}
pub(super) fn import(v: &mut Value, root: &Path) -> Result<()> {
    let p = &v["project"];
    let output = string(p, "output")?;
    let backing = p["metadata"]["arrangement"]["backing"]
        .as_str()
        .unwrap_or(output);
    let mut clips = json!({});
    for key in std::iter::once(output).chain(
        rows(p, "nodes")?
            .filter(|(k, _)| !k.starts_with("score/"))
            .flat_map(|(_, n)| graph::parents(n)),
    ) {
        if let Some(k) = key.strip_prefix("score/clip/") {
            clips[k] = json!(true);
        }
    }
    let node = p["nodes"][backing].clone();
    v["output"] = json!(output);
    v["backing"] = node;
    v["clip_inputs"] = clips;
    v["layout"] = layout(v, root)?;
    Ok(())
}
