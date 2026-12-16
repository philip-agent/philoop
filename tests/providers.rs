//! Standalone integration process. The only tools on its path are copies
//! of itself in a new temporary directory. No provider, npm or Node runs.
use anyhow::{ensure, Result};
use philoop::{
    harness::{self, Harness},
    Desk,
};
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const TEXT: &str = "Keep \"this\" literal\n$HOME & 🎼";
const RELEASE: &str = "Give me a knob for how quickly the bass fades out after I release a key.";
const RESUME: &str = "Keep my attack and lengthen the release.";

// A deterministic local client with two phrases, no network or model.
// The test driver supplies its approved path independently of stdin.
fn bass_client(request: &Value) -> Result<()> {
    let path: PathBuf = serde_json::from_slice(&fs::read("approved.json")?)?;
    let approved = harness::verify_request(&path, request)?;
    let mut desk = Desk::default();
    let opened = desk.request(&json!({"op":"open","path":path}), false)?;
    ensure!(
        opened["token"] == approved["token"] && opened["digest"] == approved["digest"],
        "Changed take"
    );
    let old = desk.preview(opened["token"].as_str().unwrap(), &json!([0, 36000]))?;
    let first = request["request"] == RELEASE;
    let mut edits = vec![
        json!({"path":["instruments","low","params","release"],"value":if first{0.3}else{0.55}}),
    ];
    if first {
        edits.push(json!({"path":["playlist","panels","low","pins"],"value":["attack","release"]}));
    }
    let changed = desk.request(
        &json!({"op":"arrange","token":opened["token"],"edits":edits}),
        false,
    )?;
    let new = desk.preview(changed["token"].as_str().unwrap(), &json!([0, 36000]))?;
    ensure!(old != new, "Expected an audible release change");
    if first {
        fs::write("heard", b"yes")?;
        std::thread::sleep(Duration::from_secs(30));
    }
    println!("Release verified");
    Ok(())
}
fn tool(name: &str) -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if name == "node" {
        assert!(args[0].ends_with("npm-cli.js"));
        assert_eq!(&args[1..3], ["install", "--prefix"]);
        assert!(args.contains(&"--no-global".into()));
        assert_eq!(args.last().unwrap(), "@google/gemini-cli@latest");
        let dir = Path::new(&args[3]).join("node_modules/@google/gemini-cli/dist");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("index.js"), "fixture")?;
        return Ok(());
    }
    let request: Value = serde_json::from_reader(std::io::stdin())?;
    if request["request"] == RELEASE || request["request"] == RESUME {
        return bass_client(&request);
    }
    let approved = env::current_dir()?.join("song.sqlite");
    harness::verify_request(&approved, &request)?;
    assert_eq!(request["request"], TEXT);
    assert_eq!(request["frames"], json!([100, 900]));
    if name == "custom" {
        assert_eq!(args, ["explicit"]);
        assert!(request.get("listening").is_none());
        return Ok(());
    }
    assert_eq!(request["listening"]["tool"], "listen");
    let host = Path::new(request["listening"]["philoop_agent"].as_str().unwrap());
    assert!(host.is_file());
    assert_eq!(host.file_stem().unwrap(), "philoop-agent");
    let server = request["listening"]["server"].as_str().unwrap();
    assert!(server.starts_with("philoop_"));
    if name == "gemini" {
        let path = env::var_os("GEMINI_CLI_SYSTEM_DEFAULTS_PATH").unwrap();
        let settings: Value = serde_json::from_slice(&fs::read(path)?)?;
        assert_eq!(
            settings["mcpServers"][server]["includeTools"],
            json!(["listen"])
        );
        assert_eq!(&args[..2], ["--model", "gemini-3.8-flash"]);
    } else {
        assert_eq!(
            &args[..5],
            [
                "exec",
                "--model",
                "gpt-6.3-astra",
                "--sandbox",
                "workspace-write"
            ]
        );
        assert!(args.iter().any(|a| a.contains("--listen")));
    }
    println!("literal request verified");
    Ok(())
}
fn wait(h: &mut Harness, d: &mut Desk) -> Result<Value> {
    let start = Instant::now();
    loop {
        if let Some(event) = h.poll(d)? {
            return Ok(event);
        }
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "fake harness timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn main() -> Result<()> {
    let me = env::current_exe()?;
    let name = me.file_stem().unwrap().to_str().unwrap();
    if matches!(name, "node" | "gemini" | "codex" | "custom") {
        return tool(name);
    }
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let bin = root.join("tools");
    let song = root.join("song");
    let app = root.join("app");
    for path in [&song, &bin, &app] {
        fs::create_dir(path)?;
    }
    let exe = |name: &str| -> PathBuf { bin.join(format!("{name}{}", env::consts::EXE_SUFFIX)) };
    let copy = |name: &str| fs::copy(&me, exe(name));
    if name != "providers" {
        // The test harness expects a sibling philoop-agent, just like the app.
        fs::copy(
            env!("CARGO_BIN_EXE_philoop-agent"),
            app.join(format!("philoop-agent{}", env::consts::EXE_SUFFIX)),
        )?;
        let driver = app.join(format!("providers{}", env::consts::EXE_SUFFIX));
        fs::copy(&me, &driver)?;
        ensure!(
            philoop_engine::helper(driver).status()?.success(),
            "provider tests failed"
        );
        return Ok(());
    }
    // This is a single-threaded test executable with no other tests in it.
    for key in [
        "PHILOOP_HOME",
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramFiles",
        "TMP",
        "TEMP",
        "TMPDIR",
    ] {
        env::set_var(key, root);
    }
    env::set_var("PATH", &bin);
    let defaults = root.join("defaults.json");
    env::set_var("GEMINI_CLI_SYSTEM_DEFAULTS_PATH", &defaults);
    copy("codex")?;
    copy("custom")?;
    let mut d = Desk::default();
    let v = d.request(
        &json!({"op":"new","playlist":false,"path":song.join("song.sqlite"),"seconds":1}),
        false,
    )?;
    // System Node and provider installations must never enter this rehearsal.
    let mut h = Harness::default().path_only();
    let scan = json!({"op":"discover_harnesses"});
    let catalog = h.handle(&mut d, &scan)?;
    assert_eq!(catalog["catalog"]["items"].as_array().unwrap().len(), 2);
    assert!(catalog["catalog"]["node"].is_null());
    assert_eq!(
        catalog["catalog"]["items"][0]["entry"],
        json!(exe("codex").canonicalize()?)
    );
    let mut request =
        json!({"op":"review","listen":true,"token":v["token"],"text":TEXT,"frames":[100,900]});
    harness::ask(&d, &request, &exe("custom"), &["explicit".into()])?;
    assert!(harness::ask(&d, &request, Path::new("custom"), &[]).is_err());
    copy("gemini")?;
    for p in h.handle(&mut d, &scan)?["catalog"]["items"]
        .as_array()
        .unwrap()
    {
        assert_eq!(
            p["entry"],
            json!(exe(p["id"].as_str().unwrap()).canonicalize()?)
        );
        request["provider"] = p["id"].clone();
        request["entry"] = p["entry"].clone();
        request["model"] = json!("other");
        assert!(h.handle(&mut d, &request).is_err());
        request["model"] = p["model"].clone();
        let mut injected = request.clone();
        injected["argv"] = json!(["unexpected"]);
        assert!(h.handle(&mut d, &injected).is_err());
        if p["id"] == "gemini" {
            fs::write(&defaults, b"unchanged")?;
            assert!(h.handle(&mut d, &request).is_err());
            assert_eq!(fs::read(&defaults)?, b"unchanged");
            fs::remove_file(&defaults)?;
        }
        let plan = h.handle(&mut d, &request)?;
        let run =
            json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true});
        h.handle(&mut d, &run)?;
        let event = wait(&mut h, &mut d)?;
        assert!(
            event["reply"]
                .as_str()
                .unwrap()
                .contains("literal request verified"),
            "{event}"
        );
        assert!(event["listening"].as_str().unwrap().contains("no mix"));
        assert!(h.handle(&mut d, &run).is_err());
        assert_eq!(
            env::var_os("GEMINI_CLI_SYSTEM_DEFAULTS_PATH").unwrap(),
            defaults
        );
    }
    let plan = h.handle(&mut d, &request)?;
    let run =
        json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true});
    d.request(
        &json!({"op":"section","name":"Verse","token":v["token"],"span":[1,900]}),
        false,
    )?;
    assert!(h.handle(&mut d, &run).is_err());
    let original = d.request(
        &json!({"op":"new","path":song.join("main.sqlite"),"playlist":true,"bars":1,"bpm":120}),
        false,
    )?;
    let v=d.request(&json!({"op":"arrange","token":original["token"],"edits":[
        {"path":["tracks","bass"],"value":{"instruments":["low"]}},
        {"path":["instruments","low"],"value":{"op":"stock","params":{"attack":0.005}}},
        {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["attack"]}},
        {"path":["playlist","patterns","riff"],"value":{"length":3840,"instrument":"low","name":"Bass","events":{"x":{"tick":0,"duration":240,"velocity":92,"pitch":38}}}},
        {"path":["playlist","placements","p"],"value":{"pattern":"riff","tick":0,"lane":2}}
    ]}),false)?;
    let player = d.request(
        &json!({"op":"fork","paired":true,"token":v["token"]}),
        false,
    )?;
    let peer = player["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["role"] == "agent")
        .unwrap();
    let approved = song.join(peer["name"].as_str().unwrap());
    fs::write(song.join("approved.json"), serde_json::to_vec(&approved)?)?;
    request["paired_agent"] = peer["identity"].clone();
    request["token"] = player["token"].clone();
    request["text"] = json!(RELEASE);
    request["track"] = json!("bass");
    request.as_object_mut().unwrap().remove("frames");
    let plan = h.handle(&mut d, &request)?;
    h.handle(&mut d,&json!({"op":"run_harness","listen":true,"token":player["token"],"id":plan["review"]["id"]}))?;
    let start = Instant::now();
    while !song.join("heard").exists() {
        if let Some(v) = h.poll(&mut d)? {
            ensure!(v["finished"] != true, "Client exited early {v}");
        }
        ensure!(
            start.elapsed() < Duration::from_secs(20),
            "Client did not save release"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    h.handle(&mut d, &json!({"op":"cancel_harness"}))?;
    wait(&mut h, &mut d)?;
    let shifted = d.request(
        &json!({"op":"arrange","token":player["token"],"edits":[
            {"path":["playlist","patterns","riff","events","x","tick"],"value":60}
        ]}),
        true,
    )?;
    let mut redirected = request.clone();
    redirected["token"] = shifted["token"].clone();
    redirected["selection"] = json!({"pattern":"riff","placement":"p","event":"x"});
    assert!(h
        .handle(&mut d, &redirected)
        .unwrap_err()
        .to_string()
        .contains("Selected music differs"));
    let kept = d.request(
        &json!({"op":"open","path":approved,"identity":peer["identity"]}),
        false,
    )?;
    assert_eq!(
        kept["score"]["instruments"]["low"]["params"]["release"],
        0.3
    );
    let hand=d.request(&json!({"op":"arrange","token":kept["token"],"edits":[{"path":["instruments","low","params","attack"],"value":0.01}]}),true)?;
    request["token"] = hand["token"].clone();
    request["text"] = json!(RESUME);
    request.as_object_mut().unwrap().remove("paired_agent");
    let plan = h.handle(&mut d, &request)?;
    h.handle(
        &mut d,
        &json!({"op":"run_harness","listen":true,"token":hand["token"],"id":plan["review"]["id"]}),
    )?;
    let event = wait(&mut h, &mut d)?;
    assert!(
        event["reply"]
            .as_str()
            .unwrap()
            .contains("Release verified"),
        "{event}"
    );
    let done = d.request(&json!({"op":"inspect"}), false)?;
    assert_eq!(
        done["score"]["instruments"]["low"]["params"],
        json!({"attack":0.01,"release":0.55})
    );
    assert_eq!(
        philoop::snapshot(&song.join("main.sqlite"), None)?["score"],
        v["score"]
    );
    fs::remove_file(exe("gemini"))?;
    copy("node")?;
    let npm = bin.join("node_modules/npm/bin/npm-cli.js");
    fs::create_dir_all(npm.parent().unwrap())?;
    fs::write(&npm, "one")?;
    let install = |cat: Value| json!({"op":"install_harness","provider":"gemini","ticket":cat["catalog"]["ticket"]});
    let tools = h.handle(&mut d, &scan)?;
    assert_eq!(tools["catalog"]["node"], json!(exe("node").canonicalize()?));
    assert_eq!(tools["catalog"]["npm"], json!(npm.canonicalize()?));
    let stale = install(tools);
    fs::write(&npm, "two")?;
    assert!(h.handle(&mut d, &stale).is_err());
    let fresh = install(h.handle(&mut d, &scan)?);
    h.handle(&mut d, &fresh)?;
    let event = wait(&mut h, &mut d)?;
    assert_eq!(event["setup_failed"], false, "{event}");
    assert_eq!(event["catalog"]["items"][1]["managed"], true);
    assert!(h.handle(&mut d, &fresh).is_err());
    println!("Synthetic providers, installation, review and literal requests passed.");
    Ok(())
}
