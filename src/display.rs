//! Read-only projection. Never round-trip this display data into a score.
use super::*;
use airlathe_core::Wave;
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
        ensure!(
            w.channels <= 2 && w.frames > 0 && w.frames <= w.rate * 600,
            "No thumbnail"
        );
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
    let mut ticks = vec![];
    for i in 0..=65536 {
        let frame = ep::beat_frame(score, rate, &json!(i as f64 / 4.))?;
        ticks.push(frame.min(frames));
        if frame >= frames {
            break;
        }
    }
    let mut regions = vec![];
    for (name, interval) in score["regions"].as_object().into_iter().flatten() {
        let [start, end] = span(view, interval)?;
        regions.push(json!({"name":name,"start":start,"end":end}));
    }
    regions.sort_by_key(|r| r["start"].as_u64());
    let mut tracks = vec![];
    let mut voices = HashMap::new();
    let mut ids = HashMap::new();
    let names = score["tracks"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .map(String::as_str)
        .filter(|k| *k != "backing");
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
        let [start, end] = span(view, &v["span"])?;
        if let Some(&i) = voices.get(field(v, "instrument")?) {
            tracks[i]["notes"].as_array_mut().unwrap().push(json!({"id":id,"start":start,"end":end,"pitch":v["pitch"],"velocity":v["velocity"]}));
        }
    }
    let mut waves = HashMap::new();
    for (id, v) in score["clips"].as_object().into_iter().flatten() {
        let [start, end] = span(view, &v["span"])?;
        let name = field(v, "take")?;
        let file = field(&score["takes"], name)?;
        let wave = waves
            .entry(file)
            .or_insert_with(|| Peaks::read(path.parent().unwrap(), file).ok())
            .as_ref()
            .map(|p| p.cut(v, end - start, rate))
            .unwrap_or_default();
        let &i = ids
            .get(v["track"].as_str().unwrap_or("backing"))
            .context("Missing clip track")?;
        tracks[i]["clips"].as_array_mut().unwrap().push(json!({"id":id,"name":name,"start":start,"end":end,
            "wave":wave,"offset":v["offset"].as_u64().unwrap_or(0),"speed":v["speed"].as_f64().unwrap_or(1.)}));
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
    Ok(
        json!({"token":view["token"],"workspace":path,"title":path.file_stem().unwrap().to_string_lossy(),
        "undo":false,"redo":false,"frames":frames,"rate":rate,"bpm":bpm,"ticks":ticks,"tracks":tracks,"regions":regions}),
    )
}
fn field_str(key: &Value) -> Result<String> {
    Ok(key.as_str().context("Invalid instrument id")?.to_owned())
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
