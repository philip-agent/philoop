use anyhow::Result;
use philoop_music::{diff, project, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::fs;

const EARLY: &str = "0.000187499999999999999";

fn song() -> Value {
    json!({"op":"create","rate":48000,"frames":128,"score":{
        "tracks":{"l":{"instruments":["tone"]}},
        "instruments":{"tone":{"op":"stock","params":{"wave":"square","attack":0,"release":0,"gain":0.5}}},
        "notes":{"a":{"span":[0,55],"instrument":"tone","velocity":127,"pitch":69}},
        "tempo":[[0,120]],"regions":{"cue":[{"beat":0.0001875},12]}
    }})
}

#[test]
fn unused_region_and_tempo_are_bound_even_when_nodes_match() -> Result<()> {
    for (kind, literal, short) in [
        ("regions", EARLY, "0.0001875"),
        ("tempo", "120.00000000000000001", "120.0"),
    ] {
        let d = tempfile::tempdir()?;
        let db = d.path().join("a.sqlite");
        let seal = d.path().join("sealed.json");
        let mut req = song();
        let field = if kind == "regions" {
            "/score/regions/cue/0/beat"
        } else {
            "/score/tempo/0/1"
        };
        *req.pointer_mut(field).unwrap() = serde_json::from_str(literal)?;
        let v = project(&db, req.clone())?;
        let a = project(
            &db,
            json!({"op":"publish","out":seal,"expected":v["token"]}),
        )?;
        let original = fs::read_to_string(&seal)?;
        assert!(original.contains(literal));
        let changed = d.path().join("changed.json");
        fs::write(&changed, original.replace(literal, short))?;
        assert!(project(&changed, json!({"op":"verify","expected":a["id"]})).is_err());
        assert!(project(
            &changed,
            json!({"op":"preview","expected":a["id"],"region":"cue"})
        )
        .is_err());
        *req.pointer_mut(field).unwrap() = serde_json::from_str(short)?;
        let other = d.path().join("b.sqlite");
        let w = project(&other, req)?;
        let ordinary = d.path().join("other.json");
        let b = project(
            &other,
            json!({"op":"publish","out":ordinary,"expected":w["token"]}),
        )?;
        let mut ordinary_graph: Value = serde_json::from_slice(&fs::read(&ordinary)?)?;
        assert_eq!(
            ordinary_graph["metadata"]["philoop"]["format"],
            "philoop.revision/1"
        );
        *ordinary_graph["metadata"]["arrangement"]
            .pointer_mut(field)
            .unwrap() = serde_json::from_str(literal)?;
        fs::write(&changed, ordinary_graph.to_string())?;
        assert!(project(&changed, json!({"op":"verify","expected":b["id"]})).is_err());
        assert_eq!(a["project"]["nodes"], b["project"]["nodes"]);
        assert_ne!(a["id"], b["id"]);
        assert_ne!(v["digest"], w["digest"]);
        assert_ne!(v["project_sha256"], w["project_sha256"]);
        let difference = diff(&a, &b);
        assert_eq!(difference["score"], json!([kind]));
        if kind == "regions" {
            assert_eq!(difference["regions"], json!(["cue"]));
        }
        for (path, id, start) in [(&seal, &a["id"], 4), (&ordinary, &b["id"], 5)] {
            let p = project(path, json!({"op":"preview","region":"cue","expected":id}))?;
            assert_eq!(p["start"], start);
        }
    }
    Ok(())
}

#[test]
fn preview_commit_history_and_play_have_the_same_onset() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("song.sqlite");
    let mut req = song();
    req["score"]["notes"]["a"]["span"][0] = json!({"beat":serde_json::from_str::<Value>(EARLY)?});
    let v = project(&db, req)?;
    let edits = json!([{"path":["notes","a","span"],"value":[{"beat":0.0001875},54]},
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
        redo["score"]["notes"]["a"]["span"][0]["beat"].to_string(),
        EARLY
    );
    let mut s = Session::open_native(&db, "player", Stop::default())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play","epoch":0}))?;
    let frames: Vec<[f32; 2]> = serde_json::from_value(proposal["targets"]["score/mix"].clone())?;
    assert_eq!(s.pull(128)?, frames);
    Ok(())
}
