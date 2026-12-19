//! Shared, device-free authoring service. Only explicit requests can build or listen.
//! Philoop owns validation, timeline, storage, history, and playback.
mod arrangement;
pub use arrangement::{ArrangementEdit, FILED, PLANNED};
mod display;
mod monitor;
pub use display::{
    AudioClip, Marker, MixerInsert, PatternClip, PatternRow, PlaylistTrack, PlaylistView, RackRow,
};
pub mod harness;
pub mod listen;
pub mod mcp;
pub mod note;
mod sources;
pub use philoop_music::starter;
mod takes;
mod template;
pub mod typed;
pub mod untitled;

use anyhow::{bail, ensure, Context, Result};
use philoop_music as music;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

/// Called at startup on packaged platforms, before creating workers. Prefer an explicit
/// compiler path and never look in the opened song or working directory.
#[cfg(any(windows, target_os = "macos"))]
pub fn use_bundled_compiler() {
    const KEY: &str = "PHILOOP_PYTHON_COMPILER";
    if std::env::var_os(KEY).is_none() {
        if let Ok(compiler) = philoop_engine::bundled("philoop-python") {
            if compiler.is_file() {
                std::env::set_var(KEY, compiler);
            }
        }
    }
}

pub fn home() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("PHILOOP_HOME") {
        return Ok(dir.into());
    }
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|p| Path::new(&p).join("Library/Application Support"))
        .context("Set PHILOOP_HOME to a writable location")?;
    #[cfg(not(target_os = "macos"))]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| Path::new(&p).join(".local/share")))
        .context("Set PHILOOP_HOME to a writable location")?;
    Ok(base.join("Philoop"))
}
pub fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("Missing {k}"))
}
/// Why the desktop refuses a song without a Playlist. It leaves the file
/// as it was.
pub const NO_PLAYLIST: &str = "This song has no Playlist, so Philoop's FL Studio windows cannot show it. Its file is unchanged. philoop-agent and philoop-score still read and edit it.";

/// FL Studio's tempo range, in thousandths of a BPM. Philoop's clock is
/// exact for any positive tempo, so the whole range plays. Only the
/// 24-hour limit on a song's length can refuse a slow tempo for a long one.
pub const TEMPO: std::ops::RangeInclusive<u64> = 10_000..=522_000;

/// The score's tempo for a number of BPM. Like FL Studio, 10 to 522 BPM
/// with up to three decimals. A whole tempo stays an integer.
pub fn tempo(bpm: &Value) -> Result<Value> {
    let text = bpm.as_number().map(ToString::to_string).unwrap_or_default();
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let milli =
        if (1..=6).contains(&whole.len()) && part.len() <= 3 && digits(whole) && digits(part) {
            Some(whole.parse::<u64>()? * 1000 + format!("{part:0<3}").parse::<u64>()?)
        } else {
            None
        };
    let milli = milli
        .filter(|m| TEMPO.contains(m))
        .context("Choose 10 to 522 BPM, with at most three decimals")?;
    Ok(tempo_value(milli))
}

/// A tempo in thousandths of a BPM, as the score keeps it.
pub fn tempo_value(milli: u64) -> Value {
    if milli.is_multiple_of(1000) {
        json!(milli / 1000)
    } else {
        json!(milli as f64 / 1000.)
    }
}

pub fn hash(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
fn fresh(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(path.parent().context("Missing folder")?)?;
    f.write_all(bytes)?;
    f.as_file().sync_all()?;
    f.persist_noclobber(path)?;
    Ok(())
}

// A new song input needs the same access as a normal file created here.
// Set creation mode before opening so the parent ACL and umask still apply.
// Drafts, handoffs and unrelated outputs retain their private staging.
fn song_file(dir: &Path) -> Result<tempfile::NamedTempFile> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o666))
            .tempfile_in(dir)?)
    }
    #[cfg(not(unix))]
    Ok(tempfile::NamedTempFile::new_in(dir)?)
}

fn publish_song(path: &Path, token: &str, out: &Path) -> Result<Value> {
    music::project(
        path,
        json!({"op":"publish","expected":token,"out":out,"shared":true}),
    )
}
fn editable(path: &Path) -> Result<PathBuf> {
    let p = if path.exists() {
        path.canonicalize()?
    } else {
        let abs = std::path::absolute(path)?;
        abs.parent()
            .context("Missing folder")?
            .canonicalize()?
            .join(abs.file_name().context("Missing filename")?)
    };
    philoop_engine::batch::project::editable(&p)?;
    Ok(p)
}
fn sqlite(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("sqlite"))
}
/// The last frame a range can reach, past the end of the song.
fn horizon(view: &Value) -> Result<u64> {
    Ok(music::length::horizon(
        view["rate"].as_u64().context("Missing rate")?.try_into()?,
    ))
}
fn span(view: &Value, interval: &Value) -> Result<[u64; 2]> {
    music::span(
        &view["score"],
        view["rate"].as_u64().context("Missing rate")? as u32,
        horizon(view)?,
        interval,
    )
}
pub fn export_bounds(view: &Value, cmd: &Value) -> Result<[u64; 2]> {
    ensure!(
        cmd.as_object().is_some_and(|obj| obj
            .keys()
            .all(|key| matches!(key.as_str(), "op" | "token" | "path" | "regions" | "tail"))),
        "Use regions with one section name or one frame pair"
    );
    let regions = match cmd.get("regions") {
        Some(v) => v
            .as_array()
            .context("Expected a list of passages")?
            .as_slice(),
        None => &[],
    };
    ensure!(regions.len() <= 1, "Choose one passage");
    span(view, regions.first().unwrap_or(&json!([0, view["frames"]])))
}
pub fn snapshot(path: &Path, expected: Option<&str>) -> Result<Value> {
    let v = music::project(path, json!({"op":"inspect","actor":"agent"}))?;
    if let Some(t) = expected {
        ensure!(
            v["token"] == t,
            "The workspace changed. Review the latest edit and try again."
        )
    }
    Ok(v)
}

/// An in-memory grant belongs to the caller. Neither the song nor an agent
/// request file confers permission. Exact identities may be reused for undo.
#[derive(Default, Clone)]
pub struct Grants(Arc<Mutex<BTreeSet<String>>>);
impl Grants {
    pub fn allow(&self, identity: &str) -> Result<()> {
        ensure!(
            identity.len() == 64 && identity.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid processor identity"
        );
        self.0.lock().unwrap().insert(identity.into());
        Ok(())
    }
    pub fn identities(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().cloned().collect()
    }
    pub fn registry(&self) -> music::Registry {
        let mut r = starter::registry();
        for id in self.identities() {
            r.authorize(&id);
        }
        r
    }
}

#[derive(Default)]
pub struct Desk {
    monitor: Option<monitor::Monitor>,
    path: Option<PathBuf>,
    pub grants: Grants,
    pending: Option<sources::Proposal>,
    listener: Option<listen::Listener>,
}

impl Desk {
    pub fn path(&self) -> Result<&Path> {
        self.path.as_deref().context("Open a workspace first.")
    }
    pub fn view(&self, cmd: &Value) -> Result<Value> {
        snapshot(self.path()?, Some(field(cmd, "token")?))
    }
    fn open(&mut self, path: PathBuf, cmd: &Value, desktop: bool) -> Result<Value> {
        let mut view = snapshot(&path, None)?;
        ensure!(
            !desktop || view["score"].get("playlist").is_some(),
            NO_PLAYLIST
        );
        if let Some(identity) = cmd.get("identity") {
            ensure!(
                identity.as_str().is_some()
                    && identity.as_str() == field(&view, "token")?.split_once('.').map(|p| p.0),
                "The selected take was replaced"
            );
        }
        view["workspace"] = json!(path);
        view["links"] = music::take_links(&path)?;
        let mut response = if desktop {
            let mut song = display::song(&path, &view)?;
            song["links"] = view["links"].clone();
            if view["score"].get("playlist").is_some() {
                song["history"] = json!(music::edit_history(
                    &path,
                    field(&view, "token")?,
                    Some("musician")
                )?);
            }
            json!({"song":song,"opened":true,"take":cmd["take"]==true || cmd["op"]=="fork","load_id":cmd["load_id"],"status":"Song saved"})
        } else {
            view
        };
        self.retire_monitor(&mut response);
        self.path = Some(path);
        self.listener = None;
        self.pending = None;
        Ok(response)
    }
    /// Render one named section or frame pair, preserving in-song state.
    /// Returns stereo frames without opening an output device.
    pub fn preview(&self, token: &str, section: &Value) -> Result<Vec<[f32; 2]>> {
        let path = self.path()?;
        let view = snapshot(path, Some(token))?;
        let [left, right] = span(&view, section)?;
        let frames = music::render(path, token, left, right, self.grants.registry())?;
        snapshot(path, Some(token))?;
        Ok(frames)
    }

    /// Execute one local authoring operation. For the standalone JSON-lines
    /// interface pass false. The desktop requests display projections with true.
    pub fn request(&mut self, cmd: &Value, desktop: bool) -> Result<Value> {
        let op = field(cmd, "op")?;
        if matches!(op, "open" | "demo" | "new" | "fork" | "save_untitled") {
            self.check_monitor_replacement()?;
        }
        let target = || -> Result<PathBuf> { editable(Path::new(field(cmd, "path")?)) };
        match op {
            "describe" => return Ok(mcp::describe()),
            "typed_template" => return typed::template(field(cmd, "kind")?),
            "read_python" => return typed::read(&target()?),
            "inspect" if cmd.get("path").is_some() => {
                let path = target()?;
                let mut report = music::project(&path, json!({"op":"inspect_json"}))?;
                let mut executable =
                    json!({"processors":report["authorizations"],"native":[],"plugin":[]});
                for (id, node) in report["project"]["nodes"].as_object().into_iter().flatten() {
                    if let Some(op @ ("native" | "plugin")) = node["op"].as_str() {
                        executable[op].as_array_mut().unwrap().push(json!(id));
                    }
                }
                report["executable"] = executable;
                report["files"] = report["file_names"].clone();
                ensure!(
                    !desktop
                        || report["project"]["metadata"]["arrangement"]["score"]
                            .get("playlist")
                            .is_some(),
                    NO_PLAYLIST
                );
                return Ok(json!({"report":report,"path":path}));
            }
            "demo" | "new" | "open" => {
                ensure!(
                    cmd.get("playlist").is_none_or(Value::is_boolean),
                    "Expected a Playlist flag"
                );
                let mut path = if op == "demo" {
                    ensure!(
                        cmd["playlist"] != false,
                        "The demo, After Hours, is a Playlist song. Leave out playlist:false."
                    );
                    let title = "After Hours";
                    let dir = home()?.join("Demos").join(title);
                    fs::create_dir_all(&dir)?;
                    editable(&dir.join(format!("{title}.sqlite")))?
                } else {
                    target()?
                };
                let made = op == "demo" && path.try_exists()?;
                if made {
                    // A demo an earlier Philoop made stays as it is.
                    return self.open(path.clone(), cmd, desktop).with_context(|| {
                        format!(
                            "Could not open the demo song in {}. If an earlier Philoop made it, move that folder away and open the demo again",
                            path.parent().unwrap_or(&path).display()
                        )
                    });
                }
                if op == "new" || op == "demo" {
                    ensure!(
                        sqlite(&path) && path.symlink_metadata().is_err(),
                        "Choose a new .sqlite name"
                    );
                    template::create(&path, cmd)?;
                } else if !sqlite(&path) {
                    let report = music::project(&path, json!({"op":"inspect_json"}))?;
                    let out = path.with_extension(format!("{}.sqlite", Uuid::new_v4()));
                    ensure!(
                        field(cmd, "digest")? == field(&report, "project_sha256")?,
                        "Project changed. Review this JSON before opening"
                    );
                    ensure!(
                        report["project"]["metadata"]["arrangement"]["score"].is_object(),
                        "Open a Philoop song. Render a raw graph with philoop-render and import the WAV."
                    );
                    ensure!(
                        !desktop
                            || report["project"]["metadata"]["arrangement"]["score"]
                                .get("playlist")
                                .is_some(),
                        NO_PLAYLIST
                    );
                    let expected = if report["id"].is_string() {
                        &report["id"]
                    } else {
                        &report["digest"]
                    };
                    let verified =
                        music::project(&path, json!({"op":"verify_json","expected":expected}))?;
                    if desktop {
                        display::song(&path, &verified)?;
                    }
                    music::project(
                        &path,
                        json!({"op":"checkout","expected":expected,"files":verified["files"],"out":out,"shared":true}),
                    )?;
                    path = out;
                }
                return self.open(path, cmd, desktop);
            }
            // The first Save of an untitled song, as in FL Studio. The desktop
            // closes the song's session first. The song opens again where it
            // ends up, or where it was if the save fails.
            "save_untitled" if desktop => {
                let workspace = PathBuf::from(field(cmd, "workspace")?);
                let dest = Path::new(field(cmd, "path")?);
                let saved = untitled::save(Path::new(field(cmd, "folder")?), &workspace, dest);
                let mut again = cmd.clone();
                again["take"] = json!(true);
                return match saved {
                    Ok(saved) => {
                        let mut reply = self.open(saved.workspace, &again, desktop)?;
                        reply["moved"] = json!(saved.moved);
                        reply["status"] = json!(format!("Saved {}", dest.display()));
                        Ok(reply)
                    }
                    Err(e) => match self.open(workspace, &again, desktop) {
                        Ok(mut reply) => {
                            reply["error"] = json!(format!("Could not save the song. {e:#}"));
                            reply["status"] = json!("Song not saved");
                            Ok(reply)
                        }
                        Err(reopen) => Err(e.context(format!(
                            "Could not save the song, and it could not open again. {reopen:#}"
                        ))),
                    },
                };
            }
            "inspect" if cmd.get("offset").is_some() => {
                return music::project(
                    self.path()?,
                    json!({"op":"inspect","expected":field(cmd,"token")?,"offset":cmd["offset"]}),
                )
            }
            "start_monitor" | "audition" | "release" | "monitor_status" | "cancel" | "pull"
            | "commit" | "stop_monitor"
                if !desktop =>
            {
                return self.monitor(cmd)
            }
            "sequence" if !desktop => {
                let mut token = field(cmd, "token")?.to_owned();
                let operations = cmd["operations"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .context("Supply musical operations")?;
                let mut receipts = vec![];
                let mut outcomes = vec![];
                for operation in operations {
                    let op = operation["op"].as_str().unwrap_or_default();
                    ensure!(
                        (PLANNED.contains(&op) || FILED.contains(&op) || op == "edit")
                            && operation.get("token").is_none(),
                        "Expected musical operations with one outer token"
                    );
                }
                for mut operation in operations.clone() {
                    operation["token"] = json!(token);
                    match self.request(&operation, false) {
                        Ok(result) => {
                            let next = field(&result, "token")?;
                            let edit = result["edit_token"]
                                .as_str()
                                .filter(|t| *t == next && *t != token);
                            if let Some(t) = edit {
                                receipts.push(t.to_owned());
                            }
                            let mut outcome = json!({"edit_token":edit,"changed":edit.is_some()});
                            if let Some(id) = result.get("id") {
                                outcome["id"] = id.clone();
                            }
                            outcomes.push(outcome);
                            token = next.to_owned();
                        }
                        Err(e) => {
                            return Ok(
                                json!({"token":token,"receipts":receipts,"outcomes":outcomes,"failed_index":outcomes.len(),"stopped":format!("{e:#}")}),
                            )
                        }
                    }
                }
                return Ok(json!({"token":token,"receipts":receipts,"outcomes":outcomes}));
            }
            "inspect" => return snapshot(self.path()?, None),
            "refresh" => {
                let path = self.path()?;
                let v = snapshot(path, None)?;
                let mut song = display::song(path, &v)?;
                if v["score"].get("playlist").is_some() {
                    song["history"] = json!(music::edit_history(
                        path,
                        field(&v, "token")?,
                        Some("musician")
                    )?);
                }
                return Ok(json!({"song":song,"status":"Shared edit received"}));
            }
            "digest" => {
                return music::project(
                    self.path()?,
                    json!({"op":"digest","spec":cmd["spec"],"dependencies":cmd.get("dependencies").cloned().unwrap_or(json!({}))}),
                )
            }
            "propose" | "change" => return self.propose(cmd, desktop),
            "adopt" => return self.adopt(cmd),
            _ => {}
        }
        let path = self.path()?.to_owned();
        let keys: &[&str] = match op {
            "undo" | "redo" if desktop && cmd["direct"] == true => {
                &["op", "token", "direct", "checked"]
            }
            "undo" | "redo" | "workspace_undo" | "workspace_redo" => &["op", "token", "checked"],
            "processor_undo" | "processor_redo" | "preview_revert" => &["op", "token", "target"],
            "revert" => &["op", "token", "target", "checked"],
            "tempo" => &["op", "token", "bpm", "direct"],
            "authorize" => {
                ensure!(
                    cmd.get("offset").is_none() || cmd.get("target").is_none(),
                    "Review one destination at a time"
                );
                &["op", "token", "identity", "target", "offset"]
            }
            _ => &[],
        };
        if !keys.is_empty() {
            ensure!(
                cmd.as_object()
                    .is_some_and(|m| m.keys().all(|k| keys.contains(&k.as_str()))),
                "Unexpected fields for {op}"
            );
        }
        if let Some(fields) = arrangement::fields(op) {
            for k in cmd.as_object().into_iter().flat_map(|m| m.keys()) {
                ensure!(
                    matches!(k.as_str(), "op" | "token" | "direct") || fields.contains(&k.as_str()),
                    "Unexpected field {k} for {op}. It takes {}.",
                    fields.join(", ")
                );
            }
        }
        let view = if matches!(op, "preview_revert" | "authorize") && cmd.get("target").is_some() {
            music::project(
                &path,
                json!({"op":"preview_revert","expected":field(cmd,"token")?,"target":field(cmd,"target")?}),
            )?
        } else if matches!(op, "source" | "authorize") && cmd.get("offset").is_some() {
            music::project(
                &path,
                json!({"op":"inspect","expected":field(cmd,"token")?,"offset":cmd["offset"]}),
            )?
        } else {
            self.view(cmd)?
        };
        let token = field(&view, "token")?;
        let actor = if desktop { "musician" } else { "agent" };
        let root = path.parent().context("Missing folder")?;
        let run = |mut req: Value| {
            req["expected"] = json!(token);
            req["actor"] = json!(actor);
            music::project_with_registry(&path, req, self.grants.registry())
        };
        match op {
            _ if PLANNED.contains(&op) || FILED.contains(&op) => {
                self.arrangement(&view, cmd, actor)
            }
            "preview_revert" => {
                field(cmd, "target")?;
                Ok(view)
            }
            "revert" => run(
                json!({"op":"revert","target":field(cmd,"target")?,"checked":field(cmd,"checked")?}),
            ),
            "edit_history" => {
                Ok(json!({"history":music::edit_history(&path,token,Some(actor))?,"token":token}))
            }
            "changes" => music::project(&path, json!({"op":"changes","since":field(cmd,"since")?})),
            "preview" | "render" | "play_graph" => {
                let mut request = cmd.clone();
                request.as_object_mut().unwrap().remove("token");
                ensure!(
                    request.get("authorized").is_none(),
                    "Use authorize for approved identities"
                );
                run(request)
            }
            "bundle" => run(json!({"op":"bundle","out":target()?})),
            "source" => sources::read(&view, &path, cmd),
            "authorize" => {
                let id = field(cmd, "identity")?;
                ensure!(
                    view["authorizations"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|i| i == id)),
                    "Processor changed. Review again."
                );
                self.grants.allow(id)?;
                Ok(json!({"status":"Processor approved for this session"}))
            }
            "undo" | "redo"
                if desktop && cmd["direct"] == true && view["score"].get("playlist").is_some() =>
            {
                let history = music::edit_history(&path, token, Some(actor))?;
                let target = history[usize::from(op == "redo")]
                    .last()
                    .context("No matching edit to reverse")?;
                let preview = run(json!({"op":"preview_revert","target":target}))?;
                music::project_with_approval(
                    &path,
                    json!({"op":op,"expected":token,"actor":actor,"checked":preview["digest"],"approved_comp":true}),
                    self.grants.registry(),
                )
            }
            "undo" | "redo" => {
                run(json!({"op":op,"playable":true,"checked":field(cmd,"checked")?}))
            }
            "processor_undo" | "processor_redo" | "workspace_undo" | "workspace_redo"
            | "controls"
                if desktop =>
            {
                let result = match op {
                    "controls" => run(
                        json!({"op":"edit","edits":[{"path":[cmd["kind"],cmd["id"],"params"],"value":cmd["params"]}],"playable":true}),
                    )?,
                    "workspace_undo" | "workspace_redo" => run(
                        json!({"op":op.trim_start_matches("workspace_"), "playable":true,"checked":field(cmd,"checked")?}),
                    )?,
                    _ => {
                        // Reverse our exact change only. Philoop verifies
                        // intervening edits and rejects overlapping writes.
                        let target = field(cmd, "target")?;
                        let preview = music::project(
                            &path,
                            json!({"op":"preview_revert","expected":token,"target":target}),
                        )?;
                        run(
                            json!({"op":"revert","target":target,"checked":field(&preview,"digest")?}),
                        )?
                    }
                };
                Ok(
                    json!({"token":result["token"],"action":op,"changed":result["token"]!=token,"reversible":result["reversible"],"status":"Saved checked revision"}),
                )
            }
            "edit" => run(json!({"op":"edit","edits":cmd["edits"],"playable":true})),
            "take_links" => music::take_links(&path),
            "show_workspace" if !desktop => {
                let page = cmd["page"].as_u64().context("Choose page 1 to 4")?;
                let frame = cmd["frame"]
                    .as_u64()
                    .filter(|f| Some(*f) < view["frames"].as_u64())
                    .context("Choose a frame inside the song")?;
                let track = cmd["track"].as_str();
                let place = cmd["placement"].as_str();
                ensure!(
                    track.is_none_or(|id| view["score"]["tracks"][id].is_object())
                        && place.is_none_or(
                            |id| view["score"]["playlist"]["placements"][id].is_object()
                        ),
                    "Unknown view target"
                );
                music::show_workspace(&path, token, page, frame, track, place)?;
                Ok(json!({"token":token,"frame":frame,"page":page}))
            }
            "compare_take" | "adopt_take" => self.compare_into(&view, cmd, actor, None),
            "branch_take" => self.branch(token, &target()?),
            "fork" if cmd["comp"] == true => {
                let out = path.with_file_name(format!("Comp-{}.sqlite", Uuid::new_v4().simple()));
                let draft = self.compare_into(&view, cmd, actor, Some(&out))?;
                let mut open = cmd.clone();
                open["identity"] = json!(
                    field(&draft, "token")?
                        .split_once('.')
                        .context("Comp identity")?
                        .0
                );
                self.open(out, &open, desktop)
            }
            "fork" if cmd["paired"] == true => {
                ensure!(
                    view["score"]["playlist"].is_object(),
                    "Select a Playlist project"
                );
                let id = Uuid::new_v4().simple().to_string();
                let player = path.with_file_name(format!("Musician-{}.sqlite", &id[..12]));
                let agent = path.with_file_name(format!("Agent-{}.sqlite", &id[..12]));
                music::vacant_workspace(&player)?;
                music::vacant_workspace(&agent)?;
                let a = self.branch(token, &player)?;
                let b = self.branch(token, &agent)?;
                music::pair_takes(
                    &path,
                    token,
                    [
                        (&player, field(&a, "token")?),
                        (&agent, field(&b, "token")?),
                    ],
                )?;
                self.open(player, cmd, desktop)
            }
            "fork" => {
                let out = target()?;
                ensure!(
                    sqlite(&out) && out.parent() == Some(root) && out.symlink_metadata().is_err(),
                    "Choose a new .sqlite beside the song"
                );
                self.branch(token, &out)?;
                self.open(out, cmd, desktop)
            }
            "publish" => {
                let out = target()?;
                let result = publish_song(&path, token, &out)?;
                Ok(
                    json!({"saved":out,"status":format!("Saved {}",out.display()),"id":result["id"]}),
                )
            }
            "handoff" => {
                let out = target()?;
                ensure!(
                    out.parent() == Some(root) && out.symlink_metadata().is_err(),
                    "Choose a new request beside the song"
                );
                let mut task = harness::task(&path, &view, cmd)?;
                let version = out.with_extension("song.json");
                ensure!(version != out, "Choose a distinct request name");
                // Check the note before publishing anything. It never enters the song.
                let notes = harness::audio_notes(cmd)?;
                let files: Vec<PathBuf> = (1..=notes.len())
                    .map(|n| out.with_extension(format!("note-{n}.wav")))
                    .collect();
                ensure!(
                    files
                        .iter()
                        .all(|f| *f != out && f.symlink_metadata().is_err()),
                    "Choose a new request name"
                );
                let saved = run(json!({"op":"publish","out":version}))?;
                let data = task.as_object_mut().unwrap();
                data.remove("workspace");
                data.remove("digest");
                data.remove("expected_token");
                task["project"] = json!(version.file_name().unwrap().to_string_lossy());
                task["revision"] = saved["id"].clone();
                task["project_sha256"] = saved["project_sha256"].clone();
                if !notes.is_empty() {
                    let mut entries = vec![];
                    for ((recorded, bytes), file) in notes.iter().zip(&files) {
                        fresh(file, bytes)?;
                        let mut entry = note::describe(recorded, bytes);
                        entry["file"] = json!(file.file_name().unwrap().to_string_lossy());
                        entries.push(entry);
                    }
                    task["audio_notes"] = json!(entries);
                }
                fresh(&out, &serde_json::to_vec_pretty(&task)?)?;
                Ok(json!({"saved":out,"status":"Saved local request and version"}))
            }
            "export" => {
                let out = target()?;
                let [a, b] = export_bounds(&view, cmd)?;
                let tail = music::length::Tail::parse(cmd.get("tail"))?;
                // Like FL Studio, a selection keeps, cuts or wraps its tail
                // just as the whole song does.
                let mut request = json!({"op":"export","out":out,"tail":tail.name()});
                if a != 0 || view["frames"] != b {
                    request["start"] = json!(a);
                    request["stop"] = json!(b);
                }
                let mut result = run(request)?;
                result["exported"] = json!(true);
                result["saved"] = json!(out);
                result["status"] = json!(format!("Exported {}", out.display()));
                Ok(result)
            }
            "listen" => {
                // A direct request has just verified its own token. Establish
                // the comparison baseline only when we actually return audio.
                // The MCP lease instead keeps its original approved scope.
                // Cover the song as it is now and its longest tail, so music
                // added after the first listen and echoes after the end stay
                // audible.
                let tail =
                    music::length::MAX_TAIL_SECONDS * view["rate"].as_u64().context("rate")?;
                let spans = json!([[0, view["frames"].as_u64().context("frames")? + tail]]);
                let mut listener = self.listener.take().unwrap_or_else(|| {
                    listen::Listener::new(&path, &view, spans.clone(), self.grants.clone())
                });
                listener.follow(spans);
                let result = listener.call(
                    cmd.get("arguments").unwrap_or(&json!({})),
                    None,
                    Some(token),
                );
                if listener.has_audio() {
                    self.listener = Some(listener);
                }
                Ok(result?.0)
            }
            "section" => {
                let mut regions = view["score"].get("regions").cloned().unwrap_or(json!({}));
                let name = field(cmd, "name")?;
                let name = if cmd["remove"] == true {
                    name
                } else {
                    name.trim()
                };
                let mut edits = vec![];
                if cmd["remove"] == true {
                    let bounds = regions
                        .as_object_mut()
                        .and_then(|r| r.remove(name))
                        .context("Section missing")?;
                    for kind in ["notes", "clips"] {
                        for (key, item) in view["score"][kind].as_object().into_iter().flatten() {
                            if item["span"] == name {
                                edits.push(json!({"path":[kind,key,"span"],"value":bounds}))
                            }
                        }
                    }
                } else {
                    ensure!(
                        !name.is_empty() && regions.get(name).is_none(),
                        "Choose a new section name"
                    );
                    regions[name] = json!(span(&view, &cmd["span"])?);
                }
                edits.push(json!({"path":["regions"],"value":regions}));
                run(json!({"op":"edit","edits":edits}))
            }
            "import" => {
                let playlist = view["score"].get("playlist").is_some();
                // Like a drop on FL Studio's Playlist, a recording lands on a
                // Playlist track and plays through Master or an insert. In a
                // plain score it goes on a track, or on a new track named
                // after it.
                let track = if playlist {
                    for k in cmd.as_object().into_iter().flat_map(|m| m.keys()) {
                        ensure!(
                            matches!(
                                k.as_str(),
                                "op" | "token" | "direct" | "path" | "start" | "track" | "insert"
                            ),
                            "Unexpected field {k} for import. It takes path, start, track and insert."
                        );
                    }
                    None
                } else {
                    ensure!(
                        cmd.get("insert").is_none(),
                        "A score without a Playlist has tracks, not inserts. Supply track."
                    );
                    cmd.get("track")
                        .map(|v| v.as_str().context("Expected a track ID"))
                        .transpose()?
                };
                ensure!(
                    track.is_none_or(|id| view["score"]["tracks"][id].is_object()),
                    "Unknown track"
                );
                let src = Path::new(field(cmd, "path")?);
                let start = cmd["start"].as_u64().context("Missing start")?;
                let bound = horizon(&view)?;
                ensure!(start < bound, "Place the playhead inside the song");
                let rate = view["rate"].as_u64().context("rate")?;
                let import = arrangement::Import::copy(root, src, rate, playlist)?;
                let key = Uuid::new_v4().simple().to_string();
                let name = import.name;
                let before = import.pin;
                // The clip span is in song frames; scale native source frames by song_rate / source_rate.
                let song_frames = if import.rate as u64 == rate {
                    import.frames
                } else {
                    ((import.frames as u128 * rate as u128).div_ceil(import.rate as u128)).max(1)
                        as u64
                };
                // The song grows to keep the whole recording.
                let end = bound.min(start.saturating_add(song_frames));

                let title = src
                    .file_stem()
                    .context("Missing filename")?
                    .to_string_lossy();
                let mut clip = key.clone();
                let mut edits = vec![];
                if playlist {
                    let (id, rows) =
                        arrangement::audio_clip(&view["score"], cmd, &title, &name, [start, end])?;
                    clip = id;
                    edits = rows;
                } else {
                    if track.is_none() {
                        edits.push(json!({"path":["tracks",key],"value":{"name":title}}));
                    }
                    edits.extend([
                        json!({"path":["takes",key],"value":name}),
                        json!({"path":["clips",key],"value":{"take":key,"track":track.unwrap_or(&key),"span":[start,end]}}),
                    ]);
                }
                let mut result = finish_import(&path, &name, &before, import.file, || {
                    run(
                        json!({"op":"edit","actor":actor,"expected":token,"files":{name.clone():before},"edits":edits,
                        "prepare":playlist}),
                    )
                })?;
                result["id"] = json!(clip);
                Ok(result)
            }
            _ => bail!("Unknown authoring operation {op}"),
        }
    }
}

fn finish_import(
    path: &Path,
    name: &str,
    before: &str,
    copy: tempfile::NamedTempFile,
    commit: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let dst = path.parent().context("Missing song folder")?.join(name);
    copy.persist_noclobber(&dst)?;
    let result = commit();
    // Never delete an ambiguous or replaced recording. Clean only a
    // verified private copy when a fresh read confirms rejection.
    if result.is_err()
        && snapshot(path, None).is_ok_and(|fresh| fresh["files"].get(name).is_none())
        && !dst.is_symlink()
        && hash(&dst).is_ok_and(|d| d == before)
    {
        fs::remove_file(&dst)
            .with_context(|| format!("Import rejected. The copy remains at {}", dst.display()))?;
    }
    result
}

#[test]
fn rejected_import_removes_only_its_own_unchanged_copy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let path = root.join("song.sqlite");
    let mut peer = Desk::default();
    let original = peer.request(&json!({"op":"new","playlist":false,"path":path}), false)?;
    let dst = root.join("test.wav");
    for replaced in [false, true] {
        let mut copy = tempfile::NamedTempFile::new_in(root)?;
        copy.write_all(&listen::wav(48000, &[[0.5; 2]; 16], false)?)?;
        let before = hash(copy.path())?;
        let result = finish_import(&path, "test.wav", &before, copy, || {
            if replaced {
                fs::write(&dst, b"independent recording")?;
            } else {
                peer.request(&json!({"op":"section","name":"other","span":[0,100],"token":original["token"]}),false)?;
            }
            peer.request(
                &json!({"op":"section","name":"stale","span":[0,100],"token":original["token"]}),
                false,
            )
        });
        assert!(result.is_err());
        assert_eq!(dst.exists(), replaced);
    }
    assert_eq!(fs::read(dst)?, b"independent recording");
    assert_eq!(
        snapshot(&path, None)?["score"]["regions"],
        json!({"other":[0,100]})
    );
    Ok(())
}

fn selected_events(scope: &Value) -> Result<BTreeSet<&str>> {
    let event = field(scope, "event")?;
    let Some(ids) = scope.get("events") else {
        return Ok(BTreeSet::from([event]));
    };
    let mut selected = BTreeSet::new();
    for id in ids.as_array().context("Expected event IDs")? {
        ensure!(
            selected.insert(id.as_str().context("Expected event ID")?),
            "Duplicate event"
        );
    }
    ensure!(selected.contains(event), "Selection excludes focused event");
    Ok(selected)
}
