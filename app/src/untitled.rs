//! Like FL Studio, a new song needs no file. Until its first save it lives
//! in a folder of its own under Philoop's home. Saving moves that folder's
//! files to the place the musician chooses, names the song after the file
//! and keeps every link between the files.
use super::*;
use std::{io, thread, time::Duration};

/// The name of a song before its first save.
pub const NAME: &str = "Untitled";

/// Where new songs wait for their first save.
pub fn root(home: &Path) -> PathBuf {
    home.join("Unsaved")
}

/// A fresh folder for a new song. Each call makes another.
pub fn folder(home: &Path) -> Result<PathBuf> {
    let root = root(home);
    fs::create_dir_all(&root)?;
    let dir = root.join(Uuid::new_v4().simple().to_string());
    fs::create_dir(&dir)?;
    Ok(dir.canonicalize()?)
}

/// The song's workspace in its folder.
pub fn workspace(folder: &Path) -> PathBuf {
    folder.join(format!("{NAME}.sqlite"))
}

/// Whether an untitled song holds anything to keep: a committed change in
/// any of its takes, by the musician or an agent, or a take or file added
/// since it was created. Anything unreadable counts as an edit.
pub fn edited(folder: &Path) -> bool {
    let check = || -> Result<bool> {
        let (mut workspaces, mut others) = (0, 0);
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if !sqlite(&path) {
                others += 1;
                continue;
            }
            workspaces += 1;
            let head = music::project(&path, json!({"op":"token"}))?;
            if field(&head, "token")?.rsplit_once('.').map(|t| t.1) != Some("0") {
                return Ok(true);
            }
        }
        // A new song is its workspace, origin, published original and media.
        Ok(workspaces != 1 || others != 3)
    };
    check().unwrap_or(true)
}

/// Delete the folder of an untitled song. Only a folder that Philoop made
/// for one, directly in `Unsaved`, qualifies. A link stays.
pub fn discard(home: &Path, folder: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(folder)?;
    let root = root(home).canonicalize()?;
    ensure!(
        meta.is_dir() && folder.canonicalize()?.parent() == Some(root.as_path()),
        "{} is not an untitled song",
        folder.display()
    );
    retry(|| fs::remove_dir_all(folder))?;
    Ok(())
}

/// An untitled song after its first save.
pub struct Saved {
    /// The open workspace in its new place.
    pub workspace: PathBuf,
    /// Each file and folder that moved, from and to.
    pub moved: Vec<(PathBuf, PathBuf)>,
}

/// Save an untitled song like FL Studio's first Save. Every file in its
/// folder moves beside `dest`, a new `.sqlite` name. The song and its
/// published original take the new name, and every take that names the
/// song follows it. An occupied name refuses the save before anything
/// moves, and a failure on the way puts everything back. Across volumes
/// the files are copied, and the originals go only once the copy opens.
pub fn save(folder: &Path, open: &Path, dest: &Path) -> Result<Saved> {
    save_moving(folder, open, dest, false)
}

/// `across` copies as if the destination were on another volume.
fn save_moving(folder: &Path, open: &Path, dest: &Path, across: bool) -> Result<Saved> {
    let folder = folder.canonicalize()?;
    let open = open.canonicalize()?;
    ensure!(
        open.parent() == Some(folder.as_path()),
        "The song is not in its untitled folder"
    );
    let name = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| sqlite(dest) && !s.trim().is_empty())
        .context("Choose a .sqlite name for the song")?;
    let target = match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
    .canonicalize()?;
    ensure!(
        !target.starts_with(&folder),
        "Choose a folder outside the untitled song"
    );
    let (old, song) = (format!("{NAME}.sqlite"), format!("{name}.sqlite"));
    let renamed = |file: &str| {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            if file == format!("{old}{suffix}") {
                return format!("{song}{suffix}");
            }
        }
        if file == format!("{NAME} - original.json") {
            return format!("{name} - original.json");
        }
        file.to_owned()
    };
    let mut plan = vec![];
    for entry in fs::read_dir(&folder)? {
        let entry = entry?;
        let file = entry
            .file_name()
            .into_string()
            .map_err(|f| anyhow::anyhow!("Unexpected file {}", f.to_string_lossy()))?;
        ensure!(
            !entry.file_type()?.is_symlink(),
            "Unexpected link {file} in the untitled song"
        );
        plan.push((folder.join(&file), target.join(renamed(&file))));
    }
    plan.sort();
    // Refuse an occupied name before touching anything.
    let mut names = BTreeSet::new();
    for (_, to) in &plan {
        ensure!(names.insert(to), "Two files would share {}", to.display());
        match fs::symlink_metadata(to) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(_) => bail!("{} already exists. Choose another name.", to.display()),
        }
    }
    music::vacant_workspace(&target.join(&song))?;
    // Takes name each other by file name. Read every link first.
    let mut relink = vec![];
    for (from, to) in plan.iter().filter(|(from, _)| sqlite(from)) {
        let links = music::take_links(from)
            .with_context(|| format!("Cannot read the takes of {}", from.display()))?;
        if old != song
            && links
                .as_array()
                .into_iter()
                .flatten()
                .any(|l| l["name"] == old)
        {
            relink.push(to.clone());
        }
    }
    let workspace = plan
        .iter()
        .find(|(from, _)| *from == open)
        .map(|(_, to)| to.clone())
        .context("The song is missing from its folder")?;
    let moved = if across {
        Move::copy(&plan)?
    } else {
        Move::run(&plan)?
    };
    let mut done = vec![];
    let checked = (|| -> Result<()> {
        for path in &relink {
            music::rename_link(path, &old, &song)?;
            done.push(path);
        }
        // Each take opens in its new place with its history, origin, media
        // and links.
        for (_, to) in plan.iter().filter(|(_, to)| sqlite(to)) {
            snapshot(to, None)?;
            music::take_links(to)?;
        }
        Ok(())
    })();
    if let Err(e) = checked {
        for path in done.into_iter().rev() {
            let _ = music::rename_link(path, &song, &old);
        }
        moved.undo();
        return Err(e);
    }
    moved.finish(&folder);
    Ok(Saved {
        workspace,
        moved: plan,
    })
}

/// The files of a song on their way to a new folder.
struct Move<'a> {
    plan: &'a [(PathBuf, PathBuf)],
    copied: bool,
}

impl<'a> Move<'a> {
    /// Rename each file. Another volume refuses a rename, so copy instead.
    fn run(plan: &'a [(PathBuf, PathBuf)]) -> Result<Self> {
        for (done, (from, to)) in plan.iter().enumerate() {
            if let Err(e) = retry(|| fs::rename(from, to)) {
                for (from, to) in plan[..done].iter().rev() {
                    let _ = retry(|| fs::rename(to, from));
                }
                if e.kind() == io::ErrorKind::CrossesDevices {
                    return Self::copy(plan);
                }
                return Err(
                    anyhow::Error::from(e).context(format!("Cannot move {}", from.display()))
                );
            }
        }
        Ok(Self {
            plan,
            copied: false,
        })
    }

    fn copy(plan: &'a [(PathBuf, PathBuf)]) -> Result<Self> {
        let mut made = vec![];
        for (from, to) in plan {
            if let Err(e) = copy_tree(from, to, &mut made) {
                for path in made.iter().rev() {
                    let _ = if path.is_dir() {
                        fs::remove_dir(path)
                    } else {
                        fs::remove_file(path)
                    };
                }
                return Err(e.context(format!("Cannot copy {}", from.display())));
            }
        }
        Ok(Self { plan, copied: true })
    }

    /// Put everything back as it was.
    fn undo(self) {
        for (from, to) in self.plan.iter().rev() {
            let _ = retry(|| match (self.copied, to.is_dir()) {
                (true, true) => fs::remove_dir_all(to),
                (true, false) => fs::remove_file(to),
                (false, _) => fs::rename(to, from),
            });
        }
    }

    /// The untitled folder goes once its files are safe in their new place.
    fn finish(self, folder: &Path) {
        let _ = retry(|| {
            if self.copied {
                fs::remove_dir_all(folder)
            } else {
                fs::remove_dir(folder)
            }
        });
    }
}

/// Copy a file or folder to a new name, never over an existing one.
fn copy_tree(from: &Path, to: &Path, made: &mut Vec<PathBuf>) -> Result<()> {
    let kind = fs::symlink_metadata(from)?.file_type();
    if kind.is_dir() {
        fs::create_dir(to)?;
        made.push(to.to_owned());
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()), made)?;
        }
        return Ok(());
    }
    ensure!(kind.is_file(), "Unexpected link {}", from.display());
    let mut out = fs::File::create_new(to)?;
    made.push(to.to_owned());
    io::copy(&mut fs::File::open(from)?, &mut out)?;
    out.sync_all()?;
    Ok(())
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

    fn song(home: &Path) -> Result<(PathBuf, Desk, Value)> {
        let folder = folder(home)?;
        let mut desk = Desk::default();
        let view = desk.request(&json!({"op":"new","path":workspace(&folder)}), false)?;
        Ok((folder, desk, view))
    }

    fn listing(dir: &Path) -> Result<Vec<String>> {
        let mut names = fs::read_dir(dir)?
            .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    }

    #[test]
    fn each_new_song_waits_in_a_folder_of_its_own() -> Result<()> {
        let home = tempfile::tempdir()?;
        let (folder, mut desk, view) = song(home.path())?;
        assert_eq!(
            folder.parent(),
            Some(root(home.path()).canonicalize()?.as_path())
        );
        assert_eq!(view["score"]["tempo"], json!([[0, 140]]));
        assert!(!edited(&folder));
        let (other, ..) = song(home.path())?;
        assert_ne!(other, folder);
        // Any committed change, by the musician or an agent, is worth asking about.
        desk.request(&json!({"op":"tempo","token":view["token"],"bpm":90}), false)?;
        assert!(edited(&folder));
        // Only a folder Philoop made for an untitled song can go.
        let elsewhere = tempfile::tempdir()?;
        assert!(discard(home.path(), elsewhere.path()).is_err());
        assert!(discard(home.path(), &root(home.path())).is_err());
        assert!(elsewhere.path().exists());
        discard(home.path(), &folder)?;
        assert!(!folder.exists() && other.exists());
        Ok(())
    }

    #[test]
    fn the_first_save_moves_the_song_and_keeps_its_takes_linked() -> Result<()> {
        // A rename on one volume, a checked copy across volumes.
        for across in [false, true] {
            let home = tempfile::tempdir()?;
            let (folder, mut desk, view) = song(home.path())?;
            let take = folder.join("Untitled - Take 1.sqlite");
            desk.request(
                &json!({"op":"fork","token":view["token"],"path":take}),
                false,
            )?;
            assert!(edited(&folder));
            let dest = tempfile::tempdir()?;
            let saved = save_moving(&folder, &take, &dest.path().join("My Song.sqlite"), across)?;
            let dest = dest.path().canonicalize()?;
            assert!(!folder.exists());
            assert_eq!(saved.workspace, dest.join("Untitled - Take 1.sqlite"));
            let names = listing(&dest)?;
            for name in [
                "My Song.sqlite",
                "My Song - original.json",
                "Untitled - Take 1.sqlite",
            ] {
                assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
            }
            assert!(!names.iter().any(|n| n.starts_with("Untitled.sqlite")));
            assert!(!names.iter().any(|n| n == "Untitled - original.json"));
            assert_eq!(saved.moved.len(), names.len());
            // The song keeps its history, and each take still finds the other.
            let main = dest.join("My Song.sqlite");
            assert_eq!(snapshot(&main, None)?["token"], view["token"]);
            let up = music::take_links(&saved.workspace)?;
            assert_eq!(up[0]["name"], "My Song.sqlite");
            assert_eq!(
                music::take_links(&main)?[0]["name"],
                "Untitled - Take 1.sqlite"
            );
            let original: Value =
                serde_json::from_slice(&fs::read(dest.join("My Song - original.json"))?)?;
            assert!(original["metadata"]["philoop"]["id"].is_string());
            desk.request(&json!({"op":"open","path":main}), false)?;
        }
        Ok(())
    }

    #[test]
    fn an_occupied_name_moves_nothing() -> Result<()> {
        let home = tempfile::tempdir()?;
        let (folder, ..) = song(home.path())?;
        let before = listing(&folder)?;
        let dest = tempfile::tempdir()?;
        let blocker = dest.path().join("My Song - original.json");
        fs::write(&blocker, b"another song")?;
        let error = save(
            &folder,
            &workspace(&folder),
            &dest.path().join("My Song.sqlite"),
        )
        .err()
        .context("saved over another file")?;
        assert!(format!("{error:#}").contains("already exists"), "{error:#}");
        assert_eq!(listing(&folder)?, before);
        assert_eq!(listing(dest.path())?, ["My Song - original.json"]);
        assert_eq!(fs::read(&blocker)?, b"another song");
        // Nor does a place inside the untitled folder.
        assert!(save(&folder, &workspace(&folder), &folder.join("Inside.sqlite")).is_err());
        assert_eq!(listing(&folder)?, before);
        Ok(())
    }
}
