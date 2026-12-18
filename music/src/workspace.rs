//! Cold project operations. Compilation, input checks and auditions precede
//! a short conditional history transaction; session edits have their own writer.
pub(crate) mod admission;
mod alternatives;
pub use alternatives::{link_take, pair_takes, show_workspace, take_base, take_links};
pub(crate) use alternatives::{protected, read_links};
mod follow;
mod help;
pub use follow::Playback;
mod handoff;
mod preview;
mod prints;
pub use handoff::{diff, export_session, open_session};
pub use preview::mix_graph;
pub use prints::{graph_drafts, save_graph_draft};
mod layout;
mod playback;
pub(crate) mod reversal;
pub use reversal::{advance_history, edit_history};
mod revision;
use layout::import;
pub use layout::insert_channels;
use playback::{bundle, listen};
pub use playback::{render, write_stem};
pub(crate) use revision::valid_hash;
use revision::{check_files, publish, revision, view};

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
    collections::{BTreeMap, BTreeSet},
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
    edited(score, edits, false)
}
/// Apply a verified proposal to complete data, including typed processor fields.
pub fn apply_edits(score: &Value, edits: &[Value]) -> Result<Value> {
    edited(score, edits, true)
}
fn edited(score: &Value, edits: &[Value], complete: bool) -> Result<Value> {
    let mut next = score.clone();
    apply(&mut next, edits)?;
    if complete {
        crate::program::normalize_score(&mut next)?;
    }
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
        // fabricate a missing instrument, placement or event for a field edit.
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
                    "patterns" | "panels" | "placements" | "samplers" | "markers" | "renders"
                ) && score[kind].get(map).is_none()
                {
                    score[kind][map] = json!({});
                }
            }
        }
        if path.len() == 3
            && path[0] == "tracks"
            && path[1] == "backing"
            && e.get("value").is_some()
            && crate::score::supported(e)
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
        ensure!(
            !list.renders.contains_key(track),
            "Restore live playback first"
        );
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
        if matches!(kind, "instruments" | "effects") {
            let node = &score.raw[kind][id];
            ensure!(
                crate::score::live_parameters(kind, node),
                "Live controls require a processor or stock instrument with params. Use preview with edits."
            );
            before[kind][id] = json!({"op":node["op"],"params":node["params"]});
        } else if let Some(row) = score.raw[kind].get(id) {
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
                        || (matches!(old[key]["op"].as_str(), Some("native" | "stock"))
                            && old[key]["op"] == new[key]["op"]
                            && old[key]["source"] == new[key]["source"])
                        || (old[key]["op"] == "processor"
                            && old[key]["identity"] == new[key]["identity"])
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
    admission::verify(path, &db.transaction()?, 0, None)?;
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
fn read_base(path: &Path, shift: i64) -> Result<(Value, Value, Value)> {
    store::retry_journal(|| read_checkpoint(path, shift, None))
}

fn read_checkpoint(path: &Path, shift: i64, actor: Option<&str>) -> Result<(Value, Value, Value)> {
    let mut db = admission::open(path, false)?;
    let tx = db.transaction()?;
    let token = token(&tx)?;
    let admission::Verified {
        origin: base,
        score,
        pins,
        position,
        end,
    } = admission::verify(path, &tx, shift, None)?;
    let actions = reversal::describe(&tx, &score, actor, shift)?;
    drop(tx);
    let root = root(path)?;
    check_files(&base["project"], &root, &pins)?;
    let id = &base["id"];
    let p = project_score(&base, &score)?;
    let files = if score == base["score"] {
        base["files"].clone()
    } else {
        check_files(&p, &root, &pins)?
    };
    let mut v = view(p, files)?;
    v["origin"] = json!(id);
    v["token"] = json!(token);
    v["schema"] = json!(store::SCHEMA);
    v["can_undo"] = json!(position > 0);
    v["can_redo"] = json!(position < end);
    v["can_inspect_previous"] = json!(position > 0);
    v["can_inspect_next"] = json!(position < end);
    reversal::availability(&mut v, actions);
    Ok((v, pins, base))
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
fn create(path: &Path, origin: &Path, v: &Value, shared: bool) -> Result<Value> {
    vacant_workspace(path)?;
    let dir = root(path)?;
    ensure!(
        dir == root(origin)?,
        "workspace and revision must be siblings"
    );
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
            origin
                .file_name()
                .and_then(|v| v.to_str())
                .context("revision name")?,
            string(v, "id")?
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
fn new_workspace(path: &Path, v: &Value, parent: &Value, shared: bool) -> Result<Value> {
    vacant_workspace(path)?;
    let origin = root(path)?.join(format!("{}.json", uuid::Uuid::new_v4().simple()));
    let verified = revision::publish_access(&origin, v, parent, &json!({}), shared)?;
    create(path, &origin, &verified, shared)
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
    let mut db = connect(path, true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(token(&tx)? == r["expected"], "stale workspace token");
    ensure!(
        !protected(&tx)? || (actor == "musician" && r["approved_comp"] == true),
        "Main is protected. Edit a take and compare it on main."
    );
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
    result["can_inspect_previous"] = result["can_undo"].clone();
    result["can_inspect_next"] = result["can_redo"].clone();
    let actions = reversal::describe(&tx, &result["score"], Some(actor), 0)?;
    reversal::availability(&mut result, actions);
    tx.commit()?;
    Ok(result)
}

fn change(
    path: &Path,
    r: &Value,
    registry: Registry,
    op: &str,
    prints: Option<&Value>,
) -> Result<Value> {
    let reversing = matches!(op, "preview_revert" | "revert");
    let adoption = matches!(op, "check" | "adopt" | "adopt_direct");
    if matches!(op, "adopt" | "revert") {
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
    let mut admissions = vec![];
    let mut detached = Vec::new();
    let mut candidates;
    let mut edits = vec![];
    let mut inverse = None;
    let mut added = json!({});
    let dir = root(path)?;
    if shift == 0 {
        let mut built = BTreeMap::new();
        if reversing {
            ensure!(
                object(r)?.keys().all(|k| matches!(
                    k.as_str(),
                    "op" | "expected"
                        | "target"
                        | "actor"
                        | "checked"
                        | "authorized"
                        | "playable"
                        | "gesture"
                        | "approved_comp"
                )),
                "revert accepts only a receipt, not extra edits"
            );
            edits = reversal::load(path, r, &v["score"])?;
        }
        if adoption {
            candidates = match r.get("candidates") {
                Some(c) => c.as_array().context("expected candidates")?.clone(),
                None => vec![r["candidate"].clone()],
            };
            ensure!(!candidates.is_empty(), "missing candidate");
            for c in &mut candidates {
                exact(&v, c)?;
                crate::program::normalize_candidate(c)?;
                let kind = string(c, "kind")?;
                let id = string(c, "id")?;
                crate::program::previous(&v, c, kind, id)?;
                ensure!(
                    matches!(kind, "instruments" | "effects")
                        && c["node"]["op"] == "processor"
                        && c["base"] == v["digest"]
                        && built.insert((kind, id), &c["node"]).is_none(),
                    "invalid candidate or changed base"
                );
                edits.push(json!({"path":[kind,id],"value":c["node"]}));
            }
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
        if !reversing {
            let prior = &v["score"]["playlist"]["recipes"];
            let next = &raw["playlist"]["recipes"];
            for (id, recipe) in rows(&v["score"]["playlist"], "recipes")? {
                ensure!(
                    next[id] == *recipe && v["score"]["takes"][id] == raw["takes"][id],
                    "Keep the original print {id}. Edit a draft and render a new track."
                );
            }
            for (id, recipe) in rows(&raw["playlist"], "recipes")? {
                if prior.get(id).is_none() {
                    ensure!(
                        prints.is_some_and(|checked| checked[id] == *recipe),
                        "Add recipes only by rendering or adopting the complete print"
                    );
                }
            }
        }
        for ((kind, id), n) in &built {
            // Unassigned candidates do not enter the song render, but still
            // require explicit authorization and valid module initialization.
            crate::program::verify(n, kind)?;
            registry.check(n)?;
            admissions.push(*n);
            ensure!(&raw[*kind][*id] == *n, "edits replaced candidate");
        }
        for kind in ["instruments", "effects"] {
            for (id, n) in rows(&raw, kind)? {
                if !reversing && n["op"] == "processor" && !built.contains_key(&(kind, id.as_str()))
                {
                    let old = &v["score"][kind][id];
                    ensure!(
                        old["identity"] == n["identity"]
                            && old["voices"] == n["voices"]
                            && old["release"] == n["release"],
                        "use build/adopt for a new processor"
                    );
                }
            }
        }
        ensure!(
            reversing || v["score"].get("playlist").is_none() || raw.get("playlist").is_some(),
            "Keep the Playlist. Remove individual placements or patterns instead."
        );
        // A rendered track plays a WAV. Its original instruments and effects
        // are disconnected and cannot be checked by auditioning that WAV.
        // A bypassed patch can still be compiled before accepting its source.
        if let Some(list) = raw.get("playlist") {
            for (track, render) in rows(list, "renders")? {
                let old = &v["score"]["playlist"]["renders"][track];
                for kind in ["instruments", "effects", "samplers"] {
                    ensure!(
                        old.is_null() || old[kind] == render[kind],
                        "Restore live playback on {track} before changing its routing"
                    );
                    if kind != "samplers" {
                        for id in names(render, kind)? {
                            ensure!(
                                raw[kind][id] == v["score"][kind][id],
                                "Restore live playback on {track} before editing {kind}/{id}"
                            );
                        }
                    }
                }
            }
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
        let mut next = view(p, files)?;
        edits = difference(&v["score"], &next["score"]);
        if adoption
            || reversing
            || raw.get("playlist").is_some()
            || reversal::controls(&edits, &raw)
        {
            inverse = Some(difference(&next["score"], &v["score"]));
        }
        for k in ["token", "schema", "origin", "can_undo", "can_redo"] {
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
    if op == "revert" {
        for kind in ["instruments", "effects"] {
            for (_, node) in rows(&v["score"], kind)? {
                if node["op"] == "processor" {
                    registry.check(node)?;
                    admissions.push(node);
                }
            }
        }
    }
    for node in admissions {
        crate::program::restore(node)?;
    }
    let audition = adoption || op == "revert" || r["playable"] == true;
    let prepare = r["prepare"] == true;
    let score = layout::checked(&v, &dir, (audition || prepare).then_some(&registry))?;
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
    if op == "check" {
        return Ok(v);
    }
    save(path, r, &v, &edits, &added, shift, inverse.as_deref())
}
/// JSON API shared by the headless agent command and Rust hosts.
pub fn project(path: &Path, request: Value) -> Result<Value> {
    project_with_registry(path, request, Registry::default())
}
pub fn project_with_registry(path: &Path, r: Value, registry: Registry) -> Result<Value> {
    ensure!(
        r.get("approved_comp").is_none(),
        "Approval belongs to the workstation"
    );
    project_inner(path, r, registry, None)
}

/// The host supplies the exact receipts from its render or verified linked
/// score separately. A serialized authoring request cannot authorize itself.
pub fn project_with_prints(
    path: &Path,
    r: Value,
    registry: Registry,
    receipts: &Value,
) -> Result<Value> {
    project_inner(path, r, registry, Some(receipts))
}

fn project_inner(
    path: &Path,
    r: Value,
    mut registry: Registry,
    prints: Option<&Value>,
) -> Result<Value> {
    let op = string(&r, "op")?;
    for id in names(&r, "authorized")? {
        registry.authorize(id);
    }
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
                json!({"workspace_schema":store::SCHEMA,"graph_format":"philoop.graph/1","revision_format":"philoop.revision/1","operations":[
                    "create","inspect","verify","verify_json","inspect_json","checkout","fork","publish",
                    "bundle","listen","route","changes","recover","edit","undo","redo","source","draft",
                    "digest","build","check","adopt","adopt_direct","preview_revert","revert",
                    "export","span","beat_frame","arrange","calibrate","passes","punch","import_notes","note_events","read_midi","import_midi","export_midi","capture","performance_project","monitor_project","backing_slices","compare_phrases","analyze","analyze_wav","compare_wav","save_revision","branch","diff","export_session","open_session","apply_edits","retime","preview","render","prepare_mix","mix_graph","mix_route","mix_sync","play_graph","historical","token"],
                    "processor":{"languages":["c","cpp","rust","faust","cmajor","python"],
                        "abi":1,"typed_python":"PHILOOP_PYTHON_COMPILER","approval":"authorized_digest",
                        "review":["draft","build","check","adopt"],"receipt":["preview_revert","revert"]},
                    "starter":{"op":"native","version":crate::starter::VERSION,
                        "voices":["Keys","Pad","Bass","Pluck"],"delay":"frames",
                        "sha256":&*crate::starter::DIGEST},
                    "transport":{"context":["play","seek"],"requires":["epoch","version"],"history":"refresh at discontinuity"},
                    "modes":["--session","--follow","--pcm"],
                    "commands":help::commands(),
                    "bank":{"max_stereo_pairs":128,"includes_backing":true,"order":"sorted track IDs","frames_per_block":1024},
                    "tools":{"read_midi":["rate"],"import_midi":["rate","instrument"],"note_events":["score","rate","frames","instrument"],"calibrate":["reference","recorded","windows","max_lag"],"passes":["report","take","region"],"punch":["report","take","region","visit"],"preview":["expected","region","targets"],"compare_phrases":["clips","target","match"],"capture":["plan"],"prepare_mix":["expected","out"],"historical":["expected"]},
                    "score_example":{"tracks":{"lead":{"instruments":["bell"]}},"instruments":{"bell":{"op":"stock"}},"notes":{"n":{"instrument":"bell","span":[0,1024],"pitch":60,"velocity":90}}},
                    "cas":"expected","edit":{"path":["notes","id","pitch"],"value":64},"manual_block":128}),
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
        "save_revision" | "branch" => return handoff::save(path, &r, shared),
        "export_session" => {
            return handoff::export_access(
                r["revisions"].as_array().context("revisions")?,
                path,
                shared,
            )
        }
        "open_session" => return Ok(json!(open_session(path)?)),
        "diff" => {
            return Ok(diff(
                &revision(&path.canonicalize()?, Some(&r["expected"]), false)?,
                &revision(
                    &Path::new(string(&r, "other")?).canonicalize()?,
                    Some(&r["other_id"]),
                    false,
                )?,
            ))
        }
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
        "historical" | "token" => return history_request(&path.canonicalize()?, &r),
        "digest" => return crate::program::source_digest(&r),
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
            let mut score = r["score"].clone();
            crate::program::normalize_score(&mut score)?;
            return arrange(&crate::program::editable_graph(&r["project"])?, &score);
        }
        "inspect_json" | "verify" => {
            let path = &path.canonicalize()?;
            return revision(path, r.get("expected"), op == "inspect_json");
        }
        "verify_json" | "checkout" => {
            let path = &path.canonicalize()?;
            let mut v = revision(path, None, true)?;
            let dir = root(path)?;
            if v["id"].is_string() {
                ensure!(r["expected"] == v["id"], "unexpected revision id");
                check_files(&v["project"], &dir, &v["files"])?;
                if op == "verify_json" {
                    return Ok(v);
                }
                return create(out()?, path, &v, shared);
            }
            ensure!(v["digest"] == r["expected"], "draft changed");
            if op == "verify_json" {
                let mut pins = json!({});
                for name in graph::files(&v["project"]) {
                    let file = dir.join(name).canonicalize()?;
                    ensure!(
                        file.starts_with(&dir) && file.is_file(),
                        "input escapes project"
                    );
                    pins[name] = json!(philoop_engine::batch::sha(&file)?);
                }
                v["files"] = check_files(&v["project"], &dir, &pins)?;
                return Ok(v);
            }
            ensure!(root(out()?)? == dir, "checkout must be a sibling");
            v["files"] = check_files(&v["project"], &dir, &r["files"])?;
            return new_workspace(out()?, &v, &Value::Null, shared);
        }
        "create" => {
            // The song grows and shrinks with its content. There is no length to set.
            ensure!(
                r.get("frames").is_none(),
                "A song has no fixed length. It ends after its last note or clip."
            );
            // Without a project the song starts from one frame of silence.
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
            let mut score = r
                .get("score")
                .or_else(|| base["metadata"]["arrangement"].get("score"))
                .cloned()
                .unwrap_or(json!({}));
            if object(&score)?.is_empty() {
                score = json!({"tracks":{},"instruments":{},"effects":{},"notes":{},"regions":{},"takes":{},"clips":{}});
            }
            crate::program::normalize_score(&mut score)?;
            let p = arrange(&crate::program::editable_graph(&base)?, &score)?;
            let dir = root(path)?;
            let files = check_files(&p, &dir, &r["files"])?;
            let v = view(p, files)?;
            layout::checked(&v, &dir, (r["playable"] == true).then_some(&registry))?;
            if r["playable"] == true {
                listen(
                    path,
                    &v,
                    registry,
                    v["frames"].as_u64().context("frames")?,
                    |_, _| Ok(()),
                )?;
            }
            return new_workspace(path, &v, &Value::Null, shared);
        }
        _ => {}
    }
    let path = path.canonicalize()?;
    // Playlist undo always appends a checked inverse. The global cursor
    // remains available for reading historical checkpoints and for scores
    // without a Playlist. Resolve the receipt again under the expected head.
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
            let mut result = change(&path, &request, registry, "revert", prints)?;
            result["target"] = json!(target);
            return Ok(result);
        }
    }
    if matches!(
        op,
        "edit" | "undo" | "redo" | "adopt" | "adopt_direct" | "check" | "preview_revert" | "revert"
    ) {
        return change(&path, &r, registry, op, prints);
    }
    if matches!(op, "changes" | "recover") {
        return history_request(&path, &r);
    }
    if let Some(value) = r.get("offset") {
        ensure!(
            matches!(op, "inspect" | "source"),
            "offset is only supported on inspect and source"
        );
        let offset = value
            .as_i64()
            .filter(|v| (-1..=1).contains(v))
            .context("expected offset -1, 0 or 1")?;
        let (mut v, _, _) = read_checkpoint(&path, offset, r["actor"].as_str())?;
        exact(&v, &r)?;
        v["offset"] = json!(offset);
        if op == "source" {
            return crate::program::source(&v, &r, &root(&path)?);
        }
        return Ok(v);
    }
    let (v, _, _) = read_checkpoint(&path, 0, r["actor"].as_str())?;
    if op == "inspect" && r.get("expected").is_none() {
        return Ok(v);
    }
    exact(&v, &r)?;
    match op {
        "inspect" => Ok(v),
        "source" => crate::program::source(&v, &r, &root(&path)?),
        "draft" => crate::program::draft(&v, &r),
        "build" => crate::program::build(&v, &r),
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
        "bundle" => bundle(&path, &v, out()?, registry),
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
        "publish" | "fork" => {
            ensure!(
                root(out()?)? == root(&path)?,
                "destination must be a sibling"
            );
            if op == "fork" {
                new_workspace(out()?, &v, &v["origin"], shared)
            } else {
                revision::publish_access(
                    out()?,
                    &v,
                    &v["origin"],
                    r.get("decision").unwrap_or(&json!({})),
                    shared,
                )
            }
        }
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
    if r["op"] == "historical" {
        let wanted = string(r, "expected")?
            .strip_prefix(&format!("{id}."))
            .context("different workspace")?
            .parse::<u64>()?;
        ensure!(wanted <= last, "future token");
        let admission::Verified {
            origin: base,
            score,
            ..
        } = admission::verify(path, &tx, 0, Some(wanted))?;
        let dir = root(path)?;
        check_files(&base["project"], &dir, &base["files"])?;
        let p = project_score(&base, &score)?;
        let files = check_files(&p, &dir, &evidence::pins(&tx)?)?;
        let mut historical = view(p, files)?;
        historical["token"] = r["expected"].clone();
        historical["origin"] = base["id"].clone();
        return Ok(historical);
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
