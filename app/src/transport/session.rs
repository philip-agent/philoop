use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use philoop_music::{Output, Session, Stop, Superseded, Voice};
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
    pub moved: u64,
    standby_sent: bool,
    save_serial: u64,
}

type Inspect = Box<dyn FnOnce(&mut Worker) + Send>;

struct Request {
    input: Value,
    epoch: u64,
    generation: u64,
    serial: u64,
    sent: Instant,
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
    pub notice: Option<(u64, String)>,
    pub playback_epoch: Option<u64>,
    pub queued: Duration,
    pub recovered: Vec<String>,
    pub saved: Option<Instant>,
    pub confirmed: Vec<String>,
    pub drafts: Value,
    pub levels: Option<philoop_music::Levels>,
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
        let worker = std::thread::spawn(move || {
            let emit = |event| {
                let ok = events_tx.send(event).is_ok();
                ctx.request_repaint();
                ok
            };
            match Session::open_native(&path, &actor, handle.clone()) {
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
            worker: Some(worker),
            stop,
            tx,
            events,
            generation: 0,
            sent: 0,
            received: 0,
            pending: 0,
            blocked: false,
            ready: false,
            moved: 0,
            standby_sent: false,
            save_serial: 0,
        }
    }

    pub(super) fn send(&mut self, input: Value) -> Result<()> {
        let serial = self.sent + 1;
        let durable = matches!(
            input["op"].as_str(),
            Some("track" | "notes" | "note" | "clip" | "erase" | "nudge" | "undo" | "redo")
        ) && input["preview"] != true;
        let moves = matches!(input["op"].as_str(), Some("play" | "seek"));
        self.tx
            .send(Request {
                input,
                epoch: self.stop.epoch(),
                generation: self.generation,
                serial,
                sent: Instant::now(),
                inspect: None,
            })
            .map_err(|_| anyhow::anyhow!("The session closed. Reopen this song."))?;
        if durable {
            self.save_serial = serial;
        }
        if moves {
            self.moved = serial;
        }
        self.sent = serial;
        Ok(())
    }
    pub(super) fn stop(&self) {
        self.stop.stop();
    }
    pub(super) fn standby(&mut self) {
        if !self.standby_sent && self.send(json!({"op":"standby"})).is_ok() {
            self.standby_sent = true;
        }
    }
    pub fn epoch(&self) -> u64 {
        self.stop.epoch()
    }
    pub fn busy(&self) -> bool {
        !self.blocked && (self.received < self.save_serial || self.pending != 0)
    }
    #[cfg(test)]
    pub fn block_for_test(&self, block: impl FnOnce() + Send + 'static) {
        self.on_worker(Box::new(move |_| block()));
    }
    #[cfg(test)]
    pub fn before_start_for_test(&self, block: impl FnOnce() + Send + 'static) {
        self.on_worker(Box::new(move |w| w.before_start = Some(Box::new(block))));
    }
    fn on_worker(&self, inspect: Inspect) {
        self.tx
            .send(Request {
                input: Value::Null,
                epoch: 0,
                generation: 0,
                serial: 0,
                sent: Instant::now(),
                inspect: Some(inspect),
            })
            .unwrap()
    }
    #[cfg(test)]
    pub fn inspect<R: Send + 'static>(
        &self,
        inspect: impl FnOnce(&mut Session) -> R + Send + 'static,
    ) -> R {
        self.with_session(inspect)
    }
    pub(super) fn with_session<R: Send + 'static>(
        &self,
        inspect: impl FnOnce(&mut Session) -> R + Send + 'static,
    ) -> R {
        let (tx, rx) = mpsc::channel();
        self.on_worker(Box::new(move |w| {
            let _ = tx.send(inspect(&mut w.session));
        }));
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

impl Control {
    pub fn close(mut self) {
        self.stop();
        drop(std::mem::replace(&mut self.tx, mpsc::channel().0));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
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
    standby: bool,
    #[cfg(test)]
    before_start: Option<Box<dyn FnOnce() + Send>>,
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
            standby: false,
            #[cfg(test)]
            before_start: None,
            touched: BTreeSet::new(),
            created: vec![],
        }
    }

    fn settle_route(&mut self, status: &Value) {
        let stopped = (status["starting"] != true && status["playing"] != true)
            || self.route.is_some_and(|epoch| epoch != self.stop.epoch());
        if self.route.is_some() && stopped {
            self.route = None;
        }
        self.settle_standby();
    }

    fn settle_standby(&mut self) {
        if self.route.is_none() && std::mem::take(&mut self.standby) && !self.session.prepared() {
            let _ = self
                .session
                .prepare(128, self.output, philoop_music::Registry::default());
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
            update.playback_epoch = self.route;
            self.settle_route(&update.status);
            let active = self.route.is_some();
            if active {
                update.levels = Some(self.session.levels());
            }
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
                    while req.input["jump"] == true {
                        let Ok(after) = rx.try_recv() else { break };
                        if after.input["jump"] != true {
                            next = Some(after);
                            break;
                        }
                        req = after;
                    }
                    if let Some(inspect) = req.inspect {
                        inspect(&mut self);
                        continue;
                    }
                    self.serial = req.serial;
                    update.queued = req.sent.elapsed().max(Duration::from_nanos(1));
                    let pitch = req.input["op"] == "pitch";
                    let note = req.input["op"] == "play_note";
                    let file = req.input["op"] == "play_file";
                    let handled = self.handle(req.input, req.generation, req.epoch, &mut update);
                    if let Err(e) = handled {
                        if pitch || note || (file && !self.touched.is_empty()) {
                            let name = if pitch {
                                "Pitch preview"
                            } else if note {
                                "Note preview"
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
                Arc::new(Reference(pitch, rate)),
                rate * 18 / 100,
            )?;
        }
        Ok(())
    }

    fn play_note(&mut self, input: &Value, epoch: u64) -> Result<()> {
        if input["reference_epoch"] != epoch
            || self.stop.epoch() != epoch
            || self.route == Some(epoch)
        {
            return Ok(());
        }
        let track = input["track"]
            .as_str()
            .context("Missing instrument track")?;
        let note = serde_json::from_value(input["note"].clone()).context("Invalid note")?;
        self.session.prepare_audition(128, self.output)?;
        if self.stop.epoch() == epoch {
            let registry = philoop_music::Registry::default();
            self.session.audition_note(epoch, track, &note, &registry)?;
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
        if op == "ride" {
            return self.session.ride(
                input["phase"].as_str().context("Missing phase")?,
                input["edits"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            );
        }
        if op == "standby" {
            self.standby = true;
            self.settle_standby();
            return Ok(());
        }
        if op == "cancel" {
            self.cancel();
            return Ok(());
        }
        if matches!(
            op,
            "play" | "seek" | "repeat" | "pitch" | "play_note" | "play_file"
        ) {
            if epoch != self.stop.epoch() {
                return Ok(());
            }
            if matches!(op, "play" | "play_file" | "seek") {
                self.route = Some(epoch)
            }
            ensure!(
                self.generation == generation || input["jump"] == true,
                "Song changed. Review the selection before playing."
            );
            if op == "pitch" {
                let pitch = input["pitch"].as_f64().context("Missing reference pitch")?;
                return self.reference(&input, epoch, pitch);
            }
            if op == "play_note" {
                return self.play_note(&input, epoch);
            }
            if op == "play_file" {
                self.session.prepare_audition(128, self.output)?;
            } else if !self.session.prepared() {
                self.session
                    .prepare(128, self.output, philoop_music::Registry::default())
                    .context("Cannot start song playback")?;
            }
            if epoch != self.stop.epoch() {
                return Ok(());
            }
            let mut cmd = input;
            cmd["epoch"] = json!(epoch);
            #[cfg(test)]
            if let Some(block) = self.before_start.take() {
                block();
            }
            let start = match cmd["op"].as_str().unwrap() {
                "play_file" => self.session.audition_wav(
                    epoch,
                    Path::new(cmd["path"].as_str().context("Invalid WAV path")?),
                ),
                _ => self.session.command(cmd).map(drop),
            };
            return match start {
                Err(e) if e.is::<Superseded>() => Ok(()),
                result => result,
            };
        }
        ensure!(
            self.generation == generation,
            "Another edit arrived. Check the changed objects and retry."
        );
        let state = self.session.status();
        let version = &state["version"];
        let preview = input["preview"] == true;
        let mut reference_pitch = None;
        let cmd = if matches!(op, "undo" | "redo") {
            json!({"op":op,"version":version,"target":state[format!("{op}_target")],"gesture":Uuid::new_v4().to_string()})
        } else {
            let edits = if op == "nudge" {
                self.nudge(&input, &state, &mut reference_pitch)?
            } else {
                self.edits(&input)?
            };
            json!({"op":if preview {"audition"}else{"commit"},"version":version,"gesture":input["gesture"],"edits":edits})
        };
        let result = self.session.command(cmd)?;
        self.accept(result, preview, update);
        if let Some(pitch) = reference_pitch {
            if let Err(e) = self.reference(&input, epoch, pitch) {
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

    fn nudge(
        &self,
        input: &Value,
        state: &Value,
        reference_pitch: &mut Option<f64>,
    ) -> Result<Vec<Value>> {
        let kind = input["kind"].as_str().context("Missing nudge target")?;
        let end = state["horizon"].as_u64().context("Missing horizon")?;
        let mut dx = input["dx"].as_i64().context("Missing offset")?;
        let mut dy = input["dy"].as_i64().context("Missing interval")?;
        let mut group = Vec::new();
        for key in input["ids"].as_array().context("Missing selection")? {
            let id = key.as_str().context("Invalid selection")?;
            let object = self.session.object(kind, id);
            let [left, right]: [u64; 2] = serde_json::from_value(object["span"].clone())
                .context("The selection changed before this adjustment.")?;
            dx = dx.clamp(
                -(left as i64),
                i64::try_from(end - right).unwrap_or(i64::MAX),
            );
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

struct Reference(f64, u64);
impl Voice for Reference {
    fn sample(&self, age: u64) -> [f32; 2] {
        let t = age as f64 / self.1 as f64;
        let envelope = (t * 200.).min(1.).min(((0.18 - t) * 100.).max(0.));
        let hz = 440. * 2f64.powf((self.0 - 69.) / 12.);
        [(0.08 * envelope * (std::f64::consts::TAU * hz * t).sin()) as f32; 2]
    }
}
