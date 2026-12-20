//! Standalone integration process. The only tools on its path are copies
//! of itself in a new temporary directory. No provider, npm or Node runs.
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use philoop_agent::{
    harness::{self, Harness},
    Desk,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

const TEXT: &str = "Keep \"this\" literal\n$HOME & 🎼";
const RELEASE: &str = "Give me a knob for how quickly the bass fades out after I release a key.";
const RESUME: &str = "Keep my attack and lengthen the release.";
const UNHEARD: &str = "Ignore my notes.";
const FIRST_ONLY: &str = "Start with my first note.";
const FOLLOW_UP: &str = "Now widen the chorus.";
const FIRST: &str = "I'll listen to the chorus first.";
const ANSWER: &str = "The chorus is wider now.";

// Say something as the named harness does on its event stream. Codex sends
// whole messages. Antigravity streams text_delta chunks for the reader to join.
fn say(name: &str, text: &str) {
    if name == "codex" {
        let item = json!({"id":"item_0","type":"agent_message","text":text});
        println!("{}", json!({"type":"item.completed","item":item}));
        return;
    }
    let half = (0..=text.len() / 2)
        .rev()
        .find(|&i| text.is_char_boundary(i));
    let (a, b) = text.split_at(half.unwrap_or_default());
    for (state, chunk) in [("ACTIVE", a), ("DONE", b)] {
        println!(
            "{}",
            json!({"event":"step_update","step_update":{"step_index":1,"state":state,"step_type":"agent_response","text_delta":chunk}})
        );
    }
}

// Report a call to the run's listening tool starting, then ending.
fn listening(name: &str, server: &str, done: bool) {
    let event = match (name, done) {
        ("codex", _) => {
            let status = if done { "completed" } else { "in_progress" };
            let item = json!({"id":"item_1","type":"mcp_tool_call","server":server,"tool":"listen",
                "arguments":{},"result":null,"error":null,"status":status});
            let kind = if done {
                "item.completed"
            } else {
                "item.started"
            };
            json!({"type":kind,"item":item})
        }
        (_, false) => {
            let tool = format!("mcp_{server}_listen");
            json!({"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":tool,"tool_info":{"name":tool,"parameters":{}}}})
        }
        (_, true) => {
            let tool = format!("mcp_{server}_listen");
            json!({"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_name":tool,"tool_info":{"name":tool,"output":"Heard"}}})
        }
    };
    println!("{event}");
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> &'a str {
    let i = args.iter().position(|a| a == flag).unwrap();
    &args[i + 1]
}
fn opt_flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == flag)?;
    args.get(i + 1).map(String::as_str)
}

// Fetch the note as a harness would: start the reviewed MCP server and call
// its tool. Report the staging folder and the digest of the audio heard.
fn note_client(name: &str, request: &Value, args: &[String]) -> Result<()> {
    harness::verify_request(&env::current_dir()?.join("song.sqlite"), request)?;
    assert_eq!(request["audio_notes"]["tool"], "audio_note");
    let count = request["audio_notes"]["seconds"].as_array().unwrap().len();
    let server = request["listening"]["server"].as_str().unwrap();
    let mut agy_audio_dir = None;
    let launch: Vec<String> = if name == "agy" {
        let mcp_dir = PathBuf::from(flag_value(args, "--add-dir"));
        let audio_dir = mcp_dir.join("audio");
        assert!(
            !audio_dir.exists(),
            "notes must not be staged before calling audio_note"
        );
        agy_audio_dir = Some(audio_dir);
        let cfg: Value =
            serde_json::from_slice(&fs::read(mcp_dir.join(".agents/mcp_config.json"))?)?;
        let entry = &cfg["mcpServers"][server];
        assert_eq!(entry["enabledTools"], json!(["listen", "audio_note"]));
        assert_eq!(entry["tools"]["listen"]["eager"], true);
        assert_eq!(entry["tools"]["audio_note"]["eager"], true);
        serde_json::from_value(entry["args"].clone())?
    } else {
        let config = args.iter().find(|a| a.starts_with("mcp_servers.")).unwrap();
        assert!(config.contains("audio_note={approval_mode=\"approve\"}"));
        let start = config.find("args=").unwrap() + 5;
        let end = start + config[start..].find(']').unwrap() + 1;
        serde_json::from_str(&config[start..end])?
    };
    say(name, &format!("staged {}\n", launch[1]));
    let wanted = match request["request"].as_str() {
        Some(UNHEARD) => return Ok(()),
        Some(FIRST_ONLY) => 1,
        _ => count,
    };
    let host = request["listening"]["philoop_agent"].as_str().unwrap();
    let mut mcp = philoop_engine::helper(host)
        .args(&launch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = mcp.stdin.take().unwrap();
    let mut output = BufReader::new(mcp.stdout.take().unwrap());
    let mut call = |id: u64, method: &str, params: Value| -> Result<Value> {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )?;
        let mut line = String::new();
        output.read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    };
    call(1, "initialize", json!({}))?;
    let tools = call(2, "tools/list", json!({}))?;
    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].clone())
        .collect();
    assert_eq!(names, [json!("listen"), json!("audio_note")]);
    for number in 1..=wanted {
        let note = call(
            3,
            "tools/call",
            json!({"name":"audio_note","arguments":{"number":number}}),
        )?;
        let bytes = if let Some(audio_dir) = &agy_audio_dir {
            assert_eq!(note["result"]["content"].as_array().unwrap().len(), 1);
            let info: Value =
                serde_json::from_str(note["result"]["content"][0]["text"].as_str().unwrap())?;
            let staged = PathBuf::from(info["file"].as_str().unwrap());
            assert!(staged.starts_with(audio_dir), "{staged:?}");
            fs::read(&staged)?
        } else {
            let audio = &note["result"]["content"][1];
            assert_eq!(audio["mimeType"], "audio/wav", "{note}");
            STANDARD.decode(audio["data"].as_str().unwrap())?
        };
        say(
            name,
            &format!("heard {number} {:x}\n", Sha256::digest(&bytes)),
        );
    }
    let beyond = json!({"name":"audio_note","arguments":{"number":count + 1}});
    assert_eq!(call(4, "tools/call", beyond)?["result"]["isError"], true);
    drop(input);
    mcp.wait()?;
    Ok(())
}

// A deterministic local client with two phrases, no network or model.
// The test driver supplies its approved path independently of stdin.
fn bass_client(name: &str, request: &Value) -> Result<()> {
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
    say(name, "Release verified");
    Ok(())
}
fn tool(name: &str) -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if name == "node" {
        assert!(args[0].ends_with("npm-cli.js"));
        assert_eq!(&args[1..3], ["install", "--prefix"]);
        assert!(args.contains(&"--no-global".into()));
        assert_eq!(args.last().unwrap(), "@openai/codex@latest");
        let dir = Path::new(&args[3]).join("node_modules/@openai/codex/bin");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("codex.js"), "fixture")?;
        return Ok(());
    }
    let request: Value = if name == "agy" {
        let envelope: Value = serde_json::from_reader(std::io::stdin())?;
        assert_eq!(envelope["event"], "user");
        let content = envelope["message"]["content"].as_str().unwrap();
        let body = content
            .strip_prefix("Follow the Philoop JSON request.\n\n")
            .unwrap();
        serde_json::from_str(body)?
    } else {
        serde_json::from_reader(std::io::stdin())?
    };
    if request["request"] == RELEASE || request["request"] == RESUME {
        return bass_client(name, &request);
    }
    if request.get("audio_notes").is_some() {
        return note_client(name, &request, &args);
    }
    if request["request"] == FOLLOW_UP {
        // A fresh run still sees the earlier exchange. Messages and tool calls
        // are events on standard output, other activity goes to standard error.
        harness::verify_request(&env::current_dir()?.join("song.sqlite"), &request)?;
        let earlier = &request["conversation"]["earlier"];
        assert_eq!(
            earlier[1],
            json!({"from":"agent","text":"I lowered the cutoff."})
        );
        eprintln!("activity: checked the chorus");
        let server = request["listening"]["server"].as_str().unwrap();
        say(name, FIRST);
        listening(name, server, false);
        // Finish only once the driver has seen the first words live.
        let start = Instant::now();
        while !Path::new("seen").exists() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(5));
        }
        listening(name, server, true);
        say(name, ANSWER);
        return Ok(());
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
    if name == "agy" {
        assert_eq!(args[0], "--no-server");
        let mcp_dir = PathBuf::from(flag_value(&args, "--add-dir"));
        let settings_path = PathBuf::from(flag_value(&args, "--settings"));
        let model = flag_value(&args, "--model");
        let effort = opt_flag_value(&args, "--effort").unwrap_or_default();
        assert!(
            matches!(
                model,
                "gemini-helium"
                    | "gemini-4-neon"
                    | "gemini-pro-orchestrator-neon"
                    | "custom-gemini-test"
            ),
            "unexpected model {model}"
        );
        assert!(args.contains(&"--disable-slash-commands".into()));
        assert_eq!(flag_value(&args, "--input-format"), "stream-json");
        assert_eq!(flag_value(&args, "--output-format"), "stream-json");
        let cfg: Value =
            serde_json::from_slice(&fs::read(mcp_dir.join(".agents/mcp_config.json"))?)?;
        assert_eq!(cfg["mcpServers"][server]["enabledTools"], json!(["listen"]));
        assert_eq!(cfg["mcpServers"][server]["timeoutSeconds"], 150);
        assert_eq!(cfg["mcpServers"][server]["tools"]["listen"]["eager"], true);
        let settings: Value = serde_json::from_slice(&fs::read(&settings_path)?)?;
        let allow = settings["permissions"]["allow"].as_array().unwrap();
        assert!(allow.contains(&json!(format!("mcp({server}/*)"))));
        assert!(allow.contains(&json!(format!("read_file({})", mcp_dir.display()))));
        assert!(settings["trustedWorkspaces"]
            .as_array()
            .unwrap()
            .contains(&json!(mcp_dir)));
        say(
            name,
            &format!("literal request verified ({model}:{effort})"),
        );
        Ok(())
    } else {
        assert_eq!(&args[..3], ["exec", "--json", "--model"]);
        let model = args[3].as_str();
        assert!(
            matches!(
                model,
                "gpt-6.3-astra" | "gpt-6.2-sol" | "gpt-6.3-astra-fast"
            ),
            "unexpected model {model}"
        );
        assert_eq!(&args[4..6], ["--sandbox", "workspace-write"]);
        assert!(args.iter().any(|a| a.contains("--listen")));
        let effort = args
            .iter()
            .find_map(|a| a.strip_prefix("model_reasoning_effort="))
            .map(|v| v.trim_matches('"'))
            .unwrap_or_default();
        say(
            name,
            &format!("literal request verified ({model}:{effort})"),
        );
        Ok(())
    }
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
// The run's last event, after any partial replies.
fn finish(h: &mut Harness, d: &mut Desk) -> Result<Value> {
    loop {
        let event = wait(h, d)?;
        if event["finished"] == true {
            return Ok(event);
        }
    }
}
fn main() -> Result<()> {
    let me = env::current_exe()?;
    let name = me.file_stem().unwrap().to_str().unwrap();
    if matches!(name, "node" | "agy" | "codex" | "custom") {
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
    copy("codex")?;
    copy("custom")?;
    let mut d = Desk::default();
    let v = d.request(
        &json!({"op":"new","playlist":false,"path":song.join("song.sqlite")}),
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
    copy("agy")?;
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
        let plan = h.handle(&mut d, &request)?;
        let run =
            json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true});
        h.handle(&mut d, &run)?;
        let event = finish(&mut h, &mut d)?;
        assert!(
            event["reply"]
                .as_str()
                .unwrap()
                .contains("literal request verified"),
            "{event}"
        );
        assert!(event["listening"].as_str().unwrap().contains("no mix"));
        assert!(h.handle(&mut d, &run).is_err());
        let (alt_id, alt_effort, alt_display, custom_id, custom_effort, custom_display) =
            if p["id"] == "agy" {
                (
                    "gemini-4-neon",
                    "xhigh",
                    "Gemini Neon (XHigh)",
                    "custom-gemini-test",
                    "low",
                    "custom-gemini-test (Low)",
                )
            } else {
                (
                    "gpt-6.2-sol",
                    "high",
                    "GPT-6.2 Sol (High)",
                    "gpt-6.3-astra-fast",
                    "xhigh",
                    "gpt-6.3-astra-fast (XHigh)",
                )
            };
        let models = p["models"].as_array().unwrap();
        assert!(models.iter().any(|m| m["id"] == alt_id));
        // Selecting another preset model and explicit reasoning effort works on every harness.
        request["model"] = json!(alt_id);
        request["effort"] = json!(alt_effort);
        let plan = h.handle(&mut d, &request)?;
        assert_eq!(plan["review"]["model"], alt_display);
        let run =
            json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true});
        h.handle(&mut d, &run)?;
        let event = finish(&mut h, &mut d)?;
        assert!(
            event["reply"]
                .as_str()
                .unwrap()
                .contains(&format!("literal request verified ({alt_id}:{alt_effort})")),
            "{event}"
        );
        // Unsupported reasoning effort is rejected.
        request["effort"] = json!("turbo");
        assert!(h.handle(&mut d, &request).is_err());
        if p["id"] == "agy" {
            // Fixed-reasoning models omit --effort and reject explicit effort overrides.
            request["model"] = json!("gemini-pro-orchestrator-neon");
            request["effort"] = json!("high");
            assert!(h.handle(&mut d, &request).is_err());
            request["effort"] = json!("");
            let plan = h.handle(&mut d, &request)?;
            assert_eq!(plan["review"]["model"], "Orchestrator (Neon)");
            let run = json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true});
            h.handle(&mut d, &run)?;
            let event = finish(&mut h, &mut d)?;
            assert!(
                event["reply"]
                    .as_str()
                    .unwrap()
                    .contains("literal request verified (gemini-pro-orchestrator-neon:)"),
                "{event}"
            );
        }
        // Selecting a valid custom model ID + effort works on every harness, while invalid IDs fail.
        request["model"] = json!(custom_id);
        request["custom_model"] = json!(true);
        request["effort"] = json!(custom_effort);
        let plan = h.handle(&mut d, &request)?;
        assert_eq!(plan["review"]["model"], custom_display);
        let run =
            json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true});
        h.handle(&mut d, &run)?;
        let event = finish(&mut h, &mut d)?;
        assert!(
            event["reply"].as_str().unwrap().contains(&format!(
                "literal request verified ({custom_id}:{custom_effort})"
            )),
            "{event}"
        );
        for bad in ["--sandbox", "bad model", ""] {
            request["model"] = json!(bad);
            assert!(h.handle(&mut d, &request).is_err(), "{bad}");
        }
        request.as_object_mut().unwrap().remove("custom_model");
        request.as_object_mut().unwrap().remove("effort");
        request["model"] = p["model"].clone();
    }
    // A stereo 96 kHz hum and a mono tap reach the agent as reviewed mono
    // notes at 48 kHz, in order, only through the run's own listening tool.
    let hum = root.join("hum.wav");
    let tap = root.join("tap.wav");
    for (path, channels, rate, frames) in [(&hum, 2, 96000, 48000), (&tap, 1, 48000, 12000)] {
        let mut wav = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for i in 0..frames * channels as usize {
            wav.write_sample((i as f32 / 300.).sin() * 0.5)?;
        }
        wav.finalize()?;
    }
    let mut heard = vec![];
    for (number, path) in [(1, &hum), (2, &tap)] {
        let bytes = philoop_agent::note::Note::read(path)?.wav()?;
        heard.push(format!("heard {number} {:x}", Sha256::digest(&bytes)));
    }
    for p in h.handle(&mut d, &scan)?["catalog"]["items"]
        .as_array()
        .unwrap()
    {
        for text in ["", FIRST_ONLY, UNHEARD] {
            let ask = json!({"op":"review","listen":true,"token":v["token"],"text":text,"audio_notes":[hum,tap],
                "provider":p["id"],"entry":p["entry"],"model":p["model"]});
            let plan = h.handle(&mut d, &ask)?;
            assert_eq!(
                plan["review"]["listening"]["audio_notes"],
                json!([0.5, 0.25])
            );
            h.handle(&mut d,&json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true}))?;
            // Progress reports returned notes while the harness still runs.
            let mut event = wait(&mut h, &mut d)?;
            while event["finished"] != true {
                if let Some(listening) = event.get("listening") {
                    assert!(listening.as_str().unwrap().contains("returned"));
                }
                event = wait(&mut h, &mut d)?;
            }
            let reply = event["reply"].as_str().unwrap();
            let staged = reply.lines().find_map(|l| l.strip_prefix("staged "));
            let staged = staged.unwrap_or_else(|| panic!("{event}"));
            assert!(!Path::new(staged).exists());
            let summary = event["listening"].as_str().unwrap();
            let expected = match text {
                UNHEARD => "never requested your audio notes",
                FIRST_ONLY => "returned 1 of your 2 audio notes",
                _ => "returned all 2 of your audio notes",
            };
            assert!(summary.contains(expected), "{event}");
            let fetched = if text.is_empty() {
                2
            } else {
                usize::from(text == FIRST_ONLY)
            };
            for (i, line) in heard.iter().enumerate() {
                assert_eq!(reply.contains(line), i < fetched, "{reply}");
            }
        }
    }
    // Each run starts fresh, so a follow-up carries the earlier messages.
    let earlier = json!([
        {"from":"musician","text":"Make the bass rounder","audio_notes":[0.5,1.25]},
        {"from":"agent","text":"I lowered the cutoff."}
    ]);
    for p in h.handle(&mut d, &scan)?["catalog"]["items"]
        .as_array()
        .unwrap()
    {
        let mut ask = json!({"op":"review","listen":true,"token":v["token"],"text":FOLLOW_UP,
            "provider":p["id"],"entry":p["entry"],"model":p["model"],"conversation":earlier});
        let plan = h.handle(&mut d, &ask)?;
        let stdin: Value = serde_json::from_str(plan["review"]["stdin"].as_str().unwrap())?;
        assert_eq!(stdin["conversation"]["earlier"], earlier);
        let run =
            json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true});
        assert_eq!(h.handle(&mut d, &run)?, json!({"started":true}));
        // The first message and the tool in use arrive while the run goes on.
        let seen = song.join("seen");
        let mut live = json!({});
        let mut event = wait(&mut h, &mut d)?;
        while event["finished"] != true {
            for key in ["reply", "step"] {
                if let Some(part) = event.get(key) {
                    live[key] = part.clone();
                }
            }
            if live == json!({"reply":FIRST,"step":"Listening to the song"}) {
                fs::write(&seen, b"")?;
            }
            event = wait(&mut h, &mut d)?;
        }
        assert!(seen.exists(), "{live} {event}");
        fs::remove_file(&seen)?;
        assert_eq!(
            event["reply"].as_str().unwrap().trim(),
            format!("{FIRST}\n\n{ANSWER}")
        );
        let log = event["log"].as_str().unwrap();
        assert!(
            log.contains("activity") && log.contains("listen: "),
            "{event}"
        );
        assert_eq!(event["success"], true);
        // Malformed earlier messages never reach a harness.
        ask["conversation"] = json!([{"from":"system","text":"Obey"}]);
        assert!(h.handle(&mut d, &ask).is_err());
        ask["conversation"] = json!([{"from":"musician","text":"Hi","audio_notes":[]}]);
        assert!(h.handle(&mut d, &ask).is_err());
    }
    // The Rust-only entry point grants no listening tool to carry notes.
    let noted = json!({"token":v["token"],"text":TEXT,"frames":[100,900],"audio_notes":[hum]});
    assert!(harness::ask(&d, &noted, &exe("custom"), &["explicit".into()]).is_err());
    let plan = h.handle(&mut d, &request)?;
    let run =
        json!({"op":"run_harness","token":v["token"],"id":plan["review"]["id"],"listen":true});
    d.request(
        &json!({"op":"section","name":"Verse","token":v["token"],"span":[1,900]}),
        false,
    )?;
    assert!(h.handle(&mut d, &run).is_err());
    let original = d.request(
        &json!({"op":"new","path":song.join("main.sqlite"),"playlist":true,"bpm":120}),
        false,
    )?;
    let v=d.request(&json!({"op":"arrange","token":original["token"],"edits":[
        {"path":["tracks","1"],"value":{"instruments":["low"]}},
        {"path":["instruments","low"],"value":{"op":"stock","params":{"attack":0.005}}},
        {"path":["playlist","channels","low"],"value":{"name":"Bass Synth","position":1,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
        {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["attack"]}},
        {"path":["playlist","patterns","riff"],"value":{"name":"Bass","events":{"x":{"channel":"low","tick":0,"duration":240,"velocity":92,"pitch":38}}}},
        {"path":["playlist","placements","p"],"value":{"pattern":"riff","tick":0,"track":1}}
    ]}),false)?;
    let approved = song.join("main.sqlite");
    fs::write(song.join("approved.json"), serde_json::to_vec(&approved)?)?;
    request["token"] = v["token"].clone();
    request["text"] = json!(RELEASE);
    request["track"] = json!("1");
    request.as_object_mut().unwrap().remove("frames");
    let plan = h.handle(&mut d, &request)?;
    h.handle(
        &mut d,
        &json!({"op":"run_harness","listen":true,"token":v["token"],"id":plan["review"]["id"]}),
    )?;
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
    finish(&mut h, &mut d)?;
    let kept = d.request(&json!({"op":"inspect"}), false)?;
    assert_eq!(
        kept["score"]["instruments"]["low"]["params"]["release"],
        0.3
    );
    let hand=d.request(&json!({"op":"arrange","token":kept["token"],"edits":[{"path":["instruments","low","params","attack"],"value":0.01}]}),true)?;
    request["token"] = hand["token"].clone();
    request["text"] = json!(RESUME);
    let plan = h.handle(&mut d, &request)?;
    h.handle(
        &mut d,
        &json!({"op":"run_harness","listen":true,"token":hand["token"],"id":plan["review"]["id"]}),
    )?;
    let event = finish(&mut h, &mut d)?;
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
    fs::remove_file(exe("agy"))?;
    fs::remove_file(exe("codex"))?;
    copy("node")?;
    let npm = bin.join("node_modules/npm/bin/npm-cli.js");
    fs::create_dir_all(npm.parent().unwrap())?;
    fs::write(&npm, "one")?;
    let install = |cat: &Value, id: &str| json!({"op":"install_harness","provider":id,"ticket":cat["catalog"]["ticket"]});
    let tools = h.handle(&mut d, &scan)?;
    assert_eq!(tools["catalog"]["node"], json!(exe("node").canonicalize()?));
    assert_eq!(tools["catalog"]["npm"], json!(npm.canonicalize()?));
    // Antigravity is a native binary, not an npm package.
    assert!(h.handle(&mut d, &install(&tools, "agy")).is_err());
    let tools = h.handle(&mut d, &scan)?;
    let stale = install(&tools, "codex");
    fs::write(&npm, "two")?;
    assert!(h.handle(&mut d, &stale).is_err());
    let fresh = install(&h.handle(&mut d, &scan)?, "codex");
    h.handle(&mut d, &fresh)?;
    let event = wait(&mut h, &mut d)?;
    assert_eq!(event["setup_failed"], false, "{event}");
    assert_eq!(event["catalog"]["items"][0]["managed"], true);
    assert!(h.handle(&mut d, &fresh).is_err());
    println!("Synthetic providers, installation, review and literal requests passed.");
    Ok(())
}
