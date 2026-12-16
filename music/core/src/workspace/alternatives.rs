//! Only sibling names and workspace identities are durable. A menu entry
//! never grants permission to follow a path or run a processor.
use super::*;

fn sibling(name: &str) -> Result<()> {
    ensure!(
        !name.contains(['/', '\\', ':'])
            && Path::new(name).file_name().is_some_and(|s| s == name)
            && Path::new(name)
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sqlite")),
        "Expected sibling take name"
    );
    Ok(())
}

pub fn take_links(path: &Path) -> Result<Value> {
    read_links(&connect(path, false)?)
}

pub(crate) fn read_links(db: &rusqlite::Connection) -> Result<Value> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='take_links')",
        [],
        |r| r.get(0),
    )?;
    let mut links = vec![];
    if exists {
        let mut q = db.prepare("SELECT name,identity,base,child FROM take_links ORDER BY rowid")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            let name = row.get::<_, String>(0)?;
            sibling(&name)?;
            links.push(json!({"name":name,"identity":row.get::<_,String>(1)?,"base":row.get::<_,String>(2)?,"child":row.get::<_,bool>(3)?}));
        }
    }
    Ok(json!(links))
}

/// The score checkpoint already exists before registration. On a race
/// both standalone projects survive and the caller receives an error.
pub fn link_take(parent: &Path, expected: &str, child: &Path, created: &str) -> Result<()> {
    ensure!(
        root(parent)? == root(child)? && parent != child,
        "Choose distinct siblings"
    );
    let name = |path: &Path| -> Result<String> {
        let s = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("Missing take name")?;
        sibling(s)?;
        Ok(s.to_owned())
    };
    let mut db = connect(parent, true)?;
    db.execute(
        "ATTACH DATABASE ? AS other",
        [child.to_str().context("Take path")?],
    )?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (id, seq) = store::head(&tx)?;
    let (peer, count): (String, u64) = tx.query_row(
        "SELECT identity,(SELECT count(*) FROM other.changes) FROM other.workspace",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        expected == format!("{id}.{seq}") && created == format!("{peer}.0") && count == 0,
        "Take changed during registration. Both workspaces remain available."
    );
    for (schema, file, identity, is_child) in
        [("main", child, peer, true), ("other", parent, id, false)]
    {
        tx.execute_batch(&format!("CREATE TABLE IF NOT EXISTS {schema}.take_links(name TEXT NOT NULL, identity TEXT PRIMARY KEY, base TEXT NOT NULL, child INTEGER NOT NULL)"))?;
        tx.execute(
            &format!("INSERT INTO {schema}.take_links VALUES(?,?,?,?)"),
            params![name(file)?, identity, expected, is_child],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Use the immutable, verified origin, never the movable Undo cursor.
pub fn take_base(path: &Path, expected: &str) -> Result<Value> {
    let (v, _, base) = read_base(path, 0)?;
    ensure!(v["token"] == expected, "Take changed during comparison");
    Ok(base)
}
