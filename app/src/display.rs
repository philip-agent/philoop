//! Read-only projection. Never round-trip this display data into a score.
use super::*;
use philoop_engine::Wave;
use std::collections::HashMap;

struct Peaks {
    rate: usize,
    channels: usize,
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
                channels: w.channels,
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
            channels: w.channels,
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
    // Tracks that play an instrument or sampler come first, then audio tracks,
    // so a new audio track lands at the bottom of the Playlist and mixer.
    let list = &score["playlist"];
    let voiced = |id: &str| {
        score["tracks"][id]["instruments"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty())
            || list["renders"].get(id).is_some()
            || list["samplers"]
                .as_object()
                .is_some_and(|m| m.values().any(|s| s["track"] == id))
    };
    let mut names: Vec<&str> = score["tracks"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .map(String::as_str)
        .filter(|k| *k != "backing")
        .collect();
    names.sort_by_key(|id| !voiced(id));
    for id in std::iter::once("backing").chain(names) {
        let row = &score["tracks"][id];
        let name = row["name"]
            .as_str()
            .unwrap_or(if id == "backing" { "Backing" } else { id });
        let instruments = row.get("instruments").cloned().unwrap_or(json!([]));
        for key in instruments.as_array().into_iter().flatten() {
            voices.insert(field_str(key)?, tracks.len());
        }
        let instrument = instruments.as_array().into_iter().flatten().find(|key| {
            matches!(
                score["instruments"][key.as_str().unwrap_or_default()]["op"].as_str(),
                Some("native" | "stock" | "processor")
            )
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
    let pages = if score.get("playlist").is_some() {
        // Page edits past the end of the song are valid spans.
        let mut data = json!({"score":{"playlist":score["playlist"],"tracks":score["tracks"],"regions":score["regions"],"clips":score["clips"]},"bounds":{}, "miniatures":{},
            "clock":[rate, u64::MAX, score["tempo"]]});
        // Every local preview reads the meter back from this partial score.
        if let Some(m) = score.get("meter") {
            data["score"]["meter"] = m.clone();
        }
        let root = path.parent().context("Missing song directory")?;
        let mut widths = HashMap::new();
        for track in &mut tracks {
            let id = field(track, "id")?;
            let channels = music::insert_channels(view, id, |file| {
                if let Some(Some(p)) = waves.get(file) {
                    return p.channels;
                }
                *widths.entry(file.to_owned()).or_insert_with(|| {
                    root.join(file)
                        .canonicalize()
                        .ok()
                        .filter(|p| p.starts_with(root))
                        .and_then(|p| Wave::open(&p).ok())
                        .map_or(0, |w| w.channels)
                })
            })?;
            track["mono_insert"] = json!(channels == 1);
        }
        // A tempo change can fall inside one grid cell. Use Philoop’s
        // precise clock for every selected, played and exported boundary.
        let list = music::playlist::Playlist::read(score)?;
        let geometry = PlaylistGeometry::new(&clock, &list)?;
        data["bounds"] = json!(geometry.bounds);
        data["miniatures"] = json!(geometry.miniatures);
        for kind in ["instruments", "effects"] {
            data["score"][kind] = json!({});
            for (id, node) in score[kind].as_object().into_iter().flatten() {
                // Never copy compiler artifacts and executable bytes to the GUI.
                data["score"][kind][id] =
                    json!({"op":node["op"],"params":node["params"],"graph":node["graph"]});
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
        data
    } else {
        Value::Null
    };
    Ok(
        json!({"pages":pages,"token":view["token"],"workspace":path,"title":path.file_stem().unwrap().to_string_lossy(),
        "undo":false,"redo":false,"frames":frames,"room":room,"horizon":horizon,"rate":rate,"bpm":bpm,"meter":meter,"grid":[rate, horizon, score["tempo"]],"tracks":tracks,"regions":regions}),
    )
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

#[derive(Default, serde::Deserialize)]
pub struct PlaylistGeometry {
    pub bounds: HashMap<String, [u64; 2]>,
    pub miniatures: HashMap<String, Vec<(u64, u64, u8)>>,
}

impl PlaylistGeometry {
    /// Use the same exact beat boundaries for drafts and saved projections.
    pub fn new(clock: &music::Clock, list: &music::playlist::Playlist) -> Result<Self> {
        let mut geometry = Self::default();
        let mut boundaries = HashMap::new();
        let mut at = |tick: u64| -> Result<u64> {
            if let std::collections::hash_map::Entry::Vacant(row) = boundaries.entry(tick) {
                row.insert(clock.position(&json!({"beat":music::playlist::beat(tick)}))?);
            }
            Ok(boundaries[&tick])
        };
        for (id, p) in &list.placements {
            let pattern = list.patterns.get(&p.pattern).context("Unknown pattern")?;
            let end = p
                .tick
                .checked_add(pattern.length)
                .context("Pattern position overflow")?;
            geometry.bounds.insert(id.clone(), [at(p.tick)?, at(end)?]);
            // The Playlist is linear in frames. Convert musical event times
            // once per projection, including changes inside a placement.
            let mut miniatures = Vec::with_capacity(pattern.events.len());
            for note in pattern.events.values() {
                let start = p
                    .tick
                    .checked_add(note.tick)
                    .context("Event position overflow")?;
                let stop = start.saturating_add(note.duration).min(end);
                miniatures.push((at(start)?, at(stop)?, note.pitch));
            }
            geometry.miniatures.insert(id.clone(), miniatures);
        }
        Ok(geometry)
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
        channels: 1,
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
