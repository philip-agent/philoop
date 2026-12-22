//! A song for tests, laid out as the After Hours demo was, in tracks.
//! Philoop has no built-in instruments, so every track is a Sampler playing
//! a WAV made here: Kick, Snare and Hat, and Keys, Pad, Bass and Pluck,
//! tones at C5, each on an instrument track of its own into Master, at the
//! loudness the demo's channels and inserts gave them. Keys keeps its
//! Colour lowpass. The drums and a chord on Keys play eight one-bar clips
//! each, `kick.1` to `kick.8`, `snare.1`.., `hat.1`.. and `keys.1`.., each
//! with notes of its own, at 120 BPM, so a bar is 96,000 frames. Markers
//! Opening and Turn sit on bars 1 and 5.
//!
//! The integration tests include it with `mod fixture;` and the desktop's
//! rehearsals with a `#[path]` to this file.
#![allow(dead_code)]
use anyhow::Result;
use philoop_music::playlist::{
    self, Kind, Note, Pattern, Placement, Playlist, Sampler, Track, BAR, STEP,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, f64::consts::TAU, fs, path::Path};

pub const RATE: u32 = 48_000;
pub const BPM: u64 = 120;
/// A bar at 120 BPM, in frames.
pub const BAR_FRAMES: u64 = 96_000;

/// The drums as one seeded sequence, so each sounds the same wherever it
/// is made.
fn drums() -> [(&'static str, Vec<[f32; 2]>); 3] {
    let mut seed = 11u32;
    [("Kick", 19_200), ("Snare", 12_000), ("Hat", 4_800)].map(|(name, length)| {
        let mut previous = 0.;
        let mut samples = Vec::with_capacity(length);
        for i in 0..length {
            let t = i as f64 / f64::from(RATE);
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed as f64 / u32::MAX as f64) * 2. - 1.;
            let tone = |cycles: f64| (cycles * TAU).sin();
            let x = match name {
                "Kick" => 0.79 * tone(48. * t + 3.2 * (1. - (-48. * t).exp())) * (-15. * t).exp(),
                "Snare" => (0.37 * noise + 0.24 * tone(186. * t)) * (-26. * t).exp(),
                _ => 0.13 * (noise - previous) * (-65. * t).exp(),
            };
            previous = noise;
            samples.push([x as f32; 2]);
        }
        (name, samples)
    })
}

/// A decaying tone at C5 (MIDI 60), the pitch a Sampler plays its sample
/// at, with its harmonics' levels. The last 10 ms fade out.
fn tone(seconds: f64, decay: f64, level: f64, harmonics: &[f64]) -> Vec<[f32; 2]> {
    let hz = 440. * 2f64.powf((60. - 69.) / 12.);
    let frames = (seconds * f64::from(RATE)) as usize;
    let fade = f64::from(RATE) / 100.;
    (0..frames)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            let edge = (t * 400.).min(1.).min((frames - i) as f64 / fade);
            let x: f64 = harmonics
                .iter()
                .enumerate()
                .map(|(k, a)| a * (TAU * hz * (k + 1) as f64 * t).sin())
                .sum();
            [(level * edge * (-decay * t).exp() * x) as f32; 2]
        })
        .collect()
}

/// The seven samples by track name, in track order.
pub fn sounds() -> Vec<(&'static str, Vec<[f32; 2]>)> {
    let mut all: Vec<_> = drums().into_iter().collect();
    all.extend([
        ("Keys", tone(1.5, 3., 0.5, &[1., 0.3, 0.1])),
        ("Pad", tone(2., 0.8, 0.3, &[1., 0.5])),
        ("Bass", tone(1., 2.5, 0.6, &[1., 0.2])),
        ("Pluck", tone(0.5, 9., 0.5, &[1., 0.6, 0.3])),
    ]);
    all
}

/// A stereo 32-bit float WAV at 48 kHz.
pub fn wav(samples: &[[f32; 2]]) -> Result<Vec<u8>> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(
        &mut bytes,
        hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for &s in samples.iter().flatten() {
        writer.write_sample(s)?;
    }
    writer.finalize()?;
    Ok(bytes.into_inner())
}

/// Writes one of the samples to `path`, for a test that drops or loads a
/// file, and returns its length in frames.
pub fn write_sound(path: &Path, name: &str) -> Result<u64> {
    let (_, samples) = sounds()
        .into_iter()
        .find(|(sound, _)| *sound == name)
        .ok_or_else(|| anyhow::anyhow!("No sound named {name}"))?;
    fs::write(path, wav(&samples)?)?;
    Ok(samples.len() as u64)
}

/// A track's fader at the loudness the demo's insert `gain` gave it through
/// a channel at FL Studio's 78% volume and the Circular pan law's centre.
pub fn fader(gain: f64) -> f64 {
    gain * philoop_music::mixer::fl_volume_gain(100. / 128.) * std::f64::consts::FRAC_1_SQRT_2
}

/// Eight one-bar clips `track.1` to `track.8`, each with notes of its own,
/// named after the track.
fn bars(list: &mut Playlist, track: &str, name: &str, events: &BTreeMap<String, Note>) {
    for bar in 0..8 {
        let id = format!("{track}.{}", bar + 1);
        list.patterns.insert(
            id.clone(),
            Pattern {
                name: name.into(),
                events: events.clone(),
                color: None,
            },
        );
        list.placements.insert(
            id.clone(),
            Placement {
                pattern: id,
                tick: bar * BAR,
                track: track.into(),
                ..Default::default()
            },
        );
    }
}

/// The song's score and its pinned media, the samples written into
/// `media` beside the song at `root`.
pub fn score(root: &Path, media: &str) -> Result<(Value, Value)> {
    let dir = root.join(media);
    fs::create_dir_all(&dir)?;
    let mut score = json!({"tempo":[[0,BPM]],"tracks":{},"takes":{},"clips":{},
        "regions":{},"instruments":{},"effects":{},"notes":{}});
    let mut files = json!({});
    let mut list = Playlist::default();
    for (i, (name, samples)) in sounds().into_iter().enumerate() {
        let file = format!("{name}.wav");
        let bytes = wav(&samples)?;
        fs::write(dir.join(&file), &bytes)?;
        files[format!("{media}/{file}")] = json!(format!("{:x}", Sha256::digest(&bytes)));
        let id = name.to_lowercase();
        score["takes"][name] = json!(format!("{media}/{file}"));
        let (gain, pan) = match name {
            "Keys" => (0.9, 0.),
            "Pad" => (0.72, -0.12),
            "Bass" => (0.84, 0.),
            "Pluck" => (0.8, 0.18),
            _ => (0.76, 0.),
        };
        let mut row = Track::new(Kind::Instrument, name, i as u64);
        row.gain = fader(gain);
        row.pan = pan;
        score["tracks"][&id] = serde_json::to_value(row)?;
        list.samplers.insert(
            id.clone(),
            Sampler {
                take: Some(name.into()),
                frames: samples.len() as u64,
                ..Sampler::empty()
            },
        );
        // The kit's steps, each drum on its own track at C5.
        let steps: &[u64] = match name {
            "Kick" => &[0, 6, 10],
            "Snare" => &[4, 12],
            "Hat" => &[0, 2, 4, 6, 8, 10, 12, 14],
            _ => continue,
        };
        let events = steps
            .iter()
            .map(|&step| {
                let velocity = match name {
                    "Hat" if step % 4 == 0 => 69,
                    "Hat" => 90,
                    _ => 105,
                };
                let note = Note {
                    tick: step * STEP,
                    duration: STEP,
                    pitch: playlist::ROOT,
                    velocity,
                    ..Default::default()
                };
                (format!("{id}-{step}"), note)
            })
            .collect();
        bars(&mut list, &id, name, &events);
    }
    score["tracks"]["keys"]["effects"] = json!(["colour"]);
    score["effects"]["colour"] = json!({"op":"patch","graph":{"nodes":{
        "left":{"op":"input","channel":0}, "right":{"op":"input","channel":1},
        "Brightness":{"op":"control","value":3600.0},
        "warm_l":{"op":"lowpass","input":"left","hz":"Brightness"},
        "warm_r":{"op":"lowpass","input":"right","hz":"Brightness"}
    },"outputs":["warm_l","warm_r"]}});
    // A chord on Keys, strummed, with a short answer.
    let chord = [53, 60, 64, 69, 67]
        .into_iter()
        .enumerate()
        .map(|(i, pitch)| {
            let note = Note {
                tick: if i == 4 { 12 * STEP } else { i as u64 * 14 },
                duration: if i == 4 { 2 * STEP } else { 9 * STEP },
                pitch,
                velocity: 75,
                ..Default::default()
            };
            (format!("key{i}"), note)
        })
        .collect();
    bars(&mut list, "keys", "Keys", &chord);
    list.markers.insert("Opening".into(), 0);
    list.markers.insert("Turn".into(), 4 * BAR);
    score["playlist"] = serde_json::to_value(list)?;
    Ok((score, files))
}

/// Creates the song at `path`, a new `.phlp` file, with its samples in a
/// media folder beside it.
pub fn create(path: &Path) -> Result<()> {
    let root = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing folder"))?;
    let media = format!("philoop-{}", uuid::Uuid::new_v4().simple());
    let (score, files) = score(root, &media)?;
    philoop_music::project(
        path,
        json!({"op":"create","rate":RATE,"score":score,"files":files,"shared":true}),
    )?;
    Ok(())
}
