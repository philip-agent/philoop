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

/// Philoop's home, where working copies, settings and the demo live: in
/// each system's folder for an application's own files, or PHILOOP_HOME.
pub fn home() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("PHILOOP_HOME") {
        return Ok(dir.into());
    }
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = user_home().map(|home| home.join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = xdg_home("XDG_DATA_HOME", ".local/share");
    #[cfg(not(any(windows, unix)))]
    let base: Option<PathBuf> = None;
    Ok(base
        .context("Set PHILOOP_HOME to a writable location")?
        .join("Philoop"))
}

/// Where Philoop keeps songs, as FL Studio keeps them in Documents\
/// Image-Line\FL Studio\Projects: Philoop\Projects in the system's
/// Documents folder, or Projects in PHILOOP_HOME when that is set. A first
/// save starts here, and untitled songs keep their backups in its Backup.
pub fn projects() -> Result<PathBuf> {
    let base = match std::env::var_os("PHILOOP_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => documents()
            .context("Set PHILOOP_HOME to a writable location")?
            .join("Philoop"),
    };
    Ok(base.join("Projects"))
}

#[cfg(unix)]
fn user_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// A folder of the XDG Base Directory specification: the variable when it
/// holds an absolute path, else its default under the home folder.
#[cfg(all(unix, not(target_os = "macos")))]
fn xdg_home(var: &str, default: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| user_home().map(|home| home.join(default)))
}

/// The musician's Documents folder, wherever Windows keeps it, OneDrive
/// and other drives included.
#[cfg(windows)]
fn documents() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
    };
    let mut path = std::ptr::null_mut();
    // SAFETY: on success the shell writes a null-terminated string that the
    // caller frees with CoTaskMemFree, as it must after a failure too.
    unsafe {
        let found = SHGetKnownFolderPath(
            &FOLDERID_Documents,
            KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &mut path,
        ) >= 0;
        let documents = found.then(|| {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
                path, len,
            )))
        });
        CoTaskMemFree(path as *const _);
        documents
    }
}

#[cfg(target_os = "macos")]
fn documents() -> Option<PathBuf> {
    user_home().map(|home| home.join("Documents"))
}

/// The XDG Documents folder that xdg-user-dirs sets up, as `xdg-user-dir
/// DOCUMENTS` reads it: user-dirs.dirs, then the variable, else home.
#[cfg(all(unix, not(target_os = "macos")))]
fn documents() -> Option<PathBuf> {
    let home = user_home()?;
    let config = xdg_home("XDG_CONFIG_HOME", ".config")?;
    let dirs = fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    user_dir(&dirs, "XDG_DOCUMENTS_DIR", &home)
        .or_else(|| {
            std::env::var_os("XDG_DOCUMENTS_DIR")
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
        })
        .or(Some(home))
}

#[cfg(not(any(windows, unix)))]
fn documents() -> Option<PathBuf> {
    None
}

/// One folder from user-dirs.dirs, where each line reads like
/// `XDG_DOCUMENTS_DIR="$HOME/Documents"` and only a path under $HOME or an
/// absolute path counts.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn user_dir(dirs: &str, key: &str, home: &Path) -> Option<PathBuf> {
    dirs.lines().rev().find_map(|line| {
        let value = line.trim().strip_prefix(key)?.strip_prefix('=')?;
        let value = value
            .strip_prefix('"')
            .and_then(|quoted| quoted.strip_suffix('"'))
            .unwrap_or(value);
        match value.strip_prefix("$HOME") {
            Some("") => Some(home.to_owned()),
            Some(rest) => Some(home.join(rest.strip_prefix('/')?)),
            None => Some(PathBuf::from(value)).filter(|dir| dir.is_absolute()),
        }
    })
}

#[test]
fn user_dirs_read_like_xdg_user_dir() {
    let home = Path::new("home");
    let key = "XDG_DOCUMENTS_DIR";
    let dirs = "# Written by xdg-user-dirs-update\n\
        XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n\
        XDG_DOCUMENTS_DIR=\"$HOME/Documenten\"\n";
    assert_eq!(user_dir(dirs, key, home), Some(home.join("Documenten")));
    // Pointing at home turns the folder off, so documents go in home.
    let off = "XDG_DOCUMENTS_DIR=\"$HOME\"";
    assert_eq!(user_dir(off, key, home), Some(home.to_owned()));
    let elsewhere = std::env::temp_dir().join("Docs");
    let absolute = format!("XDG_DOCUMENTS_DIR=\"{}\"", elsewhere.display());
    assert_eq!(user_dir(&absolute, key, home), Some(elsewhere));
    // The last assignment wins, as when a shell reads the file, and a shell
    // takes a value without quotes too.
    let twice = format!("{dirs}XDG_DOCUMENTS_DIR=\"$HOME/Papers\"");
    assert_eq!(user_dir(&twice, key, home), Some(home.join("Papers")));
    let bare = "XDG_DOCUMENTS_DIR=$HOME/Bare";
    assert_eq!(user_dir(bare, key, home), Some(home.join("Bare")));
    for ignored in [
        "",
        "# XDG_DOCUMENTS_DIR=\"$HOME/Old\"",
        "XDG_DOCUMENTS_DIR=\"Documents\"",
        "XDG_DOCUMENTS_DIR=\"$HOMEWORK/Documents\"",
        "XDG_DOCUMENTS_DIR_2=\"$HOME/Other\"",
    ] {
        assert_eq!(user_dir(ignored, key, home), None, "{ignored}");
    }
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
/// The file extension for Philoop song workspaces.
pub const EXTENSION: &str = "phlp";

/// Whether `path` ends with Philoop's `.phlp` song extension.
pub fn is_song_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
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
    /// The saved song a desktop working copy stands for. Sounds brought in
    /// take names its folder doesn't use yet.
    saved: Option<PathBuf>,
    pub grants: Grants,
    pending: Option<sources::Proposal>,
    listener: Option<listen::Listener>,
    working: Option<untitled::Working>,
}

impl Desk {
    pub fn path(&self) -> Result<&Path> {
        self.path.as_deref().context("Open a workspace first.")
    }
    pub fn take_working(&mut self) -> Option<untitled::Working> {
        self.working.take()
    }
    pub fn view(&self, cmd: &Value) -> Result<Value> {
        snapshot(self.path()?, Some(field(cmd, "token")?))
    }
    /// The folders a new sound's name must be free in: the song's own, then
    /// the saved song's, which other songs may share.
    fn folders<'a>(&'a self, song: &'a Path) -> Vec<&'a Path> {
        let saved = self.saved.as_deref().and_then(Path::parent);
        std::iter::once(song).chain(saved).collect()
    }
    fn open(
        &mut self,
        path: PathBuf,
        saved_path: Option<PathBuf>,
        title: Option<String>,
        cmd: &Value,
        desktop: bool,
    ) -> Result<Value> {
        let mut view = snapshot(&path, None)?;
        ensure!(
            !desktop || view["score"].get("playlist").is_some(),
            NO_PLAYLIST
        );
        view["workspace"] = json!(path);
        let mut response = if desktop {
            let mut song = display::song(&path, &view)?;
            if let Some(title) = title {
                song["title"] = json!(title);
            }
            if let Some(saved) = &saved_path {
                song["saved_path"] = json!(saved);
            }
            if view["score"].get("playlist").is_some() {
                song["history"] = json!(music::edit_history(
                    &path,
                    field(&view, "token")?,
                    Some("musician")
                )?);
            }
            json!({"song":song,"opened":true,"load_id":cmd["load_id"],"status":"Song opened"})
        } else {
            view
        };
        self.retire_monitor(&mut response);
        self.path = Some(path);
        self.saved = saved_path;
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
        if matches!(op, "open" | "demo" | "new") {
            self.check_monitor_replacement()?;
        }
        let target = || -> Result<PathBuf> { editable(Path::new(field(cmd, "path")?)) };
        match op {
            "describe" => return Ok(mcp::describe()),
            "typed_template" => return typed::template(field(cmd, "kind")?),
            "read_python" => return typed::read(&target()?),
            "demo" | "new" | "open" => {
                ensure!(
                    cmd.get("playlist").is_none_or(Value::is_boolean),
                    "Expected a Playlist flag"
                );
                let work_root = cmd["work_root"]
                    .as_str()
                    .map(PathBuf::from)
                    .unwrap_or_else(untitled::fallback_root);
                if desktop && op == "new" && cmd["untitled"] == true {
                    let mut work = untitled::Working::create(&work_root)?;
                    let ws = untitled::workspace(work.dir());
                    template::create(&ws, cmd)?;
                    let reply = self.open(ws, None, Some(untitled::NAME.into()), cmd, true)?;
                    // Without the note a later Philoop keeps a backup it may
                    // not need, so a failure here costs nothing.
                    let _ = work.describe(untitled::NAME, reply["song"]["digest"].as_str(), None);
                    self.working = Some(work);
                    return Ok(reply);
                }
                let path = if op == "demo" {
                    ensure!(
                        cmd["playlist"] != false,
                        "The demo, After Hours, is a Playlist song. Leave out playlist:false."
                    );
                    if cmd.get("path").is_some() {
                        target()?
                    } else {
                        let title = "After Hours";
                        let dir = home()?.join("Demos").join(title);
                        fs::create_dir_all(&dir)?;
                        editable(&dir.join(format!("{title}.{EXTENSION}")))?
                    }
                } else {
                    target()?
                };
                let made = op == "demo" && path.try_exists()?;
                if op == "new" || (op == "demo" && !made) {
                    ensure!(
                        is_song_path(&path) && path.symlink_metadata().is_err(),
                        "Choose a new .{EXTENSION} name"
                    );
                    template::create(&path, cmd)?;
                } else {
                    ensure!(is_song_path(&path), "Open a Philoop song (.{EXTENSION}).");
                }
                let demo_error = || {
                    format!(
                        "Could not open the demo song in {}. If an earlier Philoop made it, move that folder away and open the demo again",
                        path.parent().unwrap_or(&path).display()
                    )
                };
                if desktop {
                    // Verify the song before staging a working copy, leaving
                    // invalid or non-Playlist files untouched.
                    let checked = if made {
                        snapshot(&path, None).with_context(demo_error)?
                    } else {
                        snapshot(&path, None)?
                    };
                    ensure!(checked["score"].get("playlist").is_some(), NO_PLAYLIST);
                    let mut work = untitled::Working::create(&work_root)?;
                    let file_name = path.file_name().context("Missing song filename")?;
                    let title = path
                        .file_stem()
                        .context("Missing song name")?
                        .to_string_lossy()
                        .into_owned();
                    let ws = work.dir().join(file_name);
                    music::save_workspace(&path, &ws, false, false)?;
                    // FILE › Revert to last backup opens a backup as the song
                    // it backs up: that song's title and file, changes unsaved.
                    let revert = cmd.get("revert").filter(|_| op == "open");
                    let (title, saved) = match revert {
                        Some(song) => (
                            field(song, "title")?.to_owned(),
                            song["saved_path"].as_str().map(PathBuf::from),
                        ),
                        None => (title, Some(path)),
                    };
                    let file = saved.clone();
                    let mut reply = self.open(ws, saved, Some(title.clone()), cmd, true)?;
                    let digest = reply["song"]["digest"].as_str();
                    let digest = digest.filter(|_| revert.is_none());
                    let _ = work.describe(&title, digest, file.as_deref());
                    if revert.is_some() {
                        reply["reverted"] = json!(true);
                    }
                    self.working = Some(work);
                    return Ok(reply);
                }
                if made {
                    return self
                        .open(path.clone(), None, None, cmd, false)
                        .with_context(demo_error);
                }
                return self.open(path, None, None, cmd, false);
            }
            "save_song" if desktop => {
                let overwrite = cmd["overwrite"] == true;
                if let Some(expected) = cmd["digest"].as_str() {
                    let current = snapshot(self.path()?, None)?;
                    ensure!(
                        current["digest"] == expected,
                        "The workspace changed. Review the latest edit and try again."
                    );
                } else {
                    let _ = self.view(cmd)?;
                }
                // A song's first save makes its own folder, and takes it back
                // if the save fails.
                let made = untitled::make_folder(Path::new(field(cmd, "path")?));
                let saved = target()
                    .and_then(|dest| Ok((untitled::save(self.path()?, &dest, overwrite)?, dest)));
                if let (Err(_), Some(folder)) = (&saved, &made) {
                    let _ = fs::remove_dir(folder);
                }
                let (saved, dest) = saved?;
                self.saved = Some(dest.clone());
                let title = dest
                    .file_stem()
                    .context("Missing song name")?
                    .to_string_lossy()
                    .into_owned();
                return Ok(json!({
                    "saved_song": dest,
                    "saved_digest": saved["digest"],
                    "title": title,
                    "status": format!("Saved {}", dest.display()),
                }));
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
            "undo" | "redo" => &["op", "token", "checked", "global"],
            "processor_undo" | "processor_redo" | "preview_revert" => &["op", "token", "target"],
            "revert" => &["op", "token", "target", "checked"],
            "tempo" => &["op", "token", "bpm", "direct"],
            "authorize" => &["op", "token", "identity", "target"],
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
                run(json!({"op":op,"checked":preview["digest"]}))
            }
            "undo" | "redo" => {
                let mut req = json!({"op":op,"playable":true});
                if let Some(checked) = cmd.get("checked") {
                    req["checked"] = checked.clone();
                }
                if let Some(global) = cmd.get("global") {
                    req["global"] = global.clone();
                }
                run(req)
            }
            "processor_undo" | "processor_redo" | "controls" if desktop => {
                let result = match op {
                    "controls" => run(
                        json!({"op":"edit","edits":[{"path":[cmd["kind"],cmd["id"],"params"],"value":cmd["params"]}],"playable":true}),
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
                    json!({"token":result["token"],"digest":result["digest"],"action":op,"changed":result["token"]!=token,"reversible":result["reversible"],"status":"Saved checked revision"}),
                )
            }
            "edit" => run(json!({"op":"edit","edits":cmd["edits"],"playable":true})),
            "handoff" => {
                let out = target()?;
                ensure!(out.symlink_metadata().is_err(), "Choose a new request path");
                let mut task = harness::task(&path, &view, cmd)?;
                // Check the note before writing anything. It never enters the song.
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
                Ok(json!({"saved":out,"status":"Saved local request"}))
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
                let title = src
                    .file_stem()
                    .context("Missing filename")?
                    .to_string_lossy();
                let import = arrangement::Import::copy(root, src, rate, playlist)?.named(
                    &view["files"],
                    &self.folders(root),
                    &title,
                );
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

/// Keep a sound's copy at `name` beside the song while `commit` pins it. A
/// sound the song already holds brings no copy.
fn finish_import(
    path: &Path,
    name: &str,
    before: &str,
    copy: Option<tempfile::NamedTempFile>,
    commit: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let Some(copy) = copy else {
        return commit();
    };
    let dst = path.parent().context("Missing song folder")?.join(name);
    let folder = dst.parent().context("Missing folder")?;
    let made = !folder.exists();
    fs::create_dir_all(folder)?;
    if let Err(e) = copy.persist_noclobber(&dst) {
        if made {
            let _ = fs::remove_dir(folder);
        }
        return Err(e.into());
    }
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
        if made {
            let _ = fs::remove_dir(folder);
        }
    }
    result
}

#[test]
fn rejected_import_removes_only_its_own_unchanged_copy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let path = root.join("song.phlp");
    let mut peer = Desk::default();
    let original = peer.request(&json!({"op":"new","playlist":false,"path":path}), false)?;
    let dst = root.join("test.wav");
    for replaced in [false, true] {
        let mut copy = tempfile::NamedTempFile::new_in(root)?;
        copy.write_all(&listen::wav(48000, &[[0.5; 2]; 16], false)?)?;
        let before = hash(copy.path())?;
        let result = finish_import(&path, "test.wav", &before, Some(copy), || {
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

#[test]
fn a_new_sound_takes_a_name_no_other_sound_has() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // A song saved in a folder another song shares, which has a Kick of
    // its own in Samples.
    let shared = dir.path().join("Shared");
    fs::create_dir_all(shared.join("Samples"))?;
    fs::write(
        shared.join("Samples").join("Kick.wav"),
        b"another song's kick",
    )?;
    let song = shared.join("Song.phlp");
    Desk::default().request(&json!({"op":"new","playlist":true,"path":song}), false)?;
    let wav = |name: &str, level: f32| -> Result<PathBuf> {
        let folder = dir.path().join(format!("{level}"));
        fs::create_dir_all(&folder)?;
        let path = folder.join(name);
        fs::write(&path, listen::wav(48_000, &[[level; 2]; 64], false)?)?;
        Ok(path)
    };
    let (kick, other) = (wav("Kick.wav", 0.5)?, wav("Kick.wav", 0.25)?);
    // The desktop edits a working copy of it.
    let mut desk = Desk::default();
    let open = json!({"op":"open","path":song,"work_root":dir.path().join("Unsaved")});
    let opened = desk.request(&open, true)?;
    let work = desk.take_working().context("a working copy")?;
    let mut token = opened["song"]["token"].clone();
    let mut load = |file: &Path| -> Result<Value> {
        let channel = json!({"op":"add_channel","kind":"sampler","file":file,"token":token});
        let v = desk.request(&channel, false)?;
        token = v["token"].clone();
        Ok(v)
    };
    let take = |v: &Value| {
        v["score"]["takes"][v["score"]["playlist"]["samplers"][v["id"].as_str().unwrap()]["take"]
            .as_str()
            .unwrap()]
        .clone()
    };
    // Samples/Kick.wav is the other song's, so this Kick is Kick_2.
    let first = load(&kick)?;
    assert_eq!(take(&first), "Samples/Kick_2.wav");
    // A different Kick takes the next name. The first again keeps its copy.
    assert_eq!(take(&load(&other)?), "Samples/Kick_3.wav");
    let again = load(&kick)?;
    assert_eq!(take(&again), "Samples/Kick_2.wav");
    let samples = work.dir().join("Samples");
    assert_eq!(fs::read_dir(&samples)?.count(), 2);
    assert_eq!(
        fs::read(shared.join("Samples").join("Kick.wav"))?,
        b"another song's kick"
    );
    drop(desk);
    drop(work);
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
