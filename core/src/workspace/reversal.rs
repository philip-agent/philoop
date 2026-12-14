//! Durable inverse adoptions. A receipt names one committed change, never
//! a movable history position. Reverting it creates another ordinary edit.
use super::{apply, connect, difference, store, string};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Transaction};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

pub(super) fn record(tx: &Transaction, seq: u64, inverse: &[Value]) -> Result<()> {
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

fn matches_edits(actual: Vec<Value>, expected: &[Value]) -> bool {
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(a, b)| crate::score::same(Some(a), Some(b)))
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
    let inverse: Vec<Value> = serde_json::from_str(&inverse)?;
    let original: Vec<Value> = serde_json::from_str(&edits)?;
    let keys = original.iter().map(key).collect::<Result<BTreeSet<_>>>()?;
    let mut query =
        tx.prepare("SELECT sequence,edits FROM changes WHERE sequence>? ORDER BY sequence")?;
    let mut rows = query.query([seq])?;
    let mut pos = seq;
    while let Some(row) = rows.next()? {
        pos += 1;
        ensure!(row.get::<_, u64>(0)? == pos, "gap in workspace history");
        for edit in serde_json::from_str::<Vec<Value>>(&row.get::<_, String>(1)?)? {
            let k = key(&edit)?;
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
    Ok(inverse)
}
