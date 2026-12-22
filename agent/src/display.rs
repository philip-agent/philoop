//! Read-only projection. Never round-trip this display data into a score.
use super::*;
use music::playlist::{EqBand, Kind, PanLaw, Playlist};
use philoop_engine::Wave;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

struct Peaks {
    rate: usize,
    len: usize,
    bins: Vec<f32>,
}
impl Peaks {
    fn read(root: &Path, name: &str) -> Result<Self> {
        let p = root.join(name).canonicalize()?;
        ensure!(p.starts_with(root), "Outside song");
        let mut w = Wave::open(&p)?;
        ensure!(w.channels <= 2 && w.frames > 0, "No thumbnail");
        // Only the thumbnail is optional. Trimming still needs the WAV clock.
        if w.frames > w.rate.saturating_mul(600) {
            return Ok(Self {
                rate: w.rate,
                len: w.frames,
                bins: vec![],
            });
        }
        let step = w.frames.div_ceil(4096);
        let mut bins = vec![];
        for i in (0..w.frames).step_by(64 * step) {
            for chunk in w
                .read(i, (i + 64 * step).min(w.frames))?
                .chunks(w.channels * step)
            {
                bins.push(chunk.iter().map(|x| x.abs()).fold(0., f32::max))
            }
        }
        let peak = bins.iter().copied().fold(0.001, f32::max);
        for b in &mut bins {
            *b /= peak
        }
        Ok(Self {
            rate: w.rate,
            len: w.frames,
            bins,
        })
    }
    fn cut(&self, clip: &Value, length: u64, rate: u32) -> Vec<f32> {
        if self.bins.is_empty() {
            return vec![];
        }
        let speed = clip["speed"].as_f64().unwrap_or(1.);
        let offset = clip["offset"].as_f64().unwrap_or_default();
        // Preserve the first offset even if a later scaled age overflows.
        let at = |f: u64| offset + f as f64 * self.rate as f64 * speed / rate as f64;
        let scale = offset.max(self.len as f64);
        let epsilon = 4. * (scale.next_up() - scale);
        let bin = |x: f64| (x as usize).min(self.len - 1) / self.len.div_ceil(4096);
        (0..640)
            .map(|i| {
                let first = i * length / 640;
                let last = ((i + 1) * length / 640).saturating_sub(1).max(first);
                let (a, b) = (at(first), at(last));
                let (lo, hi) = (a.min(b), a.max(b));
                if hi < -epsilon || lo > (self.len - 1) as f64 + epsilon {
                    return 0.;
                }
                self.bins[bin(lo)..=bin(hi)]
                    .iter()
                    .copied()
                    .fold(0., f32::max)
            })
            .collect()
    }
}

pub fn song(path: &Path, view: &Value) -> Result<Value> {
    let score = &view["score"];
    let frames = view["frames"].as_u64().context("Missing frames")?;
    let rate = view["rate"].as_u64().context("Missing rate")? as u32;
    let clock = music::Clock::new(rate, frames, score)?;
    let meter = music::Meter::read(score)?;
    let playlist = score.get("playlist").is_some();
    // The timeline continues past the end. Anything placed there makes the
    // song longer, and playback runs on into the silence.
    let room = room(&clock, frames, meter)?;
    let horizon = music::length::horizon(rate);
    let mut regions = vec![];
    for (name, interval) in score["regions"].as_object().into_iter().flatten() {
        let [start, end] = clock.span(score, interval)?;
        regions.push(json!({"name":name,"start":start,"end":end}));
    }
    regions.sort_by_key(|r| r["start"].as_u64());
    let mut tracks = vec![];
    let mut voices = HashMap::new();
    let mut ids = HashMap::new();
    let mut names: Vec<&str> = score["tracks"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .map(String::as_str)
        .filter(|k| *k != "backing")
        .collect();
    if playlist {
        // Like the Mixer: Master, then the tracks top to bottom, each bus
        // followed by its members.
        let order: HashMap<String, usize> = music::playlist::track_order(score)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(i, (id, _))| (id, i))
            .collect();
        names.sort_by_key(|id| {
            (
                order.get(*id).copied().unwrap_or(usize::MAX),
                id.to_string(),
            )
        });
    } else {
        // Tracks that play an instrument come first, then audio tracks, so a
        // new audio track lands at the bottom of the timeline and mixer.
        names.sort_by_key(|id| {
            score["tracks"][*id]["instruments"]
                .as_array()
                .is_none_or(|ids| ids.is_empty())
        });
    }
    for id in std::iter::once("backing").chain(names) {
        let row = &score["tracks"][id];
        let name = track_name(score, id, playlist);
        // A Playlist track plays the instrument under its own ID. A plain
        // score's track lists the instruments it plays.
        let instruments = if playlist {
            match score["instruments"].get(id) {
                Some(_) => json!([id]),
                None => json!([]),
            }
        } else {
            row.get("instruments").cloned().unwrap_or(json!([]))
        };
        for key in instruments.as_array().into_iter().flatten() {
            voices.insert(field_str(key)?, tracks.len());
        }
        let instrument = instruments.as_array().into_iter().flatten().find(|key| {
            music::playlist::plays_notes(&score["instruments"][key.as_str().unwrap_or_default()])
        });
        ids.insert(id, tracks.len());
        let mut processors = vec![];
        for (kind, keys) in [("instruments", &instruments), ("effects", &row["effects"])] {
            for key in keys.as_array().into_iter().flatten() {
                let name = field_str(key)?;
                let n = &score[kind][&name];
                if let Some(hash) = n["identity"].as_str() {
                    processors.push(format!(
                        "{kind}/{name} {}  {} voices, {} release  {}",
                        hash.get(..12).unwrap_or(hash),
                        n["voices"],
                        n["release"],
                        n["params"]
                    ));
                }
            }
        }
        tracks.push(
            json!({"name":name,"id":id,"instrument":instrument,"instruments":instruments,"processors":processors,
            "gain":row["gain"].as_f64().unwrap_or(1.),"pan":row["pan"].as_f64().unwrap_or_default(),
            "mute":row["mute"]==true,"solo":row["solo"]==true,"notes":[],"clips":[]}),
        );
    }
    for (id, v) in score["notes"].as_object().into_iter().flatten() {
        let [start, end] = clock.span(score, &v["span"])?;
        if let Some(&i) = voices.get(field(v, "instrument")?) {
            tracks[i]["notes"].as_array_mut().unwrap().push(json!({"id":id,"start":start,"end":end,"pitch":v["pitch"],"velocity":v["velocity"]}));
        }
    }
    let mut waves = HashMap::new();
    for (id, v) in score["clips"].as_object().into_iter().flatten() {
        let [start, end] = clock.span(score, &v["span"])?;
        let name = field(v, "take")?;
        let file = field(&score["takes"], name)?;
        let peaks = waves
            .entry(file)
            .or_insert_with(|| Peaks::read(path.parent().unwrap(), file).ok())
            .as_ref();
        let source_rate = peaks.map_or(0, |p| p.rate);
        let wave = peaks
            .map(|p| p.cut(v, end - start, rate))
            .unwrap_or_default();
        let &i = ids
            .get(v["track"].as_str().unwrap_or("backing"))
            .context("Missing clip track")?;
        tracks[i]["clips"].as_array_mut().unwrap().push(json!({"id":id,"name":name,"start":start,"end":end,
            "source_rate":source_rate,"wave":wave,"offset":v["offset"].as_u64().unwrap_or(0),"speed":v["speed"].as_f64().unwrap_or(1.)}));
    }
    let bpm = score["tempo"][0][1]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if score["tempo"].is_null() {
                "120".into()
            } else {
                score["tempo"][0][1].to_string()
            }
        });
    let pages = if playlist {
        // Page edits past the end of the song are valid spans.
        let mut data = json!({"score":{"playlist":score["playlist"],"tracks":score["tracks"],"regions":score["regions"],"clips":score["clips"]},
            "clock":[rate, u64::MAX, score["tempo"]]});
        // Every local preview reads the meter and tempo back from this
        // partial score.
        for key in ["meter", "tempo"] {
            if let Some(v) = score.get(key) {
                data["score"][key] = v.clone();
            }
        }
        for kind in ["instruments", "effects"] {
            data["score"][kind] = json!({});
            for (id, node) in score[kind].as_object().into_iter().flatten() {
                // Never copy compiler artifacts and executable bytes to the GUI.
                data["score"][kind][id] =
                    json!({"op":node["op"],"params":node["params"],"graph":node["graph"]});
                if node["op"] == "native" {
                    if let Some(s) = node.get("source") {
                        data["score"][kind][id]["source"] = s.clone();
                    }
                }
                if kind == "effects" {
                    for k in ["gain", "cutoff_hz"] {
                        if let Some(v) = node.get(k) {
                            data["score"][kind][id][k] = v.clone();
                        }
                    }
                }
                if node["op"] == "pact" {
                    if let Some(s) = node.get("state") {
                        data["score"][kind][id]["state"] = s.clone();
                    }
                    if let Some(v) = node.get("view") {
                        data["score"][kind][id]["view"] = v.clone();
                    }
                    if let Some(f) = node.get("files") {
                        data["score"][kind][id]["files"] = f.clone();
                        if let Some(file) = f["bundle"].as_str() {
                            data["score"][kind][id]["bundle_pin"] = view["files"][file].clone();
                        }
                    }
                }
                if kind == "instruments" && node["op"] == "processor" {
                    // Pass through only the UI's numeric control declarations.
                    // Scheduled pitch and gate are written by the note lane.
                    let controls = node["spec"]["controls"].as_array().into_iter().flatten()
                        .filter(|c| !matches!(c["name"].as_str(), Some("freq"|"gate")))
                        .map(|c|json!({"name":c["name"],"default":c["default"],"min":c["min"],"max":c["max"]}))
                        .collect::<Vec<_>>();
                    data["score"][kind][id]["spec"] = json!({"controls":controls});
                }
            }
        }
        // A tempo change can fall inside one grid cell. Use Philoop’s
        // precise clock for every selected, played and exported boundary.
        let mut projection = PlaylistView::new(&clock, &data["score"])?;
        let root = path.parent().unwrap();
        if let Ok(list) = Playlist::read(score) {
            for track in &mut projection.tracks {
                let Some(instrument) = track.instrument.as_mut() else {
                    continue;
                };
                if let Some(s) = list.samplers.get(&track.id) {
                    if let Some(take) = &s.take {
                        let file = score["takes"][take].as_str().unwrap_or_default();
                        let peaks = waves
                            .entry(file)
                            .or_insert_with(|| Peaks::read(root, file).ok())
                            .as_ref();
                        if let Some(p) = peaks {
                            projection.sampler_waves.insert(
                                track.id.clone(),
                                p.cut(&json!({}), s.frames.max(1), p.rate as u32),
                            );
                        } else {
                            instrument.missing = true;
                        }
                    }
                } else if let Some(spec) = score["instruments"].get(&track.id) {
                    if spec["op"] == "native" {
                        instrument.missing = spec["source"]
                            .as_str()
                            .is_none_or(|src| !root.join(src).is_file());
                    } else if spec["op"] == "pact" {
                        let bundle = spec["files"]["bundle"].as_str().map(|b| root.join(b));
                        instrument.missing = bundle.as_ref().is_none_or(|b| !b.is_file());
                        // A PACT instrument goes by the plugin's own name.
                        let named = bundle
                            .and_then(|b| b.canonicalize().ok())
                            .filter(|b| b.starts_with(root))
                            .and_then(|b| fs::read(b).ok())
                            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                            .and_then(|b| b["manifest"]["name"].as_str().map(str::to_owned));
                        if let Some(name) = named.filter(|_| instrument.label == PACT) {
                            instrument.label = name;
                        }
                    }
                }
            }
        }
        for ac in &mut projection.audio {
            if let Some(file) = score["takes"][&ac.take].as_str() {
                let peaks = waves
                    .entry(file)
                    .or_insert_with(|| Peaks::read(root, file).ok())
                    .as_ref();
                ac.source_frames = peaks.map_or(0, |p| p.len as u64);
                ac.source_rate = peaks.map_or(0, |p| p.rate as u32);
            }
        }
        for (key, value) in serde_json::to_value(projection)?
            .as_object()
            .context("Playlist projection")?
        {
            data[key] = value.clone();
        }
        data
    } else {
        Value::Null
    };
    Ok(
        json!({"pages":pages,"token":view["token"],"digest":view["digest"],"workspace":path,"title":path.file_stem().unwrap().to_string_lossy(),
        "undo":false,"redo":false,"frames":frames,"room":room,"horizon":horizon,"rate":rate,"bpm":bpm,"meter":meter,"grid":[rate, horizon, score["tempo"]],"tracks":tracks,"regions":regions}),
    )
}

/// What the timeline calls a track: Master, its own name or its ID.
fn track_name(score: &Value, id: &str, playlist: bool) -> String {
    let named = score["tracks"][id]["name"].as_str();
    match (id, playlist) {
        ("backing", true) => "Master".into(),
        ("backing", false) => named.unwrap_or("Backing").into(),
        _ => named.unwrap_or(id).into(),
    }
}

/// Fit shows sixteen bars of a short song and eight empty bars after a long
/// one, in bars of the song's meter.
fn room(clock: &music::Clock, frames: u64, meter: music::Meter) -> Result<u64> {
    let bar = |n: u64| {
        clock.position(&json!({"beat":format!("{}/{}", n * meter.bar(), music::playlist::PPQ)}))
    };
    let mut bars = 0;
    while bar(bars)? < frames {
        bars += 1;
    }
    bar((bars + 8).max(16))
}

/// One fixed FX slot (`0..25`) on a mixer strip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FxSlotView {
    pub id: String,
    pub op: String,
    pub enabled: bool,
    pub mix: f64,
}

/// A mixer strip: a track's or Master's fader, pan, mute, strip DSP and
/// effects, and what plays into it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Strip {
    /// Linear fader gain from 0 to `MAX_VOLUME`, 1 for 0 dB.
    pub gain: f64,
    /// From -1, hard left, to 1, hard right, with the project pan law.
    pub pan: f64,
    /// Silences the strip, its pre-fader sends included.
    pub mute: bool,
    pub color: Option<String>,
    pub fx_enabled: bool,
    pub stereo_sep: f64,
    pub swap_stereo: bool,
    pub invert_phase: bool,
    pub delay_samples: u32,
    pub eq: [EqBand; 3],
    /// The 25 fixed FX slots in order, `None` when empty.
    pub slots: Vec<Option<FxSlotView>>,
    /// The playing effects in chain order, each with its kind.
    pub effects: Vec<(String, String)>,
    /// The tracks playing straight into it through their outputs or sends,
    /// top to bottom: a bus's inputs, or for Master every track whose
    /// output is Master. Other tracks have none.
    pub inputs: Vec<String>,
}

/// The instrument of an instrument track.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InstrumentView {
    /// What the track header and Instrument window call it: its pinned
    /// panel's name, "Sampler", a PACT plugin's own name (the song's
    /// projection reads it from the bundle; a draft says "PACT instrument"),
    /// a native instrument's source file name, or its kind.
    pub label: String,
    /// A Sampler, which plays a sample for each note.
    pub sampler: bool,
    /// A Sampler's sample, the take it plays. An empty Sampler has none
    /// and is silent.
    pub sample: Option<String>,
    /// `sampler`, or the declaration's op: `pact`, `native`, `patch` or
    /// `sample`.
    pub op: String,
    /// It plays notes. A `patch` or `sample` instrument simply plays.
    pub notes: bool,
    /// The Sampler's WAV, the PACT bundle or the native source file is
    /// missing on disk.
    /// Only the song's projection checks, so a draft reads false.
    pub missing: bool,
}

/// A send from a track to a bus.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SendView {
    pub bus: String,
    /// The bus's name.
    pub name: String,
    /// Linear send level from 0 to `MAX_VOLUME`, 1 for 0 dB.
    pub gain: f64,
    /// Taps before the fader instead of after it.
    pub pre: bool,
}

/// A Playlist track and its mixer strip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackView {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    /// Its 0-based place in display order, the tree the outputs make: top
    /// to bottom on the Playlist and left to right after Master in the
    /// Mixer, which numbers it `index + 1`. Its row and strip are indented
    /// `depth` steps.
    pub index: usize,
    /// 0 on the top level, one more inside each bus.
    pub depth: usize,
    /// The bus it outputs to and shows under, `None` on the top level.
    pub parent: Option<String>,
    /// A bus whose members, and theirs, the Playlist and Mixer hide.
    pub folded: bool,
    /// How many tracks output to it directly. A bus with members has a fold
    /// arrow.
    pub members: usize,
    /// An instrument track's instrument. Audio and bus tracks have none.
    pub instrument: Option<InstrumentView>,
    pub solo: bool,
    /// A solo elsewhere leaves it audible. Mute is separate.
    pub heard: bool,
    /// The bus it outputs to, or `backing` for Master.
    pub output: String,
    /// That bus's name, or "Master".
    pub output_name: String,
    /// Its sends in track order.
    pub sends: Vec<SendView>,
    pub separator: bool,
    pub cut_self: Option<u8>,
    pub cut_by: Option<u8>,
    pub swing_mix: f64,
    pub strip: Strip,
}

/// A MIDI clip on its instrument track.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MidiClip {
    pub id: String,
    pub track: String,
    /// The notes it plays, shared with any linked copy.
    pub pattern: String,
    pub tick: u64,
    /// Visible and audible length in ticks.
    pub length: u64,
    pub offset: u64,
    /// Its explicit length, or `None` when it follows its notes.
    pub length_override: Option<u64>,
    pub mute: bool,
    pub group: Option<String>,
    /// The name and color its notes show on the clip.
    pub name: String,
    pub color: Option<String>,
    /// Another clip shares its notes.
    pub linked: bool,
    /// How many notes it has.
    pub notes: usize,
}

/// A Playlist marker, which counts ticks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub name: String,
    pub tick: u64,
    pub frame: u64,
}

/// An audio clip on its audio track. Its waveform is with its track's row
/// in the song's timeline tracks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioClip {
    pub id: String,
    pub take: String,
    pub track: String,
    pub start: u64,
    pub end: u64,
    /// The clip's own mute. A muted track is a mixer mute.
    pub mute: bool,
    pub group: Option<String>,
    pub color: Option<String>,
    pub reverse: bool,
    pub speed: f64,
    pub gain: f64,
    pub pan: f64,
    pub offset: u64,
    pub source_frames: u64,
    pub source_rate: u32,
}

/// What the Playlist, the Mixer, the Piano roll and the Instrument windows
/// show of a song, from its score alone, so an unsaved edit can be shown
/// the same way.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaylistView {
    /// The tracks top to bottom.
    pub tracks: Vec<TrackView>,
    /// Master's strip, always there.
    pub master: Strip,
    /// MIDI clips by track and tick.
    pub clips: Vec<MidiClip>,
    /// Markers in order.
    pub markers: Vec<Marker>,
    /// Audio clips by track and start.
    pub audio: Vec<AudioClip>,
    /// Each MIDI clip's frames.
    pub bounds: HashMap<String, [u64; 2]>,
    /// Each MIDI clip's notes as start and end frames and pitch.
    pub miniatures: HashMap<String, Vec<(u64, u64, u8)>>,
    /// Project panning law.
    pub pan_law: PanLaw,
    /// Main swing (`0.0..=1.0`).
    pub swing: f64,
    /// Downsampled waveform bins of each Sampler's sample (display only).
    pub sampler_waves: HashMap<String, Vec<f32>>,
}

/// What a draft view calls a PACT instrument. The song's projection reads
/// the plugin's own name from its bundle.
const PACT: &str = "PACT instrument";

/// What the header calls an instrument track's instrument.
fn instrument(score: &Value, list: &Playlist, id: &str) -> InstrumentView {
    let panel = list.panels.get(id).map(|p| p.name.clone());
    if let Some(s) = list.samplers.get(id) {
        return InstrumentView {
            label: panel.unwrap_or_else(|| "Sampler".into()),
            sampler: true,
            sample: s.take.clone(),
            op: "sampler".into(),
            notes: true,
            missing: false,
        };
    }
    let spec = &score["instruments"][id];
    let op = spec["op"].as_str().unwrap_or_default();
    // A native instrument goes by its source file.
    let source = (op == "native")
        .then(|| spec["source"].as_str())
        .flatten()
        .and_then(|src| Path::new(src).file_stem())
        .map(|stem| stem.to_string_lossy().into_owned());
    let kind = match op {
        "pact" => PACT,
        "patch" => "Patch",
        "sample" => "Sample",
        _ => "Instrument",
    };
    InstrumentView {
        label: panel.or(source).unwrap_or_else(|| kind.into()),
        sampler: false,
        sample: None,
        op: op.into(),
        notes: music::playlist::plays_notes(spec),
        missing: false,
    }
}

impl PlaylistView {
    /// Use the same exact beat boundaries for drafts and saved projections.
    pub fn new(clock: &music::Clock, score: &Value) -> Result<Self> {
        let list = Playlist::read(score)?;
        let bar = music::Meter::read(score)?.bar();
        let tree = music::playlist::track_tree(score)?;
        let index: HashMap<&str, usize> = tree
            .iter()
            .enumerate()
            .map(|(i, row)| (row.id.as_str(), i))
            .collect();
        let place = |id: &str| index.get(id).copied().unwrap_or(usize::MAX);
        let name = |id: &str| -> String {
            match index.get(id) {
                Some(&i) => tree[i].track.name.clone(),
                None if id == "backing" => "Master".into(),
                None => id.to_owned(),
            }
        };
        let routes = music::playlist::Routes::read(score);
        let silenced = music::playlist::silenced(score);
        let strip = |id: &str| -> Strip {
            let row = &score["tracks"][id];
            let mut inputs: Vec<&str> = routes.sources(id).collect();
            inputs.sort_by_key(|k| (place(k), k.to_string()));
            let effects = row["effects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|fx| {
                    let op = score["effects"][fx]["op"].as_str().unwrap_or_default();
                    (fx.to_owned(), op.to_owned())
                })
                .collect();
            let slots = music::playlist::resolve_slots(score, &list.bypassed, &list.fx, id)
                .into_iter()
                .map(|slot| {
                    slot.map(|(fx, enabled, mix)| FxSlotView {
                        op: score["effects"][&fx]["op"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        id: fx,
                        enabled,
                        mix,
                    })
                })
                .collect();
            Strip {
                gain: row["gain"].as_f64().unwrap_or(1.),
                pan: row["pan"].as_f64().unwrap_or(0.),
                mute: row["mute"] == true,
                color: row["color"].as_str().map(str::to_owned),
                fx_enabled: row["fx_enabled"] != false,
                stereo_sep: row["stereo_sep"].as_f64().unwrap_or(0.),
                swap_stereo: row["swap_stereo"] == true,
                invert_phase: row["invert_phase"] == true,
                delay_samples: row["delay_samples"].as_u64().unwrap_or(0) as u32,
                eq: music::playlist::track_eq(row).unwrap_or_else(|_| EqBand::defaults()),
                slots,
                effects,
                inputs: inputs.into_iter().map(str::to_owned).collect(),
            }
        };
        let mut view = Self {
            pan_law: list.pan_law,
            swing: list.swing,
            master: strip("backing"),
            ..Default::default()
        };
        for (i, row) in tree.iter().enumerate() {
            let (id, t) = (&row.id, &row.track);
            let output = t.output.clone().unwrap_or_else(|| "backing".into());
            let mut sends: Vec<SendView> = t
                .sends
                .iter()
                .map(|(bus, gain)| SendView {
                    bus: bus.clone(),
                    name: name(bus),
                    gain: *gain,
                    pre: t.pre_sends.contains(bus),
                })
                .collect();
            sends.sort_by_key(|s| (place(&s.bus), s.bus.clone()));
            view.tracks.push(TrackView {
                id: id.clone(),
                kind: t.kind,
                name: t.name.clone(),
                index: i,
                depth: row.depth,
                parent: row.parent.clone(),
                folded: t.folded,
                members: row.members,
                instrument: (t.kind == Kind::Instrument).then(|| instrument(score, &list, id)),
                solo: t.solo,
                heard: !silenced.contains(id),
                output_name: name(&output),
                output,
                sends,
                separator: t.separator,
                cut_self: t.cut_self,
                cut_by: t.cut_by,
                swing_mix: t.swing_mix,
                strip: strip(id),
            });
        }
        let mut boundaries = HashMap::new();
        let mut at = |tick: u64| -> Result<u64> {
            if let std::collections::hash_map::Entry::Vacant(row) = boundaries.entry(tick) {
                row.insert(clock.position(&json!({"beat":music::playlist::beat(tick)}))?);
            }
            Ok(boundaries[&tick])
        };
        for (id, p) in &list.placements {
            let pattern = list
                .patterns
                .get(&p.pattern)
                .context("Unknown clip notes")?;
            let length = p.span_ticks(pattern, bar);
            let end = p
                .tick
                .checked_add(length)
                .context("Clip position overflow")?;
            view.bounds.insert(id.clone(), [at(p.tick)?, at(end)?]);
            // The Playlist is linear in frames. Convert musical event times
            // once per projection, including changes inside a clip.
            let win_end = p.offset.saturating_add(length);
            let mut miniatures = Vec::with_capacity(pattern.events.len());
            for note in pattern.events.values() {
                if note.mute || note.tick < p.offset || note.tick >= win_end {
                    continue;
                }
                let start = p
                    .tick
                    .checked_add(note.tick - p.offset)
                    .context("Event position overflow")?;
                let stop = start.saturating_add(note.duration).min(end);
                miniatures.push((at(start)?, at(stop)?, note.pitch));
            }
            view.miniatures.insert(id.clone(), miniatures);
            view.clips.push(MidiClip {
                id: id.clone(),
                track: p.track.clone(),
                pattern: p.pattern.clone(),
                tick: p.tick,
                length,
                offset: p.offset,
                length_override: p.length,
                mute: p.mute,
                group: p.group.clone(),
                name: pattern.name.clone(),
                color: pattern.color.clone(),
                linked: list.linked(id),
                notes: pattern.events.len(),
            });
        }
        view.clips.sort_by(|a, b| {
            (place(&a.track), a.tick, &a.id).cmp(&(place(&b.track), b.tick, &b.id))
        });
        for (name, &tick) in &list.markers {
            view.markers.push(Marker {
                name: name.clone(),
                tick,
                frame: at(tick)?,
            });
        }
        view.markers
            .sort_by(|a, b| (a.tick, &a.name).cmp(&(b.tick, &b.name)));
        for (id, clip) in score["clips"].as_object().into_iter().flatten() {
            let [start, end] = clock.span(score, &clip["span"])?;
            view.audio.push(AudioClip {
                id: id.clone(),
                take: clip["take"].as_str().unwrap_or_default().into(),
                track: clip["track"].as_str().unwrap_or_default().into(),
                start,
                end,
                mute: clip["mute"] == true,
                group: clip["group"].as_str().map(str::to_owned),
                color: clip["color"].as_str().map(str::to_owned),
                reverse: clip["reverse"] == true || clip["speed"].as_f64().is_some_and(|s| s < 0.),
                speed: clip["speed"].as_f64().unwrap_or(1.),
                gain: clip["gain"].as_f64().unwrap_or(1.),
                pan: clip["pan"].as_f64().unwrap_or(0.),
                offset: clip["offset"].as_u64().unwrap_or(0),
                source_frames: 0,
                source_rate: 0,
            });
        }
        view.audio.sort_by(|a, b| {
            (place(&a.track), a.start, &a.id).cmp(&(place(&b.track), b.start, &b.id))
        });
        Ok(view)
    }
}
fn field_str(key: &Value) -> Result<String> {
    Ok(key.as_str().context("Invalid instrument id")?.to_owned())
}

#[test]
fn long_wav_keeps_trim_clock_without_a_thumbnail() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let path = root.join("long.wav");
    let frames = 48000u32 * 600 + 1;
    let size = frames * 4;
    let mut header = listen::wav(48000, &[], true)?;
    assert_eq!(header.len(), 44);
    header[4..8].copy_from_slice(&(size + 36).to_le_bytes());
    header[40..44].copy_from_slice(&size.to_le_bytes());
    fs::write(&path, header)?;
    fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .set_len(u64::from(size) + 44)?;
    let p = Peaks::read(&root, "long.wav")?;
    assert_eq!((p.rate, p.len), (48000, frames as usize));
    assert!(p.cut(&json!({}), 100, 48000).is_empty());
    Ok(())
}

#[test]
fn display_matches_source_boundaries_and_reverse() {
    let peaks = Peaks {
        rate: 48000,
        len: 3,
        bins: vec![0.25, 0.5, 1.],
    };
    for speed in [1e308, -1e308] {
        let wave = peaks.cut(&json!({"speed":speed,"offset":1}), 640, 48000);
        assert_eq!(wave[0], 0.5);
        assert!(wave[1..].iter().all(|x| *x == 0.));
    }
    assert_eq!(
        peaks.cut(&json!({"speed":0.5,"offset":2}), 640, 48000)[1],
        0.
    );
    assert_eq!(
        &peaks.cut(&json!({"speed":-1,"offset":2}), 640, 48000)[..4],
        &[1., 0.5, 0.25, 0.]
    );
}

#[test]
fn waveform_keeps_an_isolated_transient_between_columns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut samples = vec![[0.; 2]; 48000];
    samples[21644][1] = 0.7;
    fs::write(
        dir.path().join("hit.wav"),
        listen::wav(48000, &samples, false)?,
    )?;
    let cut = Peaks::read(&dir.path().canonicalize()?, "hit.wav")?.cut(&json!({}), 48000, 48000);
    assert_eq!(cut[21644 * 640 / 48000], 1.);
    assert_eq!(cut[0], 0.);
    Ok(())
}

#[test]
fn the_playlist_view_shows_tracks_routing_and_clips_on_the_tempo_map() -> Result<()> {
    let note =
        |tick: u64, pitch: u8| json!({"tick":tick,"duration":960,"pitch":pitch,"velocity":90});
    // Twice as fast from beat 4, the second bar. Kick and Keys play into the
    // Drums bus, Keys sends to Verb before its fader, and Kick is soloed.
    let score = json!({
        "tempo":[[0,120],[4,240]],
        "tracks":{
            "keys":{"kind":"instrument","name":"Keys","position":1,"effects":["warm"],
                "output":"drums","sends":{"verb":0.5},"pre_sends":["verb"]},
            "kick":{"kind":"instrument","name":"Kick","position":0,"output":"drums","solo":true},
            "drums":{"kind":"bus","name":"Drums","position":2,"gain":0.5},
            "verb":{"kind":"bus","name":"Verb","position":3},
            "loops":{"kind":"audio","name":"Loops","position":4,"mute":true},
            "lead":{"kind":"instrument","name":"Lead","position":5,"cut_self":2},
            "backing":{"gain":0.9}
        },
        "effects":{"warm":{"op":"patch","graph":{"nodes":{},"outputs":[]}}},
        "instruments":{
            "keys":{"op":"native","source":"Keys.rs"},
            "lead":{"op":"pact","files":{"bundle":"Plugins/lead.pact"}}
        },
        "takes":{"Kick":"kick.wav"},
        "clips":{"loop":{"take":"Kick","span":[0,24000],"track":"loops"}},
        "playlist":{
            "samplers":{"kick":{"take":"Kick","frames":12000}},
            "patterns":{
                "two":{"name":"Two","events":{"a":note(0, 60),"b":note(0, 64)}},
                "kick.1":{"name":"Kick","events":{}}
            },
            "placements":{
                "two":{"pattern":"two","tick":3840,"track":"keys"},
                "copy":{"pattern":"two","tick":7680,"track":"keys","mute":true},
                "kick.1":{"pattern":"kick.1","tick":0,"track":"kick"}
            },
            "markers":{"Drop":7680}
        }
    });
    let clock = music::Clock::new(48000, u64::MAX, &score)?;
    let view = PlaylistView::new(&clock, &score)?;
    // Top to bottom, Kick and Keys under Drums, the bus they play into,
    // each with its kind, output and whether a solo leaves it audible: the
    // soloed Kick and Drums.
    let rows: Vec<_> = view
        .tracks
        .iter()
        .map(|t| {
            (
                t.id.as_str(),
                t.kind,
                t.index,
                t.output.as_str(),
                t.output_name.as_str(),
                t.heard,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("drums", Kind::Bus, 0, "backing", "Master", true),
            ("kick", Kind::Instrument, 1, "drums", "Drums", true),
            ("keys", Kind::Instrument, 2, "drums", "Drums", false),
            ("verb", Kind::Bus, 3, "backing", "Master", false),
            ("loops", Kind::Audio, 4, "backing", "Master", false),
            ("lead", Kind::Instrument, 5, "backing", "Master", false),
        ]
    );
    let labels: Vec<_> = view
        .tracks
        .iter()
        .map(|t| {
            t.instrument
                .as_ref()
                .map(|i| (i.label.as_str(), i.sampler, i.sample.as_deref(), i.notes))
        })
        .collect();
    assert_eq!(
        labels,
        [
            None,
            Some(("Sampler", true, Some("Kick"), true)),
            Some(("Keys", false, None, true)),
            None,
            None,
            Some(("PACT instrument", false, None, true)),
        ]
    );
    let keys = &view.tracks[2];
    assert_eq!(
        keys.sends,
        [SendView {
            bus: "verb".into(),
            name: "Verb".into(),
            gain: 0.5,
            pre: true
        }]
    );
    assert_eq!(keys.strip.effects, [("warm".into(), "patch".into())]);
    assert_eq!(keys.strip.slots.len(), 25);
    assert_eq!(
        keys.strip.slots[0],
        Some(FxSlotView {
            id: "warm".into(),
            op: "patch".into(),
            enabled: true,
            mix: 1.
        })
    );
    assert_eq!(view.tracks[5].cut_self, Some(2));
    // A bus lists what plays into it, and Master every track into Master.
    assert_eq!(view.tracks[0].strip.gain, 0.5);
    assert_eq!(view.tracks[0].strip.inputs, ["kick", "keys"]);
    assert_eq!(view.tracks[3].strip.inputs, ["keys"]);
    assert!(view.tracks[4].strip.mute);
    assert_eq!(view.master.gain, 0.9);
    assert_eq!(view.master.inputs, ["drums", "verb", "loops", "lead"]);
    // The clips' frames follow the tempo change: beat 4 at 120 BPM, then
    // four beats at 240. The two Keys clips share their notes.
    let clips: Vec<_> = view
        .clips
        .iter()
        .map(|c| (c.id.as_str(), c.track.as_str(), c.linked, c.notes, c.mute))
        .collect();
    assert_eq!(
        clips,
        [
            ("kick.1", "kick", false, 0, false),
            ("two", "keys", true, 2, false),
            ("copy", "keys", true, 2, true),
        ]
    );
    assert_eq!(view.clips[1].name, "Two");
    assert_eq!(view.clips[1].length, 3840);
    assert_eq!(view.bounds["two"], [96000, 144000]);
    assert_eq!(view.bounds["copy"], [144000, 192000]);
    assert_eq!(
        view.miniatures["two"],
        [(96000, 108000, 60), (96000, 108000, 64)]
    );
    assert_eq!(
        view.markers,
        [Marker {
            name: "Drop".into(),
            tick: 7680,
            frame: 144000
        }]
    );
    assert_eq!(
        view.audio,
        [AudioClip {
            id: "loop".into(),
            take: "Kick".into(),
            track: "loops".into(),
            start: 0,
            end: 24000,
            speed: 1.,
            gain: 1.,
            ..Default::default()
        }]
    );
    // The desktop reads the same projection back.
    let read: PlaylistView = serde_json::from_value(serde_json::to_value(&view)?)?;
    assert_eq!(read, view);
    Ok(())
}

#[test]
fn song_projection_preserves_native_instrument_label() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let src = root.join("Keys.rs");
    fs::write(&src, "caller-supplied test instrument")?;
    let pin = hash(&src)?;
    let path = root.join("native.phlp");
    let view = music::project(
        &path,
        json!({
            "op": "create",
            "rate": 48000,
            "files": {"Keys.rs": pin},
            "score": {
                "tempo": [[0, 120]],
                "tracks": {"keys": {"kind": "instrument", "name": "Keys", "position": 0}},
                "instruments": {"keys": {"op": "native", "source": "Keys.rs"}},
                "playlist": {"samplers": {}, "patterns": {}, "placements": {}, "markers": {}}
            }
        }),
    )?;
    let projected = song(&path, &view)?;
    assert_eq!(
        projected["pages"]["tracks"][0]["instrument"]["label"], "Keys",
        "song projection must preserve native instrument source stem as label"
    );
    assert_eq!(
        projected["pages"]["tracks"][0]["instrument"]["missing"],
        false
    );
    Ok(())
}

#[test]
fn the_playlist_view_nests_tracks_under_their_bus() -> Result<()> {
    // Drums, folded, holds Kick and the Snares bus, which holds Snare. Keys
    // and Verb are on Master, and Verb only receives Keys' send.
    let score = json!({
        "tempo":[[0,120]],
        "tracks":{
            "keys":{"kind":"instrument","name":"Keys","position":0,"sends":{"verb":0.5}},
            "drums":{"kind":"bus","name":"Drums","position":1,"folded":true},
            "kick":{"kind":"instrument","name":"Kick","position":0,"output":"drums"},
            "snares":{"kind":"bus","name":"Snares","position":1,"output":"drums"},
            "snare":{"kind":"instrument","name":"Snare","position":0,"output":"snares"},
            "verb":{"kind":"bus","name":"Verb","position":2}
        },
        "playlist":{
            "samplers":{"keys":{},"kick":{},"snare":{}},
            "patterns":{},
            "placements":{},
            "markers":{}
        }
    });
    let clock = music::Clock::new(48000, u64::MAX, &score)?;
    let view = PlaylistView::new(&clock, &score)?;
    let json = serde_json::to_value(&view)?;
    // The tree, top to bottom: each bus followed by its members, one step
    // deeper, with how many members it has directly.
    let rows: Vec<Value> = json["tracks"]
        .as_array()
        .context("tracks")?
        .iter()
        .map(|t| {
            json!([
                t["id"],
                t["index"],
                t["depth"],
                t["parent"],
                t["folded"],
                t["members"]
            ])
        })
        .collect();
    assert_eq!(
        rows,
        [
            json!(["keys", 0, 0, null, false, 0]),
            json!(["drums", 1, 0, null, true, 2]),
            json!(["kick", 2, 1, "drums", false, 0]),
            json!(["snares", 3, 1, "drums", false, 1]),
            json!(["snare", 4, 2, "snares", false, 0]),
            json!(["verb", 5, 0, null, false, 0]),
        ]
    );
    // Strips list what plays into them in that order.
    assert_eq!(
        json["tracks"][1]["strip"]["inputs"],
        json!(["kick", "snares"])
    );
    assert_eq!(json["tracks"][5]["strip"]["inputs"], json!(["keys"]));
    assert_eq!(json["master"]["inputs"], json!(["keys", "drums", "verb"]));
    // The desktop reads the same projection back.
    let read: PlaylistView = serde_json::from_value(json)?;
    assert_eq!(read, view);
    Ok(())
}

#[test]
fn the_song_rows_follow_the_tree_after_master() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let path = root.join("nest.phlp");
    // Kick sits in Drums. Its position counts among Drums' members.
    let view = music::project(
        &path,
        json!({
            "op": "create",
            "rate": 48000,
            "files": {},
            "score": {
                "tempo": [[0, 120]],
                "tracks": {
                    "keys": {"kind": "instrument", "name": "Keys", "position": 0},
                    "drums": {"kind": "bus", "name": "Drums", "position": 1},
                    "kick": {"kind": "instrument", "name": "Kick", "position": 0, "output": "drums"},
                    "pad": {"kind": "instrument", "name": "Pad", "position": 2}
                },
                "playlist": {
                    "samplers": {"keys": {}, "kick": {}, "pad": {}},
                    "patterns": {},
                    "placements": {},
                    "markers": {}
                }
            }
        }),
    )?;
    let projected = song(&path, &view)?;
    let rows: Vec<&str> = projected["tracks"]
        .as_array()
        .context("rows")?
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(rows, ["backing", "keys", "drums", "kick", "pad"]);
    Ok(())
}
