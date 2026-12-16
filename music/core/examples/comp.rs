//! Device-free rehearsal. Keep the first attack and the second answer.
use anyhow::{ensure, Context, Result};
use philoop_music::{calibrate, capture, passes, project, punch, render, Registry};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn wav(path: &Path, samples: &[f32]) -> Result<()> {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for &sample in samples {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    Ok(())
}

fn main() -> Result<()> {
    let binary = PathBuf::from(
        std::env::var_os("PHILOOP_OUTPUT")
            .context("set PHILOOP_OUTPUT to the trusted philoop-output executable")?,
    );
    let dir = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .context("supply a new output directory")?,
    );
    fs::create_dir(&dir)?;
    let dir = dir.canonicalize()?;
    // Measure a synthetic loopback, then apply the same delay to two visits.
    let mut seed = 1u32;
    let guide: Vec<_> = (0..8192)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as i32 as f64 / i32::MAX as f64
        })
        .collect();
    let mut recorded = vec![0.; 7];
    recorded.extend_from_slice(&guide);
    let fit = calibrate(&guide, &recorded, &[[512, 1024], [6144, 6656]], 32)?;
    ensure!(
        fit["offset"] == 7.0 && fit["speed"] == 1.0,
        "unexpected calibration"
    );
    let mut input = vec![0f32; 7];
    for hz in [220., 330., 220., 440.] {
        for i in 0..12000 {
            let env = (i.min(12000 - i) as f64 / 180.).min(1.);
            input
                .push((0.18 * env * (std::f64::consts::TAU * hz * i as f64 / 48000.).sin()) as f32);
        }
    }
    wav(&dir.join("input.wav"), &input)?;
    wav(&dir.join("bed.wav"), &vec![0.; 24000])?;
    let report = capture(
        &binary,
        &json!({"mode":"rehearse","source":dir.join("input.wav"),
        "backing":dir.join("bed.wav"),"route":[[0,24000],[0,24000],[0,24000]],
        "take":dir.join("dry.wav"),"monitor_file":dir.join("monitor.wav")}),
    )?;
    let visits = passes(&report, "dry", [0, 24000], Some(&fit))?;
    let attack = punch(&report, "dry", [0, 12000], 0, Some(&fit))?;
    let answer = punch(&report, "dry", [12000, 24000], 1, Some(&fit))?;
    let evidence = json!({"report":report,"fit":fit,"visits":visits,"choice":"First attack, octave answer from visit two"});
    fs::write(
        dir.join("decision.json"),
        serde_json::to_vec_pretty(&evidence)?,
    )?;
    let mut files = json!({});
    for name in [
        "decision.json",
        "dry.wav",
        "monitor.wav",
        "bed.wav",
        "input.wav",
    ] {
        files[name] = json!(philoop_engine::batch::sha(&dir.join(name))?);
    }
    let song = dir.join("song.sqlite");
    let v = project(
        &song,
        json!({"op":"create","files":files,"project":{
        "format":"philoop.graph/1","rate":48000,"frames":24000,"output":"bed",
        "nodes":{"bed":{"op":"sample","files":{"audio":"bed.wav"}}},
        "attachments":{"decision":"decision.json","input":"input.wav","heard":"monitor.wav"}},
        "score":{"tracks":{"backing":{}},"takes":{"dry":"dry.wav"},"clips":{"attack":attack,"answer":answer}}}),
    )?;
    let audio = render(
        &song,
        v["token"].as_str().unwrap(),
        0,
        24000,
        Registry::default(),
    )?;
    let expected = input[7..12007].iter().chain(&input[36007..48007]);
    ensure!(
        audio
            .iter()
            .zip(expected)
            .all(|(frame, &x)| *frame == [x; 2]),
        "unexpected punch samples"
    );
    let result = project(
        &song,
        json!({"op":"export","expected":v["token"],"out":dir.join("comp.wav")}),
    )?;
    println!("{result}");
    Ok(())
}
