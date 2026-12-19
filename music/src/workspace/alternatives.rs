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
    let mut links = vec![];
    {
        let mut q = db.prepare("SELECT name,identity,base,child FROM take_links ORDER BY rowid")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            let name = row.get::<_, String>(0)?;
            sibling(&name)?;
            links.push(json!({"name":name,"identity":row.get::<_,String>(1)?,"base":row.get::<_,String>(2)?,"child":row.get::<_,bool>(3)?}));
        }
    }
    if has_pairs(db)? {
        let mut q = db.prepare("SELECT identity,role FROM take_roles")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if let Some(link) = links.iter_mut().find(|v| v["identity"] == id) {
                link["role"] = json!(row.get::<_, String>(1)?);
            }
        }
    }
    if let Some(peer) = links.iter_mut().find(|l| l["role"] == "musician") {
        {
            let mut q =
                db.prepare("SELECT token,page,frame,track,placement FROM take_view WHERE slot=1")?;
            if let Some(r) = q.query([])?.next()? {
                peer["view"] = json!({"token":r.get::<_,String>(0)?,"page":r.get::<_,u64>(1)?,"frame":r.get::<_,u64>(2)?,"track":r.get::<_,Option<String>>(3)?,"placement":r.get::<_,Option<String>>(4)?});
            };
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
    read(child, 0)?;
    let mut db = connect(parent, true)?;
    db.execute(
        "ATTACH DATABASE ? AS other",
        [child.to_str().context("Take path")?],
    )?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (id, seq) = store::head(&tx)?;
    store::check_schema(&tx, "other")?;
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
        tx.execute(
            &format!("INSERT INTO {schema}.take_links VALUES(?,?,?,?)"),
            params![name(file)?, identity, expected, is_child],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Point this workspace's take links at a sibling's new file name, after
/// the folder they share was saved under another name. Identities and
/// bases stay, so each link names the same take. Returns the links changed.
pub fn rename_link(path: &Path, from: &str, to: &str) -> Result<usize> {
    sibling(from)?;
    sibling(to)?;
    let mut db = connect(path, true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE take_links SET name=? WHERE name=?",
        params![to, from],
    )?;
    tx.commit()?;
    Ok(changed)
}

/// Use the immutable, verified origin, never the movable Undo cursor.
pub fn take_base(path: &Path, expected: &str) -> Result<Value> {
    let (v, _, base) = read_base(path, 0)?;
    ensure!(v["token"] == expected, "Take changed during comparison");
    Ok(base)
}

fn has_pairs(db: &rusqlite::Connection) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM take_roles)", [], |r| r.get(0))?)
}

pub(crate) fn protected(db: &rusqlite::Connection) -> Result<bool> {
    Ok(has_pairs(db)?
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM take_roles WHERE role='main')",
            [],
            |r| r.get::<_, bool>(0),
        )?)
}

/// Cross-link two already registered takes. Do not activate protection
/// unless both still start at this exact established revision.
pub fn pair_takes(parent: &Path, expected: &str, parts: [(&Path, &str); 2]) -> Result<()> {
    let mut db = connect(parent, true)?;
    for (schema, (file, _)) in ["player", "idea"].into_iter().zip(parts) {
        ensure!(
            root(parent)? == root(file)? && file.is_file(),
            "Expected sibling"
        );
        read(file, 0)?;
        db.execute(
            &format!("ATTACH DATABASE ? AS {schema}"),
            [file.to_str().context("Take path")?],
        )?;
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(token(&tx)? == expected, "Main changed");
    ensure!(!has_pairs(&tx)? || protected(&tx)?, "Start a pair on main");
    let parent_id = store::head(&tx)?.0;
    let labels = ["musician", "agent"];
    let schemas = ["player", "idea"];

    for (i, (file, created)) in parts.iter().enumerate() {
        let schema = schemas[i];
        store::check_schema(&tx, schema)?;
        let id:String=tx.query_row(&format!("SELECT identity FROM {schema}.workspace WHERE (SELECT count(*) FROM {schema}.changes)=0"),[],|r|r.get(0))?;
        let name = file
            .file_name()
            .and_then(|s| s.to_str())
            .context("Missing take name")?;
        sibling(name)?;
        ensure!(*created==format!("{id}.0") && tx.query_row("SELECT EXISTS(SELECT 1 FROM main.take_links WHERE identity=? AND name=? AND base=? AND child=1)",params![id,name,expected],|r|r.get::<_,bool>(0))?,"Take changed");

        tx.execute(
            &format!("INSERT INTO {schema}.take_roles VALUES(?,'main')"),
            [&parent_id],
        )?;
        let peer = schemas[1 - i];
        tx.execute(
            &format!("INSERT INTO {peer}.take_links VALUES(?,?,?,1)"),
            params![name, id, expected],
        )?;
        for table in ["main", peer] {
            tx.execute(
                &format!("INSERT INTO {table}.take_roles VALUES(?,?)"),
                params![id, labels[i]],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// A single explicitly shared cursor, separate from musical history and
/// published projects. Never store audition edits or the request here.
pub fn show_workspace(
    path: &Path,
    expected: &str,
    page: u64,
    frame: u64,
    track: Option<&str>,
    placement: Option<&str>,
) -> Result<()> {
    let mut db = connect(path, true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(token(&tx)? == expected, "Stale view");
    let links = read_links(&tx)?;
    let has = |role: &str| links.as_array().unwrap().iter().any(|l| l["role"] == role);
    ensure!(
        has("main") && has("musician") && (1..=4).contains(&page),
        "Use a paired agent take and page 1–4"
    );
    tx.execute(
        "INSERT OR REPLACE INTO take_view VALUES(1,?,?,?,?,?)",
        params![expected, page, frame, track, placement],
    )?;
    tx.commit()?;
    Ok(())
}
