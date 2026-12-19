//! The writer keeps a blueprint of committed inserts and prepares a bounded
//! set of immutable visit checkpoints. PCM is never retained or substituted.
//! Render-side restores use only the current route's preallocated snapshots.
use super::*;
use crate::processor::{reserve_budget, Program, Schedule, Scheduled, State};
use std::{any::Any, collections::BTreeSet, sync::atomic::AtomicUsize};

const MIB: usize = 1024 * 1024;
const MAX_STATE: usize = 12 * MIB;
const MAX_TOTAL: usize = 64 * MIB;
const MAX_ENTRIES: usize = 128;
const CHUNK: u64 = 128;

// Count snapshots until their last owner retires on the writer, including
// queued and previous starts. Templates and the one temporary graph are
// separate. Expensive guest modules and event arrays are shared by reference.
pub(super) struct Reservation(Arc<AtomicUsize>, usize);
impl Reservation {
    fn new(used: &Arc<AtomicUsize>, size: usize) -> Option<Self> {
        reserve_budget(used, size, MAX_TOTAL, SeqCst)?;
        Some(Self(used.clone(), size))
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, SeqCst);
    }
}

pub(super) enum Blueprint {
    None,
    Program(Program, Schedule),
    Delay(Vec<(usize, Stereo)>, u64, u64),
    Patch(Box<Patch>, Reservation),
    Stateless(Box<dyn Effect>),
    Unsupported,
}

impl Blueprint {
    fn new(effect: &dyn Effect, used: &Arc<AtomicUsize>) -> Self {
        let any = effect as &dyn Any;
        if let Some(s) = any.downcast_ref::<Scheduled>() {
            let (program, schedule) = s.template();
            Self::Program(program, schedule)
        } else if let Some(d) = any.downcast_ref::<Delay>() {
            let (taps, end, fade) = d.settings();
            Self::Delay(taps, end, fade)
        } else if let Some(p) = any.downcast_ref::<Patch>() {
            let size = p.graph.history_bytes();
            if size <= MAX_STATE {
                if let Some(lease) = Reservation::new(used, size) {
                    return Self::Patch(Box::new(p.clone()), lease);
                }
            }
            Self::Unsupported
        } else if let Some(copy) = effect.clone_stateless() {
            Self::Stateless(copy)
        } else {
            Self::Unsupported
        }
    }
    fn size(&self) -> usize {
        match self {
            Self::Program(..) => 131072,
            Self::Delay(taps, ..) => {
                std::mem::size_of_val(&taps[..])
                    + taps.iter().map(|p| p.0).max().unwrap_or(1) * size_of::<Stereo>()
            }
            Self::Patch(_, lease) => lease.1,
            _ => 0,
        }
    }
    fn instantiate(&self, rate: u32) -> Result<Option<Box<dyn Effect>>> {
        Ok(Some(match self {
            Self::Program(p, schedule) => {
                let mut s = p.scheduled(rate, vec![])?;
                s.replace(&mut schedule.shared());
                Box::new(s)
            }
            Self::Delay(taps, end, fade) => Box::new(Delay::new(taps.clone(), *end, *fade)?),
            Self::Patch(p, _) => p.clone(),
            Self::Stateless(kernel) => {
                kernel.clone_stateless().context("missing stateless copy")?
            }
            Self::None => return Ok(None),
            Self::Unsupported => {
                anyhow::bail!("unsupported contextual insert or patch exceeds history budget")
            }
        }))
    }
}

struct Track {
    parent: Option<usize>,
    sends: Option<Vec<(usize, f32)>>,
    level: Stereo,
    wet: f32,
    insert: Blueprint,
}

pub(super) enum Update {
    Bus(Option<usize>, Stereo),
    Level(usize, Stereo),
    Mix(usize, f32),
    Sends(usize, Option<Vec<(usize, f32)>>),
    Insert(usize, Blueprint),
    Schedule(usize, Schedule),
}

enum Saved {
    Empty,
    Guest(State),
    Delay(Delay),
    Patch(crate::graph::Graph),
}
struct Snapshot {
    inserts: Vec<Saved>,
    _lease: Reservation,
}
impl Snapshot {
    fn capture(buses: &[Bus], lease: Reservation) -> Result<Self> {
        let mut inserts = Vec::with_capacity(buses.len());
        for bus in buses {
            let Some(effect) = bus.effect.as_deref() else {
                inserts.push(Saved::Empty);
                continue;
            };
            let any = effect as &dyn Any;
            inserts.push(if let Some(s) = any.downcast_ref::<Scheduled>() {
                Saved::Guest(s.checkpoint()?)
            } else if let Some(d) = any.downcast_ref::<Delay>() {
                Saved::Delay(d.clone())
            } else if let Some(p) = any.downcast_ref::<Patch>() {
                Saved::Patch(p.graph.history())
            } else {
                Saved::Empty
            });
        }
        Ok(Self {
            inserts,
            _lease: lease,
        })
    }
    fn restore(&self, buses: &mut [Bus]) {
        // A later insertion always invalidates its slot before replacement.
        // No previous-generation state can be applied to a different kernel.
        for (bus, state) in buses.iter_mut().zip(&self.inserts) {
            if !bus.contextual {
                continue;
            }
            if let Some(effect) = bus.effect.as_deref_mut() {
                let any = effect as &mut dyn Any;
                match state {
                    Saved::Empty => {}
                    Saved::Guest(s) => any.downcast_mut::<Scheduled>().unwrap().restore(s),
                    Saved::Delay(d) => any.downcast_mut::<Delay>().unwrap().resume(d),
                    Saved::Patch(p) => {
                        let live = any.downcast_mut::<Patch>().unwrap();
                        live.graph.resume(p);
                        live.cold = false;
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct History(BTreeMap<u64, Arc<Snapshot>>);
impl History {
    pub fn retire(&mut self, finished: &mut Producer<Self>) {
        if !self.0.is_empty() {
            // Only transfer ownership. The writer drops the map and leases.
            finished
                .push(std::mem::take(self))
                .unwrap_or_else(|_| unreachable!());
        }
    }
    pub fn apply(&self, buses: &mut [Bus], frame: u64, start: bool) {
        let saved = self.0.get(&frame);
        for (index, bus) in buses.iter_mut().enumerate() {
            if start {
                bus.contextual = !self.0.is_empty();
            }
            // Never copy a guest's cold image just to overwrite it with
            // the checkpoint. Sums are clear at every healthy boundary.
            if !bus.contextual
                || saved.is_none_or(|s| matches!(s.inserts.get(index), None | Some(Saved::Empty)))
            {
                bus.reset();
            }
        }
        if let Some(snapshot) = saved {
            snapshot.restore(buses);
        }
    }
}

#[derive(Default)]
pub(super) struct Plan {
    tracks: Vec<Track>,
    templates: Arc<AtomicUsize>,
    snapshots: Arc<AtomicUsize>,
    cache: BTreeMap<u64, Arc<Snapshot>>,
}
impl Plan {
    pub fn stage(&self, changes: &[Change]) -> Vec<Update> {
        changes
            .iter()
            .filter_map(|change| match change {
                Change::Bus(Some(bus)) => Some(Update::Bus(bus.parent, bus.current)),
                Change::Level(i, level, _) => Some(Update::Level(*i, *level)),
                Change::Mix(i, mix, _) => Some(Update::Mix(*i, *mix)),
                Change::Sends(i, sends) => Some(Update::Sends(*i, sends.clone())),
                Change::Insert(i, insert, _) => Some(Update::Insert(
                    *i,
                    insert
                        .as_deref()
                        .map_or(Blueprint::None, |e| Blueprint::new(e, &self.templates)),
                )),
                Change::Schedule(i, lanes) => Some(Update::Schedule(*i, lanes.shared())),
                // Control edits are one-shot live changes, not score automation.
                _ => None,
            })
            .collect()
    }
    // Stage against the exact post-edit blueprint. Each swap leaves the
    // inverse in the same slot, so failed priming or admission can roll back.
    pub fn apply(&mut self, updates: &mut [Update], rollback: bool) {
        self.cache.clear();
        if rollback {
            updates.reverse();
        }
        for change in updates {
            match change {
                Update::Bus(_, _) if rollback => {
                    self.tracks.pop();
                }
                Update::Bus(parent, level) => self.tracks.push(Track {
                    parent: *parent,
                    sends: None,
                    level: *level,
                    wet: 1.0,
                    insert: Blueprint::None,
                }),
                Update::Level(i, level) => std::mem::swap(&mut self.tracks[*i].level, level),
                Update::Mix(i, mix) => std::mem::swap(&mut self.tracks[*i].wet, mix),
                Update::Sends(i, sends) => std::mem::swap(&mut self.tracks[*i].sends, sends),
                Update::Insert(i, insert) => std::mem::swap(&mut self.tracks[*i].insert, insert),
                Update::Schedule(i, schedule) => {
                    if let Blueprint::Program(_, current) = &mut self.tracks[*i].insert {
                        std::mem::swap(current, schedule);
                    }
                }
            }
        }
    }
    pub fn prepare(
        &mut self,
        rate: u32,
        timeline: &Timeline,
        media: &Bank,
        starts: impl Iterator<Item = u64>,
        cancelled: impl Fn() -> bool,
    ) -> Result<History> {
        let mut history = History::default();
        if self
            .tracks
            .iter()
            .all(|t| matches!(t.insert, Blueprint::None | Blueprint::Stateless(_)))
        {
            return Ok(history);
        }
        let mut destinations = BTreeSet::new();
        for frame in starts.filter(|&s| s > 0) {
            destinations.insert(frame);
            ensure!(
                destinations.len() <= MAX_ENTRIES,
                "too many selection history entries"
            );
        }
        if destinations.is_empty() {
            return Ok(history);
        }
        let bytes = self
            .tracks
            .iter()
            .map(|track| size_of::<Saved>() + track.insert.size())
            .sum::<usize>();
        ensure!(
            bytes <= MAX_STATE && bytes * destinations.len() <= MAX_TOTAL,
            "selection history exceeds budget"
        );
        let mut targets = Vec::new();
        for target in destinations {
            if let Some(cached) = self.cache.get(&target) {
                history.0.insert(target, cached.clone());
            } else {
                targets.push(target);
            }
        }
        let Some(&end) = targets.last() else {
            return Ok(history);
        };
        ensure!(
            end <= WARM_SECONDS * rate as u64,
            "selection history exceeds 30 minutes"
        );
        let mut buses = Vec::with_capacity(self.tracks.len());
        for track in &self.tracks {
            ensure!(!cancelled(), "selection start cancelled");
            let mut bus = Bus::new(track.parent, track.level);
            bus.sends = track.sends.clone();
            bus.set_wet(track.wet);
            bus.effect = track.insert.instantiate(rate)?;
            bus.contextual = true;
            bus.reset();
            buses.push(bus);
        }
        let mut timeline = timeline.clone();
        let media = media.fork(&mut timeline)?;
        let _pins = media.prime_checked(&[[0, end]], 0, CHUNK as usize, &cancelled)?;
        let mut pos = 0;
        for target in targets {
            if let Some((&at, cached)) = self.cache.range(pos..target).next_back() {
                cached.restore(&mut buses);
                pos = at;
            }
            while pos < target {
                ensure!(!cancelled(), "selection start cancelled");
                media.sync_at(pos, None, &cancelled)?;
                let until = target.min(pos + CHUNK);
                while pos < until {
                    match Engine::mix(&timeline, &mut buses, pos, true, (&mut [], 0)) {
                        Ok(sample) if finite(sample) => {}
                        result => anyhow::bail!(
                            "selection preparation at frame {pos}: {:?}",
                            result.err().unwrap_or(Fault::NonFinite)
                        ),
                    }
                    pos += 1;
                }
            }
            let lease = loop {
                if self.cache.len() < MAX_ENTRIES {
                    if let Some(lease) = Reservation::new(&self.snapshots, bytes) {
                        break lease;
                    }
                }
                ensure!(
                    self.cache.pop_first().is_some(),
                    "selection histories still active or awaiting retirement"
                );
            };
            let state = Arc::new(Snapshot::capture(&buses, lease)?);
            self.cache.insert(target, state.clone());
            history.0.insert(target, state);
        }
        ensure!(!cancelled(), "selection start cancelled");
        Ok(history)
    }
}
