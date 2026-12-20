//! One Philoop owner per workspace. Nothing here waits on the authoring pipe.
//! Stop bypasses both queues, including during cold open and output admission.
use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use philoop_music::{Output, Session, Stop, Voice};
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
    /// The last Play or move of the song position. A status from before
    /// the worker took it still shows the old position.
    pub moved: u64,
    /// What the session was last asked to have on standby.
    standby: Option<Option<String>>,
    save_serial: u64,
}

type Inspect = Box<dyn FnOnce(&mut Session) + Send>;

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
    pub transport: Option<u64>,
    pub queued: Duration,
    pub recovered: Vec<String>,
    pub saved: Option<Instant>,
    pub confirmed: Vec<String>,
    pub drafts: Value,
    /// While playing, the loudest sample of Master, each insert and each
    /// channel since the last update, for the Mixer's meters and the
    /// Channel rack's lights.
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
            standby: None,
            save_serial: 0,
        }
    }

    pub fn send(&mut self, input: Value) -> Result<()> {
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
    pub fn stop(&self) {
        self.stop.stop();
    }
    /// Like a DAW, have the song, or the pattern PAT loops, ready while
    /// stopped, so Play starts at once. Only a change is sent.
    pub fn standby(&mut self, pattern: Option<String>) {
        if self.standby.as_ref() != Some(&pattern)
            && self.send(json!({"op":"standby","pattern":pattern})).is_ok()
        {
            self.standby = Some(pattern);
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
    /// Stop and wait until the session has let go of the workspace, so its
    /// files can move or go. Released edits finish saving first.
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
    /// The song, or the pattern PAT loops, to have on standby once stopped.
    standby: Option<Option<String>>,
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
            standby: None,
            touched: BTreeSet::new(),
            created: vec![],
        }
    }

    /// Forget the route once it stops, and put the standby in place.
    fn settle_route(&mut self, status: &Value) {
        let stopped = (status["starting"] != true && status["playing"] != true)
            || self.route.is_some_and(|epoch| epoch != self.stop.epoch());
        if self.route.is_some() && stopped {
            self.route = None;
        }
        self.settle_standby();
    }

    /// Like a DAW, keep the output open and the song, or the pattern PAT
    /// loops, loaded while stopped, so Play starts at once. A failure
    /// waits for Play to report it.
    fn settle_standby(&mut self) {
        if self.route.is_some() {
            return;
        }
        let Some(pattern) = self.standby.take() else {
            return;
        };
        let registry = philoop_music::Registry::default();
        let _ = match pattern.as_deref() {
            Some(p) if !self.session.prepared() || self.session.looping() != Some(p) => {
                self.session.prepare_pattern(p, 128, self.output, registry)
            }
            None if !self.session.prepared() || self.session.looping().is_some() => {
                self.session.prepare(128, self.output, registry)
            }
            _ => Ok(()),
        };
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
                    // Only the latest standby matters.
                    while req.input["op"] == "standby" {
                        let Ok(after) = rx.try_recv() else { break };
                        if after.input["op"] != "standby" {
                            next = Some(after);
                            break;
                        }
                        req = after;
                    }
                    // The song position goes where it was moved last, so
                    // a drag on the ruler never falls behind the pointer.
                    while req.input["jump"] == true {
                        let Ok(after) = rx.try_recv() else { break };
                        if after.input["jump"] != true {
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
                    let note = req.input["op"] == "play_note";
                    let file = req.input["op"] == "play_file";
                    let handled = self.handle(req.input, req.generation, req.epoch, &mut update);
                    if let Err(e) = handled {
                        if pitch || note || (file && !self.touched.is_empty()) {
                            // Reference listening is optional. Preserve a concurrent
                            // pencil stroke, including its original generation.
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
                Arc::new(Reference(pitch, rate)),
                rate * 18 / 100,
            )?;
        }
        Ok(())
    }

    // Like FL Studio's Piano Roll, play a clicked key or note through its
    // channel. Only while stopped, so a click never replaces the song, and
    // never after the Stop that followed the click.
    fn play_note(&mut self, input: &Value, epoch: u64) -> Result<()> {
        if input["reference_epoch"] != epoch
            || self.stop.epoch() != epoch
            || self.route == Some(epoch)
        {
            return Ok(());
        }
        let note = serde_json::from_value(input["note"].clone()).context("Invalid note")?;
        // Load only that instrument or sample, never the whole song.
        self.session.prepare_audition(128, self.output)?;
        if self.stop.epoch() == epoch {
            let registry = philoop_music::Registry::default();
            self.session.audition_note(epoch, &note, &registry)?;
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
            self.standby = Some(input["pattern"].as_str().map(Into::into));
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
            // A jump only moves the playing song, whatever changed in it.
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
            } else if let Some(pattern) = input["pattern"].as_str() {
                // Like FL Studio's pattern mode (PAT), the pattern loops through
                // the normal mixer. An open output stays open.
                if !self.session.prepared() || self.session.looping() != Some(pattern) {
                    self.session
                        .prepare_pattern(
                            pattern,
                            128,
                            self.output,
                            philoop_music::Registry::default(),
                        )
                        .context("Cannot play that pattern")?;
                }
            } else if !self.session.prepared() || self.session.looping().is_some() {
                self.session
                    .prepare(128, self.output, philoop_music::Registry::default())
                    .context("Cannot start song playback")?;
            }
            if epoch != self.stop.epoch() {
                return Ok(());
            }
            let mut cmd = input;
            cmd["epoch"] = json!(epoch);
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
        let cmd = if matches!(op, "undo" | "redo") {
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
        let result = self.session.command(cmd)?;
        self.accept(result, preview, update);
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
        // The song grows to fit a nudge past its end.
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

/// A short sine at a MIDI pitch, played on its own to preview a pitch.
struct Reference(f64, u64);
impl Voice for Reference {
    fn sample(&self, age: u64) -> [f32; 2] {
        let t = age as f64 / self.1 as f64;
        let envelope = (t * 200.).min(1.).min(((0.18 - t) * 100.).max(0.));
        let hz = 440. * 2f64.powf((self.0 - 69.) / 12.);
        [(0.08 * envelope * (std::f64::consts::TAU * hz * t).sin()) as f32; 2]
    }
}
