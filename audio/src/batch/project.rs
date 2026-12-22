//! Validation happens before looking up any files, even on unused branches.
use super::*;
use std::collections::BTreeSet;

pub fn dependencies(n: &Value) -> impl Iterator<Item = &str> {
    fields(&n["files"])
        .values()
        .filter_map(Value::as_str)
        .chain(n.get("source").and_then(Value::as_str))
}

pub fn files(p: &Value) -> BTreeSet<&str> {
    fields(&p["nodes"])
        .values()
        .flat_map(dependencies)
        .chain(fields(&p["attachments"]).values().filter_map(Value::as_str))
        .collect()
}

pub fn parents(n: &Value) -> BTreeSet<&str> {
    fields(&n["inputs"])
        .values()
        .filter_map(Value::as_str)
        .collect()
}

fn object(v: &Value) -> Result<&Map> {
    let map = v.as_object().context("expected an object")?;
    ensure!(
        map.keys().all(|k| !k.is_empty()),
        "expected nonempty string keys"
    );
    Ok(map)
}

fn only(v: &Value, names: &[&str]) -> Result<()> {
    for k in object(v)?.keys() {
        ensure!(names.contains(&k.as_str()), "unexpected field {k}");
    }
    Ok(())
}

fn relative(v: &Value) -> Result<()> {
    let name = v.as_str().unwrap_or_default();
    ensure!(
        !name.contains(['\\', ':', '\0'])
            && !name.eq_ignore_ascii_case("project.json")
            && name.split('/').all(|p| !matches!(p, "" | "." | "..")),
        "expected a project-relative file path with forward slashes: {name}"
    );
    #[cfg(windows)]
    ensure!(
        !name.split('/').any(|p| p.ends_with([' ', '.'])),
        "ambiguous Windows filename {name}"
    );
    Ok(())
}

// Opaque payloads may use arbitrary integers. Values consumed as DSP
// controls must be representable by the engine.
fn number(v: &Value) -> bool {
    v.as_f64().is_some_and(f64::is_finite)
}

fn caps(c: &Value) -> Result<()> {
    for (key, v) in object(c)? {
        match key.as_str() {
            "range" | "event_causal" => ensure!(v.is_boolean(), "{key} must be boolean"),
            "channels" | "block" | "checkpoint_every" => {
                ensure!(v.as_u64().is_some_and(|x| x > 0), "invalid {key}")
            }
            "history" | "lookahead" => ensure!(v.as_u64().is_some(), "invalid {key}"),
            _ => bail!("unknown processor capability {key}"),
        }
    }
    let block = c.get("block").is_some();
    let range = c["range"] == true;
    ensure!(
        !block || !range,
        "block and range=true are mutually exclusive"
    );
    ensure!(
        block || c.get("checkpoint_every").is_none(),
        "checkpoint_every requires block"
    );
    ensure!(
        range || (c.get("history").is_none() && c.get("event_causal").is_none()),
        "history and event_causal require range=true"
    );
    ensure!(
        block || range || c.get("lookahead").is_none(),
        "lookahead requires range=true or block"
    );
    Ok(())
}

fn graph(g: &Value) -> Result<usize> {
    only(g, &["nodes", "outputs"])?;
    let nodes = object(&g["nodes"])?;
    ensure!(
        (1..=1024).contains(&nodes.len()),
        "expected 1 to 1024 patch nodes"
    );
    for (k, n) in nodes {
        ensure!(k.len() <= 128, "patch IDs may use at most 128 UTF-8 bytes");
        object(n)?;
        ensure!(
            matches!(
                text(n, "op"),
                "input"
                    | "backing"
                    | "control"
                    | "sine"
                    | "add"
                    | "mul"
                    | "sub"
                    | "tanh"
                    | "abs"
                    | "sin"
                    | "lowpass"
                    | "biquad"
                    | "delay"
            ),
            "unknown patch op at {k}"
        );
    }
    let outputs = list(&g["outputs"]);
    ensure!(
        (1..=256).contains(&outputs.len())
            && outputs
                .iter()
                .all(|x| x.as_str().is_some_and(|s| nodes.contains_key(s))),
        "expected patch outputs naming graph nodes"
    );
    Ok(outputs.len())
}

fn intervals(v: &Value, frames: usize, width: usize) -> Result<()> {
    let mut end = 0;
    for part in v.as_array().context("expected list of intervals")? {
        let valid = list(part).len() == width && list(part).iter().all(|x| x.as_u64().is_some());
        ensure!(
            valid
                && end <= num(&part[0])
                && num(&part[0]) < num(&part[1])
                && num(&part[1]) <= frames,
            "expected ordered disjoint intervals"
        );
        end = num(&part[1]);
    }
    Ok(())
}

fn patch(n: &Value, frames: usize) -> Result<()> {
    ensure!(
        fields(&n["inputs"])
            .keys()
            .all(|s| matches!(s.as_str(), "input" | "backing")),
        "patch accepts only input and backing ports"
    );
    if let Some(gaps) = n.get("input_gaps") {
        intervals(gaps, frames, 2)?;
        ensure!(
            list(gaps).is_empty()
                || (list(gaps).len() <= 65536 && n["inputs"].get("input").is_some()),
            "invalid input gaps"
        );
    }
    let mut g = &n["graph"];
    let width = graph(g)?;
    let mut ready = 0;
    let mut last = 0;
    if let Some(edits) = n.get("edits") {
        ensure!(
            edits.is_array() && list(edits).len() <= 65536,
            "invalid patch edits"
        );
        for e in list(edits) {
            let at = num(&e["frame"]);
            ensure!(
                e["frame"].is_u64() && last <= at && at < frames,
                "expected nondecreasing patch frames within timeline"
            );
            last = at;
            match text(e, "op") {
                "set" => {
                    only(e, &["op", "frame", "node", "value", "ramp"])?;
                    ensure!(
                        g["nodes"][text(e, "node")]["op"] == "control"
                            && number(&e["value"])
                            && e.get("ramp").is_none_or(Value::is_u64),
                        "expected a control, numeric value and optional ramp"
                    );
                }
                "replace" => {
                    only(e, &["op", "frame", "graph", "fade"])?;
                    ensure!(
                        e["fade"].is_u64() && at >= ready,
                        "expected nonoverlapping replacements with fade"
                    );
                    g = &e["graph"];
                    let count = graph(g)?;
                    ensure!(
                        count == 1 || count == width,
                        "replacement must have one or {width} outputs"
                    );
                    ready = at.saturating_add(num(&e["fade"]).max(1));
                }
                _ => bail!("expected a set or replace edit"),
            }
        }
    }
    Ok(())
}

fn node(n: &Value, nodes: &Map, frames: usize) -> Result<()> {
    let op = text(n, "op");
    let extra: &[&str] = match op {
        "kernel" => &["source", "function", "events", "capabilities"],
        "plugin" => &["path", "index", "binary_sha256", "events", "tempo", "meter"],
        "pact" => &[
            "events",
            "state",
            "view",
            "tempo",
            "meter",
            "track",
            "render_mode",
        ],
        "patch" => &["graph", "edits", "input_gaps"],
        "sample" | "mix" => &[],
        _ => bail!("unknown op {op}"),
    };
    for key in object(n)?.keys() {
        match key.as_str() {
            "inputs" => {
                object(&n[key])?;
            }
            "op" => {}
            "cache" => ensure!(n[key].is_boolean(), "cache must be boolean"),
            "params" | "automation" | "files" if op != "patch" => {
                object(&n[key])?;
            }
            other => ensure!(extra.contains(&other), "unknown field {other}"),
        }
    }
    let (ports, params, curves, files) = (
        fields(&n["inputs"]),
        fields(&n["params"]),
        fields(&n["automation"]),
        fields(&n["files"]),
    );
    for path in files.values() {
        relative(path)?;
    }
    for src in ports.values() {
        ensure!(
            src.as_str().is_some_and(|s| nodes.contains_key(s)),
            "missing input node {src}"
        );
    }
    for (name, c) in curves {
        only(c, &["mode", "points"])?;
        ensure!(
            matches!(text(c, "mode"), "linear" | "step") && !list(&c["points"]).is_empty(),
            "{name}: expected step/linear curve with points"
        );
        let mut lower = 0;
        for p in list(&c["points"]) {
            ensure!(
                list(p).len() == 2
                    && p[0].is_u64()
                    && (lower..frames).contains(&num(&p[0]))
                    && number(&p[1]),
                "{name}: expected increasing [frame, value] in range"
            );
            lower = num(&p[0]) + 1;
        }
    }
    let mut controls = params.keys().chain(curves.keys());
    match op {
        "kernel" => {
            relative(&n["source"])?;
            if let Some(c) = n.get("capabilities") {
                caps(c)?;
            }
            ensure!(
                n.get("function").is_none_or(Value::is_string),
                "expected function name"
            );
            if let Some(events) = n.get("events") {
                for e in events.as_array().context("expected events list")? {
                    object(e)?;
                    ensure!(
                        e["frame"].is_u64() && num(&e["frame"]) < frames,
                        "event frame outside timeline"
                    );
                }
            }
        }
        "sample" => {
            ensure!(
                ports.is_empty()
                    && files.len() == 1
                    && files.contains_key("audio")
                    && curves.keys().all(|k| k == "gain"),
                "sample requires files.audio and only gain is automatable"
            );
            if let Some(parts) = params.get("slices") {
                intervals(parts, frames, 3)?;
                ensure!(
                    params.keys().all(|k| k == "slices" || k == "gain"),
                    "cannot combine slices with start, offset or speed"
                );
            } else {
                for k in ["start", "offset"] {
                    ensure!(
                        params.get(k).is_none_or(Value::is_u64),
                        "{k} is a nonnegative frame number"
                    );
                }
            }
            ensure!(
                params.iter().all(|(k, v)| k == "slices"
                    || (matches!(k.as_str(), "gain" | "offset" | "speed" | "start") && number(v))),
                "invalid sample parameters"
            );
        }
        "mix" => ensure!(
            !ports.is_empty()
                && files.is_empty()
                && controls.all(|k| ports.contains_key(k))
                && params.values().all(number),
            "expected input ports and matching gain controls"
        ),
        "plugin" => {
            crate::pact::Tempo::read(n.get("tempo"), n.get("meter"))?;
            let path = Path::new(text(n, "path"));
            let valid_ext = path.extension().and_then(|s| s.to_str()).is_some_and(|e| {
                e.eq_ignore_ascii_case("clap")
                    || e.eq_ignore_ascii_case("vst3")
                    || (e.eq_ignore_ascii_case("so")
                        && path.ancestors().any(|a| {
                            a.extension()
                                .is_some_and(|ae| ae.eq_ignore_ascii_case("vst3"))
                        }))
            }) || path.ancestors().any(|a| {
                a.extension().is_some_and(|ae| {
                    ae.eq_ignore_ascii_case("clap") || ae.eq_ignore_ascii_case("vst3")
                })
            });
            ensure!(
                (ports.is_empty() || (ports.len() == 1 && ports.contains_key("audio")))
                    && files.keys().all(|k| k == "state")
                    && path.is_absolute()
                    && valid_ext
                    && n.get("index").is_none_or(Value::is_u64),
                "expected optional inputs.audio, absolute plugin path and valid index"
            );
            if let Some(events) = n.get("events") {
                for e in events.as_array().context("expected events list")? {
                    object(e)?;
                    ensure!(
                        e["frame"].is_u64() && num(&e["frame"]) < frames,
                        "event frame outside timeline"
                    );
                }
            }
            ensure!(
                n.get("binary_sha256")
                    .is_none_or(|v| v.as_str().is_some_and(is_hash)),
                "invalid plugin digest"
            );
            ensure!(
                controls
                    .all(|s| s.bytes().all(|c| c.is_ascii_digit())
                        && (s == "0" || !s.starts_with('0')))
                    && curves.values().all(|c| c["mode"] == "step")
                    && params.values().all(number),
                "plugin needs numeric IDs, numeric values and step automation"
            );
        }
        "pact" => {
            ensure!(
                (ports.is_empty() || (ports.len() == 1 && ports.contains_key("audio")))
                    && files.len() == 1
                    && files.contains_key("bundle"),
                "pact requires files.bundle and optional inputs.audio"
            );
            if let Some(events) = n.get("events") {
                for e in events.as_array().context("expected events list")? {
                    object(e)?;
                    ensure!(
                        e["frame"].is_u64() && num(&e["frame"]) < frames,
                        "event frame outside timeline"
                    );
                }
            }
            ensure!(
                n.get("state").is_none_or(Value::is_object),
                "pact state must be a JSON object"
            );
            ensure!(
                n.get("view").is_none_or(|v| v.is_string() || v.is_object()),
                "pact view must be a view id string or OAC ViewSpec object"
            );
            crate::pact::Tempo::read(n.get("tempo"), n.get("meter"))?;
            if let Some(track) = n.get("track") {
                serde_json::from_value::<pact_spec::TrackInfo>(track.clone())
                    .context("pact track must be a PACT track record")?;
            }
            ensure!(
                n.get("render_mode")
                    .is_none_or(|m| m == "offline" || m == "realtime"),
                "pact render_mode must be realtime or offline"
            );
            ensure!(
                curves.values().all(|c| c["mode"] == "step")
                    && params.values().all(|v| number(v) || v.is_boolean()),
                "pact needs numeric/boolean param values and step automation"
            );
        }
        "patch" => patch(n, frames)?,
        _ => unreachable!(),
    }
    Ok(())
}

pub fn validate(p: &Value, targets: &[String]) -> Result<Vec<String>> {
    validate_nodes(p, targets, |_, _| Ok(false))
}

/// Check the same ports, paths, targets and cycles for a score with
/// host-owned nodes. The host validates those bodies during compilation.
/// This does not make them executable through Batch.
pub fn validate_nodes(
    p: &Value,
    targets: &[String],
    host: impl Fn(&str, &Value) -> Result<bool>,
) -> Result<Vec<String>> {
    only(
        p,
        &[
            "format",
            "rate",
            "frames",
            "seed",
            "output",
            "nodes",
            "metadata",
            "attachments",
        ],
    )?;
    ensure!(
        p["format"] == "philoop.graph/1" && p["metadata"].get("philoop").is_none(),
        "expected philoop.graph/1 without a revision seal"
    );
    for key in ["rate", "frames"] {
        ensure!(num(&p[key]) > 0, "invalid {key}");
    }
    ensure!(
        p.get("seed")
            .is_none_or(|v| v.is_number() && v.to_string().bytes().all(|x| x.is_ascii_digit())),
        "invalid seed"
    );
    if let Some(a) = p.get("attachments") {
        for x in object(a)?.values() {
            relative(x)?;
        }
    }
    let nodes = object(&p["nodes"])?;
    ensure!(
        nodes.contains_key(text(p, "output")),
        "output must name a node"
    );
    for (name, n) in nodes {
        if host(name, n)? {
            if let Some(ports) = n.get("inputs") {
                for src in object(ports)?.values() {
                    ensure!(
                        src.as_str().is_some_and(|s| nodes.contains_key(s)),
                        "missing input node {src}"
                    );
                }
            }
        } else {
            node(n, nodes, num(&p["frames"])).with_context(|| name.clone())?;
        }
    }
    ensure!(!targets.is_empty(), "targets must be a nonempty list");
    let mut done = BTreeSet::new();
    let mut active = BTreeSet::new();
    let mut order = Vec::new();
    // Validate unreachable cycles too. Only the first walk contributes to the execution order.
    for (roots, selected) in [
        (targets.iter().collect::<Vec<_>>(), true),
        (nodes.keys().collect(), false),
    ] {
        for root in roots {
            let mut stack = vec![(root.as_str(), false)];
            while let Some((id, exit)) = stack.pop() {
                if done.contains(id) {
                    continue;
                }
                if exit {
                    active.remove(id);
                    done.insert(id);
                    if selected {
                        order.push(id.to_owned());
                    }
                } else {
                    let n = nodes
                        .get(id)
                        .with_context(|| format!("unknown target: {id}"))?;
                    ensure!(
                        active.insert(id),
                        "routing cycle at {id}, put feedback inside a processor"
                    );
                    stack.push((id, true));
                    stack.extend(parents(n).into_iter().rev().map(|s| (s, false)));
                }
            }
        }
    }
    Ok(order)
}

/// User outputs must not modify archived projects, even when the store is
/// renamed. Check the resolved directory as well as missing lexical parents.
pub fn editable(path: &Path) -> Result<()> {
    let full = std::path::absolute(path)?;
    let check = |dir: &Path| -> Result<()> {
        ensure!(
            !dir.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(".philoop"))
                && !dir.join(super::collection::MARKER).try_exists()?,
            "Check out the snapshot in a writable song folder first."
        );
        Ok(())
    };
    for dir in full.ancestors().skip(1) {
        check(dir)?;
        if dir.try_exists()? {
            for parent in dir.canonicalize()?.ancestors() {
                check(parent)?;
            }
            break;
        }
    }
    Ok(())
}

/// Walk past missing directories, but never past a file or dangling link.
pub(super) fn output_parent(mut parent: &Path) -> Result<&Path> {
    loop {
        match parent.symlink_metadata() {
            Ok(_) => {
                ensure!(
                    parent.metadata()?.is_dir(),
                    "WAV parent must be a directory"
                );
                return Ok(parent);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                parent = parent.parent().context("missing WAV root")?;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

fn output_key(dest: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(dest)?;
    let parent = path.parent().context("missing WAV parent")?;
    let existing = output_parent(parent)?;
    let mut key = existing.canonicalize()?;
    for part in parent.strip_prefix(existing)?.components() {
        if part == std::path::Component::ParentDir {
            key.pop();
        } else {
            key.push(part);
        }
    }
    key.push(path.file_name().context("missing WAV filename")?);
    #[cfg(windows)]
    let key = PathBuf::from(key.to_string_lossy().to_lowercase());
    Ok(key)
}

/// Check the entire output set before creating any store, snapshot or WAV.
/// Include the prospective store even when its marker does not exist yet.
pub fn wav_destinations(
    store: Option<&Path>,
    destinations: &[PathBuf],
    replace: bool,
) -> Result<()> {
    let store = store.map(output_key).transpose()?;
    let mut seen = BTreeSet::new();
    for dest in destinations {
        editable(dest)?;
        let key = output_key(dest)?;
        if let Some(root) = &store {
            ensure!(
                !key.starts_with(root) && !root.starts_with(&key),
                "WAV must be outside the render store"
            );
        }
        ensure!(
            seen.insert(key),
            "use a different --wav path for each window"
        );
        match dest.symlink_metadata() {
            Ok(meta) => {
                ensure!(replace && meta.is_file(), "WAV destination already exists");
                ensure!(
                    !meta.permissions().readonly(),
                    "WAV destination is read-only"
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        if !replace {
            let absolute = std::path::absolute(dest)?;
            ensure!(
                absolute.parent().is_some_and(Path::is_dir),
                "missing WAV parent"
            );
        }
    }
    for path in &seen {
        ensure!(
            !path.ancestors().skip(1).any(|p| seen.contains(p)),
            "a WAV file cannot also be an output directory"
        );
    }
    Ok(())
}

/// The trusted load/save API uses the same decoder and graph contract.
pub(super) fn dispatch(r: &Value) -> Result<Value> {
    let path = Path::new(text(r, "path"));
    match text(r, "action") {
        "project_relative" => {
            relative(&r["name"])?;
            Ok(r["name"].clone())
        }
        "project_files" => Ok(json!(files(&r["project"]))),
        "project_dependencies" => Ok(json!(dependencies(&r["node"]).collect::<Vec<_>>())),
        "load_project" => {
            let p = read_json(path)?;
            validate(&p, &[text(&p, "output").to_owned()])?;
            Ok(p)
        }
        "save_project" => {
            let p = &r["project"];
            validate(p, &[text(p, "output").to_owned()])?;
            editable(path)?;
            let parent = path.parent().context("missing project filename")?;
            fs::create_dir_all(parent)?;
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer_pretty(&mut tmp, p)?;
            writeln!(tmp)?;
            editable(path)?;
            tmp.persist_noclobber(path)?;
            Ok(json!(true))
        }
        _ => unreachable!(),
    }
}
