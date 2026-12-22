//! Optional, one-shot local requests. No discovery step runs a program.
//! The launch plan lives only in this process and is consumed exactly once.
use super::*;
use std::{
    env,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use transcript::{Events, Transcript};

mod transcript;

pub fn task(path: &Path, v: &Value, cmd: &Value) -> Result<Value> {
    ensure!(
        cmd.as_object()
            .is_some_and(|obj| obj.keys().all(|key| matches!(
                key.as_str(),
                "op" | "token"
                    | "path"
                    | "text"
                    | "track"
                    | "frames"
                    | "regions"
                    | "notes"
                    | "clips"
                    | "selection"
                    | "provider"
                    | "model"
                    | "custom_model"
                    | "effort"
                    | "entry"
                    | "listen"
                    | "audio_notes"
            ))),
        "Use frames or regions to select a passage"
    );
    if cmd.get("notes").is_some() || cmd.get("clips").is_some() {
        ensure!(
            cmd["frames"].is_array(),
            "Supply the exact frame range of the selected items"
        );
    }
    // An audio note can carry the whole request, like a spoken message.
    let request = match cmd.get("text") {
        Some(text) => text.as_str().context("Expected text")?,
        None => "",
    };
    ensure!(
        !request.trim().is_empty() || cmd.get("audio_notes").is_some(),
        "Enter a request or record an audio note"
    );
    let mut t = json!({"format":"philoop.handoff/1","workspace":path.file_name().unwrap().to_string_lossy(),"expected_token":v["token"],"project_sha256":v["project_sha256"],"digest":v["digest"],"request":request});
    ensure!(
        cmd.get("regions").is_none() || cmd.get("frames").is_none(),
        "Choose frames or sections"
    );
    ensure!(
        cmd.get("track").is_some() || (cmd.get("notes").is_none() && cmd.get("clips").is_none()),
        "Include the selected track"
    );
    if let Some(names) = cmd.get("regions") {
        let names = names
            .as_array()
            .filter(|a| !a.is_empty())
            .context("Select sections")?;
        let mut spans = vec![];
        for name in names {
            ensure!(name.is_string(), "Expected section name");
            spans.push(span(v, name)?)
        }
        if names.len() == 1 {
            t["region"] = names[0].clone();
            t["frames"] = json!(spans[0])
        } else {
            t["regions"] = json!(names);
            t["spans"] = json!(spans)
        }
    } else if let Some(interval) = cmd.get("frames") {
        ensure!(interval.is_array(), "Supply a frame pair");
        t["frames"] = json!(span(v, interval)?)
    }
    // A selected MIDI clip, or notes in it. A linked copy's notes are the
    // same notes.
    if let Some(selection) = cmd.get("selection") {
        ensure!(
            selection
                .as_object()
                .is_some_and(|m| m.keys().all(|k| matches!(k.as_str(), "clip" | "events"))),
            "Unexpected selection fields. A selection names a clip and optionally its events."
        );
        let clip = field(selection, "clip")?;
        let list = music::playlist::Playlist::read(&v["score"])?;
        let notes = list
            .placements
            .get(clip)
            .and_then(|place| list.patterns.get(&place.pattern))
            .context("Selected clip changed")?;
        if let Some(ids) = selection.get("events") {
            let mut selected = BTreeSet::new();
            for id in ids
                .as_array()
                .filter(|ids| !ids.is_empty())
                .context("Expected event IDs")?
            {
                ensure!(
                    selected.insert(id.as_str().context("Expected event ID")?),
                    "Duplicate event"
                );
            }
            ensure!(
                selected.iter().all(|id| notes.events.contains_key(*id)),
                "Selected notes changed"
            );
        }
        t["selection"] = selection.clone();
    }
    if let Some(track) = cmd.get("track") {
        let key = music::playlist::master_key(field(cmd, "track")?);
        let row = &v["score"]["tracks"][key];
        ensure!(key == "backing" || row.is_object(), "Track changed");
        t["track"] = track.clone();
        for kind in ["notes", "clips"] {
            if let Some(ids) = cmd.get(kind) {
                for id in ids
                    .as_array()
                    .filter(|ids| !ids.is_empty())
                    .context("Invalid selection")?
                {
                    let entry = &v["score"][kind][id.as_str().context("Invalid ID")?];
                    // A Playlist track plays the instrument under its own
                    // ID, and a plain score's track the ones it lists.
                    ensure!(
                        entry.is_object()
                            && if kind == "notes" {
                                if v["score"].get("playlist").is_some() {
                                    entry["instrument"] == key
                                } else {
                                    row["instruments"]
                                        .as_array()
                                        .is_some_and(|a| a.contains(&entry["instrument"]))
                                }
                            } else {
                                entry["track"].as_str().unwrap_or("backing") == key
                            },
                        "Selection changed"
                    );
                    let [left, right] = span(v, &entry["span"])?;
                    let [start, end] = span(v, &cmd["frames"])?;
                    ensure!(
                        start <= left && right <= end,
                        "Selection outside the approved interval"
                    );
                }
                t[kind] = ids.clone();
            }
        }
    }
    Ok(t)
}

/// Send a literal workspace request to an explicitly chosen local program.
/// This Rust-only entry point grants folder access, never a listening lease.
/// Choose the executable and arguments independently of all project data.
pub fn ask(
    desk: &Desk,
    request: &Value,
    executable: &Path,
    args: &[String],
) -> Result<std::process::ExitStatus> {
    ensure!(
        executable.is_absolute() && executable.is_file(),
        "Choose a trusted absolute executable path"
    );
    ensure!(
        request.get("audio_notes").is_none(),
        "Audio notes need a desktop agent session or a saved request"
    );
    let path = desk.path()?;
    let payload = task(path, &desk.view(request)?, request)?;
    let mut child = program(executable)
        .args(args)
        .current_dir(path.parent().context("Missing project folder")?)
        .stdin(Stdio::piped())
        .spawn()?;
    let written = writeln!(
        child.stdin.take().context("Missing input pipe")?,
        "{payload}"
    );
    let status = child.wait()?;
    written?;
    ensure!(status.success(), "Harness exited with {status}");
    Ok(status)
}

/// Authenticate a request against a workspace path supplied independently by
/// the musician. Reconstruct all focus fields through Philoop. Never follow a
/// path in a request.
pub fn verify_request(approved: &Path, data: &Value) -> Result<Value> {
    let path = editable(approved)?;
    ensure!(
        is_song_path(&path),
        "Expected an approved Philoop song (.phlp)"
    );
    let view = snapshot(&path, Some(field(data, "expected_token")?))?;
    let mut cmd = json!({"text":data["request"].as_str().context("Missing request")?});
    let saved = data.get("listening").is_none();
    let notes = data.get("audio_notes");
    if let Some(entries) = notes {
        audio_note_entries(entries, saved)?;
        cmd["audio_notes"] = json!(true);
    }
    for k in ["track", "notes", "clips", "selection"] {
        if let Some(v) = data.get(k) {
            cmd[k] = v.clone();
        }
    }
    if let Some(region) = data.get("region") {
        cmd["regions"] = json!([region]);
    } else if let Some(regions) = data.get("regions") {
        cmd["regions"] = regions.clone();
    } else if let Some(frames) = data.get("frames") {
        cmd["frames"] = frames.clone();
    }
    let mut expected = task(&path, &view, &cmd)?;
    if let Some(entries) = notes {
        expected["audio_notes"] = entries.clone();
    }
    let mut received = data.clone();
    if !saved {
        // A live run's tools and earlier messages are context, not scope.
        let fields = received.as_object_mut().context("Expected a request")?;
        fields.remove("listening");
        if let Some(earlier) = fields.remove("conversation") {
            conversation(earlier["earlier"].clone())?;
        }
    }
    ensure!(
        received == expected,
        "Check the requested project, revision and selection"
    );
    Ok(view)
}

fn fields(entry: &Value, keys: &[&str]) -> bool {
    entry
        .as_object()
        .is_some_and(|m| m.len() == keys.len() && m.keys().all(|k| keys.contains(&k.as_str())))
}
fn length(seconds: &Value) -> bool {
    seconds
        .as_f64()
        .is_some_and(|s| (0.0..=note::SECONDS as f64).contains(&s))
}
fn listed(notes: &Value) -> Result<&Vec<Value>> {
    notes
        .as_array()
        .filter(|a| (1..=note::MOST).contains(&a.len()))
        .with_context(|| format!("Expected 1 to {} audio notes", note::MOST))
}

/// Check a request's audio notes as data. A saved request names each WAV
/// beside it with its SHA-256. A live request offers the listening tool.
fn audio_note_entries(notes: &Value, saved: bool) -> Result<()> {
    if !saved {
        ensure!(
            fields(notes, &["tool", "seconds", "workflow"]),
            "Unexpected audio note fields"
        );
        ensure!(
            listed(&notes["seconds"])?.iter().all(length),
            "Invalid audio note length"
        );
        return Ok(());
    }
    for entry in listed(notes)? {
        ensure!(
            fields(entry, &["file", "sha256", "seconds"]) && length(&entry["seconds"]),
            "Unexpected audio note fields"
        );
        let file = field(entry, "file")?;
        ensure!(
            Path::new(file).file_name() == Some(std::ffi::OsStr::new(file))
                && file.ends_with(".wav"),
            "Expected an audio note beside the request"
        );
        let digest = field(entry, "sha256")?;
        ensure!(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "Invalid audio note digest"
        );
    }
    Ok(())
}

/// Earlier messages from the desktop's conversation, checked as data. Each
/// run starts the harness fresh, so these carry the context forward.
fn conversation(earlier: Value) -> Result<Value> {
    let turns = earlier.as_array().context("Expected earlier messages")?;
    ensure!(turns.len() <= 48, "Too many earlier messages");
    for t in turns {
        ensure!(
            t.as_object().is_some_and(|m| m
                .keys()
                .all(|k| matches!(k.as_str(), "from" | "text" | "audio_notes" | "status")))
                && matches!(t["from"].as_str(), Some("musician" | "agent"))
                && t["text"].is_string()
                && t.get("audio_notes")
                    .is_none_or(|n| listed(n).is_ok_and(|n| n.iter().all(length)))
                && t.get("status").is_none_or(Value::is_string),
            "Unexpected earlier message"
        );
    }
    ensure!(
        serde_json::to_vec(&earlier)?.len() <= 256 * 1024,
        "The conversation is too long. Start a new one."
    );
    Ok(earlier)
}

/// Read a request's audio notes, in order, in the form the agent hears.
pub(super) fn audio_notes(cmd: &Value) -> Result<Vec<(note::Note, Vec<u8>)>> {
    let Some(paths) = cmd.get("audio_notes") else {
        return Ok(vec![]);
    };
    let mut notes = vec![];
    for (i, path) in listed(paths)?.iter().enumerate() {
        let path = Path::new(path.as_str().context("Expected an audio note WAV path")?);
        let note = note::Note::read(path)
            .with_context(|| format!("Could not read audio note {}", i + 1))?;
        ensure!(!note.samples.is_empty(), "Audio note {} is empty", i + 1);
        let bytes = note.wav()?;
        notes.push((note, bytes));
    }
    Ok(notes)
}

fn program(p: &Path) -> Command {
    philoop_engine::helper(p)
}
fn nonce() -> String {
    Uuid::new_v4().simple().to_string()
}
fn plain_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(s) = p.to_str() {
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            let b = rest.as_bytes();
            if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
                return PathBuf::from(rest);
            }
        }
    }
    p.to_path_buf()
}
fn package_files(key: &str) -> Option<(&'static str, &'static [&'static str])> {
    match key {
        "codex" => Some(("@openai/codex", &["bin/codex.js"])),
        _ => None,
    }
}
fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
}
fn effort_label(effort: &str) -> &'static str {
    match effort {
        "none" => "None",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "XHigh",
        "max" => "Max",
        "ultra" => "Ultra",
        _ => "Default",
    }
}
const CODEX_EFFORTS: &[&str] = &["", "low", "medium", "high", "xhigh", "max", "ultra"];
const CODEX_CUSTOM_EFFORTS: &[&str] = &[
    "", "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
const AGY_4_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh"];
const AGY_3_EFFORTS: &[&str] = &["low", "medium", "high"];
const AGY_CUSTOM_EFFORTS: &[&str] = &["", "low", "medium", "high", "xhigh", "max"];
type ModelSpec = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
);
fn provider_models(key: &str) -> &'static [ModelSpec] {
    match key {
        "codex" => &[
            ("gpt-6.3-astra", "GPT-6.3 Astra", CODEX_EFFORTS, ""),
            ("gpt-6.2-astra", "GPT-6.2 Astra", CODEX_EFFORTS, ""),
            ("gpt-6.2-sol", "GPT-6.2 Sol", CODEX_EFFORTS, ""),
            ("gpt-6.1-sol", "GPT-6.1 Sol", CODEX_EFFORTS, ""),
            ("gpt-6.1-terra", "GPT-6.1 Terra", CODEX_EFFORTS, ""),
            ("gpt-6-astra", "GPT-6 Astra", CODEX_EFFORTS, ""),
            ("gpt-6-sol", "GPT-6 Sol", CODEX_EFFORTS, ""),
            ("gpt-6-luna", "GPT-6 Luna", CODEX_EFFORTS, ""),
        ],
        "agy" => &[
            ("gemini-4-neon", "Gemini Neon", AGY_4_EFFORTS, "high"),
            ("gemini-4-carbon", "Gemini Carbon", AGY_3_EFFORTS, "medium"),
            ("gemini-helium", "Gemini Helium", AGY_4_EFFORTS, "high"),
            (
                "gemini-4-hydrogen",
                "Gemini Hydrogen",
                AGY_4_EFFORTS,
                "medium",
            ),
            (
                "gemini-pro-orchestrator-neon",
                "Orchestrator (Neon)",
                &[],
                "",
            ),
            ("gemini-pro-orchestrator", "Orchestrator (Carbon)", &[], ""),
            (
                "claude-opus-5-5",
                "Claude Opus 5.5",
                AGY_3_EFFORTS,
                "medium",
            ),
            (
                "claude-sonnet-5-5",
                "Claude Sonnet 5.5",
                AGY_3_EFFORTS,
                "medium",
            ),
        ],
        _ => &[],
    }
}
fn provider_custom_efforts(key: &str) -> &'static [&'static str] {
    match key {
        "codex" => CODEX_CUSTOM_EFFORTS,
        "agy" => AGY_CUSTOM_EFFORTS,
        _ => &[],
    }
}

// A successful npm exit alone is insufficient. Validate the staged entry
// point before a partial installation can occupy the managed destination.
struct Install {
    stage: tempfile::TempDir,
    destination: PathBuf,
}
impl Install {
    fn commit(self) -> Result<()> {
        let key = self
            .destination
            .file_name()
            .and_then(|v| v.to_str())
            .context("Invalid destination")?;
        let (package, entries) = package_files(key).context("Unknown harness")?;
        let prefix = self.stage.path().join("package");
        let root = prefix.canonicalize()?;
        ensure!(
            root.parent() == Some(self.stage.path().canonicalize()?.as_path())
                && !prefix.is_symlink(),
            "Invalid package folder"
        );
        let dir = prefix.join("node_modules").join(package);
        ensure!(
            entries.iter().any(|f| dir
                .join(f)
                .canonicalize()
                .is_ok_and(|p| p.is_file() && p.starts_with(&root))),
            "Missing local harness entry point"
        );
        ensure!(
            !self.destination.try_exists()? && !self.destination.is_symlink(),
            "Harness folder occupied"
        );
        fs::rename(prefix, self.destination)?;
        Ok(())
    }
}
fn installation_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![];
    if let Some(home) =
        env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
    {
        dirs.extend([home.join(".local/bin"), home.join(".bun/bin")]);
    }
    if cfg!(windows) {
        for (k, rel) in [
            ("LOCALAPPDATA", "Programs/OpenAI/Codex/bin"),
            ("LOCALAPPDATA", "agy/bin"),
            ("LOCALAPPDATA", "Microsoft/WinGet/Links"),
            ("ProgramFiles", "nodejs"),
            ("LOCALAPPDATA", "Programs/nodejs"),
            ("APPDATA", "npm"),
        ] {
            if let Some(p) = env::var_os(k) {
                dirs.push(PathBuf::from(p).join(rel))
            }
        }
    } else {
        dirs.extend([
            "/opt/homebrew/bin".into(),
            "/usr/local/bin".into(),
            "/usr/bin".into(),
        ])
    }
    dirs
}
fn scan(root: &Path, path_only: bool) -> Result<Value> {
    let dir = home()?.join("Harnesses");
    let cwd = env::current_dir()?.canonicalize()?;
    let mut dirs = if path_only {
        Vec::new()
    } else {
        installation_dirs()
    };
    dirs.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    dirs.retain(|p| p.is_absolute() && !p.to_string_lossy().starts_with(r"\\"));
    let safe = |p: PathBuf| {
        let p = p.canonicalize().ok()?;
        (p.is_file() && !p.starts_with(root) && p.parent() != Some(cwd.as_path())).then_some(p)
    };
    let native = |id: &str| {
        dirs.iter().find_map(|d| {
            let p = safe(d.join(format!("{id}{}", env::consts::EXE_SUFFIX)))?;
            #[cfg(windows)]
            if !p.extension()?.eq_ignore_ascii_case("exe") {
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if p.metadata().ok()?.permissions().mode() & 0o111 == 0 {
                    return None;
                }
            }
            Some(p)
        })
    };
    let node = native("node");
    let mut modules = vec![];
    for p in node
        .iter()
        .filter_map(|n| n.parent())
        .chain(dirs.iter().map(PathBuf::as_path))
    {
        modules.push(p.join("node_modules"));
        if let Some(parent) = p.parent() {
            modules.push(parent.join("lib/node_modules"))
        }
    }
    let npm = node.as_ref().and_then(|_| {
        modules
            .iter()
            .find_map(|d| safe(d.join("npm/bin/npm-cli.js")))
    });
    let mut items = vec![];
    for (id, name, model, model_name, effort, install_url) in [
        ("codex", "Codex", "gpt-6.3-astra", "GPT-6.3 Astra", "", None),
        (
            "agy",
            "Antigravity",
            "gemini-helium",
            "Gemini Helium",
            "high",
            Some("https://antigravity.google/docs/getting-started?tab=cli"),
        ),
    ] {
        let dest = dir.join(id);
        let (package, managed, entry, occupied) =
            if let Some((package, entries)) = package_files(id) {
                let package_entry = |m: &Path| {
                    node.as_ref()
                        .and_then(|_| entries.iter().find_map(|f| safe(m.join(package).join(f))))
                };
                let managed = package_entry(&dest.join("node_modules"));
                let entry = managed
                    .clone()
                    .or_else(|| native(id))
                    .or_else(|| modules.iter().find_map(|m| package_entry(m)));
                (
                    package,
                    managed.is_some(),
                    entry,
                    dest.symlink_metadata().is_ok(),
                )
            } else {
                ("", false, native(id), false)
            };
        let models: Vec<Value> = provider_models(id)
            .iter()
            .map(|(m_id, m_name, efforts, default_effort)| {
                json!({
                    "id": m_id,
                    "name": m_name,
                    "efforts": efforts,
                    "default_effort": default_effort,
                })
            })
            .collect();
        items.push(json!({
            "id": id,
            "name": name,
            "package": package,
            "model": model,
            "model_name": model_name,
            "effort": effort,
            "models": models,
            "custom_efforts": provider_custom_efforts(id),
            "entry": entry,
            "managed": managed,
            "occupied": occupied,
            "install_url": install_url,
        }));
    }
    Ok(json!({"ticket":nonce(),"root":dir,"items":items,"node":node,"npm":npm}))
}
fn provider<'a>(catalog: &'a Value, key: &str) -> Result<&'a Value> {
    catalog["items"]
        .as_array()
        .and_then(|a| a.iter().find(|row| row["id"] == key))
        .context("Refresh the list and choose the harness again")
}

struct Review {
    parent_token: Value,
    info: Value,
    scope: Value,
    folder: PathBuf,
    pins: Vec<(PathBuf, String)>,
    // The exact reviewed bytes, in order. A later recording never joins this run.
    notes: Vec<Vec<u8>>,
    // The reviewed arguments choose how the harness reports.
    events: Events,
    epoch: u64,
}
fn pin(path: &Path) -> Result<(PathBuf, String)> {
    Ok((path.into(), hash(path)?))
}
fn verify(pins: &[(PathBuf, String)]) -> Result<()> {
    for (path, digest) in pins {
        ensure!(hash(path)? == *digest, "Tools changed. Try again.")
    }
    Ok(())
}
fn review(desk: &Desk, cmd: &Value, earlier: Option<Value>, path_only: bool) -> Result<Review> {
    let path = desk.path()?;
    let root = path.parent().unwrap();
    let v = desk.view(cmd)?;
    let mut data = task(path, &v, cmd)?;
    let notes = audio_notes(cmd)?;
    let described: Vec<Value> = notes.iter().map(|(n, b)| note::describe(n, b)).collect();
    let cat = scan(root, path_only)?;
    let key = field(cmd, "provider")?;
    let p = provider(&cat, key)?;
    ensure!(
        cmd["listen"] == true && p["entry"] == cmd["entry"],
        "Choose the harness again"
    );
    let requested = field(cmd, "model")?;
    let (chosen_model, chosen_model_name, allowed_efforts, default_effort) = if let Some(chosen) = p
        ["models"]
        .as_array()
        .and_then(|models| models.iter().find(|m| m["id"] == requested))
    {
        let efforts: Vec<String> = chosen["efforts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let default = chosen["default_effort"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        (
            field(chosen, "id")?.to_owned(),
            field(chosen, "name")?.to_owned(),
            efforts,
            default,
        )
    } else if cmd["custom_model"] == true {
        ensure!(valid_model_id(requested), "Enter a valid model ID");
        let efforts: Vec<String> = p["custom_efforts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        (
            requested.to_owned(),
            requested.to_owned(),
            efforts,
            String::new(),
        )
    } else {
        bail!("Choose the harness again");
    };
    let chosen_effort = match cmd.get("effort") {
        None | Some(Value::Null) => default_effort,
        Some(v) => {
            let e = v.as_str().context("Choose a supported reasoning level")?;
            let valid = if allowed_efforts.is_empty() {
                e.is_empty()
            } else {
                allowed_efforts.iter().any(|allowed| allowed == e)
            };
            ensure!(valid, "Choose a supported reasoning level");
            e.to_owned()
        }
    };
    let model_display = if chosen_effort.is_empty() {
        chosen_model_name
    } else {
        format!("{chosen_model_name} ({})", effort_label(&chosen_effort))
    };
    let entry = Path::new(field(p, "entry")?);
    let mut pins = vec![pin(entry)?];
    let mut argv = vec![];
    if entry.extension().is_some_and(|s| s == "js") {
        let node = Path::new(field(&cat, "node")?);
        pins.push(pin(node)?);
        argv.push(json!(node));
    }
    argv.push(json!(entry));
    let host = philoop_engine::bundled("philoop-agent")?;
    ensure!(!host.starts_with(root), "Keep the app outside the song");
    pins.push(pin(&host)?);
    let run = nonce();
    let folder = env::temp_dir()
        .canonicalize()?
        .join(format!("{}{run}", note::RUN_FOLDER));
    ensure!(
        !folder.starts_with(root),
        "Choose a temporary directory outside the song"
    );
    let server = format!("philoop_{}", &run[..10]);
    let spans = data.get("spans").cloned().unwrap_or_else(|| {
        json!([data
            .get("frames")
            .cloned()
            .unwrap_or(json!([0, v["frames"]]))])
    });
    let mut scope = listen::Listener::new(path, &v, spans.clone())
        .scope()
        .clone();
    let mut tools = vec!["listen"];
    if !notes.is_empty() {
        tools.push("audio_note");
        scope["audio_notes"] = json!(described);
    }
    let args = json!(["--listen", folder]);
    let mut listening = json!({"rate":v["rate"],"spans":spans,"seconds":15});
    if key == "codex" {
        let tools = tools
            .iter()
            .map(|t| format!("{t}={{approval_mode=\"approve\"}}"))
            .collect::<Vec<_>>()
            .join(",");
        let config=format!("mcp_servers.{server}={{command={},args={args},required=true,tool_timeout_sec=150,tools={{{tools}}}}}",json!(host));
        argv.extend([
            json!("exec"),
            json!("--json"),
            json!("--model"),
            json!(chosen_model),
            json!("--sandbox"),
            json!("workspace-write"),
            json!("--skip-git-repo-check"),
            json!("-c"),
            json!(config),
        ]);
        if !chosen_effort.is_empty() {
            argv.extend([
                json!("-c"),
                json!(format!("model_reasoning_effort=\"{chosen_effort}\"")),
            ]);
        }
        argv.push(json!("-"));
    } else {
        let plain_root = plain_path(root);
        let plain_folder = plain_path(&folder);
        let plain_host = plain_path(&host);
        let mcp_dir = plain_folder.join("mcp");
        let audio_dir = mcp_dir.join("audio");
        let settings_file = plain_folder.join("settings.json");
        scope["audio_dir"] = json!(&audio_dir);
        let eager: serde_json::Map<String, Value> = tools
            .iter()
            .map(|&t| (t.to_owned(), json!({"eager":true})))
            .collect();
        let mcp_config = json!({
            "mcpServers": {
                server.clone(): {
                    "command": &plain_host,
                    "args": ["--listen", &plain_folder],
                    "enabledTools": tools,
                    "timeoutSeconds": 150,
                    "tools": eager,
                }
            }
        });
        let mut allow = vec![
            format!("mcp({server}/*)"),
            format!("read_file({})", mcp_dir.display()),
            format!("command({})", plain_host.display()),
        ];
        if let Some(host_dir) = plain_host.parent() {
            allow.push(format!("read_file({})", host_dir.display()));
        }
        let settings = json!({
            "trustedWorkspaces": [&plain_root, &mcp_dir],
            "permissions": { "allow": allow },
        });
        listening["mcp_config"] = mcp_config;
        listening["settings"] = settings;
        argv.extend([
            json!("--no-server"),
            json!("--add-dir"),
            json!(&mcp_dir),
            json!("--settings"),
            json!(&settings_file),
            json!("--model"),
            json!(chosen_model),
        ]);
        if !chosen_effort.is_empty() {
            argv.extend([json!("--effort"), json!(&chosen_effort)]);
        }
        argv.extend([
            json!("--disable-slash-commands"),
            json!("--input-format"),
            json!("stream-json"),
            json!("--output-format"),
            json!("stream-json"),
        ]);
    }
    let agent_host = if key == "agy" {
        plain_path(&host)
    } else {
        host.clone()
    };
    data["listening"] = json!({"server":server,"tool":"listen","rate":v["rate"],"max_windows":64,"max_seconds":15,"philoop_agent":agent_host,
        "workflow":"Verify the approved workspace independently. Use philoop_agent JSON lines on stdin with op describe (for Playlist ops, PACT DSP syntax, pact_ui monolithic faceplate schema, and oac_view_schema for plugin_view) and op open with the absolute path. Check token and digest, call listen before editing. You can synthesize portable PACT instruments and effects with pact_compile, add_track with kind instrument or instrument (pact_source + optional pact_ui bespoke monolithic faceplate + optional pact_theme modular OAC style), and add_effect. Use OAC (plugin_inspect, plugin_set, plugin_tool) to control plugins headlessly, and use plugin_view only when surfacing a temporary focused agent micro-UI for the musician (which automatically opens in the foreground styled with the plugin's modular theme). Preserve IDs. Repeat listen on the new revision and compare audio. Explain the changes and controls. Never use a device or send other files."});
    if key == "codex" {
        data["listening"]["code_mode"] = json!("In Code Mode, use audio(block) for MCP audio and text(block.text) for metadata. Never print base64.");
    } else {
        data["listening"]["audio_files"] = json!("When listen or audio_note returns WAV paths in files or file, call read_file on each WAV path right away to hear the audio.");
    }
    if let Some(earlier) = earlier {
        data["conversation"] = json!({"earlier":earlier,
            "about":"Earlier messages between the musician and you in this song, oldest first. Each run starts you fresh, so read them before acting on the new request. Only the newest message's audio notes can be played."});
    }
    if !notes.is_empty() {
        let seconds: Vec<Value> = described.iter().map(|d| d["seconds"].clone()).collect();
        let note_workflow = if key == "agy" {
            "The musician recorded or attached these notes, in order, as part of the request. They can hold speech, singing, humming, playing or a reference recording. Before listen or any edit, call audio_note with each number from 1, then call read_file on each returned WAV file path and follow what you hear together with the request text."
        } else {
            "The musician recorded or attached these notes, in order, as part of the request. They can hold speech, singing, humming, playing or a reference recording. Before listen or any edit, call audio_note with each number from 1 and follow what you hear together with the request text."
        };
        data["audio_notes"] =
            json!({"tool":"audio_note","seconds":seconds,"workflow":note_workflow});
        listening["audio_notes"] = json!(seconds);
    }
    let info = json!({"id":run,"argv":argv,"cwd":root,"harness":p["name"],"model":model_display,"listening":listening,"stdin":format!("{}\n",serde_json::to_string_pretty(&data)?)});
    Ok(Review {
        parent_token: v["token"].clone(),
        info,
        scope,
        folder,
        pins,
        notes: notes.into_iter().map(|(_, bytes)| bytes).collect(),
        events: if key == "codex" {
            Events::Codex
        } else {
            Events::Antigravity
        },
        epoch: 0,
    })
}

#[derive(Default)]
pub struct Harness {
    path_only: bool,
    review: Option<Review>,
    catalog: Value,
    tools: Vec<(PathBuf, String)>,
    active: Option<Job>,
    listening_path: Option<PathBuf>,
    // How many audio notes the active run offered.
    notes: usize,
    installer: Option<Job>,
    fence: Fence,
}

/// Independent of the serial authoring queue. Dropping the exclusive lock
/// revokes both existing and freshly started listeners, even after a crash.
#[derive(Default, Clone)]
pub struct Fence(Arc<Mutex<Run>>);
#[derive(Default)]
struct Run {
    epoch: u64,
    lease: Option<(fs::File, PathBuf, Arc<Mutex<Child>>)>,
}
impl Run {
    fn revoke(&mut self) {
        self.epoch += 1;
        if let Some((file, scope, child)) = self.lease.take() {
            drop(file);
            let _ = fs::remove_file(&scope);
            let _ = fs::remove_dir_all(scope.with_file_name("mcp").join("audio"));
            let _ = child.lock().unwrap().kill();
        }
    }
}
impl Fence {
    pub fn revoke(&self) {
        self.0.lock().unwrap().revoke()
    }

    // A large import can occupy the authoring worker long after the selected
    // process exits. A descendant may also keep its output pipe open.
    fn watch(&self, child: Arc<Mutex<Child>>) -> Result<()> {
        #[cfg(windows)]
        let handle = {
            use std::os::windows::io::AsHandle;
            child.lock().unwrap().as_handle().try_clone_to_owned()?
        };
        let fence = self.clone();
        thread::Builder::new()
            .name("Philoop listening lifetime".into())
            .spawn(move || {
                #[cfg(windows)]
                {
                    use std::os::windows::io::AsRawHandle;
                    use windows_sys::Win32::System::Threading::{WaitForSingleObject, INFINITE};
                    // SAFETY: the duplicate is owned here until the wait returns.
                    // Fail closed on a wait error.
                    unsafe { WaitForSingleObject(handle.as_raw_handle(), INFINITE) };
                }
                #[cfg(not(windows))]
                while matches!(child.lock().unwrap().try_wait(), Ok(None)) {
                    thread::sleep(Duration::from_millis(2));
                }
                let mut run = fence.0.lock().unwrap();
                if run
                    .lease
                    .as_ref()
                    .is_some_and(|(_, _, current)| Arc::ptr_eq(current, &child))
                {
                    run.revoke();
                }
            })?;
        Ok(())
    }
}
struct Job {
    child: Arc<Mutex<Child>>,
    stage: PathBuf,
    started: Instant,
    // The reply and log so far, and the threads that read them.
    transcript: Arc<Mutex<Transcript>>,
    readers: thread::JoinHandle<()>,
    install: Option<Install>,
    progress: Value,
    // The run's private folder, with its staged audio notes.
    cleanup: Option<note::Folder>,
}
impl Job {
    fn stop(&mut self) {
        let _ = fs::remove_file(self.stage.join("scope.json"));
        let _ = fs::remove_dir_all(self.stage.join("mcp/audio"));
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        self.fence.revoke();
        for j in [&mut self.active, &mut self.installer]
            .into_iter()
            .flatten()
        {
            j.stop()
        }
    }
}
fn spawn(
    mut c: Command,
    stage: PathBuf,
    input: Option<String>,
    events: Events,
    install: Option<Install>,
) -> Result<Job> {
    let mut child = c
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(text) = input {
        let mut pipe = child.stdin.take().unwrap();
        thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (transcript, readers) = transcript::follow(events, stdout, stderr);
    Ok(Job {
        child: Arc::new(Mutex::new(child)),
        stage,
        started: Instant::now(),
        transcript,
        readers,
        install,
        progress: Value::Null,
        cleanup: None,
    })
}
impl Harness {
    /// Skip system installation directories when rehearsing with synthetic tools.
    /// Managed installations still come from the caller's Philoop home.
    pub fn path_only(mut self) -> Self {
        self.path_only = true;
        self
    }

    pub fn fence(&self) -> Fence {
        self.fence.clone()
    }

    /// Whether a harness run is active, so its reply may be growing.
    pub fn running(&self) -> bool {
        self.active.is_some()
    }
    pub fn handle(&mut self, desk: &mut Desk, cmd: &Value) -> Result<Value> {
        let op = field(cmd, "op")?;
        if op == "cancel_harness" {
            self.fence.revoke();
            if let Some(j) = &mut self.active {
                j.stop()
            }
            return Ok(json!({}));
        }
        ensure!(
            self.active.is_none()
                || !matches!(op, "new" | "open" | "review" | "run_harness" | "save_song"),
            "Stop the active harness first"
        );
        match op {
            "discover_harnesses" => {
                let cat = scan(desk.path()?.parent().unwrap(), self.path_only)?;
                self.tools.clear();
                if cat["npm"].is_string() {
                    for k in ["node", "npm"] {
                        self.tools.push(pin(Path::new(field(&cat, k)?))?)
                    }
                }
                self.catalog = cat;
                Ok(json!({"catalog":self.catalog}))
            }
            "install_harness" => {
                let reviewed = self.catalog.take();
                let key = field(cmd, "provider")?;
                let root = desk.path()?.parent().unwrap();
                let current = scan(root, self.path_only)?;
                let p = provider(&current, key)?;
                ensure!(
                    self.installer.is_none()
                        && package_files(key).is_some()
                        && reviewed["ticket"] == cmd["ticket"]
                        && self.tools.len() == 2
                        && ["root", "node", "npm", "items"]
                            .iter()
                            .all(|k| reviewed[k] == current[k])
                        && p["entry"].is_null()
                        && p["occupied"] == false,
                    "Refresh and review a missing harness first"
                );
                verify(&self.tools)?;
                let dir = Path::new(field(&current, "root")?);
                ensure!(
                    dir.is_absolute() && !dir.is_symlink(),
                    "Choose a clean installation folder"
                );
                fs::create_dir_all(dir)?;
                ensure!(
                    !dir.canonicalize()?.starts_with(root),
                    "Install outside the song"
                );
                let setup = tempfile::tempdir_in(dir)?;
                let stage = setup.path().to_owned();
                let prefix = stage.join("package");
                fs::create_dir(&prefix)?;
                let mut c = program(&self.tools[0].0);
                let node_dir = self.tools[0].0.parent().context("Invalid Node path")?;
                let path = env::var_os("PATH").unwrap_or_default();
                c.env(
                    "PATH",
                    env::join_paths(
                        std::iter::once(node_dir.to_owned()).chain(env::split_paths(&path)),
                    )?,
                );
                c.arg(&self.tools[1].0)
                    .arg("install")
                    .arg("--prefix")
                    .arg(&prefix)
                    .args([
                        "--no-global",
                        "--no-save",
                        "--no-package-lock",
                        "--no-audit",
                        "--no-fund",
                        "--include=optional",
                        "--registry=https://registry.npmjs.org/",
                    ])
                    .arg(format!("{}@latest", field(p, "package")?))
                    .current_dir(&stage);
                self.installer = Some(spawn(
                    c,
                    stage,
                    None,
                    Events::Text,
                    Some(Install {
                        stage: setup,
                        destination: dir.join(key),
                    }),
                )?);
                Ok(json!({}))
            }
            "review" => {
                self.review = None;
                // Earlier messages are context for the harness, not part of the request.
                let mut stripped = cmd.clone();
                let earlier = stripped
                    .as_object_mut()
                    .context("Expected a request")?
                    .remove("conversation")
                    .map(conversation)
                    .transpose()?;
                let mut plan = review(desk, &stripped, earlier, self.path_only)?;
                plan.epoch = self.fence.0.lock().unwrap().epoch;
                let result = json!({"review":plan.info});
                self.review = Some(plan);
                Ok(result)
            }
            "run_harness" => {
                let plan = self.review.take().context("Send the message again")?;
                let parent = desk.view(cmd)?;
                let listening = PathBuf::from(field(&plan.scope, "workspace")?);
                let v = snapshot(&listening, Some(field(&plan.scope, "token")?))?;
                ensure!(
                    parent["token"] == plan.parent_token
                        && cmd["id"] == plan.info["id"]
                        && cmd["listen"] == true
                        && plan.scope["token"] == v["token"]
                        && plan.scope["digest"] == v["digest"]
                        && listening.parent() == desk.path()?.parent(),
                    "The song changed. Send the message again."
                );
                verify(&plan.pins)?;
                let argv: Vec<String> = serde_json::from_value(plan.info["argv"].clone())?;
                let mut c = program(Path::new(&argv[0]));
                let cwd = desk.path()?.parent().unwrap();
                c.args(&argv[1..])
                    .current_dir(if plan.events == Events::Antigravity {
                        plain_path(cwd)
                    } else {
                        cwd.to_path_buf()
                    });
                let stage = note::Folder::new(plan.folder.clone())?;
                let lease = fs::File::create_new(plan.folder.join("owner.lock"))?;
                lease.try_lock()?;
                let mcp_config = &plan.info["listening"]["mcp_config"];
                if !mcp_config.is_null() {
                    let agents = plan.folder.join("mcp/.agents");
                    fs::create_dir_all(&agents)?;
                    fresh(
                        &agents.join("mcp_config.json"),
                        &serde_json::to_vec(mcp_config)?,
                    )?;
                }
                let settings = &plan.info["listening"]["settings"];
                if !settings.is_null() {
                    let file = plan.folder.join("settings.json");
                    fresh(&file, &serde_json::to_vec(settings)?)?;
                }
                // The listener checks these private copies against the reviewed digests.
                for (i, bytes) in plan.notes.iter().enumerate() {
                    fresh(&plan.folder.join(listen::note_file(i + 1)), bytes)?;
                }
                let scope = plan.folder.join("scope.json");
                let mut run = self.fence.0.lock().unwrap();
                ensure!(plan.epoch == run.epoch, "Listening request cancelled");
                let raw_stdin = field(&plan.info, "stdin")?.to_owned();
                let input = if plan.events == Events::Antigravity {
                    let prompt = format!("Follow the Philoop JSON request.\n\n{raw_stdin}");
                    format!("{}\n", json!({"event":"user","message":{"content":prompt}}))
                } else {
                    raw_stdin
                };
                let mut job = spawn(c, plan.folder, Some(input), plan.events, None)?;
                job.cleanup = Some(stage);
                let mut permission = plan.scope;
                permission["harness_pid"] = json!(job.child.lock().unwrap().id());
                run.lease = Some((lease, scope.clone(), job.child.clone()));
                drop(run);
                let publish = || -> Result<()> {
                    fresh(&scope, &serde_json::to_vec(&permission)?)?;
                    ensure!(
                        self.fence.0.lock().unwrap().epoch == plan.epoch,
                        "Listening request cancelled"
                    );
                    self.fence.watch(job.child.clone())
                };
                if let Err(e) = publish() {
                    self.fence.revoke();
                    job.stop();
                    return Err(e);
                }
                self.listening_path = Some(listening);
                self.notes = plan.notes.len();
                self.active = Some(job);
                Ok(json!({"started":true}))
            }
            _ => {
                let mut result = desk.request(cmd, true)?;
                if result["opened"] == true {
                    self.review = None;
                    self.catalog = Value::Null
                }
                if (crate::PLANNED.contains(&op)
                    || crate::FILED.contains(&op)
                    || matches!(op, "undo" | "redo" | "import"))
                    && result["score"].get("playlist").is_some()
                {
                    let (op, target) = if matches!(op, "undo" | "redo") {
                        ("reverse_edit", &result["target"])
                    } else {
                        (op, &cmd["target"])
                    };
                    let mut reply = json!({"receipt":{
                        "op":op,"base":cmd["token"],"token":result["token"],"target":target,
                        "reversible":result["reversible"],"path":desk.path()?
                    },"digest":result["digest"]});
                    if cmd["direct"] == true {
                        // The transaction has already committed. Keep the receipt
                        // even if building its display projection fails.
                        match crate::display::song(desk.path()?, &result) {
                            Ok(song) => reply["song"] = song,
                            Err(e) => {
                                reply["error"] =
                                    json!(format!("Saved, but could not display the song. {e:#}"))
                            }
                        }
                    } else {
                        reply["status"] = json!("Song saved");
                    }
                    return Ok(reply);
                }
                if matches!(op, "section" | "import") {
                    result = json!({"status":"Song saved","digest":result["digest"]})
                }
                Ok(result)
            }
        }
    }
    pub fn poll(&mut self, desk: &mut Desk) -> Result<Option<Value>> {
        for install in [false, true] {
            let slot = if install {
                &mut self.installer
            } else {
                &mut self.active
            };
            let Some(j) = slot.as_mut() else { continue };
            if j.install.is_some() && j.started.elapsed() > Duration::from_secs(300) {
                j.stop()
            }
            let status = j.child.lock().unwrap().try_wait()?;
            if !install && status.is_none() {
                // The reply, log and step as they grow, with listening progress.
                let mut update = j.transcript.lock().unwrap().update();
                if let Some(p) = preview_report(&j.stage) {
                    if p != j.progress {
                        j.progress = p;
                        let summary = preview_summary(&j.progress, self.notes);
                        update.insert("listening".into(), json!(summary));
                    }
                }
                if !update.is_empty() {
                    return Ok(Some(Value::Object(update)));
                }
            }
            let Some(status) = status else {
                continue;
            };
            if !install {
                self.fence.revoke();
            }
            let j = slot.take().unwrap();
            // A descendant can keep the pipe open. Give the reader time to
            // drain without waiting indefinitely for unrelated processes.
            for _ in 0..20 {
                if j.readers.is_finished() {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            let (reply, log) = {
                let t = j.transcript.lock().unwrap();
                (t.reply.clone(), t.log.clone())
            };
            if let Some(setup) = j.install {
                let installed = if status.success() {
                    setup.commit()
                } else {
                    Err(anyhow::anyhow!("npm exited with {status}. {reply}{log}"))
                };
                let mut result = self.handle(desk, &json!({"op":"discover_harnesses"}))?;
                result["setup_finished"] = json!(true);
                result["setup_failed"] = json!(installed.is_err());
                result["setup_message"] = match installed {
                    Ok(()) => json!("Installed. Select Use to choose the harness."),
                    Err(e) => json!(format!("Installation failed. {e:#}")),
                };
                return Ok(Some(result));
            }
            let progress = preview_report(&j.stage).unwrap_or(j.progress);
            drop(j.cleanup);
            let ws = self
                .listening_path
                .take()
                .context("Missing listening workspace")?;
            let digest = snapshot(&ws, None)
                .ok()
                .and_then(|v| v["digest"].as_str().map(str::to_owned));
            let summary = final_preview(&ws, &progress, std::mem::take(&mut self.notes));
            return Ok(Some(
                json!({"finished":true,"reply":reply,"log":log,"success":status.success(),
                    "digest":digest,"status":format!("Harness exited with {status}"),"listening":summary}),
            ));
        }
        Ok(None)
    }
}

pub(super) fn final_preview(path: &Path, progress: &Value, notes: usize) -> String {
    let mix = if progress["token"].is_null() {
        "The harness received no mix previews.".into()
    } else if snapshot(path, None).is_ok_and(|v| v["token"] == progress["token"]) {
        excerpts(progress)
    } else {
        "The harness did not preview the final edit.".into()
    };
    match heard(progress, notes) {
        Some(notes) => format!("{mix} {notes}"),
        None if notes == 0 => mix,
        None if notes == 1 => format!("{mix} The harness never requested your audio note."),
        None => format!("{mix} The harness never requested your audio notes."),
    }
}

// Which of the run's audio notes Philoop returned, if any.
fn heard(progress: &Value, notes: usize) -> Option<String> {
    let returned = progress["notes"].as_array().map_or(0, Vec::len);
    Some(match (notes, returned) {
        (_, 0) => return None,
        (1, _) => "Philoop returned your audio note.".into(),
        (n, r) if r >= n => format!("Philoop returned all {n} of your audio notes."),
        (n, r) => format!("Philoop returned {r} of your {n} audio notes."),
    })
}

fn preview_report(folder: &Path) -> Option<Value> {
    let f = fs::File::open(folder.join("progress.json")).ok()?;
    let p: Value = serde_json::from_reader(f.take(4096)).ok()?;
    let listened = p["token"].is_string()
        && ["excerpts", "pairs", "missing"]
            .iter()
            .all(|k| p[k].as_u64().is_some_and(|n| n <= 64));
    let notes = p["notes"]
        .as_array()
        .is_some_and(|a| !a.is_empty() && a.len() <= note::MOST);
    (listened || p.get("token").is_none() && notes).then_some(p)
}
fn excerpts(progress: &Value) -> String {
    format!(
        "Returned {} excerpts, {} paired with originals, {} missing.",
        progress["excerpts"], progress["pairs"], progress["missing"]
    )
}
fn preview_summary(progress: &Value, notes: usize) -> String {
    let mix = if progress["token"].is_string() {
        excerpts(progress)
    } else {
        "No mix previews yet.".into()
    };
    match heard(progress, notes) {
        Some(notes) => format!("{mix} {notes}"),
        None => mix,
    }
}

#[test]
fn installation_requires_a_local_entry_and_vacant_destination() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let destination = dir.path().join("codex");
    let setup = |complete: bool| -> Result<Install> {
        let stage = tempfile::tempdir_in(dir.path())?;
        let bin = stage.path().join("package/node_modules/@openai/codex/bin");
        fs::create_dir_all(&bin)?;
        if complete {
            fs::write(bin.join("codex.js"), b"fixture")?
        }
        Ok(Install {
            stage,
            destination: destination.clone(),
        })
    };
    assert!(setup(false)?.commit().is_err());
    assert!(!destination.exists());
    setup(true)?.commit()?;
    assert!(setup(true)?.commit().is_err());
    assert_eq!(
        fs::read(destination.join("node_modules/@openai/codex/bin/codex.js"))?,
        b"fixture"
    );
    Ok(())
}

#[test]
fn revoke_stops_the_selected_child_without_waiting_for_authoring() -> Result<()> {
    const ROOT: &str = "PHILOOP_TEST_HARNESS_ROOT";
    if let Some(p) = env::var_os(ROOT) {
        let dir = PathBuf::from(p);
        fs::write(dir.join("running"), b"")?;
        thread::sleep(Duration::from_secs(4));
        fs::write(dir.join("finished"), b"")?;
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let stage = root.join(format!("{}test", note::RUN_FOLDER));
    let folder = note::Folder::new(stage.clone())?;
    let owner = fs::File::create_new(stage.join("owner.lock"))?;
    owner.try_lock()?;
    let scope = stage.join("scope.json");
    fs::write(&scope, b"{}")?;
    let mut c = program(&env::current_exe()?);
    c.env(ROOT, root).args([
        "--exact",
        "harness::revoke_stops_the_selected_child_without_waiting_for_authoring",
    ]);
    let mut job = spawn(c, stage.clone(), None, Events::Text, None)?;
    let child = job.child.clone();
    job.cleanup = Some(folder);
    let mut h = Harness::default();
    h.active = Some(job);
    let fence = h.fence();
    fence.0.lock().unwrap().lease = Some((owner, scope.clone(), child.clone()));
    fence.watch(child.clone())?;
    let start = Instant::now();
    while !root.join("running").exists() {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
    fence.revoke();
    assert!(!scope.exists());
    assert!(fs::File::open(stage.join("owner.lock"))?.try_lock().is_ok());
    // Listening has ended, but a start leaves the folder to its run.
    note::reclaim(root);
    assert!(stage.exists());
    drop(h);
    assert!(child
        .lock()
        .unwrap()
        .try_wait()?
        .is_some_and(|status| !status.success()));
    assert!(!stage.exists() && !root.join("finished").exists());
    Ok(())
}

#[test]
fn natural_exit_ends_listening_without_an_authoring_poll() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let scope = dir.path().join("scope.json");
    let lock = dir.path().join("owner.lock");
    let owner = fs::File::create_new(&lock)?;
    owner.try_lock()?;
    fs::write(&scope, b"{}")?;
    let mut c = program(&env::current_exe()?);
    c.arg("--list");
    let job = spawn(c, dir.path().to_owned(), None, Events::Text, None)?;
    let child = job.child.clone();
    let fence = Fence::default();
    fence.0.lock().unwrap().lease = Some((owner, scope.clone(), child.clone()));
    fence.watch(child.clone())?;
    let start = Instant::now();
    while scope.exists() {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    }
    assert!(child.lock().unwrap().wait()?.success());
    assert!(fs::File::open(lock)?.try_lock().is_ok());
    assert!(fence.0.lock().unwrap().lease.is_none());
    Ok(())
}
