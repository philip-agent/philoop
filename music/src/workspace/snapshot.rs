use super::*;

#[derive(Debug)]
pub struct SavedSong {
    path: PathBuf,
    stamp: String,
    working: PathBuf,
    identity: String,
}

impl SavedSong {
    pub fn open(song: &Path, working: &Path) -> Result<Self> {
        let path = song.canonicalize()?;
        let stamp = philoop_engine::batch::sha(&path)?;
        let working = destination(working)?;
        let copy = publish(Snapshot::WorkingCopy(&path, &working))?;
        ensure!(
            stamp == philoop_engine::batch::sha(&path)?,
            "Song changed while opening. Try again."
        );
        Ok(Self {
            path,
            stamp,
            working,
            identity: copy.identity,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn working(&self) -> &Path {
        &self.working
    }

    pub fn restored_from(&self, backup: Self) -> Self {
        Self {
            path: self.path.clone(),
            stamp: self.stamp.clone(),
            working: backup.working,
            identity: backup.identity,
        }
    }

    pub fn save(&mut self) -> Result<Value> {
        let saved = publish(Snapshot::Existing(self))?;
        self.stamp = saved.stamp;
        Ok(saved.view)
    }
}

fn destination(path: &Path) -> Result<PathBuf> {
    graph::editable(path)?;
    Ok(root(path)?.join(path.file_name().context("Missing song filename")?))
}

pub fn save_as(src: &Path, dest: &Path) -> Result<(Value, SavedSong)> {
    let path = destination(dest)?;
    let working = src.canonicalize()?;
    let saved = publish(Snapshot::New(&working, &path))?;
    let song = SavedSong {
        path,
        stamp: saved.stamp,
        working,
        identity: saved.identity,
    };
    Ok((saved.view, song))
}

pub fn copy_workspace(src: &Path, dest: &Path) -> Result<Value> {
    Ok(publish(Snapshot::WorkingCopy(src, dest))?.view)
}

enum Snapshot<'a> {
    WorkingCopy(&'a Path, &'a Path),
    New(&'a Path, &'a Path),
    Existing(&'a SavedSong),
}

struct Published {
    view: Value,
    stamp: String,
    identity: String,
}

fn publish(target: Snapshot<'_>) -> Result<Published> {
    let (src, dest) = match target {
        Snapshot::WorkingCopy(src, dest) | Snapshot::New(src, dest) => (src, dest),
        Snapshot::Existing(song) => (song.working(), song.path()),
    };
    let shared = !matches!(target, Snapshot::WorkingCopy(..));
    let src = src.canonicalize()?;
    graph::editable(dest)?;
    let src_dir = root(&src)?;
    let dest_dir = root(dest)?;
    let check_target = || -> Result<()> {
        let Snapshot::Existing(song) = target else {
            return vacant_workspace(dest);
        };
        ensure!(
            src == song.working,
            "The working copy moved. Reopen the song or use Save As."
        );
        no_sidecars(dest)?;
        ensure!(
            dest.symlink_metadata().is_ok_and(|m| m.is_file())
                && philoop_engine::batch::sha(dest).is_ok_and(|digest| digest == song.stamp),
            "The saved song changed. Your working copy is intact. Use Save As."
        );
        ensure!(
            dest.canonicalize()? != src,
            "Destination must differ from the active working copy"
        );
        Ok(())
    };
    check_target()?;
    let _reservation = if matches!(target, Snapshot::Existing(_)) {
        Some(reserve(dest)?)
    } else {
        None
    };

    let stage_dir = tempfile::tempdir()?;
    let snap = stage_dir.path().join("snapshot.phlp");
    {
        let db = store::retry_journal(|| connect(&src, false))?;
        db.execute("VACUUM INTO ?1", [snap.to_str().context("snapshot path")?])?;
    }

    let mut assets = None;
    let mut created_files = vec![];
    let mut created_dirs: Vec<PathBuf> = vec![];
    let sync = (|| -> Result<Published> {
        let (mut staged, identity) = {
            let mut snap_db = open_database(&snap, false)?;
            let tx = snap_db.transaction()?;
            let admission::Verified { identity, pins, .. } = admission::verify(&tx, 0)?;
            if let Snapshot::Existing(song) = target {
                ensure!(
                    identity == song.identity,
                    "The working copy was replaced. Reopen the song or use Save As."
                );
            }
            let pins = object(&pins)?;
            let staged = staged_file(&dest_dir, shared)?;
            // SAFETY: Take the song reservation first (for overwrite), then the folder.
            //   Even different song names can adopt each other's staged inputs.
            if !pins.is_empty() {
                assets = Some(asset_lock::acquire(&dest_dir)?);
                ensure!(root(dest)? == dest_dir, "Song folder changed. Try again.");
                check_target()?;
            }
            if src_dir != dest_dir {
                for (name, digest_val) in pins {
                    let digest = digest_val.as_str().context("pin hash")?;
                    ensure!(
                        Path::new(name)
                            .components()
                            .all(|c| matches!(c, std::path::Component::Normal(_))),
                        "invalid pinned file path: {name}"
                    );
                    let to = dest_dir.join(name);
                    match std::fs::symlink_metadata(&to) {
                        Ok(meta) => {
                            ensure!(
                                meta.is_file() && !meta.file_type().is_symlink(),
                                "{} already exists and is not a regular file",
                                to.display()
                            );
                            ensure!(
                                evidence::verify(None, &dest_dir, name, digest, &mut [0; 65536])?,
                                "{} already exists with different contents. Choose another folder.",
                                to.display()
                            );
                            continue;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(e.into()),
                    }
                    if let Some(parent) = to.parent() {
                        let mut missing = vec![];
                        let mut cur = parent;
                        while cur != dest_dir && !cur.exists() {
                            missing.push(cur.to_owned());
                            cur = cur.parent().context("asset parent")?;
                        }
                        for dir in missing.into_iter().rev() {
                            std::fs::create_dir(&dir)?;
                            created_dirs.push(dir);
                        }
                    }
                    let mut staged_asset =
                        staged_file(to.parent().context("asset parent")?, shared)?;
                    let src_file = src_dir.join(name);
                    if src_file.is_file() {
                        std::io::copy(&mut std::fs::File::open(&src_file)?, &mut staged_asset)?;
                    } else {
                        let mut q = tx.prepare(
                            "SELECT part,data FROM evidence WHERE digest=? ORDER BY part",
                        )?;
                        let mut rows = q.query([digest])?;
                        let mut pos = 0_i64;
                        while let Some(row) = rows.next()? {
                            ensure!(row.get::<_, i64>(0)? == pos, "archive gap for {name}");
                            staged_asset.write_all(row.get_ref(1)?.as_blob()?)?;
                            pos += 1;
                        }
                        ensure!(pos > 0, "missing pinned file {name}");
                    }
                    staged_asset.flush()?;
                    staged_asset.as_file().sync_all()?;
                    ensure!(
                        philoop_engine::batch::sha(staged_asset.path())? == digest,
                        "workspace input changed: {name}"
                    );
                    staged_asset.persist_noclobber(&to)?;
                    created_files.push((to, name.clone(), digest.to_owned()));
                }
            }
            (staged, identity)
        };

        #[cfg(test)]
        saving::after_assets()?;
        std::io::copy(&mut std::fs::File::open(&snap)?, &mut staged)?;
        staged.flush()?;
        staged.as_file().sync_all()?;
        let verified = read(staged.path(), 0)?.0;
        let stamp = philoop_engine::batch::sha(staged.path())?;
        check_target()?;
        if matches!(target, Snapshot::Existing(_)) {
            staged.persist(dest)?;
        } else {
            staged.persist_noclobber(dest)?;
        }
        Ok(Published {
            view: verified,
            stamp,
            identity,
        })
    })();
    if let Err(mut e) = sync {
        for (file, name, digest) in created_files.into_iter().rev() {
            if !(file.symlink_metadata().is_ok_and(|m| m.is_file())
                && evidence::verify(None, &dest_dir, &name, &digest, &mut [0; 65536])
                    .unwrap_or(false))
            {
                e = e.context(format!("Could not verify staged input {}", file.display()));
            } else if let Err(err) = std::fs::remove_file(&file) {
                e = e.context(format!(
                    "Cannot remove staged input {}: {err}",
                    file.display()
                ));
            }
        }
        for dir in created_dirs.into_iter().rev() {
            let _ = std::fs::remove_dir(dir);
        }
        return Err(e);
    }
    sync
}
