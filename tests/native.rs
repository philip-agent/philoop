//! Exercise the two shipping executables copied out of the checkout.
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
};

fn app(root: &Path, name: &str) -> Command {
    let path = root.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let mut cmd = airlathe_core::helper(path);
    cmd.current_dir(root)
        .env("ROOMFUL_HOME", root.join("data"))
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("LOCALAPPDATA", root)
        .env("APPDATA", root)
        .env("PATH", root)
        .env_remove("ROOMFUL_PYTHON")
        .env_remove("PYTHONPATH");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("AIRLATHE_") {
            cmd.env_remove(k);
        }
    }
    cmd
}
fn package() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    for program in [
        env!("CARGO_BIN_EXE_roomful"),
        env!("CARGO_BIN_EXE_roomful-agent"),
    ] {
        fs::copy(
            program,
            dir.path().join(Path::new(program).file_name().unwrap()),
        )?;
    }
    Ok(dir)
}
struct Client(Child, BufReader<ChildStdout>);
impl Client {
    fn new(mut cmd: Command) -> Result<Self> {
        let mut p = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let stdout = BufReader::new(p.stdout.take().unwrap());
        Ok(Self(p, stdout))
    }
    fn call(&mut self, q: Value) -> Result<Value> {
        writeln!(self.0.stdin.as_mut().unwrap(), "{q}")?;
        let mut line = String::new();
        self.1.read_line(&mut line)?;
        let r: Value = serde_json::from_str(&line)?;
        ensure!(r.get("error").is_none(), "{}: {}", q["op"], r["error"]);
        Ok(r)
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}
fn desktop(root: &Path, path: &Path, ids: &[String], play: bool) -> Result<Value> {
    let mut cmd = app(root, "roomful");
    cmd.arg("--check-desktop").arg(path);
    for id in ids {
        cmd.arg("--authorize").arg(id);
    }
    if play {
        cmd.arg("--play");
    }
    let output = cmd.output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(report["silent_open"] == true, "Unexpected launch playback");
    Ok(report)
}
fn verify_mix(root: &Path, path: &Path, ids: &[String], wav: &Path) -> Result<()> {
    let report = desktop(root, path, ids, true)?;
    let mut digest = Sha256::new();
    let mut f = hound::WavReader::open(wav)?;
    assert_eq!(f.duration() as u64, report["frames"].as_u64().unwrap());
    for x in f.samples::<f32>() {
        digest.update(x?.to_le_bytes())
    }
    assert!(report["peak"].as_f64().unwrap() > 0.01);
    assert_eq!(report["pcm_sha256"], format!("{:x}", digest.finalize()));
    eprintln!("Standalone desktop on isolated PATH matched WAV: {report}");
    Ok(())
}

#[test]
fn standalone_agent_and_mcp() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let demo = desktop(root, Path::new("--demo"), &[], false)?;
    assert_eq!(demo["frames"], 1706667);
    let path = root.join("test.sqlite");
    let mut cli = Client::new(app(root, "roomful-agent"))?;
    let new = cli.call(json!({"op":"new","seconds":1,"path":path}))?;
    let edited=cli.call(json!({"op":"edit","token":new["token"],"edits":[{"path":["notes","n"],"value":{"instrument":"01","pitch":60,"velocity":80,"span":[32,24000]}}]}))?;
    let wav = root.join("test.wav");
    cli.call(json!({"op":"export","token":edited["token"],"path":wav}))?;
    verify_mix(root, &path, &[], &wav)?;
    let handoff = root.join("edit.roomful.json");
    cli.call(json!({"op":"handoff","path":handoff,"text":"Lift the second half","token":edited["token"],"frames":[0,1200]}))?;
    let task: Value = serde_json::from_slice(&fs::read(handoff)?)?;
    assert_eq!(task["frames"], json!([0, 1200]));
    let revision =
        endpin_session::project(&root.join("edit.roomful.song.json"), json!({"op":"verify"}))?;
    assert_eq!(task["project_sha256"], revision["project_sha256"]);
    let scope =
        roomful::listen::Listener::new(&path, &edited, json!([[0, 1200]]), Default::default());
    let file = root.join("scope.json");
    fs::write(&file, serde_json::to_vec(scope.scope())?)?;
    let mut cmd = app(root, "roomful-agent");
    cmd.arg("--listen").arg(root);
    let mut mcp = Client::new(cmd)?;
    mcp.call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))?;
    let call = |args: Value| json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"listen","arguments":args}});
    assert_eq!(
        mcp.call(call(json!({"stop":1201})))?["result"]["isError"],
        true
    );
    let heard = mcp.call(call(json!({})))?;
    assert_eq!(heard["result"]["content"][1]["type"], "audio");
    cli.call(json!({"op":"edit","token":edited["token"],"edits":[{"path":["notes","n","pitch"],"value":63}]}))?;
    let paired = mcp.call(call(json!({})))?;
    assert_eq!(
        heard["result"]["content"][1],
        paired["result"]["content"][1]
    );
    assert_ne!(
        paired["result"]["content"][1],
        paired["result"]["content"][2]
    );
    // A workspace switch is not an edit, even with the same path and rate.
    drop(cli);
    let mut second = Client::new(app(root, "roomful-agent"))?;
    let replacement = root.join("second.sqlite");
    second.call(json!({"op":"new","seconds":1,"path":replacement}))?;
    drop(second);
    fs::rename(&path, root.join("previous.sqlite"))?;
    fs::rename(&replacement, &path)?;
    let denial = mcp.call(call(json!({})))?;
    assert_eq!(denial["result"]["isError"], true);
    assert!(denial["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("different workspace"));
    fs::rename(&path, replacement)?;
    fs::rename(root.join("previous.sqlite"), &path)?;
    assert_eq!(
        mcp.call(call(json!({})))?["result"]["content"][2]["type"],
        "audio"
    );
    fs::remove_file(file)?;
    assert_eq!(mcp.call(call(json!({})))?["result"]["isError"], true);
    Ok(())
}

#[test]
#[ignore = "build reviewed C and Faust sources with explicit external toolchains"]
fn native_proof_standalone() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let path = root.join("test.sqlite");
    let mut cmd = app(root, "roomful-agent");
    // Supply compiler locations explicitly. Even the build has an empty
    // search path apart from the two copied binaries.
    let tc = airlathe_core::processor::Toolchain::discover();
    for (key, value) in [
        ("AIRLATHE_CLANG", tc.clang),
        ("AIRLATHE_WASM_LD", tc.wasm_ld),
        ("AIRLATHE_FAUST", tc.faust),
    ] {
        cmd.env(
            key,
            value.expect("Set trusted compiler paths for this opt-in test"),
        );
    }
    let mut cli = Client::new(cmd)?;
    let new = cli.call(json!({"op":"new","seconds":1,"path":path}))?;
    let processors = [
        (
            "rush",
            include_str!("../examples/rush.json"),
            json!({"edge":0.4}),
        ),
        (
            "bloom",
            include_str!("../examples/bloom.json"),
            json!({"drive":0.4}),
        ),
    ]
    .map(|(id, source, params)| {
        let spec: airlathe_core::processor::Spec = serde_json::from_str(source).unwrap();
        json!({"id":id,"spec":spec,"authorized_digest":spec.digest(),"params":params})
    });
    let built=cli.call(json!({"op":"change","token":new["token"],"processors":processors,"edits":[
        {"path":["tracks","lead"],"value":{"instruments":["rush"],"effects":["bloom"]}},
        {"path":["notes","hit"],"value":{"instrument":"rush","pitch":60,"velocity":95,"span":[0,24000]}}
    ]}))?;
    drop(cli);
    let ids: Vec<String> = serde_json::from_value(built["identities"].clone())?;
    assert_eq!(desktop(root, &path, &[], false)?["token"], built["token"]);
    assert!(desktop(root, &path, &[], true).is_err());
    let mut cli = Client::new(app(root, "roomful-agent"))?;
    let saved = cli.call(json!({"op":"open","path":path}))?;
    for id in &ids {
        cli.call(json!({"op":"authorize","token":saved["token"],"identity":id}))?;
    }
    let wav: PathBuf = root.join("mix.wav");
    cli.call(json!({"op":"export","token":saved["token"],"path":wav}))?;
    let heard = cli.call(json!({"op":"listen","token":saved["token"]}))?;
    assert_eq!(heard["content"][1]["mimeType"], "audio/wav");
    verify_mix(root, &path, &ids, &wav)?;
    let version = root.join("editable.json");
    cli.call(json!({"op":"publish","token":saved["token"],"path":version}))?;
    drop(cli);
    let mut fresh = Client::new(app(root, "roomful-agent"))?;
    let report = fresh.call(json!({"op":"inspect","path":version}))?;
    let copy = fresh
        .call(json!({"op":"open","path":version,"digest":report["report"]["project_sha256"]}))?;
    let checkout = Path::new(copy["workspace"].as_str().unwrap());
    assert_eq!(copy["score"], saved["score"]);
    for id in &ids {
        fresh.call(json!({"op":"authorize","token":copy["token"],"identity":id}))?;
    }
    let before = desktop(root, checkout, &ids, true)?;
    let edited=fresh.call(json!({"op":"edit","token":copy["token"],"edits":[
        {"path":["notes","hit","pitch"],"value":66},{"path":["effects","bloom","params","drive"],"value":0.75}
    ]}))?;
    let after = desktop(root, checkout, &ids, true)?;
    assert_ne!(after["pcm_sha256"], before["pcm_sha256"]);
    eprintln!("Checked-out editable revision after note and drive edits on isolated PATH: {after}");
    let previous = fresh.call(json!({"op":"inspect","token":edited["token"],"offset":-1}))?;
    fresh.call(json!({"op":"undo","token":edited["token"],"checked":previous["digest"]}))?;
    assert_eq!(
        desktop(root, checkout, &ids, true)?["pcm_sha256"],
        before["pcm_sha256"]
    );
    let bundle = root.join("bundle");
    let current = fresh.call(json!({"op":"inspect"}))?;
    fresh.call(json!({"op":"bundle","token":current["token"],"path":bundle}))?;
    assert!(bundle.join("play.json").is_file() && bundle.join("edit/revision.json").is_file());
    assert_eq!(fs::read(&wav)?, fs::read(bundle.join("mix.wav"))?);
    Ok(())
}
