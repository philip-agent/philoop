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
pub(crate) fn silence() -> Value {
    json!({"op":"patch","graph":{"nodes":{"z":{"op":"control","value":0}},"outputs":["z","z"]}})
}
pub(crate) fn validate(graph: &Value) -> Result<()> {
    for (_, node) in rows(graph, "nodes")? {
        ensure!(
            matches!(
                node["op"].as_str(),
                Some("sample" | "mix" | "patch" | "plugin" | "native" | "pact")
            ),
            "unsupported graph operation {}",
            node["op"]
        );
    }
    let target = graph["output"].as_str().context("output")?.to_string();
    project::validate_nodes(graph, &[target], |id, n| {
        let owned = n["op"] == "native";
        ensure!(
            !owned || id.starts_with("score/instrument/") || id.starts_with("score/effect/"),
            "processor outside arrangement"
        );
        Ok(owned)
    })?;
    Ok(())
}
pub fn arrange(graph: &Value, raw: &Value) -> Result<Value> {
    validate(graph)?;
    // The song's frames follow the score. The original project keeps its own
    // length beside the backing, so a checkout or branch can shrink back to it.
    let (_, backing_frames) = crate::length::backing(graph)?;
    let floor = crate::length::floor(graph)?;
    let mut graph = graph.clone();
    let rate = graph["rate"].as_u64().context("rate")?.try_into()?;
    graph["frames"] = json!(crate::length::end(raw, rate, floor)?);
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
            object(prev)?.len() == 4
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
                "tempo" | "meter" | "regions" | "takes" | "clips" | "backing_gain"
            ) || tracks
                && matches!(
                    key.as_str(),
                    "tracks" | "notes" | "instruments" | "effects" | "playlist"
                ),
            "unknown score field {key}"
        );
    }
    crate::Meter::read(raw)?;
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
    // A Sampler's hits sum on its stereo stage before its track.
    let mut voices: BTreeMap<&str, Value> = BTreeMap::new();
    for (id, v) in rows(raw, "clips")? {
        score.validate("clips", id)?;
        let clip = score.clip(v)?;
        let [a, b] = clip.span;
        let [left, right] = clip.fades;
        let gain = clip.gain;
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
        nodes[&key] = json!({"op":"sample","files":{"audio":clip.file},
        "params":{"start":a,"offset":clip.offset,"speed":v.get("speed").unwrap_or(&json!(1))},
        "automation":{"gain":{"mode":if left+right>0 {"linear"}else{"step"},"points":points}}});
        // The mix bank hashes the generated pre-fader graph. Keep the
        // public clip output stereo, including when a pad uses mono media.
        if clip.balance != [1.; 2] {
            let sample = format!("score/sample/{id}");
            let stereo = format!("score/stereo/{id}");
            let input = nodes[&key].take();
            nodes[&sample] = input;
            nodes[&stereo] =
                json!({"op":"mix","inputs":{"sample":sample,"silence":"score/silence"}});
            nodes[&key] = json!({"op":"patch","inputs":{"input":stereo},"graph":{"nodes":{
                "L":{"op":"input","channel":0},"R":{"op":"input","channel":1},
                "l":{"op":"control","value":clip.balance[0]},"r":{"op":"control","value":clip.balance[1]},
                "left":{"op":"mul","a":"L","b":"l"},"right":{"op":"mul","a":"R","b":"r"}
            },"outputs":["left","right"]}});
            if !tracks {
                nodes["score/silence"] = silence();
            }
        }
        // A muted audio clip stays in the song, unrouted.
        if score.muted_clips.contains(id) {
            continue;
        }
        let inputs = if v["sampler"] == true {
            voices.entry(clip.track).or_insert(json!({}))
        } else {
            sources.get_mut(clip.track).context("unknown clip track")?
        };
        inputs[&key] = json!(key);
    }
    let gain = json!({"backing":raw.get("backing_gain").unwrap_or(&json!(1))});
    if tracks {
        compile_tracks(&score, sources, voices, &gain, &mut nodes)?
    } else {
        nodes["score/mix"] = json!({"op":"mix","inputs":sources["backing"],"params":gain});
    }
    graph["metadata"]["arrangement"] = json!({"score":authored,"backing":backing,
        "backing_frames":backing_frames,"digest":digest(&nodes)?});
    let all = graph["nodes"].as_object_mut().unwrap();
    all.retain(|k, _| !k.starts_with("score/"));
    all.append(nodes.as_object_mut().unwrap());
    validate(&graph)?;
    Ok(graph)
}

/// A stereo gain stage: each side times its level.
fn gain_stage(input: &str, levels: [Value; 2]) -> Value {
    let mut patch = json!({});
    for (i, (side, value)) in ["left", "right"].iter().zip(levels).enumerate() {
        let input = format!("in_{side}");
        let level = format!("gain_{side}");
        patch[&input] = json!({"op":"input","channel":i});
        patch[&level] = json!({"op":"control","value":value});
        patch[*side] = json!({"op":"mul","a":input,"b":level});
    }
    json!({"op":"patch","inputs":{"input":input},"graph":{"nodes":patch,"outputs":["left","right"]}})
}

/// A dry/wet stereo blend stage matching `Bus::tick`'s `f32` arithmetic.
fn wet_blend(dry: &str, wet: &str, mix: f32) -> Value {
    let d = 1.0f32 - mix;
    json!({
        "op": "patch",
        "inputs": {"input": dry, "backing": wet},
        "graph": {
            "nodes": {
                "dl": {"op": "input", "channel": 0},
                "dr": {"op": "input", "channel": 1},
                "wl": {"op": "backing", "channel": 0},
                "wr": {"op": "backing", "channel": 1},
                "kd": {"op": "control", "value": f64::from(d)},
                "kw": {"op": "control", "value": f64::from(mix)},
                "adl": {"op": "mul", "a": "dl", "b": "kd"},
                "adr": {"op": "mul", "a": "dr", "b": "kd"},
                "awl": {"op": "mul", "a": "wl", "b": "kw"},
                "awr": {"op": "mul", "a": "wr", "b": "kw"},
                "l": {"op": "add", "a": "adl", "b": "awl"},
                "r": {"op": "add", "a": "adr", "b": "awr"}
            },
            "outputs": ["l", "r"]
        }
    })
}

/// The stage after an instrument track's instrument: `score/voices/<id>`
/// sums its notes or Sampler hits in stereo. A Sampler then swaps sides
/// (`score/swap/<id>`) and inverts polarity (`score/polarity/<id>`) when it
/// says so. Returns the stage's output.
fn voice_stage(score: &Score, id: &str, mut inputs: Value, nodes: &mut Value) -> String {
    inputs["silence"] = json!("score/silence");
    let voices = format!("score/voices/{id}");
    nodes[&voices] = json!({"op":"mix","inputs":inputs});
    let mut source = voices;
    let sampler = &score.raw["playlist"]["samplers"][id];
    if sampler["swap_stereo"] == true {
        let swapped = format!("score/swap/{id}");
        let mut spec = crate::mixer::swap_stereo_patch();
        spec["inputs"] = json!({"input": source});
        nodes[&swapped] = spec;
        source = swapped;
    }
    if sampler["invert_phase"] == true {
        let inverted = format!("score/polarity/{id}");
        nodes[&inverted] = gain_stage(&source, score.sampler_level(id).map(|v| json!(v)));
        source = inverted;
    }
    source
}

/// Every track sums its own sources, runs its effects, its strip DSP to its
/// stem (`score/stem/<id>`) and its fader (`score/track/<id>`). With every
/// track on Master and no sends, their pairwise sum joins Master's own
/// sources. Otherwise each track's output and post-fader sends tap its
/// fader and its pre-fader sends tap its stem, into the source of each
/// target, compiled after all its sources. Master's effects and fader make
/// `score/mix`.
fn compile_tracks(
    score: &Score,
    mut sources: BTreeMap<&str, Value>,
    mut voices: BTreeMap<&str, Value>,
    gain: &Value,
    nodes: &mut Value,
) -> Result<()> {
    let raw = &score.raw;
    let playlist = raw["playlist"].is_object();
    let zero = "score/silence";
    nodes[zero] = silence();
    let mut assigned = BTreeSet::new();
    let mut seen_fx = BTreeSet::new();
    let mut inserts = BTreeMap::new();
    let mut track = |id: &str, mut ports: Value, nodes: &mut Value| -> Result<(String, String)> {
        let t = &raw["tracks"][id];
        if raw["tracks"].get(id).is_some() {
            score.validate("tracks", id)?;
            ensure!(
                object(t)?
                    .keys()
                    .all(|s| crate::score::track_field(s, playlist)),
                "unknown track field"
            );
        }
        // A plain score lists the instruments each track plays.
        for inst in names(t, "instruments")? {
            ensure!(
                raw["instruments"].get(inst).is_some() && assigned.insert(inst.to_owned()),
                "unknown or duplicate instrument {inst}"
            );
            let key = format!("score/instrument/{inst}");
            ports[&key] = json!(key);
        }
        // An instrument track plays its own instrument or Sampler.
        let mut stereo_source = false;
        if playlist && id != "backing" {
            if let Some(spec) = raw["instruments"].get(id) {
                let mut key = format!("score/instrument/{id}");
                if crate::playlist::plays_notes(spec) {
                    key = voice_stage(score, id, json!({"instrument":key}), nodes);
                    stereo_source = true;
                }
                ports[&key] = json!(key);
            }
            if raw["playlist"]["samplers"].get(id).is_some() {
                let hits = voices.remove(id).unwrap_or(json!({}));
                let key = voice_stage(score, id, hits, nodes);
                ports[&key] = json!(key);
                stereo_source = true;
            }
            if t["kind"] == "bus" && !object(&ports)?.is_empty() {
                stereo_source = true;
            }
        }
        if playlist
            && id == "backing"
            && raw["tracks"]
                .as_object()
                .is_some_and(|m| m.keys().any(|k| k != "backing"))
        {
            stereo_source = true;
        }
        if object(&ports)?.is_empty() || (playlist && !stereo_source) {
            ports["silence"] = json!(zero);
        }
        let mut signal = format!("score/source/{id}");
        nodes[&signal] = json!({"op":"mix","inputs":ports});
        if id == "backing" {
            nodes[&signal]["params"] = gain.clone();
        }
        let fx_on = t["fx_enabled"] != false;
        for fx in names(t, "effects")? {
            ensure!(
                raw["effects"].get(fx).is_some() && seen_fx.insert(fx.to_owned()),
                "unknown or duplicate effect {fx}"
            );
            if !fx_on {
                continue;
            }
            let fx_node = format!("score/effect/{fx}");
            let mix = score.fx_mix(fx);
            if mix != 1.0 && raw["effects"][fx]["op"] != "mix" {
                let dry = format!("score/dry/{fx}");
                nodes[&dry] = json!({"op":"mix","inputs":{"audio":signal,"silence":zero}});
                inserts.insert(fx.to_owned(), dry.clone());
                let wet_in = format!("score/wet_in/{fx}");
                nodes[&wet_in] = json!({"op":"mix","inputs":{"audio":fx_node,"silence":zero}});
                let blended = format!("score/wet/{fx}");
                nodes[&blended] = wet_blend(&dry, &wet_in, mix);
                signal = blended;
            } else {
                inserts.insert(fx.to_owned(), signal);
                signal = fx_node;
            }
        }
        if let Some(mut dsp) = crate::mixer::strip_dsp_patch(t) {
            let pre = format!("score/pre_dsp/{id}");
            nodes[&pre] = json!({"op":"mix","inputs":{"audio":signal,"silence":zero}});
            let dsp_node = format!("score/dsp/{id}");
            dsp["inputs"] = json!({"input": pre});
            nodes[&dsp_node] = dsp;
            signal = dsp_node;
        }
        let stem = format!("score/stem/{id}");
        nodes[&stem] = json!({"op":"mix","inputs":{"audio":signal,"silence":zero}});
        let levels = score.balance(id).map(|(value, integer)| {
            if integer {
                json!(value as i64)
            } else {
                json!(value)
            }
        });
        let output = format!("score/track/{id}");
        nodes[&output] = gain_stage(&stem, levels);
        Ok((stem, output))
    };
    if playlist && crate::mixer::routed(raw) {
        // Sources first, so each target holds everything routed into it.
        // The engine sums a target's inputs from the highest bus down: the
        // latest track in route order first, its fader's output (port 0)
        // before the send bus it taps (port 1). The batch mix sums its ports
        // in name order, the same.
        let order = crate::mixer::Routes::read(raw).order()?;
        let mut extra: BTreeMap<String, Value> = BTreeMap::new();
        for (topo, id) in order.iter().enumerate().rev() {
            let mut ports = sources.remove(id.as_str()).unwrap_or_else(|| json!({}));
            if let Some(Value::Object(incoming)) = extra.remove(id) {
                for (k, v) in incoming {
                    ports[&k] = v;
                }
            }
            let (stem, out) = track(id, ports, nodes)?;
            if id == "backing" {
                nodes["score/mix"] = json!({"op":"mix","inputs":{"backing":out}});
                continue;
            }
            let rank = 9999 - topo;
            let mut feed = |dst: &str, port: u8, node: &str| {
                extra.entry(dst.to_owned()).or_insert_with(|| json!({}))
                    [format!("0_send_{rank:04}_{id}_{port}")] = json!(node);
            };
            feed(&crate::mixer::track_output(raw, id), 0, &out);
            let taps = crate::mixer::pre_sends(raw, id);
            for (dst, base) in crate::mixer::track_sends(raw, id) {
                // A pre-fader send taps the stem, silent with the track,
                // mute and solo alike. A post-fader one taps the fader.
                let pre = taps.contains(&dst);
                let (g, from, name) = if pre {
                    (score.pre_send_gain(id, &dst, base), &stem, "pre")
                } else {
                    (score.effective_send_gain(id, &dst, base), &out, "send")
                };
                if g == 0.0 {
                    continue;
                }
                let node = if g == 1.0 {
                    from.clone()
                } else {
                    let k = format!("score/{name}/{id}/{dst}");
                    nodes[&k] = gain_stage(from, [json!(f64::from(g)), json!(f64::from(g))]);
                    k
                };
                feed(&dst, 1, &node);
            }
        }
    } else {
        let master = sources.remove("backing").unwrap_or(json!({}));
        let mut outputs = vec![];
        for (id, ports) in sources {
            outputs.push(track(id, ports, nodes)?.1);
        }
        let mut index = 0;
        while outputs.len() > 1 {
            let mut next = vec![];
            for pair in outputs.chunks(2) {
                if pair.len() == 1 {
                    next.push(pair[0].clone());
                    continue;
                }
                let key = format!("score/sum/{index}");
                nodes[&key] = json!({"op":"mix","inputs":{"left":pair[0],"right":pair[1]}});
                next.push(key);
                index += 1;
            }
            outputs = next;
        }
        let mut ports = master;
        if let Some(sum) = outputs.pop() {
            ports["tracks"] = json!(sum);
        }
        // A song without tracks compiles exactly as before Master wrapped them.
        let (_, output) = track("backing", ports, nodes)?;
        nodes["score/mix"] = json!({"op":"mix","inputs":{"backing":output}});
    }
    ensure!(voices.is_empty(), "Sampler notes without a Sampler");
    type Midi<'a> = (u64, u8, &'a str, u64, u64, u64);
    let mut midi: BTreeMap<&str, Vec<Midi<'_>>> = BTreeMap::new();
    for (id, n) in rows(raw, "notes")? {
        score.validate("notes", id)?;
        let inst = n["instrument"].as_str().unwrap();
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
            let relative = |p: &str| {
                !p.is_empty()
                    && !p.contains(['\\', ':'])
                    && p.split('/').all(|part| !matches!(part, "" | "." | ".."))
            };
            if op == "native" {
                let source = node["source"].as_str().context("native source")?;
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
            if op == "pact" {
                let bundle = node["files"]["bundle"]
                    .as_str()
                    .context("pact bundle file")?;
                ensure!(relative(bundle), "invalid pact bundle path");
                // A PACT plugin hears the song's tempo map and meter where it
                // plays, and its track, as it does in playback.
                spec["tempo"] = json!(score.clock.tempo_changes());
                spec["meter"] = json!(crate::audio::song_meter(raw));
                let tracks = raw["tracks"].as_object();
                let owner = tracks.and_then(|tracks| {
                    let list = if kind == "instruments" {
                        "instruments"
                    } else {
                        "effects"
                    };
                    let listed = tracks.iter().find(|(_, row)| {
                        names(row, list).is_ok_and(|mut names| names.any(|n| n == id.as_str()))
                    });
                    match listed {
                        Some((owner, _)) => Some(owner.as_str()),
                        None if kind == "instruments" && tracks.contains_key(id.as_str()) => {
                            Some(id.as_str())
                        }
                        None => None,
                    }
                });
                if let Some(owner) = owner {
                    let location = if kind == "instruments" {
                        philoop_engine::pact::spec::TrackLocation::Instrument
                    } else {
                        philoop_engine::pact::spec::TrackLocation::PreFader
                    };
                    spec["track"] = json!(philoop_engine::pact::spec::TrackInfo {
                        location,
                        ..crate::audio::track_info(score, owner)
                    });
                }
            }
            if kind == "effects" {
                ensure!(
                    matches!(op, "native" | "plugin" | "patch" | "mix" | "pact"),
                    "invalid insert"
                );
                if op == "plugin" {
                    ensure!(
                        crate::workspace::valid_hash(&node["binary_sha256"]),
                        "missing plugin pin"
                    );
                }
                let port = if op == "patch" { "input" } else { "audio" };
                spec["inputs"] = json!({port:inserts.get(id).map_or(zero,String::as_str)});
            } else {
                ensure!(
                    matches!(op, "native" | "sample" | "patch" | "pact"),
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
    Ok(())
}
