//! Does the answer sit better one semitone higher? Compare both versions.
use anyhow::{ensure, Context, Result};
use philoop_music::{compare_phrases, project, save_workspace};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A synthetic take at the song's 16 kHz: a fading square wave, `period`
/// frames per cycle. Returns its pin.
fn take(path: &Path, frames: u32, period: u32, level: f32) -> Result<String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for i in 0..frames {
        let fade = level * (1. - i as f32 / frames as f32);
        w.write_sample(if i % period < period / 2 { fade } else { -fade })?;
    }
    w.finalize()?;
    philoop_engine::batch::sha(path)
}

fn main() -> Result<()> {
    let dir = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .context("supply a new output directory")?,
    );
    fs::create_dir(&dir)?;
    let db = dir.join("song.phlp");
    // Two Sampler tracks, Lead and Bass, each with a clip. Each plays its
    // take as it is at C5, and a semitone higher a twelfth of an octave
    // faster.
    let files = json!({
        "bell.wav":take(&dir.join("bell.wav"), 4000, 36, 0.3)?,
        "low.wav":take(&dir.join("low.wav"), 2000, 144, 0.25)?
    });
    let (mut lead, mut bass) = (json!({}), json!({}));
    for (beat, pitch) in [62, 65, 69, 67, 65, 64, 62, 57].iter().enumerate() {
        lead[format!("n{beat}")] =
            json!({"tick":beat * 960,"duration":720,"pitch":pitch,"velocity":92});
        if beat % 2 == 0 {
            bass[format!("b{beat}")] = json!({"tick":beat * 960,"duration":960,
                "pitch":if beat < 4 { 38 } else { 33 },"velocity":110});
        }
    }
    let score = json!({"tempo":[[0,120],[6,100]],"regions":{"answer":[{"beat":4},{"beat":8}]},
    "tracks":{
        "lead":{"kind":"instrument","name":"Lead","position":0,"pan":0.15},
        "bass":{"kind":"instrument","name":"Bass","position":1,"gain":0.65}
    },
    "takes":{"Bell":"bell.wav","Low":"low.wav"},
    "playlist":{
        "samplers":{"lead":{"take":"Bell","frames":4000},"bass":{"take":"Low","frames":2000}},
        "patterns":{"lead.1":{"name":"Phrase","events":lead},"bass.1":{"name":"Bass","events":bass}},
        "placements":{
            "lead.1":{"pattern":"lead.1","tick":0,"track":"lead"},
            "bass.1":{"pattern":"bass.1","tick":0,"track":"bass"}
        }
    }});
    let start = project(
        &db,
        json!({"op":"create","rate":16000,"files":files,"score":score}),
    )?;
    let mut head = start;
    let mut phrases = vec![];
    let mut first = Vec::new();
    let mut saved = vec![];
    for (i, (name, pitch)) in [("first", 64), ("second", 65)].iter().enumerate() {
        if *pitch != 64 {
            head = project(
                &db,
                json!({"op":"edit","expected":head["token"],"actor":"arranger","edits":[
                {"path":["playlist","patterns","lead.1","events","n5","pitch"],"value":pitch}]}),
            )?;
        }
        let copy = dir.join(format!("{name}.phlp"));
        let snap = save_workspace(&db, &copy, false, false)?;
        saved.push(json!({"path":copy,"token":snap["token"]}));
        let mut preview = project(
            &copy,
            json!({"op":"preview","expected":snap["token"],"region":"answer","targets":["score/mix","score/stem/lead","score/stem/bass"]}),
        )?;
        let wav = dir.join(format!("{name}.wav"));
        project(
            &copy,
            json!({"op":"render","expected":snap["token"],"out":wav}),
        )?;
        let raw = hound::WavReader::open(wav)?
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()?;
        let a = preview["start"].as_u64().unwrap() as usize;
        let b = preview["stop"].as_u64().unwrap() as usize;
        let bounded: Vec<[f32; 2]> =
            serde_json::from_value(preview["targets"]["score/mix"].clone())?;
        ensure!(raw.as_chunks::<2>().0[a..b] == bounded, "preview differs");
        if i == 0 {
            first = raw;
        } else {
            ensure!(
                first[..80000] == raw[..80000] && first[100000..] == raw[100000..] && first != raw,
                "unexpected edit extent"
            );
        }
        preview["name"] = json!(name);
        phrases.push(preview);
    }
    let mix = compare_phrases(&phrases, None, true)?;
    let bass = compare_phrases(&phrases, Some("score/stem/bass"), false)?;
    ensure!(
        bass["report"]["versions"]["second"]["difference"]["equal"] == true,
        "bass changed"
    );
    let report: Value = json!({"mix":mix["report"],"bass":bass["report"],"copies":saved});
    serde_json::to_writer_pretty(fs::File::create_new(dir.join("comparison.json"))?, &report)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
