//! Manifest ownership, verified reads and editable copies.
use super::*;

/// Verify without executing source code or opening any external plugin.
pub(super) fn check_run(m: &Value) -> Result<()> {
    ensure!(
        m["format"] == "philoop.run/1"
            && m["environment"]["mix_port_order"] == "sorted-v1"
            && m["files"].is_object()
            && matches!(m["retain"].as_str(), Some("all" | "targets" | "metrics"))
            && m["nodes"]
                .as_object()
                .is_some_and(|nodes| nodes.values().all(|i| i["retained"].is_boolean())),
        "expected a philoop.run/1 manifest"
    );
    Ok(())
}
pub(super) fn layout(
    p: &Value,
    m: &Value,
    mut metadata: impl FnMut(&str) -> Result<Value>,
) -> Result<Value> {
    check_run(m)?;
    let snapshot = text(m, "snapshot");
    let targets: Vec<String> = serde_json::from_value(m["targets"].clone())?;
    let order = project::validate(p, &targets)?;
    ensure!(
        ["frames", "rate", "output"].iter().all(|&k| p[k] == m[k])
            && fields(&m["nodes"]).len() == order.len(),
        "run differs from snapshot"
    );
    ensure!(
        identity::digest(&json!([p, m["files"]]))? == snapshot
            && project::files(p) == fields(&m["files"]).keys().map(String::as_str).collect(),
        "snapshot project changed"
    );
    let keys = identity::recipes(p, &order, &m["files"], &m["environment"], false, false)?;
    let policy = text(m, "retain");
    for name in &order {
        let info = &m["nodes"][name];
        let key = text(info, "key");
        ensure!(is_hash(key), "invalid object identifier");
        let keep = policy == "all" || (policy == "targets" && targets.contains(name));
        ensure!(info["retained"] == keep, "invalid run retention");
        if p["nodes"][name]["op"] == "patch" {
            ensure!(
                is_hash(text(&m["environment"], "patch_sha256")),
                "missing patch identity"
            );
        }
        if !keys[name].is_null() {
            ensure!(
                info.get("recipe").unwrap_or(&info["key"]) == &keys[name],
                "object recipe differs from node: {name}"
            );
        }
        if !keep {
            continue;
        }
        let meta = metadata(key)?;
        ensure!(
            info.get("checkpoints") == meta.get("checkpoints"),
            "checkpoint metadata changed: {name}"
        );
        for k in ["stats", "chunks", "sha256", "state_sha256", "recipe"] {
            ensure!(
                info.get(k) == meta.get(k),
                "object metadata changed: {name}"
            );
        }
        store::contract(
            &meta,
            &p["nodes"][name],
            num(&p["frames"]),
            num(&p["rate"]),
            &keys[name],
        )?;
    }
    Ok(keys)
}
pub fn verify(manifest: &Path, export: Option<&Path>, node: Option<&str>) -> Result<()> {
    let store = manifest
        .parent()
        .and_then(Path::parent)
        .context("invalid manifest path")?;
    let m = read_json(manifest)?;
    verify_manifest(
        store,
        &m,
        export.map(|path| (path, false, false)),
        node,
        None,
    )?;
    Ok(())
}

pub fn export(
    manifest: &Path,
    path: &Path,
    node: Option<&str>,
    pcm16: bool,
    replace: bool,
) -> Result<()> {
    let store = manifest
        .parent()
        .and_then(Path::parent)
        .context("invalid manifest path")?;
    verify_manifest(
        store,
        &read_json(manifest)?,
        Some((path, pcm16, replace)),
        node,
        None,
    )?;
    Ok(())
}

// The shared store lock must cover validation and subsequent use of the
// admitted project. Verify each retained payload once, including any state
// and checkpoints, even for a plan that would recompute that signal.
pub(super) fn verify_locked(
    store: &Path,
    m: &Value,
    mut stamps: Option<&mut Map>,
) -> Result<(Value, Value)> {
    check_run(m)?;
    let snapshot = text(m, "snapshot");
    ensure!(is_hash(snapshot), "invalid snapshot");
    let root = store.join("projects").join(snapshot);
    let p = read_json(&root.join("project.json"))?;
    let mut retained = BTreeMap::new();
    let keys = layout(&p, m, |key| {
        let folder = store.join("objects").join(key);
        let meta = store::meta(&folder)?;
        retained.insert(folder, meta.clone());
        Ok(meta)
    })?;
    for (name, h) in fields(&m["files"]) {
        let path = root.join(name);
        if let Some(files) = stamps.as_mut() {
            files.insert(name.clone(), stamp(&path)?);
        }
        ensure!(sha(&path)? == *h, "snapshot input changed: {name}");
    }
    for (folder, meta) in retained {
        store::verify(&folder, &meta, true)?;
    }
    Ok((p, keys))
}

// The caller passes its in-memory manifest so alterations cannot be masked by reopening the file.
fn verify_manifest(
    store: &Path,
    m: &Value,
    export: Option<(&Path, bool, bool)>,
    node: Option<&str>,
    stamps: Option<&mut Map>,
) -> Result<Value> {
    let _guard = collection::lock(store, false, false)?.context("unrecognized store")?;
    let (p, keys) = verify_locked(store, m, stamps)?;
    if let Some((path, pcm, replace)) = export {
        let info = &m["nodes"][node.unwrap_or(m["targets"][0].as_str().context("missing target")?)];
        ensure!(
            info.is_object() && info["retained"] == true,
            "unknown or unretained signal"
        );
        let folder = store.join("objects").join(text(info, "key"));
        let signal = store::signal(&folder, info, [0, num(&p["frames"])])?;
        audio::write_wave_as(path, num(&p["rate"]), &signal, pcm, replace)?;
    }
    Ok(keys)
}

/// Publish only after the renderer and any disposable worker have completed.
pub fn publish(store: &Path, manifest: &Value) -> Result<PathBuf> {
    check_run(manifest)?;
    let _guard = collection::lock(store, false, false)?.context("unrecognized store")?;
    project::editable(store)?;
    let runs = store.join("runs");
    fs::create_dir_all(&runs)?;
    let path = runs.join(format!("{}.json", uuid::Uuid::new_v4().simple()));
    let mut temp = tempfile::Builder::new()
        .prefix(".")
        .suffix(".tmp")
        .tempfile_in(&runs)?;
    serde_json::to_writer(&mut temp, manifest)?;
    project::editable(store)?;
    temp.persist_noclobber(&path)?;
    Ok(path)
}

/// Copy, never link, every editable input. Each alias gets an independent file.
pub fn checkout(store: &Path, m: &Value, destination: &Path) -> Result<PathBuf> {
    project::editable(destination)?;
    verify_manifest(store, m, None, None, None)?;
    let root = store.join("projects").join(text(m, "snapshot"));
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir(destination)?;
    for name in
        std::iter::once("project.json").chain(fields(&m["files"]).keys().map(String::as_str))
    {
        let dest = destination.join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        let mut output = fs::File::create_new(dest)?;
        std::io::copy(&mut fs::File::open(root.join(name))?, &mut output)?;
    }
    Ok(destination.join("project.json"))
}

// Validate metadata before using any dimensions, offsets or chunk names supplied by the caller.
pub fn read_bytes(request: &Value, mut send: impl FnMut(u32, &[u8]) -> i32) -> Result<i32> {
    let key = text(&request["info"], "key");
    ensure!(is_hash(key), "invalid object identifier");
    let folder = Path::new(text(request, "store")).join("objects").join(key);
    let info = &request["info"];
    ensure!(info["retained"] != false, "signal was not retained");
    let _guard = collection::lock(Path::new(text(request, "store")), false, false)?;
    let meta = store::meta(&folder)?;
    if request["action"] == "read_state" {
        ensure!(
            meta.get("state_sha256") == info.get("state_sha256"),
            "state metadata changed"
        );
        if let Some(hash) = meta.get("state_sha256") {
            let bytes = fs::read(folder.join("state.bin"))?;
            ensure!(
                *hash == format!("{:x}", Sha256::digest(&bytes)),
                "corrupt object: state changed"
            );
            return Ok(send(4, &bytes));
        }
        return Ok(send(0, b"false"));
    }
    if request["action"] == "checkpoint" {
        ensure!(
            meta.get("checkpoints") == info.get("checkpoints"),
            "checkpoint metadata changed"
        );
        let Some(point) = list(&meta["checkpoints"]["points"])
            .iter()
            .find(|p| p["frame"] == request["frame"])
        else {
            return Ok(send(
                5,
                format!("no checkpoint at frame {}", request["frame"]).as_bytes(),
            ));
        };
        let mut file = fs::File::open(folder.join("checkpoints.bin"))?;
        return Ok(send(4, &store::state(&mut file, point)?));
    }
    ensure!(
        ["sha256", "chunks", "stats"]
            .iter()
            .all(|&k| meta.get(k) == info.get(k)),
        "object metadata changed: {}",
        text(request, "name")
    );
    let start = request["start"]
        .as_u64()
        .context("invalid start")?
        .try_into()?;
    let stop = num(&request["stop"]);
    ensure!(
        start < stop && stop <= num(&meta["stats"]["frames"]),
        "expected 0 <= start < stop <= project frames"
    );
    if meta.get("chunks").is_none() {
        return Ok(send(0, &serde_json::to_vec(&folder.join("audio.npy"))?));
    }
    let data = store::signal(&folder, &meta, [start, stop])?;
    Ok(send(4, bytemuck::cast_slice(&data.data)))
}

fn declarations(req: &Value) -> Result<Value> {
    let p = &req["project"];
    let targets: Vec<String> = if req["targets"].is_null() {
        vec![text(p, "output").to_owned()]
    } else {
        serde_json::from_value(req["targets"].clone())?
    };
    let order = project::validate(p, &targets)?;
    let selected: BTreeSet<_> = order.iter().collect();
    let mut ops = BTreeSet::new();
    let mut code = Vec::new();
    for (name, node) in fields(&p["nodes"]) {
        let op = text(node, "op");
        ops.insert(op);
        if matches!(op, "kernel" | "processor" | "plugin") {
            code.push(json!({"node":name,"op":op,"selected":selected.contains(name),
                "path":node.get("source").unwrap_or(&node["path"]), "files":fields(&node["files"])}));
        }
    }
    Ok(
        json!({"policy":"inspect","executed":false,"project_sha256":identity::digest(p)?,
        "rate":p["rate"],"frames":p["frames"],"order":order,"files":project::files(p),
        "attachments":fields(&p["attachments"]),"executable":code,"declared_ops":ops,
        "warning":"Declarations only. Files and undeclared imports have not been reviewed."}),
    )
}

fn scan(req: &Value) -> Result<Value> {
    let mut dirs: Vec<PathBuf> = serde_json::from_value(req["directories"].clone())?;
    if dirs.is_empty() {
        let home = std::env::home_dir();
        if cfg!(windows) {
            let common = std::env::var_os("COMMONPROGRAMFILES")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("C:/Program Files/Common Files"));
            for base in
                std::iter::once(common).chain(home.map(|h| h.join("AppData/Local/Programs/Common")))
            {
                dirs.extend([base.join("CLAP"), base.join("VST3")]);
            }
        } else if cfg!(target_os = "macos") {
            for base in std::iter::once(PathBuf::from("/")).chain(home) {
                let root = base.join("Library/Audio/Plug-Ins");
                dirs.extend([root.join("CLAP"), root.join("VST3")]);
            }
        } else {
            if let Some(home) = home {
                dirs.extend([home.join(".clap"), home.join(".vst3")]);
            }
            for root in [Path::new("/usr/lib"), Path::new("/usr/local/lib")] {
                dirs.extend([root.join("clap"), root.join("vst3")]);
            }
        }
    }
    let mut found = BTreeSet::new();
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if entry.metadata()?.file_attributes() & 0x400 != 0 {
                        continue;
                    }
                }
                dirs.push(path);
            } else if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("vst3") || s.eq_ignore_ascii_case("clap"))
                && path.is_file()
            {
                // Retain ordinary Windows spelling and resolve file links in the caller.
                found.insert(std::path::absolute(path)?);
            }
        }
    }
    Ok(json!(found))
}

// A hard link into a second revision can change ctime without changing
// samples. Rehash a changed file and accept it only if it stayed stable.
fn stamp(path: &Path) -> Result<Value> {
    let file = collection::open_plain().open(path)?;
    let m = file.metadata()?;
    ensure!(m.is_file(), "invalid pinned file");
    let (volume, index, _) = collection::identity(&file)?;
    #[cfg(unix)]
    let change = {
        use std::os::unix::fs::MetadataExt;
        json!([m.ctime(), m.ctime_nsec()])
    };
    #[cfg(windows)]
    let change = {
        use std::os::windows::fs::MetadataExt;
        json!(m.creation_time())
    };
    let modified = m
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_else(
            |e| -(e.duration().as_nanos() as i128),
            |t| t.as_nanos() as i128,
        );
    Ok(json!([
        volume,
        index.to_string(),
        m.len(),
        modified,
        change
    ]))
}

fn pinned_inputs(req: &Value) -> Result<Value> {
    let p = &req["project"];
    project::validate(p, &[text(p, "output").to_owned()])?;
    let root = Path::new(text(req, "root"));
    let mut hashes = json!({});
    let mut updates = json!({});
    for name in project::files(p) {
        let hash = req["files"]
            .get(name)
            .with_context(|| format!("{name} is not pinned, use standalone preview"))?;
        let path = root.join(name);
        let current = stamp(&path)?;
        if current != req["stamps"][name] {
            ensure!(
                *hash == sha(&path)? && current == stamp(&path)?,
                "pinned file changed: {name}"
            );
            updates[name] = current;
        }
        hashes[name] = hash.clone();
    }
    Ok(json!({"hashes":hashes,"updates":updates}))
}

pub(super) fn dispatch(req: &Value) -> Result<Value> {
    let m = &req["manifest"];
    let store = Path::new(text(req, "store"));
    match text(req, "action") {
        "open_run" => {
            let path = Path::new(text(req, "path"));
            let store = path
                .parent()
                .and_then(Path::parent)
                .context("invalid manifest location")?;
            let _guard = collection::lock(store, false, false)?;
            let manifest = read_json(path)?;
            check_run(&manifest)?;
            let snapshot = text(&manifest, "snapshot");
            ensure!(
                is_hash(snapshot)
                    && manifest["nodes"].is_object()
                    && fields(&manifest["nodes"])
                        .values()
                        .all(|node| is_hash(text(node, "key"))),
                "invalid object identifier"
            );
            Ok(
                json!({"project":store.join("projects").join(snapshot).join("project.json"),"manifest":manifest}),
            )
        }
        "declarations" => declarations(req),
        "scan" => scan(req),
        "pinned_inputs" => pinned_inputs(req),
        "publish" => Ok(json!(publish(store, m)?)),
        "checkout" => {
            let _guard = collection::lock(store, false, false)?;
            Ok(json!(checkout(
                store,
                m,
                Path::new(text(req, "directory"))
            )?))
        }
        "verify" => {
            let mut stamps = Map::new();
            let recipes = verify_manifest(
                store,
                m,
                None,
                None,
                req.get("environment").map(|_| &mut stamps),
            )?;
            let Some(env) = req.get("environment") else {
                return Ok(json!(true));
            };
            let mut pinned = json!({});
            if identity::current(env.clone()) == identity::environment(&m["environment"], "") {
                for (name, info) in fields(&m["nodes"]) {
                    if let Some(key) = recipes[name].as_str() {
                        if info["retained"] != false
                            && info.get("recipe").unwrap_or(&info["key"]) == key
                        {
                            pinned[key] = info.clone();
                        }
                    }
                }
            }
            Ok(json!({"signals":pinned,"stamps":stamps}))
        }
        _ => unreachable!(),
    }
}
