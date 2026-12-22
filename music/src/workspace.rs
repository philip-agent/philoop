//! Cold project operations. Compilation, input checks and auditions precede
//! a short conditional history transaction; session edits have their own writer.
pub(crate) mod admission;
mod asset_lock;
mod follow;
mod help;
pub use follow::Playback;
mod preview;
pub use preview::mix_graph;
mod layout;
mod playback;
pub(crate) mod reversal;
pub use reversal::{advance_history, edit_history};
mod revision;
#[cfg(test)]
mod saving;
use layout::import;
pub use layout::track_channels;
use playback::listen;
pub(crate) use playback::Wav;
pub use playback::{render, write_stem};
pub(crate) use revision::valid_hash;
use revision::{check_files, view};

use crate::{
    arrange::{arrange, names, object, rows},
    evidence,
    score::Score,
    store, Registry,
};
use anyhow::{bail, ensure, Context, Result};
use philoop_engine::batch::project as graph;
use rusqlite::{params, Connection, OpenFlags, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("expected nonempty {key}"))
}
fn root(path: &Path) -> Result<PathBuf> {
    Ok(std::path::absolute(path)?
        .parent()
        .context("missing parent")?
        .canonicalize()?)
}
/// Construct an editable proposal for preview or commit. Replay of recorded
/// deltas uses apply directly to retain exactly the original digits.
pub fn project_edits(score: &Value, edits: &[Value]) -> Result<Value> {
    apply_edits(score, edits)
}
/// Apply a verified proposal to complete data.
pub fn apply_edits(score: &Value, edits: &[Value]) -> Result<Value> {
    let mut next = score.clone();
    apply(&mut next, edits)?;
    preserve_numbers(score, &mut next);
    Ok(next)
}
fn apply(score: &mut Value, edits: &[Value]) -> Result<()> {
    for e in edits {
        ensure!(
            object(e)?
                .keys()
                .all(|k| matches!(k.as_str(), "path" | "value")),
            "invalid edit"
        );
        let path = e["path"]
            .as_array()
            .filter(|p| !p.is_empty() && p.iter().all(Value::is_string))
            .context("invalid edit path")?;
        // Playlist maps are optional until the first row. Materialize just
        // that collection, so the inverse removes it again on Undo. Never
        // fabricate a missing instrument, clip or event for a field edit.
        if score["playlist"].is_object() && e.get("value").is_some() {
            let kind = path[0].as_str().unwrap();
            if (path.len() == 2 || (path.len() == 3 && kind == "tracks" && path[1] == "backing"))
                && matches!(
                    kind,
                    "tracks" | "clips" | "takes" | "notes" | "instruments" | "effects"
                )
                && score.get(kind).is_none()
            {
                score[kind] = json!({});
            }
            if path.len() == 3 && kind == "playlist" {
                let map = path[1].as_str().unwrap();
                if matches!(
                    map,
                    "samplers" | "patterns" | "placements" | "markers" | "panels"
                ) && score[kind].get(map).is_none()
                {
                    score[kind][map] = json!({});
                }
            }
        }
        // Master is always there, but its row only once a field differs
        // from its default. Writing any field a track row holds makes the
        // row, and the score's checks refuse one Master cannot hold.
        if path.len() == 3
            && path[0] == "tracks"
            && path[1] == "backing"
            && e.get("value").is_some()
            && crate::score::track_field(path[2].as_str().unwrap(), score["playlist"].is_object())
            && score["tracks"].is_object()
            && score["tracks"].get("backing").is_none()
        {
            score["tracks"]["backing"] = json!({});
        }
        let mut parent = &mut *score;
        for k in &path[..path.len() - 1] {
            parent = parent
                .get_mut(k.as_str().unwrap())
                .context("missing edit parent")?;
        }
        let parent = parent.as_object_mut().context("expected object")?;
        let key = path.last().unwrap().as_str().unwrap();
        if let Some(value) = e.get("value") {
            parent.insert(key.to_string(), value.clone());
        } else {
            parent.remove(key).context("cannot remove missing key")?;
        }
    }
    Ok(())
}

// Decimal beat arithmetic integrates exact digits. A JSON Number client may
// return a different spelling of the same binary64 float. If a field will
// be omitted from history, its replacement must not reach the score. Recurse
// even into a changed span so editing one endpoint preserves the other.
fn preserve_numbers(before: &Value, after: &mut Value) {
    match (before, after) {
        (Value::Object(old), Value::Object(new)) => {
            for (key, value) in new {
                if let Some(prior) = old.get(key) {
                    preserve_numbers(prior, value);
                }
            }
        }
        (Value::Array(old), Value::Array(new)) => {
            for (prior, value) in old.iter().zip(new) {
                preserve_numbers(prior, value);
            }
        }
        (old @ Value::Number(_), new @ Value::Number(_))
            if old != new && crate::score::same(Some(old), Some(new)) =>
        {
            *new = old.clone();
        }
        _ => {}
    }
}

// Compute the same net fields as a cold transaction on just the touched
// rows. A control gesture needs only its parameter map, never module bytes.
pub(crate) fn gesture(score: &Score, edits: &[Value]) -> Result<(Vec<Value>, Vec<Value>)> {
    if edits.iter().any(crate::score::routing) {
        // A monitor can bypass or reconnect one existing patch. Derive the
        // same parking slot as the graph editor. Never trust caller-supplied
        // bypass metadata, even on a private audition.
        let e = &edits[0];
        let track = e["path"][1].as_str().context("Expected track")?;
        ensure!(
            e["path"] == json!(["tracks", track, "effects"]) && object(e)?.len() == 2,
            "Expected one insert route"
        );
        let list = crate::playlist::Playlist::read(&score.raw)?;
        let before = names(&score.raw["tracks"][track], "effects")?
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let after: Vec<String> = serde_json::from_value(e["value"].clone())?;
        let connect = after.len() > before.len();
        let (long, short) = if connect {
            (&after, &before)
        } else {
            (&before, &after)
        };
        let id = long
            .iter()
            .find(|name| !short.contains(name))
            .context("Expected a bypass or reconnection")?;
        ensure!(
            score.raw["effects"][id]["op"] == "patch"
                && (!connect
                    || list
                        .bypassed
                        .get(id)
                        .is_some_and(|(owner, _)| owner == track)),
            "Use a patch on this track"
        );
        let route = list.route_effect(track, &before, id, connect)?;
        ensure!(
            edits == route || edits == &route[..1],
            "Use the original insert slot"
        );
        let mut rows = json!({"tracks":{track:{"effects":before}}, "playlist":{}});
        if let Some(slots) = score.raw["playlist"].get("bypassed") {
            rows["playlist"]["bypassed"] = slots.clone();
        }
        return gesture_receipt(rows, &route);
    }
    let mut before = json!({});
    for e in edits {
        ensure!(
            crate::score::supported(e),
            "For edits outside the live monitor, use preview with edits, then arrange to save"
        );
        let path = &e["path"];
        let (kind, id) = (path[0].as_str().unwrap(), path[1].as_str().unwrap());
        ensure!(score.raw[kind].is_object(), "missing parent");
        if before.get(kind).is_none() {
            before[kind] = json!({});
        }
        if before[kind].get(id).is_some() {
            continue;
        }
        if let Some(row) = score.raw[kind].get(id) {
            before[kind][id] = row.clone();
        }
    }
    gesture_receipt(before, edits)
}

// A rollback log must run in reverse execution order. A receipt describes
// the resulting score, independently of the order controls were touched.
fn gesture_receipt(before: Value, edits: &[Value]) -> Result<(Vec<Value>, Vec<Value>)> {
    let mut next = before.clone();
    apply(&mut next, edits)?;
    preserve_numbers(&before, &mut next);
    Ok((difference(&before, &next), difference(&next, &before)))
}

// Log what actually changed, including implicit parents. Followers must be
// able to replay this list on the unmodified score. Preserve whole processor
// changes as a unit, but keep ordinary control edits incremental. Existing
// playlist rows are independently editable down to each hit's fields. New
// or deleted rows retain their whole identity for conflict checks.
pub fn difference(before: &Value, after: &Value) -> Vec<Value> {
    fn visit(old: &Value, new: &Value, path: &mut Vec<String>, edits: &mut Vec<Value>) {
        let keys = old
            .as_object()
            .unwrap()
            .keys()
            .chain(new.as_object().unwrap().keys())
            .collect::<BTreeSet<_>>();
        for key in keys {
            let (a, b) = (old.get(key), new.get(key));
            if crate::score::same(a, b) {
                continue;
            }
            path.push(key.clone());
            let processor = matches!(path[0].as_str(), "instruments" | "effects");
            let expand = match path.len() {
                1 => true,
                2 => {
                    !processor
                        || (old[key]["op"] == "native"
                            && new[key]["op"] == "native"
                            && old[key]["source"] == new[key]["source"])
                        || (old[key]["op"] == "pact"
                            && new[key]["op"] == "pact"
                            && old[key]["files"] == new[key]["files"])
                }
                _ if path[0] == "playlist" => true,
                3 => processor && key == "params",
                _ => false,
            };
            // The optional panel collection carries no musical identity of
            // its own. Record the first and last instruments as rows too.
            // A final deletion follows the rows to replay an omitted map
            // exactly, including in projects which distinguish it from {}.
            let panels = path.len() == 2 && path[0] == "playlist" && key == "panels";
            if panels && b.is_none() && old[key].is_object() {
                visit(&old[key], &json!({}), path, edits);
            }
            if panels && a.is_none() && new[key].as_object().is_some_and(|m| !m.is_empty()) {
                visit(&json!({}), &new[key], path, edits);
            } else if expand && old[key].is_object() && new[key].is_object() {
                visit(&old[key], &new[key], path, edits);
            } else {
                let mut e = json!({"path":path});
                if let Some(value) = b {
                    e["value"] = value.clone();
                }
                edits.push(e);
            }
            path.pop();
        }
    }
    let mut edits = vec![];
    visit(before, after, &mut vec![], &mut edits);
    edits
}
pub(crate) fn connect(path: &Path, write: bool) -> Result<Connection> {
    let mut db = admission::open(path, write)?;
    admission::verify(&db.transaction()?, 0)?;
    Ok(db)
}
fn open_database(path: &Path, write: bool) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        },
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;")?;
    Ok(db)
}
fn token(tx: &Transaction) -> Result<String> {
    let (id, seq) = store::head(tx)?;
    Ok(format!("{id}.{seq}"))
}
fn cursor(tx: &Transaction) -> Result<i64> {
    Ok(tx.query_row("SELECT cursor FROM workspace", [], |r| r.get(0))?)
}
fn read(path: &Path, shift: i64) -> Result<(Value, Value)> {
    let (view, pins, _) = read_base(path, shift)?;
    Ok((view, pins))
}
fn project_score(base: &Value, score: &Value) -> Result<Value> {
    if score == &base["score"] {
        Ok(base["project"].clone())
    } else {
        arrange(&base["project"], score)
    }
}
struct Checkpoint {
    view: Value,
    pins: Value,
    base: Value,
    history: Option<[Vec<String>; 2]>,
}

fn read_base(path: &Path, shift: i64) -> Result<(Value, Value, Value)> {
    store::retry_journal(|| read_checkpoint(path, shift, None))
}

fn read_checkpoint(path: &Path, shift: i64, actor: Option<&str>) -> Result<(Value, Value, Value)> {
    let state = read_state(path, shift, actor, None)?;
    Ok((state.view, state.pins, state.base))
}

/// Inspect the verified workspace and, for a Playlist song, the actor's
/// undo/redo stacks in one SQLite read transaction so a concurrent writer
/// cannot invalidate the history read.
pub fn inspect_history(
    path: &Path,
    actor: Option<&str>,
) -> Result<(Value, Option<[Vec<String>; 2]>)> {
    let path = path.canonicalize()?;
    let state = store::retry_journal(|| read_state(&path, 0, Some("agent"), Some(actor)))?;
    Ok((state.view, state.history))
}

fn read_state(
    path: &Path,
    shift: i64,
    actor: Option<&str>,
    history_actor: Option<Option<&str>>,
) -> Result<Checkpoint> {
    let mut db = admission::open(path, false)?;
    let tx = db.transaction()?;
    let (id, last) = store::head(&tx)?;
    let token = format!("{id}.{last}");
    let admission::Verified {
        origin: base,
        score,
        pins,
        position,
        end,
    } = admission::verify(&tx, shift)?;
    let actions = reversal::describe(&tx, &score, actor, shift)?;
    let history = match history_actor {
        Some(owner) if score.get("playlist").is_some() => {
            Some(reversal::stacks(&tx, &id, last, owner)?)
        }
        _ => None,
    };
    drop(tx);
    let root = root(path)?;
    check_files(&base["project"], &root, &pins)?;
    let p = project_score(&base, &score)?;
    let files = if score == base["score"] {
        base["files"].clone()
    } else {
        check_files(&p, &root, &pins)?
    };
    revision::check_pact(&p, &root, &files)?;
    let mut v = view(p, files)?;
    v["token"] = json!(token);
    v["schema"] = json!(store::SCHEMA);
    v["can_undo"] = json!(position > 0);
    v["can_redo"] = json!(position < end);
    reversal::availability(&mut v, actions);
    Ok(Checkpoint {
        view: v,
        pins,
        base,
        history,
    })
}
pub(crate) fn load(path: &Path) -> Result<Value> {
    let path = path.canonicalize()?;
    let (mut v, _, base) = read_base(&path, 0)?;
    import(&mut v, &root(&path)?)?;
    // A live session moves the end itself and needs the same floor.
    v["floor"] = json!(crate::length::floor(&base["project"])?);
    Ok(v)
}
fn archive(tx: &Transaction, root: &Path, files: &Value) -> Result<()> {
    for (name, hash) in object(files)? {
        let hash = hash.as_str().context("hash")?;
        let saved: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM evidence WHERE digest=?)",
            [hash],
            |r| r.get(0),
        )?;
        ensure!(
            evidence::verify((!saved).then_some(tx), root, name, hash, &mut [0; 65536])?,
            "workspace input changed: {name}"
        );
        tx.execute(
            "INSERT INTO files VALUES(?,?) ON CONFLICT(name) DO NOTHING",
            params![name, hash],
        )?;
        ensure!(
            tx.query_row("SELECT digest FROM files WHERE name=?", [name], |r| r
                .get::<_, String>(0))?
                == hash,
            "cannot replace pinned asset {name}"
        );
    }
    Ok(())
}
fn staged_file(dir: &Path, shared: bool) -> Result<NamedTempFile> {
    if shared {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            return Ok(tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o666))
                .tempfile_in(dir)?);
        }
    }
    Ok(NamedTempFile::new_in(dir)?)
}
/// Reserve the whole SQLite name, including orphaned recovery data.
/// Use link metadata so a dangling link is also an occupied destination.
pub fn vacant_workspace(path: &Path) -> Result<()> {
    graph::editable(path)?;
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match std::fs::symlink_metadata(&name) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
            Ok(_) => bail!("Workspace or recovery files already exist. Choose a new name."),
        }
    }
    Ok(())
}
/// Refuse to replace a workspace beside SQLite's recovery files. A rollback
/// journal or WAL left by another writer or a crash would otherwise apply
/// to the new file when it next opens.
fn no_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        ensure!(
            matches!(std::fs::symlink_metadata(&sidecar), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
            "Unexpected {suffix} file beside workspace destination"
        );
    }
    Ok(())
}
fn new_workspace(path: &Path, v: &Value, shared: bool) -> Result<Value> {
    vacant_workspace(path)?;
    let dir = root(path)?;
    let staged = staged_file(&dir, shared)?;
    let mut db = open_database(staged.path(), true)?;
    let tx = db.transaction()?;
    tx.execute_batch(admission::TABLES)?;
    tx.pragma_update(None, "application_id", store::APP_ID)?;
    tx.pragma_update(None, "user_version", store::VERSION)?;
    tx.execute(
        "INSERT INTO workspace VALUES(?,?,?,0)",
        params![
            uuid::Uuid::new_v4().simple().to_string(),
            v["project"].to_string(),
            v["files"].to_string(),
        ],
    )?;
    tx.execute(
        "INSERT INTO history VALUES(0,0,?)",
        [v["score"].to_string()],
    )?;
    archive(&tx, &dir, &v["files"])?;
    tx.commit()?;
    drop(db);
    vacant_workspace(path)?;
    staged.persist_noclobber(path)?;
    Ok(read(path, 0)?.0)
}

/// All immutable input names, including inactive history retained for undo.
pub fn retained_inputs(path: &Path) -> Result<Vec<String>> {
    let mut db = admission::open(path, false)?;
    let tx = db.transaction()?;
    Ok(object(&evidence::pins(&tx)?)?.keys().cloned().collect())
}

/// Hold this guard from the first visible import through publication or
/// rollback. Save As can adopt identical files, even for a different song.
/// While holding it, only *try* the song reservation (see reserve below):
/// an overwrite may already own that reservation and be waiting here.
pub fn reserve_import(path: &Path) -> Result<std::fs::File> {
    let dir = root(path)?;
    let guard = asset_lock::acquire(&dir)?;
    ensure!(root(path)? == dir, "Song folder changed. Try again.");
    Ok(guard)
}

/// Serialize SQLite writers with replacement of the database at this name.
/// Lock a stable sibling, never the inode that is about to be replaced.
/// Leave it in place: unlinking after unlock can split Unix waiters across
/// two inodes. Closing the handle (including process exit) releases the lock.
pub(crate) fn reserve(path: &Path) -> Result<std::fs::File> {
    let mut name = path.as_os_str().to_owned();
    name.push(".saving");
    if let Ok(meta) = std::fs::symlink_metadata(&name) {
        ensure!(
            meta.is_file() && meta.len() == 0,
            "Invalid song reservation file"
        );
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(3); // FILE_SHARE_READ | FILE_SHARE_WRITE, no deletion
    }
    let file = options.open(name)?;
    file.try_lock()
        .context("Song is being saved. Try again or use Save As.")?;
    Ok(file)
}

/// Save a verified snapshot of workspace `src` to `dest`, syncing any pinned
/// relative files referenced by the snapshot into `dest`'s folder.
///
/// Uses SQLite `VACUUM INTO` so an active reader/session on `src` stays open.
/// When `overwrite` is false, refuses an occupied destination. When true,
/// atomically replaces `dest`.
pub fn save_workspace(src: &Path, dest: &Path, overwrite: bool, shared: bool) -> Result<Value> {
    save_snapshot(src, dest, overwrite, shared, None).map(|(view, _)| view)
}

/// A desktop overwrite compares the complete database observed at Open or
/// the previous Save. A score digest alone cannot identify divergent history.
pub fn save_snapshot(
    src: &Path,
    dest: &Path,
    overwrite: bool,
    shared: bool,
    observed: Option<&str>,
) -> Result<(Value, String)> {
    let src = src.canonicalize()?;
    graph::editable(dest)?;
    let src_dir = root(&src)?;
    let dest_dir = root(dest)?;
    let check_destination = || -> Result<()> {
        if let Some(expected) = observed {
            ensure!(
                philoop_engine::batch::sha(dest).is_ok_and(|digest| digest == expected),
                "The saved song changed. Your working copy is intact. Use Save As."
            );
        }
        Ok(())
    };
    check_destination()?;
    let _reservation = if overwrite {
        Some(reserve(dest)?)
    } else {
        None
    };
    let check_target = || -> Result<()> {
        if !overwrite {
            return vacant_workspace(dest);
        }
        no_sidecars(dest)?;
        match std::fs::symlink_metadata(dest) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            Ok(meta) => {
                ensure!(
                    meta.is_file() && !meta.file_type().is_symlink(),
                    "Destination must be a regular workspace file"
                );
                ensure!(
                    dest.canonicalize()? != src,
                    "Destination must differ from the active working copy"
                );
            }
        }
        Ok(())
    };
    check_target()?;

    // Take a consistent point-in-time snapshot into a private temporary folder.
    let stage_dir = tempfile::tempdir()?;
    let snap = stage_dir.path().join("snapshot.phlp");
    {
        let db = store::retry_journal(|| connect(&src, false))?;
        db.execute("VACUUM INTO ?1", [snap.to_str().context("snapshot path")?])?;
    }

    // Verify the snapshot and read every pinned asset it knows about.
    // Keep the folder guard outside the closure so rollback is protected too.
    let mut assets = None;
    let mut created_files = vec![];
    let mut created_dirs: Vec<PathBuf> = vec![];
    let sync = (|| -> Result<(Value, String)> {
        let mut staged = {
            let mut snap_db = open_database(&snap, false)?;
            let tx = snap_db.transaction()?;
            admission::verify(&tx, 0)?;
            let pins = evidence::pins(&tx)?;
            let pins = object(&pins)?;
            // Keep the directory nonempty while waiting. A failed first
            // save may otherwise remove it and split Unix directory locks.
            let staged = staged_file(&dest_dir, shared)?;
            // Take the song reservation first (for overwrite), then the folder.
            // Even different song names can adopt each other's staged inputs.
            if !pins.is_empty() {
                assets = Some(asset_lock::acquire(&dest_dir)?);
                ensure!(root(dest)? == dest_dir, "Song folder changed. Try again.");
                check_target()?;
                check_destination()?;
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
            staged
        };

        #[cfg(test)]
        saving::after_assets()?;
        std::io::copy(&mut std::fs::File::open(&snap)?, &mut staged)?;
        staged.flush()?;
        staged.as_file().sync_all()?;
        let verified = read(staged.path(), 0)?.0;
        let stamp = philoop_engine::batch::sha(staged.path())?;
        if overwrite {
            no_sidecars(dest)?;
            check_destination()?;
            staged.persist(dest)?;
        } else {
            vacant_workspace(dest)?;
            staged.persist_noclobber(dest)?;
        }
        Ok((verified, stamp))
    })();
    if let Err(mut e) = sync {
        for (file, name, digest) in created_files.into_iter().rev() {
            // A non-cooperating program may have replaced our copy.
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
fn exact(v: &Value, r: &Value) -> Result<()> {
    ensure!(
        v["token"] == string(r, "expected")?,
        "stale workspace token"
    );
    Ok(())
}
fn save(
    path: &Path,
    r: &Value,
    v: &Value,
    edits: &[Value],
    new_files: &Value,
    shift: i64,
    inverse: Option<&[Value]>,
) -> Result<Value> {
    let actor = string(r, "actor")?;
    // Detect a path replacement during preflight/render, even on a
    // retained asset. Re-read through the same immutable file pins.
    check_files(&v["project"], &root(path)?, &v["files"])?;
    let _reservation = reserve(&path.canonicalize()?)?;
    let mut db = connect(path, true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(token(&tx)? == r["expected"], "stale workspace token");
    if shift == 0 && edits.is_empty() {
        let mut unchanged = v.clone();
        unchanged["changed"] = json!(false);
        unchanged["edit_token"] = Value::Null;
        return Ok(unchanged);
    }
    let (_, seq) = store::head(&tx)?;
    if shift != 0 && r["global"] != true && r.get("checked").is_none() {
        let prior = if shift < 0 { "edit" } else { "undo" };
        let own: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM changes WHERE sequence=? AND actor=? AND action=?)",
            params![seq, actor, prior],
            |row| row.get(0),
        )?;
        ensure!(own,"global {} may move another editor's work; inspect offset {shift} and pass checked, or explicitly request global:true",string(r,"op")?);
    }
    let mut pos = cursor(&tx)?;
    let gesture = if r["op"] == "edit" && r.get("gesture").is_some() {
        Some(string(r, "gesture")?)
    } else {
        None
    };
    let action = if shift == 0 {
        tx.execute("DELETE FROM history WHERE position>?", [pos])?;
        // Consecutive cold drag samples share one cursor position. Keep
        // every durable delta, token and receipt in the append-only log.
        let extend =
            if let Some(label) = gesture {
                pos>0 && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM changes c WHERE c.sequence=? AND c.action='edit'
                 AND c.actor=? AND c.gesture=? AND NOT EXISTS
                 (SELECT 1 FROM operations o WHERE o.sequence=c.sequence))",
                params![seq,actor,label], |row|row.get::<_,bool>(0))?
            } else {
                false
            };
        if extend {
            ensure!(
                tx.execute(
                    "UPDATE history SET sequence=?, score=? WHERE position=?",
                    params![seq + 1, v["score"].to_string(), pos]
                )? == 1,
                "missing gesture checkpoint"
            );
        } else {
            pos += 1;
            tx.execute(
                "INSERT INTO history VALUES(?,?,?)",
                params![pos, seq + 1, v["score"].to_string()],
            )?;
        }
        "edit"
    } else {
        pos += shift;
        if shift > 0 {
            "redo"
        } else {
            "undo"
        }
    };
    archive(&tx, &root(path)?, new_files)?;
    ensure!(
        tx.execute("UPDATE workspace SET cursor=?", [pos])? == 1,
        "workspace missing"
    );
    ensure!(
        tx.execute(
            "INSERT INTO changes VALUES(?,?,?,?,?)",
            params![
                seq + 1,
                action,
                actor,
                gesture,
                serde_json::to_string(edits)?
            ]
        )? == 1,
        "change rejected"
    );
    let (id, _) = store::head(&tx)?;
    let mut result = v.clone();
    if let Some(inverse) = inverse {
        reversal::record(&tx, seq + 1, inverse)?;
        if r["op"] == "revert" && v["score"].get("playlist").is_some() {
            reversal::link(&tx, seq + 1, string(r, "target")?)?;
        }
        result["reversible"] = json!(true);
    }
    result["token"] = json!(format!("{id}.{}", seq + 1));
    result["edit_token"] = result["token"].clone();
    result["changed"] = json!(true);
    result["schema"] = json!(store::SCHEMA);
    result["can_undo"] = json!(pos > 0);
    result["can_redo"] = json!(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM history WHERE position>?)",
        [pos],
        |row| row.get::<_, bool>(0)
    )?);
    let actions = reversal::describe(&tx, &result["score"], Some(actor), 0)?;
    reversal::availability(&mut result, actions);
    tx.commit()?;
    Ok(result)
}

fn change(path: &Path, r: &Value, registry: Registry, op: &str) -> Result<Value> {
    let reversing = matches!(op, "preview_revert" | "revert");
    if op == "revert" {
        ensure!(
            valid_hash(&r["checked"]),
            "{op} requires checked from preview"
        );
    }
    let shift = match op {
        "undo" => -1,
        "redo" => 1,
        _ => 0,
    };
    if shift != 0 {
        ensure!(
            r.get("target").is_none(),
            "global {op} does not accept target; use preview_revert and revert for a receipt"
        );
        ensure!(
            r.get("global").is_none_or(|value| value == true),
            "global {op} requires global:true if supplied"
        );
    } else if !reversing {
        ensure!(
            r.get("target").is_none(),
            "unexpected target; use preview_revert and revert for a receipt"
        );
    }
    let (mut v, mut pins, base) = read_checkpoint(path, shift, r["actor"].as_str())?;
    exact(&v, r)?;
    let mut detached = Vec::new();
    let mut edits = vec![];
    let mut inverse = None;
    let mut added = json!({});
    let dir = root(path)?;
    if shift == 0 {
        if reversing {
            ensure!(
                object(r)?.keys().all(|k| matches!(
                    k.as_str(),
                    "op" | "expected" | "target" | "actor" | "checked" | "playable" | "gesture"
                )),
                "revert accepts only a receipt, not extra edits"
            );
            edits = reversal::load(path, r, &v["score"])?;
        }
        if let Some(list) = r.get("edits") {
            edits.extend_from_slice(list.as_array().context("edits must be a list")?);
        }
        ensure!(!edits.is_empty(), "missing edits");
        let raw = if reversing {
            let mut original = v["score"].clone();
            apply(&mut original, &edits)?;
            original
        } else {
            apply_edits(&v["score"], &edits)?
        };
        ensure!(
            reversing || v["score"].get("playlist").is_none() || raw.get("playlist").is_some(),
            "Keep the Playlist. Remove individual clips or tracks instead."
        );
        // A bypassed patch can still be compiled before accepting its source.
        if raw.get("playlist").is_some() {
            let mut connected = BTreeSet::new();
            for (_, track) in rows(&raw, "tracks")? {
                connected.extend(names(track, "effects")?);
            }
            for (id, spec) in rows(&raw, "effects")? {
                if spec["op"] == "patch"
                    && !connected.contains(id.as_str())
                    && *spec != v["score"]["effects"][id]
                {
                    detached.push(id.clone());
                }
            }
        }
        let p = project_score(&base, &raw)?;
        for (name, hash) in rows(r, "files")? {
            ensure!(
                valid_hash(hash) && graph::files(&p).contains(name.as_str()),
                "invalid or unused asset pin"
            );
            if let Some(old) = pins.get(name) {
                ensure!(old == hash, "cannot replace pinned asset {name}");
            } else {
                pins[name] = hash.clone();
            }
            // A historical pin may have no retained evidence. Only
            // archive reintroduced bytes when this writer supplies their pin.
            if v["files"].get(name).is_none() {
                added[name] = hash.clone();
            }
        }
        let files = check_files(&p, &dir, &pins)?;
        revision::check_pact(&p, &dir, &files)?;
        if !reversing {
            revision::check_pact_edits(&v["score"], &raw, &dir, &files)?;
        }
        let mut next = view(p, files)?;
        edits = difference(&v["score"], &next["score"]);
        if reversing || raw.get("playlist").is_some() || reversal::controls(&edits, &raw) {
            inverse = Some(difference(&next["score"], &v["score"]));
        }
        for k in ["token", "schema", "can_undo", "can_redo"] {
            next[k] = v[k].clone();
        }
        if !edits.is_empty() {
            v = next;
        }
    } else {
        let (prior, _) = read(path, 0)?;
        exact(&prior, r)?;
        edits = difference(&prior["score"], &v["score"]);
    }
    if let Some(checked) = r.get("checked") {
        ensure!(checked == &v["digest"], "checked proposal changed");
    }
    let audition = op == "revert" || r["playable"] == true;
    let prepare = r["prepare"] == true;
    let score = layout::checked(&v, &dir)?;
    for id in detached {
        crate::audio::patch(&score.raw["effects"][&id], &score)
            .with_context(|| format!("effect {id}"))?;
    }
    if prepare && !audition {
        playback::prepare(&score, &dir, registry.clone())?;
    }
    drop(score);
    if op == "preview_revert" {
        v["target"] = r["target"].clone();
        return Ok(v);
    }
    if audition {
        listen(
            path,
            &v,
            registry,
            v["frames"].as_u64().context("frames")?,
            |_, _| Ok(()),
        )?;
    }
    save(path, r, &v, &edits, &added, shift, inverse.as_deref())
}
/// JSON API shared by the headless agent command and Rust hosts.
pub fn project(path: &Path, request: Value) -> Result<Value> {
    project_with_registry(path, request, Registry::default())
}

pub fn project_with_registry(path: &Path, r: Value, registry: Registry) -> Result<Value> {
    let op = string(&r, "op")?;
    if let Some(out) = r["out"].as_str() {
        graph::editable(Path::new(out))?;
    }
    let out = || string(&r, "out").map(Path::new);
    let shared = r
        .get("shared")
        .map_or(Ok(false), |s| s.as_bool().context("shared flag"))?;
    match op {
        "describe" => {
            return Ok(
                json!({"workspace_schema":store::SCHEMA,"graph_format":"philoop.graph/1","operations":[
                    "create","inspect","listen","route","changes","recover","edit","undo","redo","preview_revert","revert",
                    "export","span","beat_frame","arrange","calibrate","passes","punch","import_notes","note_events","read_midi","import_midi","export_midi","capture","performance_project","monitor_project","backing_slices","compare_phrases","analyze","analyze_wav","compare_wav","apply_edits","retime","preview","render","prepare_mix","mix_graph","mix_route","mix_sync","play_graph","token"],
                    "receipt":["preview_revert","revert"],
                    "transport":{"jump":["play","seek"],"requires":["epoch"],"start":"at once, like a DAW: effects start fresh and instruments strike the notes that sound there","jump_history":"a playing mix rings on, as at the loop point"},
                    "commands":help::commands(),
                    "bank":{"max_stereo_pairs":128,"includes_backing":true,"order":"sorted track IDs","frames_per_block":1024},
                    "tools":{"read_midi":["rate"],"import_midi":["rate","instrument"],"note_events":["score","rate","frames","instrument"],"calibrate":["reference","recorded","windows","max_lag"],"passes":["report","take","region"],"punch":["report","take","region","visit"],"preview":["expected","region","targets"],"compare_phrases":["clips","target","match"],"capture":["plan"],"prepare_mix":["expected","out"]},
                    "score_example":{"tracks":{"lead":{"instruments":["loop"]}},"instruments":{"loop":{"op":"sample","files":{"audio":"loop.wav"},"params":{"gain":1}}}},
                    "cas":"expected","edit":{"path":["instruments","loop","params","gain"],"value":0.5},"manual_block":128}),
            )
        }
        "calibrate"
        | "passes"
        | "punch"
        | "import_notes"
        | "note_events"
        | "read_midi"
        | "import_midi"
        | "export_midi"
        | "capture"
        | "performance_project"
        | "monitor_project"
        | "backing_slices"
        | "compare_phrases"
        | "analyze"
        | "analyze_wav"
        | "compare_wav" => return crate::tools::tool(op, path, &r),
        "apply_edits" => return apply_edits(&r["score"], r["edits"].as_array().context("edits")?),
        "retime" => {
            return crate::time::Clock::new(
                r["rate"].as_u64().context("rate")?.try_into()?,
                r["frames"].as_u64().context("frames")?,
                &r["score"],
            )?
            .retime(
                &r["score"],
                &r["interval"],
                serde_json::from_value(r["new_span"].clone())?,
            )
        }
        "preview" | "render" | "prepare_mix" | "play_graph" | "mix_route" | "mix_sync" => {
            return preview::request(path, &r, registry)
        }
        "mix_graph" => return mix_graph(&r["controls"]),
        "token" => return history_request(&path.canonicalize()?, &r),
        "route" => {
            let clock = crate::time::Clock::new(
                r["rate"].as_u64().context("rate")?.try_into()?,
                r["frames"].as_u64().context("frames")?,
                &r["score"],
            )?;
            let visits = r["visits"]
                .as_array()
                .filter(|l| (1..=65536).contains(&l.len()))
                .context("visit count")?;
            return Ok(json!(visits
                .iter()
                .map(|x| clock.span(&r["score"], x))
                .collect::<Result<Vec<_>>>()?));
        }
        "span" => {
            return Ok(json!(crate::span(
                &r["score"],
                r["rate"].as_u64().context("rate")?.try_into()?,
                r["frames"].as_u64().context("frames")?,
                &r["interval"]
            )?))
        }
        "beat_frame" => {
            return Ok(json!(crate::beat_frame(
                &r["score"],
                r["rate"].as_u64().context("rate")?.try_into()?,
                &r["beat"]
            )?))
        }
        "arrange" => {
            ensure!(
                r["project"]["metadata"].get("philoop").is_none(),
                "open the sealed revision first"
            );
            return arrange(&r["project"], &r["score"]);
        }
        "create" => {
            // The song grows and shrinks with its content. There is no length to set.
            ensure!(
                r.get("frames").is_none(),
                "A song has no fixed length. It ends after its last note or clip."
            );
            // Without a project the song starts from one frame of silence.
            let p = if r.get("project").is_some() && r.get("score") == Some(&Value::Null) {
                let base = r["project"].clone();
                ensure!(
                    base["metadata"].get("philoop").is_none(),
                    "open the sealed revision first"
                );
                ensure!(
                    base["metadata"].get("arrangement").is_none(),
                    "project already has an arrangement"
                );
                crate::arrange::validate(&base)?;
                base
            } else {
                let base = r.get("project").cloned().unwrap_or_else(|| {
                    json!({
                        "format":"philoop.graph/1","rate":r.get("rate").unwrap_or(&json!(48000)),
                        "frames":1,"output":"silence",
                        "nodes":{"silence":{"op":"patch","graph":{
                            "nodes":{"zero":{"op":"control","value":0}},
                            "outputs":["zero","zero"]
                        }}}
                    })
                });
                ensure!(
                    base["metadata"].get("philoop").is_none(),
                    "open the sealed revision first"
                );
                let mut score = r
                    .get("score")
                    .or_else(|| base["metadata"]["arrangement"].get("score"))
                    .cloned()
                    .unwrap_or(json!({}));
                if object(&score)?.is_empty() {
                    score = json!({"tracks":{},"instruments":{},"effects":{},"notes":{},"regions":{},"takes":{},"clips":{}});
                }
                arrange(&base, &score)?
            };
            let dir = root(path)?;
            let files = check_files(&p, &dir, &r["files"])?;
            revision::check_pact(&p, &dir, &files)?;
            let v = view(p, files)?;
            layout::checked(&v, &dir)?;
            if r["playable"] == true {
                listen(
                    path,
                    &v,
                    registry,
                    v["frames"].as_u64().context("frames")?,
                    |_, _| Ok(()),
                )?;
            }
            return new_workspace(path, &v, shared);
        }
        _ => {}
    }
    let path = path.canonicalize()?;
    // Playlist undo always appends a checked inverse. Resolve the receipt
    // again under the expected head.
    if matches!(op, "undo" | "redo") {
        let (current, _) = read(&path, 0)?;
        exact(&current, &r)?;
        if current["score"].get("playlist").is_some() {
            ensure!(
                r.get("global").is_none() && r.get("target").is_none(),
                "Use revert for a specific receipt"
            );
            let history = edit_history(&path, string(&r, "expected")?, Some(string(&r, "actor")?))?;
            let target = history[usize::from(op == "redo")]
                .last()
                .with_context(|| format!("Nothing to {op}"))?;
            let mut request = r.clone();
            request["op"] = json!("revert");
            request["target"] = json!(target);
            let mut result = change(&path, &request, registry, "revert")?;
            result["target"] = json!(target);
            return Ok(result);
        }
    }
    if matches!(op, "edit" | "undo" | "redo" | "preview_revert" | "revert") {
        return change(&path, &r, registry, op);
    }
    if matches!(op, "changes" | "recover") {
        return history_request(&path, &r);
    }
    ensure!(
        r.get("offset").is_none(),
        "revision offset inspection is not supported"
    );
    let (v, _, _) = read_checkpoint(&path, 0, r["actor"].as_str())?;
    if op == "inspect" && r.get("expected").is_none() {
        return Ok(v);
    }
    exact(&v, &r)?;
    match op {
        "inspect" => Ok(v),
        "listen" => {
            let start = r["start"].as_u64().context("start")?;
            let stop = r["stop"].as_u64().context("stop")?;
            ensure!(
                start < stop && stop - start <= 1_000_000,
                "listen requires 1..1000000 frames"
            );
            let audio = render(&path, string(&r, "expected")?, start, stop, registry)?;
            Ok(json!({"token":v["token"],"rate":v["rate"],"start":start,"stop":stop,"audio":audio}))
        }
        // The whole song or a range keeps, cuts or wraps its tail.
        "export" => playback::export(
            &path,
            &v,
            out()?,
            registry,
            None,
            preview::range(&v, &r)?,
            crate::length::Tail::parse(r.get("tail"))?,
        ),
        _ => bail!("unknown operation {op}"),
    }
}

fn history_request(path: &Path, r: &Value) -> Result<Value> {
    let mut db = connect(path, false)?;
    let tx = db.transaction()?;
    let (id, last) = store::head(&tx)?;
    let token = format!("{id}.{last}");
    if r["op"] == "token" {
        return Ok(json!({"token":token}));
    }
    if r["op"] == "changes" {
        let since = string(r, "since")?
            .strip_prefix(&format!("{id}."))
            .context("different workspace")?
            .parse::<u64>()?;
        ensure!(since <= last, "future token");
        let mut stmt=tx.prepare("SELECT sequence,action,actor,gesture,edits FROM changes WHERE sequence>? ORDER BY sequence LIMIT 100")?;
        let mut rows = stmt.query([since])?;
        let mut changes = vec![];
        let mut position = since;
        while let Some(row) = rows.next()? {
            position += 1;
            ensure!(row.get::<_, u64>(0)? == position, "history gap");
            let edits: Value = serde_json::from_str(&row.get::<_, String>(4)?)?;
            changes.push(json!({"sequence":position,"action":row.get::<_,String>(1)?,"actor":row.get::<_,String>(2)?,"gesture":row.get::<_,Option<String>>(3)?,"edits":edits}));
        }
        ensure!(position == last || changes.len() == 100, "missing history");
        return Ok(json!({"token":token,"next":format!("{id}.{position}"),"changes":changes}));
    }
    ensure!(r["expected"] == token, "stale workspace token");
    let name = string(r, "name")?;
    let dest = Path::new(string(r, "out")?);
    vacant_workspace(dest)?;
    let digest: String = tx.query_row("SELECT digest FROM files WHERE name=?", [name], |row| {
        row.get(0)
    })?;
    let mut file = NamedTempFile::new_in(root(dest)?)?;
    let mut query = tx.prepare("SELECT part,data FROM evidence WHERE digest=? ORDER BY part")?;
    let mut rows = query.query([&digest])?;
    let mut pos = 0;
    while let Some(row) = rows.next()? {
        ensure!(row.get::<_, i64>(0)? == pos, "archive gap");
        file.write_all(row.get_ref(1)?.as_blob()?)?;
        pos += 1;
    }
    file.flush()?;
    ensure!(
        pos > 0 && philoop_engine::batch::sha(file.path())? == digest,
        "missing or corrupt archive"
    );
    vacant_workspace(dest)?;
    file.persist_noclobber(dest)?;
    Ok(json!({"sha256":digest,"token":token}))
}
