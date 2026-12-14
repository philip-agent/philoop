//! Does the answer sit better one semitone higher? Save both decisions.
use anyhow::{ensure, Context, Result};
use endpin_session::{compare_phrases, export_session, open_session, project};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

fn main() -> Result<()> {
    let dir = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .context("supply a new output directory")?,
    );
    fs::create_dir(&dir)?;
    let db = dir.join("song.sqlite");
    let mut score = json!({"tempo":[[0,120],[6,100]],"regions":{"answer":[{"beat":4},{"beat":8}]},
        "tracks":{"lead":{"instruments":["bell"],"pan":0.15},"bass":{"instruments":["low"],"gain":0.65}},
        "instruments":{"bell":{"op":"stock","params":{"release":0.18}},"low":{"op":"stock","params":{"wave":"triangle","gain":0.12}}},
        "notes":{}});
    for (beat, pitch) in [62, 65, 69, 67, 65, 64, 62, 57].iter().enumerate() {
        score["notes"][format!("n{beat}")] = json!({"instrument":"bell","pitch":pitch,"velocity":92,
            "span":[{"beat":beat},{"beat":format!("{}/4",beat*4+3)}]});
        if beat % 2 == 0 {
            score["notes"][format!("b{beat}")] = json!({"instrument":"low","pitch":if beat<4{38}else{33},"velocity":110,
                "span":[{"beat":beat},{"beat":beat+1}]});
        }
    }
    let start = project(
        &db,
        json!({"op":"create","rate":16000,"frames":72000,"score":score}),
    )?;
    let mut items = vec![];
    let mut head = start;
    for (name, pitch) in [("first", 64), ("second", 65)] {
        if pitch != 64 {
            head = project(
                &db,
                json!({"op":"edit","expected":head["token"],"actor":"arranger","edits":[
                {"path":["notes","n5","pitch"],"value":pitch}]}),
            )?;
        }
        let rev = dir.join(format!("{name}.json"));
        let v = project(
            &db,
            json!({"op":"publish","expected":head["token"],"out":rev,
            "decision":{"listen":"answer","pitch":pitch,"question":"Does the repeated F work better than E?"}}),
        )?;
        items.push(json!({"path":rev,"id":v["id"]}));
    }
    let out = dir.join("handoff");
    export_session(&items, &out)?;
    let saved = open_session(&out)?;
    let mut phrases = vec![];
    let mut first = Vec::new();
    for (i, name) in ["first", "second"].iter().enumerate() {
        let path = out.join(format!("{name}.json"));
        let id = &saved[i]["id"];
        let mut preview = project(
            &path,
            json!({"op":"preview","expected":id,"region":"answer","targets":["score/mix","score/stem/lead","score/stem/bass"]}),
        )?;
        let wav = dir.join(format!("{name}.wav"));
        project(&path, json!({"op":"render","expected":id,"out":wav}))?;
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
    let report: Value = json!({"mix":mix["report"],"bass":bass["report"],"versions":items});
    serde_json::to_writer_pretty(fs::File::create_new(dir.join("comparison.json"))?, &report)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
