//! One writer and follower per session. Never touch SQLite on the control thread.
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Group {
    pub id: String,
    pub edits: Vec<Value>,
    pub inverse: Vec<Value>,
    pub sequence: u64,
    pub changes_solo: bool,
}
#[derive(Default)]
pub struct History {
    // The latest competing write per literal score object. Unknown structure
    // fences every older operation, even if a later edit restores the value.
    fence: u64,
    touched: BTreeMap<(String, String), u64>,
    solo: u64,
    soloed: BTreeSet<String>,
    pub seen: BTreeSet<String>,
    pub undo: Vec<Group>,
    pub redo: Vec<Group>,
}
fn soloed(tracks: &Value) -> BTreeSet<String> {
    tracks
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, row)| row["solo"] == true)
        .map(|(key, _)| key.clone())
        .collect()
}
impl History {
    // Compare solo membership at transaction boundaries. A whole-row
    // replacement may preserve a solo, clear it, or create an ordinary
    // backing track. A missing flag and an explicit false sound the same.
    fn apply_solos(&mut self, edits: &[Value]) -> bool {
        let mut before = BTreeMap::new();
        for e in edits {
            let p = &e["path"];
            if p[0] != "tracks" {
                continue;
            }
            let Some(key) = p[1].as_str() else {
                // A structural replacement already fences all older groups.
                self.soloed = soloed(&e["value"]);
                continue;
            };
            let enabled = if p.get(2).is_none() {
                e["value"]["solo"] == true
            } else if p[2] == "solo" {
                e["value"] == true
            } else {
                continue;
            };
            before
                .entry(key)
                .or_insert_with(|| self.soloed.contains(key));
            if enabled {
                self.soloed.insert(key.into());
            } else {
                self.soloed.remove(key);
            }
        }
        before
            .into_iter()
            .any(|(key, old)| self.soloed.contains(key) != old)
    }
    pub fn availability(&self) -> (bool, bool) {
        (
            self.undo.last().is_some_and(|g| self.eligible(g)),
            self.redo.last().is_some_and(|g| self.eligible(g)),
        )
    }
    pub fn observe(&mut self, edits: &[Value], seq: u64) {
        if self.apply_solos(edits) {
            self.solo = seq;
        }
        for e in edits {
            if !crate::score::supported(e) && !crate::score::visual(e) {
                self.fence = seq;
                continue;
            }
            let p = &e["path"];
            self.touched.insert(
                (p[0].as_str().unwrap().into(), p[1].as_str().unwrap().into()),
                seq,
            );
        }
    }
    pub fn eligible(&self, g: &Group) -> bool {
        self.fence < g.sequence
            && (!g.changes_solo || self.solo < g.sequence)
            && g.edits.iter().all(|edit| {
                let p = &edit["path"];
                self.touched
                    .get(&(p[0].as_str().unwrap().into(), p[1].as_str().unwrap().into()))
                    .is_none_or(|seq| *seq < g.sequence)
            })
    }
    pub fn reject(&mut self, action: &str, redo: Vec<Group>, inverse: &[Value]) {
        self.apply_solos(inverse);
        match action {
            "undo" => self.undo.push(self.redo.pop().unwrap()),
            "redo" => self.redo.push(self.undo.pop().unwrap()),
            _ => {
                self.undo.pop();
                self.redo = redo;
            }
        }
    }

    pub fn advance(&mut self, action: &str, mut group: Group) {
        group.changes_solo = self.apply_solos(if action == "undo" {
            &group.inverse
        } else {
            &group.edits
        });
        match action {
            "undo" => {
                self.undo.pop();
                self.redo.push(group)
            }
            "redo" => {
                self.redo.pop();
                self.undo.push(group)
            }
            _ => {
                self.redo.clear();
                self.undo.push(group)
            }
        }
    }
}

pub struct Request {
    pub gesture: String,
    pub generation: u64,
    pub expected: u64,
    pub id: String,
    pub action: String,
    pub group: Group,
}

enum Work {
    Write(Request),
    Reload(u64),
}

pub enum Event {
    Links(Value),
    Saved(String, u64),
    External(Vec<Vec<Value>>, u64, Option<History>),
    Reset(Value, History),
    Failed(String),
    Fatal(String),
}

struct Db {
    links: Value,
    playlist: bool,
    routed_backing: bool,
    live_parameters: BTreeSet<(String, String)>,
    path: PathBuf,
    actor: String,
    identity: String,
    seq: u64,
    generation: u64,
}

// SQLite's read-only connection can observe a rollback journal during
// the short interval in which a peer releases its lock. Retry just that
// read on this background worker. Never retry a write or a stale token.
pub(crate) fn needs_rollback(e: &anyhow::Error) -> bool {
    e.downcast_ref::<rusqlite::Error>()
        .and_then(|err| err.sqlite_error())
        .is_some_and(|err| err.extended_code == rusqlite::ffi::SQLITE_READONLY_ROLLBACK)
}
pub(crate) fn retry_journal<T>(mut read: impl FnMut() -> Result<T>) -> Result<T> {
    for _ in 0..5 {
        match read() {
            Err(ref e) if needs_rollback(e) => {
                thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
    read()
}

#[test]
fn retry_only_a_transient_rollback_read() {
    let failure = |code| {
        anyhow::Error::from(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        ))
    };
    let mut reads = 0;
    retry_journal(|| {
        reads += 1;
        if reads == 1 {
            Err(failure(rusqlite::ffi::SQLITE_READONLY_ROLLBACK))
        } else {
            Ok(())
        }
    })
    .unwrap();
    assert_eq!(reads, 2);
    let mut denied = 0;
    let read: Result<()> = retry_journal(|| {
        denied += 1;
        Err(failure(rusqlite::ffi::SQLITE_READONLY))
    });
    assert!(read.is_err());
    assert_eq!(denied, 1);
}

pub(crate) const SCHEMA: &str = "philoop.workspace/1";
pub(crate) const APP_ID: u32 = u32::from_be_bytes(*b"PHLP");
pub(crate) const VERSION: u32 = 1;

// Even a read-only SQLite connection can create WAL sidecars. Inspect the
// file first, without asking SQLite to interpret a foreign journal.
pub(crate) fn check_header(path: &Path) -> Result<()> {
    use std::io::Read;
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        ensure!(
            matches!(std::fs::symlink_metadata(&sidecar), Err(e) if e.kind()==std::io::ErrorKind::NotFound),
            "Unexpected {suffix} file beside a DELETE-mode workspace"
        );
    }
    let mut header = [0; 100];
    let mut file = std::fs::File::open(path)?;
    file.read_exact(&mut header)?;
    ensure!(
        &header[..16] == b"SQLite format 3\0"
            && header[18..20] == [1, 1]
            && header[60..64] == VERSION.to_be_bytes()
            && header[68..72] == APP_ID.to_be_bytes(),
        "Unsupported workspace or journal format. Expected {SCHEMA}"
    );
    Ok(())
}

// Recheck after opening and when reading the head under the transaction.
pub(crate) fn check_schema(db: &Connection, name: &str) -> Result<()> {
    let pragma =
        |key: &str| db.query_row(&format!("PRAGMA {name}.{key}"), [], |r| r.get::<_, u32>(0));
    ensure!(
        pragma("application_id")? == APP_ID && pragma("user_version")? == VERSION,
        "Expected {SCHEMA}"
    );
    crate::workspace::admission::schema(db, name)
}

pub(crate) fn head(db: &Connection) -> Result<(String, u64)> {
    check_schema(db, "main")?;
    Ok(db.query_row(
        "SELECT identity,COALESCE((SELECT MAX(sequence) FROM changes),0) FROM workspace",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

fn history(db: &Connection, actor: &str, last: u64) -> Result<History> {
    let mut h = History::default();
    // Seed replay from the original checkpoint, not today's cursor. Only
    // extract solo IDs on this cold path, even for a very large initial score.
    let mut initial = db.prepare(
        "SELECT t.key FROM history h, json_each(h.score,'$.tracks') t
        WHERE h.position=0 AND json_extract(t.value,'$.solo')=1",
    )?;
    h.soloed = initial
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut query = db.prepare(
        "SELECT c.sequence,c.edits,o.action,o.id,o.target,o.inverse
         FROM changes c LEFT JOIN operations o ON c.sequence=o.sequence AND o.actor=?
         WHERE c.sequence<=? ORDER BY c.sequence",
    )?;
    let mut rows = query.query(params![actor, last])?;
    let mut expected = 0;
    while let Some(row) = rows.next()? {
        expected += 1;
        ensure!(
            row.get::<_, u64>(0)? == expected,
            "gap in workspace history"
        );
        let edits: Vec<Value> = serde_json::from_str(&row.get::<_, String>(1)?)?;
        if let Some(action) = row.get::<_, Option<String>>(2)? {
            h.seen.insert(row.get(3)?);
            let target: String = row.get(4)?;
            let group = match action.as_str() {
                "undo" => h.undo.last().context("missing undo target")?.clone(),
                "redo" => h.redo.last().context("missing redo target")?.clone(),
                _ => Group {
                    id: row.get(3)?,
                    edits,
                    inverse: serde_json::from_str(&row.get::<_, String>(5)?)?,
                    sequence: expected,
                    changes_solo: false,
                },
            };
            ensure!(
                group.id == target && h.eligible(&group),
                "mismatched operation history"
            );
            h.advance(&action, group);
        } else {
            h.observe(&edits, expected);
        }
    }
    ensure!(expected == last, "incomplete history");
    Ok(h)
}

impl Db {
    fn connect(&self, write: bool) -> Result<Connection> {
        let db = crate::workspace::admission::open(&self.path, write)?;
        db.busy_timeout(Duration::from_secs(6))?;
        Ok(db)
    }
    fn load(&mut self) -> Result<(Value, History)> {
        let data = crate::workspace::load(&self.path)?;
        let mut db = self.connect(false)?;
        let tx = db.transaction()?;
        let (identity, seq) = head(&tx)?;
        ensure!(
            self.identity.is_empty() || self.identity == identity,
            "workspace replaced"
        );
        // Other writers may advance the head during expensive verification.
        // Keep the imported token and follow its suffix, never relabel the snapshot.
        let imported = data["token"]
            .as_str()
            .and_then(|s| s.strip_prefix(&format!("{identity}.")))
            .context("workspace replaced during verification")?
            .parse::<u64>()?;
        ensure!(
            imported <= seq,
            "workspace history rewound during verification"
        );
        self.playlist = data["score"].get("playlist").is_some();
        self.identity = identity;
        self.seq = imported;
        self.live_parameters.clear();
        for kind in ["instruments", "effects"] {
            for (id, n) in crate::arrange::rows(&data["score"], kind)? {
                if crate::score::live_parameters(kind, n) {
                    self.live_parameters.insert((kind.into(), id.clone()));
                }
            }
        }
        let backing = &data["score"]["tracks"]["backing"];
        self.routed_backing =
            backing.get("instruments").is_some() || backing.get("effects").is_some();
        let h = if self.playlist {
            crate::workspace::reversal::groups(
                &tx,
                &self.identity,
                imported,
                &self.actor,
                &data["score"],
            )?
        } else if imported == 0 {
            History {
                soloed: soloed(&data["score"]["tracks"]),
                ..History::default()
            }
        } else {
            history(&tx, &self.actor, imported)?
        };
        Ok((data, h))
    }

    fn write(&mut self, req: &Request) -> Result<()> {
        let mut db = self.connect(true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (identity, seq) = head(&tx)?;
        ensure!(
            identity == self.identity && seq == req.expected && seq == self.seq,
            "stale workspace token"
        );
        let verified = crate::workspace::admission::verify(&self.path, &tx, 0, None)?;
        let cursor: i64 = tx.query_row("SELECT cursor FROM workspace", [], |r| r.get(0))?;
        ensure!(
            !crate::workspace::protected(&tx)?,
            "Main is protected. Edit a take."
        );
        let g = &req.group;
        let (edits, inverse) = if req.action == "undo" {
            (&g.inverse, &g.edits)
        } else {
            (&g.edits, &g.inverse)
        };
        if self.playlist && req.action != "edit" {
            let stacks =
                crate::workspace::reversal::stacks(&tx, &identity, seq, Some(&self.actor))?;
            ensure!(
                stacks[usize::from(req.action == "redo")].last() == Some(&g.id),
                "take history changed"
            );
            let checked =
                crate::workspace::reversal::resolve(&tx, &identity, seq, &g.id, &verified.score)?;
            ensure!(checked == *edits, "take inverse changed");
        }
        let encoded = serde_json::to_string(edits)?;
        // Targeted Undo/Redo are conditional inverse edits. Never move the
        // global cursor backwards over another editor's disjoint operation.
        tx.execute("DELETE FROM history WHERE position>?", [cursor])?;
        let position = cursor + 1;
        ensure!(
            tx.execute(
                "INSERT INTO history VALUES (?,?,?)",
                params![position, seq + 1, encoded]
            )? == 1,
            "history rejected"
        );
        ensure!(
            tx.execute("UPDATE workspace SET cursor=?", [position])? == 1,
            "workspace missing"
        );
        let next = seq + 1;
        ensure!(
            tx.execute(
                "INSERT INTO changes(sequence,action,actor,gesture,edits) VALUES(?,?,?,?,?)",
                params![
                    next,
                    if self.playlist { "edit" } else { &req.action },
                    self.actor,
                    req.gesture,
                    encoded
                ]
            )? == 1,
            "change rejected"
        );
        ensure!(
            tx.execute(
                "INSERT INTO operations VALUES(?,?,?,?,?,?,?)",
                params![
                    req.id,
                    next,
                    self.actor,
                    req.action,
                    g.id,
                    encoded,
                    serde_json::to_string(inverse)?
                ]
            )? == 1,
            "receipt rejected"
        );
        if self.playlist {
            if req.action != "edit" {
                crate::workspace::reversal::link(&tx, next, &g.id)?;
            }
            crate::workspace::reversal::record(&tx, next, inverse)?;
        }
        tx.commit()?;
        self.seq = next;
        Ok(())
    }

    fn follow(&mut self) -> Result<Option<Event>> {
        let mut db = self.connect(false)?;
        let tx = db.transaction()?;
        let (identity, seq) = head(&tx)?;
        ensure!(
            identity == self.identity && seq >= self.seq,
            "workspace replaced"
        );
        if seq == self.seq {
            if self.playlist {
                let links = crate::workspace::read_links(&tx)?;
                if self.links != links {
                    self.links = links.clone();
                    return Ok(Some(Event::Links(links)));
                }
            }
            return Ok(None);
        }
        let mut edits = vec![];
        let mut query = tx.prepare(
            "SELECT sequence,edits,actor FROM changes WHERE sequence>? ORDER BY sequence",
        )?;
        let mut rows = query.query([self.seq])?;
        let mut expected = self.seq;
        let mut same_actor = false;
        while let Some(row) = rows.next()? {
            expected += 1;
            ensure!(row.get::<_, u64>(0)? == expected, "gap in history");
            same_actor |= row.get::<_, String>(2)? == self.actor;
            let batch: Vec<Value> = serde_json::from_str(&row.get::<_, String>(1)?)?;
            if batch.iter().any(|e| {
                let p = &e["path"];
                (!crate::score::supported(e) && !crate::score::visual(e))
                    || (matches!(p[0].as_str(), Some("instruments" | "effects"))
                        && !self.live_parameters.contains(&(
                            p[0].as_str().unwrap().to_owned(),
                            p[1].as_str().unwrap().to_owned(),
                        )))
                    || (self.routed_backing
                        && e["path"][0] == "tracks"
                        && e["path"].get(2).is_none())
            }) {
                drop(rows);
                drop(query);
                drop(tx);
                let (data, h) = self.load()?;
                return Ok(Some(Event::Reset(data, h)));
            }
            edits.push(batch);
        }
        ensure!(expected == seq, "incomplete history");
        let h = if self.playlist {
            let v = crate::workspace::admission::verify(&self.path, &tx, 0, None)?;
            Some(crate::workspace::reversal::groups(
                &tx,
                &identity,
                seq,
                &self.actor,
                &v.score,
            )?)
        } else {
            same_actor
                .then(|| history(&tx, &self.actor, seq))
                .transpose()?
        };
        self.seq = seq;
        Ok(Some(Event::External(edits, seq, h)))
    }
    fn run(&mut self, rx: Receiver<Work>, tx: &Sender<Event>, watch: &Watch) -> Result<()> {
        let mut verified = self.seq;
        loop {
            let event = match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Work::Reload(seq)) => {
                    // A structural reset can already be in flight. Avoid
                    // invalidating edits made against that verified snapshot.
                    if verified >= seq {
                        continue;
                    }
                    self.generation += 1;
                    let (data, h) = self.load()?;
                    Event::Reset(data, h)
                }
                Ok(Work::Write(req)) => {
                    if req.generation != self.generation {
                        continue;
                    }
                    match self.write(&req) {
                        Ok(()) => Event::Saved(req.id, self.seq),
                        Err(error) => {
                            self.generation += 1;
                            watch.changed(self.generation);
                            if tx
                                .send(Event::Failed(format!("operation {}: {error:#}", req.id)))
                                .is_err()
                            {
                                return Ok(());
                            }
                            let (data, h) = self.load()?;
                            Event::Reset(data, h)
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let Some(event) = retry_journal(|| self.follow())? else {
                        continue;
                    };
                    // A linked alternative changes the menu, never the score.
                    if !matches!(event, Event::Links(_)) {
                        self.generation += 1;
                    }
                    event
                }
            };
            if matches!(event, Event::Reset(..)) {
                verified = self.seq;
            }
            if matches!(event, Event::Reset(..) | Event::External(..)) {
                watch.changed(self.generation);
            }
            let _ = tx.send(event);
        }
    }
}

// The serial owner can be busy priming a late selection while the workspace
// follower observes a different score. Cancel that start without touching
// either the live graph or the UI. The lock is never held while priming.
#[derive(Clone, Default)]
struct Watch(Arc<Mutex<Preparation>>);
#[derive(Default)]
struct Preparation {
    generation: u64,
    active: Option<(crate::Stop, u64)>,
}
impl Watch {
    fn changed(&self, generation: u64) {
        let mut state = self.0.lock().unwrap();
        state.generation = generation;
        if let Some((stop, epoch)) = state.active.take() {
            if stop.epoch() == epoch {
                stop.stop();
            }
        }
    }
}
pub struct Priming(Arc<Mutex<Preparation>>);
impl Drop for Priming {
    fn drop(&mut self) {
        self.0.lock().unwrap().active = None;
    }
}

pub struct Store {
    watch: Watch,
    path: PathBuf,
    pub rx: Receiver<Event>,
    tx: Option<Sender<Work>>,
    worker: Option<thread::JoinHandle<()>>,
    pub generation: u64,
    pub seq: u64,
    identity: String,
}
impl Drop for Store {
    fn drop(&mut self) {
        // Closing is a cold operation. Drain released writes and close SQLite
        // before callers move, reopen or remove a workspace.
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Store {
    pub fn priming(&self, stop: crate::Stop, epoch: u64) -> Result<Priming> {
        let mut state = self.watch.0.lock().unwrap();
        ensure!(
            state.generation == self.generation,
            "workspace changed, poll before playing a selection"
        );
        state.active = Some((stop, epoch));
        Ok(Priming(self.watch.0.clone()))
    }
    pub fn enqueue(&self, req: Request) -> bool {
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.send(Work::Write(req)).is_ok())
    }
    pub fn reload(&self, sequence: u64) {
        if let Some(tx) = &self.tx {
            // If the thread has exited, it has already reported a fatal error.
            let _ = tx.send(Work::Reload(sequence));
        }
    }
    pub fn receipt(&self, id: &str) -> Result<Value> {
        let db = crate::workspace::connect(&self.path, false)?;
        let tx = db.unchecked_transaction()?;
        ensure!(head(&tx)?.0 == self.identity, "workspace replaced");
        let mut q = tx.prepare("SELECT sequence,action,actor,target FROM operations WHERE id=?")?;
        let mut rows = q.query([id])?;
        if let Some(r) = rows.next()? {
            return Ok(
                serde_json::json!({"operation":id,"token":format!("{}.{}",self.identity,r.get::<_,u64>(0)?),"action":r.get::<_,String>(1)?,"actor":r.get::<_,String>(2)?,"target":r.get::<_,String>(3)?}),
            );
        }
        Ok(Value::Null)
    }
    // Called only at a file-only client command boundary. A successful
    // commit may precede its channel notification. Admit precisely the
    // current writer's matching prefix, never intervening peer changes.
    pub fn monitor_head(
        &self,
        pending: &std::collections::VecDeque<crate::Pending>,
    ) -> Result<String> {
        let db = crate::workspace::connect(&self.path, false)?;
        db.busy_timeout(Duration::ZERO)?;
        db.execute_batch("PRAGMA trusted_schema=OFF")?;
        let tx = db.unchecked_transaction()?;
        let (identity, seq) = head(&tx)?;
        ensure!(
            identity == self.identity
                && (self.seq..=self.seq + pending.len() as u64).contains(&seq),
            "Monitor revision changed"
        );
        for (index, p) in pending.iter().take((seq - self.seq) as usize).enumerate() {
            let (id, text): (String, String) = tx.query_row(
                "SELECT id,edits FROM operations WHERE sequence=?",
                [self.seq + index as u64 + 1],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure!(
                id == p.id && serde_json::from_str::<Vec<Value>>(&text)? == p.edits,
                "Another writer changed the monitor revision"
            );
        }
        Ok(format!("{identity}.{seq}"))
    }
    pub fn receipt_id(&self, seq: u64) -> String {
        format!("{}.{seq}", self.identity)
    }
    pub fn token(&self) -> String {
        format!("{}.{}", self.identity, self.seq)
    }
    pub fn open(path: &Path, actor: &str) -> Result<(Self, Value, History)> {
        if actor.trim().is_empty() {
            bail!("empty actor")
        }
        let mut db = Db {
            links: Value::Null,
            playlist: false,
            routed_backing: false,
            live_parameters: BTreeSet::new(),
            path: path.to_owned(),
            actor: actor.to_string(),
            identity: String::new(),
            seq: 0,
            generation: 0,
        };
        let (data, h) = db.load()?;
        let (tx, requests) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        let mut store = Self {
            watch: Watch::default(),
            path: path.into(),
            rx,
            tx: Some(tx),
            worker: None,
            generation: 0,
            seq: db.seq,
            identity: db.identity.clone(),
        };
        let watch = store.watch.clone();
        store.worker = Some(
            thread::Builder::new()
                .name("philoop-workspace".into())
                .spawn(move || {
                    if let Err(e) = db.run(requests, &events, &watch) {
                        watch.changed(u64::MAX);
                        let _ = events.send(Event::Fatal(format!("{e:#}")));
                    }
                })?,
        );
        Ok((store, data, h))
    }
}
