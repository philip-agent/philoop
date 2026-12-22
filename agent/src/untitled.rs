//! Working folders for desktop songs and explicit Save / Save as… like FL
//! Studio. Every open desktop song runs in an isolated working copy so edits
//! stay uncommitted until the musician saves. A working copy that outlives
//! its Philoop, after a crash or a power cut, becomes a backup like FL
//! Studio's autosaves, for FILE › Revert to last backup.
use super::*;
use chrono::{DateTime, Local, NaiveDateTime};
use std::{
    io::{self, Seek},
    thread,
    time::{Duration, SystemTime},
};

/// The name of a song before its first save.
pub const NAME: &str = "Untitled";

/// Like FL Studio, the Backup folder keeps this many backups and lets the
/// oldest go.
pub const BACKUPS: usize = 100;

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

    /// Note the song's title, the digest last saved to disk and where it was
    /// saved, in the session lock. Should this Philoop end without closing,
    /// the next one can tell whether the working copy holds unsaved changes,
    /// what to call their backup and where to keep it.
    pub fn describe(
        &mut self,
        title: &str,
        saved: Option<&str>,
        path: Option<&Path>,
    ) -> io::Result<()> {
        let Some(lock) = &mut self.lock else {
            return Ok(());
        };
        let path = path.and_then(Path::to_str);
        let note = serde_json::to_vec(&json!({"title":title,"saved":saved,"path":path}))?;
        lock.seek(io::SeekFrom::Start(0))?;
        lock.write_all(&note)?;
        lock.set_len(note.len() as u64)?;
        lock.sync_data()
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
    folder.join(format!("{NAME}.{EXTENSION}"))
}

/// Remove working folders that checks left in the fallback root, never
/// touching any folder still held by another live Philoop process. In
/// Philoop's home, `recover` keeps their unsaved changes instead.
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

/// Like FL Studio's autosave, keep the unsaved changes in each working
/// folder that a crashed or killed Philoop left in `base` as a backup, then
/// let the folder go. A saved song in a folder of its own keeps backups in
/// that folder's Backup, any other song in the Backup folder of `projects`.
/// A folder another running Philoop holds stays. So does one whose song
/// can't be read or kept, for a later Philoop. Returns the titles kept.
pub fn recover(base: &Path, projects: Option<&Path>) -> Vec<String> {
    let mut kept = vec![];
    let mut written = BTreeSet::new();
    let Ok(entries) = fs::read_dir(base) else {
        return kept;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        let Ok(mut lock) = fs::File::open(dir.join(LOCK)) else {
            continue;
        };
        if lock.try_lock().is_err() {
            continue;
        }
        let mut note = String::new();
        let note: Value = match lock.read_to_string(&mut note) {
            Ok(_) => serde_json::from_str(&note).unwrap_or_default(),
            Err(_) => Value::Null,
        };
        match leftover(&dir, &note, projects) {
            Ok(backup) => {
                drop(lock);
                let _ = retry(|| fs::remove_dir_all(&dir));
                if let Some((title, backups)) = backup {
                    kept.push(title);
                    written.insert(backups);
                }
            }
            Err(e) => eprintln!("Left {} in place: {e:#}", dir.display()),
        }
    }
    for backups in written {
        prune(&backups, BACKUPS);
    }
    kept
}

/// What becomes of a working folder left behind: `None` once nothing in it
/// needs keeping, else the title of the backup now holding its changes and
/// the folder it went to. A folder with no note, as an earlier Philoop left
/// it, counts as changed.
fn leftover(
    dir: &Path,
    note: &Value,
    projects: Option<&Path>,
) -> Result<Option<(String, PathBuf)>> {
    let mut songs = vec![];
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if is_song_path(&path) && path.is_file() {
            songs.push(path);
        }
    }
    let song = match songs.as_slice() {
        [] => return Ok(None),
        [song] => song,
        _ => bail!("More than one song"),
    };
    let digest = snapshot(song, None)?["digest"].clone();
    if digest.is_string() && note["saved"] == digest {
        return Ok(None);
    }
    let saved = note["path"].as_str().map(Path::new);
    let backups = backups_for(projects, saved).context("Nowhere to keep a backup")?;
    let stem = song
        .file_stem()
        .context("Missing song name")?
        .to_string_lossy();
    // The title names a folder, so it must be one plain name.
    let title = note["title"]
        .as_str()
        .filter(|title| plain(title))
        .unwrap_or(&stem)
        .to_owned();
    keep(song, &backups, &title, changed(dir))?;
    Ok(Some((title, backups)))
}

/// Where a song's backups go, as FL Studio keeps them: in the Backup folder
/// of a saved song's own folder, else in the Backup folder of `projects`.
pub fn backups_for(projects: Option<&Path>, song: Option<&Path>) -> Option<PathBuf> {
    song.and_then(own_folder)
        .or(projects)
        .map(|folder| folder.join("Backup"))
}

/// The folder a saved song has to itself, named after it as its first save
/// makes it, like FL Studio's project folders.
pub fn own_folder(song: &Path) -> Option<&Path> {
    let folder = song.parent()?;
    let name = folder_name(song.file_stem()?.to_str()?);
    (folder.file_name()? == name && folder.is_dir()).then_some(folder)
}

/// Where a song's first save puts it: like FL Studio's project folders, in
/// a folder of its own named after it, unless the chosen folder is one.
pub fn song_path(picked: &Path) -> PathBuf {
    let stem = picked.file_stem().and_then(|stem| stem.to_str());
    let (Some(folder), Some(file), Some(stem)) = (picked.parent(), picked.file_name(), stem) else {
        return picked.to_owned();
    };
    let name = folder_name(stem);
    if folder.file_name().is_some_and(|folder| folder == name) {
        return picked.to_owned();
    }
    folder.join(name).join(file)
}

/// Make the folder a song's first save puts it in: `song`'s parent, when
/// that is missing but has a folder to go in. Returns the folder made.
pub fn make_folder(song: &Path) -> Option<PathBuf> {
    let folder = song.parent().filter(|f| !f.as_os_str().is_empty())?;
    let room = folder.parent().is_some_and(Path::is_dir);
    (room && !folder.exists() && fs::create_dir(folder).is_ok()).then(|| folder.to_owned())
}

/// A song's folder name. Windows drops trailing dots and spaces from folder
/// names, so every system does here.
fn folder_name(stem: &str) -> &str {
    match stem.trim_end_matches(['.', ' ']) {
        "" => stem,
        name => name,
    }
}

/// Whether `name` is a single file name, with no folders, drive or dots.
fn plain(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(std::path::Component::Normal(part)) if part == name)
        && parts.next().is_none()
}

/// Write a backup of `song` named as FL Studio names an autosave, in a
/// folder of its own so its pinned files never meet another song's.
fn keep(song: &Path, backups: &Path, title: &str, at: SystemTime) -> Result<PathBuf> {
    fs::create_dir_all(backups)?;
    let name = autosave(title, DateTime::<Local>::from(at).naive_local());
    let mut n = 1;
    let folder = loop {
        let folder = match n {
            1 => backups.join(&name),
            n => backups.join(format!("{name}_{n}")),
        };
        match fs::create_dir(&folder) {
            Ok(()) => break folder,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.into()),
        }
    };
    let backup = folder.join(format!("{title}.{EXTENSION}"));
    if let Err(e) = music::save_workspace(song, &backup, false, true) {
        let _ = fs::remove_dir_all(&folder);
        return Err(e);
    }
    // Like an autosave, the backup dates from the last change it holds.
    if let Ok(file) = fs::File::options().write(true).open(&backup) {
        let _ = file.set_modified(at);
    }
    Ok(backup)
}

/// When anything in a working folder last changed.
fn changed(dir: &Path) -> SystemTime {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max()
        .unwrap_or_else(SystemTime::now)
}

/// FL Studio's name for an autosave, such as `Groove (autosaved on
/// 12-19-2026 at 9h05)`.
fn autosave(title: &str, at: NaiveDateTime) -> String {
    format!("{title} (autosaved on {})", at.format("%m-%d-%Y at %-Hh%M"))
}

/// A backup folder's song title, when it was autosaved and, for one of
/// several from the same minute, its number after `_`.
fn backup(name: &str) -> Option<(&str, NaiveDateTime, u32)> {
    let (name, n) = match name.rsplit_once('_') {
        Some((name, n))
            if name.ends_with(')') && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (name, n.parse().ok()?)
        }
        _ => (name, 1),
    };
    let (title, at) = name.strip_suffix(')')?.rsplit_once(" (autosaved on ")?;
    let at = NaiveDateTime::parse_from_str(at, "%m-%d-%Y at %Hh%M").ok()?;
    Some((title, at, n))
}

/// Opening a dated backup directly (for example after losing the original)
/// also recovers an unsaved copy. Never make the backup itself a Save target.
pub(crate) fn is_backup(path: &Path) -> bool {
    let Some(folder) = path.parent() else {
        return false;
    };
    folder
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name.eq_ignore_ascii_case("Backup"))
        && folder
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(backup)
            .is_some_and(|(title, _, _)| path.file_stem() == Some(title.as_ref()))
}

/// The newest backup of the song titled `title`, as FL Studio's FILE ›
/// Revert to last backup finds it.
pub fn last_backup(backups: &Path, title: &str) -> Option<PathBuf> {
    fs::read_dir(backups)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (of, at, n) = backup(&name)?;
            let song = entry.path().join(format!("{title}.{EXTENSION}"));
            (of == title && song.is_file()).then_some(((at, n), song))
        })
        .max_by_key(|(when, _)| *when)
        .map(|(_, song)| song)
}

/// Like FL Studio, keep the newest `keep` backups and let the oldest go.
fn prune(backups: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(backups) else {
        return;
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (_, at, n) = backup(&name)?;
            Some(((at, n), entry.path()))
        })
        .collect();
    found.sort_by_key(|(when, _)| std::cmp::Reverse(*when));
    for (_, dir) in found.into_iter().skip(keep) {
        let _ = retry(|| fs::remove_dir_all(&dir));
    }
}

/// Save a song explicitly like FL Studio's Save and Save as…. Writes an
/// atomic snapshot of `working` (plus any pinned media/source files it
/// references) to `dest`. When `overwrite` is true, atomically replaces
/// `dest` (for saving an already-named song). When false, refuses an
/// occupied destination without touching anything.
pub fn save(working: &Path, dest: &Path, overwrite: bool) -> Result<Value> {
    save_observed(working, dest, overwrite, None).map(|(view, _)| view)
}

pub(crate) fn save_observed(
    working: &Path,
    dest: &Path,
    overwrite: bool,
    observed: Option<&str>,
) -> Result<(Value, String)> {
    let working = working.canonicalize()?;
    let work_dir = working.parent().context("Missing working folder")?;
    let name = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| is_song_path(dest) && !s.trim().is_empty())
        .context("Choose a .phlp name for the song")?;
    let target_dir = match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
    .canonicalize()?;
    ensure!(
        !target_dir.starts_with(work_dir),
        "Choose a folder outside Philoop's working directory"
    );
    let dest = target_dir.join(format!("{name}.{EXTENSION}"));
    music::save_snapshot(&working, &dest, overwrite, true, observed)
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

    /// Leave a working folder behind as a crash does: its lock goes and the
    /// folder stays.
    fn crash(mut work: Working) -> PathBuf {
        work.lock.take();
        let dir = work.dir.clone();
        std::mem::forget(work);
        dir
    }

    fn minute(at: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn backups_take_fl_studios_autosave_names() {
        let at = minute("2026-12-19 09:05");
        let name = autosave("Groove", at);
        assert_eq!(name, "Groove (autosaved on 12-19-2026 at 9h05)");
        assert_eq!(backup(&name), Some(("Groove", at, 1)));
        assert_eq!(backup(&format!("{name}_2")), Some(("Groove", at, 2)));
        let late = minute("2026-01-02 23:59");
        let odd = autosave("Beat (v2)_3", late);
        assert_eq!(odd, "Beat (v2)_3 (autosaved on 01-02-2026 at 23h59)");
        assert_eq!(backup(&odd), Some(("Beat (v2)_3", late, 1)));
        for other in [
            "Groove",
            "Groove (autosaved on 13-45-2026 at 9h05)",
            "Groove (autosaved on 12-19-2026 at 9h05)_",
            "Groove (autosaved on 12-19-2026 at 9h05) copy",
        ] {
            assert_eq!(backup(other), None, "{other}");
        }
        assert!(plain("Groove") && plain("Beat (v2)"));
        for bad in ["", ".", "..", "a/b", "../Groove", "/Groove"] {
            assert!(!plain(bad), "{bad}");
        }
    }

    #[test]
    fn a_crashed_working_folder_with_unsaved_changes_becomes_a_backup() -> Result<()> {
        let home = tempfile::tempdir()?;
        let base = root(home.path());
        // Here Philoop's home stands in for the Projects folder.
        let projects = Some(home.path());
        let backups = home.path().join("Backup");
        // A song changed since it was saved as Groove, as a crash leaves it.
        let mut desk = Desk::default();
        let mut work = Working::create(&base)?;
        let opened = desk.request(&json!({"op":"new","path":workspace(work.dir())}), false)?;
        work.describe("Groove", opened["digest"].as_str(), None)?;
        let tempo = json!({"op":"tempo","token":opened["token"],"bpm":95});
        desk.request(&tempo, false)?;
        drop(desk);
        let changed = crash(work);
        // One with nothing unsaved, one a running Philoop holds, one an
        // earlier Philoop left without a note and one Philoop can't read.
        let mut clean = Working::create(&base)?;
        let path = workspace(clean.dir());
        let fresh = Desk::default().request(&json!({"op":"new","path":path}), false)?;
        clean.describe(NAME, fresh["digest"].as_str(), None)?;
        let clean = crash(clean);
        let live = Working::create(&base)?;
        let path = workspace(live.dir());
        Desk::default().request(&json!({"op":"new","path":path}), false)?;
        let old = Working::create(&base)?;
        let path = workspace(old.dir());
        Desk::default().request(&json!({"op":"new","path":path}), false)?;
        let old = crash(old);
        let broken = Working::create(&base)?;
        fs::write(workspace(broken.dir()), b"not a song")?;
        let broken = crash(broken);

        // With nowhere to keep it, unsaved work stays where it is.
        assert!(recover(&base, None).is_empty());
        assert!(changed.exists() && old.exists() && broken.exists());
        assert!(!clean.exists());

        let mut kept = recover(&base, projects);
        kept.sort();
        assert_eq!(kept, ["Groove", "Untitled"]);
        assert!(!changed.exists() && !old.exists());
        assert!(broken.exists() && live.dir().exists());
        // Groove's backup holds the change, named for when it was made.
        let groove = last_backup(&backups, "Groove").context("Groove's backup")?;
        assert_eq!(snapshot(&groove, None)?["score"]["tempo"], json!([[0, 95]]));
        let folder = groove.parent().unwrap().file_name().unwrap();
        let (title, at, n) = backup(folder.to_str().unwrap()).context("an autosave name")?;
        assert_eq!((title, n), ("Groove", 1));
        let made = DateTime::<Local>::from(fs::metadata(&groove)?.modified()?).naive_local();
        assert!((0..60).contains(&(made - at).num_seconds()), "{folder:?}");
        assert!(last_backup(&backups, "Untitled").is_some());
        assert!(last_backup(&backups, "Other").is_none());
        // A second launch finds nothing new to keep.
        assert!(recover(&base, projects).is_empty());
        assert_eq!(listing(&backups)?.len(), 2);
        Ok(())
    }

    #[test]
    fn a_song_in_its_own_folder_keeps_its_backups_there() -> Result<()> {
        let home = tempfile::tempdir()?;
        let base = root(home.path());
        let projects = home.path().join("Projects");
        let own = projects.join("Groove");
        fs::create_dir_all(&own)?;
        let groove = own.join("Groove.phlp");
        let saved = Desk::default().request(&json!({"op":"new","path":groove}), false)?;
        // Its working copy changed after the save, then Philoop crashed.
        let mut work = Working::create(&base)?;
        let path = work.dir().join("Groove.phlp");
        music::save_workspace(&groove, &path, false, false)?;
        let mut desk = Desk::default();
        let opened = desk.request(&json!({"op":"open","path":path}), false)?;
        work.describe("Groove", saved["digest"].as_str(), Some(groove.as_path()))?;
        desk.request(
            &json!({"op":"tempo","token":opened["token"],"bpm":95}),
            false,
        )?;
        drop(desk);
        crash(work);
        assert_eq!(recover(&base, Some(&projects)), ["Groove"]);
        // Like FL Studio's project data folder, its Backup holds the change.
        let backup = last_backup(&own.join("Backup"), "Groove").context("Groove's backup")?;
        assert_eq!(snapshot(&backup, None)?["score"]["tempo"], json!([[0, 95]]));
        assert!(!projects.join("Backup").exists());
        // Untitled songs and songs without a folder of their own use
        // Projects' Backup.
        let shared = Some(projects.join("Backup"));
        assert_eq!(
            backups_for(Some(&projects), Some(&groove)),
            Some(own.join("Backup"))
        );
        assert_eq!(backups_for(Some(&projects), None), shared);
        let loose = projects.join("Loose.phlp");
        assert_eq!(backups_for(Some(&projects), Some(&loose)), shared);
        assert_eq!(backups_for(None, None), None);
        Ok(())
    }

    #[test]
    fn a_first_save_gives_a_song_a_folder_of_its_own() -> Result<()> {
        let dir = Path::new("Projects");
        let own = dir.join("Groove").join("Groove.phlp");
        assert_eq!(song_path(&dir.join("Groove.phlp")), own);
        // Saving inside the song's own folder doesn't nest another.
        assert_eq!(song_path(&own), own);
        // Windows drops trailing dots from folder names, so the folder does.
        let big = dir.join("B.I.G").join("B.I.G..phlp");
        assert_eq!(song_path(&dir.join("B.I.G..phlp")), big);

        let home = tempfile::tempdir()?;
        let mut desk = Desk::default();
        let new = json!({"op":"new","playlist":true,"untitled":true,"work_root":root(home.path())});
        let opened = desk.request(&new, true)?;
        let work = desk.take_working().context("a working folder")?;
        let save = |path: &Path| json!({"op":"save_song","path":path,"overwrite":false,"digest":opened["song"]["digest"]});
        // A save that fails takes back the folder it made.
        let inside = song_path(&work.dir().join("Inside.phlp"));
        assert!(desk.request(&save(&inside), true).is_err());
        assert!(!work.dir().join("Inside").exists());
        // Only a folder with somewhere to go is made.
        let nowhere = home.path().join("No").join("Groove").join("Groove.phlp");
        assert!(make_folder(&nowhere).is_none());
        assert!(!home.path().join("No").exists());
        // The first save makes the song's folder and saves into it.
        let projects = home.path().join("Projects");
        fs::create_dir(&projects)?;
        let groove = song_path(&projects.join("Groove.phlp"));
        let saved = desk.request(&save(&groove), true)?;
        assert_eq!(saved["title"], "Groove");
        assert!(groove.is_file());
        assert_eq!(own_folder(&groove), groove.parent());
        assert_eq!(own_folder(&projects.join("Loose.phlp")), None);
        drop(desk);
        drop(work);
        Ok(())
    }

    #[test]
    fn backups_from_one_minute_are_numbered_and_the_oldest_go() -> Result<()> {
        let home = tempfile::tempdir()?;
        let backups = home.path().join("Backup");
        let song = home.path().join("Song.phlp");
        Desk::default().request(&json!({"op":"new","path":song}), false)?;
        let at = SystemTime::now();
        let first = keep(&song, &backups, "Song", at)?;
        let second = keep(&song, &backups, "Song", at)?;
        assert!(second.parent().unwrap().to_string_lossy().ends_with(")_2"));
        assert_eq!(last_backup(&backups, "Song"), Some(second.clone()));
        // Like FL Studio, only the newest hundred stay. Other folders stay too.
        let start = minute("2020-01-01 00:00");
        let old = |i: i64| backups.join(autosave("Old", start + chrono::TimeDelta::minutes(i)));
        for i in 0..BACKUPS as i64 {
            fs::create_dir(old(i))?;
        }
        fs::create_dir(backups.join("Mine"))?;
        prune(&backups, BACKUPS);
        assert_eq!(listing(&backups)?.len(), BACKUPS + 1);
        assert!(backups.join("Mine").is_dir());
        assert!(first.is_file() && second.is_file());
        assert!(!old(0).exists() && !old(1).exists() && old(2).exists());
        Ok(())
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
        let song = dest.path().join("My Song.phlp");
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
        assert!(save(&ws, &work.dir().join("Inside.phlp"), false).is_err());
        Ok(())
    }
}
