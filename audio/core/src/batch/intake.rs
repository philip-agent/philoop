//! Untrusted project inspection and sandbox ingress. No host-side execution.
use super::*;

const MIB: usize = 1024 * 1024;
pub(super) const MAX_JSON: u64 = 16 * MIB as u64;
pub(super) const MAX_INPUT: u64 = 256 * MIB as u64;
pub(super) const MAX_AUDIO: usize = 128 * MIB;
const INPUT_RULE: &str = "sandbox inputs must be regular, unlinked files in real directories";

// Check raw prefixes before any canonicalization. The final component must be
// a single-link regular file and must refer to the same file after opening.
fn open_input(path: &Path, root: Option<&Path>) -> Result<fs::File> {
    let parent = path.parent().context(INPUT_RULE)?;
    collection::directory(parent).context(INPUT_RULE)?;
    let info = collection::plain(path, false)
        .context(INPUT_RULE)?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    #[cfg(unix)]
    let before = {
        use std::os::unix::fs::MetadataExt;
        (info.dev(), u128::from(info.ino()), info.nlink())
    };
    #[cfg(windows)]
    let before = {
        use std::os::windows::fs::OpenOptionsExt;
        // std::fs::symlink_metadata has no stable file index on Windows.
        let handle = collection::open_plain().access_mode(0).open(path)?;
        ensure!(
            handle.metadata()?.len() == info.len(),
            "sandbox input changed while opening"
        );
        collection::identity(&handle)?
    };
    ensure!(before.1 != 0 && before.2 == 1, INPUT_RULE);
    let file = collection::open_plain().open(path)?;
    ensure!(
        collection::identity(&file)? == before && file.metadata()?.is_file(),
        "sandbox input changed while opening"
    );
    collection::directory(parent).context(INPUT_RULE)?;
    collection::plain(path, false)
        .context(INPUT_RULE)?
        .context(INPUT_RULE)?;
    if let Some(root) = root {
        ensure!(
            path.canonicalize()?.starts_with(root),
            "sandbox input outside project root"
        );
    }
    Ok(file)
}

fn check_unchanged(file: &fs::File, before: &fs::Metadata) -> Result<()> {
    let after = file.metadata()?;
    ensure!(
        before.len() == after.len()
            && before.modified()? == after.modified()?
            && collection::identity(file)?.2 == 1,
        "sandbox input changed while reading"
    );
    Ok(())
}

/// Read a downloaded score without importing code or accessing its declared files.
pub fn read_project(path: &Path) -> Result<Value> {
    let path = std::env::current_dir()?.join(path);
    let file = open_input(&path, None)?;
    let before = file.metadata()?;
    ensure!(before.len() <= MAX_JSON, "project exceeds 16 MiB");
    let mut bytes = Vec::new();
    (&file).take(MAX_JSON + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_JSON, "project exceeds 16 MiB");
    check_unchanged(&file, &before)?;
    let mut value = decode(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes), false)?;
    normalize(&mut value)?;
    Ok(value)
}

// The ordinary project validator already checks relative paths. The packet
// must also avoid Windows device aliases and the worker's project filename,
// even when prepared on a different platform.
fn sandbox_name(name: &str) -> Result<()> {
    ensure!(
        !name
            .split('/')
            .next()
            .unwrap()
            .eq_ignore_ascii_case("project.json"),
        "reserved sandbox filename"
    );
    for part in name.split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .replace(['\u{131}', '\u{130}'], "i")
            .to_ascii_lowercase();
        let numbered = stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|suffix| {
                matches!(suffix.as_bytes(), [b'1'..=b'9'])
                    || matches!(suffix, "\u{b9}" | "\u{b2}" | "\u{b3}")
            });
        ensure!(
            !part.ends_with([' ', '.'])
                && !matches!(
                    stem.as_str(),
                    "con" | "conin$" | "conout$" | "aux" | "nul" | "prn"
                )
                && !numbered,
            "invalid sandbox filename"
        );
    }
    Ok(())
}

pub(super) fn sandbox_request(req: &Value) -> Result<Value> {
    let p = &req["project"];
    let targets: Vec<String> = if req["targets"].is_null() {
        vec![text(p, "output").to_owned()]
    } else {
        serde_json::from_value(req["targets"].clone()).context("targets must be a nonempty list")?
    };
    let order = project::validate(p, &targets)?;
    ensure!(
        targets.iter().collect::<BTreeSet<_>>().len() == targets.len(),
        "duplicate sandbox target"
    );
    ensure!(
        fields(&p["nodes"]).values().all(|n| n["op"] != "plugin"),
        "sandbox does not load external plugins"
    );
    let frames = num(&p["frames"]);
    let bounds = |v: &Value| v.as_u64().and_then(|x| usize::try_from(x).ok());
    let (start, stop) = if req["start"].is_null() && req["stop"].is_null() {
        (0, frames)
    } else {
        (
            bounds(&req["start"]).context("invalid sandbox preview interval")?,
            bounds(&req["stop"]).context("invalid sandbox preview interval")?,
        )
    };
    ensure!(
        start < stop && stop <= frames && num(&p["rate"]) <= u32::MAX as usize,
        "invalid sandbox rate or preview interval"
    );
    ensure!(
        stop - start <= MAX_AUDIO / 4 / targets.len(),
        "sandbox result exceeds 128 MiB, request a shorter interval"
    );

    // Only selected node dependencies authorize host reads. Never send private
    // metadata, attachments, or source files for unused branches to the guest.
    let mut subset = json!({
        "format":p["format"], "rate":p["rate"], "frames":frames,
        "output":targets[0], "nodes":{}
    });
    if let Some(seed) = p.get("seed") {
        subset["seed"] = seed.clone();
    }
    for name in order {
        subset["nodes"][&name] = p["nodes"][&name].clone();
    }
    let files = project::files(&subset);
    ensure!(
        files.is_empty() || req["root"].is_string(),
        "provide a dedicated project root for sandbox dictionary inputs"
    );
    ensure!(files.len() <= 4096, "too many sandbox inputs");
    for name in &files {
        sandbox_name(name)?;
    }
    Ok(json!({"project":subset,"targets":targets,"start":start,"stop":stop,"files":files}))
}

pub(super) fn dispatch(req: &Value) -> Result<Value> {
    match text(req, "action") {
        "read_project" => read_project(Path::new(
            req["path"].as_str().context("missing project path")?,
        )),
        _ => bail!("unknown intake action"),
    }
}

// The host writes the canonical JSON header first. Stream file lengths and
// payloads in that order, bounding allocations even for very large files.
pub(super) fn stream_inputs(
    req: &Value,
    mut write: impl FnMut(&[u8]) -> Result<()>,
) -> Result<Value> {
    let checked = sandbox_request(req)?;
    ensure!(
        checked["files"] == req["files"],
        "sandbox file list differs from selected dependencies"
    );
    let mut hashes = json!({});
    let files = list(&checked["files"]);
    if files.is_empty() {
        return Ok(hashes);
    }
    let root = collection::directory(Path::new(text(req, "root"))).context(INPUT_RULE)?;
    let root = root.canonicalize()?;
    let mut remaining = MAX_INPUT;
    let mut buffer = vec![0; MIB];
    for item in files {
        let name = item.as_str().unwrap();
        let path = name
            .split('/')
            .fold(root.clone(), |path, part| path.join(part));
        let mut file = open_input(&path, Some(&root))?;
        let before = file.metadata()?;
        let mut size = before.len();
        ensure!(size <= remaining, "sandbox inputs exceed 256 MiB");
        remaining -= size;
        write(&(size as u32).to_le_bytes())?;
        let mut hash = Sha256::new();
        while size > 0 {
            let n = file.read(&mut buffer[..MIB.min(size as usize)])?;
            ensure!(n > 0, "short sandbox input");
            hash.update(&buffer[..n]);
            write(&buffer[..n])?;
            size -= n as u64;
        }
        check_unchanged(&file, &before)?;
        hashes[name] = json!(format!("{:x}", hash.finalize()));
    }
    Ok(hashes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(root: &Path) -> Value {
        json!({"root":root,"project":{
            "format":"philoop.graph/1", "frames":16, "rate":48000, "seed":123, "output":"mix",
            "attachments":{"private":"other.txt"}, "metadata":{"note":"secret"},
            "nodes":{
                "src":{"op":"kernel","source":"src/tone.rs"},
                "mix":{"op":"mix","inputs":{"a":"src"}},
                "unused":{"op":"kernel","source":"absent.rs"}
            }
        }})
    }

    #[test]
    fn inspect_reads_a_bom_but_rejects_hard_links_and_oversized_files() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let path = root.join("project.json");
        fs::write(&path, b"\xef\xbb\xbf{\"version\":1}")?;
        assert_eq!(read_project(&path)?, json!({"version":1}));
        let alias = root.join("linked.json");
        fs::hard_link(&path, &alias)?;
        assert!(read_project(&path)
            .unwrap_err()
            .to_string()
            .contains("unlinked"));
        fs::remove_file(&alias)?;
        fs::File::create(&path)?.set_len(MAX_JSON + 1)?;
        assert!(read_project(&path)
            .unwrap_err()
            .to_string()
            .contains("16 MiB"));
        Ok(())
    }

    #[test]
    fn selected_inputs_are_streamed_in_bounded_blocks_with_lengths_and_hashes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        fs::create_dir(root.join("src"))?;
        let bytes = vec![42; MIB + 17];
        fs::write(root.join("src/tone.rs"), &bytes)?;
        let mut req = request(&root);
        req["targets"] = json!(["src"]);
        let mut packet = sandbox_request(&req)?;
        assert_eq!(packet["project"]["seed"], 123);
        assert_eq!(packet["project"]["output"], "src");
        assert_eq!(packet["project"]["nodes"].as_object().unwrap().len(), 1);
        assert!(packet["project"].get("metadata").is_none());
        assert!(packet["project"].get("attachments").is_none());
        assert_eq!(packet["files"], json!(["src/tone.rs"]));
        packet["root"] = json!(root);
        let mut result = Vec::new();
        let hashes = stream_inputs(&packet, |data| {
            assert!(data.len() <= MIB);
            result.extend_from_slice(data);
            Ok(())
        })?;
        assert_eq!(&result[..4], &(bytes.len() as u32).to_le_bytes());
        assert_eq!(&result[4..], bytes);
        assert_eq!(hashes["src/tone.rs"], sha(&root.join("src/tone.rs"))?);
        packet["files"] = json!(["other.txt"]);
        assert!(stream_inputs(&packet, |_| panic!("read an unselected file")).is_err());
        Ok(())
    }

    #[test]
    fn sandbox_rejects_reserved_names_and_overflowing_windows_before_any_read() {
        let mut req = request(Path::new("."));
        for name in [
            "NUL",
            "CoNin$.txt",
            "LPT\u{b9}.txt",
            "com\u{b3}/voice",
            "aux .yaml",
            "tone.rs.",
            "project.JSON/a",
            "../outside",
            "a\\b",
            "a:b",
            "a\0b",
        ] {
            req["project"]["nodes"]["src"]["source"] = json!(name);
            assert!(sandbox_request(&req).is_err(), "{name}");
        }
        let mut req = request(Path::new("."));
        req["targets"] = json!(["mix", "src"]);
        req["project"]["frames"] = json!(usize::MAX);
        assert!(sandbox_request(&req)
            .unwrap_err()
            .to_string()
            .contains("128 MiB"));
        req["start"] = json!(0);
        req["stop"] = json!(1);
        assert!(sandbox_request(&req).is_ok());
        req["project"]["rate"] = json!(1_u64 << 32);
        assert!(sandbox_request(&req).is_err());
        req["project"]["rate"] = json!(48000);
        req["project"]["nodes"]["src"]["files"] = Value::Object(
            (0..4096)
                .map(|i| (i.to_string(), json!(format!("input/{i}"))))
                .collect(),
        );
        assert!(sandbox_request(&req)
            .unwrap_err()
            .to_string()
            .contains("too many"));
    }

    #[cfg(unix)]
    #[test]
    fn redirected_inputs_are_rejected_before_streaming() -> Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        fs::create_dir(root.join("src"))?;
        let outside = root.join("private");
        fs::write(&outside, b"private")?;
        symlink(&outside, root.join("src/tone.rs"))?;
        let mut packet = sandbox_request(&request(&root))?;
        packet["root"] = json!(root);
        assert!(stream_inputs(&packet, |_| panic!("followed a symlink")).is_err());
        symlink(&root, root.join("linked"))?;
        assert!(read_project(&root.join("linked/../private")).is_err());
        Ok(())
    }
}
