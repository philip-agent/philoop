use anyhow::Result;
use philoop_music::{analyze, compare_phrases, project, Session, Stop};
use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn cold_drag_is_one_cursor_step_and_three_replayable_events() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("gesture.sqlite");
    let v = project(
        &path,
        json!({"op":"create","frames":16,"score":{"tracks":{"lead":{"gain":1}}}}),
    )?;
    let drag = |token: &Value, actor: &str, gain: f64| {
        project(
            &path,
            json!({"op":"edit","actor":actor,"gesture":"drag","expected":token,"edits":[{"path":["tracks","lead","gain"],"value":gain}]}),
        )
    };
    let mut last = v.clone();
    let mut log = vec![];
    for gain in [0.8, 0.6, 0.4] {
        last = drag(&last["token"], "artist", gain)?;
        log.push(last.clone());
    }
    let changes = project(&path, json!({"op":"changes","since":v["token"]}))?;
    assert_eq!(changes["changes"].as_array().unwrap().len(), 3);
    let undo = |v: &Value, actor: &str| {
        project(
            &path,
            json!({"op":"undo","expected":v["token"],"actor":actor}),
        )
    };
    let original = undo(&last, "artist")?;
    assert_eq!(original["score"], v["score"]);
    let restored = project(
        &path,
        json!({"op":"redo","expected":original["token"],"actor":"artist"}),
    )?;
    assert_eq!(restored["score"], last["score"]);
    let peer = drag(&restored["token"], "peer", 0.2)?;
    assert_eq!(undo(&peer, "peer")?["score"], last["score"]);
    for entry in log {
        let history = project(&path, json!({"op":"historical","expected":entry["token"]}))?;
        assert_eq!(history["score"], entry["score"]);
    }
    Ok(())
}

#[test]
fn cli_recovers_a_lost_reply_from_actor_and_gesture() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("recovery.sqlite");
    project(
        &path,
        json!({"op":"create","frames":16,"score":{"tracks":{"lead":{"gain":1}}}}),
    )?;
    let mut s = Session::open_native(&path, "person", Stop::default())?;
    let id = s.operation_id("fader");
    s.command(json!({"op":"commit","gesture":"fader","version":1,"edits":[{"path":["tracks","lead","gain"],"value":0.7}]}))?;
    let start = std::time::Instant::now();
    while s.receipt(&id)?.is_null() {
        assert!(start.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    drop(s);
    let token = project(&path, json!({"op":"token"}))?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_philoop-score"))
        .arg(&path)
        .arg("--session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    for cmd in [
        json!({"op":"open","expected":token["token"],"actor":"person"}),
        json!({"op":"operation_id","gesture":"fader"}),
        json!({"op":"receipt","gesture":"fader"}),
        json!({"op":"receipt","id":id}),
    ] {
        writeln!(input, "{cmd}")?;
    }
    drop(input);
    let out = child.wait_with_output()?;
    let replies = std::str::from_utf8(&out.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, _>>()?;
    assert_eq!(replies[1]["operation"], id);
    assert_eq!(replies[2], replies[3]);
    assert_eq!(replies[2]["token"], token["token"]);
    let help = project(&path, json!({"op":"describe"}))?;
    let cold = &help["commands"]["cold"];
    assert_eq!(
        cold.as_object().unwrap().len(),
        help["operations"].as_array().unwrap().len()
    );
    for op in help["operations"].as_array().unwrap() {
        assert!(cold[op.as_str().unwrap()]["path"].is_string(), "{op}");
    }
    assert_eq!(
        help["commands"]["--session"]["operation_id"]["required"],
        json!(["gesture"])
    );
    Ok(())
}

#[test]
fn compare_defaults_to_first_requested_stem_and_reports_channel_levels() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("compare.sqlite");
    let v = project(
        &path,
        json!({"op":"create","frames":16,"score":{"tracks":{"lead":{}}}}),
    )?;
    let mut one = project(
        &path,
        json!({"op":"preview","expected":v["token"],"targets":["score/stem/lead","score/mix"],"stop":16}),
    )?;
    one["name"] = json!("A");
    let two = json!({"name":"B","rate":48000,"start":0,"stop":16,"targets":{"score/stem/lead":one["targets"]["score/stem/lead"]}});
    let clips = [one, two];
    let comparison = compare_phrases(&clips, None, false)?;
    assert_eq!(
        comparison["report"]["versions"]["A"]["target"],
        "score/stem/lead"
    );
    assert_eq!(
        comparison["report"]["versions"]["B"]["difference"]["equal"],
        true
    );
    assert!(compare_phrases(&clips, Some("absent"), false)
        .unwrap_err()
        .to_string()
        .contains("missing target absent"));
    let levels = analyze(&json!([[0.25, -0.5], [0.25, -0.5]]), 48000)?;
    assert_eq!(levels["channel_dc"], json!([0.25, -0.5]));
    assert_eq!(levels["lr_cosine"], -1.);
    Ok(())
}
