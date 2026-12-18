use crate::{
    playlist::{Note, Playlist},
    score::{Keys, Score},
    Effect, Output, Stop, Voice,
};
use anyhow::{bail, ensure, Context, Result};
use philoop_engine::session::{Edit, Hit, Patch, Session as Engine, Source};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Trusted native implementation of a specific authoring source. Validate
/// the complete declaration for each role, even for an empty instrument.
pub trait Processor: Send + Sync {
    /// Explicitly opt into extra dependencies or automation and check their
    /// verified identities here. Source matching alone does not cover them.
    fn admit(&self, spec: &Value, _pins: &Value) -> Result<()> {
        ensure!(
            spec.get("function").is_none_or(|name| name == "process"),
            "custom entry point requires explicit admission"
        );
        for key in ["files", "automation"] {
            ensure!(
                spec.get(key)
                    .is_none_or(|v| v.as_object().is_some_and(|m| m.is_empty())),
                "processor requires explicit admission of {key}"
            );
        }
        Ok(())
    }
    fn voice(
        &self,
        _spec: &Value,
        _id: &str,
        _note: &Value,
        _span: [u64; 2],
        _rate: u32,
        _frames: u64,
    ) -> Result<(Arc<dyn Voice>, u64)> {
        bail!("no event kernel registered")
    }
    /// Optional processing on the instrument's own voice sum.
    fn effect(&self, _spec: &Value, _rate: u32, _frames: u64) -> Result<Option<Box<dyn Effect>>> {
        bail!("processor declaration unsupported")
    }
    /// Track inputs and an instrument's own sum are distinct roles.
    fn insert(&self, _spec: &Value, _rate: u32, _frames: u64) -> Result<Option<Box<dyn Effect>>> {
        bail!("no track insert registered")
    }
}

#[derive(Default, Clone)]
pub struct Registry(BTreeMap<String, Arc<dyn Processor>>, BTreeSet<String>);
impl Registry {
    /// Allow this exact isolated compiled image and source declaration for preparation.
    pub fn authorize(&mut self, identity: &str) {
        self.1.insert(identity.to_owned());
    }
    pub(crate) fn check(&self, node: &Value) -> Result<()> {
        let id = node["identity"].as_str().context("processor identity")?;
        ensure!(
            self.1.contains(id),
            "authorize compiled processor {id} before playback"
        );
        Ok(())
    }
    pub fn register(&mut self, sha256: &str, processor: Arc<dyn Processor>) {
        self.0.insert(sha256.into(), processor);
    }
    fn find(&self, score: &Score, spec: &Value) -> Result<Arc<dyn Processor>> {
        let name = spec["source"]
            .as_str()
            .context("expected declared source")?;
        let digest = score.files[name].as_str().context("unverified source")?;
        let processor = self
            .0
            .get(digest)
            .cloned()
            .or_else(|| crate::starter::resolve(digest))
            .with_context(|| format!("no native processor registered for {name} ({digest})"))?;
        processor.admit(spec, &score.files)?;
        Ok(processor)
    }
}

pub struct Audio {
    pub engine: Engine,
    pub visits: Vec<[u64; 2]>,
    pub repeat: bool,
    /// Playing the whole song and the silence after it.
    pub song: bool,
    revision: u64,
    next: u64,
    tracks: BTreeMap<String, (u64, u64)>,
    levels: BTreeMap<String, [f32; 2]>,
    instruments: BTreeMap<String, (u64, Arc<dyn Processor>)>,
    scheduled: BTreeMap<(String, String), Vec<u64>>,
    racks: BTreeMap<String, Rack>,
    hits: BTreeMap<(String, String), u64>,
    active: BTreeSet<u64>,
    media: BTreeMap<String, u64>,
    root: PathBuf,
    leases: tempfile::TempDir,
}

struct Rack {
    slots: Vec<u64>,
    patches: Vec<String>,
}

fn names(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
}

pub(crate) fn patch(spec: &Value, score: &Score) -> Result<Box<Patch>> {
    ensure!(
        spec.get("inputs")
            .is_none_or(|p| p.as_object().is_some_and(|m| m.is_empty()))
            && spec.get("edits").is_none()
            && spec.get("input_gaps").is_none(),
        "unsupported patch routing, edits or input gaps"
    );
    Ok(Box::new(Patch::new(
        spec["graph"].clone(),
        score.rate,
        score.horizon(),
    )?))
}

impl Audio {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
    fn bus(&mut self, parent: Option<u64>, level: [f32; 2], edits: &mut Vec<Edit>) -> u64 {
        let id = self.id();
        edits.push(Edit::Bus { id, parent, level });
        id
    }
    fn media(&mut self, score: &Score, name: &str) -> Result<u64> {
        if let Some(id) = self.media.get(name) {
            return Ok(*id);
        }
        let id = self.id();
        // Stage and hash the same bytes. A replacement of the source path
        // after import cannot change the engine's read-only copy.
        let source = self.root.join(name).canonicalize()?;
        ensure!(source.starts_with(&self.root), "input escapes workspace");
        let path = self.leases.path().join(format!("{id}.wav"));
        let mut file = File::open(source)?;
        let mut out = File::create(&path)?;
        let mut digest = Sha256::new();
        let mut buf = [0; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            digest.update(&buf[..n]);
            out.write_all(&buf[..n])?;
        }
        drop(out);
        ensure!(
            score.files[name] == format!("{:x}", digest.finalize()),
            "workspace input changed: {name}"
        );
        self.engine
            .wav(id, &path)
            .with_context(|| format!("take {name}"))?;
        self.media.insert(name.into(), id);
        Ok(id)
    }
    // Leave the WAV rate with Philoop. Speed is the signed score multiplier,
    // and Hit.offset always counts source frames, even on a mixed-rate bus.
    fn sample_source(&mut self, score: &Score, name: &str, params: &Value) -> Result<Source> {
        let speed = match params.get("speed") {
            Some(value) => value.as_f64().context("invalid sample speed")?,
            None => 1.,
        };
        let media = self.media(score, name)?;
        Ok(if speed == 1. {
            Source::Media(media)
        } else {
            Source::Varispeed { media, speed }
        })
    }
    fn sample(
        &mut self,
        score: &Score,
        spec: &Value,
        bus: u64,
        level: f64,
        edits: &mut Vec<Edit>,
    ) -> Result<()> {
        let p = &spec["params"];
        ensure!(p.get("slices").is_none(), "unsupported sample slices");
        ensure!(
            spec.get("automation").is_none(),
            "unsupported sample automation"
        );
        let source = self.sample_source(
            score,
            spec["files"]["audio"].as_str().context("sample file")?,
            p,
        )?;
        let start = p["start"].as_u64().unwrap_or(0);
        if start < score.horizon() {
            edits.push(Edit::Put(Hit {
                id: self.id(),
                bus,
                start,
                stop: score.horizon(),
                offset: p["offset"].as_u64().unwrap_or(0),
                fade_in: 0,
                fade_out: 0,
                release: 0,
                level: [(level * p["gain"].as_f64().unwrap_or(1.)) as f32; 2],
                source,
            }));
        }
        Ok(())
    }
    pub fn reference(
        rate: u32,
        root: &Path,
        block: usize,
        output: Output,
        stop: Stop,
    ) -> Result<Self> {
        Ok(Self {
            engine: Engine::with_stop(rate, block, output, stop)?,
            visits: vec![],
            repeat: false,
            song: false,
            revision: 0,
            next: 0,
            tracks: BTreeMap::new(),
            levels: BTreeMap::new(),
            instruments: BTreeMap::new(),
            scheduled: BTreeMap::new(),
            racks: BTreeMap::new(),
            hits: BTreeMap::new(),
            active: BTreeSet::new(),
            media: BTreeMap::new(),
            root: root.to_owned(),
            leases: tempfile::tempdir()?,
        })
    }
    pub fn prepared(&self) -> bool {
        self.revision != 0
    }
    pub fn prepare(
        score: &Score,
        root: &Path,
        block: usize,
        output: Output,
        registry: Registry,
        stop: Stop,
        version: u64,
    ) -> Result<Self> {
        Self::prepare_route(score, root, (block, output), registry, stop, version, None)
    }
    /// A requested stem has one destination bus. Allocate no unrelated
    /// processors or sum tree, and preserve the score's original solo state.
    pub(crate) fn prepare_route(
        score: &Score,
        root: &Path,
        (block, output): (usize, Output),
        registry: Registry,
        stop: Stop,
        version: u64,
        stem: Option<(&str, bool)>,
    ) -> Result<Self> {
        let raw = &score.raw;
        ensure!(
            score.output == "score/mix",
            "downstream output {} has no native routing",
            score.output
        );
        score.validate_layout()?;
        // Bound aggregate memory and fuel before initializing any processor.
        let mut instances = 0u64;
        for (id, track) in crate::arrange::rows(raw, "tracks")? {
            if stem.is_some_and(|(name, _)| name != id) {
                continue;
            }
            for kind in ["instruments", "effects"] {
                for id in crate::arrange::names(track, kind)? {
                    let node = &raw[kind][id];
                    if node["op"] == "processor" {
                        instances += node["voices"].as_u64().context("voice count")?;
                        ensure!(instances <= 32, "more than 32 isolated processor instances");
                    }
                }
            }
        }
        let mut a = Self::reference(score.rate, root, block, output, stop)?;
        let mut edits = vec![];
        let mut tracks = score.track_ids();
        if let Some((id, _)) = stem {
            ensure!(tracks.contains(id), "unknown track {id}");
            tracks = BTreeSet::from([id]);
        }
        // Match compile_tracks' pairwise reduction with an explicit bus per sum.
        let ids: Vec<_> = tracks.into_iter().collect();
        // A small reserve for Playlist insertions cannot crowd out any
        // existing route. Include the sum tree and isolated voice buses.
        let used = ids.len() * 2
            + instances as usize
            + ids
                .iter()
                .map(|id| {
                    let row = &raw["tracks"][*id];
                    names(&row["effects"]).count() + names(&row["instruments"]).count()
                })
                .sum::<usize>();
        let reserve = if stem.is_none() && raw["playlist"].is_object() {
            (philoop_engine::session::MAX_BUSES.saturating_sub(used) / ids.len()).min(2)
        } else {
            0
        };
        let mut tree = vec![(0, ids.len(), None)];
        while let Some((start, len, parent)) = tree.pop() {
            if len > 1 {
                let split = len.next_power_of_two() / 2;
                let root = Some(a.bus(parent, [1.; 2], &mut edits));
                tree.push((start + split, len - split, root));
                tree.push((start, split, root));
                continue;
            }
            let id = ids[start];
            let t = &raw["tracks"][id];
            let levels = if matches!(stem, Some((_, true))) {
                [1.; 2]
            } else {
                score.levels(id)
            };
            a.levels.insert(id.to_string(), levels);
            let fader = a.bus(parent, levels, &mut edits);
            let mut bus = fader;
            let patches = names(&t["effects"]).map(str::to_owned).collect::<Vec<_>>();
            let movable = raw["playlist"].is_object()
                && patches.iter().all(|id| raw["effects"][id]["op"] == "patch");
            let mut slots = vec![fader];
            if movable {
                for _ in 0..reserve {
                    bus = a.bus(Some(bus), [1.; 2], &mut edits);
                    slots.push(bus);
                }
            }
            for key in names(&t["effects"]).collect::<Vec<_>>().into_iter().rev() {
                let spec = &raw["effects"][key];
                if spec["op"] == "mix" {
                    ensure!(
                        spec.get("automation").is_none(),
                        "effect {key}: automated mix"
                    );
                    let gain = spec["params"]["audio"].as_f64().unwrap_or(1.) as f32;
                    bus = a.bus(Some(bus), [gain; 2], &mut edits);
                    continue;
                }
                bus = a.bus(Some(bus), [1.; 2], &mut edits);
                slots.push(bus);
                if spec["op"] == "processor" {
                    a.install(score, &registry, ("effects", key), bus, &mut edits)?;
                    continue;
                }
                let effect: Box<dyn Effect> = match spec["op"].as_str() {
                    Some("native") => registry
                        .find(score, spec)
                        .and_then(|p| p.insert(spec, score.rate, score.horizon()))
                        .with_context(|| format!("effect {key}"))?
                        .context("missing insert")?,
                    Some("patch") => patch(spec, score).with_context(|| format!("effect {key}"))?,
                    _ => bail!("effect {key}: unsupported {}", spec["op"]),
                };
                edits.push(Edit::Insert { id: bus, effect });
            }
            if movable {
                slots.reverse();
                a.racks.insert(id.into(), Rack { slots, patches });
            }
            a.tracks.insert(id.into(), (fader, bus));
            for key in names(&t["instruments"]) {
                let spec = &raw["instruments"][key];
                let dest = a.bus(Some(bus), [1.; 2], &mut edits);
                match spec["op"].as_str() {
                    Some("processor") => {
                        a.install(score, &registry, ("instruments", key), dest, &mut edits)?
                    }
                    Some("patch") => edits.push(Edit::Insert {
                        id: dest,
                        effect: patch(spec, score).with_context(|| format!("instrument {key}"))?,
                    }),
                    Some("stock") => {
                        a.instruments
                            .insert(key.into(), (dest, Arc::new(crate::stock::Stock)));
                    }
                    Some("native") => {
                        ensure!(
                            spec.get("events")
                                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
                            "instrument {key}: explicit events need an event-stream processor"
                        );
                        let p = registry
                            .find(score, spec)
                            .with_context(|| format!("instrument {key}"))?;
                        if let Some(effect) = p
                            .effect(spec, score.rate, score.horizon())
                            .with_context(|| format!("instrument {key}"))?
                        {
                            edits.push(Edit::Insert { id: dest, effect })
                        }
                        a.instruments.insert(key.into(), (dest, p));
                    }
                    Some("sample") => a
                        .sample(score, spec, dest, 1., &mut edits)
                        .with_context(|| format!("instrument {key}"))?,
                    _ => bail!("instrument {key}: unsupported {}", spec["op"]),
                }
            }
        }
        let backing = &score.backing;
        if let Some(&(_, bus)) = a.tracks.get("backing") {
            match backing["op"].as_str() {
                Some("patch") => {
                    let level = raw["backing_gain"].as_f64().unwrap_or(1.) as f32;
                    let id = a.bus(Some(bus), [level; 2], &mut edits);
                    edits.push(Edit::Insert {
                        id,
                        effect: patch(backing, score).context("backing patch")?,
                    });
                }
                Some("sample") => a
                    .sample(
                        score,
                        backing,
                        bus,
                        raw["backing_gain"].as_f64().unwrap_or(1.),
                        &mut edits,
                    )
                    .context("backing sample")?,
                _ => bail!("unsupported backing {}", backing["op"]),
            }
        }
        for kind in ["clips", "notes"] {
            for id in raw[kind].as_object().into_iter().flat_map(|m| m.keys()) {
                if kind == "clips"
                    && stem.is_some_and(|(name, _)| {
                        raw[kind][id]["track"].as_str().unwrap_or("backing") != name
                    })
                {
                    continue;
                }
                if kind == "notes" && !a.direct_voice(score, id)? {
                    continue;
                }
                let hit = a.hit(score, kind, id)?;
                a.active.insert(hit.id);
                edits.push(Edit::Put(hit));
            }
        }
        a.engine.submit(0, version, edits)?;
        a.revision = version;
        Ok(a)
    }
    fn install(
        &mut self,
        score: &Score,
        registry: &Registry,
        (kind, key): (&str, &str),
        dest: u64,
        edits: &mut Vec<Edit>,
    ) -> Result<()> {
        let node = &score.raw[kind][key];
        registry
            .check(node)
            .with_context(|| format!("{kind}/{key}"))?;
        let program = crate::program::restore(node)?;
        let mut ids = vec![];
        let voices = crate::program::schedules(score, kind, key, score.horizon())?;
        for (events, balance) in voices.events.into_iter().zip(voices.balance) {
            let id = if kind == "effects" {
                dest
            } else {
                self.bus(Some(dest), [1.; 2], edits)
            };
            let effect = Box::new(
                program
                    .scheduled(score.rate, events)?
                    .with_balance(balance)?,
            );
            edits.push(Edit::Insert { id, effect });
            ids.push(id);
        }
        self.scheduled.insert((kind.into(), key.into()), ids);
        Ok(())
    }
    // Only routed native and stock instruments create individual hits.
    // Compiled instruments use their schedules. A disconnected alternative
    // stays in the score and has no destination, even on a live note edit.
    fn direct_voice(&self, score: &Score, key: &str) -> Result<bool> {
        let inst = score.raw["notes"][key]["instrument"]
            .as_str()
            .context("note instrument")?;
        Ok(self.instruments.contains_key(inst))
    }
    fn hit(&mut self, score: &Score, kind: &str, key: &str) -> Result<Hit> {
        self.build_hit(score, kind, key)
            .with_context(|| format!("{kind} {key}"))
    }
    fn build_hit(&mut self, score: &Score, kind: &str, key: &str) -> Result<Hit> {
        let v = &score.raw[kind][key];
        let id = *self
            .hits
            .entry((kind.into(), key.into()))
            .or_insert_with(|| {
                self.next += 1;
                self.next
            });
        if kind == "clips" {
            let clip = score.clip(v)?;
            let bus = self.tracks.get(clip.track).context("unknown track")?.1;
            Ok(Hit {
                id,
                bus,
                start: clip.span[0],
                stop: clip.span[1],
                offset: clip.offset,
                fade_in: clip.fades[0],
                fade_out: clip.fades[1],
                release: 0,
                level: clip
                    .balance
                    .map(|level| level * clip.gain.as_f64().unwrap_or(1.) as f32),
                source: self.sample_source(score, clip.file, v)?,
            })
        } else {
            let [start, stop] = score.span(&v["span"])?;
            let name = v["instrument"].as_str().context("instrument")?;
            let (bus, p) = self
                .instruments
                .get(name)
                .with_context(|| format!("unassigned instrument {name}"))?;
            let (voice, release) = p.voice(
                &score.raw["instruments"][name],
                key,
                v,
                [start, stop],
                score.rate,
                score.horizon(),
            )?;
            let end = stop.saturating_add(release).min(score.horizon());
            Ok(Hit {
                id,
                bus: *bus,
                start,
                stop: end,
                offset: 0,
                fade_in: 0,
                fade_out: 0,
                release: end - stop.min(end),
                level: crate::score::pan(v),
                source: Source::Voice(voice),
            })
        }
    }
    pub fn fits(&self, score: &Score, keys: &Keys) -> bool {
        keys.iter()
            .filter(|(kind, _)| kind == "rack")
            .all(|(_, id)| {
                self.racks.get(id).is_some_and(|rack| {
                    let effects = &score.raw["tracks"][id]["effects"];
                    names(effects).count() <= rack.slots.len()
                        && names(effects).all(|key| score.raw["effects"][key]["op"] == "patch")
                })
            })
    }

    pub fn update(
        &mut self,
        score: &Score,
        keys: &Keys,
        solo_changed: bool,
        version: u64,
    ) -> Result<()> {
        if !self.prepared() {
            return Ok(());
        }
        // A committed peer change or a cancelled repair may restore a bus
        // that is valid to inspect but cannot be sent to the running engine.
        score.validate_layout()?;
        ensure!(
            self.fits(score, keys),
            "This routing requires a new playback graph"
        );
        let mut edits = vec![];
        let mut active = vec![];
        let mut changed = vec![];
        let mut level = |key: &String| {
            let value = score.levels(key);
            if self.levels[key] != value {
                changed.push((key.clone(), value));
                edits.push(Edit::Level {
                    id: self.tracks[key].0,
                    level: value,
                    ramp: 64,
                });
            }
        };
        if solo_changed {
            self.tracks.keys().for_each(&mut level);
        } else {
            for (kind, key) in keys {
                if kind == "tracks" {
                    level(key)
                }
            }
        }
        let mut routed = vec![];
        for (_, id) in keys.iter().filter(|(kind, _)| kind == "rack") {
            let rack = &self.racks[id];
            let mut order = names(&score.raw["tracks"][id]["effects"])
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let active = order.len();
            for key in &rack.patches {
                if order.len() < rack.slots.len()
                    && !order.contains(key)
                    && score.raw["playlist"]["bypassed"][key][0] == *id
                    && score.raw["effects"][key]["op"] == "patch"
                    && !score.raw["tracks"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .any(|(_, t)| names(&t["effects"]).any(|name| name == key))
                {
                    order.push(key.clone());
                }
            }
            for (index, &bus) in rack.slots.iter().enumerate() {
                if let Some(key) = order.get(index) {
                    let previous = self
                        .racks
                        .values()
                        .find_map(|r| r.patches.iter().position(|k| k == key).map(|i| r.slots[i]));
                    let spec = &score.raw["effects"][key];
                    let mut patch = patch(spec, score)?;
                    if index >= active {
                        patch.bypass();
                    }
                    edits.push(Edit::Patch {
                        id: bus,
                        previous,
                        patch,
                    });
                } else if index < rack.patches.len() {
                    edits.push(Edit::Bypass { id: bus });
                }
            }
            routed.push((id, order));
        }
        for ((kind, id), buses) in &self.scheduled {
            if keys.contains(&(kind.clone(), id.clone()))
                || (kind == "instruments" && keys.contains(&("schedules".into(), id.clone())))
            {
                let voices = crate::program::schedules(score, kind, id, score.horizon())?;
                for ((&id, events), balance) in buses.iter().zip(voices.events).zip(voices.balance)
                {
                    edits.push(Edit::VoiceSchedule {
                        id,
                        events,
                        balance,
                    });
                }
            }
        }
        // Stock voices are stateless functions of note age. Replace the
        // affected hits at their original spans, including active releases.
        // The control thread builds the replacement once per affected hit.
        for (kind, inst) in keys {
            if kind == "instruments"
                && score.raw[kind][inst]["op"] == "stock"
                && self.instruments.contains_key(inst)
            {
                for (note, row) in crate::arrange::rows(&score.raw, "notes")? {
                    if row["instrument"] == *inst && !keys.contains(&("notes".into(), note.clone()))
                    {
                        edits.push(Edit::Put(self.hit(score, "notes", note)?));
                    }
                }
            }
        }
        for (kind, key) in keys {
            if matches!(
                kind.as_str(),
                "tracks" | "instruments" | "effects" | "schedules" | "rack"
            ) {
                continue;
            } else if score.raw[kind].get(key).is_some()
                && (kind != "notes" || self.direct_voice(score, key)?)
            {
                let hit = self.hit(score, kind, key)?;
                active.push((hit.id, true));
                edits.push(Edit::Put(hit));
            } else if let Some(id) = self
                .hits
                .get(&(kind.clone(), key.clone()))
                .filter(|id| self.active.contains(id))
            {
                edits.push(Edit::Remove(*id));
                active.push((*id, false));
            }
        }
        self.engine.submit(self.revision, version, edits)?;
        self.levels.extend(changed);
        for (id, order) in routed {
            self.racks.get_mut(id).unwrap().patches = order;
        }
        for (id, present) in active {
            if present {
                self.active.insert(id);
            } else {
                self.active.remove(&id);
            }
        }
        self.revision = version;
        Ok(())
    }
    pub fn audition(&mut self, epoch: u64, source: Source, duration: u64) -> Result<()> {
        self.solo(epoch, source, duration, [1.; 2])
    }
    fn solo(&mut self, epoch: u64, source: Source, duration: u64, level: [f32; 2]) -> Result<()> {
        self.engine.audition(
            epoch,
            Hit {
                id: 0,
                bus: 0,
                start: 0,
                stop: duration,
                offset: 0,
                fade_in: 0,
                fade_out: 0,
                release: 0,
                level,
                source,
            },
        )?;
        Ok(())
    }
    /// One note on a track, as a Piano Roll plays a key or note you click:
    /// the first of the track's layers that sounds the pitch, at the track's
    /// level and pan but before its effects. The note's place in the song
    /// sets its length, and an instrument adds its release. Only that
    /// instrument or pad loads, never the whole song. False means no layer
    /// sounds the pitch, like an empty drum pad.
    pub fn note(
        &mut self,
        epoch: u64,
        score: &Score,
        registry: &Registry,
        track: &str,
        n: &Note,
    ) -> Result<bool> {
        let list = Playlist::read(&score.raw)?;
        let fader = score.levels(track);
        let pan = crate::score::pan(&serde_json::json!({"pan": f64::from(n.pan) / 100.}));
        let level = |gain: f32| [0, 1].map(|i| pan[i] * gain * fader[i]);
        let end = n
            .tick
            .checked_add(n.duration)
            .context("Note past the song")?;
        let start = crate::playlist::frame(&score.raw, score.rate, n.tick)?;
        let stop = crate::playlist::frame(&score.raw, score.rate, end)?;
        ensure!(start < stop, "That note is shorter than a frame");
        let mut compiled = false;
        for voice in list.voices(&score.raw, track)? {
            if let Some(sampler) = list.samplers.get(&voice) {
                // Like a drum rack, a pitch without a pad stays silent.
                let Some(pad) = sampler.pads.get(&n.pitch) else {
                    continue;
                };
                let file = score.raw["takes"][&pad.take].as_str().context("pad take")?;
                let source = Source::Media(self.media(score, file)?);
                let gain = (f64::from(n.velocity) / 127.) as f32;
                self.solo(epoch, source, pad.frames, level(gain))?;
                return Ok(true);
            }
            let spec = &score.raw["instruments"][&voice];
            let p: Arc<dyn Processor> = match spec["op"].as_str() {
                Some("stock") => Arc::new(crate::stock::Stock),
                Some("native") => registry
                    .find(score, spec)
                    .with_context(|| format!("instrument {voice}"))?,
                // A compiled instrument plays whole schedules, never one note.
                _ => {
                    compiled = true;
                    continue;
                }
            };
            let row = serde_json::json!({"instrument":voice,"pitch":n.pitch,"velocity":n.velocity,"span":[start,stop]});
            let (sound, release) = p.voice(
                spec,
                "audition",
                &row,
                [start, stop],
                score.rate,
                score.frames,
            )?;
            let length = (stop - start).saturating_add(release);
            self.solo(epoch, Source::Voice(sound), length, level(1.))?;
            return Ok(true);
        }
        ensure!(
            !compiled,
            "A compiled instrument cannot play a single note yet"
        );
        Ok(false)
    }
    pub fn wav(&mut self, epoch: u64, path: &Path) -> Result<()> {
        let id = self.id();
        self.engine.wav(id, path)?;
        let frames = self.engine.media_duration(id)?;
        self.audition(epoch, Source::Media(id), frames)
    }
}
