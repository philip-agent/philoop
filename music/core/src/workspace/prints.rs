//! Unfinished text belongs to one editable workspace. It is never part
//! of a revision, fork, graph digest or automatic render request.
use super::*;
use rusqlite::OptionalExtension;

pub fn graph_drafts(path: &Path, expected: &str) -> Result<Value> {
    let mut db = connect(path, false)?;
    let tx = db.transaction()?;
    ensure!(
        token(&tx)? == expected,
        "Take changed while reading graph drafts"
    );
    let mut out = vec![];
    if tx.table_exists(None, "graph_drafts")? {
        let mut q = tx.prepare("SELECT take,digest,draft FROM graph_drafts")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            out.push(json!([
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?
            ]));
        }
    }
    Ok(json!(out))
}

pub fn save_graph_draft(path: &Path, r: &Value) -> Result<()> {
    let id = string(r, "take")?;
    let digest = string(r, "digest")?;
    ensure!(
        valid_hash(&r["digest"]) && r.get("prior").is_some() && r.get("draft").is_some(),
        "Supply the graph digest, prior draft and new draft"
    );
    let mut db = connect(path, true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(
        token(&tx)? == r["token"],
        "Take changed. Keep this draft and review the latest print."
    );
    tx.execute_batch("CREATE TABLE IF NOT EXISTS graph_drafts(take TEXT,digest TEXT,draft TEXT NOT NULL,PRIMARY KEY(take,digest))")?;
    let prior: Option<String> = tx
        .query_row(
            "SELECT draft FROM graph_drafts WHERE take=? AND digest=?",
            params![id, digest],
            |row| row.get(0),
        )
        .optional()?;
    ensure!(
        json!(prior) == r["prior"],
        "Graph draft changed in another editor. Copy your text before reloading."
    );
    if r["draft"].is_null() {
        tx.execute(
            "DELETE FROM graph_drafts WHERE take=? AND digest=?",
            params![id, digest],
        )?;
    } else {
        tx.execute(
            "INSERT OR REPLACE INTO graph_drafts VALUES(?,?,?)",
            params![
                id,
                digest,
                r["draft"].as_str().context("Expected draft text")?
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}
