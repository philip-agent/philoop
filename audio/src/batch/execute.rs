//! One traversal per job, including registered offline kernels.
use super::*;
use audio::Signal;
use planning::{interval, span, spans, Baseline};
use project::parents;
use std::io::Seek;
use store::Product;

struct Processor<'a> {
    job: &'a Job,
    source: &'a Path,
    base: Option<&'a Baseline>,
    name: &'a str,
    row: &'a Value,
    ranges: &'a [Span],
    recipe: &'a Value,
    pending: Option<&'a Path>,
    mapped: Value,
}

impl Processor<'_> {
    fn process(&self, inputs: &BTreeMap<&str, Signal>, host: &mut Host) -> Result<Product> {
        let j = self.job;
        let n = j.node(self.name);
        let range = self.ranges[0];
        let op = text(n, "op");
        let mut product = match op {
            "sample" => Product::new(
                audio::Wave::open(&self.source.join(text(&n["files"], "audio")))?
                    .sample(n, j.rate, range)?,
            ),
            "mix" => Product::new(audio::mix(n, range, inputs)?),
            "patch" => Product::new(audio::patch(n, j.rate, j.frames, inputs)?),
            "plugin" => plugin::process(
                j,
                n,
                self.source,
                n["inputs"]
                    .get("audio")
                    .and_then(Value::as_str)
                    .map(|src| &inputs[src]),
            )?,
            "pact" => pact::process(
                j,
                n,
                self.source,
                n["inputs"]
                    .get("audio")
                    .and_then(Value::as_str)
                    .map(|src| &inputs[src]),
            )?,
            "kernel" => self.kernel(inputs, host)?,
            _ => bail!("unknown node"),
        };
        product.signal.check()?;
        if let Some(prefix) = self.row["resume"].get("prefix") {
            let count = num(prefix);
            let (dir, info) = self.previous()?;
            let meta = store::meta(&dir)?;
            for k in ["sha256", "chunks", "stats", "recipe", "checkpoints"] {
                ensure!(info.get(k) == meta.get(k), "baseline {k} metadata changed");
            }
            if meta.get("chunks").is_none() {
                store::verify(&dir, &meta, false)?;
            }
            let prior = store::signal(&dir, &meta, [0, count])?;
            let signal = &product.signal;
            ensure!(
                signal.channels == prior.channels && range[0] <= count && count <= j.frames,
                "changed layout across a resumed render"
            );
            let mut full = Signal::new(signal.channels, j.frames)?;
            for c in 0..signal.channels {
                let (left, right) = full.row_mut(c).split_at_mut(count);
                left.copy_from_slice(prior.row(c));
                right.copy_from_slice(&signal.row(c)[count - range[0]..]);
            }
            product.signal = full;
        }
        Ok(product)
    }

    fn previous(&self) -> Result<(PathBuf, &Value)> {
        let base = self.base.context("missing baseline")?;
        let info = &base.manifest["nodes"][self.name];
        let key = text(&self.row["resume"], "object_key");
        ensure!(is_hash(key) && info["key"] == key, "invalid baseline key");
        Ok((base.store.join("objects").join(key), info))
    }

    fn kernel(&self, inputs: &BTreeMap<&str, Signal>, host: &mut Host) -> Result<Product> {
        let j = self.job;
        let n = j.node(self.name);
        let [a, b] = self.ranges[0];
        let dir = tempfile::tempdir_in(&j.work)?;
        let tmp = dir.path();
        let mut paths = json!({});
        let mut widths = json!({});
        for (id, mapping) in fields(&self.mapped) {
            paths[id] = mapping["path"].clone();
            widths[id] = mapping["channels"].clone();
        }
        for (i, (name, input)) in inputs.iter().enumerate() {
            let path = tmp.join(format!("input-{i}.npy"));
            store::write_npy(&path, input)?;
            paths[*name] = json!(path);
            widths[*name] = json!(input.channels);
        }
        let caps = &n["capabilities"];
        let step = num(&caps["block"]).saturating_mul(num(&caps["checkpoint_every"]));
        let save = self.pending.is_some() && !self.recipe.is_null() && step > 0 && step < j.frames;
        let mut states = if save {
            Some(fs::File::create_new(
                self.pending.unwrap().join("checkpoints.bin"),
            )?)
        } else {
            None
        };
        let mut index = json!({"recipe":self.recipe,"points":[],"bytes":0});
        let mut width = Value::Null;
        if a > 0 && caps.get("block").is_some() {
            let (folder, info) = self.previous()?;
            let m = store::meta(&folder)?;
            ensure!(
                m["checkpoints"] == info["checkpoints"],
                "checkpoint metadata changed"
            );
            width = info["stats"]["channels"].clone();
            let mut file = fs::File::open(folder.join("checkpoints.bin"))?;
            for p in list(&m["checkpoints"]["points"]) {
                let frame = num(&p["frame"]);
                if frame > a {
                    break;
                }
                if states.is_some() || frame == a {
                    let bytes = store::state(&mut file, p)?;
                    if let Some(out) = &mut states {
                        save_point(out, &mut index, frame, &bytes)?;
                    }
                    if frame == a {
                        fs::write(tmp.join("carry"), bytes)?;
                    }
                }
            }
            ensure!(
                tmp.join("carry").is_file(),
                "missing checkpoint at frame {a}"
            );
        }
        let frames = self.ranges.iter().map(|[a, b]| b - a).sum();
        let block = num(&caps["block"]);
        let input_frames = if block > 0 {
            ensure!(
                self.ranges.len() == 1
                    && a.is_multiple_of(block)
                    && (b == j.frames || b.is_multiple_of(block)),
                "unaligned processor interval"
            );
            j.frames.min(b.saturating_add(num(&caps["lookahead"]))) - a
        } else {
            frames
        };
        let mut task = json!({"input_frames":input_frames,"checkpoint_step":step,"name":self.name,"node":n,"inputs":paths,"widths":widths,"directory":tmp,"root":self.source,"rate":j.rate,
            "frames":j.frames,"start":a,"stop":b,"seed":j.p().get("seed").unwrap_or(&json!(0)),"width":width,"save":save});
        if self.ranges.len() > 1 {
            task["spans"] = json!(self.ranges);
        }
        host(&task)?;
        let layout = read_json(&tmp.join("output.json"))?;
        let channels = num(&layout["channels"]);
        ensure!(
            channels > 0 && caps.get("channels").is_none_or(|v| num(v) == channels),
            "output width differs from declared channels"
        );
        let signal = store::read_npy(&tmp.join("output.npy"), channels, frames, [0, frames])?;
        if let Some(out) = &mut states {
            let mut incoming = fs::File::open(tmp.join("states"))?;
            let mut frame = a.saturating_add(step);
            while frame < j.frames {
                let mut size = [0; 8];
                incoming.read_exact(&mut size)?;
                let size = u64::from_le_bytes(size);
                let mut bytes = Vec::new();
                (&mut incoming).take(size).read_to_end(&mut bytes)?;
                ensure!(bytes.len() as u64 == size, "incomplete checkpoint state");
                save_point(out, &mut index, frame, &bytes)?;
                frame = frame.saturating_add(step);
            }
            ensure!(
                incoming.stream_position()? == incoming.metadata()?.len(),
                "unexpected checkpoint state"
            );
        }
        Ok(Product {
            signal,
            state: None,
            checkpoints: save.then_some(index),
        })
    }
}

impl Product {
    fn new(signal: Signal) -> Self {
        Self {
            signal,
            state: None,
            checkpoints: None,
        }
    }
}

fn save_point(file: &mut fs::File, index: &mut Value, frame: usize, bytes: &[u8]) -> Result<()> {
    let point = json!({"frame":frame,"size":bytes.len(),"offset":file.stream_position()?,"sha256":format!("{:x}",Sha256::digest(bytes))});
    file.write_all(bytes)?;
    index["points"].as_array_mut().unwrap().push(point);
    add(index, "bytes", bytes.len());
    Ok(())
}

fn counts<'a>(job: &'a Job, plan: &Value) -> BTreeMap<&'a str, usize> {
    let mut users = BTreeMap::new();
    for name in &job.order {
        if job.windows.is_empty()
            || matches!(text(&plan["nodes"][name], "action"), "compute" | "full")
        {
            for src in parents(job.node(name)) {
                *users.entry(src).or_insert(0) += 1;
            }
        }
    }
    users
}

pub fn commit(
    job: &Job,
    plan: Value,
    base: Option<&Baseline>,
    host: &mut Host,
    mut storage: Value,
    snapshot_seconds: f64,
) -> Result<Value> {
    let p = job.p();
    let source = job.store.join("projects").join(&job.snapshot);
    let objects = job.store.join("objects");
    let scratch = job.work.join("scratch");
    fs::create_dir_all(&objects)?;
    fs::create_dir(&scratch)?;
    let mut users = counts(job, &plan);
    let mut disposable = BTreeMap::new();
    let mut live = 0;
    let mut results = json!({});
    let stable = identity::recipes(p, &job.order, &job.hashes, &job.environment, false, false)?;
    let keys = identity::recipes(
        p,
        &job.order,
        &job.hashes,
        &job.environment,
        job.fresh,
        true,
    )?;
    for name in &job.order {
        let start = Instant::now();
        job.stage(&format!("node {name}"))?;
        let n = job.node(name);
        let row = &plan["nodes"][name];
        let id = text(&keys, name);
        let dest = objects.join(id);
        let hit = row["action"] == "read";
        let keep = job.keep(name);
        let mut timing = json!({"analyze":0.0,"process":0.0,"publish":0.0});
        let mut recorded = Value::Null;
        let mut account = |key: &str, path: PathBuf, bytes: usize| {
            live += bytes;
            add(&mut storage, "scratch_bytes", bytes);
            storage["peak_scratch_bytes"] = json!(live.max(num(&storage["peak_scratch_bytes"])));
            disposable.insert(key.to_owned(), (path, bytes));
        };
        if !hit {
            let [a, b] = span(row);
            let mut inputs = BTreeMap::new();
            let mut mapped = json!({});
            let kernel = n["op"] == "kernel" && a == 0;
            let opaque = kernel
                && n["capabilities"]["range"] != true
                && n["capabilities"].get("block").is_none();
            for src in parents(n) {
                let info = &results[src];
                let key = text(info, "key");
                let tmp = scratch.join(format!("{key}.npy"));
                // Lend existing NPY files directly. A chunked input to an opaque
                // processor is assembled once, then shared by its consumers.
                if kernel && (tmp.is_file() || info.get("chunks").is_none()) {
                    let path = if tmp.is_file() {
                        tmp
                    } else {
                        objects.join(key).join("audio.npy")
                    };
                    mapped[src] = json!({"path":path,"channels":info["stats"]["channels"]});
                    continue;
                }
                let signal = if tmp.is_file() {
                    store::read_npy(&tmp, num(&info["stats"]["channels"]), job.frames, [a, b])?
                } else {
                    store::signal(&objects.join(key), info, [a, b])?
                };
                if opaque {
                    store::write_npy(&tmp, &signal)?;
                    mapped[src] = json!({"path":tmp,"channels":signal.channels});
                    account(src, tmp, signal.data.len() * 4);
                    continue;
                }
                inputs.insert(src, signal);
            }
            let temp = if keep {
                Some(tempfile::tempdir_in(&objects)?)
            } else {
                None
            };
            let processor = Processor {
                job,
                source: &source,
                base,
                name,
                row,
                ranges: &[[a, b]],
                recipe: &stable[name],
                pending: temp.as_ref().map(|d| d.path()),
                mapped,
            };
            let phase = Instant::now();
            let product = processor.process(&inputs, host)?;
            drop(inputs);
            timing["process"] = json!(phase.elapsed().as_secs_f64());
            let phase = Instant::now();
            let stats = product.signal.stats(job.rate);
            timing["analyze"] = json!(phase.elapsed().as_secs_f64());
            let phase = Instant::now();
            if !keep && users.contains_key(name.as_str()) {
                let path = scratch.join(format!("{id}.npy"));
                store::write_npy(&path, &product.signal)?;
                account(name, path, product.signal.data.len() * 4);
            }
            recorded = store::publish(
                job,
                &dest,
                temp.as_ref(),
                &product,
                stats,
                &stable[name],
                &mut storage,
            )?;
            timing["publish"] = json!(phase.elapsed().as_secs_f64());
        }
        let phase = Instant::now();
        if hit || keep {
            let actual = store::meta(&dest)?;
            store::contract(&actual, n, job.frames, job.rate, &stable[name])?;
            store::verify(&dest, &actual, true)?;
            ensure!(
                hit || actual == recorded,
                "non-deterministic concurrent writers at {name}, set cache=false"
            );
            recorded = actual;
        }
        for src in parents(n) {
            let count = users.get_mut(src).unwrap();
            *count -= 1;
            if *count == 0 {
                if let Some((path, bytes)) = disposable.remove(src) {
                    match fs::remove_file(path) {
                        Ok(()) => live -= bytes,
                        // A user module may keep its read-only mapping until the isolated job exits.
                        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {}
                        Err(e) => return Err(e.into()),
                    }
                }
            }
        }
        timing["verify"] = json!(phase.elapsed().as_secs_f64());
        recorded["key"] = json!(id);
        recorded["cached"] = json!(hit);
        recorded["retained"] = json!(keep);
        recorded["timing"] = timing;
        recorded["seconds"] = json!(start.elapsed().as_secs_f64());
        recorded["computed_frames"] = json!(if hit { 0 } else { job.frames - span(row)[0] });
        if let Some(r) = row.get("resume") {
            recorded["resume"] = r.clone();
        }
        results[name] = recorded;
    }
    Ok(
        json!({"format":"philoop.run/1","snapshot":job.snapshot,"files":job.hashes,"environment":job.environment,
        "rate":job.rate,"frames":job.frames,"snapshot_seconds":snapshot_seconds,"storage":storage,"retain":job.retain,
        "output":p["output"],"targets":job.targets,"nodes":results}),
    )
}

fn open_cached(
    job: &Job,
    base: Option<&Baseline>,
    name: &str,
    row: &Value,
) -> Result<(PathBuf, Value)> {
    let from_base = row["from_base"] == true;
    let store = if from_base {
        &base.context("missing baseline")?.store
    } else {
        &job.store
    };
    let key = row
        .get("object_key")
        .unwrap_or(&row["key"])
        .as_str()
        .context("missing cache key")?;
    ensure!(is_hash(key), "invalid cache key");
    let folder = store.join("objects").join(key);
    let m = store::meta(&folder)?;
    store::contract(
        &m,
        job.node(name),
        job.frames,
        job.rate,
        row.get("base_recipe").unwrap_or(&row["key"]),
    )?;
    if job.request["action"] == "pinned" {
        let pinned = &job.request["pinned"][text(row, "key")];
        if m.get("chunks").is_none() {
            ensure!(
                sha(&folder.join("audio.npy"))? == pinned["sha256"],
                "pinned file changed"
            );
        }
        ensure!(
            m["sha256"] == pinned["sha256"]
                && m["chunks"] == pinned["chunks"]
                && m["stats"] == pinned["stats"],
            "pinned file changed"
        );
    } else {
        store::verify(&folder, &m, false)?;
    }
    if from_base {
        let info = &base.unwrap().manifest["nodes"][name];
        ensure!(
            m["sha256"] == info["sha256"]
                && m["recipe"] == info["recipe"]
                && m["chunks"] == info["chunks"],
            "baseline signal changed"
        );
    }
    Ok((folder, m))
}

// Ordered by exclusive end. A computed span can start inside a prefix
// read (history or checkpoint), but only the read is valid for that demand.
#[derive(Default)]
struct Parts(BTreeMap<usize, Signal>);

impl Parts {
    fn insert(&mut self, end: usize, signal: Signal) -> Result<()> {
        if let Some(first) = self.0.values().next() {
            ensure!(
                first.channels == signal.channels,
                "changed layout across preview windows"
            );
        }
        self.0.insert(end, signal);
        Ok(())
    }

    fn pack(&self, ranges: &[Span]) -> Result<Signal> {
        let first = self.0.values().next().context("missing input signal")?;
        let mut out = Signal::new(first.channels, ranges.iter().map(|[a, b]| b - a).sum())?;
        let mut at = 0;
        for &[a, b] in ranges {
            let (&end, signal) = self
                .0
                .range(b..)
                .next()
                .context("missing preview interval")?;
            let offset = end - signal.frames;
            ensure!(a >= offset, "missing preview context");
            for c in 0..signal.channels {
                out.row_mut(c)[at..at + (b - a)]
                    .copy_from_slice(&signal.row(c)[a - offset..b - offset]);
            }
            at += b - a;
        }
        Ok(out)
    }

    fn unpack(&mut self, ranges: &[Span], signal: Signal) -> Result<()> {
        if ranges.len() == 1 {
            return self.insert(ranges[0][1], signal);
        }
        let mut at = 0;
        for &[a, b] in ranges {
            self.insert(b, signal.slice([at, at + (b - a)])?)?;
            at += b - a;
        }
        Ok(())
    }
}

// Pack just the union of the requested output, once per target. Even
// overlapping and duplicate requests share samples in the return files.
fn clips(windows: &[Span]) -> (Vec<Span>, Vec<Value>) {
    let ranges = planning::union(windows.to_vec());
    let mut offsets = BTreeMap::new();
    let mut offset = 0;
    for &[a, b] in &ranges {
        offsets.insert(a, offset);
        offset += b - a;
    }
    let entries = windows
        .iter()
        .map(|&[a, b]| {
            let (&first, &at) = offsets.range(..=a).next_back().unwrap();
            json!({"start":a,"stop":b,"frames":b-a,"offset":at+(a-first),"stats":{}})
        })
        .collect();
    (ranges, entries)
}

fn output(
    job: &Job,
    name: &str,
    parts: &Parts,
    ranges: &[Span],
    entries: &mut [Value],
) -> Result<()> {
    let packed = parts.pack(ranges)?;
    let mut measured = BTreeMap::<Span, usize>::new();
    for i in 0..entries.len() {
        let at = num(&entries[i]["offset"]);
        let frames = num(&entries[i]["frames"]);
        entries[i]["stats"][name] = if let Some(prior) = measured.insert([at, at + frames], i) {
            entries[prior]["stats"][name].clone()
        } else if frames == packed.frames {
            packed.stats(job.rate)
        } else {
            packed.slice([at, at + frames])?.stats(job.rate)
        };
    }
    if job.retain == "targets" {
        let dest = Path::new(text(&job.request, "destination"));
        for (i, _) in job.targets.iter().enumerate().filter(|(_, s)| *s == name) {
            store::write_npy(&dest.join(format!("{i}.npy")), &packed)?;
        }
    }
    Ok(())
}

pub fn preview(
    job: &Job,
    plan: &mut Value,
    base: Option<&Baseline>,
    host: &mut Host,
) -> Result<Value> {
    let pinned = job.request["action"] == "pinned";
    if pinned
        && fields(&plan["nodes"]).values().any(|r| {
            !matches!(text(r, "op"), "sample" | "mix")
                && !matches!(text(r, "action"), "read" | "skip")
        })
    {
        return Ok(json!({"requires_worker":true}));
    }
    let source = job.work.join("inputs");
    let (copied, waves) = if pinned {
        (0, BTreeSet::new())
    } else {
        store::preview_files(job, plan, &source)?
    };
    let (ranges, mut entries) = clips(&job.windows);
    let mut users = counts(job, plan);
    let mut buffers: BTreeMap<&str, Parts> = BTreeMap::new();
    for name in &job.order {
        let row = &plan["nodes"][name];
        if row["action"] == "skip" {
            continue;
        }
        let phase = Instant::now();
        job.stage(&format!("preview {name}"))?;
        let mut parts = Parts::default();
        let hit = row["action"] == "read";
        let work = spans(row);
        if hit || row.get("prefix_reads").is_some() {
            let (folder, meta) = open_cached(job, base, name, row)?;
            let reads = if hit {
                work.clone()
            } else {
                list(&row["prefix_reads"]).iter().map(interval).collect()
            };
            let mut read = store::reader(&folder, &meta);
            for range in reads {
                parts.insert(range[1], read(range)?)?;
            }
        }
        if !hit {
            let n = job.node(name);
            let source = if n["op"] == "sample" {
                &job.root
            } else {
                &source
            };
            // Share a single exchange of planar inputs and outputs with the
            // host. Native DSP still runs directly on one interval at a time.
            let group = if n["op"] == "kernel" { work.len() } else { 1 };
            for ranges in work.chunks(group) {
                let mut inputs = BTreeMap::new();
                let input = row.get("input_span").map(interval);
                let demand = input.as_ref().map_or(ranges, std::slice::from_ref);
                for src in parents(n) {
                    let data = buffers.get(src).context("missing input signal")?;
                    inputs.insert(src, data.pack(demand)?);
                }
                let product = Processor {
                    job,
                    source,
                    base,
                    name,
                    row,
                    ranges,
                    recipe: &row["key"],
                    pending: None,
                    mapped: json!({}),
                }
                .process(&inputs, host)?;
                parts.unpack(ranges, product.signal)?;
            }
        }
        if job.targets.contains(name) {
            output(job, name, &parts, &ranges, &mut entries)?;
        }
        if users.contains_key(name.as_str()) {
            buffers.insert(name, parts);
        }
        for src in list(&row["dependencies"]) {
            let id = src.as_str().unwrap();
            let count = users.get_mut(id).unwrap();
            *count -= 1;
            if *count == 0 {
                buffers.remove(id);
            }
        }
        plan["nodes"][name]["seconds"] = json!(phase.elapsed().as_secs_f64());
    }
    for name in waves {
        ensure!(
            sha(&job.root.join(&name))? == text(&job.hashes, &name),
            "WAV changed during preview: {name}"
        );
    }
    let mut manifest = json!({"plan":plan,"targets":job.targets,"retain":job.retain,
        "execution":if pinned{"pinned"}else if job.request["standalone"]==true{"standalone"}else{"isolated"},
        "mixer":if pinned{"rust"}else{text(&job.environment["mix"],"backend")},
        "rate":job.rate,"project_frames":job.frames,"copied_input_bytes":copied});
    if job.multi() {
        manifest["clips"] = Value::Array(entries);
    } else {
        let entry = entries[0].as_object_mut().unwrap();
        entry.remove("offset");
        manifest.as_object_mut().unwrap().append(entry);
    }
    Ok(manifest)
}
