//! Account for physical files and verify a store before collecting orphans.
//! A scan never executes processors. All paths removed are enumerated first.
use super::*;
use std::{io::ErrorKind, path::Component, time::SystemTime};

// Remove manifests before their contents. Unknown top-level files and incomplete
// publication directories are outside the managed namespace.
const KINDS: [&str; 5] = ["runs", "objects", "chunks", "projects", "assets"];
const MARKER: &str = ".endpin.lock";

pub(super) fn plain(path: &Path, directory: bool) -> Result<Option<fs::Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "unexpected reparse point: {}",
            path.display()
        );
    }
    ensure!(
        if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        },
        "expected a plain store entry: {}",
        path.display()
    );
    Ok(Some(meta))
}

// Inspect raw prefixes before eliminating '..'. A missing prefix must never
// conceal a symlink that becomes reachable only after normalization.
pub(super) fn directory(path: &Path) -> Result<PathBuf> {
    let absolute = std::env::current_dir()?.join(path);
    ensure!(absolute.is_absolute(), "expected absolute store path");
    let mut result = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => (),
            Component::ParentDir => {
                ensure!(
                    plain(&result, true)?.is_some(),
                    "cannot resolve store path through a missing directory"
                );
                result.pop();
            }
            Component::Normal(_) => {
                result.push(part);
                plain(&result, true)?;
            }
            _ => result.push(part),
        }
    }
    Ok(result)
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Identity {
    File(u64, u128),
    // Some filesystems report zero when no stable index is available.
    Path(PathBuf),
}

#[derive(PartialEq, Eq)]
struct Stamp {
    id: Identity,
    bytes: u64,
    modified: SystemTime,
}

#[cfg(unix)]
pub(super) fn identity(file: &fs::File) -> Result<(u64, u128, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok((m.dev(), m.ino().into(), m.nlink()))
}

#[cfg(windows)]
pub(super) fn identity(file: &fs::File) -> Result<(u64, u128, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO,
    };
    let handle = file.as_raw_handle();
    let mut data = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the borrowed file keeps this handle valid, and each output
    // points to a writable structure of the requested Windows type.
    if unsafe { GetFileInformationByHandle(handle, &mut data) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let links = u64::from(data.nNumberOfLinks);
    let mut id = FILE_ID_INFO::default();
    // Prefer 128-bit identifiers on ReFS. Older filesystems have only the
    // index returned by GetFileInformationByHandle.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            std::ptr::from_mut(&mut id).cast(),
            std::mem::size_of_val(&id) as u32,
        )
    };
    if ok != 0 {
        return Ok((
            id.VolumeSerialNumber,
            u128::from_le_bytes(id.FileId.Identifier),
            links,
        ));
    }
    let index = (u128::from(data.nFileIndexHigh) << 32) | u128::from(data.nFileIndexLow);
    Ok((data.dwVolumeSerialNumber.into(), index, links))
}

fn stamp(file: &fs::File, path: &Path) -> Result<(Stamp, u64)> {
    let m = file.metadata()?;
    ensure!(m.is_file(), "expected a regular file: {}", path.display());
    let (volume, index, links) = identity(file)?;
    let id = if index == 0 {
        Identity::Path(path.into())
    } else {
        Identity::File(volume, index)
    };
    Ok((
        Stamp {
            id,
            bytes: m.len(),
            modified: m.modified()?,
        },
        links,
    ))
}

pub(super) fn open_plain() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    options
}

fn inspect_file(path: &Path) -> Result<Stamp> {
    plain(path, false)?.context("missing store file")?;
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        open_plain().access_mode(0).open(path)?
    };
    #[cfg(unix)]
    let file = open_plain().open(path)?;
    Ok(stamp(&file, path)?.0)
}

fn check_lock(file: &fs::File, path: &Path) -> Result<()> {
    let (current, links) = stamp(file, path)?;
    ensure!(
        current.bytes == 0 && links == 1,
        "invalid Airlathe lock file"
    );
    ensure!(inspect_file(path)? == current, "store lock changed");
    Ok(())
}

/// The Python API and earlier v1 binaries lock the same file. Dropping the
/// returned handle releases this client's lock.
pub fn lock(root: &Path, create: bool, exclusive: bool) -> Result<Option<fs::File>> {
    let root = directory(root)?;
    if create {
        fs::create_dir_all(&root)?;
    }
    let path = root.join(MARKER);
    if plain(&path, false)?.is_none() && !create {
        return Ok(None);
    }
    let file = open_plain().write(create).create(create).open(&path)?;
    check_lock(&file, &path)?;
    if exclusive {
        file.try_lock()
    } else {
        file.try_lock_shared()
    }
    .context("Airlathe store busy, retry when jobs finish")?;
    check_lock(&file, &path)?;
    Ok(Some(file))
}

/// Acquire a guard spanning Python calls, including time spent in a worker.
/// A read of a legacy or missing store succeeds with a null guard.
///
/// # Safety
/// `path` must address `length` readable bytes. `guard` must point to a writable,
/// initially null pointer. Release the returned guard exactly once. The error
/// callback may read the message only during the call and must not unwind.
#[no_mangle]
pub unsafe extern "C" fn airlathe_store_lock_v1(
    path: *const u8,
    length: usize,
    create: bool,
    exclusive: bool,
    guard: *mut *mut fs::File,
    error: Callback,
) -> i32 {
    if path.is_null() || length > isize::MAX as usize || guard.is_null() {
        return -1;
    }
    let result = std::panic::catch_unwind(|| {
        let bytes = unsafe { std::slice::from_raw_parts(path, length) };
        lock(Path::new(std::str::from_utf8(bytes)?), create, exclusive)
    });
    let message = match result {
        Ok(Ok(file)) => {
            if let Some(file) = file {
                unsafe { *guard = Box::into_raw(Box::new(file)) };
            }
            return 0;
        }
        Ok(Err(e)) => format!("{e:#}"),
        Err(_) => "internal store lock error".to_owned(),
    };
    error(1, message.as_ptr(), message.len());
    1
}

/// # Safety
/// Pass only a null or unreleased guard from `airlathe_store_lock_v1`.
#[no_mangle]
pub unsafe extern "C" fn airlathe_store_unlock_v1(guard: *mut fs::File) {
    if !guard.is_null() {
        drop(unsafe { Box::from_raw(guard) });
    }
}

// The regular project reader accepts ordinary JSON last-key-wins semantics.
// Collection must reject duplicate keys, including escaped spellings. The
// bounded decoder validates all strings and delimiters before this pass.
fn strict_json(path: &Path) -> Result<Value> {
    let bytes = fs::read(path)?;
    let mut value = decode(&bytes, false)?;
    normalize(&mut value)?;
    ensure!(
        value.is_object(),
        "expected a JSON object in {}",
        path.display()
    );
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => keys.push(BTreeSet::new()),
            b'}' => {
                keys.pop();
            }
            b'"' => {
                let start = i;
                i += 1;
                while bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                let end = i + 1;
                if bytes[end..].iter().find(|b| !b.is_ascii_whitespace()) == Some(&b':') {
                    let name: String = serde_json::from_slice(&bytes[start..end])?;
                    ensure!(
                        keys.last_mut().unwrap().insert(name),
                        "duplicate JSON field in {}",
                        path.display()
                    );
                }
            }
            _ => (),
        }
        i += 1;
    }
    Ok(value)
}

fn run_name(s: &str) -> bool {
    s.strip_suffix(".json").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

fn retirements(root: &Path, request: &Value) -> Result<BTreeSet<String>> {
    let mut retire = BTreeSet::new();
    let Some(paths) = request.get("retire") else {
        return Ok(retire);
    };
    for item in paths.as_array().context("retire must be a list of paths")? {
        let path = Path::new(item.as_str().context("expected manifest path")?);
        let parent = directory(path.parent().context("missing runs directory")?)?;
        let runs = root.join("runs");
        plain(&runs, true)?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("missing manifest name")?;
        ensure!(
            run_name(name)
                && (parent == runs
                    || (cfg!(windows)
                        && runs.try_exists()?
                        && parent.try_exists()?
                        && parent.canonicalize()? == runs.canonicalize()?)),
            "retire requires a manifest path directly inside this store's runs"
        );
        retire.insert(name.into());
    }
    Ok(retire)
}

#[derive(Default, PartialEq, Eq)]
struct Entry {
    files: BTreeMap<PathBuf, Stamp>,
    dirs: BTreeSet<PathBuf>,
}

impl Entry {
    fn discover(root: &Path, directory: bool) -> Result<Self> {
        plain(root, directory)?.context("missing store entry")?;
        let mut entry = Self::default();
        let mut pending = vec![root.to_owned()];
        while let Some(path) = pending.pop() {
            if fs::symlink_metadata(&path)?.is_dir() {
                plain(&path, true)?.context("missing store directory")?;
                for item in fs::read_dir(&path)? {
                    pending.push(item?.path());
                }
                entry.dirs.insert(path);
            } else {
                let before = inspect_file(&path)?;
                entry.files.insert(path, before);
            }
        }
        Ok(entry)
    }

    fn layout(&self, base: &Path, names: BTreeSet<&str>, project: bool) -> Result<()> {
        let mut dirs = BTreeSet::from([base.to_owned()]);
        let mut expected = BTreeSet::new();
        let compare = |s: &str| {
            if cfg!(windows) && project {
                s.to_lowercase()
            } else {
                s.to_owned()
            }
        };
        for name in names {
            ensure!(
                expected.insert(compare(name)),
                "conflicting store filenames"
            );
        }
        for path in self.files.keys() {
            let relative = path
                .strip_prefix(base)?
                .to_str()
                .context("invalid store filename")?;
            let name = if cfg!(windows) {
                relative.replace('\\', "/")
            } else {
                relative.to_owned()
            };
            ensure!(
                expected.remove(&compare(&name)),
                "unexpected file in {}",
                base.display()
            );
            for dir in path.ancestors().skip(1).take_while(|p| *p != base) {
                dirs.insert(dir.to_owned());
            }
        }
        ensure!(
            expected.is_empty() && self.dirs == dirs,
            "unexpected or missing file in {}",
            base.display()
        );
        Ok(())
    }

    fn remove(&self) -> Result<()> {
        for (path, before) in &self.files {
            directory(path.parent().unwrap())?;
            ensure!(
                inspect_file(path)? == *before,
                "file replaced while collecting: {}",
                path.display()
            );
            fs::remove_file(path)?;
        }
        for path in self.dirs.iter().rev() {
            directory(path)?;
            fs::remove_dir(path)?;
        }
        Ok(())
    }
}

type Index = BTreeMap<&'static str, BTreeMap<String, Entry>>;

fn discover(root: &Path) -> Result<Index> {
    let mut index = Index::new();
    for kind in KINDS {
        let entries = index.entry(kind).or_default();
        let base = root.join(kind);
        if plain(&base, true)?.is_none() {
            continue;
        }
        for entry in fs::read_dir(base)? {
            let item = entry?;
            let raw = item.file_name();
            let name = raw.to_string_lossy();
            if kind == "runs" {
                if name.starts_with('.') && name.len() > 4 && name.ends_with(".tmp") {
                    continue;
                }
                ensure!(run_name(&name), "unrecognized entry in runs: {name}");
            } else if !is_hash(&name) {
                continue;
            }
            let dir = matches!(kind, "assets" | "objects" | "projects");
            entries.insert(name.into_owned(), Entry::discover(&item.path(), dir)?);
        }
    }
    Ok(index)
}
type Keys = BTreeSet<String>;
struct Scan<'a> {
    root: &'a Path,
    entries: Index,
    keep: BTreeMap<&'static str, Keys>,
    hashes: BTreeMap<Identity, String>,
    verify: bool,
}

impl<'a> Scan<'a> {
    fn new(root: &'a Path, verify: bool) -> Result<Self> {
        Ok(Self {
            root,
            entries: discover(root)?,
            keep: KINDS.map(|k| (k, Keys::new())).into(),
            hashes: BTreeMap::new(),
            verify,
        })
    }

    fn hash(&mut self, path: &Path) -> Result<String> {
        let id = inspect_file(path)?.id;
        if let Some(hash) = self.hashes.get(&id) {
            return Ok(hash.clone());
        }
        let hash = sha(path)?;
        self.hashes.insert(id, hash.clone());
        Ok(hash)
    }

    fn object(&self, key: &str, entry: &Entry) -> Result<Value> {
        let folder = self.root.join("objects").join(key);
        let path = folder.join("meta.json");
        ensure!(
            entry.files.contains_key(&path),
            "missing object metadata: {}",
            folder.display()
        );
        let meta = strict_json(&path)?;
        let mut expected = BTreeSet::from(["meta.json"]);
        if !meta.as_object().unwrap().contains_key("chunks") {
            expected.insert("audio.npy");
        }
        if meta.get("state_sha256").is_some() {
            ensure!(
                is_hash(text(&meta, "state_sha256")),
                "invalid plugin state hash"
            );
            expected.insert("state.bin");
        }
        if meta.get("checkpoints").is_some() {
            expected.insert("checkpoints.bin");
        }
        if meta.get("recipe").is_some() {
            ensure!(is_hash(text(&meta, "recipe")), "invalid object recipe");
        }
        entry.layout(&folder, expected, false)?;
        ensure!(store::meta(&folder)? == meta, "object metadata changed");
        if let Some(chunks) = meta.get("chunks") {
            for h in list(&chunks["hashes"]) {
                ensure!(
                    self.entries["chunks"].contains_key(h.as_str().context("missing chunk key")?),
                    "missing audio chunk"
                );
            }
        } else if self.verify {
            let mut signature = [0; 6];
            fs::File::open(folder.join("audio.npy"))?.read_exact(&mut signature)?;
            ensure!(&signature == b"\x93NUMPY", "invalid audio file");
        }
        if self.verify {
            store::verify(&folder, &meta, true)?;
        }
        Ok(meta)
    }

    fn project(&mut self, key: &str) -> Result<Value> {
        let base = self.root.join("projects").join(key);
        let path = base.join("project.json");
        let entry = &self.entries["projects"][key];
        ensure!(entry.files.contains_key(&path), "missing project file");
        let p = strict_json(&path)?;
        project::validate(&p, &[text(&p, "output").into()])?;
        let mut names = project::files(&p);
        names.insert("project.json");
        entry.layout(&base, names, true)?;
        if self.verify {
            let mut hashes = json!({});
            for name in project::files(&p) {
                hashes[name] = json!(self.hash(&base.join(name))?);
            }
            ensure!(
                identity::digest(&json!([p, hashes]))? == key,
                "corrupt project snapshot: {}",
                path.display()
            );
        }
        Ok(p)
    }

    fn manifest(&mut self, name: &str, live: bool, projects: &Map, objects: &Map) -> Result<()> {
        let m = strict_json(&self.root.join("runs").join(name))?;
        let snap = text(&m, "snapshot");
        let p = projects.get(snap).context("missing project snapshot")?;
        let targets: Vec<String> = serde_json::from_value(m["targets"].clone())?;
        let order = project::validate(p, &targets)?;
        ensure!(
            m["files"].is_object()
                && m["environment"].is_object()
                && project::files(p) == fields(&m["files"]).keys().map(String::as_str).collect()
                && identity::digest(&json!([p, m["files"]]))? == snap
                && ["rate", "frames", "output"].iter().all(|&k| p[k] == m[k])
                && order.len() == fields(&m["nodes"]).len(),
            "run differs from snapshot"
        );
        if live {
            self.keep.get_mut("runs").unwrap().insert(name.into());
            self.keep.get_mut("projects").unwrap().insert(snap.into());
        }
        for h in fields(&m["files"]).values() {
            let id = h
                .as_str()
                .filter(|s| is_hash(s))
                .context("invalid asset identifier")?;
            // Legacy snapshots may contain private copies without parent assets.
            if live {
                self.keep.get_mut("assets").unwrap().insert(id.into());
            }
        }
        let policy = m
            .get("retain")
            .map_or("all", |p| p.as_str().unwrap_or_default());
        ensure!(
            matches!(policy, "all" | "targets" | "metrics"),
            "invalid run retention"
        );
        let recipes = identity::recipes(p, &order, &m["files"], &m["environment"], false, false)?;
        for node in &order {
            let info = &m["nodes"][node];
            let key = text(info, "key");
            ensure!(is_hash(key), "invalid object identifier");
            let retained = policy == "all" || (policy == "targets" && targets.contains(node));
            ensure!(
                info.get("retained").unwrap_or(&Value::Bool(true)) == retained,
                "invalid run retention"
            );
            if !retained {
                continue;
            }
            let meta = objects.get(key).context("missing object")?;
            if !recipes[node].is_null()
                && (m["storage"].get("checkpoint_bytes").is_some()
                    || ["computed_frames", "recipe", "chunks"]
                        .iter()
                        .any(|&k| info.get(k).is_some()))
            {
                ensure!(
                    info.get("recipe").unwrap_or(&info["key"]) == &recipes[node],
                    "object recipe differs from node: {node}"
                );
            }
            for field in [
                "sha256",
                "state_sha256",
                "stats",
                "checkpoints",
                "recipe",
                "chunks",
            ] {
                ensure!(
                    meta.get(field) == info.get(field),
                    "run differs from object {key}"
                );
            }
            store::contract(
                meta,
                &p["nodes"][node],
                num(&p["frames"]),
                num(&p["rate"]),
                &recipes[node],
            )?;
            if live {
                self.keep.get_mut("objects").unwrap().insert(key.into());
                for hash in list(&meta["chunks"]["hashes"]) {
                    self.keep
                        .get_mut("chunks")
                        .unwrap()
                        .insert(hash.as_str().context("missing chunk identifier")?.into());
                }
            }
        }
        Ok(())
    }

    fn check(&mut self, retire: &Keys, marked: bool) -> Result<()> {
        ensure!(
            retire
                .iter()
                .all(|name| self.entries["runs"].contains_key(name)),
            "unknown run to retire"
        );
        if self.verify && !marked && self.entries["runs"].is_empty() {
            ensure!(
                self.entries.values().all(BTreeMap::is_empty),
                "unrecognized store without a lock or run manifest"
            );
        }
        for key in self.entries["assets"].keys().cloned().collect::<Vec<_>>() {
            let folder = self.root.join("assets").join(&key);
            self.entries["assets"][&key].layout(&folder, BTreeSet::from(["data"]), false)?;
            if self.verify {
                ensure!(
                    self.hash(&folder.join("data"))? == key,
                    "corrupt store file: {}",
                    folder.display()
                );
            }
        }
        let mut objects = Map::new();
        for (key, e) in &self.entries["objects"] {
            objects.insert(key.clone(), self.object(key, e)?);
        }
        let mut projects = Map::new();
        for key in self.entries["projects"].keys().cloned().collect::<Vec<_>>() {
            projects.insert(key.clone(), self.project(&key)?);
        }
        for name in self.entries["runs"].keys().cloned().collect::<Vec<_>>() {
            self.manifest(&name, !retire.contains(&name), &projects, &objects)?;
        }
        if self.verify {
            for key in self.entries["chunks"]
                .keys()
                .filter(|k| !self.keep["chunks"].contains(*k))
            {
                let path = self.root.join("chunks").join(key);
                ensure!(
                    sha(&path)? == *key,
                    "corrupt store file: {}",
                    path.display()
                );
            }
        }
        Ok(())
    }

    fn report(&self, budget: Option<u64>, apply: bool) -> Result<Value> {
        let mut counts = json!({});
        let mut candidates = json!({});
        let mut logical = 0_u64;
        let mut sizes = BTreeMap::new();
        let mut retained = BTreeSet::new();
        for kind in KINDS {
            let entries = &self.entries[kind];
            counts[kind] = json!(entries.len());
            let mut dead = Vec::new();
            for (name, entry) in entries {
                let keep = self.keep[kind].contains(name);
                if !keep {
                    dead.push(name);
                }
                for stamp in entry.files.values() {
                    logical = logical
                        .checked_add(stamp.bytes)
                        .context("store size overflow")?;
                    sizes.insert(&stamp.id, stamp.bytes);
                    if keep {
                        retained.insert(&stamp.id);
                    }
                }
            }
            candidates[kind] = json!(dead);
        }
        let usage: u64 = sizes.values().sum();
        let projected: u64 = retained.iter().map(|id| sizes[id]).sum();
        Ok(
            json!({"bytes":usage,"logical_bytes":logical,"counts":counts,"retired":candidates["runs"],
            "candidates":candidates,"applied":apply,"reclaimable_bytes":usage-projected,"projected_bytes":projected,
            "budget_bytes":budget,"over_budget_bytes":budget.map(|n|usage.saturating_sub(n)),
            "projected_over_budget_bytes":budget.map(|n|projected.saturating_sub(n))}),
        )
    }

    fn remove(&self, guard: &fs::File) -> Result<()> {
        // Revalidate all managed names and file identities before the first
        // removal. Never use a recursive delete or remove an unscanned path.
        directory(self.root)?;
        ensure!(
            discover(self.root)? == self.entries,
            "store changed while collecting"
        );
        check_lock(guard, &self.root.join(MARKER))?;
        for kind in KINDS {
            for (name, entry) in &self.entries[kind] {
                if !self.keep[kind].contains(name) {
                    entry.remove()?;
                }
            }
        }
        Ok(())
    }
}

/// Inventory reads metadata only. Collection also verifies payloads and stays
/// read-only unless the caller explicitly supplies a boolean true for apply.
pub fn run(request: &Value) -> Result<Value> {
    let verify = match text(request, "action") {
        "collect" => true,
        "inventory" => false,
        _ => bail!("expected inventory or collect"),
    };
    let apply = request
        .get("apply")
        .map(Value::as_bool)
        .unwrap_or(Some(false))
        .context("apply must be a boolean")?;
    let budget = if request["budget_bytes"].is_null() {
        None
    } else {
        Some(
            request["budget_bytes"]
                .as_u64()
                .context("budget_bytes must be a nonnegative integer")?,
        )
    };
    let root = directory(Path::new(
        request["store"].as_str().context("missing store")?,
    ))?;
    let retire = retirements(&root, request)?;
    ensure!(
        verify || (!apply && retire.is_empty()),
        "inventory cannot retire files"
    );
    let marked = plain(&root.join(MARKER), false)?.is_some();
    if apply && !marked {
        // Only a fully verified legacy run can authorize creating the marker.
        // The second scan below repeats verification under the new lock.
        let mut legacy = Scan::new(&root, verify)?;
        legacy.check(&retire, false)?;
        if legacy.entries["runs"].is_empty() {
            return legacy.report(budget, apply);
        }
    }
    let guard = lock(&root, apply, true)?;
    let mut scan = Scan::new(&root, verify)?;
    scan.check(&retire, guard.is_some())?;
    let report = scan.report(budget, apply)?;
    if apply {
        scan.remove(guard.as_ref().context("missing store lock")?)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_any_entry_invalidates_the_whole_plan_before_unlinking() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let guard = lock(&root, true, true)?.unwrap();
        let chunks = root.join("chunks");
        fs::create_dir(&chunks)?;
        let mut files = Vec::new();
        for data in [b"first", b"other"] {
            let path = chunks.join(format!("{:x}", Sha256::digest(data)));
            fs::write(&path, data)?;
            files.push(path);
        }
        files.sort();
        let mut scan = Scan::new(&root, true)?;
        scan.check(&Keys::new(), true)?;
        fs::write(&files[1], b"changed after verification")?;
        assert!(scan.remove(&guard).is_err());
        assert!(files[0].is_file());
        assert_eq!(fs::read(&files[1])?, b"changed after verification");
        Ok(())
    }
}
