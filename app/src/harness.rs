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
    if let Some(selection) = cmd.get("selection") {
        let track = field(cmd, "track")?;
        let pattern = field(selection, "pattern")?;
        let events = super::selected_events(selection)?;
        let list = music::playlist::Playlist::read(&v["score"])?;
        let p = list.patterns.get(pattern).context("Missing pattern")?;
        // The MIDI clip plays on the track, through the selected copy or,
        // for a shared edit, any copy.
        let copy = selection["placement"].as_str();
        ensure!(
            events.iter().all(|id| p.events.contains_key(*id))
                && p.track == track
                && list
                    .placements
                    .iter()
                    .any(|(id, a)| a.pattern == pattern && copy.is_none_or(|c| c == id)),
            "Selected hit or track changed"
        );
        if let Some(place) = selection.get("placement") {
            ensure!(
                list.placements
                    .get(place.as_str().context("Missing placement")?)
                    .is_some_and(|a| a.pattern == pattern),
                "Placement changed"
            );
        }
        ensure!(
            selection
                .as_object()
                .unwrap()
                .keys()
                .all(|k| matches!(k.as_str(), "pattern" | "event" | "events" | "placement")),
            "Unexpected selection fields"
        );
        t["selection"] = selection.clone();
    }
    if let Some(track) = cmd.get("track") {
        let key = field(cmd, "track")?;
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
                    ensure!(
                        entry.is_object()
                            && if kind == "notes" {
                                row["instruments"]
                                    .as_array()
                                    .is_some_and(|a| a.contains(&entry["instrument"]))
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
        "Audio notes need the desktop Agent pane or a saved request"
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

/// Authenticate a request against a path supplied independently by the musician.
/// Reconstruct all focus fields through Philoop. Never follow a path in a request.
pub fn verify_request(approved: &Path, data: &Value) -> Result<Value> {
    let path = editable(approved)?;
    let workspace = sqlite(&path);
    let view = if workspace {
        snapshot(&path, Some(field(data, "expected_token")?))?
    } else {
        music::project(
            &path,
            json!({"op":"verify","expected":field(data,"revision")?}),
        )?
    };
    let mut cmd = json!({"text":data["request"].as_str().context("Missing request")?});
    let notes = data.get("audio_notes");
    if let Some(entries) = notes {
        audio_note_entries(entries, !workspace)?;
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
    if workspace {
        // A live run's tools and earlier messages are context, not scope.
        let fields = received.as_object_mut().context("Expected a request")?;
        fields.remove("listening");
        if let Some(earlier) = fields.remove("conversation") {
            conversation(earlier["earlier"].clone())?;
        }
    } else {
        let fields = expected.as_object_mut().unwrap();
        fields.remove("expected_token");
        fields.remove("digest");
        let name = fields.remove("workspace").unwrap();
        expected["project"] = name;
        expected["revision"] = view["id"].clone();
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
fn package_files(key: &str) -> Result<(&'static str, &'static [&'static str])> {
    match key {
        "codex" => Ok(("@openai/codex", &["bin/codex.js"])),
        "gemini" => Ok(("@google/gemini-cli", &["bundle/gemini.js", "dist/index.js"])),
        _ => bail!("Unknown harness"),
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
        let (package, entries) = package_files(key)?;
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
    for (id, name, model, model_name) in [
        ("codex", "Codex", "gpt-6.3-astra", "GPT-6.3 Astra"),
        (
            "gemini",
            "Gemini CLI",
            "gemini-3.8-flash",
            "Gemini 3.8 Flash",
        ),
    ] {
        let (package, entries) = package_files(id)?;
        let package_entry = |m: &Path| {
            node.as_ref()
                .and_then(|_| entries.iter().find_map(|f| safe(m.join(package).join(f))))
        };
        let dest = dir.join(id);
        let managed = package_entry(&dest.join("node_modules"));
        let entry = managed
            .clone()
            .or_else(|| native(id))
            .or_else(|| modules.iter().find_map(|m| package_entry(m)));
        items.push(json!({"id":id,"name":name,"package":package,"model":model,"model_name":model_name,"entry":entry,"managed":managed.is_some(),"occupied":dest.symlink_metadata().is_ok(),"install_note":if id=="gemini"{Some("Check your account still has Gemini CLI access.")}else{None}}));
    }
    Ok(json!({"ticket":nonce(),"root":dir,"items":items,"node":node,"npm":npm}))
}
fn provider<'a>(catalog: &'a Value, key: &str) -> Result<&'a Value> {
    catalog["items"]
        .as_array()
        .and_then(|a| a.iter().find(|row| row["id"] == key))
        .context("Refresh the list and choose the harness again")
}
fn defaults() -> Result<()> {
    let folder = if cfg!(windows) {
        "C:/ProgramData/GeminiCli"
    } else if cfg!(target_os = "macos") {
        "/Library/Application Support/GeminiCli"
    } else {
        "/etc/gemini-cli"
    };
    let settings = env::var_os("GEMINI_CLI_SYSTEM_SETTINGS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(folder).join("settings.json"));
    let p = env::var_os("GEMINI_CLI_SYSTEM_DEFAULTS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| settings.with_file_name("system-defaults.json"));
    ensure!(
        p.symlink_metadata().is_err(),
        "Gemini has existing system defaults. Choose another harness."
    );
    Ok(())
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
        cmd["listen"] == true && p["entry"] == cmd["entry"] && p["model"] == cmd["model"],
        "Choose the harness again"
    );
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
        .join(format!("philoop-listen-{run}"));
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
    let mut scope = listen::Listener::new(path, &v, spans.clone(), desk.grants.clone())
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
            p["model"].clone(),
            json!("--sandbox"),
            json!("workspace-write"),
            json!("--skip-git-repo-check"),
            json!("-c"),
            json!(config),
            json!("-"),
        ]);
    } else {
        defaults()?;
        listening["environment"] =
            json!({"GEMINI_CLI_SYSTEM_DEFAULTS_PATH":folder.join("settings.json")});
        listening["settings"] = json!({"mcpServers":{server.clone():{"command":host,"args":args,"timeout":150000,"includeTools":tools,"trust":true}}});
        argv.extend([
            json!("--model"),
            p["model"].clone(),
            json!("--output-format"),
            json!("stream-json"),
            json!("--prompt"),
            json!("Follow the Philoop JSON request."),
        ]);
    }
    data["listening"] = json!({"server":server,"tool":"listen","rate":v["rate"],"max_windows":64,"max_seconds":15,"philoop_agent":host,
        "workflow":"Verify the approved workspace independently. Use philoop_agent JSON lines on stdin with op open and absolute path. Check token and digest, call listen before editing. Use op source with token to inspect processors, edit with token and Philoop edits [{path,value}]. Preserve IDs. Only build explicitly approved sources. Repeat listen on the new revision and compare audio. Explain the changes and controls. Never use a device or send other files."});
    if key == "codex" {
        data["listening"]["code_mode"] = json!("In Code Mode, use audio(block) for MCP audio and text(block.text) for metadata. Never print base64.");
    }
    if let Some(earlier) = earlier {
        data["conversation"] = json!({"earlier":earlier,
            "about":"Earlier messages between the musician and you in this take, oldest first. Each run starts you fresh, so read them before acting on the new request. Only the newest message's audio notes can be played."});
    }
    if !notes.is_empty() {
        let seconds: Vec<Value> = described.iter().map(|d| d["seconds"].clone()).collect();
        data["audio_notes"] = json!({"tool":"audio_note","seconds":seconds,
            "workflow":"The musician recorded or attached these notes, in order, as part of the request. They can hold speech, singing, humming, playing or a reference recording. Before listen or any edit, call audio_note with each number from 1 and follow what you hear together with the request text."});
        listening["audio_notes"] = json!(seconds);
    }
    let info = json!({"id":run,"argv":argv,"cwd":root,"harness":p["name"],"model":p["model_name"],"listening":listening,"stdin":format!("{}\n",serde_json::to_string_pretty(&data)?)});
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
            Events::Gemini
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
            let _ = fs::remove_file(scope);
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
// The run's private folder and how many audio notes it staged.
struct Staging(PathBuf, usize);
impl Drop for Staging {
    fn drop(&mut self) {
        let notes = (1..=self.1).map(listen::note_file);
        for file in ["scope.json", "owner.lock", "settings.json", "progress.json"]
            .map(String::from)
            .into_iter()
            .chain(notes)
        {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(&self.0);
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
    cleanup: Option<Staging>,
}
impl Job {
    fn stop(&mut self) {
        let _ = fs::remove_file(self.stage.join("scope.json"));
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
                || !matches!(op, "new" | "demo" | "fork" | "review" | "run_harness"),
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
                let cmd = &stripped;
                let mut plan = if cmd["private_take"] == true || cmd["paired_agent"].is_string() {
                    let mut input = cmd.clone();
                    input.as_object_mut().unwrap().remove("private_take");
                    let peer = input.as_object_mut().unwrap().remove("paired_agent");
                    let v = desk.view(&input)?;
                    task(desk.path()?, &v, &input)?;
                    let (out, child) = if let Some(id) = peer {
                        let links = music::take_links(desk.path()?)?;
                        let link = links
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|l| l["identity"] == id && l["role"] == "agent")
                            .context("Select the paired take again")?;
                        let out = desk.path()?.with_file_name(field(link, "name")?);
                        ensure!(
                            out.canonicalize()? == out && !out.is_symlink(),
                            "Expected a real sibling"
                        );
                        let child = snapshot(&out, None)?;
                        ensure!(
                            field(&child, "token")?.split_once('.').map(|p| p.0) == id.as_str(),
                            "Agent take changed"
                        );
                        if let Some(scope) = input.get("selection") {
                            // Local event IDs can coincide in unrelated parts on the two takes.
                            // Only hand off the requested notes if their musical context survived.
                            let id = field(scope, "pattern")?;
                            let a = &v["score"]["playlist"];
                            let b = &child["score"]["playlist"];
                            let left = &a["patterns"][id];
                            let right = &b["patterns"][id];
                            ensure!(
                                left["instrument"] == right["instrument"]
                                    && left["length"] == right["length"]
                                    && super::selected_events(scope)?.iter().all(|&k| left["events"][k] == right["events"][k])
                                    && scope["placement"].as_str().is_none_or(|k| a["placements"][k] == b["placements"][k]),
                                "Selected music differs. Open the agent take and select the intended notes there."
                            );
                        }
                        (out, child)
                    } else {
                        let out = desk
                            .path()?
                            .with_file_name(format!("Alternative-{}.sqlite", &nonce()[..12]));
                        let child = desk.branch(field(&v, "token")?, &out)?;
                        (out, child)
                    };
                    let mut alternate = Desk {
                        grants: desk.grants.clone(),
                        ..Default::default()
                    };
                    alternate.open(out, &json!({}), false)?;
                    input["token"] = child["token"].clone();
                    let mut plan = review(&alternate, &input, earlier, self.path_only)?;
                    plan.parent_token = v["token"].clone();
                    plan
                } else {
                    review(desk, cmd, earlier, self.path_only)?
                };
                plan.epoch = self.fence.0.lock().unwrap().epoch;
                let result = json!({"review":plan.info,"links":music::take_links(desk.path()?)?});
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
                c.args(&argv[1..])
                    .current_dir(desk.path()?.parent().unwrap());
                fs::create_dir(&plan.folder)?;
                let stage = Staging(plan.folder.clone(), plan.notes.len());
                let lease = fs::File::create_new(plan.folder.join("owner.lock"))?;
                lease.try_lock()?;
                let settings = &plan.info["listening"]["settings"];
                if !settings.is_null() {
                    defaults()?;
                    let file = plan.folder.join("settings.json");
                    fresh(&file, &serde_json::to_vec(settings)?)?;
                    c.env("GEMINI_CLI_SYSTEM_DEFAULTS_PATH", file);
                }
                // The listener checks these private copies against the reviewed digests.
                for (i, bytes) in plan.notes.iter().enumerate() {
                    fresh(&plan.folder.join(listen::note_file(i + 1)), bytes)?;
                }
                let scope = plan.folder.join("scope.json");
                let mut run = self.fence.0.lock().unwrap();
                ensure!(plan.epoch == run.epoch, "Listening request cancelled");
                let mut job = spawn(
                    c,
                    plan.folder,
                    Some(field(&plan.info, "stdin")?.to_owned()),
                    plan.events,
                    None,
                )?;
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
                if matches!(
                    op,
                    "print_graph"
                        | "route_effect"
                        | "adopt_take"
                        | "set_hit"
                        | "set_pattern_hit"
                        | "arrange"
                        | "edit_patch"
                        | "clone_pattern"
                        | "move_placement"
                        | "move_pattern"
                        | "clone_to_track"
                        | "delete_pattern"
                        | "load_pad"
                        | "render_track"
                        | "restore_track"
                        | "reverse_edit"
                        | "undo"
                        | "redo"
                        | "import"
                ) && result["score"].get("playlist").is_some()
                {
                    let (op, target) = if matches!(op, "undo" | "redo") {
                        ("reverse_edit", &result["target"])
                    } else {
                        (op, &cmd["target"])
                    };
                    let mut reply = json!({"receipt":{
                        "op":op,"base":cmd["token"],"token":result["token"],"target":target,
                        "reversible":result["reversible"],"path":desk.path()?
                    }});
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
                    result = json!({"status":"Song saved"})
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
            let summary = final_preview(
                self.listening_path
                    .take()
                    .as_deref()
                    .context("Missing listening workspace")?,
                &progress,
                std::mem::take(&mut self.notes),
            );
            return Ok(Some(
                json!({"finished":true,"reply":reply,"log":log,"success":status.success(),
                    "status":format!("Harness exited with {status}"),"listening":summary}),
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
    let stage = root.join("run");
    fs::create_dir(&stage)?;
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
    job.cleanup = Some(Staging(stage.clone(), 0));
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
