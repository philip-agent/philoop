//! Night Bloom. Keep the original score's note IDs, sections and editable
//! media. All beat positions (including sample synthesis cues) use Philoop.
use super::*;
use std::f64::consts::{PI, TAU};
const RATE: u32 = 48000;

pub fn create(path: &Path, cmd: &Value) -> Result<()> {
    music::vacant_workspace(path)?;
    let demo = cmd["op"] == "demo" || cmd["demo"] == true;
    let playlist = cmd["playlist"] != false;
    let bpm = cmd["bpm"]
        .as_u64()
        .unwrap_or(if playlist { 120 } else { 108 });
    ensure!((60..=200).contains(&bpm), "Choose 60 to 200 BPM");
    let tempo = json!({"tempo":[[0,bpm]]});
    let beat = |v: f64| music::beat_frame(&tempo, RATE, &json!(v));
    let frames = if demo {
        beat(if playlist { 32. } else { 64. })?
    } else if let Some(seconds) = cmd.get("seconds") {
        let n = seconds
            .as_u64()
            .context("Choose a whole number of seconds")?;
        ensure!((1..=600).contains(&n), "Choose 1 to 600 seconds");
        n * RATE as u64
    } else {
        beat(cmd["bars"].as_u64().unwrap_or(16) as f64 * 4.)?
    };
    let mut score = json!({"tempo":tempo["tempo"],"tracks":{},"takes":{},"clips":{},"regions":{},"instruments":{},"effects":{},"notes":{}});
    let root = path.parent().unwrap();
    let original = path.with_file_name(format!(
        "{} - original.json",
        path.file_stem().unwrap().to_string_lossy()
    ));
    ensure!(
        original.symlink_metadata().is_err(),
        "Original already exists. Choose another name."
    );
    let media = format!("philoop-{}", Uuid::new_v4().simple());
    let dir = root.join(&media);
    fs::create_dir(&dir)?;
    let mut source = song_file(&dir)?;
    source.write_all(starter::SOURCE.as_bytes())?;
    source.as_file().sync_all()?;
    source.persist_noclobber(dir.join("Starter.rs"))?;
    let mut files = json!({});
    let mut pin = |name: &str| -> Result<()> {
        files[format!("{media}/{name}")] = json!(hash(&dir.join(name))?);
        Ok(())
    };
    pin("Starter.rs")?;
    for (id, voice, name, gain, pan) in [
        ("01", "Keys", "Glass Keys", 0.9, 0.),
        ("02", "Pad", "Velvet Pad", 0.72, -0.12),
        ("03", "Bass", "Sub Bass", 0.84, 0.),
        ("04", "Pluck", "Ripple Arp", 0.8, 0.18),
    ] {
        score["tracks"][if id == "01" { "backing" } else { id }] =
            json!({"name":name,"instruments":[id],"gain":gain,"pan":pan});
        score["instruments"][id] = json!({"op":"native","source":format!("{media}/Starter.rs"),"params":{"voice":voice,"delay":beat(0.75)?}});
    }
    if playlist {
        super::arrangement::starter(&dir, &mut score, demo, frames)?;
        for (id, name) in [
            ("Kick", "Kick.wav"),
            ("Snare", "Snare.wav"),
            ("Hat", "Hat.wav"),
        ] {
            score["takes"][id] = json!(format!("{media}/{name}"));
            pin(name)?;
        }
    } else if demo {
        phrase(&mut score);
        samples(&dir, beat)?;
        for (id, name, take, starts) in [
            ("05", "Pocket Drums", "Pocket", &[16, 32][..]),
            ("06", "Air Swell", "Swell", &[12, 28, 44][..]),
        ] {
            score["tracks"][id] = json!({"name":name,"gain":0.81});
            score["takes"][take] = json!(format!("{media}/{take}.wav"));
            pin(&format!("{take}.wav"))?;
            for (i, start) in starts.iter().enumerate() {
                score["clips"][format!("{take} {}", i + 1)] = json!({"track":id,"take":take,"span":[{"beat":start},{"beat":start+if id=="05"{16}else{8}}]});
            }
        }
    }
    let view = music::project(
        path,
        json!({"op":"create","frames":frames,"rate":RATE,"score":score,"files":files,"shared":true}),
    )?;
    publish_song(path, field(&view, "token")?, &original)?;
    Ok(())
}
fn phrase(score: &mut Value) {
    for (i, name) in ["Intro", "Verse", "Chorus", "Outro"].iter().enumerate() {
        score["regions"][name] = json!([{"beat":i*16},{"beat":(i+1)*16}]);
    }
    let mut n = 0;
    let mut add = |instrument: &str, pitch: i32, start: f64, len: f64, velocity: i32| {
        score["notes"][format!("n{n:03}")] = json!({"instrument":instrument,"pitch":pitch,"velocity":velocity,"span":[{"beat":start},{"beat":start+len}]});
        n += 1;
    };
    for bar in 0..16 {
        let base = (bar * 4) as f64;
        let chord = [
            [53, 60, 64, 69],
            [57, 60, 64, 67],
            [52, 59, 62, 67],
            [55, 59, 62, 64],
        ][bar % 4];
        let mut line = [
            [72, 76, 79, 76, 69],
            [72, 76, 74, 72, 67],
            [67, 71, 74, 76, 79],
            [76, 74, 71, 69, 67],
        ][bar % 4];
        if (8..12).contains(&bar) {
            line.rotate_left(1)
        }
        if bar == 15 {
            line[2] = 72
        }
        for i in 0..if bar == 15 { 3 } else { 5 } {
            add(
                "01",
                line[i],
                base + [0., 0.75, 1.5, 2.5, 3.][i],
                if bar == 15 && i == 2 {
                    2.
                } else {
                    [0.68, 0.46, 0.84, 0.4, 0.68][i]
                },
                [92, 73, 84, 69, 80][i],
            );
        }
        if bar < 14 {
            for p in chord {
                add("02", p, base, 3.87, 70)
            }
        }
        if (4..14).contains(&bar) {
            for (delay, len, jump) in [(0., 1.32, 0), (1.75, 0.58, 12), (2.5, 1.23, 0)] {
                add(
                    "03",
                    [41, 33, 36, 31][bar % 4] + jump,
                    base + delay,
                    len,
                    85,
                )
            }
        }
        if (2..6).contains(&bar) || (8..13).contains(&bar) {
            for (i, j) in [0, 2, 1, 3, 2, 1, 2, 3].into_iter().enumerate() {
                add(
                    "04",
                    chord[j] + 12,
                    base + i as f64 * 0.5,
                    0.32,
                    if i % 2 == 0 { 72 } else { 55 },
                )
            }
        }
    }
}
fn samples(dir: &Path, beat: impl Fn(f64) -> Result<u64>) -> Result<()> {
    let write = |name: &str, data: Vec<f64>| -> Result<()> {
        let f = fs::File::create_new(dir.join(name))?;
        let mut w = hound::WavWriter::new(
            std::io::BufWriter::new(f),
            hound::WavSpec {
                channels: 1,
                sample_rate: RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for x in data {
            w.write_sample((x.clamp(-1., 1.) * 32767.) as i16)?
        }
        w.finalize()?;
        Ok(())
    };
    // A fixed Gaussian sequence, independent of system RNGs.
    // As in the original arrangement, every drum hit reuses one sample.
    let mut state = 41u32;
    let mut uniform = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state as f64 + 0.5) / 4294967296.
    };
    let mut noise = || (-2. * uniform().ln()).sqrt() * (TAU * uniform()).cos();
    let mut drum = vec![0.; beat(16.)? as usize];
    let mut hits = [vec![], vec![], vec![]];
    let mut last = noise();
    for i in 0..17280 {
        let t = i as f64 / RATE as f64;
        hits[0].push(
            0.47 * (TAU * (53. * t + 2.5 * (1. - (-55. * t).exp()))).sin() * (-12. * t).exp(),
        );
        hits[1].push((0.23 * (TAU * 183. * t).sin() + 0.13 * noise()) * (-20. * t).exp());
        let next = noise();
        hits[2].push((next - last) * (-60. * t).exp() * 0.047);
        last = next;
    }
    let mut hit = |pos: f64, kind: usize, gain: f64| -> Result<()> {
        let start = beat(pos)? as usize;
        for (to, from) in drum[start..].iter_mut().zip(&hits[kind]) {
            *to += gain * from;
        }
        Ok(())
    };
    for bar in 0..4 {
        let base = (bar * 4) as f64;
        for i in [0., 1.75, if bar % 2 == 0 { 2. } else { 2.5 }] {
            hit(base + i, 0, 1.)?
        }
        for i in [1., 3.] {
            hit(base + i, 1, 1.)?
        }
        for i in 0..8 {
            hit(base + i as f64 * 0.5, 2, if i % 2 == 0 { 0.45 } else { 1. })?
        }
    }
    write("Pocket.wav", drum)?;
    let len = beat(8.)? as usize;
    let mut data = vec![0.; len + 18];
    for x in &mut data[9..9 + len] {
        *x = noise()
    }
    let swell = (0..len)
        .map(|i| {
            let x = i as f64 / (len - 1) as f64;
            let air: f64 = (0..18)
                .map(|j| data[i + j] * (1. - (TAU * j as f64 / 17.).cos()) / 36.)
                .sum();
            air * 0.46 * (PI * x).sin().powi(2) * (0.8 + 0.2 * (16. * PI * x).cos())
        })
        .collect();
    write("Swell.wav", swell)
}
