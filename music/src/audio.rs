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

/// The loudest sample on each side since the last reading, as linear gain:
/// what FL Studio's Mixer meters and Channel rack lights show.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Levels {
    /// Master, `backing`, and each insert by its key, after its effects
    /// and fader.
    pub inserts: BTreeMap<String, [f32; 2]>,
    /// Each Channel rack channel by its ID, after its instrument or Sampler
    /// and its volume, pan, mute and solo, before its insert.
    pub channels: BTreeMap<String, [f32; 2]>,
}

#[derive(Default, Clone)]
pub struct Registry(BTreeMap<String, Arc<dyn Processor>>);
impl Registry {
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
    rate: u32,
    block: usize,
    output: Output,
    /// A song or pattern's graph is in, not just the dry output.
    graph: bool,
    /// The native processors the graph was built with, to build it again.
    registry: Registry,
    /// Each insert's fader bus and the bus its sources feed.
    tracks: BTreeMap<String, (u64, u64)>,
    levels: BTreeMap<String, [f32; 2]>,
    /// Each insert's post-FX, pre-fader strip DSP bus and last installed patch JSON.
    dsp: BTreeMap<String, (u64, Option<Value>)>,
    /// Each effect's bus and last wet/dry mix (`0.0..=1.0`).
    fx_buses: BTreeMap<String, (u64, f32)>,
    /// Whether the prepared graph uses DAG `Edit::Sends` instead of the default sum tree.
    custom_sends: bool,
    /// Each channel's bus after its instrument or Sampler, with its level.
    channels: BTreeMap<String, (u64, [f32; 2])>,
    instruments: BTreeMap<String, (u64, Arc<dyn Processor>)>,
    pact_instruments: BTreeSet<String>,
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

/// The Samplers that play through an insert, in ID order.
fn samplers<'a>(raw: &'a Value, track: &'a str) -> impl Iterator<Item = &'a str> {
    raw["playlist"]["samplers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(move |(_, s)| s["track"] == track)
        .map(|(id, _)| id.as_str())
}

fn same_patch_topology(old: &Value, new: &Value) -> bool {
    if old["graph"]["outputs"] != new["graph"]["outputs"] {
        return false;
    }
    let (Some(a), Some(b)) = (
        old["graph"]["nodes"].as_object(),
        new["graph"]["nodes"].as_object(),
    ) else {
        return false;
    };
    a.len() == b.len()
        && a.iter().all(|(k, ov)| {
            b.get(k)
                .is_some_and(|nv| ov["op"] == nv["op"] && (ov["op"] == "control" || ov == nv))
        })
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
    fn load_pact_bundle(
        &self,
        score: &Score,
        spec: &Value,
    ) -> Result<philoop_engine::pact::spec::PluginBundle> {
        let name = spec["files"]["bundle"]
            .as_str()
            .context("expected PACT bundle path")?;
        let expected = score.files[name]
            .as_str()
            .with_context(|| format!("unverified PACT bundle pin for {name}"))?;
        let source = self.root.join(name).canonicalize()?;
        ensure!(
            source.starts_with(&self.root),
            "PACT bundle escapes workspace"
        );
        let actual = philoop_engine::batch::sha(&source)?;
        ensure!(actual == expected, "workspace PACT bundle changed: {name}");
        philoop_engine::pact::load_bundle(&source)
    }

    fn pact_timeline_events(
        &self,
        score: &Score,
        instrument_key: &str,
        spec: &Value,
    ) -> Result<Vec<philoop_engine::pact::TimelineEvent>> {
        use philoop_engine::pact::{spec::Event, TimelineEvent};
        let mut events = if let Some(raw) = spec.get("events") {
            philoop_engine::pact::parse_midi_events(raw)?
        } else {
            Vec::new()
        };
        let mut next_nid = 1i32;
        if let Some(notes) = score.raw["notes"].as_object() {
            for (_, v) in notes {
                if v["instrument"].as_str() != Some(instrument_key) {
                    continue;
                }
                let [start, stop] = score.span(&v["span"])?;
                let pitch = v["pitch"].as_u64().context("note pitch")? as u8;
                let velocity = v["velocity"].as_u64().context("note velocity")? as u8;
                let release = v["release"].as_u64().unwrap_or(0) as u8;
                let channel = v["channel"].as_u64().unwrap_or(0) as u8;
                let note_id = next_nid;
                next_nid = next_nid.saturating_add(1);
                events.push(TimelineEvent {
                    frame: start,
                    event: Event::NoteOn {
                        frame: 0,
                        channel,
                        key: pitch,
                        note_id,
                        velocity: f64::from(velocity) / 127.0,
                    },
                });
                if stop < score.horizon() {
                    events.push(TimelineEvent {
                        frame: stop,
                        event: Event::NoteOff {
                            frame: 0,
                            channel,
                            key: pitch,
                            note_id,
                            velocity: f64::from(release) / 127.0,
                        },
                    });
                }
            }
        }
        philoop_engine::pact::sort_timeline_events(&mut events);
        Ok(events)
    }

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
            rate,
            block,
            output,
            graph: false,
            registry: Registry::default(),
            tracks: BTreeMap::new(),
            levels: BTreeMap::new(),
            dsp: BTreeMap::new(),
            fx_buses: BTreeMap::new(),
            custom_sends: false,
            channels: BTreeMap::new(),
            instruments: BTreeMap::new(),
            pact_instruments: BTreeSet::new(),
            racks: BTreeMap::new(),
            hits: BTreeMap::new(),
            active: BTreeSet::new(),
            media: BTreeMap::new(),
            root: root.to_owned(),
            leases: tempfile::tempdir()?,
        })
    }
    pub fn prepared(&self) -> bool {
        self.graph
    }
    /// Whether a graph at this block size on this output can play here.
    pub fn plays(&self, block: usize, output: Output) -> bool {
        (self.block, self.output) == (block, output)
    }
    pub fn rate(&self) -> u32 {
        self.rate
    }
    /// What each insert and channel played since the last call.
    pub fn levels(&mut self) -> Levels {
        let peaks = self.engine.peaks();
        let read = |bus: &u64| peaks.get(bus).copied().unwrap_or_default();
        Levels {
            inserts: self
                .tracks
                .iter()
                .map(|(id, (fader, _))| (id.clone(), read(fader)))
                .collect(),
            channels: self
                .channels
                .iter()
                .map(|(id, (bus, _))| (id.clone(), read(bus)))
                .collect(),
        }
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
        let mut a = Self::reference(score.rate, root, block, output, stop)?;
        a.registry = registry;
        let edits = a.build(score, stem)?;
        a.engine.submit(0, version, edits)?;
        a.revision = version;
        a.graph = true;
        Ok(a)
    }
    /// Build the song's graph again on the running output and swap it in at
    /// the next block, for a change the running graph cannot take, such as
    /// new routing, processors or media. Like FL Studio, the song plays on
    /// from where it is. Its instruments strike the notes sounding there and
    /// its effects start fresh. Media already loaded stays loaded.
    pub fn rebuild(&mut self, score: &Score, version: u64) -> Result<()> {
        ensure!(self.prepared(), "prepare playback first");
        let registry = self.registry.clone();
        self.install(score, registry, version)
    }
    /// Build a song's or pattern's graph on this output, which stays open,
    /// in place of whatever it holds: a dry reference, another pattern or
    /// the song. Like a DAW, Play then starts without opening the output.
    pub fn install(&mut self, score: &Score, registry: Registry, version: u64) -> Result<()> {
        ensure!(
            score.rate == self.rate,
            "The sample rate changed. Press Space to hear the song again."
        );
        let kept = std::mem::replace(&mut self.registry, registry);
        let installed = self.swap(|a| a.build(score, None), version);
        match installed {
            Ok(()) => self.graph = true,
            Err(_) => self.registry = kept,
        }
        installed
    }
    /// Let go of the graph and keep the output open and silent.
    pub fn clear(&mut self, version: u64) -> Result<()> {
        self.swap(|_| Ok(vec![]), version)?;
        self.graph = false;
        Ok(())
    }
    /// Swap in the graph `build` makes, with its maps. Atomic: on an error
    /// the running graph and its maps stay.
    fn swap(
        &mut self,
        build: impl FnOnce(&mut Self) -> Result<Vec<Edit>>,
        version: u64,
    ) -> Result<()> {
        // What the running graph holds, back if the new one cannot be built.
        let running = (
            std::mem::take(&mut self.tracks),
            std::mem::take(&mut self.levels),
            std::mem::take(&mut self.dsp),
            std::mem::take(&mut self.fx_buses),
            std::mem::take(&mut self.channels),
            std::mem::take(&mut self.instruments),
            std::mem::take(&mut self.pact_instruments),
            std::mem::take(&mut self.racks),
            std::mem::take(&mut self.active),
            self.custom_sends,
        );
        self.custom_sends = false;
        let built =
            build(self).and_then(|edits| self.engine.replace(self.revision, version, edits));
        if let Err(error) = built {
            (
                self.tracks,
                self.levels,
                self.dsp,
                self.fx_buses,
                self.channels,
                self.instruments,
                self.pact_instruments,
                self.racks,
                self.active,
                self.custom_sends,
            ) = running;
            return Err(error);
        }
        self.revision = version;
        Ok(())
    }
    /// The edits that build the whole graph, with its maps.
    fn build(&mut self, score: &Score, stem: Option<(&str, bool)>) -> Result<Vec<Edit>> {
        let raw = &score.raw;
        ensure!(
            score.output == "score/mix",
            "downstream output {} has no native routing",
            score.output
        );
        score.validate_layout()?;
        let registry = self.registry.clone();
        let a = self;
        let mut edits = vec![];
        let mut tracks = score.track_ids();
        if let Some((id, _)) = stem {
            ensure!(tracks.contains(id), "unknown track {id}");
            tracks = BTreeSet::from([id]);
        }
        let custom_sends = stem.is_none() && crate::mixer::has_custom_sends(raw);
        a.custom_sends = custom_sends;
        let dsp_buses = if raw["playlist"].is_object() {
            tracks.len()
        } else {
            tracks
                .iter()
                .filter(|id| crate::mixer::has_strip_dsp(&raw["tracks"][**id]))
                .count()
        };
        // A small reserve for Playlist insertions cannot crowd out any
        // existing route. Include the sum tree, strip DSP and channel buses.
        let used = tracks.len() * 2
            + dsp_buses
            + tracks
                .iter()
                .map(|id| {
                    let row = &raw["tracks"][*id];
                    names(&row["effects"]).count()
                        + names(&row["instruments"]).count()
                        + samplers(raw, id).count()
                })
                .sum::<usize>();
        let reserve = if stem.is_none() && raw["playlist"].is_object() && tracks.len() <= 200 {
            (philoop_engine::session::MAX_BUSES.saturating_sub(used) / tracks.len()).min(3)
        } else {
            0
        };
        if let Some((id, pre)) = stem {
            // One insert alone, Master too, before or after its fader.
            let levels = if pre { [1.; 2] } else { score.levels(id) };
            let bus = a.chain(score, &registry, id, None, levels, reserve, &mut edits)?;
            a.sources(score, &registry, id, bus, &mut edits)?;
        } else if custom_sends {
            // DAG routing: emit targets before sources so every send satisfies dst < src.
            let order = crate::mixer::insert_topo_order(raw)?;
            for id in &order {
                let bus = a.chain(
                    score,
                    &registry,
                    id,
                    None,
                    score.levels(id),
                    reserve,
                    &mut edits,
                )?;
                if id != "backing" {
                    let fader = a.tracks[id].0;
                    let sends = a.resolve_sends(score, id);
                    edits.push(Edit::Sends {
                        id: fader,
                        sends: Some(sends),
                    });
                }
                a.sources(score, &registry, id, bus, &mut edits)?;
            }
        } else {
            // Master wraps the inserts. Its fader is the root and its
            // effects follow. The inserts' pairwise sum tree, as in
            // compile_tracks, and Master's own channels feed its first effect.
            let master = a.chain(
                score,
                &registry,
                "backing",
                None,
                score.levels("backing"),
                reserve,
                &mut edits,
            )?;
            let ids: Vec<_> = tracks.into_iter().filter(|id| *id != "backing").collect();
            let mut tree = vec![(0, ids.len(), master)];
            while let Some((start, len, parent)) = tree.pop() {
                if len == 0 {
                    continue;
                }
                if len > 1 {
                    let split = len.next_power_of_two() / 2;
                    let root = a.bus(Some(parent), [1.; 2], &mut edits);
                    tree.push((start + split, len - split, root));
                    tree.push((start, split, root));
                    continue;
                }
                let id = ids[start];
                let bus = a.chain(
                    score,
                    &registry,
                    id,
                    Some(parent),
                    score.levels(id),
                    reserve,
                    &mut edits,
                )?;
                a.sources(score, &registry, id, bus, &mut edits)?;
            }
            a.sources(score, &registry, "backing", master, &mut edits)?;
        }
        if stem.is_none() {
            // FL's meters: Master and each insert after its fader, and
            // each channel's light.
            let faders = a.tracks.values().map(|(fader, _)| *fader);
            let channels = a.channels.values().map(|(bus, _)| *bus);
            edits.extend(faders.chain(channels).map(|id| Edit::Meter { id }));
        }
        for kind in ["clips", "notes"] {
            for id in raw[kind].as_object().into_iter().flat_map(|m| m.keys()) {
                if kind == "clips"
                    && (score.muted_clips.contains(id)
                        || stem.is_some_and(|(name, _)| {
                            raw[kind][id]["track"].as_str().unwrap_or("backing") != name
                        }))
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
        Ok(edits)
    }
    fn resolve_sends(&self, score: &Score, id: &str) -> Vec<(u64, f32)> {
        crate::mixer::insert_sends(&score.raw, id)
            .into_iter()
            .filter_map(|(dst, base)| {
                let target = self.tracks.get(&dst)?.1;
                Some((target, score.effective_send_gain(id, &dst, base)))
            })
            .collect()
    }
    /// An insert's fader, post-FX strip DSP, spare slots and effects. Returns
    /// the bus its sources feed, before its first effect.
    #[allow(clippy::too_many_arguments)]
    fn chain(
        &mut self,
        score: &Score,
        registry: &Registry,
        id: &str,
        parent: Option<u64>,
        levels: [f32; 2],
        reserve: usize,
        edits: &mut Vec<Edit>,
    ) -> Result<u64> {
        let raw = &score.raw;
        let t = &raw["tracks"][id];
        self.levels.insert(id.to_string(), levels);
        let fader = self.bus(parent, levels, edits);
        let mut bus = fader;
        let dsp_spec = crate::mixer::strip_dsp_patch(&score.effective_track_dsp(id));
        let has_dsp_bus = raw["playlist"].is_object() || dsp_spec.is_some();
        if has_dsp_bus {
            bus = self.bus(Some(bus), [1.; 2], edits);
            if let Some(spec) = &dsp_spec {
                edits.push(Edit::Insert {
                    id: bus,
                    effect: patch(spec, score).with_context(|| format!("track {id} dsp"))?,
                });
            }
            self.dsp.insert(id.to_owned(), (bus, dsp_spec));
        }
        let fx_on = t["fx_enabled"] != false;
        let patches = names(&t["effects"]).map(str::to_owned).collect::<Vec<_>>();
        let movable = raw["playlist"].is_object()
            && patches.iter().all(|id| raw["effects"][id]["op"] == "patch");
        let mut slots = if has_dsp_bus { vec![] } else { vec![fader] };
        if movable {
            for _ in 0..reserve {
                bus = self.bus(Some(bus), [1.; 2], edits);
                slots.push(bus);
            }
        }
        for key in names(&t["effects"]).collect::<Vec<_>>().into_iter().rev() {
            if !fx_on && !movable {
                continue;
            }
            let spec = &raw["effects"][key];
            if spec["op"] == "mix" {
                ensure!(
                    spec.get("automation").is_none(),
                    "effect {key}: automated mix"
                );
                let gain = spec["params"]["audio"].as_f64().unwrap_or(1.) as f32;
                bus = self.bus(Some(bus), [gain; 2], edits);
                continue;
            }
            bus = self.bus(Some(bus), [1.; 2], edits);
            slots.push(bus);
            let mix = if fx_on { score.fx_mix(key) } else { 1.0 };
            self.fx_buses.insert(key.to_owned(), (bus, mix));
            if mix != 1.0 {
                edits.push(Edit::Mix {
                    id: bus,
                    mix,
                    ramp: 0,
                });
            }
            let effect: Box<dyn Effect> = match spec["op"].as_str() {
                Some("native") => registry
                    .find(score, spec)
                    .and_then(|p| p.insert(spec, score.rate, score.horizon()))
                    .with_context(|| format!("effect {key}"))?
                    .context("missing insert")?,
                Some("patch") => {
                    let mut p = patch(spec, score).with_context(|| format!("effect {key}"))?;
                    if !fx_on {
                        p.bypass();
                    }
                    p
                }
                Some("pact") => {
                    let bundle = self
                        .load_pact_bundle(score, spec)
                        .with_context(|| format!("effect {key}"))?;
                    let bpm = score.raw["tempo"].as_f64().unwrap_or(120.0);
                    Box::new(
                        philoop_engine::pact::PactEffect::open(
                            &bundle,
                            score.rate,
                            spec.get("state"),
                            spec.get("params"),
                            bpm,
                            !fx_on,
                        )
                        .with_context(|| format!("effect {key}"))?,
                    )
                }
                _ => bail!("effect {key}: unsupported {}", spec["op"]),
            };
            edits.push(Edit::Insert { id: bus, effect });
        }
        if movable {
            slots.reverse();
            self.racks.insert(id.into(), Rack { slots, patches });
        }
        self.tracks.insert(id.into(), (fader, bus));
        Ok(bus)
    }
    /// An insert's own sources on the bus before its effects: its
    /// instruments, each channel at its level, its Samplers' channels and,
    /// on Master, the backing.
    fn sources(
        &mut self,
        score: &Score,
        registry: &Registry,
        id: &str,
        bus: u64,
        edits: &mut Vec<Edit>,
    ) -> Result<()> {
        let raw = &score.raw;
        for key in names(&raw["tracks"][id]["instruments"]) {
            let spec = &raw["instruments"][key];
            let level = if score.channel(key) {
                score.channel_levels(key)
            } else {
                [1.; 2]
            };
            let dest = self.bus(Some(bus), level, edits);
            if score.channel(key) {
                self.channels.insert(key.into(), (dest, level));
            }
            match spec["op"].as_str() {
                Some("patch") => edits.push(Edit::Insert {
                    id: dest,
                    effect: patch(spec, score).with_context(|| format!("instrument {key}"))?,
                }),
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
                    self.instruments.insert(key.into(), (dest, p));
                }
                Some("sample") => self
                    .sample(score, spec, dest, 1., edits)
                    .with_context(|| format!("instrument {key}"))?,
                Some("pact") => {
                    let bundle = self
                        .load_pact_bundle(score, spec)
                        .with_context(|| format!("instrument {key}"))?;
                    let events = self
                        .pact_timeline_events(score, key, spec)
                        .with_context(|| format!("instrument {key}"))?;
                    let bpm = score.raw["tempo"].as_f64().unwrap_or(120.0);
                    let inst = philoop_engine::pact::PactInstrument::open(
                        &bundle,
                        score.rate,
                        events,
                        spec.get("state"),
                        spec.get("params"),
                        bpm,
                    )
                    .with_context(|| format!("instrument {key}"))?;
                    edits.push(Edit::Insert {
                        id: dest,
                        effect: Box::new(inst),
                    });
                    self.pact_instruments.insert(key.into());
                }
                _ => bail!("instrument {key}: unsupported {}", spec["op"]),
            }
        }
        // Each Sampler's notes sum on its channel's own bus.
        for key in samplers(raw, id) {
            let level = score.channel_levels(key);
            let channel = self.bus(Some(bus), level, edits);
            if raw["playlist"]["samplers"][key]["swap_stereo"] == true {
                edits.push(Edit::Insert {
                    id: channel,
                    effect: patch(&crate::mixer::swap_stereo_patch(), score)
                        .with_context(|| format!("sampler {key} swap"))?,
                });
            }
            self.channels.insert(key.into(), (channel, level));
        }
        if id != "backing" {
            return Ok(());
        }
        let backing = &score.backing;
        match backing["op"].as_str() {
            Some("patch") => {
                let level = raw["backing_gain"].as_f64().unwrap_or(1.) as f32;
                let id = self.bus(Some(bus), [level; 2], edits);
                edits.push(Edit::Insert {
                    id,
                    effect: patch(backing, score).context("backing patch")?,
                });
            }
            Some("sample") => self
                .sample(
                    score,
                    backing,
                    bus,
                    raw["backing_gain"].as_f64().unwrap_or(1.),
                    edits,
                )
                .context("backing sample")?,
            _ => bail!("unsupported backing {}", backing["op"]),
        }
        Ok(())
    }
    // Only routed native instruments create individual hits. A disconnected
    // alternative stays in the score and has no destination on a live edit.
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
            let (bus, stop) = match v["channel"].as_str() {
                // A Sampler note plays on its channel's bus. A sample that
                // outlasts the song rings on after the end, like a release.
                Some(channel) => {
                    let sampler = &score.raw["playlist"]["samplers"][channel];
                    let speed = v["speed"].as_f64().context("Sampler speed")?;
                    let total = sampler["frames"].as_u64().context("Sampler length")?;
                    let start = sampler["start"].as_u64().unwrap_or(0);
                    let region_len = sampler["length"]
                        .as_u64()
                        .unwrap_or_else(|| total.saturating_sub(start));
                    let bus = self.channels.get(channel).context("unknown channel")?.0;
                    let src_rate = sampler["rate"].as_u64().map_or(score.rate, |r| r as u32);
                    let stop = if clip.span[1] >= score.frames {
                        clip.span[0]
                            .saturating_add(crate::playlist::sampler_frames_at(
                                region_len,
                                speed.abs(),
                                src_rate,
                                score.rate,
                            ))
                            .min(score.horizon())
                            .max(clip.span[1])
                    } else {
                        clip.span[1]
                    };
                    (bus, stop)
                }
                None => (
                    self.tracks.get(clip.track).context("unknown track")?.1,
                    clip.span[1],
                ),
            };
            Ok(Hit {
                id,
                bus,
                start: clip.span[0],
                stop,
                offset: clip.offset,
                fade_in: clip.fades[0],
                fade_out: clip.fades[1],
                release: stop - clip.span[1],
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
                level: score.pan_balance(v),
                source: Source::Voice(voice),
            })
        }
    }
    pub fn fits(&self, score: &Score, keys: &Keys) -> bool {
        keys.iter().all(|(kind, id)| match kind.as_str() {
            "rack" => self.racks.get(id).is_some_and(|rack| {
                let effects = &score.raw["tracks"][id]["effects"];
                names(effects).count() <= rack.slots.len()
                    && names(effects).all(|key| score.raw["effects"][key]["op"] == "patch")
            }),
            "dsp" => self.dsp.contains_key(id) || !self.tracks.contains_key(id),
            "sends" => self.custom_sends || !self.tracks.contains_key(id),
            "notes" => {
                self.pact_instruments.is_empty()
                    || score.raw["notes"][id]["instrument"]
                        .as_str()
                        .is_some_and(|inst| !self.pact_instruments.contains(inst))
            }
            _ => true,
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
            let Some(&(fader, _)) = self.tracks.get(key) else {
                return;
            };
            let value = score.levels(key);
            if self.levels[key] != value {
                changed.push((key.clone(), value));
                edits.push(Edit::Level {
                    id: fader,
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
        // A channel's knob or light, or a solo anywhere in the rack. Like a
        // fader, the level ramps without rebuilding playback.
        let mut knobs = vec![];
        if keys.iter().any(|(kind, _)| kind == "channels") {
            for (id, (bus, old)) in &self.channels {
                let value = score.channel_levels(id);
                if *old != value {
                    knobs.push((id.clone(), value));
                    edits.push(Edit::Level {
                        id: *bus,
                        level: value,
                        ramp: 64,
                    });
                }
            }
        }
        let mut routed = vec![];
        let mut fx_updates: Vec<(String, u64, f32)> = vec![];
        for (_, id) in keys.iter().filter(|(kind, _)| kind == "rack") {
            let rack = &self.racks[id];
            let fx_on = score.raw["tracks"][id]["fx_enabled"] != false;
            let mut order = names(&score.raw["tracks"][id]["effects"])
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let active = if fx_on { order.len() } else { 0 };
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
                    let bypassed = index >= active;
                    if bypassed {
                        patch.bypass();
                    }
                    edits.push(Edit::Patch {
                        id: bus,
                        previous,
                        patch,
                    });
                    let mix = if bypassed { 1.0 } else { score.fx_mix(key) };
                    edits.push(Edit::Mix {
                        id: bus,
                        mix,
                        ramp: 0,
                    });
                    fx_updates.push((key.clone(), bus, mix));
                } else if index < rack.patches.len() {
                    edits.push(Edit::Bypass { id: bus });
                    edits.push(Edit::Mix {
                        id: bus,
                        mix: 1.0,
                        ramp: 0,
                    });
                }
            }
            routed.push((id, order));
        }
        for (_, fx_id) in keys.iter().filter(|(kind, _)| kind == "fx_mix") {
            if fx_updates.iter().any(|(k, _, _)| k == fx_id) {
                continue;
            }
            if let Some(&(bus, old_mix)) = self.fx_buses.get(fx_id) {
                // A bypassed slot stays fully wet, as a fresh render passes it.
                let active = score.raw["tracks"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .any(|(_, t)| {
                        t["fx_enabled"] != false && names(&t["effects"]).any(|n| n == fx_id)
                    });
                let mix = if active { score.fx_mix(fx_id) } else { 1.0 };
                if mix != old_mix {
                    edits.push(Edit::Mix {
                        id: bus,
                        mix,
                        ramp: 64,
                    });
                    fx_updates.push((fx_id.clone(), bus, mix));
                }
            }
        }
        if self.custom_sends {
            for (_, id) in keys.iter().filter(|(kind, _)| kind == "sends") {
                if id == "backing" {
                    continue;
                }
                if let Some(&(fader, _)) = self.tracks.get(id) {
                    let sends = self.resolve_sends(score, id);
                    edits.push(Edit::Sends {
                        id: fader,
                        sends: Some(sends),
                    });
                }
            }
        }
        let mut dsp_updates: Vec<(String, Option<Value>)> = vec![];
        for (_, id) in keys.iter().filter(|(kind, _)| kind == "dsp") {
            let Some((dsp_bus, old_spec)) = self.dsp.get(id) else {
                continue;
            };
            let new_spec = crate::mixer::strip_dsp_patch(&score.effective_track_dsp(id));
            if new_spec == *old_spec {
                continue;
            }
            match (old_spec, &new_spec) {
                (_, None) => edits.push(Edit::Bypass { id: *dsp_bus }),
                (Some(old), Some(new)) if same_patch_topology(old, new) => {
                    let old_nodes = old["graph"]["nodes"].as_object().unwrap();
                    let new_nodes = new["graph"]["nodes"].as_object().unwrap();
                    for (name, nv) in new_nodes {
                        if nv["op"] == "control" && old_nodes.get(name) != Some(nv) {
                            if let Some(val) = nv["value"].as_f64() {
                                edits.push(Edit::Control {
                                    id: *dsp_bus,
                                    name: name.clone(),
                                    value: val as f32,
                                    ramp: 64,
                                });
                            }
                        }
                    }
                }
                (_, Some(new)) => {
                    edits.push(Edit::Patch {
                        id: *dsp_bus,
                        previous: Some(*dsp_bus),
                        patch: patch(new, score).with_context(|| format!("track {id} dsp"))?,
                    });
                }
            }
            dsp_updates.push((id.clone(), new_spec));
        }
        for (kind, key) in keys {
            if matches!(
                kind.as_str(),
                "tracks"
                    | "instruments"
                    | "effects"
                    | "rack"
                    | "channels"
                    | "dsp"
                    | "sends"
                    | "fx_mix"
            ) {
                continue;
            } else if score.raw[kind].get(key).is_some()
                && (kind != "notes" || self.direct_voice(score, key)?)
                && (kind != "clips" || !score.muted_clips.contains(key))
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
        for (id, value) in knobs {
            if let Some(channel) = self.channels.get_mut(&id) {
                channel.1 = value;
            }
        }
        for (id, order) in routed {
            self.racks.get_mut(id).unwrap().patches = order;
        }
        for (key, bus, mix) in fx_updates {
            self.fx_buses.insert(key, (bus, mix));
        }
        for (id, spec) in dsp_updates {
            if let Some(slot) = self.dsp.get_mut(&id) {
                slot.1 = spec;
            }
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
        self.solo_at(epoch, source, 0, duration, level)
    }
    fn solo_at(
        &mut self,
        epoch: u64,
        source: Source,
        offset: u64,
        duration: u64,
        level: [f32; 2],
    ) -> Result<()> {
        self.engine.audition(
            epoch,
            Hit {
                id: 0,
                bus: 0,
                start: 0,
                stop: duration,
                offset,
                fade_in: 0,
                fade_out: 0,
                release: 0,
                level,
                source,
            },
        )?;
        Ok(())
    }
    /// One note on its channel, as a Piano Roll plays a key or note you
    /// click: at the channel's volume and pan and the faders of its insert
    /// and Master, but before any effects. A Sampler plays its sample
    /// repitched from C5 to its end. An instrument's note lasts as long as
    /// its place in the song and adds its release. Only that instrument or
    /// sample loads, never the whole song. False means an empty Sampler.
    pub fn note(
        &mut self,
        epoch: u64,
        score: &Score,
        registry: &Registry,
        n: &Note,
    ) -> Result<bool> {
        let list = Playlist::read(&score.raw)?;
        ensure!(
            list.channels.contains_key(&n.channel),
            "Unknown channel {}",
            n.channel
        );
        let insert = list
            .insert_of(&score.raw, &n.channel)
            .context("That channel plays through no insert")?;
        let channel = score.channel_levels(&n.channel);
        let fader = score.levels(&insert);
        let master = if insert == "backing" {
            [1.; 2]
        } else {
            score.levels("backing")
        };
        let pan = score.pan_balance(&serde_json::json!({"pan": f64::from(n.pan) / 100.}));
        let level = |gain: f32| [0, 1].map(|i| pan[i] * gain * channel[i] * fader[i] * master[i]);
        if let Some(sampler) = list.samplers.get(&n.channel) {
            // Like FL's empty Sampler, one without a sample is silent.
            let Some(take) = &sampler.take else {
                return Ok(false);
            };
            let (region_start, region_len) = sampler.region();
            if region_len == 0 {
                return Ok(false);
            }
            let file = score.raw["takes"][take].as_str().context("Sampler take")?;
            let media = self.media(score, file)?;
            let spd = crate::playlist::speed_cents(
                n.pitch,
                sampler.pitch_cents + i32::from(n.fine_pitch),
            );
            let signed = if sampler.reverse { -spd } else { spd };
            let offset = if sampler.reverse {
                region_start + region_len - 1
            } else {
                region_start
            };
            let source = if signed == 1. {
                Source::Media(media)
            } else {
                Source::Varispeed {
                    media,
                    speed: signed,
                }
            };
            let norm = if sampler.normalize {
                sampler.normalize_gain
            } else {
                1.0
            };
            let gain = ((f64::from(n.velocity) / 127.) * norm) as f32;
            let length = crate::playlist::sampler_frames_at(
                region_len,
                spd,
                sampler.sample_rate(score.rate),
                score.rate,
            );
            self.solo_at(epoch, source, offset, length, level(gain))?;
            return Ok(true);
        }
        let end = n
            .tick
            .checked_add(n.duration)
            .context("Note past the song")?;
        let start = crate::playlist::frame(&score.raw, score.rate, n.tick)?;
        let stop = crate::playlist::frame(&score.raw, score.rate, end)?;
        ensure!(start < stop, "That note is shorter than a frame");
        let spec = &score.raw["instruments"][&n.channel];
        if spec["op"] == "pact" {
            let bundle = self
                .load_pact_bundle(score, spec)
                .with_context(|| format!("instrument {}", n.channel))?;
            let dur = stop - start;
            let tail = u64::from(bundle.manifest.tail_samples)
                .min(u64::from(score.rate) * 2)
                .max(u64::from(score.rate) / 10);
            let total = dur.saturating_add(tail).min(u64::from(score.rate) * 8) as usize;
            let events = vec![
                philoop_engine::pact::TimelineEvent {
                    frame: 0,
                    event: philoop_engine::pact::spec::Event::NoteOn {
                        frame: 0,
                        channel: n.color,
                        key: n.pitch,
                        note_id: 1,
                        velocity: f64::from(n.velocity) / 127.0,
                    },
                },
                philoop_engine::pact::TimelineEvent {
                    frame: dur,
                    event: philoop_engine::pact::spec::Event::NoteOff {
                        frame: 0,
                        channel: n.color,
                        key: n.pitch,
                        note_id: 1,
                        velocity: f64::from(n.release) / 127.0,
                    },
                },
            ];
            let bpm = score.raw["tempo"].as_f64().unwrap_or(120.0);
            let mut inst = philoop_engine::pact::PactInstrument::open(
                &bundle,
                score.rate,
                events,
                spec.get("state"),
                spec.get("params"),
                bpm,
            )?;
            let mut samples = Vec::with_capacity(total);
            for frame in 0..total {
                samples.push(inst.tick(frame as u64, [0.0, 0.0]));
            }
            struct RenderedVoice(Vec<[f32; 2]>);
            impl Voice for RenderedVoice {
                fn sample(&self, age: u64) -> [f32; 2] {
                    self.0.get(age as usize).copied().unwrap_or([0.0, 0.0])
                }
            }
            self.solo(
                epoch,
                Source::Voice(Arc::new(RenderedVoice(samples))),
                total as u64,
                level(1.),
            )?;
            return Ok(true);
        }
        let p: Arc<dyn Processor> = match spec["op"].as_str() {
            Some("native") => registry
                .find(score, spec)
                .with_context(|| format!("instrument {}", n.channel))?,
            _ => bail!("instrument {} cannot audition a single note", n.channel),
        };
        let row = serde_json::json!({
            "instrument": n.channel,
            "pitch": n.pitch,
            "fine_pitch": n.fine_pitch,
            "velocity": n.velocity,
            "release": n.release,
            "channel": n.color,
            "span": [start, stop]
        });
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
        Ok(true)
    }
    pub fn wav(&mut self, epoch: u64, path: &Path) -> Result<()> {
        let id = self.id();
        self.engine.wav(id, path)?;
        let frames = self.engine.media_duration(id)?;
        self.audition(epoch, Source::Media(id), frames)
    }
}
