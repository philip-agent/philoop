//! Admit a file as a workspace before any write, including SQLite recovery.
//! The sealed origin and the append-only edit log define each revision. A
//! checkpoint can speed navigation but may never override either of them.
use super::*;

pub(crate) const TABLES:&str="CREATE TABLE workspace(identity TEXT,origin TEXT,revision TEXT,cursor INTEGER);
    CREATE TABLE history(position INTEGER PRIMARY KEY,sequence INTEGER UNIQUE NOT NULL,score TEXT NOT NULL);
    CREATE TABLE files(name TEXT PRIMARY KEY,digest TEXT NOT NULL);
    CREATE TABLE changes(sequence INTEGER PRIMARY KEY,action TEXT,actor TEXT,gesture TEXT,edits TEXT);
    CREATE TABLE evidence(digest TEXT,part INTEGER,data BLOB,PRIMARY KEY(digest,part));
    CREATE TABLE operations(id TEXT PRIMARY KEY,sequence INTEGER UNIQUE NOT NULL,actor TEXT NOT NULL,action TEXT NOT NULL,target TEXT NOT NULL,edits TEXT NOT NULL,inverse TEXT NOT NULL);
    CREATE TABLE sound_inverses(sequence INTEGER PRIMARY KEY, inverse TEXT NOT NULL);
    CREATE TABLE playlist_reversals(sequence INTEGER PRIMARY KEY, target INTEGER NOT NULL);
    CREATE TABLE take_links(name TEXT NOT NULL, identity TEXT PRIMARY KEY, base TEXT NOT NULL, child INTEGER NOT NULL);
    CREATE TABLE take_roles(identity TEXT PRIMARY KEY, role TEXT NOT NULL);
    CREATE TABLE take_view(slot INTEGER PRIMARY KEY, token TEXT, page INTEGER, frame INTEGER, track TEXT, placement TEXT);
    CREATE TABLE graph_drafts(take TEXT,digest TEXT,draft TEXT NOT NULL,PRIMARY KEY(take,digest));";

pub(crate) fn schema(db: &Connection, name: &str) -> Result<()> {
    let mut q = db.prepare(&format!(
        "SELECT sql FROM {name}.sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'"
    ))?;
    let tables = q
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    ensure!(
        tables.iter().map(String::as_str).collect::<BTreeSet<_>>()
            == TABLES.split_terminator(';').map(str::trim).collect(),
        "Incomplete {} schema",
        store::SCHEMA
    );
    Ok(())
}

pub(crate) struct Verified {
    pub origin: Value,
    pub pins: Value,
    pub score: Value,
    pub position: i64,
    pub end: i64,
}

// Snapshot only rows named by the forward log. Never use an alleged inverse
// to reconstruct its own preimage. Keep map omission, processor identity
// and panel cleanup visible to the ordinary score differencer.
fn touched(score: &Value, edits: &[Value]) -> Result<Value> {
    let mut rows = json!({});
    for edit in edits {
        let path = &edit["path"];
        let kind = path[0].as_str().context("missing receipt path")?;
        let Some(collection) = score.get(kind) else {
            continue;
        };
        if let Some(id) = path[1].as_str() {
            if rows.get(kind).is_none() {
                rows[kind] = json!({});
            }
            if let Some(row) = collection.get(id) {
                if rows[kind].get(id).is_none() {
                    rows[kind][id] = row.clone();
                }
            }
        } else {
            rows[kind] = collection.clone();
        }
    }
    Ok(rows)
}

pub(crate) fn verify(
    path: &Path,
    tx: &Transaction,
    shift: i64,
    at: Option<u64>,
) -> Result<Verified> {
    let (identity, last) = store::head(tx)?;
    ensure!(
        identity.len() == 32 && identity.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid workspace identity"
    );
    let (name,id,cursor,end,count):(String,String,i64,i64,i64)=tx.query_row(
        "SELECT origin,revision,cursor,(SELECT max(position) FROM history),(SELECT count(*) FROM history) FROM workspace WHERE (SELECT count(*) FROM workspace)=1", [],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
    ensure!(
        cursor >= 0 && cursor <= end && end.checked_add(1) == Some(count),
        "invalid history cursor"
    );
    let position = cursor
        .checked_add(shift)
        .filter(|p| (0..=end).contains(p))
        .context("nothing to undo or redo")?;
    let dir = root(path)?;
    ensure!(
        Path::new(&name).file_name() == Some(name.as_ref()) && !name.contains(['/', '\\', ':']),
        "expected sibling revision"
    );
    let file = dir.join(&name).canonicalize()?;
    ensure!(
        file.parent() == Some(dir.as_path()) && file.file_name() == Some(name.as_ref()),
        "expected sibling revision"
    );
    let origin = revision(&file, Some(&json!(id)), true)?;
    ensure!(
        origin["id"] == id && valid_hash(&origin["id"]),
        "expected sealed origin"
    );
    let pins = evidence::pins(tx)?;
    for (name, hash) in object(&origin["files"])? {
        ensure!(&pins[name] == hash, "workspace origin pin changed: {name}");
    }
    let mut score = origin["score"].clone();
    let mut next = 0;
    let mut selected = None;
    let mut current = None;
    let mut query = tx.prepare(
        "SELECT c.seq,c.edits,h.position,h.score,i.inverse FROM
    (SELECT 0 AS seq,'[]' AS edits UNION ALL SELECT sequence,edits FROM changes) c
    LEFT JOIN history h ON h.sequence=c.seq
    LEFT JOIN sound_inverses i ON i.sequence=c.seq ORDER BY c.seq",
    )?;
    let mut rows = query.query([])?;
    for seq in 0..=last {
        let row = rows.next()?.context("missing history")?;
        ensure!(row.get::<_, u64>(0)? == seq, "history gap");
        let edits: Vec<Value> = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let inverse = row.get::<_, Option<String>>(4)?;
        let before = inverse
            .as_ref()
            .map(|_| touched(&score, &edits))
            .transpose()?;
        apply(&mut score, &edits)?;
        if let (Some(before), Some(encoded)) = (before, inverse) {
            let after = touched(&score, &edits)?;
            let prior: Vec<Value> = serde_json::from_str(&encoded)?;
            ensure!(
                seq > 0
                    && difference(&before, &after) == edits
                    && difference(&after, &before) == prior,
                "sound receipt differs from revision {seq}"
            );
        } else {
            ensure!(
                seq == 0 || score.get("playlist").is_none(),
                "missing Playlist receipt for revision {seq}"
            );
        }
        if let Some(pos) = row.get::<_, Option<i64>>(2)? {
            ensure!(
                pos == next && (pos == 0) == (seq == 0),
                "invalid history position"
            );
            next += 1;
            let saved: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
            ensure!(
                if saved.is_array() {
                    seq > 0 && saved.as_array() == Some(&edits)
                } else {
                    saved == score
                },
                "checkpoint differs from revision {seq}"
            );
            if pos == cursor {
                current = Some(score.clone());
            }
            if pos == position && at.is_none() {
                selected = Some(score.clone());
            }
        }
        if at == Some(seq) {
            selected = Some(score.clone());
        }
    }
    ensure!(
        rows.next()?.is_none() && next == count && current.as_ref() == Some(&score),
        "history differs from current revision"
    );
    Ok(Verified {
        origin,
        pins,
        score: selected.context("missing revision")?,
        position,
        end,
    })
}

fn probe(path: &Path) -> Result<Connection> {
    store::check_header(path)?;
    let db = open_database(path, false)?;
    store::check_schema(&db, "main")?;
    Ok(db)
}

fn journal(path: &Path) -> PathBuf {
    let mut file = path.as_os_str().to_os_string();
    file.push("-journal");
    file.into()
}

// A read-only connection cannot roll back a hot journal. Validate the
// recovered copy first, resolving immutable inputs beside the original.
// Leave the original rollback to SQLite under its own locking protocol.
pub(crate) fn open(path: &Path, write: bool) -> Result<Connection> {
    graph::editable(path)?;
    let read = match store::retry_journal(|| probe(path)) {
        Ok(db) => db,
        Err(e) if store::needs_rollback(&e) => {
            use std::io::Read;
            let mut magic = [0; 8];
            std::fs::File::open(journal(path))?.read_exact(&mut magic)?;
            ensure!(
                magic == [0xd9, 0xd5, 5, 0xf9, 0x20, 0xa1, 0x63, 0xd7],
                "Unsupported journal. Preserve the original workspace."
            );
            let temp = tempfile::tempdir()?;
            let copy = temp.path().join("recovery.sqlite");
            std::fs::copy(path, &copy)?;
            std::fs::copy(journal(path), journal(&copy))?;
            let mut candidate = open_database(&copy, true)?;
            verify(path, &candidate.transaction()?, 0, None)?;
            store::check_header(path)?;
            store::check_schema(&open_database(path, true)?, "main")?;
            probe(path)?
        }
        Err(e) => return Err(e),
    };
    if !write {
        return Ok(read);
    }
    drop(read);
    store::check_header(path)?;
    let db = open_database(path, true)?;
    store::check_schema(&db, "main")?;
    Ok(db)
}
