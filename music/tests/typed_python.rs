//! A reviewed compiler is necessary only for explicit builds.
use anyhow::{ensure, Result};
use philoop_music::{project, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::path::Path;

fn fixture(id: &str) -> Result<Value> {
    let (json, source) = match id {
        "pulse" => (
            include_str!("../../tests/fixtures/processors/pulse.json"),
            include_str!("../../tests/fixtures/processors/pulse.py"),
        ),
        "shimmer" => (
            include_str!("../../tests/fixtures/processors/shimmer.json"),
            include_str!("../../tests/fixtures/processors/shimmer.py"),
        ),
        _ => unreachable!(),
    };
    let spec: Value = serde_json::from_str(json)?;
    assert_eq!(spec["source"], source.replace("\r\n", "\n"));
    Ok(spec)
}

fn build_request(d: &Value) -> Value {
    json!({"op":"build","draft":d["draft"],"draft_digest":d["draft_digest"],"authorized_digest":d["source_digest"],"expected":d["draft"]["expected"]})
}

#[test]
fn review_without_toolchain() -> Result<()> {
    if std::env::var_os("PHILOOP_TEST_NO_TOOLCHAIN").is_none() {
        let mut cmd = philoop_engine::helper(std::env::current_exe()?);
        cmd.args(["--exact", "review_without_toolchain", "--nocapture"])
            .env("PHILOOP_TEST_NO_TOOLCHAIN", "1")
            .env("PATH", "");
        for name in [
            "PHILOOP_PYTHON_COMPILER",
            "PHILOOP_CLANG",
            "PHILOOP_FAUST",
            "PHILOOP_CMAJ",
            "PHILOOP_WASM_LD",
            "PHILOOP_RUSTC",
        ] {
            cmd.env(name, "missing");
        }
        let out = cmd.output()?;
        ensure!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return Ok(());
    }
    let d = tempfile::tempdir()?;
    let db = d.path().join("author.db");
    let head = project(&db, json!({"op":"create"}))?;
    let desc = project(&db, json!({"op":"describe"}))?;
    assert_eq!(
        desc["processor"]["languages"],
        json!(["c", "cpp", "rust", "faust", "cmajor", "python"])
    );
    for id in ["pulse", "shimmer"] {
        let proposal = project(
            &db,
            json!({"op":"draft","id":id,"expected":head["token"],"previous":null,"spec":fixture(id)?}),
        )?;
        assert_eq!(proposal["draft"]["spec"]["source"], fixture(id)?["source"]);
        let req = build_request(&proposal);
        let error = project(&db, req.clone()).unwrap_err().to_string();
        assert!(error.contains("PHILOOP_PYTHON_COMPILER"), "{error}");
        let mut changed = req.clone();
        changed["draft"]["dependencies"] = json!({"code":"# new text"});
        assert!(project(&db, changed)
            .unwrap_err()
            .to_string()
            .contains("draft changed"));
        let mut changed = req;
        changed["draft"]["id"] = json!("other");
        assert!(project(&db, changed)
            .unwrap_err()
            .to_string()
            .contains("draft changed"));
    }
    assert_eq!(
        project(&db, json!({"op":"inspect"}))?["token"],
        head["token"]
    );
    Ok(())
}

fn play_export(db: &Path, head: &Value, ids: &Value, name: &str) -> Result<Vec<f32>> {
    let out = db.with_extension(format!("{name}.wav"));
    let mut registry = Registry::default();
    for id in ids.as_array().unwrap() {
        registry.authorize(id.as_str().unwrap());
    }
    let mut s = Session::open_native(db, "artist", Stop::default())?;
    assert_eq!(s.status()["token"], head["token"]);
    s.prepare(128, Output::Manual, registry)?;
    s.command(json!({"op":"play","epoch":0}))?;
    let frames = head["frames"].as_u64().unwrap() as usize;
    let heard = s.pull(frames)?;
    let wav = project(
        db,
        json!({"op":"export","authorized":ids,"out":out,"expected":head["token"]}),
    )?;
    let samples = hound::WavReader::open(out)?
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    // The song ends on the first bar line after its last note, which ends
    // at 6700: one four-beat bar at 120 BPM. Export keeps what rings after
    // the end until it fades, and here it faded long before the end, so the
    // file holds exactly the song as heard.
    assert_eq!(head["frames"], 96000);
    assert_eq!(heard.len(), 96000);
    assert!(samples.iter().copied().map(f32::to_bits).eq(heard
        .iter()
        .flatten()
        .copied()
        .map(f32::to_bits)));
    eprintln!(
        "{name} {} stereo frames, WAV {}",
        heard.len(),
        wav["sha256"]
    );
    Ok(samples)
}

fn adopt(db: &Path, mut request: Value) -> Result<Value> {
    let preview = project(db, request.clone())?;
    request["op"] = json!("adopt");
    request["checked"] = preview["digest"].clone();
    let v = project(db, request)?;
    assert_eq!(v["digest"], preview["digest"]);
    assert_eq!(v["reversible"], true);
    Ok(v)
}

#[test]
#[ignore = "explicit approval of the trusted Philoop Python helper and reviewed synthetic fixtures"]
fn typed_instrument_and_stateful_effect() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let db = temp.path().join("song.sqlite");
    let db = db.as_path();
    let start = project(db, json!({"op":"create"}))?;
    let mut builds = vec![];
    for id in ["pulse", "shimmer"] {
        let draft = project(
            db,
            json!({"op":"draft","id":id,"previous":null,"expected":start["token"],"spec":fixture(id)?,
            "voices":if id=="pulse"{3}else{1},"params":if id=="pulse"{json!({"level":0.5})}else{json!({"mix":0.625})}}),
        )?;
        let candidate = project(db, build_request(&draft))?["candidate"].clone();
        assert_eq!(
            candidate["node"]["artifact"]["spec"],
            draft["source_digest"]
        );
        builds.push(candidate);
    }
    let ids = json!([builds[0]["node"]["identity"], builds[1]["node"]["identity"]]);
    let v = adopt(
        db,
        json!({"op":"check","expected":start["token"],"actor":"artist","candidates":builds,"authorized":ids,"edits":[
            {"path":["tracks","lead"],"value":{"instruments":["pulse"],"effects":["shimmer"]}},
            {"path":["notes","a"],"value":{"instrument":"pulse","span":[256,4096],"pitch":60,"velocity":90}},
            {"path":["notes","b"],"value":{"instrument":"pulse","span":[3500,6700],"pitch":69,"velocity":90}}
        ]}),
    )?;
    let first = play_export(db, &v, &ids, "first")?;
    let independent = project(
        db,
        json!({"op":"play_graph","expected":v["token"],"authorized":ids}),
    )?;
    assert_eq!(
        independent["project"]["nodes"]["score/voice/0/score/instrument/pulse"]["stage"]["spec"]
            ["source"],
        builds[0]["node"]["spec"]["source"]
    );
    let result = project(
        db,
        json!({"op":"preview","authorized":ids,"expected":v["token"],"start":0,"stop":v["frames"],"fresh":true,"store":temp.path().join("batch")}),
    )?;
    let samples: Vec<[f32; 2]> = serde_json::from_value(result["targets"]["score/mix"].clone())?;
    assert_eq!(samples.into_iter().flatten().collect::<Vec<_>>(), first);
    eprintln!(
        "Independent Stage preview matched all {} stereo frames",
        first.len() / 2
    );
    assert!(first[..512].iter().all(|&x| x == 0.));
    assert!(first[512..].iter().any(|x| x.abs() > 0.1));
    assert_ne!(
        first[2 * 6700],
        0.,
        "stateful insert tail should survive gate-off"
    );
    let read = |v: &Value, kind: &str, id: &str| {
        project(
            db,
            json!({"op":"source","kind":kind,"id":id,"expected":v["token"]}),
        )
    };
    let voice = read(&v, "instruments", "pulse")?;
    let effect = read(&v, "effects", "shimmer")?;
    for (i, source) in [&voice, &effect].into_iter().enumerate() {
        let node = &builds[i]["node"];
        assert_eq!(source["identity"], node["identity"]);
        assert_eq!(source["spec"], node["spec"]);
        assert_eq!(source["recipe"], node["artifact"]["recipe"]);
        assert_eq!(source["artifact_digest"], node["artifact"]["digest"]);
        assert!(source["recipe"]["compiler_lock"].is_string());
        assert!(source["recipe"]["waspy-1.0.0"].is_string());
        assert!(source.get("artifact").is_none());
    }
    let mut draft = json!({"op":"draft","id":"pulse","expected":v["token"],"previous":voice["identity"],"spec":voice["spec"],"voices":3,"params":voice["params"]});
    let stale = project(db, draft.clone())?;
    let pitched = project(
        db,
        json!({"op":"edit","actor":"musician","expected":v["token"],"edits":[{"path":["notes","a","pitch"],"value":73}]}),
    )?;
    assert!(read(&v, "instruments", "pulse").is_err());
    let changed = play_export(db, &pitched, &ids, "pitch")?;
    assert!(changed != first);
    let edited = project(
        db,
        json!({"op":"edit","actor":"musician","expected":pitched["token"],"edits":[{"path":["effects","shimmer","params","mix"],"value":0.25}]}),
    )?;
    let before = play_export(db, &edited, &ids, "control")?;
    assert!(before != changed);
    assert_eq!(
        read(&edited, "effects", "shimmer")?["identity"],
        effect["identity"]
    );
    let mut wrong = build_request(&stale);
    wrong["expected"] = edited["token"].clone();
    assert!(project(db, wrong)
        .unwrap_err()
        .to_string()
        .contains("stale source draft"));
    draft["expected"] = edited["token"].clone();
    let mut old = draft.clone();
    old["previous"] = effect["identity"].clone();
    assert!(project(db, old).is_err());
    for (bad, diagnostic) in [
        ("import numpy\n", "imports are unsupported"),
        ("def tick(:\n", "invalid syntax"),
    ] {
        let mut broken = draft.clone();
        broken["spec"]["source"] = json!(format!(
            "{bad}{}",
            voice["spec"]["source"].as_str().unwrap()
        ));
        let review = project(db, broken)?;
        let error = project(db, build_request(&review)).unwrap_err().to_string();
        ensure!(
            error.contains("processor.py:1:") && error.contains(diagnostic),
            "{error}"
        );
        assert_eq!(
            project(db, json!({"op":"inspect"}))?["token"],
            edited["token"]
        );
    }
    assert!(before == play_export(db, &edited, &ids, "after_failure")?);
    draft["spec"]["source"] = json!(voice["spec"]["source"]
        .as_str()
        .unwrap()
        .replace("phase: float = 0.0", "")
        .replace("gate * sample", "gate * shape(sample)"));
    draft["dependencies"] = json!({"curve.py":"phase: float = 0.0\n\ndef shape(x: float) -> float:\n    return 0.625 * x\n"});
    let review = project(db, draft.clone())?;
    let a = project(db, build_request(&review))?["candidate"].clone();
    let mut fx = effect["spec"].clone();
    fx["source"] = json!(fx["source"].as_str().unwrap().replace("0.125", "0.25"));
    let second = project(
        db,
        json!({"op":"draft","expected":edited["token"],"previous":effect["identity"],"spec":fx,"id":"shimmer","params":{"mix":0.25}}),
    )?;
    let b = project(db, build_request(&second))?["candidate"].clone();
    let updated = json!([a["node"]["identity"], b["node"]["identity"]]);
    assert_ne!(updated[0], ids[0]);
    assert_ne!(updated[1], ids[1]);
    let req = json!({"op":"check","expected":edited["token"],"actor":"agent","authorized":updated,"candidates":[a,b]});
    let mut tampered = req.clone();
    tampered["candidates"][0]["node"]["dependencies"]["curve.py"] = json!("changed");
    assert!(project(db, tampered).is_err());
    let next = adopt(db, req)?;
    let after = play_export(db, &next, &updated, "sources")?;
    assert!(after != before);
    let fresh = read(&next, "instruments", "pulse")?;
    assert_eq!(fresh["dependencies"], draft["dependencies"]);
    assert_eq!(fresh["source_digest"], review["source_digest"]);
    assert!(fresh["dependency_hashes"]["curve.py"].is_string());
    assert_eq!(read(&next, "effects", "shimmer")?["spec"], fx);
    let undo = project(
        db,
        json!({"op":"undo","actor":"agent","checked":edited["digest"],"expected":next["token"],"authorized":ids,"playable":true}),
    )?;
    assert_eq!(
        read(&undo, "instruments", "pulse")?["dependencies"],
        json!({})
    );
    assert!(before == play_export(db, &undo, &ids, "undo")?);
    let redo = project(
        db,
        json!({"op":"redo","actor":"agent","checked":next["digest"],"expected":undo["token"],"authorized":updated,"playable":true}),
    )?;
    assert!(after == play_export(db, &redo, &updated, "redo")?);
    let copy = temp.path().join("copy.db");
    let copied = philoop_music::save_workspace(db, &copy, false, false)?;
    assert!(after == play_export(&copy, &copied, &updated, "reopened")?);
    Ok(())
}

#[test]
#[ignore = "explicitly build reviewed typed Python containing Unicode identifiers"]
fn typed_identifiers_preserve_literal_source_and_comparison() -> Result<()> {
    let d = tempfile::tempdir()?;
    let db = d.path().join("bindings.db");
    let v = project(&db, json!({"op":"create"}))?;
    // Micro sign and Greek small mu bind the same Python variable. The
    // authored codepoint sequence and line endings still identify this take.
    let source="def tick(rate: float, level: float) -> float:\r\n    \u{b5} = 0.125\r\n    \u{3bc} = 0.25\r\n    if level != 0.5:\r\n        return \u{b5} + \u{3bc}\r\n    return 0.0\r\n";
    let spec = json!({"abi":1,"latency":0,"language":"python","kind":"instrument",
        "controls":[{"name":"level","min":0,"max":1,"default":0.25}],"source":source});
    let d = project(
        &db,
        json!({"op":"draft","expected":v["token"],"id":"binding","spec":spec,"previous":null}),
    )?;
    let mut normalized = spec.clone();
    normalized["source"] = json!(source.replace('\u{b5}', "\u{3bc}"));
    assert_ne!(
        d["source_digest"],
        project(&db, json!({"op":"digest","spec":normalized}))?["digest"]
    );
    let candidate = project(&db, build_request(&d))?["candidate"].clone();
    let approved = json!([candidate["node"]["identity"]]);
    let built = adopt(
        &db,
        json!({"op":"check","actor":"author","expected":v["token"],"candidate":candidate,
        "authorized":approved,"edits":[{"path":["tracks","test"],"value":{"instruments":["binding"]}}]}),
    )?;
    // The diagnostic should point at the second authored name even though
    // Python binds it to the same identifier as the first.
    let mut invalid = spec.clone();
    invalid["source"] = json!(
        "def tick(rate: float, \u{3bc}: float, \u{b5}: float) -> float:\r\n    return rate\r\n"
    );
    let bad = project(
        &db,
        json!({"op":"draft","expected":built["token"],"id":"binding",
        "previous":approved[0],"spec":invalid}),
    )?;
    let err = project(&db, build_request(&bad)).unwrap_err().to_string();
    ensure!(
        err.contains("processor.py:1:33: duplicate argument '\u{b5}'"),
        "{err}"
    );
    let read = project(
        &db,
        json!({"op":"source","expected":built["token"],"kind":"instruments","id":"binding"}),
    )?;
    assert_eq!(read["spec"]["source"], source);
    assert_eq!(read["source_digest"], d["source_digest"]);
    let listen = |head: &Value| {
        project(
            &db,
            json!({"op":"listen","start":0,"stop":1,"expected":head["token"],"authorized":approved}),
        )
    };
    assert_eq!(listen(&built)?["audio"], json!([[0.5, 0.5]]));
    let after = project(
        &db,
        json!({"op":"edit","expected":built["token"],"actor":"author","edits":[
            {"path":["instruments","binding","params","level"],"value":0.5}
        ]}),
    )?;
    assert_eq!(listen(&after)?["audio"], json!([[0.0, 0.0]]));
    Ok(())
}
