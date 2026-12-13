//! Prove causal prefixes forward, propagate requested windows backward, then
//! price the resulting work. Both preview and commit execute this same plan.
use super::*;
use identity::{digest, environment, recipes};
use project::parents;

pub struct Baseline {
    pub store: PathBuf,
    pub manifest: Value,
    project: Value,
    keys: Value,
}

impl Baseline {
    pub fn open(job: &Job) -> Result<Option<Self>> {
        let Some(path) = job.request["base"].as_str() else {
            return Ok(None);
        };
        let path = Path::new(path);
        let store = path
            .parent()
            .and_then(Path::parent)
            .context("invalid manifest path")?
            .to_owned();
        let manifest = read_json(path)?;
        let key = text(&manifest, "snapshot");
        ensure!(
            is_hash(key)
                && fields(&manifest["nodes"])
                    .values()
                    .all(|i| is_hash(text(i, "key"))),
            "invalid object identifier"
        );
        let project = read_json(&store.join("projects").join(key).join("project.json"))?;
        let order = project::validate(
            &project,
            &fields(&project["nodes"])
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
        )?;
        ensure!(
            digest(&json!([project, manifest["files"]]))? == key,
            "baseline snapshot project changed"
        );
        ensure!(
            project::files(&project)
                == fields(&manifest["files"])
                    .keys()
                    .map(String::as_str)
                    .collect(),
            "baseline files differ from snapshot"
        );
        let keys = recipes(
            &project,
            &order,
            &manifest["files"],
            &manifest["environment"],
            false,
            false,
        )?;
        Ok(Some(Self {
            store,
            manifest,
            project,
            keys,
        }))
    }
    fn timeline(&self, job: &Job) -> bool {
        self.project["rate"] == job.p()["rate"] && self.project["frames"] == job.p()["frames"]
    }
    fn seed(&self, job: &Job) -> bool {
        self.project.get("seed").unwrap_or(&json!(0)) == job.p().get("seed").unwrap_or(&json!(0))
    }
    fn files_changed(&self, job: &Job, n: &Value) -> bool {
        project::dependencies(n).any(|f| job.hashes[f] != self.manifest["files"][f])
    }
    fn prefixes(&self, job: &Job, keys: &Value) -> BTreeMap<String, usize> {
        let same = self.timeline(job)
            && self.seed(job)
            && environment(&self.manifest["environment"], "") == environment(&job.environment, "");
        let mut prefixes = BTreeMap::new();
        for name in &job.order {
            let n = job.node(name);
            let previous = &self.project["nodes"][name];
            let caps = &n["capabilities"];
            let block = num(&caps["block"]);
            let mut at = 0;
            if same && !keys[name].is_null() && !self.keys[name].is_null() {
                if keys[name] == self.keys[name] {
                    at = job.frames;
                } else if (block > 0 || caps["range"] == true || n["op"] == "mix")
                    && !self.files_changed(job, n)
                {
                    let causal = block > 0 || caps["event_causal"] == true;
                    let definition = |node: &Value| {
                        let mut def = fields(node).clone();
                        if causal {
                            def.remove("events");
                        }
                        def
                    };
                    if definition(n) == definition(previous) {
                        at = parents(n)
                            .iter()
                            .map(|src| prefixes[*src])
                            .min()
                            .unwrap_or(job.frames);
                        if at < job.frames {
                            at = at.saturating_sub(num(&caps["lookahead"]));
                        }
                        if causal {
                            at = at.min(first_event(n, previous, job.frames));
                        }
                        if block > 0 && at < job.frames {
                            at -= at % block;
                        }
                    }
                }
            }
            prefixes.insert(name.clone(), at);
        }
        prefixes
    }
}

fn first_event(left: &Value, right: &Value, end: usize) -> usize {
    let sorted = |n: &Value| {
        let mut v = list(&n["events"]).to_vec();
        v.sort_by_key(|e| num(&e["frame"]));
        v
    };
    let (a, b) = (sorted(left), sorted(right));
    let i = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    [a.get(i), b.get(i)]
        .into_iter()
        .flatten()
        .map(|e| num(&e["frame"]))
        .min()
        .unwrap_or(end)
}

fn resume(
    job: &Job,
    name: &str,
    base: &Baseline,
    safe: usize,
    start: usize,
) -> Result<Option<Value>> {
    let n = job.node(name);
    let info = &base.manifest["nodes"][name];
    let key = &base.keys[name];
    if safe == 0
        || info.is_null()
        || info["retained"] == false
        || key.is_null()
        || info.get("recipe").unwrap_or(&info["key"]) != key
    {
        return Ok(None);
    }
    let caps = &n["capabilities"];
    let partial = job.span.is_some();
    let mut point = if caps.get("block").is_some() {
        store::contract(info, n, job.frames, job.rate, key)?;
        let limit = if partial { start.min(safe) } else { safe };
        let Some(p) = list(&info["checkpoints"]["points"])
            .iter()
            .rev()
            .find(|p| num(&p["frame"]) <= limit)
        else {
            return Ok(None);
        };
        json!({"frame":p["frame"],"bytes":p["size"],"object_key":info["key"]})
    } else if !partial && (caps["range"] == true || n["op"] == "mix") {
        let frame = safe.saturating_sub(num(&caps["history"]));
        if frame == 0 {
            return Ok(None);
        }
        json!({"frame":frame,"bytes":0,"object_key":info["key"]})
    } else {
        return Ok(None);
    };
    if !partial {
        if safe >= job.frames {
            return Ok(None);
        }
        point["prefix"] = if caps.get("block").is_some() {
            point["frame"].clone()
        } else {
            json!(safe)
        };
    }
    Ok(Some(point))
}

fn reasons(job: &Job, name: &str, base: Option<&Baseline>, changed: bool) -> Value {
    let n = job.node(name);
    if job.fresh {
        return json!(["fresh"]);
    }
    if !n["cache"].as_bool().unwrap_or(n["op"] != "plugin") {
        return json!(["volatile"]);
    }
    let mut result = Vec::new();
    if let Some(base) = base {
        let old = &base.project["nodes"][name];
        if old.is_null() {
            result.push("new_node");
        } else {
            for k in fields(old)
                .keys()
                .chain(fields(n).keys())
                .collect::<BTreeSet<_>>()
            {
                if old.get(k) != n.get(k) {
                    result.push(k);
                }
            }
            if base.files_changed(job, n) {
                result.push("file_content");
            }
        }
        if !base.timeline(job) {
            result.push("timeline");
        }
        if !base.seed(job) {
            result.push("seed");
        }
        let op = text(n, "op");
        if environment(&base.manifest["environment"], op) != environment(&job.environment, op) {
            result.push("environment");
        }
    }
    if changed {
        result.push("upstream");
    }
    if result.is_empty() {
        result.push("cache_miss");
    }
    json!(result)
}

fn estimate(base: Option<&Baseline>, name: &str, n: &Value, frames: usize) -> Option<f64> {
    let base = base?;
    let info = &base.manifest["nodes"][name];
    if base.project["nodes"][name]["op"] != n["op"] || info["cached"] != false {
        return None;
    }
    let measured = num(info
        .get("computed_frames")
        .unwrap_or(&base.project["frames"]));
    if measured == 0 {
        return None;
    }
    Some(info["timing"]["process"].as_f64()? * frames as f64 / measured as f64)
}

fn cached(job: &Job, key: &Value) -> Result<Option<Value>> {
    let Some(id) = key.as_str() else {
        return Ok(None);
    };
    if job.request["action"] == "pinned" {
        return Ok(job.request["pinned"].get(id).cloned());
    }
    let dir = job.store.join("objects").join(id);
    if dir.try_exists()? {
        return Ok(Some(store::meta(&dir)?));
    }
    Ok(None)
}

fn need(job: &Job, keys: &Value, base: Option<&Baseline>) -> Result<Map> {
    let total = job.frames;
    let partial = job.span.is_some();
    let all = [0, total];
    let span = job.span.unwrap_or(all);
    let prefixes = base.filter(|_| !job.fresh).map(|b| b.prefixes(job, keys));
    let mut wanted: BTreeMap<&str, Span> = job.targets.iter().map(|s| (s.as_str(), span)).collect();
    let mut rows = Map::new();
    for name in job.order.iter().rev() {
        let n = job.node(name);
        let key = &keys[name];
        let want = if partial {
            wanted.get(name.as_str()).copied()
        } else {
            Some(span)
        };
        let mut row = json!({"op":n["op"],"key":key,"requested":want,"span":null,"action":"skip","reasons":["behind_cache"],"channels":null});
        if let Some([mut a, mut b]) = want {
            let safe = prefixes.as_ref().map_or(0, |p| p[name]);
            if prefixes.is_some() {
                row["unchanged_prefix"] = json!(safe);
            }
            let from_base = base.filter(|old| {
                let info = &old.manifest["nodes"][name];
                partial
                    && safe >= b
                    && !info.is_null()
                    && info["retained"] != false
                    && info.get("recipe").unwrap_or(&info["key"]) == &old.keys[name]
            });
            if let Some(m) = cached(job, key)? {
                store::contract(&m, n, total, job.rate, key)?;
                row["action"] = json!("read");
                row["reasons"] = json!(["cache_hit"]);
                row["channels"] = m["stats"]["channels"].clone();
                if job.request["action"] == "pinned" {
                    row["object_key"] = m["key"].clone();
                }
            } else if let Some(old) = from_base {
                let info = &old.manifest["nodes"][name];
                row["action"] = json!("read");
                row["reasons"] = json!(["unchanged_prefix"]);
                row["channels"] = info["stats"]["channels"].clone();
                row["object_key"] = info["key"].clone();
                row["from_base"] = json!(true);
                row["base_recipe"] = old.keys[name].clone();
            } else {
                let caps = &n["capabilities"];
                row["action"] = json!("compute");
                row["channels"] = caps["channels"].clone();
                let block = num(&caps["block"]);
                if let Some(old) = base {
                    if let Some(point) = resume(job, name, old, safe, a)? {
                        a = num(&point["frame"]);
                        row["resume"] = point;
                    }
                }
                if partial {
                    let look = num(&caps["lookahead"]);
                    if block > 0 {
                        a = num(&row["resume"]["frame"]);
                        b = b.div_ceil(block).saturating_mul(block).min(total);
                        row["input_span"] = json!([a, b.saturating_add(look).min(total)]);
                    } else if caps["range"] == true {
                        a = a.saturating_sub(num(&caps["history"]));
                        b = b.saturating_add(look).min(total);
                    } else if matches!(text(n, "op"), "python" | "plugin" | "patch") {
                        a = 0;
                        b = total;
                        row["action"] = json!("full");
                        row["fallback"] = json!("requires_full_timeline");
                    }
                    let stop = row["input_span"].get(1).map_or(b, num);
                    for src in parents(n) {
                        let w = wanted.entry(src).or_insert([a, stop]);
                        w[0] = w[0].min(a);
                        w[1] = w[1].max(stop);
                    }
                }
            }
            row["span"] = json!([a, b]);
        }
        rows.insert(name.clone(), row);
    }
    Ok(rows)
}

fn push(m: &mut Value, k: &str, name: &str) {
    m[k].as_array_mut().unwrap().push(json!(name));
}

pub fn build(job: &Job, base: Option<&Baseline>) -> Result<Value> {
    let keys = recipes(
        job.p(),
        &job.order,
        &job.hashes,
        &job.environment,
        job.fresh,
        false,
    )?;
    let mut rows = need(job, &keys, base)?;
    let mut levels: Vec<Vec<&str>> = Vec::new();
    let mut cost = json!({"known_audio_bytes":0,"known_new_audio_bytes":0,"unknown_channels":[],
        "estimated_process_seconds":0.0,"unestimated_nodes":[],"compute_frames":0,"read_frames":0,
        "retained_nodes":[],"full_fallbacks":[],"checkpoint_bytes":0,"resumed_nodes":[]});
    let mut seconds = 0.;
    for name in &job.order {
        if rows[name]["action"] == "skip" {
            continue;
        }
        let mut row = rows.remove(name).unwrap();
        let n = job.node(name);
        let [a, b] = span(&row);
        let hit = row["action"] == "read";
        let parents = parents(n);
        let deps = if hit && job.span.is_some() {
            BTreeSet::new()
        } else {
            parents.clone()
        };
        let level = deps
            .iter()
            .map(|src| num(&rows[*src]["level"]) + 1)
            .max()
            .unwrap_or(0);
        if level == levels.len() {
            levels.push(Vec::new());
        }
        levels[level].push(name);
        row["dependencies"] = json!(deps);
        row["level"] = json!(level);
        if !hit {
            let estimate = estimate(base, name, n, b - a);
            row["estimated_process_seconds"] = json!(estimate);
            if let Some(time) = estimate {
                seconds += time;
            } else {
                push(&mut cost, "unestimated_nodes", name);
            }
            let uncached: Vec<_> = parents
                .iter()
                .copied()
                .filter(|s| rows[*s]["action"] != "read")
                .collect();
            row["uncached_inputs"] = json!(uncached);
            let changed = if let Some(old) = base {
                let changed: Vec<_> = parents
                    .iter()
                    .copied()
                    .filter(|s| keys[*s].is_null() || keys[*s] != old.keys[*s])
                    .collect();
                row["changed_inputs"] = json!(changed);
                !changed.is_empty()
            } else {
                !uncached.is_empty()
            };
            row["reasons"] = reasons(job, name, base, changed);
            match text(n, "op") {
                "patch" => row["channels"] = json!(list(&n["graph"]["outputs"]).len()),
                "sample" => {
                    let wave = audio::Wave::open(&job.root.join(text(&n["files"], "audio")))?;
                    row["channels"] = json!(wave.channels);
                    row["source_span"] = json!(wave.span(&n["params"], job.rate, [a, b])?);
                }
                "mix" => {
                    let widths: BTreeSet<_> =
                        parents.iter().map(|s| num(&rows[*s]["channels"])).collect();
                    ensure!(
                        widths.iter().filter(|&&w| w > 1).count() <= 1,
                        "{name}: mix expects matched channels or mono"
                    );
                    let width = *widths.last().unwrap();
                    if width > 1 || !widths.contains(&0) {
                        row["channels"] = json!(width);
                    }
                }
                _ => {}
            }
        }
        if row["action"] == "full" {
            push(&mut cost, "full_fallbacks", name);
        }
        if let Some(point) = row.get("resume") {
            add(&mut cost, "checkpoint_bytes", num(&point["bytes"]));
            push(&mut cost, "resumed_nodes", name);
        }
        add(
            &mut cost,
            if hit { "read_frames" } else { "compute_frames" },
            b - a,
        );
        let keep = job.keep(name);
        if keep {
            push(&mut cost, "retained_nodes", name);
        }
        if row["channels"].is_null() {
            push(&mut cost, "unknown_channels", name);
            row["audio_bytes"] = Value::Null;
        } else {
            let frames = if job.span.is_some() {
                b - a
            } else {
                job.frames
            };
            let bytes = frames
                .checked_mul(num(&row["channels"]))
                .and_then(|n| n.checked_mul(4))
                .context("signal too large")?;
            row["audio_bytes"] = json!(bytes);
            add(&mut cost, "known_audio_bytes", bytes);
            if keep && !hit {
                add(&mut cost, "known_new_audio_bytes", bytes);
            }
        }
        rows.insert(name.to_owned(), row);
    }
    cost["estimated_process_seconds"] = if list(&cost["unestimated_nodes"]).is_empty() {
        json!(seconds)
    } else {
        Value::Null
    };
    Ok(
        json!({"version":1,"mode":if job.span.is_some(){"preview"}else{"render"},"span":job.span.unwrap_or([0,job.frames]),
        "project_frames":job.frames,"rate":job.rate,"targets":job.targets,"fresh":job.fresh,"retain":job.retain,
        "snapshot":job.snapshot,"levels":levels,"totals":cost,"nodes":rows}),
    )
}

pub fn span(row: &Value) -> Span {
    [num(&row["span"][0]), num(&row["span"][1])]
}
