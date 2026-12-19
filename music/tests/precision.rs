use anyhow::Result;
use philoop_music::{project, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::path::Path;

const EARLY: &str = "0.000187499999999999999";

/// A clip of constant 0.5 on track l, from a synthetic take in `dir`.
fn song(dir: &Path) -> Result<Value> {
    let take = dir.join("half.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&take, spec)?;
    for _ in 0..128 {
        w.write_sample(0.5f32)?;
    }
    w.finalize()?;
    Ok(
        json!({"op":"create","rate":48000,"files":{"half.wav":philoop_engine::batch::sha(&take)?},"score":{
            "tracks":{"l":{}},
            "takes":{"half":"half.wav"},
            "clips":{"a":{"span":[0,55],"take":"half","track":"l"}},
            "tempo":[[0,120]],"regions":{"cue":[{"beat":0.0001875},12]}
        }}),
    )
}

#[test]
fn unused_region_and_tempo_are_bound_even_when_nodes_match() -> Result<()> {
    for (kind, literal, short) in [
        ("regions", EARLY, "0.0001875"),
        ("tempo", "120.00000000000000001", "120.0"),
    ] {
        let d = tempfile::tempdir()?;
        let db = d.path().join("a.sqlite");
        let mut req = song(d.path())?;
        let field = if kind == "regions" {
            "/score/regions/cue/0/beat"
        } else {
            "/score/tempo/0/1"
        };
        *req.pointer_mut(field).unwrap() = serde_json::from_str(literal)?;
        let v = project(&db, req.clone())?;
        *req.pointer_mut(field).unwrap() = serde_json::from_str(short)?;
        let other = d.path().join("b.sqlite");
        let w = project(&other, req)?;
        assert_eq!(v["project"]["nodes"], w["project"]["nodes"]);
        assert_ne!(v["digest"], w["digest"]);
        assert_ne!(v["project_sha256"], w["project_sha256"]);
        for (path, token, start) in [(&db, &v["token"], 4), (&other, &w["token"], 5)] {
            let p = project(
                path,
                json!({"op":"preview","region":"cue","expected":token}),
            )?;
            assert_eq!(p["start"], start);
        }
    }
    Ok(())
}

#[test]
fn preview_commit_history_and_play_have_the_same_onset() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.sqlite");
    let mut req = song(d.path())?;
    req["score"]["clips"]["a"]["span"][0] = json!({"beat":serde_json::from_str::<Value>(EARLY)?});
    let v = project(&db, req)?;
    let edits = json!([{"path":["clips","a","span"],"value":[{"beat":0.0001875},54]},
        {"path":["tracks","l","gain"],"value":0.5}]);
    let listen = |v: &Value, e: Value| {
        project(
            &db,
            json!({"op":"preview","expected":v["token"],"edits":e,"targets":["score/mix","score/stem/l"],"stop":128}),
        )
    };
    let proposal = listen(&v, edits.clone())?;
    let saved = project(
        &db,
        json!({"op":"edit","actor":"composer","expected":v["token"],"edits":edits}),
    )?;
    assert_eq!(proposal, listen(&saved, json!([]))?);
    assert_eq!(proposal["digest"], saved["digest"]);
    assert_eq!(proposal["targets"]["score/mix"][4], json!([0.25, 0.25]));
    assert_eq!(proposal["targets"]["score/stem/l"][4], json!([0.5, 0.5]));
    let undo = project(
        &db,
        json!({"op":"undo","actor":"composer","expected":saved["token"]}),
    )?;
    let redo = project(
        &db,
        json!({"op":"redo","actor":"composer","expected":undo["token"]}),
    )?;
    assert_eq!(redo["digest"], saved["digest"]);
    assert_eq!(
        redo["score"]["clips"]["a"]["span"][0]["beat"].to_string(),
        EARLY
    );
    let mut s = Session::open_native(&db, "player", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    let frames: Vec<[f32; 2]> = serde_json::from_value(proposal["targets"]["score/mix"].clone())?;
    assert_eq!(s.pull(128)?, frames);
    Ok(())
}
