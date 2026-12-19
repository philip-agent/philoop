//! Working folders for desktop songs and explicit Save / Save as… like FL
//! Studio. Every open desktop song runs in an isolated working copy so edits
//! stay uncommitted until the musician saves.
use super::*;
use std::{io, thread, time::Duration};

/// The name of a song before its first save.
pub const NAME: &str = "Untitled";

const LOCK: &str = "session.lock";

/// Where desktop working folders wait while a song is open.
pub fn root(home: &Path) -> PathBuf {
    home.join("Unsaved")
}

/// Fallback working root when no Philoop home is configured (such as isolated checks).
pub fn fallback_root() -> PathBuf {
    std::env::temp_dir().join("Philoop-Working")
}

/// An isolated working folder owned by an open desktop song. Dropping it
/// releases the session lock and deletes the folder cleanly.
pub struct Working {
    dir: PathBuf,
    lock: Option<fs::File>,
}

impl Working {
    pub fn create(base: &Path) -> Result<Self> {
        fs::create_dir_all(base)?;
        let dir = base.join(Uuid::new_v4().simple().to_string());
        fs::create_dir(&dir)?;
        let dir = dir.canonicalize()?;
        let lock = fs::File::create_new(dir.join(LOCK))?;
        lock.try_lock()?;
        Ok(Self {
            dir,
            lock: Some(lock),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        self.lock.take();
        let _ = retry(|| fs::remove_dir_all(&self.dir));
    }
}

/// The song's workspace file inside a working folder.
pub fn workspace(folder: &Path) -> PathBuf {
    folder.join(format!("{NAME}.sqlite"))
}

/// Remove working folders left behind by a crashed Philoop, never touching
/// any folder still held by another live Philoop process.
pub fn reclaim(base: &Path) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        let lock_path = dir.join(LOCK);
        let Ok(file) = fs::File::open(&lock_path) else {
            continue;
        };
        if file.try_lock().is_ok() {
            drop(file);
            let _ = retry(|| fs::remove_dir_all(&dir));
        }
    }
}

/// Save a song explicitly like FL Studio's Save and Save as…. Writes an
/// atomic snapshot of `working` (plus any pinned media/source files it
/// references) to `dest`. When `overwrite` is true, atomically replaces
/// `dest` (for saving an already-named song). When false, refuses an
/// occupied destination without touching anything.
pub fn save(working: &Path, dest: &Path, overwrite: bool) -> Result<Value> {
    let working = working.canonicalize()?;
    let work_dir = working.parent().context("Missing working folder")?;
    let name = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| sqlite(dest) && !s.trim().is_empty())
        .context("Choose a .sqlite name for the song")?;
    let target_dir = match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
    .canonicalize()?;
    ensure!(
        !target_dir.starts_with(work_dir),
        "Choose a folder outside Philoop's working directory"
    );
    let dest = target_dir.join(format!("{name}.sqlite"));
    music::save_workspace(&working, &dest, overwrite, true)
}

/// Windows can hold a file a moment after its last use, for example while
/// a virus scanner reads it. Try again for about a second.
fn retry<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut wait = 10;
    loop {
        match op() {
            Err(e)
                if wait < 1000
                    && (e.kind() == io::ErrorKind::PermissionDenied
                        || (cfg!(windows) && e.raw_os_error() == Some(32))) =>
            {
                thread::sleep(Duration::from_millis(wait));
                wait *= 2;
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(dir: &Path) -> Result<Vec<String>> {
        let mut names = fs::read_dir(dir)?
            .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    }

    #[test]
    fn working_folder_cleans_up_on_drop_and_reclaims_orphans() -> Result<()> {
        let home = tempfile::tempdir()?;
        let base = root(home.path());
        let live = Working::create(&base)?;
        let live_dir = live.dir().to_owned();
        let orphan = base.join("orphan");
        fs::create_dir_all(&orphan)?;
        fs::write(orphan.join(LOCK), b"")?;
        fs::write(orphan.join("stale.txt"), b"leftover")?;
        reclaim(&base);
        assert!(live_dir.exists());
        assert!(!orphan.exists());
        drop(live);
        assert!(!live_dir.exists());
        Ok(())
    }

    #[test]
    fn explicit_save_writes_standalone_copy_and_overwrites_on_resave() -> Result<()> {
        let home = tempfile::tempdir()?;
        let work = Working::create(&root(home.path()))?;
        let mut desk = Desk::default();
        let ws = workspace(work.dir());
        let first = desk.request(&json!({"op":"new","path":ws}), false)?;
        let dest = tempfile::tempdir()?;
        let song = dest.path().join("My Song.sqlite");
        let saved = save(&ws, &song, false)?;
        assert_eq!(saved["digest"], first["digest"]);
        // No loose origin or original.json files beside the saved song.
        assert!(listing(dest.path())?.iter().all(|n| !n.ends_with(".json")));
        // Editing the working copy leaves the saved song untouched until saved again.
        let edited = desk.request(
            &json!({"op":"tempo","token":first["token"],"bpm":95}),
            false,
        )?;
        assert_eq!(snapshot(&song, None)?["score"]["tempo"], json!([[0, 140]]));
        // Save with overwrite=false refuses an occupied path.
        assert!(save(&ws, &song, false).is_err());
        assert_eq!(snapshot(&song, None)?["score"]["tempo"], json!([[0, 140]]));
        // Save with overwrite=true atomically updates the saved song.
        let updated = save(&ws, &song, true)?;
        assert_eq!(updated["digest"], edited["digest"]);
        assert_eq!(snapshot(&song, None)?["score"]["tempo"], json!([[0, 95]]));
        // Refuses saving inside the working directory.
        assert!(save(&ws, &work.dir().join("Inside.sqlite"), false).is_err());
        Ok(())
    }
}
