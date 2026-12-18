//! Cross-host starter contract. All files and audio are synthetic.
use anyhow::{ensure, Result};
use philoop_music::{project, render, starter, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn song(path: &Path, name: &str, text: &str) -> Result<Value> {
    fs::write(path.with_file_name(name), text)?;
    let mut instruments = json!({});
    for (id, voice) in [
        ("01", "Keys"),
        ("02", "Pad"),
        ("03", "Bass"),
        ("04", "Pluck"),
    ] {
        instruments[id] =
            json!({"op":"native","source":name,"params":{"voice":voice,"delay":20000}});
    }
    project(
        path,
        json!({
            "op":"create","rate":48000,"frames":96000,"files":{(name):format!("{:x}",Sha256::digest(text))},
            "score":{"tempo":[[0,108]],"instruments":instruments,"tracks":{
                "backing":{"instruments":["01"],"gain":0.9},
                "02":{"instruments":["02"],"gain":0.72,"pan":-0.12},
                "03":{"instruments":["03"],"gain":0.84},
                "04":{"instruments":["04"],"gain":0.8,"pan":0.18}
            },"notes":{}}
        }),
    )
}

fn cli(path: &Path, requests: &[Value]) -> Result<Value> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_philoop-score"));
    let scratch = path.parent().unwrap();
    cmd.arg(path)
        .env_clear()
        .env("TMP", scratch)
        .env("TEMP", scratch)
        .env("TMPDIR", scratch);
    if requests.len() > 1 {
        cmd.arg("--session");
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let mut input = child.stdin.take().unwrap();
    for request in requests {
        writeln!(input, "{request}")?;
    }
    drop(input);
    let out = child.wait_with_output()?;
    let text = std::str::from_utf8(&out.stdout)?;
    ensure!(
        out.status.success() && text.lines().count() == requests.len(),
        "{text}"
    );
    let mut result = Value::Null;
    for line in text.lines() {
        result = serde_json::from_str(line)?;
        ensure!(result.get("error").is_none(), "{result}");
    }
    Ok(result)
}

fn compare(path: &Path, v: &Value, wav: &Path) -> Result<Vec<[f32; 2]>> {
    let token = &v["token"];
    let frames = v["frames"].as_u64().unwrap();
    let read = json!({"op":"source","kind":"instruments","id":"02","expected":token});
    let source = cli(path, std::slice::from_ref(&read))?;
    assert_eq!(source, project(path, read)?);
    assert_eq!(source["params"]["voice"], "Pad");
    assert_eq!(source["builtin"], json!({"name":"starter","version":1}));
    assert_eq!(
        source["source_digest"],
        v["files"][source["source"].as_str().unwrap()]
    );
    assert_eq!(
        source["text"].as_str().unwrap().replace("\r\n", "\n"),
        starter::SOURCE.replace("\r\n", "\n")
    );

    let full = render(
        path,
        token.as_str().unwrap(),
        0,
        frames,
        Registry::default(),
    )?;
    let mut player = Session::open_native(path, "rust", Stop::default())?;
    player.prepare(128, Output::Manual, starter::registry())?;
    player.command(json!({"op":"play","epoch":0}))?;
    for block in full.chunks(4096) {
        assert_eq!(player.pull(block.len())?, block);
    }
    drop(player);
    let pull = cli(
        path,
        &[
            json!({"op":"open","expected":token,"actor":"cli"}),
            json!({"op":"prepare","output":"manual"}),
            json!({"op":"play","epoch":0}),
            json!({"op":"pull","frames":4096}),
        ],
    )?;
    assert_eq!(
        serde_json::from_value::<Vec<[f32; 2]>>(pull["audio"].clone())?,
        full[..4096]
    );
    cli(path, &[json!({"op":"render","expected":token,"out":wav})])?;
    let api = wav.with_extension("api.wav");
    project(path, json!({"op":"export","expected":token,"out":api}))?;
    assert!(fs::read(wav)? == fs::read(api)?);
    let samples = hound::WavReader::open(wav)?
        .into_samples::<f32>()
        .collect::<hound::Result<Vec<_>>>()?;
    // The file keeps the echoes that ring on after the end.
    assert!(samples.len() >= 2 * full.len());
    assert!(samples[..2 * full.len()].iter().eq(full.iter().flatten()));
    Ok(full)
}

#[test]
fn empty_then_beat_notes_with_an_idle_pad_match_play_and_export() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("song.sqlite");
    let v = song(&path, "renamed.rs", starter::SOURCE)?;
    let empty = compare(&path, &v, &d.path().join("empty.wav"))?;
    assert!(empty.iter().all(|frame| *frame == [0.; 2]));
    let notes = json!({
        "lead":{"instrument":"01","pitch":72,"span":[{"beat":0},{"beat":0.68}],"velocity":92},
        "low":{"instrument":"03","pitch":36,"span":[0,8000],"velocity":105},
        "arp":{"instrument":"04","pitch":76,"span":[{"beat":0.75},{"beat":1.21}],"velocity":73}
    });
    let edited = cli(
        &path,
        &[json!({"op":"edit","expected":v["token"],"actor":"composer",
        "edits":[{"path":["notes"],"value":notes}]})],
    )?;
    let full = compare(&path, &edited, &d.path().join("active.wav"))?;
    assert!(full[..4096].iter().any(|frame| frame[0].abs() > 0.01));
    assert!(full[60000..].iter().any(|frame| frame[0] != frame[1]));
    Ok(())
}

#[test]
fn voice_and_delay_revert_around_a_peer_note() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("song.sqlite");
    let text = starter::SOURCE.replace("\r\n", "\n").replace('\n', "\r\n");
    let draft = song(&path, "Starter.rs", &text)?;
    let source = project(
        &path,
        json!({"op":"source","expected":draft["token"],"kind":"instruments","id":"01"}),
    )?;
    assert!(source["builtin"].is_null());
    assert_eq!(source["text"], text);
    let path = d.path().join("reviewed.sqlite");
    let text = starter::SOURCE;
    let v = song(&path, "Reviewed.rs", text)?;
    let edit = project(
        &path,
        json!({"op":"edit","expected":v["token"],"actor":"designer","edits":[
            {"path":["instruments","01","params","voice"],"value":"Pluck"},
            {"path":["instruments","01","params","delay"],"value":3000}
        ]}),
    )?;
    assert_eq!(edit["reversible"], true);
    let peer = project(
        &path,
        json!({"op":"edit","expected":edit["token"],"actor":"peer","edits":[
            {"path":["notes","solo"],"value":{"instrument":"01","pitch":64,"velocity":110,"span":[0,18000]}}
        ]}),
    )?;
    let revert = |head: &Value, target: &Value| -> Result<Value> {
        let check = project(
            &path,
            json!({"op":"preview_revert","expected":head,"target":target}),
        )?;
        project(
            &path,
            json!({"op":"revert","actor":"designer","expected":head,"target":target,"checked":check["digest"]}),
        )
    };
    let undo = revert(&peer["token"], &edit["token"])?;
    assert_eq!(undo["score"]["instruments"], v["score"]["instruments"]);
    assert_eq!(undo["score"]["notes"], peer["score"]["notes"]);
    let prior = project(
        &path,
        json!({"op":"source","kind":"instruments","id":"01","expected":undo["token"],"offset":-1}),
    )?;
    assert_eq!(prior["params"]["voice"], "Pluck");
    assert_eq!(prior["text"], text);
    let redo = revert(&undo["token"], &undo["token"])?;
    assert_eq!(redo["score"], peer["score"]);
    let audio = compare(&path, &redo, &d.path().join("redo.wav"))?;
    assert_ne!(audio[3001][0], audio[3001][1]);
    Ok(())
}

#[test]
fn preparation_checks_idle_declarations_source_and_pins() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("song.sqlite");
    let v = song(&path, "Starter.rs", starter::SOURCE)?;
    let bad = project(
        &path,
        json!({"op":"edit","expected":v["token"],"actor":"test","edits":[
            {"path":["instruments","02","params","delay"],"value":1.5}
        ]}),
    )?;
    let err = render(
        &path,
        bad["token"].as_str().unwrap(),
        0,
        1,
        Registry::default(),
    )
    .unwrap_err();
    assert!(format!("{err:#}").contains("instrument 02: Starter delay"));
    fs::write(d.path().join("Starter.rs"), "changed after pin")?;
    assert!(project(
        &path,
        json!({"op":"source","kind":"instruments","id":"02","expected":bad["token"]})
    )
    .is_err());
    assert!(Session::open_native(&path, "test", Stop::default()).is_err());

    let custom = d.path().join("custom.sqlite");
    let text = format!("{}\n// unreviewed", starter::SOURCE);
    let v = song(&custom, "Starter.rs", &text)?;
    let review = project(
        &custom,
        json!({"op":"source","kind":"instruments","id":"02","expected":v["token"]}),
    )?;
    assert!(review["builtin"].is_null());
    assert_eq!(review["text"], text);
    let mut registry = Registry::default();
    registry.authorize(review["source_digest"].as_str().unwrap());
    let mut session = Session::open_native(&custom, "reader", Stop::default())?;
    let err = session.prepare(128, Output::Manual, registry).unwrap_err();
    assert!(format!("{err:#}").contains("no native processor registered"));
    Ok(())
}
