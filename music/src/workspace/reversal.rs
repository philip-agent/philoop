//! Durable inverse adoptions. A receipt names one committed change, never
//! a movable history position. Reverting it creates another ordinary edit.
use super::{apply, connect, difference, store, string};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Transaction};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

pub(crate) fn record(tx: &Transaction, seq: u64, inverse: &[Value]) -> Result<()> {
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
pub(crate) fn link(tx: &Transaction, seq: u64, target: &str) -> Result<()> {
    let (_, target) = target.rsplit_once('.').context("invalid target token")?;
    let target = target.parse::<u64>()?;
    ensure!(target < seq, "invalid reversal order");
    tx.execute(
        "INSERT INTO playlist_reversals VALUES(?,?)",
        params![seq, target],
    )?;
    Ok(())
}

fn paired(tx: &Transaction, seq: u64, last: u64) -> Result<BTreeSet<u64>> {
    let mut cancelled = BTreeSet::new();
    {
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

// A later pin may be the last one left after selectively undoing the
// first. Recover how this group of pins started, including an explicitly
// saved empty map. Only needed when a different row has since gone away.
fn started_without_panels(tx: &Transaction, seq: u64) -> Result<bool> {
    let mut prior: Value = serde_json::from_str(&tx.query_row(
        "SELECT score FROM history WHERE position=0",
        [],
        |r| r.get::<_, String>(0),
    )?)?;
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
    resolve(&tx, &id, last, string(r, "target")?, current)
}
pub(crate) fn resolve(
    tx: &Transaction,
    id: &str,
    last: u64,
    target: &str,
    current: &Value,
) -> Result<Vec<Value>> {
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
        paired(tx, seq, last)?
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
        && (omitted || (other_removed && started_without_panels(tx, seq)?))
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
    stacks(&tx, &id, last, actor)
}
pub(crate) fn stacks(
    tx: &Transaction,
    id: &str,
    last: u64,
    actor: Option<&str>,
) -> Result<[Vec<String>; 2]> {
    // A linked take has one history even when its editor changes hands.
    let child = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM take_links WHERE child=0)",
        [],
        |r| r.get::<_, bool>(0),
    )?;
    let actor = actor.filter(|_| !child);
    let mut undo = Vec::new();
    let mut redo = Vec::new();
    {
        let mut q=tx.prepare("SELECT c.sequence,c.action,c.actor,i.sequence,r.target FROM changes c LEFT JOIN sound_inverses i USING(sequence) LEFT JOIN playlist_reversals r USING(sequence) WHERE c.sequence<=? ORDER BY c.sequence")?;
        let mut rows = q.query([last])?;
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
            let target = row
                .get::<_, Option<u64>>(4)?
                .map(|seq| format!("{id}.{seq}"));
            advance_history(&mut undo, &mut redo, receipt, target.as_deref());
        }
    }
    Ok([undo, redo])
}

/// Apply a confirmed receipt. A selective reversal away from the top
/// is itself a fresh undoable edit.
pub fn advance_history(
    undo: &mut Vec<String>,
    redo: &mut Vec<String>,
    receipt: String,
    target: Option<&str>,
) {
    if let Some(target) = target {
        if undo.last().is_some_and(|last| last == target) {
            undo.pop();
            redo.push(receipt);
            return;
        }
        if redo.last().is_some_and(|last| last == target) {
            redo.pop();
            undo.push(receipt);
            return;
        }
    }
    undo.push(receipt);
    redo.clear();
}

pub(super) fn describe(
    tx: &Transaction,
    score: &Value,
    actor: Option<&str>,
    offset: i64,
) -> Result<Option<[Option<String>; 2]>> {
    if offset != 0 || score.get("playlist").is_none() {
        return Ok(None);
    }
    let (id, last) = store::head(tx)?;
    let locked = super::protected(tx)?;
    let actions = stacks(tx, &id, last, actor)?.map(|mut stack| {
        stack
            .pop()
            .filter(|target| !locked && resolve(tx, &id, last, target, score).is_ok())
    });
    Ok(Some(actions))
}

pub(super) fn availability(view: &mut Value, actions: Option<[Option<String>; 2]>) {
    if let Some(targets) = actions {
        for (target, op) in targets.into_iter().zip(["undo", "redo"]) {
            view[format!("can_{op}")] = json!(target.is_some());
            view[format!("{op}_target")] = json!(target);
        }
    }
}

/// Native gestures append exactly the same receipts as the cold editor.
/// Only the top of each stack can be applied. Validate it against intervening
/// edits, including takeover by another actor on a shared take.
pub(crate) fn groups(
    tx: &Transaction,
    id: &str,
    last: u64,
    actor: &str,
    score: &Value,
) -> Result<store::History> {
    let mut h = store::History::default();
    let mut q = tx.prepare("SELECT id FROM operations WHERE actor=? AND sequence<=?")?;
    h.seen = q
        .query_map(params![actor, last], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if super::protected(tx)? {
        return Ok(h);
    }
    let mut query = tx.prepare(
        "SELECT edits,inverse FROM changes JOIN sound_inverses USING(sequence) WHERE sequence=?",
    )?;
    for (redo, stack) in stacks(tx, id, last, Some(actor))?.into_iter().enumerate() {
        let len = stack.len();
        for (index, token) in stack.into_iter().enumerate() {
            let sequence = token
                .rsplit_once('.')
                .context("missing sequence")?
                .1
                .parse()?;
            let (edits, inverse): (String, String) =
                query.query_row([sequence], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let edits = serde_json::from_str(&edits)?;
            let inverse = if index + 1 == len {
                let Ok(inverse) = resolve(tx, id, last, &token, score) else {
                    if redo == 0 {
                        h.undo.clear();
                    } else {
                        h.redo.clear();
                    }
                    break;
                };
                inverse
            } else {
                serde_json::from_str(&inverse)?
            };
            let (edits, inverse) = if redo == 0 {
                (edits, inverse)
            } else {
                (inverse, edits)
            };
            let group = store::Group {
                id: token,
                edits,
                inverse,
                sequence,
                changes_solo: false,
            };
            if redo == 0 {
                h.undo.push(group);
            } else {
                h.redo.push(group);
            }
        }
    }
    Ok(h)
}
