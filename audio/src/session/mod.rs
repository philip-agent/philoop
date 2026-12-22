//! Persistent stereo execution for resolved events. No project or device is
//! required for manual rendering. [`Session::submit`] validates edits on the
//! scheduling thread. Preparing streamed audio can block that thread.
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
mod driver;
mod dsp;
mod horizon;
mod media;
mod timeline;
pub use driver::Timing;
use dsp::{Bus, Change};
pub use dsp::{Delay, Patch};
use horizon::Jump;
use media::{Bank, Sound};
use timeline::Timeline;

pub const MAX_BUSES: usize = 2048;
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
    fn tick(&mut self, position: u64, input: Stereo) -> Stereo;
    /// Frames available before the next transport turn or command boundary,
    /// including this one. Block processors must never advance beyond it.
    fn tick_span(&mut self, position: u64, input: Stereo, _remaining: usize) -> Stereo {
        self.tick(position, input)
    }
    fn reset(&mut self);
    /// Repeat started over at `position`. Keep ringing, as effects do at a
    /// DAW's loop point, and follow any automation from `position`.
    fn relocate(&mut self, _position: u64) {}
    /// The route ended and only tails ring from here. End held notes and
    /// start nothing new. Later ticks repeat the last position.
    fn ring_out(&mut self) {}
    /// What the transport plays from here on, for an effect that tells a
    /// plugin about the loop: given when playback starts and whenever
    /// Repeat, the range it repeats or the end of the song changes.
    fn transport(&mut self, _playhead: &Playhead) {}
    /// The track the effect is on changed its name or colour. Never
    /// allocate or block here.
    fn track(&mut self, _info: &crate::pact::spec::TrackInfo) {}
    /// If present, the mapping must remain fixed for this insert's lifetime.
    fn controls(&mut self) -> Option<&mut dyn Controls> {
        None
    }
}

/// What the transport plays, for effects that follow it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Playhead {
    /// The frames Repeat plays over and over: the range it repeats, or the
    /// song up to its end. None with Repeat off.
    pub looping: Option<[u64; 2]>,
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
/// Include an instrument's release in stop and count it in `release`.
/// A note that has ended by a loop point finishes its release after
/// Repeat starts over. Anything else stops at the loop point.
#[derive(Clone)]
pub struct Hit {
    pub id: u64,
    pub bus: u64,
    pub start: u64,
    pub stop: u64,
    pub offset: u64,
    pub fade_in: u64,
    pub fade_out: u64,
    pub release: u64,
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
    /// Wet/dry mix for a bus's insert effect (`0.0` dry ..= `1.0` wet).
    Mix {
        id: u64,
        mix: f32,
        ramp: u32,
    },
    /// Explicit DAG routing `(target_bus, linear_gain)` for a bus; every target
    /// must have been created before `id`. `None` restores `parent` routing.
    Sends {
        id: u64,
        sends: Option<Vec<(u64, f32)>>,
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
    /// Remove the insert and its history. To keep tails use [`Patch::bypass`]
    /// with [`Edit::Patch`] and the previous slot.
    Bypass {
        id: u64,
    },
    /// Measure the bus's output after its level for `Session::peaks`,
    /// from the block where this revision applies. It stays on.
    Meter {
        id: u64,
    },
    /// Tell the bus's insert about its track: a new name or colour.
    Track {
        id: u64,
        info: Box<crate::pact::spec::TrackInfo>,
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

/// A newer Stop superseded this transport request. A caller following
/// that Stop can ignore this refusal without hiding media or output errors.
#[derive(Debug)]
pub struct Superseded(pub &'static str);

impl std::fmt::Display for Superseded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Superseded {}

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
    /// After its last visit the route lets tails ring out.
    pub ring: bool,
    /// The frame where such a route ended. From here nothing new starts
    /// and effects hold the frame before it while their tails decay.
    pub ended_at: Option<u64>,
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
    release: u64,
    level: Stereo,
    sound: Sound,
    resampled: bool,
}

impl Event {
    /// How loud this sound carries on `age` frames after a pass that
    /// ended at `c.end`. A note that had ended keeps releasing. A held note
    /// fades out over `declick` frames, unless it sounds again where the
    /// loop starts over. Clips and samples stop, and so do streams, whose
    /// pages follow the playhead.
    fn carried(&self, c: &Carry, declick: u64) -> Option<f32> {
        let age = c.at - c.end;
        if self.start >= c.end || matches!(self.sound, Sound::Stream(_)) {
            None
        } else if self.stop - self.release <= c.end {
            Some(1.)
        } else {
            let again = c
                .restart
                .is_some_and(|r| (self.start..self.stop).contains(&r));
            (matches!(self.sound, Sound::Voice(_)) && age < declick && !again)
                .then(|| (declick - age) as f32 / (declick + 1) as f32)
        }
    }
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
    visits: Arc<[[u64; 2]]>,
    /// The end of a song played as one long visit. Repeat starts over here.
    wrap: Option<u64>,
    solo: Option<Arc<Event>>,
    pins: media::Leases,
    /// After the last visit, let tails ring out with nothing new starting.
    ring: bool,
    /// Releases of the latest passes, still finishing after Repeat.
    carry: [Option<Carry>; CARRIES],
}

/// Earlier passes that still ring. More than this many cut the oldest.
const CARRIES: usize = 4;

/// How a start meets the mix.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// Effects start fresh and instruments strike the notes that sound
    /// where it starts.
    Cold,
    /// A playing mix goes on, as at the loop point.
    Jump,
    /// A playing song takes the new route where it is, as a jump would.
    Keep,
}

/// Where `position` falls on `visits`: in the visit that holds it, or at
/// the same point of the first one, as a range wraps a click after it.
fn place(position: u64, visits: &[[u64; 2]]) -> (usize, u64) {
    if let Some(visit) = visits
        .iter()
        .position(|[a, b]| (*a..*b).contains(&position))
    {
        return (visit, position);
    }
    let [a, b] = visits[0];
    (
        0,
        if position < a {
            a
        } else {
            a + (position - a) % (b - a)
        },
    )
}

/// The rest of a pass that ended at `end`, now playing its frame `at`.
/// A loop started over at `restart`.
#[derive(Clone, Copy)]
struct Carry {
    at: u64,
    end: u64,
    restart: Option<u64>,
}

enum Command {
    Revision {
        revision: u64,
        timeline: Timeline,
        changes: Vec<Change>,
        preparation: Option<Preparation>,
        /// The empty buses a whole new graph builds on. The running ones
        /// travel back in their place.
        layout: Option<Vec<Bus>>,
    },
    Start {
        epoch: u64,
        serial: u64,
        route: Route,
        repeat: bool,
        visit: usize,
        frame: u64,
        entry: Entry,
        _previous: media::Leases,
        activate: Option<media::Leases>,
    },
    Repeat(u64, bool),
    Wrap(u64, u64),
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
    /// Frames over which a held note fades at the end of a pass.
    declick: u64,
    stop: Stop,
    buses: Vec<Bus>,
    timeline: Timeline,
    route: Route,
    pending: Consumer<Command>,
    retired: Producer<Command>,
    state: Status,
    started: u64,
    played_epoch: Option<u64>,
    /// The output frame where the latest accepted start begins. Device
    /// output plays it at once and skips the audio queued before it.
    #[cfg(feature = "devices")]
    cut: Option<u64>,
}

impl Engine {
    fn claim(&mut self) {
        let s = &mut self.state;
        let count = self.horizon.claim();
        debug_assert!(count <= self.retired.slots());
        let epoch = self.stop.epoch();
        if epoch != s.epoch {
            s.playing = false;
            s.epoch = epoch;
        }
        // Snapshot the queue once. Every consumed envelope returns through
        // the reverse ring with all displaced ownership, even stale starts.
        // Inserts that follow the transport hear any change to it after.
        let told = count > 0;
        for _ in 0..count {
            let mut cmd = self.pending.pop().expect("published command");
            match &mut cmd {
                Command::Revision {
                    revision,
                    timeline,
                    changes,
                    preparation,
                    layout,
                } => {
                    if !preparation
                        .as_ref()
                        .is_some_and(|p| p.canceled.load(SeqCst))
                    {
                        std::mem::swap(&mut self.timeline, timeline);
                        if let Some(buses) = layout.as_mut() {
                            // A whole new graph. The running one travels
                            // back with its effects, and the passes that
                            // rang through it end.
                            std::mem::swap(&mut self.buses, buses);
                            self.route.carry = Default::default();
                        }
                        // Read every old slot before installing any new one.
                        for change in changes.iter_mut() {
                            change.carry(&mut self.buses);
                        }
                        for change in changes {
                            change.apply(&mut self.buses);
                        }
                        if layout.is_some() && s.playing {
                            // The song plays on from here, as after a jump:
                            // the new instruments strike the notes sounding
                            // here and the effects follow their automation.
                            for bus in &mut self.buses {
                                if s.ended_at.is_some() {
                                    bus.ring_out();
                                } else {
                                    bus.relocate(s.position);
                                }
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
                    entry,
                    activate,
                    ..
                } => {
                    self.started = *serial;
                    // Like FL Studio with plugins left running, a jump
                    // keeps a playing mix going, as the loop point does.
                    let keep = *entry == Entry::Keep;
                    let running = matches!(entry, Entry::Jump | Entry::Keep)
                        && s.playing
                        && self.played_epoch == Some(epoch)
                        && self.route.solo.is_none();
                    // A new route for a playing song only. Stopped, it waits
                    // for Play.
                    if epoch == *e && !s.failed && (running || !keep) {
                        if let Some(leases) = activate {
                            for pins in leases.values() {
                                pins.activate();
                            }
                        }
                        if keep {
                            (*visit, *frame) = place(s.position, &route.visits);
                        }
                        // Kept where it was, the song only changes its route.
                        let moved = !keep || *frame != s.position;
                        self.played_epoch = Some(epoch);
                        std::mem::swap(&mut self.route, route);
                        if running {
                            // Earlier passes ring on, and so does this one.
                            std::mem::swap(&mut self.route.carry, &mut route.carry);
                            if moved && s.ended_at.is_none() {
                                carry(&mut self.route.carry, s.position, Some(*frame));
                            }
                        }
                        s.position = *frame;
                        s.visit = *visit;
                        s.repeat = *repeat;
                        s.ring = self.route.ring;
                        s.ended_at = None;
                        s.playing = true;
                        if !keep {
                            s.iteration = 0;
                            s.started_at = s.clock;
                            #[cfg(feature = "devices")]
                            {
                                self.cut = Some(s.clock);
                            }
                        }
                        if running {
                            if moved {
                                for bus in &mut self.buses {
                                    bus.relocate(*frame);
                                }
                            }
                        } else {
                            // Like a DAW, Play starts at once wherever it
                            // is, with the mix as it stands.
                            for bus in &mut self.buses {
                                bus.settle_level();
                                bus.restart(*frame);
                            }
                        }
                    }
                }
                Command::Repeat(e, on) => {
                    if epoch == *e {
                        s.repeat = *on;
                    }
                }
                Command::Wrap(e, end) => {
                    if epoch == *e && self.route.wrap.is_some() {
                        self.route.wrap = Some(*end);
                    }
                }
            }
            // The only other endpoint frees slots.
            self.retired.push(cmd).unwrap_or_else(|_| unreachable!());
        }
        if told {
            self.tell_transport();
        }
    }
    /// What Repeat plays now: the range it repeats, or the song to its end.
    fn playhead(&self) -> Playhead {
        let s = &self.state;
        let looping = if s.repeat {
            match self.route.wrap {
                Some(end) => Some([0, end]),
                None => self.route.visits.get(s.visit).copied(),
            }
        } else {
            None
        };
        Playhead { looping }
    }
    /// Tell every insert what the transport plays. No allocation.
    fn tell_transport(&mut self) {
        let playhead = self.playhead();
        for bus in &mut self.buses {
            bus.transport(&playhead);
        }
    }
    fn project(&self, frames: usize) {
        self.horizon.open(
            &self.state,
            (&self.route.visits, self.route.wrap),
            self.started,
            frames,
        );
    }
    fn boundary(&mut self, frames: usize) {
        self.claim();
        self.project(frames);
    }
    /// Take the commands waiting for the next block without rendering it,
    /// so a start can begin before the queued audio has played.
    #[cfg(feature = "devices")]
    fn accept(&mut self) {
        self.boundary(0);
    }
    #[cfg(feature = "devices")]
    fn device_block(&mut self, out: &mut [Stereo], burst: usize) -> bool {
        self.claim();
        if self.state.playing {
            let pos = self.state.position;
            let (end, _) = self.state.turn(&self.route.visits, self.route.wrap);
            let span = (end - pos).min(out.len() as u64);
            // A block is at most one page long. Every later entry into an
            // interval or visit is already pinned through the rest of this
            // block. Only the streams sounding at its start may need more.
            let mut ready = true;
            let mut check = |event: &Event| ready &= event.device_ready(pos, span, burst);
            if let Some(solo) = &self.route.solo {
                check(solo);
            } else if self.state.ended_at.is_none() {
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
    fn sample(&mut self, remaining: usize) -> Result<Stereo, Fault> {
        if let Some(event) = &self.route.solo {
            return event.sample(self.state.position).ok_or(Fault::MissingPage);
        }
        let (turn, _) = self.state.turn(&self.route.visits, self.route.wrap);
        let remaining = (remaining as u64).min(turn - self.state.position) as usize;
        let carry = (&mut self.route.carry[..], self.declick);
        match self.state.ended_at {
            // Nothing new starts after the end. Effects hold its last frame.
            Some(end) => Self::mix(
                &self.timeline,
                &mut self.buses,
                end - 1,
                false,
                remaining,
                carry,
            ),
            None => Self::mix(
                &self.timeline,
                &mut self.buses,
                self.state.position,
                true,
                remaining,
                carry,
            ),
        }
    }
    fn mix(
        timeline: &Timeline,
        buses: &mut [Bus],
        pos: u64,
        live: bool,
        remaining: usize,
        (carry, declick): (&mut [Option<Carry>], u64),
    ) -> Result<Stereo, Fault> {
        let mut result = Ok(());
        let mut add = |e: &Event, frame: u64, gain: f32| {
            if result.is_ok() {
                match e.sample(frame) {
                    Some(x) if finite(x) => buses[e.bus].add(x.map(|v| v * gain)),
                    Some(_) => result = Err(Fault::NonFinite),
                    None => result = Err(Fault::MissingPage),
                }
            }
        };
        if live {
            timeline.active(pos, &mut |e| add(e, pos, 1.));
        }
        for slot in carry {
            let Some(c) = slot else { continue };
            let mut ringing = false;
            timeline.active(c.at, &mut |e| {
                if let Some(gain) = e.carried(c, declick) {
                    ringing = true;
                    add(e, c.at, gain);
                }
            });
            c.at += 1;
            if !ringing {
                *slot = None;
            }
        }
        result?;
        let mut total = [0.0f64; 2];
        for i in (0..buses.len()).rev() {
            let bus = &mut buses[i];
            let y = bus.tick(pos, remaining);
            if !finite(y) {
                return Err(Fault::NonFinite);
            }
            if let Some(n) = buses[i].sends.as_ref().map(Vec::len) {
                for k in 0..n {
                    let (target, gain) = buses[i].sends.as_ref().unwrap()[k];
                    if gain != 0.0 {
                        buses[target].add([y[0] * gain, y[1] * gain]);
                    }
                }
            } else if let Some(p) = buses[i].parent {
                buses[p].add(y);
            } else {
                total[0] += y[0] as f64;
                total[1] += y[1] as f64;
            }
        }
        Ok(total.map(|x| x as f32))
    }
    fn advance(&mut self) {
        match self
            .state
            .advance_by(&self.route.visits, self.route.wrap, 1)
        {
            Jump::None => {}
            Jump::Visit => {
                for bus in &mut self.buses {
                    bus.restart(self.state.position);
                }
                self.tell_transport();
            }
            // Like FL Studio, Repeat keeps echoes, reverb and releases
            // ringing into the next pass instead of starting them over.
            Jump::Loop(end) => {
                carry(&mut self.route.carry, end, Some(self.state.position));
                for bus in &mut self.buses {
                    bus.relocate(self.state.position);
                }
            }
            Jump::End(end) => {
                carry(&mut self.route.carry, end, None);
                for bus in &mut self.buses {
                    bus.ring_out();
                }
            }
        }
    }
    fn process(&mut self, out: &mut [Stereo]) {
        self.boundary(out.len());
        self.render(out);
    }
    /// Hand out each metered bus's peak since the last call and start it
    /// over. Bounded by the bus count. No allocation, lock or system call.
    fn take_peaks(&mut self, mut each: impl FnMut(usize, Stereo)) {
        for (i, bus) in self.buses.iter_mut().enumerate() {
            if bus.meter {
                each(i, std::mem::take(&mut bus.peak));
            }
        }
    }
    fn render(&mut self, out: &mut [Stereo]) {
        out.fill([0.; 2]);
        let len = out.len();
        for (i, dst) in out.iter_mut().enumerate() {
            if !self.state.playing {
                break;
            }
            match self.sample(len - i) {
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
        self.state.clock += out.len() as u64;
    }
}

fn finite(x: Stereo) -> bool {
    x.into_iter().all(f32::is_finite)
}

/// Let the pass that ended at `end` ring on. Use a free slot, or cut the
/// pass that has rung longest.
fn carry(slots: &mut [Option<Carry>; CARRIES], end: u64, restart: Option<u64>) {
    if let Some(slot) = slots
        .iter_mut()
        .max_by_key(|c| c.map_or(u64::MAX, |c| c.at - c.end))
    {
        *slot = Some(Carry {
            at: end,
            end,
            restart,
        });
    }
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
    timeline: Timeline,
    events: BTreeMap<u64, Arc<Event>>,
    buses: BTreeMap<u64, usize>,
    /// Metered bus IDs and their render-side index.
    metered: BTreeMap<u64, usize>,
    controls: BTreeMap<u64, BTreeMap<String, usize>>,
    media: Bank,
    visits: Arc<[[u64; 2]]>,
    send: Producer<Command>,
    outstanding: usize,
    retired: Consumer<Command>,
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
        let feedback = Arc::new(driver::Feedback::default());
        let horizon = Arc::new(horizon::Horizon::default());
        let mut engine = Engine {
            horizon: horizon.clone(),
            declick: u64::from(rate) / 200,
            stop: stop.clone(),
            buses: Vec::with_capacity(MAX_BUSES),
            timeline: Timeline::default(),
            route: Route::default(),
            pending,
            retired: back,
            state: Status::default(),
            started: 0,
            played_epoch: None,
            #[cfg(feature = "devices")]
            cut: None,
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
            timeline: Timeline::default(),
            events: BTreeMap::new(),
            buses: BTreeMap::new(),
            metered: BTreeMap::new(),
            controls: BTreeMap::new(),
            media: Bank::new(rate, output != Output::Manual),
            visits: Arc::default(),
            send,
            outstanding: 0,
            retired,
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
    /// The loudest sample each metered bus has played on each side since
    /// the last call, after its insert and level, as linear gain. Reading
    /// starts each over at zero. Device output counts only the frames the
    /// device has played, like `status`, and never audio that Stop cut.
    pub fn peaks(&mut self) -> BTreeMap<u64, Stereo> {
        self.metered
            .iter()
            .map(|(&id, &bus)| (id, self.feedback.peaks.take(bus)))
            .collect()
    }
    /// Register mono or stereo WAV and return its length in source frames.
    pub fn wav(&mut self, id: u64, path: &Path) -> Result<u64> {
        self.media.wav(id, path)
    }
    /// Release the registration after an audition. Active routes own
    /// their PCM or stream cursor until the writer retires them.
    pub fn forget_media(&mut self, id: u64) {
        self.media.forget(id);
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
    /// Queue one atomic edit against the last accepted revision (initially zero).
    /// `revision` must exceed `base`. Rejection leaves the base unchanged.
    /// [`Status::revision`] reports the latest edit applied at an output boundary.
    pub fn submit(&mut self, base: u64, revision: u64, edits: Vec<Edit>) -> Result<()> {
        self.revise(base, revision, edits, false)
    }
    /// Replace the whole graph at the next block, built from `edits` as a
    /// first `submit` builds one: every bus, insert, control, meter and
    /// hit. The output, its clock and the transport carry on, so a song
    /// plays on from where it is, as after a jump. Instruments strike the
    /// notes that sound there and effects start fresh. The running graph
    /// travels back to the writer whole. A replacement can keep the same revision.
    pub fn replace(&mut self, base: u64, revision: u64, edits: Vec<Edit>) -> Result<()> {
        self.revise(base, revision, edits, true)
    }
    fn revise(&mut self, base: u64, revision: u64, edits: Vec<Edit>, fresh: bool) -> Result<()> {
        self.ready()?;
        // A new graph for the same song, such as its pattern, can keep the
        // revision.
        ensure!(
            base == self.revision && (revision > base || fresh && revision == base),
            "stale or non-increasing revision"
        );
        // A fresh graph knows no earlier bus, control or hit, and lets go
        // of every hit the running one plays.
        let (none, nothing) = (BTreeMap::new(), BTreeMap::new());
        let (known, knobs) = if fresh {
            (&none, &nothing)
        } else {
            (&self.buses, &self.controls)
        };
        let mut tree = if fresh {
            Timeline::default()
        } else {
            self.timeline.clone()
        };
        let mut delta: BTreeMap<u64, Option<Arc<Event>>> = if fresh {
            self.events.keys().map(|&id| (id, None)).collect()
        } else {
            BTreeMap::new()
        };
        let mut added = BTreeMap::new();
        let mut changes = Vec::new();
        let mut controls = BTreeMap::new();
        let mut meters = BTreeMap::new();
        let mut count = if fresh { 0 } else { self.events.len() };
        for edit in edits {
            let index = |id: &u64| {
                added
                    .get(id)
                    .or_else(|| known.get(id))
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
                    let i = known.len() + added.len();
                    ensure!(i < MAX_BUSES, "too many buses");
                    added.insert(id, i);
                    changes.push(Change::Bus(Some(bus)));
                }
                Edit::Level { id, level, ramp } => {
                    ensure!(finite(level), "non-finite level");
                    changes.push(Change::Level(index(&id)?, level, ramp));
                }
                Edit::Mix { id, mix, ramp } => {
                    ensure!(
                        mix.is_finite() && (0.0..=1.0).contains(&mix),
                        "invalid insert mix"
                    );
                    changes.push(Change::Mix(index(&id)?, mix, ramp));
                }
                Edit::Sends { id, sends } => {
                    let src = index(&id)?;
                    let resolved = sends
                        .map(|list| {
                            list.into_iter()
                                .map(|(to, gain)| {
                                    let dst = index(&to)?;
                                    ensure!(dst < src, "send target must precede source bus");
                                    ensure!(gain.is_finite() && gain >= 0.0, "invalid send gain");
                                    Ok((dst, gain))
                                })
                                .collect::<Result<Vec<_>>>()
                        })
                        .transpose()?;
                    changes.push(Change::Sends(src, resolved));
                }
                Edit::Patch {
                    id,
                    previous,
                    mut patch,
                } => {
                    let prior = previous
                        .map(|i| known.get(&i).copied().context("Unknown previous patch bus"))
                        .transpose()?;
                    controls.insert(id, patch.controls().unwrap().names());
                    changes.push(Change::Insert(index(&id)?, Some(patch), prior));
                }
                Edit::Insert { id, mut effect } => {
                    controls.insert(id, effect.controls().map(|c| c.names()).unwrap_or_default());
                    changes.push(Change::Insert(index(&id)?, Some(effect), None))
                }
                Edit::Bypass { id } => {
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
                        .or_else(|| knobs.get(&id))
                        .and_then(|map| map.get(&name))
                        .context("unknown insert control")?;
                    changes.push(Change::Control(index(&id)?, *slot, value, ramp));
                }
                Edit::Meter { id } => {
                    let bus = index(&id)?;
                    meters.insert(id, bus);
                    changes.push(Change::Meter(bus));
                }
                Edit::Track { id, info } => changes.push(Change::Track(index(&id)?, info)),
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
        ensure!(changes.len() <= 4096, "too many bus changes");
        let streams = self.media.stage(&delta)?;
        let preparation = streams.as_ref().map(|_| Preparation {
            _previous: self.media.leases(),
            canceled: Arc::default(),
        });
        let canceled = preparation.as_ref().map(|p| p.canceled.clone());
        let command = Command::Revision {
            revision,
            timeline: tree.clone(),
            changes,
            preparation,
            layout: fresh.then(|| Vec::with_capacity(MAX_BUSES)),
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
        self.timeline = tree;
        self.revision = revision;
        if fresh {
            self.buses = added;
            self.metered = meters;
            self.controls = controls;
        } else {
            self.buses.extend(added);
            self.metered.extend(meters);
            self.controls.extend(controls);
        }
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
    /// Play the visits from `frame` at once, as a DAW does, with nothing
    /// to prepare. Effects start fresh and, like FL Studio's Play truncated
    /// notes, instruments strike the notes that sound at `frame`.
    pub fn play_from(
        &mut self,
        epoch: u64,
        visits: Vec<[u64; 2]>,
        repeat: bool,
        visit: usize,
        frame: u64,
    ) -> Result<()> {
        self.play_route(
            epoch,
            visits,
            (repeat, None, false),
            visit,
            frame,
            Entry::Cold,
        )
    }
    /// Move playback to `frame` at once, as a click on a DAW's ruler does,
    /// with nothing to prepare. Like FL Studio with plugins left running, a
    /// route that is playing keeps its mix going, as at the loop point:
    /// effects keep their history, the pass so far rings on and
    /// instruments end their held notes and strike the ones that sound at
    /// `frame`. Later jumps between visits start effects fresh. Stopped
    /// output starts cold, as `play_from` does.
    pub fn jump_from(
        &mut self,
        epoch: u64,
        visits: Vec<[u64; 2]>,
        repeat: bool,
        visit: usize,
        frame: u64,
    ) -> Result<()> {
        self.play_route(
            epoch,
            visits,
            (repeat, None, false),
            visit,
            frame,
            Entry::Jump,
        )
    }
    /// `jump_from` for a song played as one visit, as `play_song_from` plays it.
    pub fn jump_song_from(
        &mut self,
        epoch: u64,
        [end, until]: [u64; 2],
        repeat: bool,
        frame: u64,
    ) -> Result<()> {
        ensure!(0 < end && end <= until, "invalid song end");
        self.play_route(
            epoch,
            vec![[0, until]],
            (repeat, Some(end), false),
            0,
            frame,
            Entry::Jump,
        )
    }
    /// Play a song from zero until `until`. Repeat starts over at `end`
    /// unless the start is already past it. Without Repeat the song keeps
    /// playing through the silence after its end, so releases and echoes
    /// finish and the playhead can run into empty bars.
    pub fn play_song_from(
        &mut self,
        epoch: u64,
        [end, until]: [u64; 2],
        repeat: bool,
        frame: u64,
    ) -> Result<()> {
        ensure!(0 < end && end <= until, "invalid song end");
        self.play_route(
            epoch,
            vec![[0, until]],
            (repeat, Some(end), false),
            0,
            frame,
            Entry::Cold,
        )
    }
    /// Play the visits once from `frame` in the first, then let the tails
    /// ring out with nothing new starting, like the remainder a DAW renders
    /// after a passage. Notes that ended keep releasing, held notes fade
    /// out quickly, clips stop, instruments get a note-off and effects ring
    /// on at the last frame's automation. The playhead keeps counting.
    pub fn play_out(&mut self, epoch: u64, visits: Vec<[u64; 2]>, frame: u64) -> Result<()> {
        self.play_route(epoch, visits, (false, None, true), 0, frame, Entry::Cold)
    }
    /// Move the end of the playing song. Repeat follows it at once.
    pub fn set_wrap(&mut self, epoch: u64, end: u64) -> Result<()> {
        self.ready()?;
        ensure!(epoch == self.stop.epoch(), "stale song end");
        ensure!(end > 0, "invalid song end");
        self.queue(Command::Wrap(epoch, end))
    }
    fn play_route(
        &mut self,
        epoch: u64,
        visits: Vec<[u64; 2]>,
        (repeat, wrap, ring): (bool, Option<u64>, bool),
        visit: usize,
        frame: u64,
        entry: Entry,
    ) -> Result<()> {
        self.ready()?;
        ensure!(epoch == self.stop.epoch(), Superseded("stale start"));
        ensure!(
            visits.len() <= 65536
                && visits.iter().all(|[a, b]| a < b)
                && visits
                    .get(visit)
                    .is_some_and(|[a, b]| (*a..*b).contains(&frame)),
            "invalid route or start"
        );
        let pins = self
            .media
            .prime_checked(&visits, frame, self.burst(), &|| self.stop.epoch() != epoch)?;
        self.start(
            epoch,
            Route {
                visits: visits.into(),
                wrap,
                solo: None,
                pins,
                ring,
                carry: Default::default(),
            },
            repeat,
            (visit, frame),
            entry,
        )
    }
    /// Give a playing song a new route where it is, as a looping pattern
    /// takes its new length: a frame inside a visit stays, and one past it
    /// plays the same point of the first visit. The mix goes on, as for a
    /// jump, and nothing queued is skipped. Stopped output waits for Play.
    pub fn reroute(&mut self, epoch: u64, visits: Vec<[u64; 2]>, repeat: bool) -> Result<()> {
        ensure!(
            !visits.is_empty() && visits.iter().all(|[a, b]| a < b),
            "invalid route or start"
        );
        // Pin streamed pages where the renderer will be.
        let (_, at) = self.horizon.read(self.serial, self.requested_frame)?;
        let (visit, frame) = place(at, &visits);
        self.play_route(
            epoch,
            visits,
            (repeat, None, false),
            visit,
            frame,
            Entry::Keep,
        )
    }
    pub fn audition(&mut self, epoch: u64, hit: Hit) -> Result<()> {
        self.ready()?;
        ensure!(epoch == self.stop.epoch(), Superseded("stale start"));
        let frame = hit.start;
        let visits: Arc<[[u64; 2]]> = Arc::from([[frame, hit.stop]]);
        let e = self.media.resolve(0, hit)?;
        let mut pins = media::Pins::default();
        pins.reserve(&e, &visits, frame, self.burst())?;
        pins.activate();
        self.start(
            epoch,
            Route {
                visits,
                wrap: None,
                solo: Some(e),
                pins: Arc::new(BTreeMap::from([(0, Arc::new(pins))])),
                ring: false,
                carry: Default::default(),
            },
            false,
            (0, frame),
            Entry::Cold,
        )
    }
    fn start(
        &mut self,
        epoch: u64,
        mut route: Route,
        repeat: bool,
        (visit, frame): (usize, u64),
        entry: Entry,
    ) -> Result<()> {
        let serial = self.serial + 1;
        let visits = route.visits.clone();
        let leases = route
            .solo
            .is_none()
            .then(|| std::mem::take(&mut route.pins));
        ensure!(epoch == self.stop.epoch(), Superseded("start cancelled"));
        self.queue(Command::Start {
            epoch,
            serial,
            route,
            repeat,
            visit,
            frame,
            entry,
            _previous: self.media.leases(),
            activate: leases.clone(),
        })?;
        self.serial = serial;
        self.requested = epoch;
        self.requested_frame = frame;
        self.media.commit(None, leases);
        self.visits = visits;
        Ok(())
    }
    pub fn set_repeat(&mut self, epoch: u64, repeat: bool) -> Result<()> {
        self.ready()?;
        ensure!(epoch == self.stop.epoch(), Superseded("stale repeat"));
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
            e.take_peaks(|bus, peak| self.feedback.peaks.add(bus, peak));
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
