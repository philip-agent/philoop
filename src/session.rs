//! One Endpin owner per workspace. Nothing here waits on the authoring pipe.
//! Stop bypasses both queues, including during cold open and output admission.
use crate::{bridge, starter};
use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use endpin_session::{Output, Session, Stop};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

/// Operation IDs survive a dropped reply and reconnect for this window.
/// The worker adds accepted IDs. The UI removes only acknowledged IDs.
/// Never replay an uncertain edit.
#[derive(Clone, Default)]
pub struct Journal(Arc<std::sync::Mutex<BTreeSet<String>>>);
impl Journal {
    pub fn confirm(&self, ids: Vec<String>) {
        let mut journal = self.0.lock().unwrap();
        for id in ids {
            journal.remove(&id);
        }
    }
    fn recover(&self, s: &Session) -> Result<Vec<String>> {
        let mut ids = self.0.lock().unwrap();
        let mut report = vec![];
        for id in ids.iter() {
            let receipt = s.receipt(id)?;
            report.push(if receipt.is_null() {
                format!("Unconfirmed edit {id}. Check the current score before editing again.")
            } else {
                format!("Verified edit {id} saved in {}", receipt["token"])
            });
        }
        ids.clear();
        Ok(report)
    }
}

pub struct Control {
    #[cfg(test)]
    pub worker: Option<std::thread::JoinHandle<()>>,
    stop: Stop,
    tx: Sender<Request>,
    pub events: Receiver<Update>,
    pub generation: u64,
    pub sent: u64,
    pub received: u64,
    pub pending: usize,
    pub blocked: bool,
    save_serial: u64,
}

#[cfg(test)]
type Inspect = Box<dyn FnOnce(&mut Session) + Send>;

struct Request {
    input: Value,
    epoch: u64,
    generation: u64,
    serial: u64,
    sent: Instant,
    #[cfg(test)]
    inspect: Option<Inspect>,
}

pub struct Change {
    pub kind: String,
    pub id: String,
    pub object: Value,
}

#[derive(Default)]
pub struct Update {
    pub generation: u64,
    pub serial: u64,
    pub status: Value,
    pub changes: Vec<Change>,
    pub created: Vec<String>,
    pub external: bool,
    pub reset: bool,
    pub error: Option<String>,
    pub transport: Option<u64>,
    pub queued: Duration,
    pub recovered: Vec<String>,
    pub saved: Option<Instant>,
    pub confirmed: Vec<String>,
    pub drafts: Value,
}

impl Control {
    pub fn open(
        ctx: egui::Context,
        path: &Path,
        token: String,
        actor: String,
        journal: Journal,
        output: Output,
    ) -> Self {
        let path = path.to_owned();
        let stop = Stop::default();
        let handle = stop.clone();
        let (tx, rx) = mpsc::channel();
        let (events_tx, events) = mpsc::channel();
        let _worker = std::thread::spawn(move || {
            let emit = |event| {
                let ok = events_tx.send(event).is_ok();
                ctx.request_repaint();
                ok
            };
            match Session::open_with_stop(&path, &bridge::python(), &actor, handle.clone()) {
                Ok(session) => Worker::new(session, handle, output, journal).run(token, rx, emit),
                Err(e) => {
                    emit(Update {
                        error: Some(format!("Cannot connect to the workspace. {e:#}")),
                        ..Update::default()
                    });
                }
            }
        });
        Self {
            #[cfg(test)]
            worker: Some(_worker),
            stop,
            tx,
            events,
            generation: 0,
            sent: 0,
            received: 0,
            pending: 0,
            blocked: false,
            save_serial: 0,
        }
    }

    pub fn send(&mut self, input: Value) -> Result<()> {
        let serial = self.sent + 1;
        let durable = matches!(
            input["op"].as_str(),
            Some("track" | "notes" | "note" | "clip" | "erase" | "undo" | "redo")
        ) && input["preview"] != true;
        self.tx
            .send(Request {
                input,
                epoch: self.stop.epoch(),
                generation: self.generation,
                serial,
                sent: Instant::now(),
                #[cfg(test)]
                inspect: None,
            })
            .map_err(|_| anyhow::anyhow!("The session closed. Reopen this song."))?;
        if durable {
            self.save_serial = serial;
        }
        self.sent = serial;
        Ok(())
    }
    pub fn stop(&self) {
        self.stop.stop();
    }
    pub fn epoch(&self) -> u64 {
        self.stop.epoch()
    }
    pub fn busy(&self) -> bool {
        !self.blocked && (self.received < self.save_serial || self.pending != 0)
    }
    #[cfg(test)]
    pub fn block_for_test(&self, block: impl FnOnce() + Send + 'static) {
        self.tx
            .send(Request {
                input: Value::Null,
                epoch: 0,
                generation: 0,
                serial: 0,
                sent: Instant::now(),
                inspect: Some(Box::new(move |_| block())),
            })
            .unwrap()
    }
    #[cfg(test)]
    pub fn inspect<R: Send + 'static>(
        &self,
        inspect: impl FnOnce(&mut Session) -> R + Send + 'static,
    ) -> R {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Request {
                input: Value::Null,
                epoch: 0,
                generation: 0,
                serial: 0,
                sent: Instant::now(),
                inspect: Some(Box::new(move |s| {
                    let _ = tx.send(inspect(s));
                })),
            })
            .unwrap();
        rx.recv_timeout(Duration::from_secs(30)).unwrap()
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    session: Session,
    journal: Journal,
    stop: Stop,
    output: Output,
    generation: u64,
    serial: u64,
    route: Option<u64>,
    // A release can have an empty diff against the last transient.
    touched: BTreeSet<(String, String)>,
    created: Vec<String>,
}

impl Worker {
    fn new(session: Session, stop: Stop, output: Output, journal: Journal) -> Self {
        Self {
            session,
            journal,
            stop,
            output,
            generation: 0,
            serial: 0,
            route: None,
            touched: BTreeSet::new(),
            created: vec![],
        }
    }

    fn run(mut self, token: String, rx: Receiver<Request>, emit: impl Fn(Update) -> bool) {
        let mut update = Update::default();
        match self.journal.recover(&self.session) {
            Ok(report) => update.recovered = report,
            Err(e) => update.error = Some(format!("Could not verify pending edits. {e:#}")),
        }
        if self.session.status()["token"] != token {
            self.generation += 1;
            update.reset = true;
        }
        let mut tick = Instant::now();
        let mut next = None;
        loop {
            update.generation = self.generation;
            update.serial = self.serial;
            update.status = self.session.status();
            update.transport = self.route;
            if self.route.is_some()
                && update.status["starting"] != true
                && update.status["playing"] != true
            {
                self.route = None;
            }
            let active = self.route.is_some();
            let pending = update.status["pending"] != 0;
            if !emit(update) {
                break;
            }
            loop {
                update = Update::default();
                let wait = Duration::from_millis(if pending {
                    2
                } else if active {
                    8
                } else {
                    15
                });
                let req = match next.take().map(Ok).unwrap_or_else(|| rx.recv_timeout(wait)) {
                    Ok(req) => Some(req),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(_) => return,
                };
                if let Some(mut req) = req {
                    // Only replace intermediate motion for this same drag.
                    while req.input["preview"] == true {
                        let Ok(after) = rx.try_recv() else { break };
                        if req.input["gesture"] != after.input["gesture"]
                            || after.input["preview"] != true
                        {
                            next = Some(after);
                            break;
                        }
                        req = after;
                    }
                    #[cfg(test)]
                    if let Some(inspect) = req.inspect {
                        inspect(&mut self.session);
                        continue;
                    }
                    self.serial = req.serial;
                    update.queued = req.sent.elapsed().max(Duration::from_nanos(1));
                    if let Err(e) = self.handle(req.input, req.generation, req.epoch, &mut update) {
                        self.cancel();
                        self.generation += 1;
                        update.error = Some(format!("{e:#}"));
                    }
                }
                let mut changed = update.queued != Duration::ZERO;
                if tick.elapsed() >= Duration::from_millis(5) || !changed {
                    tick = Instant::now();
                    for receipt in self.session.poll() {
                        changed = true;
                        match receipt["kind"].as_str() {
                            Some("saved") => {
                                if let Some(id) = receipt["operation"].as_str() {
                                    update.confirmed.push(id.to_owned());
                                }
                                update.saved = Some(Instant::now());
                            }
                            Some("external" | "reset" | "error") => {
                                self.generation += 1;
                                self.cancel();
                                update.external = true;
                                update.reset |= receipt["kind"] == "reset";
                                if receipt["kind"] == "error" {
                                    update.drafts = receipt["drafts"].clone();
                                    update.error = Some(
                                        receipt["error"]
                                            .as_str()
                                            .unwrap_or("Could not save the change.")
                                            .to_string(),
                                    );
                                }
                                self.collect(&receipt);
                                self.resolve(&mut update);
                            }
                            _ => {}
                        }
                    }
                }
                if changed || active {
                    break;
                }
            }
        }
    }

    fn cancel(&mut self) {
        let _ = self
            .session
            .command(json!({"op":"cancel","version":self.session.status()["version"]}));
        self.touched.clear();
        self.created.clear();
    }

    fn collect(&mut self, result: &Value) {
        if let Some(edits) = result["edits"].as_array() {
            for edit in edits {
                let path = &edit["path"];
                self.touched.insert((
                    path[0].as_str().unwrap_or_default().into(),
                    path[1].as_str().unwrap_or_default().into(),
                ));
            }
        }
    }
    fn resolve(&mut self, update: &mut Update) {
        for (kind, id) in std::mem::take(&mut self.touched) {
            if !matches!(kind.as_str(), "tracks" | "notes" | "clips") || id.is_empty() {
                update.reset = true;
                continue;
            }
            let object = self.session.object(&kind, &id);
            update.changes.push(Change { kind, id, object });
        }
        update.created.append(&mut self.created);
    }

    fn handle(
        &mut self,
        input: Value,
        generation: u64,
        epoch: u64,
        update: &mut Update,
    ) -> Result<()> {
        let op = input["op"].as_str().context("Missing action")?;
        if op == "cancel" {
            self.cancel();
            return Ok(());
        }
        if matches!(op, "play" | "seek" | "repeat" | "pitch" | "play_file") {
            if epoch != self.stop.epoch() {
                return Ok(());
            }
            if matches!(op, "play" | "play_file") {
                self.route = Some(epoch)
            }
            ensure!(
                self.generation == generation,
                "Song changed. Review the selection before playing."
            );
            if !self.session.prepared() {
                self.session
                    .prepare(128, self.output, starter::registry())?;
            }
            if epoch != self.stop.epoch() {
                return Ok(());
            }
            let mut cmd = input;
            cmd["epoch"] = json!(epoch);
            match cmd["op"].as_str().unwrap() {
                "pitch" => {
                    let rate = cmd["rate"].as_u64().unwrap();
                    self.session.audition_voice(
                        epoch,
                        Arc::new(starter::Reference(cmd["pitch"].as_f64().unwrap(), rate)),
                        rate * 18 / 100,
                    )?;
                }
                "play_file" => self.session.audition_wav(
                    epoch,
                    Path::new(cmd["path"].as_str().context("Invalid WAV path")?),
                )?,
                _ => {
                    self.session.command(cmd)?;
                }
            }
            return Ok(());
        }
        ensure!(
            self.generation == generation,
            "Another edit arrived. Check the changed objects and retry."
        );
        let state = self.session.status();
        let version = &state["version"];
        let preview = input["preview"] == true;
        let cmd = if matches!(op, "undo" | "redo") {
            // Bind to the latest accepted group on this serial owner, including
            // releases queued before Undo but not yet acknowledged by the UI.
            json!({"op":op,"version":version,"target":state[format!("{op}_target")],"gesture":Uuid::new_v4().to_string()})
        } else {
            let edits = self.edits(&input)?;
            json!({"op":if preview {"audition"}else{"commit"},"version":version,"gesture":input["gesture"],"edits":edits})
        };
        let result = self.session.command(cmd)?;
        if let Some(id) = result["operation"].as_str() {
            self.journal.0.lock().unwrap().insert(id.to_owned());
        }
        self.collect(&result);
        if !preview {
            self.resolve(update)
        }
        Ok(())
    }

    fn edits(&mut self, input: &Value) -> Result<Vec<Value>> {
        let mut edits = vec![];
        match input["op"].as_str().unwrap() {
            "track" => edits.push(
                json!({"path":["tracks",input["track"],input["field"]],"value":input["value"]}),
            ),
            "erase" => {
                for kind in ["notes", "clips"] {
                    for id in input[kind].as_array().into_iter().flatten() {
                        edits.push(json!({"path":[kind,id]}));
                    }
                }
            }
            "clip" => {
                let id = input["id"].as_str().context("Missing clip")?;
                let old = self.session.object("clips", id);
                let start = input["start"].as_u64().context("Missing start")?;
                let [a, b]: [u64; 2] = serde_json::from_value(old["span"].clone())?;
                let span = self
                    .session
                    .retime(&old["value"]["span"], [start, start + (b - a)])?;
                edits.push(json!({"path":["clips",id,"span"],"value":span}));
            }
            "note" | "notes" => {
                let items = input["items"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(std::slice::from_ref(input));
                let mut new = 0;
                for item in items {
                    let id = item["id"].as_str().context("Missing note ID")?;
                    if item["remove"] == true {
                        edits.push(json!({"path":["notes",id]}));
                    } else if id.is_empty() {
                        if self.created.len() == new {
                            self.created.push(Uuid::new_v4().simple().to_string())
                        }
                        edits.push(json!({"path":["notes",self.created[new]],"value":{"instrument":item["instrument"],"pitch":item["pitch"],"velocity":item["velocity"],"span":item["span"]}}));
                        new += 1;
                    } else {
                        for key in ["pitch", "velocity"] {
                            edits.push(json!({"path":["notes",id,key],"value":item[key]}));
                        }
                        if item["move"] == true {
                            let old = self.session.object("notes", id);
                            let span = self.session.retime(
                                &old["value"]["span"],
                                serde_json::from_value(item["span"].clone())?,
                            )?;
                            edits.push(json!({"path":["notes",id,"span"],"value":span}));
                        }
                    }
                }
                self.created.truncate(new);
            }
            _ => bail!("Unknown edit"),
        }
        Ok(edits)
    }
}
