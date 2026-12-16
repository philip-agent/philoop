//! Compile the editable score to the v1 graph, including unreachable alternatives.
use crate::{score::Score, time::Clock};
use anyhow::{ensure, Context, Result};
use philoop_engine::batch::project;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub fn span(score: &Value, rate: u32, frames: u64, interval: &Value) -> Result<[u64; 2]> {
    Clock::new(rate, frames, score)?.span(score, interval)
}
pub fn beat_frame(score: &Value, rate: u32, beat: &Value) -> Result<u64> {
    Clock::new(rate, u64::MAX, score)?.position(&json!({"beat":beat}))
}

pub(crate) use philoop_engine::batch::digest;
pub(crate) fn object(v: &Value) -> Result<&Map<String, Value>> {
    v.as_object()
        .filter(|m| m.keys().all(|k| !k.is_empty()))
        .context("expected object with nonempty keys")
}
pub(crate) fn rows<'a>(
    v: &'a Value,
    key: &str,
) -> Result<impl Iterator<Item = (&'a String, &'a Value)>> {
    Ok(v.get(key).map(object).transpose()?.into_iter().flatten())
}
pub(crate) fn names<'a>(v: &'a Value, key: &str) -> Result<impl Iterator<Item = &'a str>> {
    let list = v
        .get(key)
        .map(|x| x.as_array().context("expected ID list"))
        .transpose()?;
    let ids = list
        .into_iter()
        .flatten()
        .map(|x| x.as_str().context("expected string ID"))
        .collect::<Result<Vec<_>>>()?;
    Ok(ids.into_iter())
}
fn silence() -> Value {
    json!({"op":"patch","graph":{"nodes":{"z":{"op":"control","value":0}},"outputs":["z","z"]}})
}
pub(crate) fn validate(graph: &Value) -> Result<()> {
    for (_, node) in rows(graph, "nodes")? {
        ensure!(
            matches!(
                node["op"].as_str(),
                Some("sample" | "mix" | "patch" | "plugin" | "processor" | "stock" | "native")
            ),
            "unsupported graph operation {}",
            node["op"]
        );
    }
    let target = graph["output"].as_str().context("output")?.to_string();
    // Validate topology with Philoop v1 port equivalents. This projection is
    // never executed. Processor bodies are checked during score compilation.
    if object(&graph["nodes"])?
        .values()
        .any(|n| matches!(n["op"].as_str(), Some("processor" | "native" | "stock")))
    {
        let mut topology = graph.clone();
        for (id, n) in topology["nodes"].as_object_mut().unwrap() {
            if matches!(n["op"].as_str(), Some("processor" | "native" | "stock")) {
                ensure!(
                    id.starts_with("score/instrument/") || id.starts_with("score/effect/"),
                    "processor outside arrangement"
                );
                *n = if n.get("inputs").is_some() {
                    json!({"op":"mix","inputs":n["inputs"]})
                } else {
                    silence()
                };
            }
        }
        project::validate(&topology, &[target])?;
    } else {
        project::validate(graph, &[target])?;
    }
    Ok(())
}
pub fn arrange(graph: &Value, raw: &Value) -> Result<Value> {
    validate(graph)?;
    let mut graph = graph.clone();
    if graph.get("metadata").is_none() {
        graph["metadata"] = json!({});
    }
    let meta = graph["metadata"]
        .as_object()
        .context("expected object metadata")?;
    ensure!(
        !meta.contains_key("philoop"),
        "open the sealed revision first"
    );
    let prior = meta.get("arrangement");
    let old = Value::Object(
        object(&graph["nodes"])?
            .iter()
            .filter(|(k, _)| k.starts_with("score/"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    );
    let backing = if let Some(prev) = prior {
        ensure!(
            object(prev)?.len() == 3
                && prev.get("score").is_some()
                && old.get("score/mix").is_some()
                && prev["digest"] == digest(&old)?,
            "score/ nodes were edited or arrangement metadata conflicts"
        );
        prev["backing"].as_str().context("backing")?.to_owned()
    } else {
        ensure!(object(&old)?.is_empty(), "reserved score/ namespace");
        let id = graph["output"].as_str().unwrap().to_owned();
        graph["output"] = json!("score/mix");
        id
    };
    ensure!(
        !backing.starts_with("score/") && graph["nodes"].get(&backing).is_some(),
        "invalid backing"
    );
    let tracks = raw.get("tracks").is_some();
    for key in object(raw)?.keys() {
        ensure!(
            matches!(
                key.as_str(),
                "tempo" | "regions" | "takes" | "clips" | "backing_gain"
            ) || tracks
                && matches!(
                    key.as_str(),
                    "tracks" | "notes" | "instruments" | "effects" | "playlist"
                ),
            "unknown score field {key}"
        );
    }
    let score = Score::load(
        json!({"rate":graph["rate"],"frames":graph["frames"],"score":raw,"output":graph["output"],"layout":{"tracks":{}}}),
    )?;
    let authored = raw;
    let raw = &score.raw;
    for (_, v) in rows(raw, "regions")? {
        ensure!(v.is_array(), "expected region pair");
        score.span(v)?;
    }
    let mut nodes = json!({});
    for (id, path) in rows(raw, "takes")? {
        nodes[format!("score/take/{id}")] = json!({"op":"sample","files":{"audio":path}});
    }
    let mut sources = BTreeMap::from([("backing", json!({"backing":backing}))]);
    for id in score.track_ids() {
        sources.entry(id).or_insert(json!({}));
    }
    for (id, v) in rows(raw, "clips")? {
        score.validate("clips", id)?;
        let [a, b] = score.span(&v["span"])?;
        let gain = v.get("gain").cloned().unwrap_or(json!(1));
        let left = v["fade_in"].as_u64().unwrap_or(0);
        let right = v["fade_out"].as_u64().unwrap_or(0);
        let mut points = if left > 0 {
            vec![json!([a, 0]), json!([a + left - 1, gain])]
        } else {
            vec![json!([a, gain])]
        };
        if right > 0 {
            if b - right > points.last().unwrap()[0].as_u64().unwrap() {
                points.push(json!([b - right, gain]))
            }
            points.push(json!([b - 1, 0]));
        } else if b < score.frames {
            if left > 0 && b > a + left {
                points.push(json!([b - 1, gain]))
            }
            points.push(json!([b, 0]));
        }
        let key = format!("score/clip/{id}");
        nodes[&key] = json!({"op":"sample","files":{"audio":raw["takes"][v["take"].as_str().unwrap()]},
        "params":{"start":a,"offset":v.get("offset").unwrap_or(&json!(0)),"speed":v.get("speed").unwrap_or(&json!(1))},
        "automation":{"gain":{"mode":if left+right>0 {"linear"}else{"step"},"points":points}}});
        // The mix bank hashes the generated pre-fader graph. Keep the
        // public clip output stereo, including when a pad uses mono media.
        if let Some(pan) = v["pan"].as_f64().filter(|p| *p != 0.) {
            let sample = format!("score/sample/{id}");
            let stereo = format!("score/stereo/{id}");
            let input = nodes[&key].take();
            nodes[&sample] = input;
            nodes[&stereo] =
                json!({"op":"mix","inputs":{"sample":sample,"silence":"score/silence"}});
            nodes[&key] = json!({"op":"patch","inputs":{"input":stereo},"graph":{"nodes":{
                "L":{"op":"input","channel":0},"R":{"op":"input","channel":1},
                "l":{"op":"control","value":1.-pan.max(0.)},"r":{"op":"control","value":1.+pan.min(0.)},
                "left":{"op":"mul","a":"L","b":"l"},"right":{"op":"mul","a":"R","b":"r"}
            },"outputs":["left","right"]}});
            if !tracks {
                nodes["score/silence"] = silence();
            }
        }
        sources
            .get_mut(v["track"].as_str().unwrap_or("backing"))
            .context("unknown clip track")?[&key] = json!(key);
    }
    let gain = json!({"backing":raw.get("backing_gain").unwrap_or(&json!(1))});
    if tracks {
        compile_tracks(&score, sources, &gain, &mut nodes)?
    } else {
        nodes["score/mix"] = json!({"op":"mix","inputs":sources["backing"],"params":gain});
    }
    graph["metadata"]["arrangement"] =
        json!({"score":authored,"backing":backing,"digest":digest(&nodes)?});
    let all = graph["nodes"].as_object_mut().unwrap();
    all.retain(|k, _| !k.starts_with("score/"));
    all.append(nodes.as_object_mut().unwrap());
    validate(&graph)?;
    Ok(graph)
}

fn compile_tracks(
    score: &Score,
    sources: BTreeMap<&str, Value>,
    gain: &Value,
    nodes: &mut Value,
) -> Result<()> {
    let raw = &score.raw;
    let zero = "score/silence";
    nodes[zero] = silence();
    let mut assigned = BTreeSet::new();
    let mut inserts = BTreeMap::new();
    let mut outputs = vec![];
    for (id, mut ports) in sources {
        let t = &raw["tracks"][id];
        if raw["tracks"].get(id).is_some() {
            score.validate("tracks", id)?;
            ensure!(
                object(t)?.keys().all(|s| matches!(
                    s.as_str(),
                    "gain" | "pan" | "mute" | "solo" | "name" | "instruments" | "effects"
                )),
                "unknown track field"
            );
        }
        for inst in names(t, "instruments")? {
            ensure!(
                raw["instruments"].get(inst).is_some() && assigned.insert(inst),
                "unknown or duplicate instrument {inst}"
            );
            let key = format!("score/instrument/{inst}");
            ports[&key] = json!(key);
        }
        if object(&ports)?.is_empty() {
            ports = json!({"silence":zero});
        }
        let mut signal = format!("score/source/{id}");
        nodes[&signal] = json!({"op":"mix","inputs":ports});
        if id == "backing" {
            nodes[&signal]["params"] = gain.clone();
        }
        for fx in names(t, "effects")? {
            ensure!(
                raw["effects"].get(fx).is_some() && inserts.insert(fx, signal).is_none(),
                "unknown or duplicate effect {fx}"
            );
            signal = format!("score/effect/{fx}");
        }
        let stem = format!("score/stem/{id}");
        nodes[&stem] = json!({"op":"mix","inputs":{"audio":signal,"silence":zero}});
        let mut patch = json!({});
        let levels = score.balance(id);
        for (i, side) in ["left", "right"].iter().enumerate() {
            let input = format!("in_{side}");
            let level = format!("gain_{side}");
            let (value, integer) = levels[i];
            let value = if integer {
                json!(value as i64)
            } else {
                json!(value)
            };
            patch[&input] = json!({"op":"input","channel":i});
            patch[&level] = json!({"op":"control","value":value});
            patch[*side] = json!({"op":"mul","a":input,"b":level});
        }
        let output = format!("score/track/{id}");
        nodes[&output] = json!({"op":"patch","inputs":{"input":stem},"graph":{"nodes":patch,"outputs":["left","right"]}});
        outputs.push(output);
    }
    type Midi<'a> = (u64, u8, &'a str, u64, u64, u64);
    let mut midi: BTreeMap<&str, Vec<Midi<'_>>> = BTreeMap::new();
    for (id, n) in rows(raw, "notes")? {
        score.validate("notes", id)?;
        let inst = n["instrument"].as_str().unwrap();
        if raw["instruments"][inst]["op"] == "processor" {
            continue;
        }
        let [a, b] = score.span(&n["span"])?;
        let chan = n["channel"].as_u64().unwrap_or(0);
        let pitch = n["pitch"].as_u64().unwrap();
        let m = midi.entry(inst).or_default();
        m.push((a, 144, id, chan, pitch, n["velocity"].as_u64().unwrap()));
        if b < score.frames {
            m.push((b, 128, id, chan, pitch, n["release"].as_u64().unwrap_or(0)));
        }
    }
    for (kind, prefix) in [
        ("instruments", "score/instrument/"),
        ("effects", "score/effect/"),
    ] {
        for (id, node) in rows(raw, kind)? {
            let op = node["op"].as_str().context("processor op")?;
            ensure!(
                node.get("inputs").is_none_or(|v| v == &json!({})),
                "explicit processor inputs"
            );
            let mut spec = node.clone();
            if op == "native" {
                let source = node["source"].as_str().context("native source")?;
                let relative = |p: &str| {
                    !p.is_empty()
                        && !p.contains(['\\', ':'])
                        && p.split('/').all(|part| !matches!(part, "" | "." | ".."))
                };
                ensure!(relative(source), "invalid source");
                if let Some(files) = node.get("files") {
                    let files = object(files)?;
                    ensure!(
                        !files.contains_key("kernel")
                            && files.values().all(|v| v.as_str().is_some_and(relative)),
                        "invalid native file map or reserved kernel"
                    );
                }
                spec["files"]["kernel"] = json!(source);
            }
            if op == "stock" {
                crate::stock::validate(node)?;
            }
            if op == "processor" {
                crate::program::verify(node, kind)?;
                let voices = crate::program::schedules(score, kind, id)?;
                spec["schedules"] = serde_json::to_value(voices.events)?;
                if voices.balance.iter().any(|b| !b.is_empty()) {
                    spec["voice_balance"] = json!(voices.balance);
                }
            }
            if kind == "effects" {
                ensure!(
                    matches!(op, "native" | "plugin" | "patch" | "mix" | "processor"),
                    "invalid insert"
                );
                if op == "plugin" {
                    ensure!(
                        crate::workspace::valid_hash(&node["binary_sha256"]),
                        "missing plugin pin"
                    );
                }
                let port = if op == "patch" { "input" } else { "audio" };
                spec["inputs"] = json!({port:inserts.get(id.as_str()).map_or(zero,String::as_str)});
            } else {
                ensure!(
                    matches!(op, "native" | "stock" | "sample" | "patch" | "processor"),
                    "invalid instrument"
                );
                if let Some(mut events) = midi.remove(id.as_str()) {
                    events.sort();
                    if spec.get("events").is_none() {
                        spec["events"] = json!([]);
                    }
                    let list = spec["events"].as_array_mut().context("instrument events")?;
                    list.extend(events.into_iter().map(|(f, status, key, c, p, v)| {
                        let mut event =
                            json!({"frame":f,"midi":[status as u64+c,p,v],"note_id":key});
                        if status == 144
                            && raw["notes"][key]["pan"].as_f64().is_some_and(|v| v != 0.)
                        {
                            event["pan"] = raw["notes"][key]["pan"].clone();
                        }
                        event
                    }));
                    list.sort_by_key(|e| e["frame"].as_u64());
                }
            }
            nodes[format!("{prefix}{id}")] = spec;
        }
    }
    let mut index = 0;
    if outputs.len() == 1 {
        nodes["score/mix"] = json!({"op":"mix","inputs":{"backing":outputs[0]}});
    }
    while outputs.len() > 1 {
        let mut next = vec![];
        for pair in outputs.chunks(2) {
            if pair.len() == 1 {
                next.push(pair[0].clone());
                continue;
            }
            let key = if outputs.len() == 2 {
                "score/mix".into()
            } else {
                format!("score/sum/{index}")
            };
            nodes[&key] = json!({"op":"mix","inputs":{"left":pair[0],"right":pair[1]}});
            next.push(key);
            index += 1;
        }
        outputs = next;
    }
    Ok(())
}
