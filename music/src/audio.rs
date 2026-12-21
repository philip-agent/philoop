use crate::{
    playlist::{Note, Playlist},
    score::{Keys, Score},
    Effect, Output, Stop, Voice,
};
use anyhow::{bail, ensure, Context, Result};
use philoop_engine::pact::{
    spec::{TrackInfo, TrackKind, TrackLocation},
    HostInfo,
};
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
/// what the track headers and Mixer strips meter.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Levels {
    /// Master, `backing`, and each track by its ID, after its fader.
    pub tracks: BTreeMap<String, [f32; 2]>,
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

/// A track's sends on the engine: each target bus with its linear gain.
type Sends = Vec<(u64, f32)>;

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
    /// The song's graph is in, not just the dry output.
    graph: bool,
    /// The native processors the graph was built with, to build it again.
    registry: Registry,
    /// Each track's fader bus and the bus its sources feed.
    tracks: BTreeMap<String, (u64, u64)>,
    levels: BTreeMap<String, [f32; 2]>,
    /// Each track's post-FX, pre-fader strip DSP bus, its stem, and the last
    /// installed patch JSON.
    dsp: BTreeMap<String, (u64, Option<Value>)>,
    /// Each effect's bus and last wet/dry mix (`0.0..=1.0`).
    fx_buses: BTreeMap<String, (u64, f32)>,
    /// Whether tracks route by `Edit::Sends` (outputs to buses or sends)
    /// instead of the pairwise sum tree.
    routed: bool,
    /// Each send's own bus, by track and target bus: fed by the track's
    /// stem (pre-fader) or fader (post-fader), it plays into the target at
    /// the send's level, which ramps like a fader.
    taps: BTreeMap<(String, String), (u64, [f32; 2])>,
    /// What each track's fader feeds (its output, then its post-fader taps)
    /// and what its stem feeds besides its fader (its pre-fader taps).
    feeds: BTreeMap<String, (Sends, Sends)>,
    /// Each Sampler track's bus after its Sampler, with its polarity.
    samplers: BTreeMap<String, (u64, [f32; 2])>,
    instruments: BTreeMap<String, (u64, Arc<dyn Processor>)>,
    pact_instruments: BTreeSet<String>,
    /// The notes the PACT instruments rendered when they opened.
    pact_notes: BTreeSet<String>,
    /// The buses holding PACT plugins on each track, with where on the track
    /// each sits, and the track as they were last told it.
    pact_buses: BTreeMap<String, Vec<(u64, TrackLocation)>>,
    told: BTreeMap<String, TrackInfo>,
    /// Rendering offline, for an export or a stem, rather than playing live.
    offline: bool,
    racks: BTreeMap<String, Rack>,
    hits: BTreeMap<(String, String), u64>,
    active: BTreeSet<u64>,
    media: BTreeMap<String, u64>,
    swapped_media: BTreeMap<String, u64>,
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

/// The song's tempo map and meter as its PACT plugins hear them.
pub(crate) fn pact_time(score: &Score) -> Result<philoop_engine::pact::Tempo> {
    let [beats, unit] = song_meter(&score.raw);
    philoop_engine::pact::Tempo::new(score.clock.tempo_changes())?.with_meter(beats, unit)
}

/// The song's meter, `[beats, unit]`, 4/4 by default.
pub(crate) fn song_meter(raw: &Value) -> [u32; 2] {
    let part = |i: usize, default: u32| {
        raw["meter"][i]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(default)
    };
    [part(0, 4), part(1, 4)]
}

/// The track a plugin on `id` is on, as PACT tells it: its kind, name,
/// colour and channels. A bus fed only by sends is a return, and Master
/// is always there. The caller says where on the track the plugin sits.
pub(crate) fn track_info(score: &Score, id: &str) -> TrackInfo {
    let raw = &score.raw;
    let row = &raw["tracks"][id];
    let kind = if id == "backing" {
        TrackKind::Master
    } else if !raw["playlist"].is_object() {
        TrackKind::Unknown
    } else {
        match row["kind"].as_str() {
            Some("instrument") => TrackKind::Instrument,
            Some("audio") => TrackKind::Audio,
            Some("bus") => {
                let ids = score.track_ids();
                let fed = ids
                    .iter()
                    .any(|t| *t != id && crate::mixer::track_output(raw, t) == id);
                let sent = ids
                    .iter()
                    .any(|t| crate::mixer::track_sends(raw, t).contains_key(id));
                if sent && !fed {
                    TrackKind::Return
                } else {
                    TrackKind::Bus
                }
            }
            _ => TrackKind::Unknown,
        }
    };
    let name = if id == "backing" {
        Some("Master".to_owned())
    } else {
        row["name"].as_str().map(str::to_owned)
    };
    let color = row["color"].as_str().and_then(|c| {
        let hex = c.strip_prefix('#').filter(|h| h.len() == 6)?;
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some([byte(0)?, byte(2)?, byte(4)?, 255])
    });
    TrackInfo {
        kind,
        location: TrackLocation::Unknown,
        name,
        color,
        channels: Some(2),
    }
}

/// The instruments a track plays: those a plain score lists on it, or an
/// instrument track's own in a Playlist song.
fn instruments_of<'a>(raw: &'a Value, id: &'a str) -> Vec<&'a str> {
    let mut list: Vec<&str> = names(&raw["tracks"][id]["instruments"]).collect();
    if raw["playlist"].is_object() && id != "backing" && raw["instruments"].get(id).is_some() {
        list.push(id);
    }
    list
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
    /// What a PACT plugin on bus `bus` of track `id` hears of its host: the
    /// song's time, the render mode and its track. Remembers the bus, so a
    /// new name or colour reaches the plugin while it plays.
    fn host(
        &mut self,
        score: &Score,
        id: &str,
        bus: u64,
        location: TrackLocation,
    ) -> Result<HostInfo> {
        let track = track_info(score, id);
        self.told.insert(id.to_owned(), track.clone());
        self.pact_buses
            .entry(id.to_owned())
            .or_default()
            .push((bus, location));
        Ok(HostInfo {
            time: pact_time(score)?,
            offline: self.offline,
            playing: true,
            track: Some(TrackInfo { location, ..track }),
        })
    }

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
        &mut self,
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
            for (key, v) in notes {
                if v["instrument"].as_str() != Some(instrument_key) {
                    continue;
                }
                self.pact_notes.insert(key.clone());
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
    /// A channel-swapped copy of a stereo WAV for single-note Sampler audition.
    /// Mono takes reuse the original media directly.
    fn media_swapped(&mut self, score: &Score, name: &str) -> Result<u64> {
        if let Some(&id) = self.swapped_media.get(name) {
            return Ok(id);
        }
        let orig = self.media(score, name)?;
        let staged = self.leases.path().join(format!("{orig}.wav"));
        let mut wave = philoop_engine::Wave::open(&staged)?;
        if wave.channels == 1 {
            self.swapped_media.insert(name.into(), orig);
            return Ok(orig);
        }
        let id = self.id();
        let path = self.leases.path().join(format!("{id}.wav"));
        let mut wav = crate::workspace::Wav::new(
            std::io::BufWriter::new(File::create(&path)?),
            wave.rate.try_into().context("sample rate")?,
        )?;
        let mut block = Vec::new();
        for start in (0..wave.frames).step_by(65536) {
            let samples = wave.read(start, (start + 65536).min(wave.frames))?;
            block.clear();
            block.extend(samples.as_chunks::<2>().0.iter().map(|&[l, r]| [r, l]));
            wav.write(&block)?;
        }
        wav.finish()?;
        self.engine
            .wav(id, &path)
            .with_context(|| format!("take {name}"))?;
        self.swapped_media.insert(name.into(), id);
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
            routed: false,
            taps: BTreeMap::new(),
            feeds: BTreeMap::new(),
            samplers: BTreeMap::new(),
            instruments: BTreeMap::new(),
            pact_instruments: BTreeSet::new(),
            pact_notes: BTreeSet::new(),
            pact_buses: BTreeMap::new(),
            told: BTreeMap::new(),
            offline: false,
            racks: BTreeMap::new(),
            hits: BTreeMap::new(),
            active: BTreeSet::new(),
            media: BTreeMap::new(),
            swapped_media: BTreeMap::new(),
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
    /// What each track played after its fader since the last call.
    pub fn levels(&mut self) -> Levels {
        let peaks = self.engine.peaks();
        let read = |bus: &u64| peaks.get(bus).copied().unwrap_or_default();
        Levels {
            tracks: self
                .tracks
                .iter()
                .map(|(id, (fader, _))| (id.clone(), read(fader)))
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
        Self::prepare_route(
            score,
            root,
            (block, output),
            registry,
            stop,
            version,
            None,
            false,
        )
    }
    /// A requested stem has one destination bus: a track and everything
    /// that feeds it, or Master's own sources. Allocate no unrelated
    /// processors or sum tree, and preserve the score's original solo state.
    /// `offline` renders for a file, an export or a stem, and PACT plugins
    /// hear it. Playback and the renders that check it play in real time.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_route(
        score: &Score,
        root: &Path,
        (block, output): (usize, Output),
        registry: Registry,
        stop: Stop,
        version: u64,
        stem: Option<(&str, bool)>,
        offline: bool,
    ) -> Result<Self> {
        let mut a = Self::reference(score.rate, root, block, output, stop)?;
        a.registry = registry;
        a.offline = offline;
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
    /// Build the song's graph on this output, which stays open, in place of
    /// whatever it holds: a dry reference or the song as it was. Like a DAW,
    /// Play then starts without opening the output.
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
            std::mem::take(&mut self.taps),
            std::mem::take(&mut self.feeds),
            std::mem::take(&mut self.samplers),
            std::mem::take(&mut self.instruments),
            std::mem::take(&mut self.pact_instruments),
            std::mem::take(&mut self.pact_notes),
            std::mem::take(&mut self.racks),
            std::mem::take(&mut self.active),
            self.routed,
            std::mem::take(&mut self.pact_buses),
            std::mem::take(&mut self.told),
        );
        self.routed = false;
        let built =
            build(self).and_then(|edits| self.engine.replace(self.revision, version, edits));
        if let Err(error) = built {
            (
                self.tracks,
                self.levels,
                self.dsp,
                self.fx_buses,
                self.taps,
                self.feeds,
                self.samplers,
                self.instruments,
                self.pact_instruments,
                self.pact_notes,
                self.racks,
                self.active,
                self.routed,
                self.pact_buses,
                self.told,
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
        let playlist = raw["playlist"].is_object();
        let routed = playlist && crate::mixer::routed(raw);
        let routes = crate::mixer::Routes::read(raw);
        // `score/track/backing` is Master after its fader: the whole mix,
        // matching the compiled graph. `score/stem/backing` (`pre == true`)
        // keeps Master's own backing stem alone for stem banks.
        let stem = stem.filter(|&(id, pre)| !(id == "backing" && !pre));
        let registry = self.registry.clone();
        let a = self;
        let mut edits = vec![];
        let mut tracks = score.track_ids();
        if let Some((id, _)) = stem {
            ensure!(tracks.contains(id), "unknown track {id}");
            let feeding = if id == "backing" {
                BTreeSet::from(["backing".to_owned()])
            } else {
                routes.upstream([id])
            };
            tracks.retain(|t| feeding.contains(*t));
        }
        a.routed = stem.is_none() && routed;
        let dsp_buses = if playlist {
            tracks.len()
        } else {
            tracks
                .iter()
                .filter(|id| crate::mixer::has_strip_dsp(&raw["tracks"][**id]))
                .count()
        };
        // A small reserve for Playlist insertions cannot crowd out any
        // existing route. Include the sum tree, strip DSP, instrument,
        // Sampler and send buses.
        let used = tracks.len() * 2
            + dsp_buses
            + tracks
                .iter()
                .map(|id| {
                    names(&raw["tracks"][*id]["effects"]).count()
                        + instruments_of(raw, id).len()
                        + usize::from(raw["playlist"]["samplers"].get(*id).is_some())
                        + crate::mixer::track_sends(raw, id).len()
                })
                .sum::<usize>();
        let reserve = if stem.is_none() && playlist && tracks.len() <= 200 {
            (philoop_engine::session::MAX_BUSES.saturating_sub(used) / tracks.len()).min(3)
        } else {
            0
        };
        if let Some((id, pre)) = stem.filter(|_| !routed || tracks.len() == 1) {
            // One track alone, Master too, before or after its fader.
            let levels = if pre { [1.; 2] } else { score.levels(id) };
            let bus = a.chain(score, &registry, id, None, levels, reserve, &mut edits)?;
            a.sources(score, &registry, id, bus, &mut edits)?;
        } else if let Some((id, pre)) = stem {
            // The track with everything that feeds it, in route order, and
            // the track's fader (or its stem) as the root.
            for track in routes
                .order()?
                .iter()
                .filter(|t| tracks.contains(t.as_str()))
            {
                let levels = if track == id && pre {
                    [1.; 2]
                } else {
                    score.levels(track)
                };
                if track != id {
                    a.taps(score, track, &mut edits);
                }
                let bus = a.chain(score, &registry, track, None, levels, reserve, &mut edits)?;
                if track != id {
                    a.route(score, track, &mut edits);
                }
                a.sources(score, &registry, track, bus, &mut edits)?;
            }
        } else if routed {
            // Targets before sources, so every send goes to a lower bus.
            for id in &routes.order()? {
                if id != "backing" {
                    a.taps(score, id, &mut edits);
                }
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
                    a.route(score, id, &mut edits);
                }
                a.sources(score, &registry, id, bus, &mut edits)?;
            }
        } else {
            // Master wraps the tracks. Its fader is the root and its
            // effects follow. The tracks' pairwise sum tree, as in
            // compile_tracks, and Master's own sources feed its first effect.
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
            // The meters: Master and each track after its fader.
            let faders = a.tracks.values().map(|(fader, _)| *fader);
            edits.extend(faders.map(|id| Edit::Meter { id }));
        }
        for kind in ["clips", "notes"] {
            for id in raw[kind].as_object().into_iter().flat_map(|m| m.keys()) {
                if kind == "clips"
                    && (score.muted_clips.contains(id)
                        || !a
                            .tracks
                            .contains_key(raw[kind][id]["track"].as_str().unwrap_or("backing")))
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
    /// A send's level: its gain, and silent with its track when it taps
    /// before the fader.
    fn tap_level(score: &Score, id: &str, dst: &str, base: f64) -> [f32; 2] {
        let gain = if crate::mixer::pre_sends(&score.raw, id).contains(dst) {
            score.pre_send_gain(id, dst, base)
        } else {
            score.effective_send_gain(id, dst, base)
        };
        [gain; 2]
    }
    /// A bus for each of a track's sends into a target with buses here,
    /// made before the track's own buses so its fader and stem can feed it.
    fn taps(&mut self, score: &Score, id: &str, edits: &mut Vec<Edit>) {
        for (dst, base) in crate::mixer::track_sends(&score.raw, id) {
            let Some(&(_, top)) = self.tracks.get(&dst) else {
                continue;
            };
            let level = Self::tap_level(score, id, &dst, base);
            let tap = self.bus(Some(top), level, edits);
            self.taps.insert((id.to_owned(), dst), (tap, level));
        }
    }
    /// What a track's fader feeds (its output at unity, then its post-fader
    /// taps) and what its stem feeds besides the fader (its pre-fader taps).
    /// Targets without buses here are left out.
    fn feeds(&self, score: &Score, id: &str) -> (Sends, Sends) {
        let raw = &score.raw;
        let mut post = vec![];
        if let Some(&(_, top)) = self.tracks.get(&crate::mixer::track_output(raw, id)) {
            post.push((top, 1.0));
        }
        let pre_sends = crate::mixer::pre_sends(raw, id);
        let mut pre = vec![];
        for dst in crate::mixer::track_sends(raw, id).into_keys() {
            if let Some(&(tap, _)) = self.taps.get(&(id.to_owned(), dst.clone())) {
                if pre_sends.contains(&dst) {
                    pre.push((tap, 1.0));
                } else {
                    post.push((tap, 1.0));
                }
            }
        }
        (post, pre)
    }
    /// The stem's sends: its fader, then its pre-fader taps. None restores
    /// its plain route into the fader.
    fn stem_sends(fader: u64, pre: &Sends) -> Option<Sends> {
        (!pre.is_empty()).then(|| [(fader, 1.0)].into_iter().chain(pre.clone()).collect())
    }
    /// Route a track's fader and stem into their targets and taps.
    fn route(&mut self, score: &Score, id: &str, edits: &mut Vec<Edit>) {
        let (post, pre) = self.feeds(score, id);
        let (fader, _) = self.tracks[id];
        edits.push(Edit::Sends {
            id: fader,
            sends: Some(post.clone()),
        });
        if !pre.is_empty() {
            edits.push(Edit::Sends {
                id: self.dsp[id].0,
                sends: Self::stem_sends(fader, &pre),
            });
        }
        self.feeds.insert(id.into(), (post, pre));
    }
    /// A track's fader, post-FX strip DSP, spare slots and effects. Returns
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
                    Box::new(
                        philoop_engine::pact::PactEffect::open(
                            &bundle,
                            score.rate,
                            spec.get("state"),
                            spec.get("params"),
                            self.host(score, id, bus, TrackLocation::PreFader)?,
                            !fx_on,
                        )
                        .with_context(|| format!("effect {key}"))?
                        .with_automation(&spec["automation"])?,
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
    /// A track's own sources on the bus before its effects: the instruments
    /// a plain score lists on it, an instrument track's instrument or
    /// Sampler and, on Master, the backing.
    fn sources(
        &mut self,
        score: &Score,
        registry: &Registry,
        id: &str,
        bus: u64,
        edits: &mut Vec<Edit>,
    ) -> Result<()> {
        let raw = &score.raw;
        for key in instruments_of(raw, id) {
            self.instrument(score, registry, id, key, bus, edits)?;
        }
        // A Sampler's hits sum on its own bus, which swaps and inverts.
        if raw["playlist"]["samplers"].get(id).is_some() {
            let level = score.sampler_level(id);
            let sampler = self.bus(Some(bus), level, edits);
            if raw["playlist"]["samplers"][id]["swap_stereo"] == true {
                edits.push(Edit::Insert {
                    id: sampler,
                    effect: patch(&crate::mixer::swap_stereo_patch(), score)
                        .with_context(|| format!("sampler {id} swap"))?,
                });
            }
            self.samplers.insert(id.into(), (sampler, level));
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
    /// An instrument on its own bus into `bus`. A PACT instrument renders
    /// every note that names it, an instrument track's own notes included.
    fn instrument(
        &mut self,
        score: &Score,
        registry: &Registry,
        track: &str,
        key: &str,
        bus: u64,
        edits: &mut Vec<Edit>,
    ) -> Result<()> {
        let spec = &score.raw["instruments"][key];
        let dest = self.bus(Some(bus), [1.; 2], edits);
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
                let mut events = self
                    .pact_timeline_events(score, key, spec)
                    .with_context(|| format!("instrument {key}"))?;
                events.extend(philoop_engine::pact::step_events(
                    &bundle.manifest,
                    &spec["automation"],
                )?);
                let inst = philoop_engine::pact::PactInstrument::open(
                    &bundle,
                    score.rate,
                    events,
                    spec.get("state"),
                    spec.get("params"),
                    self.host(score, track, dest, TrackLocation::Instrument)?,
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
            let (bus, stop) = if v["sampler"] == true {
                // A Sampler hit plays on its Sampler's bus. A sample that
                // outlasts the song rings on after the end, like a release.
                let sampler = &score.raw["playlist"]["samplers"][clip.track];
                let speed = v["speed"].as_f64().context("Sampler speed")?;
                let total = sampler["frames"].as_u64().context("Sampler length")?;
                let start = sampler["start"].as_u64().unwrap_or(0);
                let region_len = sampler["length"]
                    .as_u64()
                    .unwrap_or_else(|| total.saturating_sub(start));
                let bus = self.samplers.get(clip.track).context("unknown Sampler")?.0;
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
            } else {
                (
                    self.tracks.get(clip.track).context("unknown track")?.1,
                    clip.span[1],
                )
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
            "sends" => self.routed || !self.tracks.contains_key(id),
            "samplers" => self.samplers.contains_key(id) || !self.tracks.contains_key(id),
            // A PACT instrument renders its notes when it opens: a note it
            // played, or one that now names it, needs a new one.
            "notes" => {
                !self.pact_notes.contains(id)
                    && score.raw["notes"][id]["instrument"]
                        .as_str()
                        .is_none_or(|inst| !self.pact_instruments.contains(inst))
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
        // A fader, a mute or a solo, which can silence any track. Like a
        // fader, the level ramps without rebuilding playback.
        let faders: BTreeSet<String> = if solo_changed {
            self.tracks.keys().cloned().collect()
        } else {
            keys.iter()
                .filter(|(kind, _)| kind == "tracks")
                .map(|(_, id)| id.clone())
                .collect()
        };
        let mut changed = vec![];
        for key in &faders {
            let Some(&(fader, _)) = self.tracks.get(key) else {
                continue;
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
        }
        // A new name or colour reaches the track's PACT plugins as they play.
        let mut retold = vec![];
        for (kind, id) in keys {
            let (Some(buses), Some(was)) = (self.pact_buses.get(id), self.told.get(id)) else {
                continue;
            };
            let now = track_info(score, id);
            if kind != "tracks" || now == *was {
                continue;
            }
            for &(bus, location) in buses {
                edits.push(Edit::Track {
                    id: bus,
                    info: Box::new(TrackInfo {
                        location,
                        ..now.clone()
                    }),
                });
            }
            retold.push((id.clone(), now));
        }
        // A send's level, which ramps like a fader, including the pre-fader
        // sends a mute or solo silences with their track, and a Pre switch,
        // which moves the send's tap from the fader to the stem or back.
        let mut leveled = vec![];
        let mut refed = vec![];
        if self.routed {
            let touched: BTreeSet<&String> = faders
                .iter()
                .chain(
                    keys.iter()
                        .filter(|(kind, _)| kind == "sends")
                        .map(|(_, id)| id),
                )
                .collect();
            for id in touched {
                if id == "backing" || !self.tracks.contains_key(id) {
                    continue;
                }
                for (dst, base) in crate::mixer::track_sends(&score.raw, id) {
                    let key = (id.clone(), dst);
                    if let Some(&(tap, old)) = self.taps.get(&key) {
                        let level = Self::tap_level(score, id, &key.1, base);
                        if level != old {
                            edits.push(Edit::Level {
                                id: tap,
                                level,
                                ramp: 64,
                            });
                            leveled.push((key, level));
                        }
                    }
                }
                let (post, pre) = self.feeds(score, id);
                let (fader, _) = self.tracks[id];
                let (old_post, old_pre) = self.feeds.get(id).cloned().unwrap_or_default();
                if old_post != post {
                    edits.push(Edit::Sends {
                        id: fader,
                        sends: Some(post.clone()),
                    });
                }
                if old_pre != pre {
                    edits.push(Edit::Sends {
                        id: self.dsp[id].0,
                        sends: Self::stem_sends(fader, &pre),
                    });
                }
                refed.push((id.clone(), (post, pre)));
            }
        }
        // A Sampler's polarity.
        let mut flipped = vec![];
        for (_, id) in keys.iter().filter(|(kind, _)| kind == "samplers") {
            if let Some(&(bus, old)) = self.samplers.get(id) {
                let level = score.sampler_level(id);
                if level != old {
                    edits.push(Edit::Level {
                        id: bus,
                        level,
                        ramp: 64,
                    });
                    flipped.push((id.clone(), level));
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
                    | "samplers"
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
        self.told.extend(retold);
        for (key, level) in leveled {
            if let Some(tap) = self.taps.get_mut(&key) {
                tap.1 = level;
            }
        }
        self.feeds.extend(refed);
        for (id, level) in flipped {
            if let Some(sampler) = self.samplers.get_mut(&id) {
                sampler.1 = level;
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
    /// One note on an instrument track, as a Piano roll plays a key or note
    /// you click: through the faders of the track, each bus its output
    /// passes and Master, but before any effects or sends. A Sampler plays
    /// its sample repitched from C5 to its end, with its stereo swap and
    /// polarity. An instrument's note lasts as long as its place in the song
    /// and adds its release. Only that instrument or sample loads, never the
    /// whole song. False means an empty Sampler or an instrument that plays
    /// no notes.
    pub fn note(
        &mut self,
        epoch: u64,
        score: &Score,
        registry: &Registry,
        track: &str,
        n: &Note,
    ) -> Result<bool> {
        let list = Playlist::read(&score.raw)?;
        let row = crate::playlist::track_row(&score.raw, track)?;
        ensure!(
            row.kind == crate::playlist::Kind::Instrument,
            "Notes play on instrument tracks"
        );
        let mut chain = [1f32; 2];
        let mut at = track.to_owned();
        let mut hops = 0;
        loop {
            let level = score.levels(&at);
            chain = [chain[0] * level[0], chain[1] * level[1]];
            if at == "backing" {
                break;
            }
            hops += 1;
            ensure!(hops <= crate::playlist::TRACKS + 1, "Feedback loop");
            at = crate::mixer::track_output(&score.raw, &at);
        }
        let pan = score.pan_balance(&serde_json::json!({"pan": f64::from(n.pan) / 100.}));
        if let Some(sampler) = list.samplers.get(track) {
            // Like FL's empty Sampler, one without a sample is silent.
            let Some(take) = &sampler.take else {
                return Ok(false);
            };
            let (region_start, region_len) = sampler.region();
            if region_len == 0 {
                return Ok(false);
            }
            let file = score.raw["takes"][take].as_str().context("Sampler take")?;
            let media = if sampler.swap_stereo {
                self.media_swapped(score, file)?
            } else {
                self.media(score, file)?
            };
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
            let sign = score.sampler_level(track);
            let pan = if sampler.swap_stereo {
                [pan[1], pan[0]]
            } else {
                pan
            };
            let level = [0, 1].map(|i| pan[i] * gain * sign[i] * chain[i]);
            let length = crate::playlist::sampler_frames_at(
                region_len,
                spd,
                sampler.sample_rate(score.rate),
                score.rate,
            );
            self.solo_at(epoch, source, offset, length, level)?;
            return Ok(true);
        }
        let spec = &score.raw["instruments"][track];
        if !crate::playlist::plays_notes(spec) {
            return Ok(false);
        }
        let end = n
            .tick
            .checked_add(n.duration)
            .context("Note past the song")?;
        let start = crate::playlist::frame(&score.raw, score.rate, n.tick)?;
        let stop = crate::playlist::frame(&score.raw, score.rate, end)?;
        ensure!(start < stop, "That note is shorter than a frame");
        if spec["op"] == "pact" {
            let bundle = self
                .load_pact_bundle(score, spec)
                .with_context(|| format!("instrument {track}"))?;
            let dur = stop - start;
            let tail = u64::from(bundle.manifest.tail_samples)
                .min(u64::from(score.rate) * 2)
                .max(u64::from(score.rate) / 10);
            let total = dur.saturating_add(tail).min(u64::from(score.rate) * 8) as usize;
            // The note plays where it sits in the song, so it hears the
            // tempo there.
            let events = vec![
                philoop_engine::pact::TimelineEvent {
                    frame: start,
                    event: philoop_engine::pact::spec::Event::NoteOn {
                        frame: 0,
                        channel: n.color,
                        key: n.pitch,
                        note_id: 1,
                        velocity: f64::from(n.velocity) / 127.0,
                    },
                },
                philoop_engine::pact::TimelineEvent {
                    frame: stop,
                    event: philoop_engine::pact::spec::Event::NoteOff {
                        frame: 0,
                        channel: n.color,
                        key: n.pitch,
                        note_id: 1,
                        velocity: f64::from(n.release) / 127.0,
                    },
                },
            ];
            let mut events = events;
            events.extend(philoop_engine::pact::step_events(
                &bundle.manifest,
                &spec["automation"],
            )?);
            let mut inst = philoop_engine::pact::PactInstrument::open(
                &bundle,
                score.rate,
                events,
                spec.get("state"),
                spec.get("params"),
                HostInfo {
                    time: pact_time(score)?,
                    offline: false,
                    playing: false,
                    track: Some(TrackInfo {
                        location: TrackLocation::Instrument,
                        ..track_info(score, track)
                    }),
                },
            )?;
            inst.relocate(start);
            let mut samples = Vec::with_capacity(total);
            for frame in start..start + total as u64 {
                samples.push(inst.tick(frame, [0.0, 0.0]));
            }
            struct RenderedVoice(Vec<[f32; 2]>);
            impl Voice for RenderedVoice {
                fn sample(&self, age: u64) -> [f32; 2] {
                    self.0.get(age as usize).copied().unwrap_or([0.0, 0.0])
                }
            }
            let level = [0, 1].map(|i| pan[i] * chain[i]);
            self.solo(
                epoch,
                Source::Voice(Arc::new(RenderedVoice(samples))),
                total as u64,
                level,
            )?;
            return Ok(true);
        }
        let p: Arc<dyn Processor> = match spec["op"].as_str() {
            Some("native") => registry
                .find(score, spec)
                .with_context(|| format!("instrument {track}"))?,
            _ => bail!("instrument {track} cannot audition a single note"),
        };
        let row = serde_json::json!({
            "instrument": track,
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
        let level = [0, 1].map(|i| pan[i] * chain[i]);
        self.solo(epoch, Source::Voice(sound), length, level)?;
        Ok(true)
    }
    pub fn wav(&mut self, epoch: u64, path: &Path) -> Result<()> {
        let id = self.id();
        self.engine.wav(id, path)?;
        let result = self
            .engine
            .media_duration(id)
            .and_then(|frames| self.audition(epoch, Source::Media(id), frames));
        self.engine.forget_media(id);
        result
    }
}

#[test]
fn wav_previews_outlive_the_stream_pool_without_losing_song_samples() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("preview.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for _ in 0..262145 {
        wav.write_sample(0.25f32)?;
    }
    wav.finalize()?;
    let stop = Stop::default();
    let epoch = stop.epoch();
    let mut audio = Audio::reference(48000, dir.path(), 128, Output::Manual, stop)?;
    audio.engine.pcm(999, vec![[0.5; 2]; 64])?;
    for _ in 0..130 {
        audio.wav(epoch, &path)?;
        assert_eq!(audio.engine.pull(32)?[31], [0.25; 2]);
    }
    audio.audition(epoch, Source::Media(999), 64)?;
    assert_eq!(audio.engine.pull(32)?[31], [0.5; 2]);
    Ok(())
}
