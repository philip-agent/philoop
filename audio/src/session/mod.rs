//! Persistent stereo execution for resolved events. No project or device is
//! required for manual rendering. See docs/session.md for the admission contract.
use anyhow::{ensure, Context, Result};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        Arc,
    },
    thread::JoinHandle,
};

#[cfg(feature = "devices")]
#[doc(hidden)]
pub mod bridge;
mod context;
mod driver;
mod dsp;
mod horizon;
mod media;
mod timeline;
pub use driver::Timing;
use dsp::{Bus, Change};
pub use dsp::{Delay, Patch};
use media::{Bank, Sound};
use timeline::Timeline;

pub const MAX_BUSES: usize = 256;
const MAX_EVENTS: usize = 1_000_000;
const QUEUE: usize = 128;
type Stereo = [f32; 2];

/// Only Device opens hardware. Paced runs a separate wall-clock sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Output {
    Manual,
    Paced,
    Device,
}

/// Trusted native kernel. No locks, allocation, I/O, panic or unbounded work.
/// The same age must give the same sample, including after a seek.
pub trait Voice: Send + Sync {
    fn sample(&self, age: u64) -> Stereo;
}

/// Trusted stream processor. Same real-time restrictions as Voice, including
/// reset. Clear history logically, never by traversing a delay line.
pub trait Effect: Send + std::any::Any {
    /// Opt in only for stateless kernels. Called on the writer to obtain
    /// independent copies for computing selection history. Stateful custom
    /// effects without a snapshot protocol must leave the default in place.
    fn clone_stateless(&self) -> Option<Box<dyn Effect>> {
        None
    }
    /// If present, must remain the same scheduled instance for this insert's lifetime.
    fn scheduled(&mut self) -> Option<&mut crate::processor::Scheduled> {
        None
    }
    fn tick(&mut self, position: u64, input: Stereo) -> Stereo;
    fn reset(&mut self);
    /// If present, the mapping must remain fixed for this insert's lifetime.
    fn controls(&mut self) -> Option<&mut dyn Controls> {
        None
    }
}

/// An optional named control surface on a trusted effect. Only discovery
/// runs on the writer. The engine validates names and resolves indices there.
pub trait Controls {
    fn names(&self) -> BTreeMap<String, usize>;
    fn set(&mut self, index: usize, value: f32, ramp: u32);
}

#[derive(Clone)]
pub enum Source {
    /// Unit playback speed, converting the WAV rate to the session rate.
    Media(u64),
    /// Signed playback speed. Zero holds the offset. Pitch follows speed.
    Varispeed {
        media: u64,
        speed: f64,
    },
    Voice(Arc<dyn Voice>),
}

/// Half-open interval in session frames. Offset counts source frames.
/// Fade lengths count session frames, including both endpoints.
/// Include an instrument's release in stop.
#[derive(Clone)]
pub struct Hit {
    pub id: u64,
    pub bus: u64,
    pub start: u64,
    pub stop: u64,
    pub offset: u64,
    pub fade_in: u64,
    pub fade_out: u64,
    pub level: Stereo,
    pub source: Source,
}

/// Bus parents must already exist. Inputs sum before inserts and then
/// pass through the two independent linear trims.
pub enum Edit {
    Bus {
        id: u64,
        parent: Option<u64>,
        level: Stereo,
    },
    Level {
        id: u64,
        level: Stereo,
        ramp: u32,
    },
    /// Rewire a prepared patch on a bus while retaining compatible DSP
    /// history from its former slot, including when two inserts swap.
    Patch {
        id: u64,
        previous: Option<u64>,
        patch: Box<Patch>,
    },
    Insert {
        id: u64,
        effect: Box<dyn Effect>,
    },
    Control {
        id: u64,
        name: String,
        value: f32,
        ramp: u32,
    },
    VoiceSchedule {
        id: u64,
        events: Vec<crate::processor::Event>,
        balance: Vec<(u64, f32)>,
    },
    Schedule {
        id: u64,
        events: Vec<crate::processor::Event>,
    },
    Bypass {
        id: u64,
    },
    Put(Hit),
    Remove(u64),
}

#[derive(Default)]
struct Fence {
    epoch: AtomicU64,
    #[cfg(feature = "devices")]
    link: std::sync::OnceLock<Arc<bridge::Link>>,
}

/// Capture epoch at user intent, before deferring any start or seek.
#[derive(Default, Clone)]
pub struct Stop(Arc<Fence>);
impl Stop {
    pub fn epoch(&self) -> u64 {
        self.0.epoch.load(SeqCst)
    }
    pub fn stop(&self) -> u64 {
        let next = self.0.epoch.fetch_add(1, SeqCst) + 1;
        #[cfg(feature = "devices")]
        if let Some(link) = self.0.link.get() {
            link.fence(next);
        }
        next
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    MissingPage,
    NonFinite,
    Underrun,
    WorkerLost,
    ProcessorTrap,
    ProcessorFuel,
}

/// Consistent snapshot at an output boundary. Position is the next frame.
#[derive(Clone, Copy, Default, Debug, serde::Serialize)]
pub struct Status {
    pub revision: u64,
    pub clock: u64,
    pub position: u64,
    pub visit: usize,
    pub iteration: u64,
    pub repeat: bool,
    pub playing: bool,
    pub starting: bool,
    pub epoch: u64,
    pub applied_at: u64,
    pub misses: u64,
    pub gaps: u64,
    pub failed: bool,
    pub fault: Option<Fault>,
    pub fault_at: u64,
    pub max_process_ns: u64,
    pub capture_dropped: u64,
    pub started_at: u64,
    /// Device output only. The render thread runs with real-time priority
    /// and the device thread reported no refusal.
    pub realtime: bool,
}

struct Event {
    bus: usize,
    start: u64,
    stop: u64,
    offset: u64,
    fade_in: u64,
    fade_out: u64,
    level: Stereo,
    sound: Sound,
    resampled: bool,
}

impl Event {
    fn sample(&self, frame: u64) -> Option<Stereo> {
        let age = frame - self.start;
        let left = self.stop - frame - 1;
        let sample = self.sound.sample(age, self.offset)?;
        if self.resampled {
            // Match Batch linear gain knots and quantize once after gain.
            return Some(std::array::from_fn(|i| {
                let gain = self.level[i] as f64;
                let level = if age < self.fade_in.saturating_sub(1) {
                    gain / (self.fade_in - 1) as f64 * age as f64
                } else if left < self.fade_out {
                    if left == 0 {
                        0.
                    } else {
                        let duration = self.fade_out - 1;
                        -gain / duration as f64 * (duration - left) as f64 + gain
                    }
                } else {
                    gain
                };
                (sample[i] * level) as f32
            }));
        }
        // Preserve the existing f32 path for voices and unit-rate media.
        let scale = if age < self.fade_in {
            age as f32 / (self.fade_in - 1) as f32
        } else if left < self.fade_out {
            left as f32 / (self.fade_out - 1) as f32
        } else {
            1.0
        };
        let [l, r] = sample.map(|x| x as f32);
        Some([l * self.level[0] * scale, r * self.level[1] * scale])
    }
}

#[derive(Default)]
struct Route {
    context: bool,
    history: context::History,
    visits: Arc<[[u64; 2]]>,
    solo: Option<Arc<Event>>,
    pins: media::Leases,
}

enum Command {
    Revision {
        revision: u64,
        timeline: Timeline,
        changes: Vec<Change>,
        preparation: Option<Preparation>,
        replacement: Option<context::History>,
    },
    Start {
        epoch: u64,
        serial: u64,
        route: Route,
        repeat: bool,
        visit: usize,
        frame: u64,
        _previous: media::Leases,
        activate: Option<media::Leases>,
    },
    Repeat(u64, bool),
}

// New stream leases live on the writer. Replaced leases accompany the
// command until retirement, so even a stalled writer cannot release pages
// from under the renderer. A rejected preparation returns as a no-op.
struct Preparation {
    _previous: media::Leases,
    canceled: Arc<AtomicBool>,
}

struct Engine {
    horizon: Arc<horizon::Horizon>,
    stop: Stop,
    buses: Vec<Bus>,
    timeline: Timeline,
    route: Route,
    pending: Consumer<Command>,
    retired: Producer<Command>,
    finished: Producer<context::History>,
    state: Status,
    started: u64,
    played_epoch: Option<u64>,
}

impl Engine {
    fn claim(&mut self) {
        let s = &mut self.state;
        let count = self.horizon.claim();
        debug_assert!(count <= self.retired.slots());
        let epoch = self.stop.epoch();
        if epoch != s.epoch {
            self.route.history.retire(&mut self.finished);
            s.playing = false;
            s.epoch = epoch;
        }
        // Snapshot the queue once. Every consumed envelope returns through
        // the reverse ring with all displaced ownership, even stale starts.
        for _ in 0..count {
            let mut cmd = self.pending.pop().expect("published command");
            match &mut cmd {
                Command::Revision {
                    revision,
                    timeline,
                    changes,
                    preparation,
                    replacement,
                } => {
                    if !preparation
                        .as_ref()
                        .is_some_and(|p| p.canceled.load(SeqCst))
                    {
                        std::mem::swap(&mut self.timeline, timeline);
                        // Read every old slot before installing any new one.
                        for change in changes.iter_mut() {
                            change.carry(&mut self.buses);
                        }
                        for change in changes {
                            change.apply(&mut self.buses);
                        }
                        // Keep live delay lines and the clock. Only a subsequent
                        // discontinuity restores the replacement snapshots.
                        // The displaced map travels back on the retirement ring.
                        if let Some(history) = replacement.as_mut().filter(|_| s.playing) {
                            std::mem::swap(&mut self.route.history, history);
                            for bus in &mut self.buses {
                                bus.contextual = true;
                            }
                        }
                        s.revision = *revision;
                        s.applied_at = s.clock;
                    }
                }
                Command::Start {
                    epoch: e,
                    serial,
                    route,
                    repeat,
                    visit,
                    frame,
                    activate,
                    ..
                } => {
                    self.started = *serial;
                    if epoch == *e && !s.failed {
                        if let Some(leases) = activate {
                            for pins in leases.values() {
                                pins.activate();
                            }
                        }
                        self.played_epoch = Some(epoch);
                        std::mem::swap(&mut self.route, route);
                        s.position = *frame;
                        s.visit = *visit;
                        s.iteration = 0;
                        s.repeat = *repeat;
                        s.playing = true;
                        s.started_at = s.clock;
                        // The writer prepared this start with committed levels.
                        // Resolve earlier live ramps once, in command order.
                        // Later edits and visit boundaries keep their ramps.
                        if self.route.context {
                            for bus in &mut self.buses {
                                bus.settle_level();
                            }
                        }
                        self.route.history.apply(&mut self.buses, *frame, true);
                    }
                }
                Command::Repeat(e, on) => {
                    if epoch == *e {
                        s.repeat = *on;
                    }
                }
            }
            // The only other endpoint frees slots.
            self.retired.push(cmd).unwrap_or_else(|_| unreachable!());
        }
    }
    fn project(&self, frames: usize) {
        self.horizon
            .open(&self.state, &self.route.visits, self.started, frames);
    }
    fn boundary(&mut self, frames: usize) {
        self.claim();
        self.project(frames);
    }
    #[cfg(feature = "devices")]
    fn device_block(&mut self, out: &mut [Stereo], burst: usize) -> bool {
        self.claim();
        if self.state.playing {
            let pos = self.state.position;
            let span = (self.route.visits[self.state.visit][1] - pos).min(out.len() as u64);
            // A block is at most one page long. Every later entry into an
            // interval or visit is already pinned through the rest of this
            // block. Only the streams sounding at its start may need more.
            let mut ready = true;
            let mut check = |event: &Event| ready &= event.device_ready(pos, span, burst);
            if let Some(solo) = &self.route.solo {
                check(solo);
            } else {
                self.timeline.active(pos, &mut check);
            }
            if !ready {
                // Keep this boundary writable. A seek, edit or Stop may
                // supersede the outstanding demand on the next pass.
                self.project(0);
                return false;
            }
        }
        self.project(out.len());
        self.render(out);
        true
    }
    fn sample(&mut self) -> Result<Stereo, Fault> {
        let pos = self.state.position;
        if let Some(event) = &self.route.solo {
            return event.sample(pos).ok_or(Fault::MissingPage);
        }
        Self::mix(&self.timeline, &mut self.buses, pos)
    }
    fn mix(timeline: &Timeline, buses: &mut [Bus], pos: u64) -> Result<Stereo, Fault> {
        let mut result = Ok(());
        timeline.active(pos, &mut |e| {
            if result.is_ok() {
                match e.sample(pos) {
                    Some(x) if finite(x) => buses[e.bus].add(x),
                    Some(_) => result = Err(Fault::NonFinite),
                    None => result = Err(Fault::MissingPage),
                }
            }
        });
        result?;
        let mut total = [0.0f64; 2];
        for i in (0..buses.len()).rev() {
            let bus = &mut buses[i];
            let y = bus.tick(pos);
            if !finite(y) {
                return Err(bus.fault().unwrap_or(Fault::NonFinite));
            }
            if let Some(p) = bus.parent {
                buses[p].add(y);
            } else {
                total[0] += y[0] as f64;
                total[1] += y[1] as f64;
            }
        }
        Ok(total.map(|x| x as f32))
    }
    fn advance(&mut self) {
        if self.state.advance_by(&self.route.visits, 1) {
            self.route
                .history
                .apply(&mut self.buses, self.state.position, false);
        }
    }
    fn process(&mut self, out: &mut [Stereo]) {
        self.boundary(out.len());
        self.render(out);
    }
    fn render(&mut self, out: &mut [Stereo]) {
        out.fill([0.; 2]);
        let len = out.len();
        for (i, dst) in out.iter_mut().enumerate() {
            if !self.state.playing {
                break;
            }
            match self.sample() {
                Ok(x) if finite(x) => *dst = x,
                other => {
                    self.state.failed = true;
                    self.state.playing = false;
                    self.state.fault = Some(other.err().unwrap_or(Fault::NonFinite));
                    self.state.fault_at = self.state.clock + i as u64;
                    self.state.gaps += (len - i) as u64;
                    break;
                }
            }
            self.advance();
        }
        if !self.state.playing {
            self.route.history.retire(&mut self.finished);
        }
        self.state.clock += out.len() as u64;
    }
}

fn finite(x: Stereo) -> bool {
    x.into_iter().all(f32::is_finite)
}

fn boundaries(visits: &[[u64; 2]]) -> impl Iterator<Item = u64> + '_ {
    visits
        .iter()
        .enumerate()
        .filter(|(i, v)| *i == 0 || visits[*i - 1][1] != v[0])
        .map(|(_, v)| v[0])
}

/// Single scheduling owner. Clone only the independent stop handle.
pub struct Session {
    horizon: Arc<horizon::Horizon>,
    block: usize,
    stop: Stop,
    revision: u64,
    serial: u64,
    requested: u64,
    requested_frame: u64,
    boundaries: Vec<u64>,
    timeline: Timeline,
    events: BTreeMap<u64, Arc<Event>>,
    buses: BTreeMap<u64, usize>,
    processor_budget: crate::processor::Budget,
    context: context::Plan,
    rate: u32,
    schedules: BTreeMap<u64, Option<crate::processor::Spec>>,
    controls: BTreeMap<u64, BTreeMap<String, usize>>,
    media: Bank,
    visits: Arc<[[u64; 2]]>,
    send: Producer<Command>,
    outstanding: usize,
    retired: Consumer<Command>,
    finished: Consumer<context::History>,
    manual: Option<Engine>,
    capture: Option<Consumer<Stereo>>,
    feedback: Arc<driver::Feedback>,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    pub fn new(rate: u32, block: usize, output: Output) -> Result<Self> {
        Self::with_stop(rate, block, output, Stop::default())
    }
    pub fn with_stop(rate: u32, block: usize, output: Output, stop: Stop) -> Result<Self> {
        Self::open(rate, block, output, stop, None)
    }
    fn open(
        rate: u32,
        block: usize,
        output: Output,
        stop: Stop,
        _binary: Option<std::path::PathBuf>,
    ) -> Result<Self> {
        ensure!(
            (1..=384000).contains(&rate) && (1..=4096).contains(&block),
            "invalid rate or block"
        );
        let (send, pending) = RingBuffer::new(QUEUE);
        let (back, retired) = RingBuffer::new(QUEUE);
        // Between writer drains at most QUEUE starts can be outstanding,
        // plus one route already sounding. Each returns at most one history.
        let (finished_tx, finished) = RingBuffer::new(QUEUE + 1);
        let feedback = Arc::new(driver::Feedback::default());
        let horizon = Arc::new(horizon::Horizon::default());
        let mut engine = Engine {
            horizon: horizon.clone(),
            stop: stop.clone(),
            buses: Vec::with_capacity(MAX_BUSES),
            timeline: Timeline::default(),
            route: Route::default(),
            pending,
            retired: back,
            finished: finished_tx,
            state: Status::default(),
            started: 0,
            played_epoch: None,
        };
        engine.state.epoch = stop.epoch();
        feedback.publish(&engine);
        let mut session = Self {
            horizon,
            block,
            stop,
            revision: 0,
            serial: 0,
            requested: 0,
            requested_frame: 0,
            boundaries: Vec::new(),
            timeline: Timeline::default(),
            events: BTreeMap::new(),
            buses: BTreeMap::new(),
            processor_budget: Default::default(),
            context: Default::default(),
            rate,
            schedules: BTreeMap::new(),
            controls: BTreeMap::new(),
            media: Bank::new(rate, output != Output::Manual),
            visits: Arc::default(),
            send,
            outstanding: 0,
            retired,
            finished,
            manual: None,
            capture: None,
            feedback,
            worker: None,
        };
        match output {
            Output::Manual => session.manual = Some(engine),
            Output::Paced => {
                let (tx, rx) = RingBuffer::new((rate as usize * 4).max(block));
                session.capture = Some(rx);
                session.worker = Some(driver::paced(
                    rate,
                    block,
                    engine,
                    session.feedback.clone(),
                    tx,
                )?);
            }
            Output::Device => {
                #[cfg(feature = "devices")]
                {
                    session.worker = Some(bridge::start(
                        rate,
                        block,
                        engine,
                        session.feedback.clone(),
                        _binary,
                    )?);
                }
                #[cfg(not(feature = "devices"))]
                anyhow::bail!("built without audio device support");
            }
        }
        Ok(session)
    }
    pub fn stop_handle(&self) -> Stop {
        self.stop.clone()
    }
    pub fn status(&self) -> Status {
        let (mut s, serial) = self.feedback.read();
        s.starting = !s.failed && serial != self.serial && self.requested == self.stop.epoch();
        s
    }
    /// Cumulative paced-sink timing. Manual and Device return zero counters.
    pub fn timing(&self) -> Timing {
        self.feedback.timing.read()
    }
    /// Register mono or stereo WAV and return its length in source frames.
    pub fn wav(&mut self, id: u64, path: &Path) -> Result<u64> {
        self.media.wav(id, path)
    }
    /// Duration in session frames at unit speed, rounded up.
    pub fn media_duration(&self, id: u64) -> Result<u64> {
        self.media.duration(id)
    }
    pub fn pcm(&mut self, id: u64, data: Vec<Stereo>) -> Result<()> {
        self.media.pcm(id, data)
    }
    fn burst(&self) -> usize {
        #[cfg(feature = "devices")]
        if let Some(link) = self.stop.0.link.get() {
            return link.burst(self.block);
        }
        self.block
    }

    fn ready(&mut self) -> Result<()> {
        // Count envelopes in both directions, including the one currently
        // being applied. Every accepted command reserves a return slot.
        while self.retired.pop().is_ok() {
            self.outstanding -= 1;
        }
        // Reclaim completed and stopped routes independently of new starts.
        // The revision cache may still own valid, reusable checkpoints.
        while self.finished.pop().is_ok() {}
        ensure!(!self.status().failed, "session failed; reopen stopped");
        ensure!(self.outstanding < QUEUE, "session submission queue full");
        Ok(())
    }
    fn enqueue(&mut self, cmd: Command) -> Result<()> {
        self.send
            .push(cmd)
            .map_err(|_| anyhow::anyhow!("session submission queue full"))?;
        self.outstanding += 1;
        Ok(())
    }
    fn queue(&mut self, cmd: Command) -> Result<()> {
        self.enqueue(cmd)?;
        self.horizon.publish();
        Ok(())
    }
    /// Atomic acceptance. No mutation to the running graph on error.
    pub fn submit(&mut self, base: u64, revision: u64, edits: Vec<Edit>) -> Result<()> {
        self.ready()?;
        ensure!(
            base == self.revision && revision > base,
            "stale or non-increasing revision"
        );
        let mut tree = self.timeline.clone();
        let mut delta = BTreeMap::new();
        let mut added = BTreeMap::new();
        let mut changes = Vec::new();
        let mut schedules = BTreeMap::new();
        let mut controls = BTreeMap::new();
        let mut count = self.events.len();
        for edit in edits {
            let index = |id: &u64| {
                added
                    .get(id)
                    .or_else(|| self.buses.get(id))
                    .copied()
                    .context("unknown bus")
            };
            match edit {
                Edit::Bus { id, parent, level } => {
                    ensure!(
                        finite(level) && index(&id).is_err(),
                        "duplicate bus or non-finite level"
                    );
                    let bus = Bus::new(parent.as_ref().map(index).transpose()?, level);
                    let i = self.buses.len() + added.len();
                    ensure!(i < MAX_BUSES, "too many buses");
                    added.insert(id, i);
                    changes.push(Change::Bus(Some(bus)));
                }
                Edit::Level { id, level, ramp } => {
                    ensure!(finite(level), "non-finite level");
                    changes.push(Change::Level(index(&id)?, level, ramp));
                }
                change @ (Edit::Schedule { .. } | Edit::VoiceSchedule { .. }) => {
                    let (id, events, balance) = match change {
                        Edit::Schedule { id, events } => (id, events, vec![]),
                        Edit::VoiceSchedule {
                            id,
                            events,
                            balance,
                        } => (id, events, balance),
                        _ => unreachable!(),
                    };
                    let spec = schedules
                        .get(&id)
                        .or_else(|| self.schedules.get(&id))
                        .and_then(Option::as_ref)
                        .context("no scheduled processor")?;
                    let mut schedule = crate::processor::Schedule::new(spec, events)?;
                    schedule.set_balance(balance)?;
                    schedule.admit(&self.processor_budget)?;
                    changes.push(Change::Schedule(index(&id)?, schedule));
                }
                Edit::Patch {
                    id,
                    previous,
                    mut patch,
                } => {
                    let prior = previous
                        .map(|i| {
                            self.buses
                                .get(&i)
                                .copied()
                                .context("Unknown previous patch bus")
                        })
                        .transpose()?;
                    schedules.insert(id, None);
                    controls.insert(id, patch.controls().unwrap().names());
                    changes.push(Change::Insert(index(&id)?, Some(patch), prior));
                }
                Edit::Insert { id, mut effect } => {
                    let scheduled = effect.scheduled();
                    let spec = if let Some(s) = scheduled {
                        s.admit(&self.processor_budget, self.rate)?;
                        Some(s.spec().clone())
                    } else {
                        None
                    };
                    schedules.insert(id, spec);
                    controls.insert(id, effect.controls().map(|c| c.names()).unwrap_or_default());
                    changes.push(Change::Insert(index(&id)?, Some(effect), None))
                }
                Edit::Bypass { id } => {
                    schedules.insert(id, None);
                    controls.insert(id, BTreeMap::new());
                    changes.push(Change::Insert(index(&id)?, None, None));
                }
                Edit::Control {
                    id,
                    name,
                    value,
                    ramp,
                } => {
                    ensure!(value.is_finite(), "non-finite control");
                    let slot = controls
                        .get(&id)
                        .or_else(|| self.controls.get(&id))
                        .and_then(|map| map.get(&name))
                        .context("unknown insert control")?;
                    changes.push(Change::Control(index(&id)?, *slot, value, ramp));
                }
                hit => {
                    let (id, new) = match hit {
                        Edit::Put(h) => (h.id, Some(self.media.resolve(index(&h.bus)?, h)?)),
                        Edit::Remove(id) => (id, None),
                        _ => unreachable!(),
                    };
                    let old = delta
                        .insert(id, new.clone())
                        .unwrap_or_else(|| self.events.get(&id).cloned());
                    if let Some(old) = old {
                        tree.remove(id, &old);
                        count -= 1;
                    } else {
                        ensure!(new.is_some(), "unknown hit {id}");
                    }
                    if let Some(e) = new {
                        tree.put(id, e);
                        count += 1;
                    }
                }
            }
        }
        ensure!(
            count <= MAX_EVENTS && tree.peak() <= 512,
            "event or polyphony budget exceeded"
        );
        ensure!(changes.len() <= 1024, "too many bus changes");
        let streams = self.media.stage(&delta)?;
        let preparation = streams.as_ref().map(|_| Preparation {
            _previous: self.media.leases(),
            canceled: Arc::default(),
        });
        let canceled = preparation.as_ref().map(|p| p.canceled.clone());
        let mut updates = self.context.stage(&changes);
        self.context.apply(&mut updates, false);
        let queued = (|| -> Result<()> {
            // Faders are downstream of inserts in the score. Leave them on the
            // fast path. For moves and deletions check old AND new event starts.
            let state = self.status();
            let replacement = if (state.playing || state.starting)
                && self.requested == self.stop.epoch()
                && !self.boundaries.is_empty()
                && (changes
                    .iter()
                    .any(|c| matches!(c, Change::Insert(..) | Change::Schedule(..)))
                    || (!delta.is_empty() && {
                        let last = *self.boundaries.iter().max().unwrap();
                        delta.iter().any(|(id, new)| {
                            new.iter()
                                .chain(self.events.get(id))
                                .any(|e| e.start < last)
                        })
                    })) {
                Some(self.context.prepare(
                    self.rate,
                    &tree,
                    &self.media,
                    self.boundaries.iter().copied(),
                    || self.stop.epoch() != self.requested,
                )?)
            } else {
                None
            };
            let command = Command::Revision {
                revision,
                timeline: tree.clone(),
                changes,
                preparation,
                replacement,
            };
            // The renderer sees only published commands. If a block starts
            // during I/O, refresh just the changed heads at the new frontier.
            if let (Some(streams), Some(canceled)) = (streams, canceled) {
                let mut pending = Some(command);
                let mut queued = false;
                let horizon = self.horizon.clone();
                let result = horizon.prepare(self.serial, self.requested_frame, |frame| {
                    let pins =
                        self.media
                            .prepare(&streams, &delta, &self.visits, frame, self.burst())?;
                    // A failed first preparation costs no submission slot.
                    if let Some(cmd) = pending.take() {
                        self.enqueue(cmd)?;
                        queued = true;
                    }
                    Ok(pins)
                });
                match result {
                    Ok(pins) => self.media.commit(Some(streams), Some(pins)),
                    Err(err) => {
                        if queued {
                            canceled.store(true, SeqCst);
                            self.horizon.publish();
                        }
                        return Err(err);
                    }
                }
            } else {
                self.queue(command)?;
            }
            Ok(())
        })();
        if let Err(error) = queued {
            self.context.apply(&mut updates, true);
            return Err(error);
        }
        self.timeline = tree;
        self.revision = revision;
        self.buses.extend(added);
        self.controls.extend(controls);
        self.schedules.extend(schedules);
        for (id, event) in delta {
            if let Some(e) = event {
                self.events.insert(id, e);
            } else {
                self.events.remove(&id);
            }
        }
        Ok(())
    }
    pub fn play(&mut self, epoch: u64, visits: Vec<[u64; 2]>, repeat: bool) -> Result<()> {
        let frame = visits.first().context("empty route")?[0];
        self.play_from(epoch, visits, repeat, 0, frame)
    }
    pub fn play_from(
        &mut self,
        epoch: u64,
        visits: Vec<[u64; 2]>,
        repeat: bool,
        visit: usize,
        frame: u64,
    ) -> Result<()> {
        self.play_route(epoch, visits, repeat, visit, frame, false)
    }
    /// Prepare DSP state from the beginning of this revision on the writer.
    /// Run away from UI and device callbacks. Stop cancels pending work.
    /// Ordinary play_from retains its independent cold-seek semantics.
    pub fn play_context_from(
        &mut self,
        epoch: u64,
        visits: Vec<[u64; 2]>,
        repeat: bool,
        visit: usize,
        frame: u64,
    ) -> Result<()> {
        self.play_route(epoch, visits, repeat, visit, frame, true)
    }
    fn play_route(
        &mut self,
        epoch: u64,
        visits: Vec<[u64; 2]>,
        repeat: bool,
        visit: usize,
        frame: u64,
        context: bool,
    ) -> Result<()> {
        self.ready()?;
        ensure!(epoch == self.stop.epoch(), "stale start");
        ensure!(
            visits.len() <= 65536
                && visits.iter().all(|[a, b]| a < b)
                && visits
                    .get(visit)
                    .is_some_and(|[a, b]| (*a..*b).contains(&frame)),
            "invalid route or start"
        );
        let history = if context {
            self.context.prepare(
                self.rate,
                &self.timeline,
                &self.media,
                boundaries(&visits).chain([frame]),
                || self.stop.epoch() != epoch,
            )?
        } else {
            context::History::default()
        };
        let pins = self
            .media
            .prime_checked(&visits, frame, self.burst(), &|| self.stop.epoch() != epoch)?;
        self.start(
            epoch,
            Route {
                context,
                history,
                visits: visits.into(),
                solo: None,
                pins,
            },
            repeat,
            visit,
            frame,
        )
    }
    pub fn audition(&mut self, epoch: u64, hit: Hit) -> Result<()> {
        self.ready()?;
        ensure!(epoch == self.stop.epoch(), "stale start");
        let frame = hit.start;
        let visits: Arc<[[u64; 2]]> = Arc::from([[frame, hit.stop]]);
        let e = self.media.resolve(0, hit)?;
        let mut pins = media::Pins::default();
        pins.reserve(&e, &visits, frame, self.burst())?;
        pins.activate();
        self.start(
            epoch,
            Route {
                context: false,
                visits,
                history: context::History::default(),
                solo: Some(e),
                pins: Arc::new(BTreeMap::from([(0, Arc::new(pins))])),
            },
            false,
            0,
            frame,
        )
    }
    fn start(
        &mut self,
        epoch: u64,
        mut route: Route,
        repeat: bool,
        visit: usize,
        frame: u64,
    ) -> Result<()> {
        let serial = self.serial + 1;
        let visits = route.visits.clone();
        let boundaries = if route.context {
            boundaries(&visits).filter(|&f| f > 0).collect()
        } else {
            Vec::new()
        };
        let leases = route
            .solo
            .is_none()
            .then(|| std::mem::take(&mut route.pins));
        ensure!(epoch == self.stop.epoch(), "start cancelled");
        self.queue(Command::Start {
            epoch,
            serial,
            route,
            repeat,
            visit,
            frame,
            _previous: self.media.leases(),
            activate: leases.clone(),
        })?;
        self.serial = serial;
        self.requested = epoch;
        self.requested_frame = frame;
        self.media.commit(None, leases);
        self.visits = visits;
        self.boundaries = boundaries;
        Ok(())
    }
    pub fn set_repeat(&mut self, epoch: u64, repeat: bool) -> Result<()> {
        self.ready()?;
        ensure!(epoch == self.stop.epoch(), "stale repeat");
        self.queue(Command::Repeat(epoch, repeat))
    }
    pub fn pull(&mut self, frames: usize) -> Result<Vec<Stereo>> {
        let e = self
            .manual
            .as_mut()
            .context("pull requires manual output")?;
        ensure!(frames <= 16 * 1024 * 1024, "pull too large");
        let mut out = vec![[0.; 2]; frames];
        for part in out.chunks_mut(self.block) {
            e.boundary(0);
            if let Err(error) = self.media.sync(e) {
                e.state.failed = true;
                e.state.playing = false;
                e.state.fault = Some(Fault::MissingPage);
                e.state.fault_at = e.state.clock;
                self.feedback.publish(e);
                return Err(error).with_context(|| {
                    format!(
                        "MissingPage at project frame {} (output frame {})",
                        e.state.position, e.state.fault_at
                    )
                });
            }
            e.process(part);
            self.feedback.publish(e);
            if e.state.failed {
                let fault = e
                    .state
                    .fault
                    .context("manual render failed without a reported cause")?;
                anyhow::bail!(
                    "{fault:?} at project frame {} (output frame {})",
                    e.state.position,
                    e.state.fault_at
                );
            }
        }
        Ok(out)
    }
    pub fn capture(&mut self) -> Vec<Stereo> {
        let Some(rx) = &mut self.capture else {
            return Vec::new();
        };
        (0..rx.slots()).filter_map(|_| rx.pop().ok()).collect()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.feedback.quit.store(true, SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
