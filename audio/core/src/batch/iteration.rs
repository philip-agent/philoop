//! Planning, ephemeral workers and verified audition sessions.
use super::*;

/// Validate before launching a worker and at the direct Batch entry point.
/// No bounds means a full render or a plan for one.
pub(super) fn windows(req: &Value, frames: usize) -> Result<Vec<Span>> {
    let endpoints = !req["start"].is_null() || !req["stop"].is_null();
    let bounds = "expected 0 <= start < stop <= project frames (integer, stop exclusive)";
    let ranges = if !req["windows"].is_null() {
        ensure!(!endpoints, "use windows or start and stop");
        let spans: Vec<Span> = serde_json::from_value(req["windows"].clone())
            .context("expected windows as a list of integer frame pairs")?;
        ensure!(!spans.is_empty(), "expected nonempty windows");
        spans
    } else if endpoints {
        vec![serde_json::from_value(json!([req["start"], req["stop"]])).context(bounds)?]
    } else {
        Vec::new()
    };
    ensure!(ranges.iter().all(|&[a, b]| a < b && b <= frames), bounds);
    Ok(ranges)
}

/// Shared entry point for trusted project files and graphs supplied in memory.
pub(super) fn project_request(req: &Value) -> Result<Value> {
    let mut r = req.clone();
    if let Some(path) = req["path"].as_str() {
        let path = Path::new(path);
        r["project"] = read_json(path)?;
        r.as_object_mut().unwrap().remove("path");
        if req["root"].is_null() {
            r["root"] = json!(path
                .canonicalize()?
                .parent()
                .context("missing project root")?);
        }
    }
    r["root"] = json!(std::path::absolute(r["root"].as_str().unwrap_or("."))?);
    r["store"] = json!(std::path::absolute(
        req["store"].as_str().unwrap_or(".philoop")
    )?);
    let p = &r["project"];
    let targets: Vec<String> = if req["targets"].is_null() {
        vec![text(p, "output").to_owned()]
    } else {
        serde_json::from_value(req["targets"].clone()).context("targets must be a nonempty list")?
    };
    let order = project::validate(p, &targets)?;
    if let Some(adapter) = req["_host"]["vst3"].as_str().filter(|_| {
        order.iter().any(|id| {
            p["nodes"][id]["op"] == "plugin"
                && text(&p["nodes"][id], "path")
                    .to_ascii_lowercase()
                    .ends_with(".vst3")
        })
    }) {
        r["environment"]["vst3_sha256"] = json!(sha(Path::new(adapter))?);
    }
    let p = &r["project"];
    let plan = matches!(text(req, "action"), "plan" | "host_plan");
    let window = !windows(req, num(&p["frames"]))?.is_empty();
    let preview = matches!(
        text(req, "action"),
        "preview" | "host_preview" | "host_audition"
    );
    ensure!(
        plan || preview == window,
        "supply start and stop or windows for previews only"
    );
    let retain = if req.get("retain").is_none() || plan && req["retain"].is_null() {
        if window {
            "targets"
        } else {
            "all"
        }
    } else {
        req["retain"]
            .as_str()
            .context("expected retention policy")?
    };
    if window {
        ensure!(
            matches!(retain, "targets" | "metrics"),
            "previews retain targets or metrics only"
        );
    } else {
        ensure!(
            matches!(retain, "all" | "targets" | "metrics"),
            "retain must be all, targets or metrics"
        );
    }
    r["targets"] = json!(targets);
    r["retain"] = json!(retain);
    if !plan && req["fresh"] == true {
        r["base"] = Value::Null;
    } else if let Some(base) = req["base"].as_str() {
        r["base"] = json!(std::path::absolute(base)?);
    }
    Ok(r)
}

pub fn locks(req: &Value, create: bool) -> Result<(Option<fs::File>, Option<fs::File>)> {
    if create {
        planning::Baseline::open(req)?;
    }
    let root = Path::new(text(req, "store"));
    let base = req["base"]
        .as_str()
        .map(|path| {
            Path::new(path)
                .parent()
                .and_then(Path::parent)
                .context("invalid baseline path")
        })
        .transpose()?;
    let prior = match base {
        Some(path) if path != root => collection::lock(path, false, false)?,
        _ => None,
    };
    Ok((prior, collection::lock(root, create, false)?))
}

fn baseline(req: &Value) -> Result<Value> {
    let store = Path::new(text(req, "store"));
    let _guard = collection::lock(store, false, false)?;
    let mut verify = req.clone();
    verify["action"] = json!("verify");
    ensure!(
        req["environment"].is_object(),
        "missing audition environment"
    );
    let mut session = archive::dispatch(&verify)?;
    let manifest = &req["manifest"];
    session["root"] = json!(store.join("projects").join(text(manifest, "snapshot")));
    session["store"] = req["store"].clone();
    session["base"] = req["base"].clone();
    session["files"] = manifest["files"].clone();
    Ok(session)
}

fn native(request: Value) -> Result<Value> {
    super::run(request, &mut |_| {
        bail!("processor requested outside an isolated worker")
    })
}

// A pinned session can read existing objects or render native samples and mixes.
// External plugins always need a new digest. If changed dependencies require
// arbitrary code, the planner declines before executing or emitting any clip.
fn audition(r: &mut Value, directory: &Path) -> Result<(Option<Value>, Value)> {
    r["action"] = json!("pinned_inputs");
    let mut inputs = archive::dispatch(r)?;
    let input = r.as_object_mut().unwrap();
    for key in ["stamps", "files"] {
        input.remove(key);
    }
    let signals = input.remove("signals").context("missing pinned signals")?;
    let updates = inputs["updates"].take();
    let limited = !r["_host"]["timeout"].is_null() || !r["_host"]["memory_mb"].is_null();
    let plugins = fields(&r["project"]["nodes"])
        .values()
        .any(|n| n["op"] == "plugin");
    if !limited && !plugins {
        let mut local = r.clone();
        local["action"] = json!("pinned");
        local["job"] = json!(directory);
        local["base"] = Value::Null;
        local["pinned"] = signals;
        local["hashes"] = inputs["hashes"].take();
        worker::prepare(&mut local)?;
        let result = native(local)?;
        if result["requires_worker"] != true {
            return Ok((Some(result), updates));
        }
    }
    // Fallback gets the same two bounds as an ordinary preview. Supplying
    // just one of them must not disable the other.
    if r["_host"]["timeout"].is_null() {
        r["_host"]["timeout"] = json!(120);
    }
    if r["_host"]["memory_mb"].is_null() {
        r["_host"]["memory_mb"] = json!(2048);
    }
    Ok((None, updates))
}

/// Keep the store locked and the destination private until the consumer copies
/// the clips. This callback receives NPY paths in target order, never DSP tasks.
pub fn dispatch(request: &Value, host: &mut Host) -> Result<Value> {
    let start = Instant::now();
    let pinned = match text(request, "action") {
        // Do not send downloads through the trusted path resolver, planner,
        // audition or worker selection. Only verified output handling is shared.
        "host_sandbox" => {
            let temp = tempfile::tempdir()?;
            let mut sandbox = request.clone();
            sandbox["destination"] = json!(temp.path());
            let manifest = sandbox::run(&sandbox)?;
            return deliver(manifest, json!({}), temp.path(), start, host);
        }
        "host_audition" if request.get("manifest").is_some() => return baseline(request),
        "host_audition" => true,
        "host_plan" | "host_preview" => false,
        _ => bail!("invalid iteration action"),
    };
    let mut r = project_request(request)?;
    let _guards = locks(&r, false)?;
    if r["action"] == "host_plan" {
        r["action"] = json!("plan");
        worker::prepare(&mut r)?;
        return native(r);
    }
    let temp = tempfile::tempdir()?;
    r["destination"] = json!(temp.path());
    let (local, updates) = if pinned {
        audition(&mut r, temp.path())?
    } else {
        (None, json!({}))
    };
    let targets = r["targets"].clone();
    let retain = r["retain"].clone();
    let manifest = match local {
        Some(result) => result,
        None => {
            r["action"] = json!("preview");
            worker::host(r)?
        }
    };
    ensure!(
        manifest["targets"] == targets && manifest["retain"] == retain,
        "unexpected preview layout"
    );
    deliver(manifest, updates, temp.path(), start, host)
}

fn deliver(
    mut manifest: Value,
    updates: Value,
    directory: &Path,
    start: Instant,
    host: &mut Host,
) -> Result<Value> {
    if manifest["retain"] == "targets" {
        let entries = list(&manifest["clips"]);
        let ranges = entries
            .iter()
            .map(|entry| {
                let at = num(&entry["offset"]);
                Ok([
                    at,
                    at.checked_add(num(&entry["frames"]))
                        .context("invalid clip offset")?,
                ])
            })
            .collect::<Result<Vec<_>>>()?;
        let packed = ranges.iter().map(|s| s[1]).max();
        let stats = entries.first().unwrap_or(&manifest);
        for (i, name) in list(&manifest["targets"]).iter().enumerate() {
            let info = &stats["stats"][name.as_str().context("invalid preview target")?];
            let mut clip = json!({"path":directory.join(format!("{i}.npy")), "name":name,"index":i,
                         "rate":manifest["rate"],"channels":info["channels"],"frames":info["frames"]});
            if let Some(frames) = packed {
                clip["frames"] = json!(frames);
                clip["ranges"] = json!(ranges);
            }
            host(&clip)?;
        }
    }
    manifest["wall_seconds"] = json!(start.elapsed().as_secs_f64());
    Ok(json!({"manifest":manifest, "updates":updates}))
}
