//! Channel constraints for native admission and live clip rerouting.
use super::string;
use crate::arrange::{names, object, rows};
use anyhow::{Context, Result};
use philoop_engine::{batch::project as graph, Wave};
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
/// Input width for a new final insert, before the stereo stem. Use the
/// compiled sources so sampler hits and clips outside the playhead count too.
pub fn insert_channels(
    view: &Value,
    track: &str,
    mut sample_channels: impl FnMut(&str) -> usize,
) -> Result<usize> {
    let score = &view["score"];
    let last = names(&score["tracks"][track], "effects")?
        .map(|id| &score["effects"][id])
        .filter(|fx| fx["op"] != "mix")
        .last();
    if let Some(fx) = last {
        return Ok(width(fx));
    }
    let nodes = &view["project"]["nodes"];
    let source = &nodes[format!("score/source/{track}")];
    Ok(rows(source, "inputs")?
        .filter_map(|(_, id)| id.as_str())
        .map(|id| {
            let n = &nodes[id];
            if n["op"] == "sample" {
                n["files"]["audio"].as_str().map_or(0, &mut sample_channels)
            } else {
                width(n)
            }
        })
        .max()
        .unwrap_or(2))
}
fn layout(v: &Value, root: &Path) -> Result<Value> {
    let s = &v["score"];
    let mut result = json!({"tracks":{},"takes":{}});
    if s.get("tracks").is_none() {
        return Ok(result);
    }
    let playlist = s.get("playlist").is_some();
    let mut headers = BTreeMap::new();
    let mut channels = |name: &str| {
        *headers.entry(name.to_string()).or_insert_with(|| {
            Wave::open(&root.join(name))
                .ok()
                .filter(|w| !playlist || w.frames > 0)
                .map_or(0, |w| w.channels)
        })
    };
    let mut widths = BTreeSet::from([0, 1, 2]);
    for (id, name) in rows(s, "takes")? {
        let w = channels(name.as_str().context("take path")?);
        // A pinned file can also be source code. Validate even idle takes
        // before a subsequent pad or clip edit can activate them.
        anyhow::ensure!(
            !playlist || matches!(w, 1 | 2),
            "Playlist take {id} needs a readable, nonempty mono or stereo WAV"
        );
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

/// Printed WAVs mask the widths of the original sources. Check the same
/// restoration that the editor would perform, including expanded pad hits.
/// Tracks feed independent insert chains, so one pass checks all of them.
pub(super) fn checked(
    v: &Value,
    root: &Path,
    registry: Option<&crate::Registry>,
) -> Result<crate::score::Score> {
    use crate::{playlist::Playlist, score::Score};
    let mut data = v.clone();
    import(&mut data, root)?;
    let score = Score::load(data)?;
    score.validate_layout()?;
    if v["score"]["playlist"]["renders"]
        .as_object()
        .is_some_and(|r| !r.is_empty())
    {
        let mut list = Playlist::read(&v["score"])?;
        let mut restored = v.clone();
        while let Some(track) = list.renders.keys().next().cloned() {
            super::apply(&mut restored["score"], &list.restore(&track)?)?;
        }
        restored["score"]["playlist"] = serde_json::to_value(list)?;
        import(&mut restored, root)?;
        let original = Score::load(restored)?;
        original
            .validate_layout()
            .context("Cannot restore live playback after this edit")?;
        if let Some(registry) = registry {
            super::playback::prepare(&original, root, registry.clone())
                .context("Cannot restore live playback after this edit")?;
        }
    }
    Ok(score)
}
