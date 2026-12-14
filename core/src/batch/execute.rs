//! One traversal per job. Only custom Python processors and the optional
//! NumPy reference mixer enter the worker callback.
use super::*;
use audio::Signal;
use planning::{span, Baseline};
use project::parents;
use std::io::Seek;
use store::Product;

struct Processor<'a> {
    job: &'a Job,
    source: &'a Path,
    base: Option<&'a Baseline>,
    name: &'a str,
    row: &'a Value,
    recipe: &'a Value,
    pending: Option<&'a Path>,
    mapped: Value,
}

impl Processor<'_> {
    fn process(&self, inputs: &BTreeMap<&str, Signal>, host: &mut Host) -> Result<Product> {
        let j = self.job;
        let n = j.node(self.name);
        let range = span(self.row);
        let op = text(n, "op");
        let mut product = match op {
            "sample" => Product::new(
                audio::Wave::open(&self.source.join(text(&n["files"], "audio")))?
                    .sample(n, j.rate, range)?,
            ),
            "mix"
                if j.environment["mix"]["backend"] != "numpy"
                    || j.request["action"] == "pinned" =>
            {
                Product::new(audio::mix(n, range, inputs)?)
            }
            "patch" => Product::new(audio::patch(n, j.rate, j.frames, inputs)?),
            "plugin" => plugin::process(j, n, self.source, &inputs[text(&n["inputs"], "audio")])?,
            _ => self.foreign(inputs, host)?,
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

    fn foreign(&self, inputs: &BTreeMap<&str, Signal>, host: &mut Host) -> Result<Product> {
        let j = self.job;
        let n = j.node(self.name);
        let [a, b] = span(self.row);
        let dir = tempfile::tempdir_in(&j.work)?;
        let tmp = dir.path();
        let mut paths = self.mapped.clone();
        for (i, (name, input)) in inputs.iter().enumerate() {
            let path = tmp.join(format!("input-{i}.npy"));
            store::write_npy(&path, input)?;
            paths[*name] = json!(path);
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
        let block = num(&caps["block"]);
        if block > 0 {
            ensure!(
                a.is_multiple_of(block) && (b == j.frames || b.is_multiple_of(block)),
                "unaligned processor interval"
            );
        }
        let input_stop = if block == 0 {
            b
        } else {
            j.frames.min(b.saturating_add(num(&caps["lookahead"])))
        };
        host(
            &json!({"input_frames":input_stop-a,"checkpoint_step":step,"name":self.name,"node":n,"inputs":paths,"directory":tmp,"root":self.source,"rate":j.rate,
            "frames":j.frames,"start":a,"stop":b,"seed":j.p().get("seed").unwrap_or(&json!(0)),"width":width,"save":save}),
        )?;
        let layout = read_json(&tmp.join("output.json"))?;
        let channels = num(&layout["channels"]);
        ensure!(
            channels > 0 && caps.get("channels").is_none_or(|v| num(v) == channels),
            "output width differs from declared channels"
        );
        let signal = store::read_npy(&tmp.join("output.npy"), channels, b - a, [0, b - a])?;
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
        if job.span.is_none() || matches!(text(&plan["nodes"][name], "action"), "compute" | "full")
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
            let python = n["op"] == "python" && a == 0;
            let opaque = python
                && n["capabilities"]["range"] != true
                && n["capabilities"].get("block").is_none();
            for src in parents(n) {
                let info = &results[src];
                let key = text(info, "key");
                let tmp = scratch.join(format!("{key}.npy"));
                // Lend existing NPY files directly. A chunked input to an opaque
                // processor is assembled once, then shared by its consumers.
                if python && (tmp.is_file() || info.get("chunks").is_none()) {
                    let path = if tmp.is_file() {
                        tmp
                    } else {
                        objects.join(key).join("audio.npy")
                    };
                    mapped[src] = json!(path);
                    continue;
                }
                let signal = if tmp.is_file() {
                    store::read_npy(&tmp, num(&info["stats"]["channels"]), job.frames, [a, b])?
                } else {
                    store::signal(&objects.join(key), info, [a, b])?
                };
                if opaque {
                    store::write_npy(&tmp, &signal)?;
                    mapped[src] = json!(tmp);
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
        json!({"snapshot":job.snapshot,"files":job.hashes,"environment":job.environment,
        "rate":job.rate,"frames":job.frames,"snapshot_seconds":snapshot_seconds,"storage":storage,"retain":job.retain,
        "output":p["output"],"targets":job.targets,"nodes":results}),
    )
}

fn read_cached(job: &Job, base: Option<&Baseline>, name: &str, row: &Value) -> Result<Signal> {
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
    store::signal(&folder, &m, span(row))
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
    let [start, stop] = job.span.unwrap();
    let mut users = counts(job, plan);
    let mut buffers: BTreeMap<&str, Signal> = BTreeMap::new();
    let mut stats = json!({});
    for name in &job.order {
        let row = &plan["nodes"][name];
        if row["action"] == "skip" {
            continue;
        }
        let phase = Instant::now();
        job.stage(&format!("preview {name}"))?;
        let [a, b] = span(row);
        let signal = if row["action"] == "read" {
            read_cached(job, base, name, row)?
        } else {
            let n = job.node(name);
            let mut inputs = BTreeMap::new();
            let stop = row["input_span"].get(1).map_or(b, num);
            for src in parents(n) {
                let offset = span(&plan["nodes"][src])[0];
                let data = buffers.get(src).context("missing input signal")?;
                inputs.insert(src, data.slice([a - offset, stop - offset])?);
            }
            let source = if n["op"] == "sample" {
                &job.root
            } else {
                &source
            };
            Processor {
                job,
                source,
                base,
                name,
                row,
                recipe: &row["key"],
                pending: None,
                mapped: json!({}),
            }
            .process(&inputs, host)?
            .signal
        };
        if job.targets.contains(name) {
            let clip = signal.slice([start - a, stop - a])?;
            stats[name] = clip.stats(job.rate);
            if job.retain == "targets" {
                for (i, _) in job.targets.iter().enumerate().filter(|(_, s)| *s == name) {
                    store::write_npy(
                        &Path::new(text(&job.request, "destination")).join(format!("{i}.npy")),
                        &clip,
                    )?;
                }
            }
        }
        if users.contains_key(name.as_str()) {
            buffers.insert(name, signal);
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
    Ok(
        json!({"plan":plan,"targets":job.targets,"retain":job.retain,"stats":stats,
        "execution":if pinned{"pinned"}else if job.request["standalone"]==true{"standalone"}else{"isolated"},
        "mixer":if pinned{"rust"}else{text(&job.environment["mix"],"backend")},
        "rate":job.rate,"start":start,"stop":stop,"frames":stop-start,"project_frames":job.frames,"copied_input_bytes":copied}),
    )
}
