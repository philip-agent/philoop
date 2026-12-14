//! Batch owns graph traversal, provenance, planning, audio and publication.
//! The host supplies a synchronous callback only for foreign processors.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

mod audio;
mod clap;
mod execute;
mod identity;
mod planning;
mod plugin;
pub mod project;
mod store;
#[cfg(test)]
mod tests;
use audio::write_wave;
pub use identity::sha;

type Map = serde_json::Map<String, Value>;
type Span = [usize; 2];
type Host<'a> = dyn FnMut(&Value) -> Result<()> + 'a;

/// Verify without executing source code or opening any external plugin.
pub fn verify(manifest: &Path, export: Option<&Path>, node: Option<&str>) -> Result<()> {
    let store = manifest
        .parent()
        .and_then(Path::parent)
        .context("invalid manifest path")?;
    let m = read_json(manifest)?;
    let snapshot = text(&m, "snapshot");
    ensure!(is_hash(snapshot), "invalid snapshot");
    let root = store.join("projects").join(snapshot);
    let p = read_json(&root.join("project.json"))?;
    let targets: Vec<String> = serde_json::from_value(m["targets"].clone())?;
    let order = project::validate(&p, &targets)?;
    ensure!(
        ["frames", "rate", "output"].iter().all(|&k| p[k] == m[k])
            && fields(&m["nodes"]).len() == order.len(),
        "run layout differs from snapshot"
    );
    ensure!(
        identity::digest(&json!([p, m["files"]]))? == snapshot
            && project::files(&p) == fields(&m["files"]).keys().map(String::as_str).collect(),
        "snapshot project changed"
    );
    for (name, h) in fields(&m["files"]) {
        ensure!(
            sha(&root.join(name))? == *h,
            "snapshot input changed: {name}"
        );
    }
    let keys = identity::recipes(&p, &order, &m["files"], &m["environment"], false, false)?;
    let policy = m["retain"].as_str().unwrap_or("all");
    ensure!(
        matches!(policy, "all" | "targets" | "metrics"),
        "invalid retention"
    );
    for name in &order {
        let info = &m["nodes"][name];
        let key = text(info, "key");
        ensure!(is_hash(key), "invalid object identifier");
        let keep = policy == "all" || (policy == "targets" && targets.contains(name));
        ensure!(
            info.get("retained").unwrap_or(&Value::Bool(true)) == keep,
            "invalid retention"
        );
        if !keep {
            continue;
        }
        let folder = store.join("objects").join(key);
        let meta = store::meta(&folder)?;
        for k in [
            "stats",
            "chunks",
            "sha256",
            "state_sha256",
            "checkpoints",
            "recipe",
        ] {
            ensure!(
                info.get(k) == meta.get(k),
                "object metadata changed: {name}"
            );
        }
        if !keys[name].is_null()
            && (m["storage"].get("checkpoint_bytes").is_some()
                || info.get("computed_frames").is_some()
                || info.get("recipe").is_some()
                || info.get("chunks").is_some())
        {
            ensure!(
                info.get("recipe").unwrap_or(&info["key"]) == &keys[name],
                "object recipe differs from node: {name}"
            );
        }
        store::contract(
            &meta,
            &p["nodes"][name],
            num(&p["frames"]),
            num(&p["rate"]),
            &keys[name],
        )?;
        store::verify(&folder, &meta, true)?;
    }
    if let Some(path) = export {
        let info = &m["nodes"][node.unwrap_or(&targets[0])];
        ensure!(
            info.is_object() && info["retained"] != false,
            "unknown or unretained signal"
        );
        let folder = store.join("objects").join(text(info, "key"));
        let signal = store::signal(&folder, info, [0, num(&p["frames"])])?;
        write_wave(path, num(&p["rate"]), &signal)?;
    }
    Ok(())
}

pub fn export_preview(result: &Value, source: &Path, dest: &Path) -> Result<()> {
    let info = &result["stats"][result["targets"][0].as_str().context("missing target")?];
    let frames = num(&info["frames"]);
    let signal = store::read_npy(source, num(&info["channels"]), frames, [0, frames])?;
    write_wave(dest, num(&result["rate"]), &signal)
}

fn fields(v: &Value) -> &Map {
    static EMPTY: std::sync::LazyLock<Map> = std::sync::LazyLock::new(Map::new);
    v.as_object().unwrap_or(&EMPTY)
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn num(v: &Value) -> usize {
    v.as_u64()
        .and_then(|x| usize::try_from(x).ok())
        .unwrap_or_default()
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn is_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|x| x.is_ascii_hexdigit() && !x.is_ascii_uppercase())
}
// Arbitrary precision preserves integer payloads in Python events. It also
// keeps the spelling of floats. Normalize those at every JSON boundary so
// a Python manifest and a Rust object can use different exponent notation.
fn normalize(v: &mut Value) -> Result<()> {
    match v {
        Value::Number(n) if n.as_str().contains(['.', 'e', 'E']) => {
            *v = json!(n.as_f64().context("expected a finite number")?);
        }
        Value::Object(m) => {
            for x in m.values_mut() {
                normalize(x)?;
            }
        }
        Value::Array(a) => {
            for x in a {
                normalize(x)?;
            }
        }
        _ => {}
    }
    Ok(())
}
// serde_json reserves two map keys starting with "$" for its arbitrary
// precision and raw value tokens. Quote the prefix on real JSON keys before
// parsing so neither token can reinterpret a producer's data as a number.
fn decode(bytes: &[u8], request: bool) -> Result<Value> {
    // Count nesting before deserialization. A job envelope gets its own
    // level, so moving a validated project into a worker never reduces the
    // available depth. Never disable serde's guard on an unchecked input.
    let limit = 128 + usize::from(request);
    let mut depth = 0usize;
    let mut quoted = Vec::new();
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            match bytes[i] {
                b'{' | b'[' => {
                    depth += 1;
                    ensure!(depth <= limit, "project JSON exceeds 128 levels of nesting");
                }
                b'}' | b']' => depth = depth.checked_sub(1).context("unexpected JSON delimiter")?,
                _ => {}
            }
            i += 1;
            continue;
        }
        i += 1;
        let start = i;
        while i < bytes.len() && bytes[i] != b'"' {
            i += if bytes[i] == b'\\' { 2 } else { 1 };
        }
        i += 1;
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        if bytes.get(i) == Some(&b':')
            && (bytes[start..].starts_with(b"$") || bytes[start..].starts_with(br"\u0024"))
        {
            quoted.extend_from_slice(&bytes[copied..start]);
            quoted.push(b'$');
            copied = start;
        }
    }
    let input = if copied == 0 {
        bytes
    } else {
        quoted.extend_from_slice(&bytes[copied..]);
        quoted.as_slice()
    };
    let mut parser = serde_json::Deserializer::from_slice(input);
    parser.disable_recursion_limit();
    let mut v: Value = serde::Deserialize::deserialize(&mut parser)?;
    parser.end()?;
    if copied == 0 {
        return Ok(v);
    }
    fn restore(v: &mut Value) {
        match v {
            Value::Array(a) => a.iter_mut().for_each(restore),
            Value::Object(m) => {
                for (mut key, mut item) in std::mem::take(m) {
                    if key.starts_with("$$") {
                        key.remove(0);
                    }
                    restore(&mut item);
                    m.insert(key, item);
                }
            }
            _ => {}
        }
    }
    restore(&mut v);
    Ok(v)
}

/// Load an internal worker envelope containing a complete v1 project.
pub fn read_request(path: &Path) -> Result<Value> {
    decode(&fs::read(path)?, true)
}

/// Load a v1 project or manifest without changing opaque payloads.
pub fn read_json(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).with_context(|| path.display().to_string())?;
    let mut value = decode(
        bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes),
        false,
    )?;
    normalize(&mut value)?;
    Ok(value)
}
fn add(v: &mut Value, k: &str, n: usize) {
    v[k] = json!(num(&v[k]) + n);
}

struct Job {
    request: Value,
    root: PathBuf,
    store: PathBuf,
    work: PathBuf,
    targets: Vec<String>,
    order: Vec<String>,
    frames: usize,
    rate: usize,
    windows: Vec<Span>,
    retain: String,
    fresh: bool,
    hashes: Value,
    snapshot: String,
    environment: Value,
}

impl Job {
    fn new(mut request: Value) -> Result<Self> {
        let p = &request["project"];
        let targets = if request["targets"].is_null() {
            vec![text(p, "output").to_owned()]
        } else {
            serde_json::from_value(request["targets"].clone())?
        };
        let order = project::validate(p, &targets)?;
        let (rate, frames) = (num(&p["rate"]), num(&p["frames"]));
        let endpoints = !request["start"].is_null() || !request["stop"].is_null();
        let windows = if !request["windows"].is_null() {
            ensure!(!endpoints, "use windows or start and stop");
            let spans: Vec<Span> = serde_json::from_value(request["windows"].clone())?;
            ensure!(!spans.is_empty(), "expected nonempty windows");
            spans
        } else if endpoints {
            vec![serde_json::from_value(json!([
                request["start"],
                request["stop"]
            ]))?]
        } else {
            Vec::new()
        };
        ensure!(
            windows.iter().all(|&[a, b]| a < b && b <= frames),
            "expected 0 <= start < stop <= project frames"
        );
        let partial = !windows.is_empty();
        let action = text(&request, "action");
        ensure!(
            action == "plan"
                || (matches!(action, "render" | "snapshot" | "inspect") && !partial)
                || (matches!(action, "preview" | "pinned") && partial),
            "invalid action or interval"
        );
        let retain = request["retain"]
            .as_str()
            .unwrap_or(if partial { "targets" } else { "all" })
            .to_owned();
        ensure!(
            matches!(retain.as_str(), "targets" | "metrics") || (!partial && retain == "all"),
            "invalid retention"
        );
        let root = PathBuf::from(text(&request, "root"));
        let store = PathBuf::from(text(&request, "store"));
        let work = PathBuf::from(text(&request, "job"));
        let fresh = request["fresh"] == true;
        let environment = request["environment"].take();
        let hashes = if request["action"] == "pinned" {
            request["hashes"].take()
        } else {
            store::inspect(&mut request["project"], &root)?
        };
        let snapshot = identity::digest(&json!([request["project"], hashes]))?;
        Ok(Self {
            request,
            root,
            store,
            work,
            targets,
            order,
            frames,
            rate,
            windows,
            retain,
            fresh,
            hashes,
            snapshot,
            environment,
        })
    }
    fn p(&self) -> &Value {
        &self.request["project"]
    }
    fn node(&self, name: &str) -> &Value {
        &self.p()["nodes"][name]
    }
    fn multi(&self) -> bool {
        !self.request["windows"].is_null()
    }
    fn keep(&self, name: &str) -> bool {
        self.windows.is_empty()
            && (self.retain == "all"
                || (self.retain == "targets" && self.targets.iter().any(|n| n == name)))
    }
    fn stage(&self, s: &str) -> Result<()> {
        fs::write(self.work.join("stage"), s)?;
        Ok(())
    }
}

/// Dispatch a single trusted host request. Plans and validation never call the host.
pub fn run(mut request: Value, host: &mut Host) -> Result<Value> {
    normalize(&mut request)?;
    if request["action"] == "validate" {
        let p = &request["project"];
        let targets: Vec<String> = if request["targets"].is_null() {
            vec![text(p, "output").to_owned()]
        } else {
            serde_json::from_value(request["targets"].clone())?
        };
        return Ok(json!(project::validate(p, &targets)?));
    }
    let start = Instant::now();
    let mut job = Job::new(request)?;
    if matches!(text(&job.request, "action"), "inspect" | "snapshot") {
        let mut metrics = json!({});
        if job.request["action"] == "snapshot" {
            store::snapshot(&job, &mut metrics)?;
        }
        return Ok(
            json!({"snapshot":job.snapshot, "files":job.hashes, "metrics":metrics, "project":job.p()}),
        );
    }
    let mut storage = json!({
        "audio_bytes":0, "state_bytes":0, "scratch_bytes":0, "peak_scratch_bytes":0,
        "checkpoint_bytes":0, "reused_audio_bytes":0
    });
    if job.request["action"] == "render" {
        store::snapshot(&job, &mut storage)?;
        job.root = job.store.join("projects").join(&job.snapshot);
    }
    let snapshot_seconds = start.elapsed().as_secs_f64();
    let base = planning::Baseline::open(&job)?;
    let mut plan = planning::build(&job, base.as_ref())?;
    match text(&job.request, "action") {
        "plan" => Ok(plan),
        "render" => execute::commit(&job, plan, base.as_ref(), host, storage, snapshot_seconds),
        _ => execute::preview(&job, &mut plan, base.as_ref(), host),
    }
}

type Callback = extern "C" fn(u32, *const u8, usize) -> i32;

/// Request and response are UTF-8 JSON. Event 0 returns a result, 1 reports
/// an error and 2 asks the isolated worker to execute one processor.
///
/// # Safety
/// The host must keep the request readable until return. The callback may
/// only read the supplied bytes during the call and must never unwind.
#[no_mangle]
pub unsafe extern "C" fn airlathe_batch_v1(ptr: *const u8, len: usize, callback: Callback) -> i32 {
    if ptr.is_null() || len > isize::MAX as usize {
        return -1;
    }
    let send = |event, bytes: &[u8]| callback(event, bytes.as_ptr(), bytes.len());
    let result = std::panic::catch_unwind(|| -> Result<Vec<u8>> {
        let request = decode(unsafe { std::slice::from_raw_parts(ptr, len) }, true)?;
        let value = run(request, &mut |task| {
            ensure!(send(2, &serde_json::to_vec(task)?) == 0, "processor failed");
            Ok(())
        })?;
        Ok(serde_json::to_vec(&value)?)
    });
    match result {
        Ok(Ok(bytes)) => send(0, &bytes),
        Ok(Err(error)) => {
            let missing = error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
            send(if missing { 3 } else { 1 }, format!("{error:#}").as_bytes())
        }
        Err(_) => send(1, b"internal Batch error"),
    }
}
