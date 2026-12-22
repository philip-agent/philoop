//! Batch owns graph traversal, provenance, planning, audio and publication.
//! The host supplies a synchronous callback for Rust kernels and returning preview buffers.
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

mod archive;
mod audio;
mod clap;
pub mod collection;
mod execute;
mod identity;
pub mod iteration;
pub mod jobs;
pub mod local;
pub mod media;
pub mod network;
pub use audio::{write_wave, Signal};
pub use store::read_npy;
mod pact;
mod planning;
mod plugin;
pub mod project;
mod replay;
pub mod session;
mod store;
#[cfg(test)]
mod tests;
pub mod worker;

pub use identity::{digest, sha};
pub use plugin::serve_clap;
pub(crate) use replay::monitor_width;

type Map = serde_json::Map<String, Value>;
type Span = [usize; 2];
type Host<'a> = dyn FnMut(&Value) -> Result<()> + 'a;

pub use archive::{checkout, export, publish, read_bytes, verify};
pub use plugin::insert::process as process_plugin;

pub fn export_clip(info: &Value, dest: &Path, replace: bool) -> Result<()> {
    let frames = num(&info["frames"]);
    let signal = store::read_npy(
        Path::new(text(info, "path")),
        num(&info["channels"]),
        frames,
        [0, frames],
    )?;
    audio::write_wave_as(dest, num(&info["rate"]), &signal, false, replace)
}

/// Export one target using the caller's window order and packed offsets.
pub fn export_clips(info: &Value, dests: &[PathBuf], replace: bool) -> Result<()> {
    project::wav_destinations(None, dests, replace)?;
    let Some(ranges) = info.get("ranges") else {
        ensure!(dests.len() == 1, "expected one WAV destination");
        return export_clip(info, &dests[0], replace);
    };
    let ranges: Vec<Span> = serde_json::from_value(ranges.clone())?;
    ensure!(
        ranges.len() == dests.len(),
        "unexpected number of preview windows"
    );
    // Finish every read and encode before changing any requested destination.
    // Missing directories share the filesystem of their nearest existing parent.
    let mut read = store::reader_npy(
        Path::new(text(info, "path")),
        num(&info["channels"]),
        num(&info["frames"]),
    )?;
    let mut staged = Vec::with_capacity(dests.len());
    for (dest, range) in dests.iter().zip(ranges) {
        let absolute = std::path::absolute(dest)?;
        let parent = absolute.parent().context("missing WAV parent")?;
        let tmp = audio::stage_wave(
            project::output_parent(parent)?,
            num(&info["rate"]),
            &read(range)?,
            false,
        )?;
        staged.push((absolute, tmp));
    }
    if replace {
        for (path, _) in &staged {
            project::editable(path)?;
            fs::create_dir_all(path.parent().context("missing WAV parent")?)?;
        }
    }
    project::wav_destinations(None, dests, replace)?;
    for (path, tmp) in staged {
        audio::publish_wave(tmp, &path, replace)?;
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
// Arbitrary precision preserves integer payloads in kernel events. It also
// keeps the spelling of floats. Normalize those at every JSON boundary so
// a saved manifest and a Rust object can use different exponent notation.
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
        // A render is an export, and a PACT plugin hears that it renders
        // offline. A preview plays as playback does, in real time. The mode
        // is part of the node, so their stored products never mix.
        if text(&request, "action") == "render" {
            if let Some(nodes) = request["project"]["nodes"].as_object_mut() {
                for node in nodes.values_mut() {
                    if node["op"] == "pact" && node.get("render_mode").is_none() {
                        node["render_mode"] = json!("offline");
                    }
                }
            }
        }
        let p = &request["project"];
        let targets = if request["targets"].is_null() {
            vec![text(p, "output").to_owned()]
        } else {
            serde_json::from_value(request["targets"].clone())?
        };
        let order = project::validate(p, &targets)?;
        let (rate, frames) = (num(&p["rate"]), num(&p["frames"]));
        let windows = iteration::windows(&request, frames)?;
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
        // Estimation never creates a store. A requested destination must
        // still be outside other archives, just as for publication.
        if action == "plan" && !store.as_os_str().is_empty() {
            project::editable(&store)?;
        }
        let work = PathBuf::from(text(&request, "job"));
        let fresh = request["fresh"] == true;
        let uses_patch = order.iter().any(|id| p["nodes"][id]["op"] == "patch");
        let mut environment = identity::current(request["environment"].take());
        ensure!(environment.is_object(), "expected render environment");
        if uses_patch {
            // Patches execute inside this renderer. A local Rust caller has
            // no external worker to attach that identity on its behalf.
            if environment.get("patch_sha256").is_none() {
                environment["patch_sha256"] = json!(sha(&std::env::current_exe()?)?);
            }
            ensure!(
                is_hash(text(&environment, "patch_sha256")),
                "invalid patch identity"
            );
        }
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
pub fn run(request: Value, host: &mut Host) -> Result<Value> {
    run_with_base(request, host, None)
}

// Admission is an in-process capability. A request, including one arriving
// at a separately contained worker, cannot claim it has already been checked.
fn run_with_base(
    mut request: Value,
    host: &mut Host,
    admitted: Option<planning::Baseline>,
) -> Result<Value> {
    normalize(&mut request)?;
    match text(&request, "action") {
        "network_plan" => return network::plan(&request),
        "load_project"
        | "save_project"
        | "project_files"
        | "project_dependencies"
        | "project_relative" => return project::dispatch(&request),
        "host_render" | "host_batch" | "host_probe" => return jobs::dispatch(request),
        "host_plan" | "host_preview" | "host_audition" => {
            return iteration::dispatch(&request, host)
        }
        "session" => return session::run(&request),
        "inventory" | "collect" => return collection::run(&request),
        "plugin_probe" => return plugin::dispatch(&request),
        "open_run" | "verify" | "checkout" | "publish" | "declarations" | "scan"
        | "pinned_inputs" => return archive::dispatch(&request),
        "media" => return media::dispatch(&request),
        "pin_effects" | "backing_slices" | "performance_project" | "monitor_project" => {
            return replay::dispatch(&request)
        }
        _ => {}
    }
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
    let base = match admitted {
        Some(base) => Some(base),
        None => planning::Baseline::open(&job.request)?,
    };
    let _guard = if job.store.as_os_str().is_empty() {
        ensure!(
            !matches!(text(&job.request, "action"), "snapshot" | "render"),
            "missing store"
        );
        None
    } else {
        collection::lock(
            &job.store,
            matches!(text(&job.request, "action"), "snapshot" | "render"),
            false,
        )?
    };
    if matches!(text(&job.request, "action"), "inspect" | "snapshot") {
        let mut metrics = json!({});
        if job.request["action"] == "snapshot" {
            store::snapshot(&job, &mut metrics)?;
        }
        return Ok(
            json!({"snapshot":job.snapshot, "files":job.hashes, "metrics":metrics, "project":job.p()}),
        );
    }
    // Cache reuse can bypass process entirely. Admit requested dependencies
    // before reusing audio or publishing a render snapshot.
    if job.request["action"] != "plan" {
        let mut checked = std::collections::BTreeSet::new();
        for id in &job.order {
            let node = job.node(id);
            if node["op"] == "pact" && checked.insert(text(&node["files"], "bundle")) {
                pact::load(&job, node, &job.root)?;
            }
        }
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
    let mut plan = planning::build(&job, base.as_ref())?;
    match text(&job.request, "action") {
        "plan" => Ok(plan),
        "render" => execute::commit(&job, plan, base.as_ref(), host, storage, snapshot_seconds),
        _ => execute::preview(&job, &mut plan, base.as_ref(), host),
    }
}
