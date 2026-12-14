//! One Endpin owner per workspace. Nothing here waits on the authoring pipe.
//! Stop bypasses both queues, including during cold open and output admission.
use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use endpin_session::{Output, Session, Stop};
use roomful::starter;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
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
    pub ready: bool,
    pub upgrade_required: bool,
    save_serial: u64,
    // This flag lives for the duration of one queued/active pre-roll only.
    // It never represents ordinary playback or playback after an edit.
    priming: Option<Arc<AtomicBool>>,
    pub invalidated_at: Option<u64>,
    pub last_start: u64,
}

type Inspect = Box<dyn FnOnce(&mut Session) + Send>;

fn needs_history(input: &Value) -> bool {
    input["op"] == "seek"
        || (input["op"] == "play"
            && (input.get("visits").is_some() || input["frame"].as_u64().unwrap_or(0) > 0))
}
struct Request {
    input: Value,
    epoch: u64,
    generation: u64,
    serial: u64,
    sent: Instant,
    inspect: Option<Inspect>,
    priming: Option<Arc<AtomicBool>>,
}

pub struct Change {
    pub kind: String,
    pub id: String,
    pub object: Value,
}

#[derive(Default)]
pub struct Update {
    pub upgrade: Option<crate::upgrade::Review>,
    pub generation: u64,
    pub serial: u64,
    pub status: Value,
    pub changes: Vec<Change>,
    pub created: Vec<String>,
    pub external: bool,
    pub reset: bool,
    pub error: Option<String>,
    pub notice: Option<(u64, String)>,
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
        grants: roomful::Grants,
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
            match Session::open_native(&path, &actor, handle.clone()) {
                Ok(session) => {
                    Worker::new(session, handle, output, journal, grants).run(token, rx, emit)
                }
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
            ready: false,
            upgrade_required: false,
            save_serial: 0,
            priming: None,
            invalidated_at: None,
            last_start: 0,
        }
    }

    pub fn send(&mut self, input: Value) -> Result<()> {
        let serial = self.sent + 1;
        if matches!(input["op"].as_str(), Some("play" | "seek" | "play_file")) {
            self.last_start = serial;
        }
        let selection = needs_history(&input);
        let priming = selection.then(|| Arc::new(AtomicBool::new(true)));
        if selection {
            self.priming = priming.clone();
        }
        let durable = matches!(
            input["op"].as_str(),
            Some(
                "track"
                    | "notes"
                    | "note"
                    | "clip"
                    | "erase"
                    | "nudge"
                    | "undo"
                    | "redo"
                    | "upgrade_choice"
            )
        ) && input["preview"] != true;
        self.tx
            .send(Request {
                input,
                epoch: self.stop.epoch(),
                generation: self.generation,
                serial,
                sent: Instant::now(),
                inspect: None,
                priming,
            })
            .map_err(|_| anyhow::anyhow!("The session closed. Reopen this song."))?;
        if durable {
            self.save_serial = serial;
        }
        self.sent = serial;
        Ok(())
    }
    pub fn preparing(&self) -> bool {
        self.priming
            .as_ref()
            .is_some_and(|p| p.load(Ordering::Acquire))
    }
    pub fn cancel_priming(&self) -> bool {
        if self
            .priming
            .as_ref()
            .is_some_and(|p| p.swap(false, Ordering::AcqRel))
        {
            self.stop.stop();
            true
        } else {
            false
        }
    }
    pub fn stop(&self) {
        if let Some(p) = &self.priming {
            p.store(false, Ordering::Release);
        }
        self.stop.stop();
    }
    pub fn epoch(&self) -> u64 {
        self.stop.epoch()
    }
    pub fn busy(&self) -> bool {
        !self.blocked && (self.received < self.save_serial || self.pending != 0)
    }
    pub fn reviewing(&self) -> bool {
        self.upgrade_required && self.received < self.save_serial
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
                priming: None,
                inspect: Some(Box::new(move |_| block())),
            })
            .unwrap()
    }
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
                priming: None,
                inspect: Some(Box::new(move |s| {
                    let _ = tx.send(inspect(s));
                })),
            })
            .unwrap();
        rx.recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|err| {
                let errors: Vec<_> = self.events.try_iter().filter_map(|u| u.error).collect();
                panic!("session inspection failed ({err}): {errors:?}")
            })
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    grants: roomful::Grants,
    session: Session,
    // Only a legacy workspace needs this cold read. A gesture never queries
    // the filesystem to decide whether to show the approval panel.
    preflight: Option<Result<Arc<Value>>>,
    release: Option<Value>,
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
    fn new(
        session: Session,
        stop: Stop,
        output: Output,
        journal: Journal,
        grants: roomful::Grants,
    ) -> Self {
        Self {
            session,
            grants,
            preflight: None,
            release: None,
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
        self.read_preflight();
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
                    if let Some(inspect) = req.inspect {
                        inspect(&mut self.session);
                        continue;
                    }
                    self.serial = req.serial;
                    update.queued = req.sent.elapsed().max(Duration::from_nanos(1));
                    let pitch = req.input["op"] == "pitch";
                    let file = req.input["op"] == "play_file";
                    let handled = self.handle(req.input, req.generation, req.epoch, &mut update);
                    if let Some(active) = req.priming {
                        active.store(false, Ordering::Release);
                        if req.epoch != self.stop.epoch() {
                            // Superseded during preparation. Ignore the old result and
                            // continue with the next gesture at its captured epoch.
                            self.route = None;
                            continue;
                        }
                    }
                    if let Err(e) = handled {
                        if pitch || (file && !self.touched.is_empty()) {
                            // Reference listening is optional. Preserve a concurrent
                            // pencil stroke, including its original generation.
                            let name = if pitch {
                                "Pitch preview"
                            } else {
                                "WAV playback"
                            };
                            update.notice = Some((req.epoch, format!("{name} unavailable. {e:#}")));
                        } else {
                            if !file {
                                self.cancel();
                                self.generation += 1;
                            }
                            update.error = Some(format!("{e:#}"));
                        }
                    }
                }
                let mut changed = update.queued != Duration::ZERO;
                if tick.elapsed() >= Duration::from_millis(5) || !changed {
                    tick = Instant::now();
                    for receipt in self.session.poll() {
                        changed = true;
                        match receipt["kind"].as_str() {
                            Some("saved") => {
                                self.preflight = None;
                                if let Some(id) = receipt["operation"].as_str() {
                                    update.confirmed.push(id.to_owned());
                                }
                                update.saved = Some(Instant::now());
                            }
                            Some("external" | "reset" | "error") => {
                                self.generation += 1;
                                if self.release.is_some() {
                                    update.upgrade = None;
                                    update.error = Some("The workspace changed. The proposed edit was cancelled. Review the current song before trying again.".into());
                                }
                                self.cancel();
                                self.read_preflight();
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
        self.release = None;
        let _ = self
            .session
            .command(json!({"op":"cancel","version":self.session.status()["version"]}));
        self.touched.clear();
        self.created.clear();
    }

    fn read_preflight(&mut self) {
        self.preflight = (self.session.status()["upgrade_required"] == true)
            .then(|| self.session.preflight().map(Arc::new));
    }

    fn plan(&self) -> Result<Arc<Value>> {
        let plan = self
            .preflight
            .as_ref()
            .context("Reopen the workspace to review the upgrade.")?
            .as_ref()
            .map_err(|e| anyhow::anyhow!("Cannot verify the upgrade. {e:#}"))?;
        ensure!(
            plan["token"] == self.session.status()["token"],
            "The song changed. Review the current version before saving."
        );
        Ok(plan.clone())
    }

    fn decide(&mut self, choice: &Value, update: &mut Update) -> Result<()> {
        // A delayed reply must never approve a later gesture, even on the
        // same version of the same song.
        if !self
            .release
            .as_ref()
            .is_some_and(|cmd| cmd["gesture"] == choice["id"])
        {
            return Ok(());
        }
        let cmd = self.release.take().unwrap();
        if choice["approved"] != true {
            self.cancel();
            return Ok(());
        }
        ensure!(
            cmd["version"] == self.session.status()["version"],
            "The edit has changed. Review the current song."
        );
        let plan = self.plan()?;
        if let Err(err) = self.session.authorize_upgrade(&plan) {
            self.read_preflight();
            return Err(err.context("The upgrade was not approved. Check the current workspace."));
        }
        let result = self.session.command(cmd)?;
        self.accept(result, false, update);
        Ok(())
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

    // Listening belongs to the original request on this session. Never issue
    // another request from display feedback, which can arrive after Stop.
    fn reference(&mut self, input: &Value, epoch: u64, pitch: f64) -> Result<()> {
        if input["reference_epoch"] != epoch
            || self.stop.epoch() != epoch
            || self.route == Some(epoch)
        {
            return Ok(());
        }
        let rate = self.session.status()["rate"]
            .as_u64()
            .context("Missing reference rate")?;
        self.session.prepare_audition(128, self.output)?;
        if self.stop.epoch() == epoch {
            self.session.audition_voice(
                epoch,
                Arc::new(starter::Reference(pitch, rate)),
                rate * 18 / 100,
            )?;
        }
        Ok(())
    }

    fn handle(
        &mut self,
        input: Value,
        generation: u64,
        epoch: u64,
        update: &mut Update,
    ) -> Result<()> {
        let op = input["op"].as_str().context("Missing action")?;
        if op == "upgrade_choice" {
            if self.generation == generation {
                self.decide(&input, update)?;
            }
            return Ok(());
        }
        if self.release.is_some() && !matches!(op, "play" | "seek" | "repeat") {
            // Input already in flight when the confirmation appeared cannot
            // replace its gesture. Stop always bypasses this queue.
            return Ok(());
        }
        if op == "cancel" {
            self.cancel();
            return Ok(());
        }
        if matches!(op, "play" | "seek" | "repeat" | "pitch" | "play_file") {
            if epoch != self.stop.epoch() {
                return Ok(());
            }
            if matches!(op, "play" | "play_file" | "seek") {
                self.route = Some(epoch)
            }
            ensure!(
                self.generation == generation,
                "Song changed. Review the selection before playing."
            );
            if op == "pitch" {
                let pitch = input["pitch"].as_f64().context("Missing reference pitch")?;
                return self.reference(&input, epoch, pitch);
            }
            if op == "play_file" {
                self.session.prepare_audition(128, self.output)?;
            } else if !self.session.prepared() {
                self.session
                    .prepare(128, self.output, self.grants.registry())
                    .context("Cannot start song playback")?;
            }
            if epoch != self.stop.epoch() {
                return Ok(());
            }
            let mut cmd = input;
            cmd["epoch"] = json!(epoch);
            if cmd["op"] == "play" || cmd["op"] == "seek" {
                // Resolve the current session version only on this serial owner.
                let state = self.session.status();
                cmd["context"] = json!(true);
                cmd["version"] = state["version"].clone();
                cmd["expected"] = state["token"].clone();
            }
            match cmd["op"].as_str().unwrap() {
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
        let mut reference_pitch = None;
        let mut cmd = if matches!(op, "undo" | "redo") {
            // Bind to the latest accepted group on this serial owner, including
            // releases queued before Undo but not yet acknowledged by the UI.
            json!({"op":op,"version":version,"target":state[format!("{op}_target")],"gesture":Uuid::new_v4().to_string()})
        } else {
            let edits = if op == "nudge" {
                self.nudge(&input, &state, &mut reference_pitch)?
            } else {
                self.edits(&input)?
            };
            json!({"op":if preview {"audition"}else{"commit"},"version":version,"gesture":input["gesture"],"edits":edits})
        };
        let result = if state["upgrade_required"] == true && !preview {
            // Keep the exact release audible while the choice is open,
            // including the last pointer movement and click-only edits.
            if cmd["op"] == "commit" {
                cmd["op"] = json!("audition");
                let heard = self.session.command(cmd.clone())?;
                self.collect(&heard);
                cmd["version"] = heard["version"].clone();
                cmd["op"] = json!("commit");
            }
            match self.session.command(cmd.clone()) {
                Err(e) if e.is::<endpin_session::UpgradeRequired>() => {
                    update.upgrade = Some(crate::upgrade::Review {
                        id: cmd["gesture"].as_str().context("Missing gesture")?.into(),
                        plan: self.plan()?,
                    });
                    self.release = Some(cmd);
                    None
                }
                other => Some(other?),
            }
        } else {
            Some(self.session.command(cmd)?)
        };
        if let Some(result) = result {
            self.accept(result, preview, update);
        }
        if let Some(pitch) = reference_pitch {
            if let Err(e) = self.reference(&input, epoch, pitch) {
                // A failed optional tone cannot invalidate the note change.
                update.notice = Some((epoch, format!("Pitch preview unavailable. {e:#}")));
            }
        }
        Ok(())
    }

    fn accept(&mut self, result: Value, preview: bool, update: &mut Update) {
        if let Some(id) = result["operation"].as_str() {
            self.journal.0.lock().unwrap().insert(id.to_owned());
        }
        self.collect(&result);
        if !preview {
            self.resolve(update)
        }
    }

    /// Resolve each keypress against the last accepted intent, even when the
    /// display or durable writer is several keypresses behind.
    fn nudge(
        &self,
        input: &Value,
        state: &Value,
        reference_pitch: &mut Option<f64>,
    ) -> Result<Vec<Value>> {
        let kind = input["kind"].as_str().context("Missing nudge target")?;
        let frames = state["frames"].as_u64().context("Missing duration")?;
        let mut dx = input["dx"].as_i64().context("Missing offset")?;
        let mut dy = input["dy"].as_i64().context("Missing interval")?;
        let mut group = Vec::new();
        for key in input["ids"].as_array().context("Missing selection")? {
            let id = key.as_str().context("Invalid selection")?;
            let object = self.session.object(kind, id);
            let [left, right]: [u64; 2] = serde_json::from_value(object["span"].clone())
                .context("The selection changed before this adjustment.")?;
            dx = dx.clamp(-(left as i64), (frames - right) as i64);
            let pitch = object["value"]["pitch"].as_i64().unwrap_or_default();
            dy = dy.clamp(-pitch, 127 - pitch);
            group.push((id, object, left, right, pitch));
        }
        let mut edits = vec![];
        for (id, object, left, right, pitch) in group {
            if dx != 0 {
                let span = self.session.retime(
                    &object["value"]["span"],
                    [
                        left.saturating_add_signed(dx),
                        right.saturating_add_signed(dx),
                    ],
                )?;
                edits.push(json!({"path":[kind,id,"span"],"value":span}));
            }
            if dy != 0 && kind == "notes" {
                reference_pitch.get_or_insert((pitch + dy) as f64);
                edits.push(json!({"path":[kind,id,"pitch"],"value":pitch+dy}));
            }
        }
        Ok(edits)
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
