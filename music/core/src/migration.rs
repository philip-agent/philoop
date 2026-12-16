//! One-time compatibility work. Caller holds the conditional save transaction.
//! Do not create a sidecar or change the database on inspection.
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Transaction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};

pub(crate) fn pins(tx: &Transaction<'_>) -> Result<Value> {
    let mut query = tx.prepare("SELECT name,digest FROM files")?;
    let mut rows = query.query([])?;
    let mut pins = json!({});
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        pins[name] = Value::String(row.get(1)?);
    }
    Ok(pins)
}

pub(crate) fn preflight(tx: &Transaction<'_>, path: &Path, active: &Value) -> Result<Value> {
    let schema = tx.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))?;
    let origin: String = tx.query_row("SELECT revision FROM workspace", [], |r| r.get(0))?;
    let pins = pins(tx)?;
    let mut history = vec![];
    let mut unretained = vec![];
    let mut missing = vec![];
    let evidence: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='evidence')",
        [],
        |r| r.get(0),
    )?;
    let root = path.canonicalize()?;
    let root = root.parent().context("workspace parent")?;
    let current = active.as_object().context("file pins")?;
    for (name, digest) in current {
        ensure!(&pins[name] == digest, "workspace input pin changed: {name}");
    }
    for (name, digest) in pins.as_object().unwrap() {
        let digest = digest.as_str().unwrap();
        let retained = evidence
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM evidence WHERE digest=?)",
                [digest],
                |r| r.get::<_, bool>(0),
            )?;
        if !retained {
            unretained.push(name)
        }
        if !current.contains_key(name) {
            history.push(name);
            if !retained && !matches!(verify(None, root, name, digest, &mut [0; 65536]), Ok(true)) {
                missing.push(name)
            }
        }
    }
    let guarded: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='writer_version')",
        [],
        |r| r.get(0),
    )?;
    Ok(
        json!({"schema":schema,"origin":origin,"requires_upgrade":schema==1,
        "current_inputs":current.keys().collect::<Vec<_>>(),"historical_inputs":history,
        "unretained_inputs":unretained,"unavailable_historical_inputs":missing,
        "retained_in_database":unretained.len()<pins.as_object().unwrap().len(),
        "legacy_writers_blocked":guarded,"pins":pins}),
    )
}

pub(crate) fn upgrade(
    tx: &Transaction<'_>,
    path: &Path,
    seq: u64,
    approval: Option<&Value>,
) -> Result<()> {
    let version = tx.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))?;
    ensure!(
        matches!(version, 1 | 2),
        "unsupported workspace schema {version}"
    );
    ensure!(
        (version == 1) == approval.is_some(),
        "workspace schema changed since authorization"
    );
    let Some(approval) = approval else {
        return guard(tx);
    };
    let origin: String = tx.query_row("SELECT revision FROM workspace", [], |r| r.get(0))?;
    ensure!(
        approval["origin"] == origin && approval["pins"] == pins(tx)?,
        "workspace input manifest changed since authorization"
    );
    let names = |key: &str| {
        approval[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<BTreeSet<_>>()
    };
    let unavailable = names("unavailable_historical_inputs");
    let active = names("current_inputs");
    let unretained = names("unretained_inputs");
    // The changes prefix is append-only. Capture the mutable parts, including
    // any redo positions about to be removed, before the first native edit.
    tx.execute_batch(
        "CREATE TABLE legacy_head AS SELECT * FROM workspace;
         CREATE TABLE legacy_history AS SELECT * FROM history;
         CREATE TABLE legacy_files AS SELECT * FROM files;
         CREATE TABLE legacy_cut(sequence INTEGER PRIMARY KEY);
         CREATE TABLE IF NOT EXISTS evidence (
           digest TEXT, part INTEGER, data BLOB, PRIMARY KEY(digest,part));
         CREATE TABLE legacy_retained AS SELECT DISTINCT digest FROM evidence;
         CREATE UNIQUE INDEX retained_digests ON legacy_retained(digest);
         CREATE TABLE operations(
           id TEXT PRIMARY KEY, sequence INTEGER UNIQUE NOT NULL, actor TEXT NOT NULL,
           action TEXT NOT NULL, target TEXT NOT NULL, edits TEXT NOT NULL, inverse TEXT NOT NULL);
         PRAGMA user_version=2;",
    )?;
    tx.execute("INSERT INTO legacy_cut VALUES (?)", [seq])?;
    let root = path.canonicalize()?;
    let root = root.parent().context("workspace parent")?;
    let mut query = tx.prepare("SELECT name,digest FROM files ORDER BY name")?;
    let mut rows = query.query([])?;
    let mut buf = vec![0; 1024 * 1024];
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let digest: String = row.get(1)?;
        if unavailable.contains(name.as_str()) {
            continue;
        }
        let needed = active.contains(name.as_str());
        let originally_retained: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM legacy_retained WHERE digest=?)",
            [&digest],
            |r| r.get(0),
        )?;
        ensure!(
            originally_retained != unretained.contains(name.as_str()),
            "workspace retention changed: {name}"
        );
        let retained: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM evidence WHERE digest=?)",
            [&digest],
            |r| r.get(0),
        )?;
        if retained && !needed {
            continue;
        }
        // Only material marked unavailable at preflight may be omitted.
        // Later changes abort the entire conditional release, including DDL.
        ensure!(
            verify((!retained).then_some(tx), root, &name, &digest, &mut buf)
                .with_context(|| format!("workspace input {name}"))?,
            "workspace input changed: {name}"
        );
    }
    guard(tx)
}

// A live v1 client checked user_version only when opening. Its UPDATE must
// abort the whole transaction, even after a v2 author writes a checkpoint.
fn guard(tx: &Transaction<'_>) -> Result<()> {
    let guarded: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspace') WHERE name='writer_serial')",
        [],
        |r| r.get(0),
    )?;
    if !guarded {
        tx.execute_batch(
            "ALTER TABLE workspace ADD COLUMN writer_serial INTEGER NOT NULL DEFAULT 0;
             CREATE TRIGGER writer_version BEFORE UPDATE OF cursor ON workspace
             WHEN NEW.writer_serial != OLD.writer_serial+1
             BEGIN SELECT RAISE(ABORT,'workspace upgraded, reopen with current Philoop'); END;",
        )?;
    }
    Ok(())
}

pub(crate) fn verify(
    archive: Option<&Transaction<'_>>,
    root: &Path,
    name: &str,
    digest: &str,
    buf: &mut [u8],
) -> Result<bool> {
    if !Path::new(name)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Ok(false);
    }
    let path = root.join(name).canonicalize()?;
    if !path.starts_with(root) || !path.is_file() {
        return Ok(false);
    }
    let mut source = File::open(path)?;
    let mut check = Sha256::new();
    for part in 0_i64.. {
        let n = source.read(buf)?;
        check.update(&buf[..n]);
        if let Some(tx) = archive {
            ensure!(
                tx.execute(
                    "INSERT INTO evidence VALUES (?,?,?)",
                    params![digest, part, &buf[..n]]
                )? == 1,
                "archive rejected"
            );
        }
        if n == 0 {
            break;
        }
    }
    Ok(format!("{:x}", check.finalize()) == digest)
}
