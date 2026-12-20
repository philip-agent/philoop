//! Read-only projection. Never round-trip this display data into a score.
use super::*;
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
    let names: Vec<&str> = score["tracks"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .map(String::as_str)
        .filter(|k| *k != "backing")
        .collect();
    let order: Vec<&str> = if playlist {
        // Like FL Studio's mixer: Master, then the inserts by number.
        mixer_order(names)
    } else {
        // Tracks that play an instrument come first, then audio tracks, so a
        // new audio track lands at the bottom of the timeline and mixer.
        let mut names = names;
        names.sort_by_key(|id| {
            score["tracks"][*id]["instruments"]
                .as_array()
                .is_none_or(|ids| ids.is_empty())
        });
        std::iter::once("backing").chain(names).collect()
    };
    for id in order {
        let row = &score["tracks"][id];
        let name = insert_name(score, id, playlist);
        let instruments = row.get("instruments").cloned().unwrap_or(json!([]));
        for key in instruments.as_array().into_iter().flatten() {
            voices.insert(field_str(key)?, tracks.len());
        }
        let instrument = instruments.as_array().into_iter().flatten().find(|key| {
            music::playlist::plays_notes(&score["instruments"][key.as_str().unwrap_or_default()])
        });
        ids.insert(id, tracks.len());
        let mut processors = vec![];
        for kind in ["instruments", "effects"] {
            for key in row[kind].as_array().into_iter().flatten() {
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
        if let Ok(list) = music::playlist::Playlist::read(score) {
            for row in &mut projection.rack {
                if let Some(s) = list.samplers.get(&row.id) {
                    if let Some(take) = &s.take {
                        let file = score["takes"][take].as_str().unwrap_or_default();
                        let peaks = waves
                            .entry(file)
                            .or_insert_with(|| Peaks::read(root, file).ok())
                            .as_ref();
                        if let Some(p) = peaks {
                            projection.sampler_waves.insert(
                                row.id.clone(),
                                p.cut(&json!({}), s.frames.max(1), p.rate as u32),
                            );
                        } else {
                            row.missing = true;
                        }
                    }
                } else if let Some(inst) = score["instruments"].get(&row.id) {
                    if inst["op"] == "native" {
                        let missing = inst["source"]
                            .as_str()
                            .is_none_or(|src| !root.join(src).is_file());
                        row.missing = missing;
                    } else if inst["op"] == "pact" {
                        let missing = inst["files"]["bundle"]
                            .as_str()
                            .is_none_or(|b| !root.join(b).is_file());
                        row.missing = missing;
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

/// Master first, then the inserts by number, then any other mixer track.
fn mixer_order(mut names: Vec<&str>) -> Vec<&str> {
    names.sort_by_key(|id| (id.parse::<u32>().unwrap_or(u32::MAX), id.to_string()));
    std::iter::once("backing").chain(names).collect()
}

/// What the mixer calls a track: Master, its own name or "Insert N".
fn insert_name(score: &Value, id: &str, playlist: bool) -> String {
    let named = score["tracks"][id]["name"].as_str();
    match (id, playlist) {
        ("backing", true) => "Master".into(),
        ("backing", false) => named.unwrap_or("Backing").into(),
        (_, true) => named.map_or_else(|| format!("Insert {id}"), str::to_owned),
        (_, false) => named.unwrap_or(id).into(),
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

fn one_f64() -> f64 {
    1.0
}
fn default_true() -> bool {
    true
}
fn default_inserts() -> u16 {
    music::playlist::DEFAULT_INSERTS
}
fn default_eq() -> [music::playlist::EqBand; 3] {
    music::playlist::EqBand::defaults()
}

/// One row of the Channel rack.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RackRow {
    pub id: String,
    pub name: String,
    /// A Sampler, or an instrument that plays notes.
    pub sampler: bool,
    /// The insert it plays through: `backing` for Master, or its number.
    pub insert: String,
    /// Linear gain from 0 to `MAX_VOLUME`.
    pub volume: f64,
    /// From -1, hard left, to 1, hard right.
    pub pan: f64,
    pub mute: bool,
    pub solo: bool,
    /// Shift+click mute lock.
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub cut_self: Option<u8>,
    #[serde(default)]
    pub cut_by: Option<u8>,
    #[serde(default = "one_f64")]
    pub swing_mix: f64,
    /// Optional Channel rack filter group (`None` = Unsorted).
    #[serde(default)]
    pub group: Option<String>,
    /// True when the Sampler's WAV or instrument source file is missing on disk.
    #[serde(default)]
    pub missing: bool,
    /// A Sampler's sample. An empty Sampler has none and is silent.
    pub sample: Option<String>,
}

/// A pattern and how long it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatternRow {
    pub id: String,
    pub name: String,
    /// FL Studio's length in ticks: explicit `length_steps` or bars holding a note.
    pub length: u64,
    pub notes: usize,
    /// How many pattern clips play it.
    pub clips: usize,
    /// The channels with notes in it, in rack order.
    pub channels: Vec<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub length_steps: Option<u64>,
}

/// A pattern clip on its Playlist track.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatternClip {
    pub id: String,
    pub pattern: String,
    /// Playlist track 1 to 500.
    pub track: u16,
    pub tick: u64,
    /// Visible/audible span in ticks.
    pub length: u64,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub length_override: Option<u64>,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub group: Option<String>,
}

/// A Playlist track with a name, mute, lock, color or content lock.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaylistTrack {
    pub number: u16,
    pub name: String,
    pub mute: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub lock_to_content: Option<String>,
}

/// One fixed FX slot (`0..25`) on a Mixer insert.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FxSlotView {
    pub id: String,
    pub op: String,
    pub enabled: bool,
    pub mix: f64,
}

/// Master or a mixer insert that has changed. FL Studio shows the inserts
/// that never changed at their defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MixerInsert {
    /// `backing` for Master, or the insert number.
    pub key: String,
    /// Zero for Master.
    pub number: u32,
    pub name: String,
    pub gain: f64,
    pub pan: f64,
    pub mute: bool,
    pub solo: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub dock: music::playlist::Dock,
    #[serde(default)]
    pub separator: bool,
    #[serde(default = "default_true")]
    pub fx_enabled: bool,
    #[serde(default)]
    pub stereo_sep: f64,
    #[serde(default)]
    pub swap_stereo: bool,
    #[serde(default)]
    pub invert_phase: bool,
    #[serde(default)]
    pub delay_samples: u32,
    #[serde(default = "default_eq")]
    pub eq: [music::playlist::EqBand; 3],
    #[serde(default)]
    pub sends: std::collections::BTreeMap<String, f64>,
    /// Fixed 25 FX slots in slot order (`None` when empty).
    #[serde(default)]
    pub slots: Vec<Option<FxSlotView>>,
    /// The active effects in chain order, each with its kind.
    pub effects: Vec<(String, String)>,
    /// The channels that play into it, in rack order.
    pub channels: Vec<String>,
}

/// A Playlist marker, which counts ticks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub name: String,
    pub tick: u64,
    pub frame: u64,
}

/// An audio clip on its Playlist track, through Master or an insert. Its
/// waveform is with its insert's row in the song's mixer tracks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioClip {
    pub id: String,
    pub take: String,
    /// Playlist track 1 to 500.
    pub lane: u16,
    /// `backing` for Master, or the insert number.
    pub insert: String,
    pub start: u64,
    pub end: u64,
    /// Silenced by its Playlist track or its own clip mute.
    pub mute: bool,
    /// Individually muted (separate from track mute).
    #[serde(default)]
    pub clip_mute: bool,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default = "one_f64")]
    pub speed: f64,
    #[serde(default = "one_f64")]
    pub gain: f64,
    #[serde(default)]
    pub pan: f64,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub source_frames: u64,
    #[serde(default)]
    pub source_rate: u32,
}

/// What FL Studio's Channel rack, Playlist and Mixer show of a song, from
/// its score alone, so an unsaved edit can be shown the same way.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaylistView {
    /// The Channel rack in order.
    pub rack: Vec<RackRow>,
    /// Patterns by name.
    pub patterns: Vec<PatternRow>,
    /// Pattern clips by Playlist track and tick.
    pub clips: Vec<PatternClip>,
    /// Named, muted, locked or colored Playlist tracks.
    pub tracks: Vec<PlaylistTrack>,
    /// Master, then the inserts by number.
    pub mixer: Vec<MixerInsert>,
    /// Markers in order.
    pub markers: Vec<Marker>,
    /// Audio clips by Playlist track and start.
    pub audio: Vec<AudioClip>,
    /// Each pattern clip's frames.
    pub bounds: HashMap<String, [u64; 2]>,
    /// Each pattern clip's notes as start and end frames and pitch.
    pub miniatures: HashMap<String, Vec<(u64, u64, u8)>>,
    /// Persistent visible mixer insert count (`1..=500`, default `16`).
    #[serde(default = "default_inserts")]
    pub inserts: u16,
    /// Project panning law.
    #[serde(default)]
    pub pan_law: music::playlist::PanLaw,
    /// Main swing (`0.0..=1.0`).
    #[serde(default)]
    pub swing: f64,
    /// Custom Channel rack filter groups, sorted case-insensitively.
    #[serde(default)]
    pub filter_groups: Vec<String>,
    /// Downsampled waveform bins for Sampler channels (display-only).
    #[serde(default)]
    pub sampler_waves: HashMap<String, Vec<f32>>,
}

/// Names in natural order, so "Pattern 2" comes before "Pattern 10".
fn natural(name: &str) -> Vec<(bool, u64, String)> {
    let mut parts = vec![];
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        let digit = c.is_ascii_digit();
        let len = rest
            .find(|c: char| c.is_ascii_digit() != digit)
            .unwrap_or(rest.len());
        let (part, tail) = rest.split_at(len);
        parts.push((
            digit,
            if digit {
                part.parse().unwrap_or(u64::MAX)
            } else {
                0
            },
            part.to_lowercase(),
        ));
        rest = tail;
    }
    parts
}

impl PlaylistView {
    /// Use the same exact beat boundaries for drafts and saved projections.
    pub fn new(clock: &music::Clock, score: &Value) -> Result<Self> {
        let list = music::playlist::Playlist::read(score)?;
        let bar = music::Meter::read(score)?.bar();
        let mut view = Self {
            inserts: list.inserts,
            pan_law: list.pan_law,
            swing: list.swing,
            filter_groups: list.filter_groups.clone(),
            ..Default::default()
        };
        let rack = list.rack(score);
        let position = |id: &str| rack.iter().position(|c| c.id == id);
        view.rack = rack
            .iter()
            .map(|c| RackRow {
                id: c.id.clone(),
                name: c.channel.name.clone(),
                sampler: c.sampler,
                insert: c.insert.clone(),
                volume: c.channel.volume,
                pan: c.channel.pan,
                mute: c.channel.mute,
                solo: c.channel.solo,
                locked: c.channel.locked,
                color: c.channel.color.clone(),
                cut_self: c.channel.cut_self,
                cut_by: c.channel.cut_by,
                swing_mix: c.channel.swing_mix,
                group: c.channel.group.clone(),
                missing: false,
                sample: list.samplers.get(&c.id).and_then(|s| s.take.clone()),
            })
            .collect();
        for (id, p) in &list.patterns {
            let mut channels: Vec<&String> = p.events.values().map(|n| &n.channel).collect();
            channels.sort_by_key(|c| (position(c), c.to_string()));
            channels.dedup();
            view.patterns.push(PatternRow {
                id: id.clone(),
                name: p.name.clone(),
                length: p.length(bar),
                notes: p.events.len(),
                clips: list
                    .placements
                    .values()
                    .filter(|c| c.pattern == *id)
                    .count(),
                channels: channels.into_iter().cloned().collect(),
                color: p.color.clone(),
                length_steps: p.length_steps,
            });
        }
        view.patterns
            .sort_by_cached_key(|p| (natural(&p.name), p.id.clone()));
        let mut boundaries = HashMap::new();
        let mut at = |tick: u64| -> Result<u64> {
            if let std::collections::hash_map::Entry::Vacant(row) = boundaries.entry(tick) {
                row.insert(clock.position(&json!({"beat":music::playlist::beat(tick)}))?);
            }
            Ok(boundaries[&tick])
        };
        for (id, p) in &list.placements {
            let pattern = list.patterns.get(&p.pattern).context("Unknown pattern")?;
            let length = p.span_ticks(pattern, bar);
            let end = p
                .tick
                .checked_add(length)
                .context("Pattern position overflow")?;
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
            view.clips.push(PatternClip {
                id: id.clone(),
                pattern: p.pattern.clone(),
                track: p.track,
                tick: p.tick,
                length,
                offset: p.offset,
                length_override: p.length,
                mute: p.mute,
                group: p.group.clone(),
            });
        }
        view.clips
            .sort_by(|a, b| (a.track, a.tick, &a.id).cmp(&(b.track, b.tick, &b.id)));
        for (key, t) in &list.tracks {
            if let Some(number) = music::playlist::track_number(key) {
                view.tracks.push(PlaylistTrack {
                    number,
                    name: list.track_name(number),
                    mute: t.mute,
                    locked: t.locked,
                    color: t.color.clone(),
                    lock_to_content: t.lock_to_content.clone(),
                });
            }
        }
        view.tracks.sort_by_key(|t| t.number);
        let inserts: Vec<&str> = score["tracks"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.keys())
            .map(String::as_str)
            .filter(|k| *k != "backing")
            .collect();
        for key in mixer_order(inserts) {
            let row = &score["tracks"][key];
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
            let slots = music::playlist::resolve_slots(score, &list.bypassed, &list.fx, key)
                .into_iter()
                .map(|slot| {
                    slot.map(|(fx_id, enabled, mix)| FxSlotView {
                        op: score["effects"][&fx_id]["op"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        id: fx_id,
                        enabled,
                        mix,
                    })
                })
                .collect();
            let dock = row
                .get("dock")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let eq = music::playlist::track_eq(row)
                .unwrap_or_else(|_| music::playlist::EqBand::defaults());
            view.mixer.push(MixerInsert {
                key: key.into(),
                number: key.parse().unwrap_or(0),
                name: insert_name(score, key, true),
                gain: row["gain"].as_f64().unwrap_or(1.),
                pan: row["pan"].as_f64().unwrap_or(0.),
                mute: row["mute"] == true,
                solo: row["solo"] == true,
                locked: row["locked"] == true,
                color: row["color"].as_str().map(str::to_owned),
                dock,
                separator: row["separator"] == true,
                fx_enabled: row["fx_enabled"] != false,
                stereo_sep: row["stereo_sep"].as_f64().unwrap_or(0.),
                swap_stereo: row["swap_stereo"] == true,
                invert_phase: row["invert_phase"] == true,
                delay_samples: row["delay_samples"].as_u64().unwrap_or(0) as u32,
                eq,
                sends: music::playlist::insert_sends(score, key),
                slots,
                effects,
                channels: rack
                    .iter()
                    .filter(|c| c.insert == key)
                    .map(|c| c.id.clone())
                    .collect(),
            });
        }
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
            let lane = clip["lane"]
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .unwrap_or(1);
            let clip_mute = clip["mute"] == true;
            view.audio.push(AudioClip {
                id: id.clone(),
                take: clip["take"].as_str().unwrap_or_default().into(),
                lane,
                insert: clip["track"].as_str().unwrap_or("backing").into(),
                start,
                end,
                mute: clip_mute || list.muted(lane.into()),
                clip_mute,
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
        view.audio
            .sort_by(|a, b| (a.lane, a.start, &a.id).cmp(&(b.lane, b.start, &b.id)));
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
fn the_playlist_view_follows_the_tempo_map_and_fl_studios_model() -> Result<()> {
    let channel = |name: &str, position: u64| json!(music::playlist::Channel::new(name, position));
    let note = |channel: &str, tick: u64, pitch: u8| json!({"channel":channel,"tick":tick,"duration":960,"pitch":pitch,"velocity":90});
    // Twice as fast from beat 4, the second bar.
    let score = json!({
        "tempo":[[0,120],[4,240]],
        "tracks":{
            "4":{"name":"Keys","instruments":["keys"],"effects":["warm"]},
            "10":{},
            "2":{"mute":true,"gain":0.5}
        },
        "effects":{"warm":{"op":"patch","graph":{"nodes":{},"outputs":[]}}},
        "instruments":{"keys":{"op":"native","source":"Keys.rs"}},
        "takes":{"Kick":"kick.wav"},
        "clips":{"loop":{"take":"Kick","span":[0,24000],"lane":3,"track":"2"}},
        "playlist":{
            "channels":{"kick":channel("Kick", 1),"keys":channel("Keys", 0)},
            "samplers":{"kick":{"track":"backing","take":"Kick","frames":12000}},
            "patterns":{
                "ten":{"name":"Pattern 10","events":{}},
                "two":{"name":"Pattern 2","events":{"a":note("kick", 0, 60),"b":note("keys", 0, 64)}}
            },
            "placements":{"two.1":{"pattern":"two","tick":3840,"track":2}},
            "tracks":{"3":{"name":"Loops","mute":true}},
            "markers":{"Drop":7680}
        }
    });
    let clock = music::Clock::new(48000, u64::MAX, &score)?;
    let view = PlaylistView::new(&clock, &score)?;
    let rack: Vec<_> = view
        .rack
        .iter()
        .map(|c| {
            (
                c.id.as_str(),
                c.sampler,
                c.insert.as_str(),
                c.sample.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rack,
        [
            ("keys", false, "4", None),
            ("kick", true, "backing", Some("Kick"))
        ]
    );
    // Patterns in natural order, each as long as the bars its notes reach,
    // with its channels in rack order.
    let patterns: Vec<_> = view
        .patterns
        .iter()
        .map(|p| {
            (
                p.name.as_str(),
                p.length,
                p.notes,
                p.clips,
                p.channels.clone(),
            )
        })
        .collect();
    assert_eq!(
        patterns,
        [
            (
                "Pattern 2",
                3840,
                2,
                1,
                vec!["keys".to_owned(), "kick".to_owned()]
            ),
            ("Pattern 10", 3840, 0, 0, vec![])
        ]
    );
    // The clip's frames follow the tempo change: beat 4 at 120 BPM, then
    // four beats at 240.
    assert_eq!(view.clips[0].track, 2);
    assert_eq!(view.bounds["two.1"], [96000, 144000]);
    assert_eq!(
        view.miniatures["two.1"],
        [(96000, 108000, 60), (96000, 108000, 64)]
    );
    assert_eq!(
        view.tracks,
        [PlaylistTrack {
            number: 3,
            name: "Loops".into(),
            mute: true,
            ..Default::default()
        }]
    );
    let mixer: Vec<_> = view
        .mixer
        .iter()
        .map(|m| (m.key.as_str(), m.name.as_str(), m.mute, m.channels.clone()))
        .collect();
    assert_eq!(
        mixer,
        [
            ("backing", "Master", false, vec!["kick".to_owned()]),
            ("2", "Insert 2", true, vec![]),
            ("4", "Keys", false, vec!["keys".to_owned()]),
            ("10", "Insert 10", false, vec![])
        ]
    );
    assert_eq!(view.mixer[1].gain, 0.5);
    assert_eq!(view.mixer[2].effects, [("warm".into(), "patch".into())]);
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
            lane: 3,
            insert: "2".into(),
            start: 0,
            end: 24000,
            mute: true,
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
