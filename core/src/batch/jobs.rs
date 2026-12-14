//! Render and batch lifecycle shared by standalone and scripting hosts.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn render(req: &Value) -> Result<Value> {
    let start = Instant::now();
    let mut job = iteration::project_request(req)?;
    job["action"] = json!("render");
    worker::limits(&job["_host"])?;
    if worker::needs_python(&job)? {
        ensure!(
            job["_host"]["python"].is_string(),
            "selected nodes require the Python host. Run python -m airlathe render"
        );
    }
    let store = PathBuf::from(text(&job, "store"));
    let _locks = iteration::locks(&job, true)?;
    let mut result = worker::host(job)?;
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
/// The scheduling index is the only shared mutable state outside the store.
pub fn batch(mut req: Value, inputs: Vec<Value>, jobs: usize) -> Result<Vec<Value>> {
    ensure!(jobs > 0, "jobs must be positive");
    req["action"] = json!("host_render");
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let mut pool = Vec::new();
        let mut output = Vec::from_iter((0..inputs.len()).map(|_| None));
        for _ in 0..jobs.min(inputs.len()) {
            pool.push(std::thread::Builder::new().spawn_scoped(scope, || {
                let mut rows = Vec::new();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(input) = inputs.get(i) else {
                        break;
                    };
                    let mut task = req.clone();
                    for key in ["path", "project", "root"] {
                        if let Some(v) = input.get(key) {
                            task[key] = v.clone();
                        }
                    }
                    rows.push((i, render(&task)));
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
    worker::host(request)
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
