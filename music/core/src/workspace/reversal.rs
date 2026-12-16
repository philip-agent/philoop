//! Durable inverse adoptions. A receipt names one committed change, never
//! a movable history position. Reverting it creates another ordinary edit.
use super::{apply, connect, difference, store, string};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Transaction};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

pub(crate) fn record(tx: &Transaction, seq: u64, inverse: &[Value]) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS sound_inverses(sequence INTEGER PRIMARY KEY, inverse TEXT NOT NULL)")?;
    ensure!(
        tx.execute(
            "INSERT INTO sound_inverses VALUES(?,?)",
            params![seq, serde_json::to_string(inverse)?]
        )? == 1,
        "failed to record sound change"
    );
    Ok(())
}

// Remember only explicit, validated inverses. A later hand edit that happens
// to restore the old value is still an overlapping edit, even on a playlist.
pub(super) fn link(tx: &Transaction, seq: u64, target: &str) -> Result<()> {
    let (_, target) = target.rsplit_once('.').context("invalid target token")?;
    let target = target.parse::<u64>()?;
    ensure!(target < seq, "invalid reversal order");
    tx.execute_batch("CREATE TABLE IF NOT EXISTS playlist_reversals(sequence INTEGER PRIMARY KEY, target INTEGER NOT NULL)")?;
    tx.execute(
        "INSERT INTO playlist_reversals VALUES(?,?)",
        params![seq, target],
    )?;
    Ok(())
}

fn paired(tx: &Transaction, seq: u64, last: u64) -> Result<BTreeSet<u64>> {
    let mut cancelled = BTreeSet::new();
    let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='playlist_reversals')",[],|r|r.get(0))?;
    if exists {
        // A redo cancels its undo. Never skip a reversal of the requested
        // edit itself, or one whose target predates the requested edit.
        let mut q=tx.prepare("SELECT sequence,target FROM playlist_reversals WHERE target>? AND sequence<=? ORDER BY sequence DESC")?;
        let mut rows = q.query(params![seq, last])?;
        while let Some(row) = rows.next()? {
            let action: u64 = row.get(0)?;
            let target: u64 = row.get(1)?;
            ensure!(action > target, "invalid reversal order");
            if !cancelled.contains(&action) {
                cancelled.insert(action);
                cancelled.insert(target);
            }
        }
    }
    Ok(cancelled)
}

pub(super) fn controls(edits: &[Value], score: &Value) -> bool {
    edits.iter().all(|e| {
        let p = &e["path"];
        matches!(p[0].as_str(), Some("instruments" | "effects"))
            && p[2] == "params"
            && matches!(
                score[p[0].as_str().unwrap()][p[1].as_str().unwrap()]["op"].as_str(),
                Some("processor" | "native" | "stock")
            )
    })
}

// Control ranges, source and parameter settings form a single conflict
// domain. Other edits conflict only at the same path or one of its parents.
fn key(e: &Value) -> Result<Vec<&str>> {
    let mut path = e["path"]
        .as_array()
        .context("missing edit path")?
        .iter()
        .map(|k| k.as_str().context("invalid edit path"))
        .collect::<Result<Vec<_>>>()?;
    ensure!(!path.is_empty(), "empty edit path");
    if matches!(path[0], "instruments" | "effects") {
        path.truncate(2);
    }
    Ok(path)
}

fn panels(edit: &Value) -> bool {
    let p = &edit["path"];
    p[0] == "playlist" && p[1] == "panels" && p[2].is_null()
}

fn removes_panel(edit: &Value) -> bool {
    let p = &edit["path"];
    p[0] == "playlist"
        && p[1] == "panels"
        && p[2].is_string()
        && p[3].is_null()
        && edit.get("value").is_none()
}

// A trailing removal of an empty collection is needed for exact replay,
// but neither owns other instruments nor belongs in a selective inverse.
fn separate_cleanup(edits: &mut Vec<Value>) -> bool {
    if !edits.iter().any(removes_panel) {
        return false;
    }
    let len = edits.len();
    edits.retain(|e| !panels(e) || e.get("value").is_some());
    edits.len() != len
}

// Older receipts created the entire collection on the first pin. Split
// only paired creation/removal records, keeping their stored bytes intact.
fn expand_first_pin(added: &mut Vec<Value>, removed: &mut Vec<Value>) {
    let Some(i) = added.iter().position(panels) else {
        return;
    };
    let Some(j) = removed
        .iter()
        .position(|e| panels(e) && e.get("value").is_none())
    else {
        return;
    };
    let Some(map) = added[i]["value"].as_object().filter(|m| !m.is_empty()) else {
        return;
    };
    let full = json!({"playlist":{"panels":map}});
    let empty = json!({"playlist":{}});
    added.splice(i..=i, difference(&empty, &full));
    removed.splice(j..=j, difference(&full, &empty));
}

// A later pin may be the last one left after selectively undoing the
// first. Recover how this group of pins started, including an explicitly
// saved empty map. Only needed when a different row has since gone away.
fn started_without_panels(tx: &Transaction, seq: u64) -> Result<bool> {
    let mut prior = super::checkpoint(tx, 0)?;
    let mut omitted = false;
    let mut query = tx.prepare("SELECT edits FROM changes WHERE sequence < ? ORDER BY sequence")?;
    let mut rows = query.query([seq])?;
    while let Some(row) = rows.next()? {
        let raw = row.get_ref(0)?.as_str()?;
        if !raw.contains("\"panels\"") {
            continue;
        }
        if prior["playlist"]["panels"]
            .as_object()
            .is_none_or(|m| m.is_empty())
        {
            omitted = prior["playlist"].get("panels").is_none();
        }
        let mut edits = serde_json::from_str::<Vec<Value>>(raw)?;
        edits.retain(|e| e["path"][0] == "playlist" && e["path"][1] == "panels");
        apply(&mut prior, &edits)?;
    }
    Ok(omitted
        && prior["playlist"]["panels"]
            .as_object()
            .is_some_and(|m| !m.is_empty()))
}

fn matches_edits(mut actual: Vec<Value>, expected: &[Value]) -> bool {
    separate_cleanup(&mut actual);
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(a, b)| crate::score::same(Some(a), Some(b)))
}

// A new occurrence variation copies its parent's current notes at one
// point in history. Carry the inverse only into hits known to have been
// inherited at that point. Independent pattern copies are never followed.
fn inherit(
    current: &Value,
    inverse: &[Value],
    inherited: &mut Vec<Value>,
    edit: &Value,
    pos: u64,
) -> Result<()> {
    let p = &edit["path"];
    if p[0] != "playlist" || p[1] != "patterns" {
        return Ok(());
    }
    let Some(id) = p[2].as_str() else {
        return Ok(());
    };
    for hit in inherited.iter() {
        let h = &hit["path"];
        if h[2] == id
            && (p[3].is_null()
                || p[3] == "variation_of"
                || p[3] == "local_events"
                || (p[3] == "events" && (p[4].is_null() || p[4] == h[4])))
        {
            anyhow::bail!(
                "sound reversal conflict at sequence {pos} on variation {id}, event {}",
                h[4]
            );
        }
    }
    if !p[3].is_null() {
        return Ok(());
    }
    let copy = &edit["value"];
    let Some(parent) = copy["variation_of"].as_str() else {
        return Ok(());
    };
    let mut more = vec![];
    for undo in inverse.iter().chain(inherited.iter()) {
        let path = &undo["path"];
        if path[0] != "playlist"
            || path[1] != "patterns"
            || path[2] != parent
            || path[3] != "events"
        {
            continue;
        }
        let event = path[4].as_str().context("Ambiguous variation dependency")?;
        ensure!(
            copy["local_events"]
                .as_array()
                .is_some_and(|list| !list.iter().any(|v| v == event))
                && copy["events"].get(event)
                    == current["playlist"]["patterns"][parent]["events"].get(event)
                && current["playlist"]["patterns"][id]["variation_of"] == parent,
            "sound reversal conflict at sequence {pos} on variation {id}, event {event}"
        );
        let mut propagated = undo.clone();
        propagated["path"][2] = Value::from(id);
        more.push(propagated);
    }
    inherited.extend(more);
    Ok(())
}

pub(super) fn load(path: &Path, r: &Value, current: &Value) -> Result<Vec<Value>> {
    let mut db = connect(path, false)?;
    let tx = db.transaction()?;
    let (id, last) = store::head(&tx)?;
    ensure!(
        r["expected"] == format!("{id}.{last}"),
        "stale workspace token"
    );
    let target = string(r, "target")?;
    let seq = target
        .strip_prefix(&format!("{id}."))
        .context("different workspace")?
        .parse::<u64>()?;
    ensure!(
        target == format!("{id}.{seq}") && (1..=last).contains(&seq),
        "invalid target token"
    );
    let (inverse,edits):(String,String)=tx.query_row(
        "SELECT i.inverse,c.edits FROM sound_inverses i JOIN changes c USING(sequence) WHERE i.sequence=?",
        [seq], |row| Ok((row.get(0)?,row.get(1)?))).context("no reversible sound receipt for target")?;
    let mut inverse: Vec<Value> = serde_json::from_str(&inverse)?;
    let mut inherited = Vec::new();
    let mut original: Vec<Value> = serde_json::from_str(&edits)?;
    expand_first_pin(&mut original, &mut inverse);
    expand_first_pin(&mut inverse, &mut original);
    separate_cleanup(&mut original);
    let omitted = separate_cleanup(&mut inverse);
    let keys = original.iter().map(key).collect::<Result<BTreeSet<_>>>()?;
    // Undoing an earlier detachment must not silently expose the occurrence
    // to later edits made while it no longer used its former pattern.
    let reattach = inverse
        .iter()
        .filter_map(|e| {
            let p = &e["path"];
            if p[0] != "playlist" || p[1] != "placements" {
                return None;
            }
            if p[3] == "pattern" {
                e["value"].as_str()
            } else {
                e["value"]["pattern"].as_str()
            }
        })
        .collect::<BTreeSet<_>>();
    let cancelled = if current.get("playlist").is_some() {
        paired(&tx, seq, last)?
    } else {
        BTreeSet::new()
    };
    let mut query =
        tx.prepare("SELECT sequence,edits FROM changes WHERE sequence>? ORDER BY sequence")?;
    let mut rows = query.query([seq])?;
    let mut pos = seq;
    let mut other_removed = false;
    while let Some(row) = rows.next()? {
        pos += 1;
        ensure!(row.get::<_, u64>(0)? == pos, "gap in workspace history");
        if cancelled.contains(&pos) {
            continue;
        }
        let mut later: Vec<Value> = serde_json::from_str(&row.get::<_, String>(1)?)?;
        separate_cleanup(&mut later);
        for edit in later {
            other_removed |= removes_panel(&edit);
            let k = key(&edit)?;
            let p = &edit["path"];
            ensure!(
                !(p[0]=="playlist" && p[1]=="patterns" && p[2].as_str().is_some_and(|id|reattach.contains(id))
                && (p[3].is_null() || matches!(p[3].as_str(), Some("events"|"instrument"|"length")))),
                "sound reversal conflict at sequence {pos}. Undo the later pattern edit before reattaching this placement"
            );
            inherit(current, &inverse, &mut inherited, &edit, pos)?;
            let overlap = (1..=k.len()).any(|n| keys.contains(&k[..n]))
                || keys
                    .range(k.clone()..)
                    .next()
                    .is_some_and(|p| p.starts_with(&k));
            ensure!(
                !overlap,
                "sound reversal conflict at sequence {pos} on {k:?}"
            );
        }
    }
    ensure!(pos == last, "incomplete workspace history");
    // Refuse a damaged receipt or state inconsistent with the change log.
    let mut prior = current.clone();
    apply(&mut prior, &inverse)?;
    ensure!(
        matches_edits(difference(&prior, current), &original)
            && matches_edits(difference(current, &prior), &inverse),
        "sound receipt no longer matches the current score"
    );
    // If the first pin was undone out of order, the last remaining
    // instrument now carries the job of restoring the original omission.
    if inverse.iter().any(removes_panel)
        && prior["playlist"]["panels"]
            .as_object()
            .is_some_and(|m| m.is_empty())
        && (omitted || (other_removed && started_without_panels(&tx, seq)?))
    {
        inverse.push(json!({"path":["playlist","panels"]}));
    }
    inverse.extend(inherited);
    Ok(inverse)
}

/// Rebuild the stacks from committed inverses. Neither a failed operation
/// nor a pending gesture can appear here. Global cursor moves are barriers.
pub fn edit_history(path: &Path, expected: &str, actor: Option<&str>) -> Result<[Vec<String>; 2]> {
    let mut db = connect(path, false)?;
    let tx = db.transaction()?;
    let (id, last) = store::head(&tx)?;
    ensure!(expected == format!("{id}.{last}"), "stale workspace token");
    let exists = |name: &str| {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)",
            [name],
            |r| r.get::<_, bool>(0),
        )
    };
    let mut undo = Vec::new();
    let mut redo = Vec::new();
    if exists("sound_inverses")? {
        let links = if exists("playlist_reversals")? {
            "playlist_reversals"
        } else {
            "(SELECT NULL AS sequence,NULL AS target)"
        };
        let mut q=tx.prepare(&format!("SELECT c.sequence,c.action,c.actor,i.sequence,r.target FROM changes c LEFT JOIN sound_inverses i USING(sequence) LEFT JOIN {links} r USING(sequence) ORDER BY c.sequence"))?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            if row.get::<_, String>(1)? != "edit" {
                undo.clear();
                redo.clear();
                continue;
            }
            let Some(seq) = row.get::<_, Option<u64>>(3)? else {
                continue;
            };
            let owner = row.get::<_, String>(2)?;
            if actor.is_some_and(|a| a != owner) {
                continue;
            }
            let receipt = format!("{id}.{seq}");
            if let Some(target) = row.get::<_, Option<u64>>(4)? {
                let target = format!("{id}.{target}");
                if undo.last() == Some(&target) {
                    undo.pop();
                    redo.push(receipt);
                    continue;
                }
                if redo.last() == Some(&target) {
                    redo.pop();
                    undo.push(receipt);
                    continue;
                }
            }
            undo.push(receipt);
            redo.clear();
        }
    }
    Ok([undo, redo])
}
