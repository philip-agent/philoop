//! Render and batch lifecycle shared by CLI and library.
use super::*;
use std::sync::Mutex;

/// Attach a trusted CLI, runtime identity and operator's VST3 adapter to a
/// render, batch, iteration or probe request. Never use paths from scores.
pub fn configure(r: &mut Value, binary: &Path, probe: bool) -> Result<()> {
    ensure!(
        r.is_object() && binary.is_absolute(),
        "expected request object and absolute worker path"
    );
    let hash = sha(binary)?;
    r["standalone"] = json!(true);
    r["_host"] = json!({"binary":binary,"patch_binary":binary});
    r["environment"] = json!({"runtime":hash,"system":std::env::consts::OS,"machine":std::env::consts::ARCH,
            "mix":{"backend":"rust","sha256":hash},"core_sha256":hash,"worker_sha256":hash});
    if let Some(adapter) = std::env::var_os("PHILOOP_VST3_ADAPTER") {
        let path = std::path::absolute(adapter)?;
        if probe
            && r["path"]
                .as_str()
                .is_some_and(|s| s.to_ascii_lowercase().ends_with(".vst3"))
        {
            r["environment"]["vst3_sha256"] = json!(sha(&path)?);
        }
        r["_host"]["vst3"] = json!(path);
    }
    if probe {
        r["_host"]["timeout"] = json!(15);
        r["_host"]["memory_mb"] = json!(1024);
        if r["index"].is_null() {
            r["index"] = json!(0);
        }
    }
    for opt in ["timeout", "memory_mb"] {
        if let Some(value) = r.as_object_mut().unwrap().remove(opt) {
            r["_host"][opt] = value;
        }
    }
    Ok(())
}

pub fn render(req: &Value) -> Result<Value> {
    let start = Instant::now();
    run_prepared(prepare_render(req)?, start)
}

fn prepare_render(req: &Value) -> Result<Value> {
    let mut job = iteration::project_request(req)?;
    job["action"] = json!("render");
    worker::limits(&job["_host"])?;
    let order = worker::selected(&job)?;
    let uses = |op: &str| {
        order
            .iter()
            .any(|id| job["project"]["nodes"][id]["op"] == op)
    };
    ensure!(
        !uses("kernel"),
        "kernel requires a registered Rust callback"
    );
    if uses("processor") {
        let id = digest(&job["project"])?;
        ensure!(
            req["authorize"] == id || list(&req["authorize"]).iter().any(|v| v == &id),
            "processor project not authorized: {id}"
        );
        // Only forward the matching approval. Job::new verifies it again.
        job["authorize"] = json!(id);
    }
    Ok(job)
}

fn run_prepared(job: Value, start: Instant) -> Result<Value> {
    let store = PathBuf::from(text(&job, "store"));
    let (base, _guard) = iteration::locks(&job, true)?;
    let mut result = worker::host(job, base)?;
    result["wall_seconds"] = json!(start.elapsed().as_secs_f64());
    let path = publish(&store, &result)?;
    result["project"] = json!(store
        .join("projects")
        .join(text(&result, "snapshot"))
        .join("project.json"));
    result["manifest"] = json!(path);
    Ok(result)
}

/// Render independent revisions concurrently and return in submission order.
/// Set req.authorize to a reviewed digest or array of digests. Resolve and
/// approve the complete submission before opening a store or starting workers.
pub fn batch(mut req: Value, inputs: Vec<Value>, jobs: usize) -> Result<Vec<Value>> {
    ensure!(jobs > 0, "jobs must be positive");
    req["action"] = json!("host_render");
    let count = inputs.len();
    let mut prepared = Vec::with_capacity(count);
    for input in inputs {
        let mut task = req.clone();
        for key in ["path", "project", "root"] {
            if let Some(v) = input.get(key) {
                task[key] = v.clone();
            }
        }
        prepared.push(prepare_render(&task)?);
    }
    // Consume the exact preflight definitions even if a score file changes.
    let next = Mutex::new(prepared.into_iter().enumerate());
    std::thread::scope(|scope| {
        let mut pool = Vec::new();
        let mut output = Vec::from_iter((0..count).map(|_| None));
        for _ in 0..jobs.min(count) {
            pool.push(std::thread::Builder::new().spawn_scoped(scope, || {
                let mut rows = Vec::new();
                loop {
                    let item = next.lock().unwrap().next();
                    let Some((i, job)) = item else {
                        break;
                    };
                    rows.push((i, run_prepared(job, Instant::now())));
                }
                rows
            })?);
        }
        for thread in pool {
            for (index, row) in thread
                .join()
                .map_err(|_| anyhow::anyhow!("render thread panicked"))?
            {
                output[index] = Some(row);
            }
        }
        output
            .into_iter()
            .map(|row| row.context("incomplete batch")?)
            .collect()
    })
}

pub fn probe(mut request: Value) -> Result<Value> {
    let path = std::path::absolute(text(&request, "path"))?;
    ensure!(
        path.is_file() && request["index"].as_u64().is_some(),
        "provide a binary file and a nonnegative plugin index"
    );
    request["path"] = json!(path);
    request["action"] = json!("plugin_probe");
    worker::host(request, None)
}

pub(super) fn dispatch(mut req: Value) -> Result<Value> {
    match text(&req, "action") {
        "host_probe" => probe(req),
        "host_render" => Ok(render(&req)?["manifest"].take()),
        "host_batch" => {
            let jobs = num(&req["jobs"]);
            let raw = req["projects"].take();
            let inputs = raw
                .as_array()
                .context("expected project list")?
                .iter()
                .map(|item| {
                    decode(
                        item.as_str()
                            .context("expected project request")?
                            .as_bytes(),
                        true,
                    )
                })
                .collect::<Result<_>>()?;
            let results = batch(req, inputs, jobs)?;
            Ok(Value::Array(
                results
                    .into_iter()
                    .map(|mut result| result["manifest"].take())
                    .collect(),
            ))
        }
        _ => unreachable!(),
    }
}
