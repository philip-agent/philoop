//! Trusted Rust authoring. No compiler, dynamic loading or shell invocation.
//! The caller owns kernel selection. Source files are archived, never executed.
use super::*;

pub struct Block<'a> {
    pub name: &'a str,
    /// Fixed-grid kernels see only this block's events in both views.
    /// The archived definition retains the complete authored sequence.
    pub node: &'a Value,
    pub root: &'a Path,
    pub seed: &'a Value,
    pub start: usize,
    pub stop: usize,
    pub project_frames: usize,
    pub rate: usize,
    pub inputs: BTreeMap<&'a str, Signal>,
    pub future: BTreeMap<&'a str, Signal>,
    pub events: &'a [Value],
    pub state: &'a mut Vec<u8>,
}

impl Block<'_> {
    pub fn curve(&self, key: &str, default: f64) -> Result<Vec<f64>> {
        if self.node["params"].get(key).is_none() && self.node["automation"].get(key).is_none() {
            return Ok(vec![default; self.stop - self.start]);
        }
        let (gain, c) = audio::gains(self.node, key, [self.start, self.stop])?;
        Ok(c.unwrap_or_else(|| vec![gain; self.stop - self.start]))
    }

    /// Uniform random access, stable across preview boundaries and scheduling.
    pub fn uniform(&self, index: u64) -> f64 {
        let mut h = Sha256::new();
        h.update(self.seed.to_string());
        h.update([0]);
        h.update(self.name);
        h.update(index.to_le_bytes());
        let bits = u64::from_le_bytes(h.finalize()[..8].try_into().unwrap());
        (bits >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn kernel(t: &Value, process: &mut impl FnMut(Block<'_>) -> Result<Signal>) -> Result<()> {
    let dir = Path::new(text(t, "directory"));
    let node = &t["node"];
    let block = num(&node["capabilities"]["block"]);
    let mut spans: Vec<Span> = if t["spans"].is_null() {
        vec![[num(&t["start"]), num(&t["stop"])]]
    } else {
        serde_json::from_value(t["spans"].clone())?
    };
    let frames = spans.iter().map(|[a, b]| b - a).sum::<usize>();
    let input_frames = num(&t["input_frames"]);
    let mut state = if dir.join("carry").exists() {
        fs::read(dir.join("carry"))?
    } else {
        vec![]
    };
    let mut states = if t["save"] == true {
        Some(fs::File::create_new(dir.join("states"))?)
    } else {
        None
    };
    let mut events = list(&node["events"]).to_vec();
    events.sort_by_key(|e| num(&e["frame"]));
    let mut local_node = (block > 0).then(|| node.clone());
    let mut paths = Vec::new();
    for (port, src) in fields(&node["inputs"]) {
        let path = Path::new(text(&t["inputs"], src.as_str().unwrap()));
        let channels = num(&t["widths"][src.as_str().unwrap()]);
        paths.push((
            port.as_str(),
            store::reader_npy(path, channels, input_frames)?,
        ));
    }
    let mut output = None;
    let mut packed = 0;
    for [a, b] in spans.drain(..) {
        for start in (a..b).step_by(if block == 0 { b - a } else { block }) {
            let stop = if block == 0 {
                b
            } else {
                b.min(start.saturating_add(block))
            };
            let len = stop - start;
            let mut inputs = BTreeMap::new();
            let mut future = BTreeMap::new();
            for (port, read) in &mut paths {
                inputs.insert(*port, read([packed, packed + len])?);
                let last = input_frames
                    .min((packed + len).saturating_add(num(&node["capabilities"]["lookahead"])));
                if block > 0 && last > packed + len {
                    future.insert(*port, read([packed + len, last])?);
                }
            }
            // Prefix reuse assumes a fixed block cannot observe later score edits.
            // Keep one definition per task, replacing just its event array.
            let (node, events) = if let Some(view) = &mut local_node {
                let at = |frame| events.partition_point(|e| num(&e["frame"]) < frame);
                view["events"] = Value::Array(events[at(start)..at(stop)].to_vec());
                (&*view, list(&view["events"]))
            } else {
                (node, events.as_slice())
            };
            let data = process(Block {
                name: text(t, "name"),
                node,
                root: Path::new(text(t, "root")),
                seed: &t["seed"],
                start,
                stop,
                project_frames: num(&t["frames"]),
                rate: num(&t["rate"]),
                inputs,
                future,
                events,
                state: &mut state,
            })?;
            ensure!(
                data.frames == len && data.channels.checked_mul(len) == Some(data.data.len()),
                "wrong kernel output length"
            );
            data.check()?;
            if output.is_none() {
                output = Some(Signal::new(data.channels, frames)?);
            }
            let out = output.as_mut().unwrap();
            ensure!(
                data.channels == out.channels
                    && t["width"].as_u64().is_none_or(|w| w == out.channels as u64),
                "kernel changed width"
            );
            for c in 0..out.channels {
                out.row_mut(c)[packed..packed + len].copy_from_slice(data.row(c));
            }
            packed += len;
            if let Some(file) = states.as_mut() {
                if stop < num(&t["frames"]) && stop.is_multiple_of(num(&t["checkpoint_step"])) {
                    file.write_all(&(state.len() as u64).to_le_bytes())?;
                    file.write_all(&state)?;
                }
            }
        }
    }
    let output = output.context("empty kernel range")?;
    store::write_npy(&dir.join("output.npy"), &output)?;
    fs::write(
        dir.join("output.json"),
        json!({"channels":output.channels}).to_string(),
    )?;
    Ok(())
}

/// Accept action render, plan or preview with path or project/root, store,
/// targets, fresh, base and windows as in the CLI. Preview buffers are packed
/// in the same order as manifest.clips (see each offset).
pub fn run(
    request: &Value,
    mut process: impl FnMut(Block<'_>) -> Result<Signal>,
) -> Result<(Value, BTreeMap<String, Signal>)> {
    let start = Instant::now();
    ensure!(
        matches!(text(request, "action"), "render" | "plan" | "preview"),
        "invalid local action"
    );
    let mut r = iteration::project_request(request)?;
    let targets: Vec<String> = serde_json::from_value(r["targets"].clone())?;
    let order = project::validate(&r["project"], &targets)?;
    let plugins = order
        .iter()
        .any(|id| r["project"]["nodes"][id]["op"] == "plugin");
    let root = PathBuf::from(text(&r, "store"));
    let render = r["action"] == "render";
    let preview = r["action"] == "preview" && r["retain"] != "metrics";
    let temp = tempfile::tempdir()?;
    let exe = sha(&std::env::current_exe()?)?;
    r["job"] = json!(temp.path());
    r["destination"] = json!(temp.path());
    r["standalone"] = json!(true);
    r["environment"] = json!({"runtime":exe,"mix":{"backend":"rust"},"kernel_identity":request["kernel_identity"]});
    if order
        .iter()
        .any(|id| r["project"]["nodes"][id]["capabilities"]["block"].is_u64())
    {
        r["environment"]["block_events"] = json!("local-v1");
    }
    if plugins {
        let binary = request["plugin_worker"]
            .as_str()
            .context("supply a trusted philoop-render executable in plugin_worker")?;
        ensure!(
            Path::new(binary).is_absolute(),
            "plugin_worker must be absolute"
        );
        r["environment"]["worker_sha256"] = json!(sha(Path::new(binary))?);
        if let Some(adapter) = request["vst3"]
            .as_str()
            .filter(|_| project::uses_vst3(&r["project"], &order))
        {
            ensure!(
                Path::new(adapter).is_absolute(),
                "vst3 adapter must be absolute"
            );
            r["environment"]["vst3_sha256"] = json!(sha(Path::new(adapter))?);
        }
    }
    let (base, _guard) = iteration::locks(&r, render)?;
    let mut result = super::run_with_base(r, &mut |task| kernel(task, &mut process), base)?;
    let mut clips = BTreeMap::new();
    if render {
        result["wall_seconds"] = json!(start.elapsed().as_secs_f64());
        result["manifest"] = json!(publish(&root, &result)?);
    } else if preview {
        for (i, name) in targets.into_iter().enumerate() {
            let entries = list(&result["clips"]);
            let channels = num(&entries.first().unwrap_or(&result)["stats"][&name]["channels"]);
            let frames = entries
                .iter()
                .map(|e| num(&e["offset"]) + num(&e["frames"]))
                .max()
                .unwrap_or_else(|| num(&result["frames"]));
            clips.insert(
                name,
                read_npy(
                    &temp.path().join(format!("{i}.npy")),
                    channels,
                    frames,
                    [0, frames],
                )?,
            );
        }
    }
    Ok((result, clips))
}

/// Recover opaque plugin state or the checkpoint immediately before a frame.
pub fn state(manifest: &Path, name: &str, frame: Option<usize>) -> Result<Option<Vec<u8>>> {
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .context("missing store")?;
    let m = read_json(manifest)?;
    archive::check_run(&m)?;
    let req = json!({"action":if frame.is_some(){"checkpoint"}else{"read_state"},"store":root,"info":m["nodes"][name],"frame":frame});
    let mut result = None;
    let code = read_bytes(&req, |tag, data| {
        if tag == 4 {
            result = Some(data.to_vec());
        }
        tag as i32
    })?;
    ensure!(code != 5, "checkpoint not found");
    Ok(result)
}

/// Read a bounded retained signal without exposing writable storage paths.
pub fn audio(manifest: &Path, name: &str, range: [usize; 2]) -> Result<Signal> {
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .context("missing store")?;
    let _guard = collection::lock(root, false, false)?;
    let m = read_json(manifest)?;
    let info = &m["nodes"][name];
    let key = text(info, "key");
    ensure!(
        is_hash(key) && info["retained"] != false,
        "missing retained signal"
    );
    let dir = root.join("objects").join(key);
    let meta = store::meta(&dir)?;
    for k in ["stats", "sha256", "chunks"] {
        ensure!(meta.get(k) == info.get(k), "changed signal metadata");
    }
    ensure!(
        range[0] < range[1] && range[1] <= num(&meta["stats"]["frames"]),
        "invalid range"
    );
    store::signal(&dir, &meta, range)
}
