//! Range audition over verified views. Keep raw stems separate from fader settings.
use super::{
    apply_edits, check_files, exact, object, playback::listen_route, project_score, read, root,
    string, view, Registry,
};
use crate::{arrange::digest, score::Score, span};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};
use tempfile::NamedTempFile;

/// A requested range can reach past the end of the song into its tail.
/// The requested range, if the request names one.
pub(super) fn range(v: &Value, r: &Value) -> Result<Option<[u64; 2]>> {
    ["start", "stop", "region"]
        .iter()
        .any(|k| r.get(*k).is_some())
        .then(|| interval(v, r))
        .transpose()
}
pub(super) fn interval(v: &Value, r: &Value) -> Result<[u64; 2]> {
    let frames = v["frames"].as_u64().context("frames")?;
    let rate = v["rate"].as_u64().context("rate")?.try_into()?;
    let bounds = json!([
        r.get("start").unwrap_or(&json!(0)),
        r.get("stop").unwrap_or(&json!(frames))
    ]);
    span(
        &v["score"],
        rate,
        crate::length::horizon(rate),
        r.get("region").unwrap_or(&bounds),
    )
}
fn tracks(v: &Value) -> Result<Value> {
    let mut controls = json!({});
    let t = object(&v["score"]["tracks"])?;
    for id in t.keys().map(String::as_str).chain(["backing"]) {
        let mut row = json!({"gain":1,"pan":0,"mute":false,"solo":false});
        for (key, val) in row.as_object_mut().unwrap() {
            if let Some(x) = v["score"]["tracks"][id].get(key) {
                *val = x.clone();
            }
        }
        controls[id] = row;
    }
    Ok(controls)
}

fn signature(v: &Value) -> Result<String> {
    let mut p = v["project"].clone();
    p["nodes"]
        .as_object_mut()
        .context("nodes")?
        .retain(|id, _| !id.starts_with("score/track/"));
    p.as_object_mut().unwrap().remove("metadata");
    digest(&json!([p, v["files"]]))
}

/// Mix a bank of pre-fader stems as a song without buses or sends does:
/// each track's stem at its fader, summed pairwise. Like FL Studio's
/// Master, `backing` adds its own stem to that sum and its fader scales the
/// whole mix.
pub fn mix_graph(controls: &Value) -> Result<Value> {
    mix_graph_with(controls, crate::mixer::PanLaw::Triangular)
}

fn score_pan_law(score: &Value) -> crate::mixer::PanLaw {
    if score.get("playlist").is_some() {
        score["playlist"]
            .get("pan_law")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or(crate::mixer::PanLaw::Circular)
    } else {
        crate::mixer::PanLaw::Triangular
    }
}

fn mix_graph_with(controls: &Value, pan_law: crate::mixer::PanLaw) -> Result<Value> {
    let c: BTreeMap<_, _> = object(controls)?.iter().collect();
    ensure!(
        !c.is_empty() && c.len() <= 128,
        "expected 1..128 stereo stems"
    );
    let mut score = Score::load(
        json!({"score":{"tracks":controls},"rate":48000,"frames":1,"layout":{"tracks":{}},"output":"score/mix"}),
    )?;
    score.pan_law = pan_law;
    let mut nodes = json!({});
    let mut outputs = vec![];
    for channel in 0..2 {
        let mut parts = vec![];
        let mut master = None;
        for (i, (id, row)) in c.iter().enumerate() {
            score.validate("tracks", id)?;
            ensure!(
                object(row)?.len() == 4
                    && ["gain", "pan", "mute", "solo"]
                        .iter()
                        .all(|k| row.get(*k).is_some()),
                "expected four fader controls"
            );
            let slot = 2 * i + channel;
            let src = format!("s{slot}");
            let gain = format!("g{slot}");
            nodes[&src] = json!({"op":"backing","channel":slot});
            nodes[&gain] = json!({"op":"control","value":score.levels(id)[channel]});
            if *id == "backing" {
                master = Some((slot, src, gain));
                continue;
            }
            let key = format!("v{slot}");
            nodes[&key] = json!({"op":"mul","a":src,"b":gain});
            parts.push(key);
        }
        let add = |a: String, b: String, nodes: &mut Value| {
            let key = format!("sum{}", nodes.as_object().unwrap().len());
            nodes[&key] = json!({"op":"add","a":a,"b":b});
            key
        };
        while parts.len() > 1 {
            let mut next = vec![];
            for pair in parts.chunks(2) {
                next.push(match pair {
                    [a, b] => add(a.clone(), b.clone(), &mut nodes),
                    _ => pair[0].clone(),
                });
            }
            parts = next;
        }
        outputs.push(match master {
            Some((slot, src, gain)) => {
                let total = match parts.pop() {
                    Some(inserts) => add(inserts, src, &mut nodes),
                    None => src,
                };
                let key = format!("v{slot}");
                nodes[&key] = json!({"op":"mul","a":total,"b":gain});
                key
            }
            None => parts.remove(0),
        });
    }
    Ok(json!({"nodes":nodes,"outputs":outputs}))
}

fn native(
    path: &Path,
    v: &Value,
    [start, stop]: [u64; 2],
    target: &str,
    registry: Registry,
) -> Result<Vec<[f32; 2]>> {
    let stem = route(v, target)?;
    let mut result = vec![];
    listen_route(path, v, registry, stop, stem, false, |at, block| {
        result
            .extend_from_slice(&block[start.saturating_sub(at).min(block.len() as u64) as usize..]);
        Ok(())
    })?;
    Ok(result)
}

pub(super) fn route<'a>(v: &Value, target: &'a str) -> Result<Option<(&'a str, bool)>> {
    Ok(
        if target != v["project"]["output"].as_str().context("output")? {
            let (track, pre) = if let Some(t) = target.strip_prefix("score/stem/") {
                (t, true)
            } else {
                (
                    target
                        .strip_prefix("score/track/")
                        .context("expected mix, stem or track")?,
                    false,
                )
            };
            ensure!(
                track == "backing" || v["score"]["tracks"].get(track).is_some(),
                "Unknown track"
            );
            Some((track, pre))
        } else {
            None
        },
    )
}

// Stage exact bytes to close the interval between revision verification and
// the independent Batch engine reading a file.
fn offline(path: &Path, v: &Value, r: &Value, range: Option<[u64; 2]>) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    let base = root(path)?;
    for (name, hash) in object(&v["files"])? {
        let source = base.join(name).canonicalize()?;
        ensure!(source.starts_with(&base), "input outside revision");
        let to = dir.path().join(name);
        fs::create_dir_all(to.parent().context("asset parent")?)?;
        std::io::copy(
            &mut fs::File::open(source)?,
            &mut fs::File::create_new(&to)?,
        )?;
        ensure!(*hash == philoop_engine::batch::sha(&to)?, "changed input");
    }
    let exe = philoop_engine::batch::sha(&std::env::current_exe()?)?;
    let mut job = json!({"action":"host_render","project":v["project"],"root":dir.path(),
        "environment":{"runtime":exe,"mix":{"backend":"rust"}}});
    for k in ["store", "base", "fresh", "targets", "retain"] {
        if let Some(x) = r.get(k) {
            job[k] = x.clone();
        }
    }
    let Some([start, stop]) = range else {
        string(r, "store")?;
        return philoop_engine::batch::jobs::render(&job);
    };
    job["action"] = json!("host_preview");
    job["start"] = json!(start);
    job["stop"] = json!(stop);
    let mut targets = json!({});
    let answer = philoop_engine::batch::run(job, &mut |clip| {
        let name = string(clip, "name")?;
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("audio.wav");
        philoop_engine::batch::export_clip(clip, &file, false)?;
        let mut wav = hound::WavReader::open(file)?;
        let w = wav.spec().channels as usize;
        let data = wav.samples::<f32>().collect::<Result<Vec<_>, _>>()?;
        targets[name] = json!(data.chunks_exact(w).collect::<Vec<_>>());
        Ok(())
    })?;
    Ok(
        json!({"targets":targets,"target":r["targets"].get(0).unwrap_or(&v["project"]["output"]),"manifest":answer["manifest"],"rate":v["rate"],"start":start,"stop":stop,"digest":v["digest"]}),
    )
}

/// Keep only the nodes reachable from the requested targets, rejecting
/// native session-only processors.
fn playable_graph(project: &Value, request: &Value) -> Result<Value> {
    let mut roots = if request.get("targets").is_some() {
        crate::arrange::names(request, "targets")?.collect::<Vec<_>>()
    } else {
        vec![project["output"].as_str().context("output")?]
    };
    let first = *roots.first().context("expected at least one target")?;
    let mut reachable = std::collections::BTreeSet::new();
    let nodes = object(&project["nodes"])?;
    while let Some(name) = roots.pop() {
        if reachable.insert(name) {
            let node = nodes
                .get(name)
                .with_context(|| format!("unknown target {name}"))?;
            roots.extend(philoop_engine::batch::project::parents(node));
        }
    }
    let mut result = project.clone();
    result["nodes"]
        .as_object_mut()
        .unwrap()
        .retain(|id, _| reachable.contains(id.as_str()));
    if !reachable.contains(project["output"].as_str().context("output")?) {
        result["output"] = json!(first);
    }
    for name in reachable {
        ensure!(
            nodes[name]["op"] != "native",
            "{name} requires the native session"
        );
    }
    // An independent playback graph is not itself an editable revision.
    if let Some(meta) = result["metadata"].as_object_mut() {
        meta.remove("arrangement");
    }
    Ok(result)
}

pub(super) fn request(path: &Path, r: &Value, registry: Registry) -> Result<Value> {
    let path = &path.canonicalize()?;
    let mut v = read(path, 0)?.0;
    exact(&v, r)?;
    if let Some(edits) = r.get("edits") {
        let score = apply_edits(&v["score"], edits.as_array().context("edits")?)?;
        let p = project_score(&v, &score)?;
        let dir = root(path)?;
        let files = check_files(&p, &dir, &v["files"])?;
        super::revision::check_pact_edits(&v["score"], &score, &dir, &files)?;
        v = view(p, files)?;
    }
    let op = string(r, "op")?;
    let batch = r.get("store").is_some();
    if batch || op == "play_graph" {
        ensure!(
            matches!(op, "render" | "preview" | "play_graph"),
            "store is for Batch preview/render only"
        );
        let graph = playable_graph(&v["project"], r)?;
        if op == "play_graph" {
            return Ok(json!({"project":graph}));
        }
        v["project"] = graph;
    }
    if op == "render" {
        if batch {
            ensure!(
                ["start", "stop", "region"]
                    .iter()
                    .all(|k| r.get(*k).is_none()),
                "Batch render requires the whole project, use preview for ranges"
            );
            return offline(path, &v, r, None);
        }
        let target = match r.get("targets") {
            Some(ids) => ids
                .as_array()
                .filter(|ids| ids.len() == 1)
                .and_then(|ids| ids[0].as_str())
                .context("One WAV requires exactly one target")?,
            None => string(&v["project"], "output")?,
        };
        let out = Path::new(string(r, "out")?);
        // The whole song or a range keeps, cuts or wraps its tail.
        return super::playback::export(
            path,
            &v,
            out,
            registry,
            Some(target),
            range(&v, r)?,
            crate::length::Tail::parse(r.get("tail"))?,
        );
    }
    let [a, b] = interval(&v, r)?;
    if op == "mix_route" || op == "mix_sync" {
        let bank = &r["bank"];
        ensure!(
            bank["signature"] == signature(&v)?,
            "reprepare bank after source changes"
        );
        if op == "mix_sync" {
            let c = tracks(&v)?;
            return Ok(
                json!({"controls":c,"graph":mix_graph_with(&c, score_pan_law(&v["score"]))?}),
            );
        }
        let start = bank["start"].as_u64().context("bank start")?;
        let stop = bank["stop"].as_u64().context("bank stop")?;
        let visits = r["visits"]
            .as_array()
            .filter(|l| (1..=65536).contains(&l.len()))
            .context("visits")?;
        let mut route = vec![];
        for visit in visits {
            let [x, y] = interval(&v, &json!({"region":visit}))?;
            ensure!(x >= start && y <= stop, "outside bank");
            route.push([x - start, y - start]);
        }
        return Ok(json!(route));
    }
    if op == "prepare_mix" {
        ensure!(
            v["project"]["output"] == "score/mix",
            "custom master requires offline preview"
        );
        // A bank holds pre-fader stems. Master's effects act on their sum.
        ensure!(
            v["score"]["tracks"]["backing"]["effects"]
                .as_array()
                .is_none_or(Vec::is_empty),
            "Master's effects act on the whole mix. Use preview or export instead of a bank."
        );
        // Each stem plays straight into Master's sum.
        ensure!(
            !crate::mixer::routed(&v["score"]),
            "Buses and sends mix tracks into each other. Use preview or export instead of a bank."
        );
        let c = tracks(&v)?;
        let graph = mix_graph_with(&c, score_pan_law(&v["score"]))?;
        let out = Path::new(string(r, "out")?);
        let mut file = NamedTempFile::new_in(root(out)?)?;
        let channels = object(&c)?.len() * 2;
        ensure!(
            b - a <= (u32::MAX as u64 - 128) / (4 * channels as u64),
            "bank too long"
        );
        let mut wav = hound::WavWriter::new(
            std::io::BufWriter::new(file.as_file_mut()),
            hound::WavSpec {
                channels: channels as u16,
                sample_rate: v["rate"].as_u64().context("rate")?.try_into()?,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        // Stream one warmed stereo stem at a time. A single temporary file
        // keeps the transpose bounded even at the 256-channel RIFF limit.
        use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
        let mut spool = tempfile::tempfile_in(root(out)?)?;
        let mut writer = BufWriter::new(&mut spool);
        for id in object(&c)?
            .keys()
            .collect::<std::collections::BTreeSet<_>>()
        {
            listen_route(
                path,
                &v,
                registry.clone(),
                b,
                Some((id, true)),
                true,
                |at, block| {
                    let skip = a.saturating_sub(at).min(block.len() as u64) as usize;
                    for sample in block[skip..].iter().flatten() {
                        writer.write_all(&sample.to_le_bytes())?;
                    }
                    Ok(())
                },
            )?;
        }
        writer.flush()?;
        drop(writer);
        let frames = b - a;
        const BLOCK: usize = 1024;
        let mut block = vec![0f32; BLOCK * channels];
        let mut pair = [0u8; BLOCK * 8];
        for start in (0..frames).step_by(BLOCK) {
            let n = (frames - start).min(BLOCK as u64) as usize;
            for i in 0..channels / 2 {
                spool.seek(SeekFrom::Start((i as u64 * frames + start) * 8))?;
                spool.read_exact(&mut pair[..n * 8])?;
                for (row, samples) in block
                    .chunks_exact_mut(channels)
                    .zip(pair[..n * 8].as_chunks::<8>().0)
                {
                    row[i * 2] = f32::from_le_bytes(samples[..4].try_into()?);
                    row[i * 2 + 1] = f32::from_le_bytes(samples[4..].try_into()?);
                }
            }
            for sample in &block[..n * channels] {
                wav.write_sample(*sample)?;
            }
        }
        wav.finalize()?;
        let sha = philoop_engine::batch::sha(file.path())?;
        let signature = signature(&v)?;
        file.persist_noclobber(out)?;
        return Ok(
            json!({"path":out,"sha256":sha,"signature":signature,"controls":c,"graph":graph,"start":a,"stop":b,"rate":v["rate"]}),
        );
    }
    ensure!(b - a <= 1_000_000, "preview limit 1000000 frames");
    if batch {
        return offline(path, &v, r, Some([a, b]));
    }
    let default = json!([v["project"]["output"]]);
    let mut targets = BTreeMap::new();
    for name in r
        .get("targets")
        .unwrap_or(&default)
        .as_array()
        .filter(|l| !l.is_empty())
        .context("targets")?
    {
        let id = name.as_str().context("target")?;
        targets.insert(id, native(path, &v, [a, b], id, registry.clone())?);
    }
    Ok(
        json!({"targets":targets,"target":r["targets"].get(0).unwrap_or(&v["project"]["output"]),"rate":v["rate"],"start":a,"stop":b,"digest":v["digest"]}),
    )
}
