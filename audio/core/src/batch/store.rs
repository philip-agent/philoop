//! Immutable snapshots and signal objects. A directory is only visible after
//! its metadata, states and all referenced chunks have been closed.
use super::*;
use audio::Signal;
use std::io::{Seek, SeekFrom};
use tempfile::{NamedTempFile, TempDir};

fn plain(path: &Path, dir: bool) -> Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "unexpected reparse point {}",
            path.display()
        );
    }
    ensure!(
        if dir { meta.is_dir() } else { meta.is_file() },
        "invalid store entry {}",
        path.display()
    );
    Ok(meta)
}

pub(super) fn input(root: &Path, name: &str) -> Result<PathBuf> {
    let path = root
        .join(name)
        .canonicalize()
        .with_context(|| format!("input {name}"))?;
    ensure!(path.starts_with(root), "input escapes project: {name}");
    ensure!(path.is_file(), "input must be a regular file: {name}");
    Ok(path)
}

pub fn inspect(p: &mut Value, root: &Path) -> Result<Value> {
    let mut hashes = json!({});
    let files = project::files(p);
    if !files.is_empty() {
        let root = root.canonicalize()?;
        #[cfg(windows)]
        let mut seen = BTreeSet::new();
        for name in files {
            #[cfg(windows)]
            ensure!(
                seen.insert(name.to_lowercase()),
                "conflicting project filenames: {name}"
            );
            hashes[name] = json!(sha(&input(&root, name)?)?);
        }
    }
    for n in p["nodes"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .filter(|n| n["op"] == "plugin")
    {
        let actual = sha(Path::new(text(n, "path")))?;
        ensure!(
            n.get("binary_sha256").is_none_or(|h| h == &actual),
            "plugin binary changed: {}",
            n["path"]
        );
        n["binary_sha256"] = json!(actual);
    }
    Ok(hashes)
}

fn install(tmp: &TempDir, dest: &Path) -> Result<bool> {
    match fs::rename(tmp.path(), dest) {
        Ok(()) => Ok(true),
        Err(_) if dest.is_dir() => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn copy(source: &Path, dest: &Path, expected: &str) -> Result<usize> {
    fs::create_dir_all(dest.parent().unwrap())?;
    let mut out = fs::File::create_new(dest)?;
    let bytes = std::io::copy(&mut fs::File::open(source)?, &mut out)?;
    drop(out);
    ensure!(
        sha(dest)? == expected,
        "input changed during snapshot: {}",
        source.display()
    );
    Ok(bytes as usize)
}

pub fn snapshot(job: &Job, storage: &mut Value) -> Result<()> {
    snapshot_with(job, storage, |blob, target| fs::hard_link(blob, target))
}

fn snapshot_with(
    job: &Job,
    storage: &mut Value,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<()> {
    let projects = job.store.join("projects");
    let dest = projects.join(&job.snapshot);
    let assets = job.store.join("assets");
    let mut added = 0;
    let mut fallback = 0;
    let mut published = false;
    if !dest.try_exists()? {
        fs::create_dir_all(&projects)?;
        fs::create_dir_all(&assets)?;
        let tmp = tempfile::tempdir_in(&projects)?;
        let mut ready = BTreeSet::new();
        for (name, h) in fields(&job.hashes) {
            let key = h.as_str().unwrap();
            let folder = assets.join(key);
            let blob = folder.join("data");
            if ready.insert(key) {
                if !folder.try_exists()? {
                    let pending = tempfile::tempdir_in(&assets)?;
                    let path = input(&job.root.canonicalize()?, name)?;
                    let size = copy(&path, &pending.path().join("data"), key)?;
                    if install(&pending, &folder)? {
                        added += size;
                    }
                }
                plain(&folder, true)?;
                plain(&blob, false)?;
                ensure!(sha(&blob)? == key, "corrupt asset: {key}");
            }
            let target = tmp.path().join(name);
            fs::create_dir_all(target.parent().unwrap())?;
            if link(&blob, &target).is_err() {
                fallback += copy(&blob, &target, key)?;
            }
        }
        let mut f = fs::File::create_new(tmp.path().join("project.json"))?;
        serde_json::to_writer_pretty(&mut f, job.p())?;
        f.write_all(b"\n")?;
        drop(f);
        published = install(&tmp, &dest)?;
    }
    if !published {
        fallback = 0;
        plain(&dest, true)?;
        let p = read_json(&dest.join("project.json"))?;
        ensure!(
            identity::digest(&json!([p, job.hashes]))? == job.snapshot,
            "modified snapshot project"
        );
    }
    let mut sizes = BTreeMap::new();
    let mut total = 0;
    let root = dest.canonicalize()?;
    for (name, h) in fields(&job.hashes) {
        let path = input(&root, name)?;
        if !published {
            ensure!(
                sha(&assets.join(h.as_str().unwrap()).join("data"))? == *h,
                "modified snapshot asset"
            );
            ensure!(
                sha(&path)? == h.as_str().unwrap(),
                "modified snapshot: {name}"
            );
        }
        let size = path.metadata()?.len() as usize;
        sizes.insert(h.as_str().unwrap(), size);
        total += size;
    }
    let unique = sizes.values().sum::<usize>();
    storage["asset_bytes"] = json!(total);
    storage["unique_bytes"] = json!(unique);
    storage["added_bytes"] = json!(added);
    storage["reused_bytes"] = json!(unique - added);
    storage["fallback_bytes"] = json!(fallback);
    Ok(())
}

pub fn preview_files(job: &Job, plan: &Value, source: &Path) -> Result<(usize, BTreeSet<String>)> {
    let mut files = BTreeSet::new();
    let mut waves = BTreeSet::new();
    for (name, row) in fields(&plan["nodes"]) {
        if matches!(text(row, "action"), "compute" | "full") {
            let node = job.node(name);
            if node["op"] == "sample" {
                waves.insert(text(&node["files"], "audio").to_owned());
            } else {
                files.extend(project::dependencies(node));
            }
        }
    }
    fs::create_dir(source)?;
    let mut copied = 0;
    for name in files {
        copied += copy(
            &input(&job.root.canonicalize()?, name)?,
            &source.join(name),
            text(&job.hashes, name),
        )?;
    }
    serde_json::to_writer_pretty(fs::File::create_new(source.join("project.json"))?, job.p())?;
    Ok((copied, waves))
}

// NPY format 1.0. The public audio hash covers this header even for chunks.
fn header(channels: usize, frames: usize) -> [u8; 128] {
    let spec =
        format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({channels}, {frames}), }}");
    let mut h = [b' '; 128];
    h[..10].copy_from_slice(b"\x93NUMPY\x01\x00v\x00");
    h[10..10 + spec.len()].copy_from_slice(spec.as_bytes());
    h[127] = b'\n';
    h
}

#[cfg(not(target_endian = "little"))]
compile_error!("Batch requires a little-endian target for native float32 exchange");

pub fn write_npy(path: &Path, s: &Signal) -> Result<()> {
    let mut out = fs::File::create_new(path)?;
    out.write_all(&header(s.channels, s.frames))?;
    out.write_all(bytemuck::cast_slice(&s.data))?;
    Ok(())
}

pub fn read_npy(path: &Path, channels: usize, frames: usize, [a, b]: Span) -> Result<Signal> {
    reader_npy(path, channels, frames)?([a, b])
}

pub(super) fn reader_npy(
    path: &Path,
    channels: usize,
    frames: usize,
) -> Result<impl FnMut(Span) -> Result<Signal>> {
    let mut file = fs::File::open(path)?;
    let mut h = [0u8; 128];
    file.read_exact(&mut h)?;
    ensure!(
        h == header(channels, frames)
            && Some(file.metadata()?.len() as usize)
                == channels
                    .checked_mul(frames)
                    .and_then(|v| v.checked_mul(4))
                    .and_then(|n| n.checked_add(128)),
        "invalid cached signal"
    );
    Ok(move |[a, b]: Span| {
        ensure!(a < b && b <= frames, "invalid cached signal range");
        let mut signal = Signal::new(channels, b - a)?;
        for c in 0..channels {
            file.seek(SeekFrom::Start(128 + ((c * frames + a) * 4) as u64))?;
            file.read_exact(bytemuck::cast_slice_mut(signal.row_mut(c)))?;
        }
        signal.check()?;
        Ok(signal)
    })
}

fn checksum(s: &Signal) -> String {
    let mut hash = Sha256::new();
    hash.update(header(s.channels, s.frames));
    hash.update(bytemuck::cast_slice::<f32, u8>(&s.data));
    format!("{:x}", hash.finalize())
}

pub fn meta(folder: &Path) -> Result<Value> {
    let path = folder.join("meta.json");
    ensure!(path.is_file(), "incomplete object: {}", folder.display());
    let m = read_json(&path)?;
    let info = &m["stats"];
    let (frames, channels, rate) = (
        num(&info["frames"]),
        num(&info["channels"]),
        num(&info["rate"]),
    );
    ensure!(
        is_hash(text(&m, "sha256"))
            && frames > 0
            && rate > 0
            && channels > 0
            && channels
                .checked_mul(frames)
                .and_then(|n| n.checked_mul(4))
                .is_some(),
        "invalid object metadata"
    );
    ensure!(
        m.get("state_sha256").is_some() == folder.join("state.bin").is_file(),
        "incomplete object state"
    );
    let audio = folder.join("audio.npy");
    if let Some(chunks) = m.get("chunks") {
        let hashes = list(&chunks["hashes"]);
        ensure!(
            !audio.exists()
                && num(&chunks["frames"]) == rate
                && hashes.len() == frames.div_ceil(rate)
                && hashes.iter().all(|x| x.as_str().is_some_and(is_hash)),
            "corrupt object: invalid chunk layout"
        );
        plain(
            &folder.parent().unwrap().parent().unwrap().join("chunks"),
            true,
        )
        .context("corrupt object: invalid chunk layout")?;
    } else {
        ensure!(audio.is_file(), "incomplete object: {}", folder.display());
    }
    let path = folder.join("checkpoints.bin");
    if let Some(index) = m.get("checkpoints") {
        let mut offset = 0usize;
        let mut frame = 0;
        for point in list(&index["points"]) {
            let at = num(&point["frame"]);
            ensure!(
                at > frame
                    && at < frames
                    && point["offset"].as_u64() == Some(offset as u64)
                    && point["size"].is_u64()
                    && is_hash(text(point, "sha256")),
                "invalid checkpoint index"
            );
            offset = offset
                .checked_add(num(&point["size"]))
                .context("checkpoint too large")?;
            frame = at;
        }
        ensure!(
            frame > 0
                && index["bytes"].as_u64() == Some(offset as u64)
                && plain(&path, false)?.len() == offset as u64,
            "incomplete checkpoint file"
        );
    } else {
        ensure!(!path.exists(), "unexpected checkpoint file");
    }
    Ok(m)
}

pub fn contract(m: &Value, n: &Value, frames: usize, rate: usize, recipe: &Value) -> Result<()> {
    ensure!(m["stats"]["rate"] == rate, "invalid sample rate");
    ensure!(
        m["stats"]["frames"] == frames && m.get("recipe").is_none_or(|v| v == recipe),
        "object recipe or duration differs from processor contract"
    );
    let caps = &n["capabilities"];
    let step = num(&caps["block"]).saturating_mul(num(&caps["checkpoint_every"]));
    let count = if step > 0 && !recipe.is_null() {
        (frames - 1) / step
    } else {
        0
    };
    let index = &m["checkpoints"];
    let points = list(&index["points"]);
    ensure!(
        (count == 0 && index.is_null())
            || (count > 0
                && &index["recipe"] == recipe
                && count == points.len()
                && points
                    .iter()
                    .enumerate()
                    .all(|(i, p)| num(&p["frame"]) == (i + 1) * step)),
        "checkpoint index differs from processor contract"
    );
    Ok(())
}

pub fn state(file: &mut fs::File, point: &Value) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(num(&point["offset"]) as u64))?;
    let mut bytes = Vec::new();
    file.take(num(&point["size"]) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() == num(&point["size"])
            && format!("{:x}", Sha256::digest(&bytes)) == text(point, "sha256"),
        "corrupt checkpoint at frame {}",
        point["frame"]
    );
    Ok(bytes)
}

fn chunk(path: &Path, size: usize) -> Result<Vec<u8>> {
    let data = (|| -> Result<Vec<u8>> {
        ensure!(
            plain(path, false)?.len() == size as u64,
            "wrong chunk length"
        );
        let data = fs::read(path)?;
        ensure!(
            data.len() == size
                && path.file_name().unwrap().to_str()
                    == Some(&format!("{:x}", Sha256::digest(&data))),
            "chunk hash mismatch"
        );
        Ok(data)
    })();
    data.map_err(|e| anyhow::anyhow!("corrupt object: missing or damaged audio chunk: {e:#}"))
}

pub fn signal(folder: &Path, m: &Value, range: Span) -> Result<Signal> {
    read_signal(folder, m, range, &mut None)
}

/// Sorted reads can share the last verified chunk. Bind it to one object
/// and one traversal, so a subsequent preview always checks the bytes again.
pub fn reader<'a>(folder: &'a Path, m: &'a Value) -> impl FnMut(Span) -> Result<Signal> + 'a {
    let mut last = None;
    move |range| read_signal(folder, m, range, &mut last)
}

fn read_signal(
    folder: &Path,
    m: &Value,
    [a, b]: Span,
    last: &mut Option<(usize, Vec<u8>)>,
) -> Result<Signal> {
    let info = &m["stats"];
    let (frames, channels, rate) = (
        num(&info["frames"]),
        num(&info["channels"]),
        num(&info["rate"]),
    );
    ensure!(a < b && b <= frames, "invalid object interval");
    if m.get("chunks").is_none() {
        return read_npy(&folder.join("audio.npy"), channels, frames, [a, b]);
    }
    let root = folder.parent().unwrap().parent().unwrap().join("chunks");
    let mut out = Signal::new(channels, b - a)?;
    for i in a / rate..=(b - 1) / rate {
        let at = i * rate;
        let width = rate.min(frames - at);
        let lo = a.max(at);
        let hi = b.min(at + width);
        let key = m["chunks"]["hashes"][i]
            .as_str()
            .context("invalid chunk index")?;
        ensure!(is_hash(key), "invalid chunk key");
        if last.as_ref().is_none_or(|(index, _)| *index != i) {
            *last = None; // Release the old allocation before reading the next chunk.
            *last = Some((i, chunk(&root.join(key), channels * width * 4)?));
        }
        let raw = &last.as_ref().unwrap().1;
        for c in 0..channels {
            let offset = (c * width + lo - at) * 4;
            bytemuck::cast_slice_mut(&mut out.row_mut(c)[lo - a..hi - a])
                .copy_from_slice(&raw[offset..offset + (hi - lo) * 4]);
        }
    }
    if a == 0 && b == frames {
        ensure!(
            checksum(&out) == text(m, "sha256"),
            "corrupt object: aggregate audio hash changed"
        );
    }
    out.check()?;
    Ok(out)
}

pub fn verify(folder: &Path, m: &Value, checkpoints: bool) -> Result<()> {
    if let Some(chunks) = m.get("chunks") {
        let root = folder.parent().unwrap().parent().unwrap().join("chunks");
        let (frames, channels, rate) = (
            num(&m["stats"]["frames"]),
            num(&m["stats"]["channels"]),
            num(&chunks["frames"]),
        );
        let mut hash = Sha256::new();
        hash.update(header(channels, frames));
        for c in 0..channels {
            for (i, key) in list(&chunks["hashes"]).iter().enumerate() {
                let path = root.join(key.as_str().unwrap());
                let bytes = 4 * rate.min(frames - i * rate);
                if c == 0 {
                    hash.update(&chunk(&path, channels * bytes)?[..bytes]);
                } else {
                    let mut f = fs::File::open(path)?;
                    f.seek(SeekFrom::Start((c * bytes) as u64))?;
                    ensure!(
                        std::io::copy(&mut f.take(bytes as u64), &mut hash)? == bytes as u64,
                        "corrupt object: short channel"
                    );
                }
            }
        }
        ensure!(
            format!("{:x}", hash.finalize()) == text(m, "sha256"),
            "corrupt object: aggregate audio hash changed"
        );
    } else {
        ensure!(
            sha(&folder.join("audio.npy"))? == text(m, "sha256"),
            "corrupt object: {}",
            folder.display()
        );
    }
    if let Some(h) = m.get("state_sha256") {
        ensure!(
            sha(&folder.join("state.bin"))? == *h,
            "corrupt object: state changed"
        );
    }
    if checkpoints && m.get("checkpoints").is_some() {
        let mut file = fs::File::open(folder.join("checkpoints.bin"))?;
        for p in list(&m["checkpoints"]["points"]) {
            state(&mut file, p)?;
        }
    }
    Ok(())
}

fn chunks(job: &Job, s: &Signal, storage: &mut Value) -> Result<Option<Value>> {
    chunks_with(job, s, storage, |tmp, dest| tmp.persist_noclobber(dest))
}

fn chunks_with(
    job: &Job,
    s: &Signal,
    storage: &mut Value,
    install: impl Fn(NamedTempFile, &Path) -> std::result::Result<fs::File, tempfile::PersistError>,
) -> Result<Option<Value>> {
    let root = job.store.join("chunks");
    fs::create_dir_all(&root)?;
    plain(&root, true)?;
    let mut keys = Vec::new();
    let mut added = 0;
    for at in (0..s.frames).step_by(job.rate) {
        let end = s.frames.min(at.saturating_add(job.rate));
        let mut data = Vec::with_capacity((end - at) * s.channels * 4);
        for c in 0..s.channels {
            data.extend_from_slice(bytemuck::cast_slice(&s.row(c)[at..end]));
        }
        let key = format!("{:x}", Sha256::digest(&data));
        let path = root.join(&key);
        keys.push(key);
        if !path.try_exists()? {
            let mut tmp = NamedTempFile::new_in(&root)?;
            tmp.write_all(&data)?;
            match install(tmp, &path) {
                Ok(_) => {
                    added += data.len();
                    continue;
                }
                Err(_) if path.exists() => {}
                Err(e)
                    if e.error.kind() == std::io::ErrorKind::Unsupported
                        || (cfg!(unix)
                            && e.error.kind() == std::io::ErrorKind::PermissionDenied) =>
                {
                    add(storage, "chunk_fallbacks", 1);
                    add(storage, "audio_bytes", added);
                    return Ok(None);
                }
                Err(e) => return Err(e.error.into()),
            }
        }
        chunk(&path, data.len())?;
    }
    add(storage, "audio_bytes", added);
    add(storage, "reused_audio_bytes", s.data.len() * 4 - added);
    Ok(Some(json!({"frames":job.rate,"hashes":keys})))
}

pub struct Product {
    pub signal: Signal,
    pub state: Option<Vec<u8>>,
    pub checkpoints: Option<Value>,
}

pub fn publish(
    job: &Job,
    dest: &Path,
    tmp: Option<&TempDir>,
    product: &Product,
    stats: Value,
    recipe: &Value,
    storage: &mut Value,
) -> Result<Value> {
    let s = &product.signal;
    let mut m = json!({"sha256":checksum(s),"stats":stats});
    if let Some(state) = &product.state {
        m["state_sha256"] = json!(format!("{:x}", Sha256::digest(state)));
    }
    let Some(tmp) = tmp else {
        return Ok(m);
    };
    if let Some(chunks) = if s.frames > job.rate {
        chunks(job, s, storage)?
    } else {
        None
    } {
        m["chunks"] = chunks;
    } else {
        write_npy(&tmp.path().join("audio.npy"), s)?;
    }
    if let Some(state) = &product.state {
        fs::write(tmp.path().join("state.bin"), state)?;
    }
    if let Some(points) = &product.checkpoints {
        m["checkpoints"] = points.clone();
    }
    if !recipe.is_null() && dest.file_name().unwrap().to_str() != recipe.as_str() {
        m["recipe"] = recipe.clone();
    }
    fs::write(tmp.path().join("meta.json"), serde_json::to_vec(&m)?)?;
    if install(tmp, dest)? {
        if m.get("chunks").is_none() {
            add(storage, "audio_bytes", s.data.len() * 4);
        }
        add(
            storage,
            "state_bytes",
            product.state.as_ref().map_or(0, Vec::len),
        );
        add(storage, "checkpoint_bytes", num(&m["checkpoints"]["bytes"]));
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    fn job(root: &Path, label: usize) -> Result<Job> {
        Job::new(json!({
            "project": {"format":"philoop.graph/1","frames":19,"rate":7,"output":"voice","metadata":label,
                "nodes":{"voice":{"op":"kernel","source":"source.rs"}}},
            "root":root, "store":root.join("store"), "action":"render"
        }))
    }

    #[test]
    fn copies_without_links_and_counts_only_new_snapshots() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("source.rs"), b"code")?;
        let mut paths = Vec::new();
        for (label, added, fallback) in [(0, 4, 4), (1, 0, 4), (1, 0, 0)] {
            let job = job(root.path(), label)?;
            let mut metrics = json!({});
            snapshot_with(
                &job,
                &mut metrics,
                |_, _| Err(ErrorKind::Unsupported.into()),
            )?;
            assert_eq!(metrics["fallback_bytes"], fallback);
            assert_eq!(metrics["added_bytes"], added);
            paths.push(
                job.store
                    .join("projects")
                    .join(job.snapshot)
                    .join("source.rs"),
            );
        }
        fs::write(&paths[0], b"edit")?;
        assert_eq!(fs::read(&paths[1])?, b"code");
        Ok(())
    }

    #[test]
    fn unsupported_links_allow_npy_and_disk_errors_leave_no_partial_chunk() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("source.rs"), b"code")?;
        let job = job(root.path(), 1)?;
        let signal = Signal::new(2, 19)?;
        let fail = |kind: ErrorKind| {
            move |file, _: &Path| {
                Err(tempfile::PersistError {
                    file,
                    error: kind.into(),
                })
            }
        };
        let mut metrics = json!({});
        assert!(chunks_with(&job, &signal, &mut metrics, fail(ErrorKind::Unsupported))?.is_none());
        assert_eq!(metrics["chunk_fallbacks"], 1);
        assert!(chunks_with(&job, &signal, &mut metrics, fail(ErrorKind::WriteZero)).is_err());
        assert_eq!(fs::read_dir(job.store.join("chunks"))?.count(), 0);
        Ok(())
    }
}
