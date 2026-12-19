//! Exercise the two shipping executables copied out of the checkout.
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::RwLock,
};

// A fork can briefly inherit another test's writable copy of an executable.
// Linux then rejects that test's exec with ETXTBSY. Keep copies and launches
// apart, releasing the lock before waiting for either child.
static EXECUTABLES: RwLock<()> = RwLock::new(());

fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    let _launch = EXECUTABLES.read().unwrap();
    cmd.spawn()
}

// The shipped layout: the desktop alone, with its helpers in their own folder.
fn program(package: &Path, name: &str) -> PathBuf {
    #[cfg(target_os = "macos")]
    let folder = package.join(if name == "philoop" {
        "Contents/MacOS"
    } else {
        "Contents/Helpers"
    });
    #[cfg(not(target_os = "macos"))]
    let folder = if name == "philoop" {
        package.to_owned()
    } else {
        package.join("bin")
    };
    folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}
fn app(root: &Path, name: &str) -> Command {
    let mut cmd = philoop_engine::helper(program(root, name));
    cmd.current_dir(root)
        .env("PHILOOP_HOME", root.join("data"))
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("LOCALAPPDATA", root)
        .env("APPDATA", root)
        .env("PATH", root);
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("PHILOOP_") && k != "PHILOOP_HOME" {
            cmd.env_remove(k);
        }
    }
    cmd
}
fn package() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let _copy = EXECUTABLES.write().unwrap();
    for (name, built) in [
        ("philoop", env!("CARGO_BIN_EXE_philoop")),
        ("philoop-agent", env!("CARGO_BIN_EXE_philoop-agent")),
    ] {
        let source = std::env::var_os("PHILOOP_PACKAGE")
            .map_or_else(|| PathBuf::from(built), |p| program(Path::new(&p), name));
        let dest = program(dir.path(), name);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(source, dest)?;
    }
    Ok(dir)
}
struct Client(Child, BufReader<ChildStdout>);
impl Client {
    fn new(mut cmd: Command) -> Result<Self> {
        let mut p = spawn(cmd.stdin(Stdio::piped()).stdout(Stdio::piped()))?;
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
    run_desktop(root, path, ids, play, None)
}
fn run_desktop(
    root: &Path,
    path: &Path,
    ids: &[String],
    play: bool,
    repeat: Option<[u64; 2]>,
) -> Result<Value> {
    let mut cmd = app(root, "philoop");
    cmd.arg("--check-desktop").arg(path);
    if let Some([a, b]) = repeat {
        cmd.arg("--loop").arg(a.to_string()).arg(b.to_string());
    }
    for id in ids {
        cmd.arg("--authorize").arg(id);
    }
    if play {
        cmd.arg("--play");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = spawn(&mut cmd)?.wait_with_output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(report["silent_open"] == true, "Unexpected launch playback");
    if play {
        ensure!(report["silent_stop"] == true, "Unexpected audio after Stop");
    }
    Ok(report)
}
/// The packaged desktop's After Hours as Windows x64 plays it, sample for
/// sample. Update it only with a reviewed change to After Hours or its
/// voices.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const AFTER_HOURS_SHA256: &str = "bb5ac7f2bb28162635b7a89db1e7d23141ac441bd23d7e23eb2828935de28ccc";

fn verify_mix(root: &Path, path: &Path, ids: &[String], wav: &Path) -> Result<()> {
    let report = desktop(root, path, ids, true)?;
    let mut digest = Sha256::new();
    let mut f = hound::WavReader::open(wav)?;
    // The desktop plays the song. The export also keeps the tail after it.
    let frames = report["frames"].as_u64().unwrap();
    assert!(f.duration() as u64 >= frames);
    for x in f.samples::<f32>().take(2 * frames as usize) {
        digest.update(x?.to_le_bytes())
    }
    assert!(report["peak"].as_f64().unwrap() > 0.01);
    assert_eq!(report["pcm_sha256"], format!("{:x}", digest.finalize()));
    // Loop a window over the 24,000-frame release. The first pass matches
    // the export, which a new oscillator/filter at the left edge cannot.
    // Repeat keeps the release and echoes ringing into the second pass,
    // exactly as the agent's monitor hears the same loop.
    let window = run_desktop(root, path, ids, true, Some([23936, 24448]))?;
    assert_eq!(window["captured_frames"], 1024);
    let mut reader = hound::WavReader::open(wav)?;
    reader.seek(23936)?;
    let passage = reader
        .samples::<f32>()
        .take(512 * 2)
        .collect::<Result<Vec<_>, _>>()?;
    let mut cli = Client::new(app(root, "philoop-agent"))?;
    let token = cli.call(json!({"op":"open","path":path}))?["token"].clone();
    for id in ids {
        cli.call(json!({"op":"authorize","token":token,"identity":id}))?;
    }
    cli.call(json!({"op":"start_monitor","token":token,"visits":[[23936,24448]],"repeat":true}))?;
    let mut heard = vec![];
    while heard.len() < 2048 {
        let pulled = cli.call(json!({"op":"pull","frames":512,"token":token}))?;
        let audio: Vec<[f32; 2]> = serde_json::from_value(pulled["audio"].clone())?;
        heard.extend(audio.into_iter().flatten());
    }
    cli.call(json!({"op":"stop_monitor","token":token}))?;
    assert_eq!(heard[..1024], passage);
    assert_ne!(heard[1024..], passage);
    let mut loop_digest = Sha256::new();
    for x in &heard {
        loop_digest.update(x.to_le_bytes());
    }
    assert_eq!(
        window["pcm_sha256"],
        format!("{:x}", loop_digest.finalize())
    );
    eprintln!("Standalone desktop on isolated PATH matched WAV: {report}");
    Ok(())
}

fn verify_listen(heard: &Value, token: &Value, wav: &Path) -> Result<()> {
    let meta: Value = serde_json::from_str(heard["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(meta["token"], *token);
    let audio = heard["content"].as_array().unwrap().last().unwrap();
    assert_eq!(audio["mimeType"], "audio/wav");
    let mut clip = hound::WavReader::new(std::io::Cursor::new(
        STANDARD.decode(audio["data"].as_str().unwrap())?,
    ))?;
    let mut export = hound::WavReader::open(wav)?;
    assert_eq!(clip.spec().sample_rate, export.spec().sample_rate);
    // The first window covers up to 15 seconds of the song and its tail.
    let shared = clip.duration().min(export.duration()) as usize;
    assert!(shared as u32 >= export.duration().min(15 * clip.spec().sample_rate));
    assert!(clip
        .samples::<i16>()
        .take(2 * shared)
        .map(Result::unwrap)
        .eq(export
            .samples::<f32>()
            .take(2 * shared)
            .map(|v| (v.unwrap() * 32768.).round() as i16)));
    Ok(())
}

#[test]
fn direct_listening_starts_with_the_first_successful_excerpt() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let mut agent = Client::new(app(root, "philoop-agent"))?;
    let new = agent.call(json!({"op":"new","playlist":false,"path":root.join("song.sqlite")}))?;
    let listen = |v: &Value| {
        json!({"op":"listen","token":v["token"],
        "arguments":{"windows":[{"note":"tomorrow","after":128}]}})
    };
    let missing = agent.call(listen(&new))?;
    assert_eq!(missing["content"].as_array().unwrap().len(), 1);
    let info: Value = serde_json::from_str(missing["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(info["missing"], true);
    let edited = agent.call(json!({"op":"edit","token":new["token"],"edits":[
        {"path":["notes","tomorrow"],"value":{"instrument":"01","pitch":63,"span":[0,22000],"velocity":94}}
    ]}))?;
    assert!(agent.call(listen(&new)).is_err());
    let verified = agent.call(json!({"op":"inspect"}))?;
    assert_eq!(verified["token"], edited["token"]);
    let first = agent.call(listen(&verified))?;
    assert_eq!(first["content"][1]["type"], "audio");
    assert_eq!(agent.call(listen(&verified))?, first);
    Ok(())
}

#[test]
fn desktop_finds_helpers_in_their_own_folder() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    {
        // Stand-ins mark the helpers this check never starts.
        let _copy = EXECUTABLES.write().unwrap();
        for name in [
            "philoop-output",
            "philoop-python",
            "philoop-render",
            "philoop-score",
        ] {
            fs::write(program(root, name), b"")?;
        }
    }
    let helpers = || -> Result<Value> {
        Ok(desktop(root, Path::new("--demo"), &[], false)?["helpers"].clone())
    };
    let mut expected = json!({"philoop-agent":true,"philoop-output":true,"philoop-python":true,"philoop-render":true,"philoop-score":true});
    assert_eq!(helpers()?, expected);
    // A copy beside the desktop never stands in for a missing helper.
    let render = program(root, "philoop-render");
    let beside = program(root, "philoop").with_file_name(render.file_name().unwrap());
    fs::rename(&render, beside)?;
    expected["philoop-render"] = json!(false);
    assert_eq!(helpers()?, expected);
    Ok(())
}

#[test]
fn standalone_agent_and_mcp() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let demo = desktop(root, Path::new("--demo"), &[], true)?;
    assert!(demo["peak"].as_f64().unwrap() > 0.1);
    // After Hours: eight bars at 120 BPM.
    assert_eq!(demo["frames"], 768000);
    // Frozen stereo f32 data from the Windows x64 build of After Hours in
    // FL Studio's model, Master wrapping the inserts.
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    assert_eq!(demo["pcm_sha256"], AFTER_HOURS_SHA256);
    let path = root.join("test.sqlite");
    let mut cli = Client::new(app(root, "philoop-agent"))?;
    // A Playlist song with Glass Keys as instrument 01 on Master and a note
    // an agent wrote for it.
    let new = cli.call(json!({"op":"new","bpm":108,"path":path}))?;
    let keys = cli.call(json!({"op":"add_channel","token":new["token"],"kind":"instrument","voice":"Glass Keys","id":"01"}))?;
    let edited=cli.call(json!({"op":"edit","token":keys["token"],"edits":[{"path":["notes","n"],"value":{"instrument":"01","pitch":60,"velocity":80,"span":[32,24000]}}]}))?;
    let request = json!({"op":"source","token":edited["token"],"kind":"instruments","id":"01"});
    let from_room = cli.call(request)?;
    let from_score = philoop_music::project(
        &path,
        json!({"op":"source","expected":edited["token"],"kind":"instruments","id":"01"}),
    )?;
    assert_eq!(from_score["builtin"], json!({"name":"starter","version":1}));
    assert_eq!(from_score["text"], philoop::starter::SOURCE);
    assert_eq!(from_room["sources"][0]["node"]["text"], from_score["text"]);
    let source = root.join(from_score["source"].as_str().unwrap());
    assert_eq!(philoop::hash(&source)?, from_score["source_digest"]);
    let wav = root.join("test.wav");
    cli.call(json!({"op":"export","token":edited["token"],"path":wav}))?;
    verify_mix(root, &path, &[], &wav)?;
    // A fresh render of the song and its tail matches the whole export.
    let exported = u64::from(hound::WavReader::open(&wav)?.duration());
    assert!(exported > edited["frames"].as_u64().unwrap());
    let standalone = philoop_music::render(
        &path,
        edited["token"].as_str().unwrap(),
        0,
        exported,
        Default::default(),
    )?;
    assert!(standalone
        .into_iter()
        .flatten()
        .eq(hound::WavReader::open(&wav)?
            .samples::<f32>()
            .map(Result::unwrap)));
    fs::write(&source, format!("{}\n// edited", philoop::starter::SOURCE))?;
    assert!(desktop(root, &path, &[], false).is_err());
    assert!(cli.call(json!({"op":"inspect"})).is_err());
    fs::write(&source, philoop::starter::SOURCE)?;
    assert_eq!(cli.call(json!({"op":"inspect"}))?["token"], edited["token"]);
    let handoff = root.join("edit.philoop.json");
    cli.call(json!({"op":"handoff","path":handoff,"text":"Lift the second half","token":edited["token"],"frames":[0,1200]}))?;
    let task: Value = serde_json::from_slice(&fs::read(handoff)?)?;
    let approved = root.join("edit.philoop.song.json");
    philoop::harness::verify_request(&approved, &task)?;
    assert!(philoop::harness::verify_request(&path, &task).is_err());
    assert_eq!(task["frames"], json!([0, 1200]));
    let revision =
        philoop_music::project(&root.join("edit.philoop.song.json"), json!({"op":"verify"}))?;
    assert_eq!(task["project_sha256"], revision["project_sha256"]);
    // Notes recorded elsewhere can carry the whole request. Each is saved as
    // a checked WAV beside the request, in order, never into the song.
    let hum = root.join("hum.wav");
    let tap = root.join("tap.wav");
    for (path, frames) in [(&hum, 22050), (&tap, 4410)] {
        let mut wav = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 44100,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for i in 0..frames {
            wav.write_sample(((i % 100) * 300) as i16)?;
        }
        wav.finalize()?;
    }
    let empty = json!({"op":"handoff","path":root.join("empty.philoop.json"),"text":" ","token":edited["token"]});
    assert!(cli.call(empty).is_err());
    let none = json!({"op":"handoff","path":root.join("none.philoop.json"),"text":"","token":edited["token"],"audio_notes":[]});
    assert!(cli.call(none).is_err());
    let noted = root.join("hum.philoop.json");
    cli.call(
        json!({"op":"handoff","path":noted,"text":"","token":edited["token"],
        "audio_notes":[hum,tap]}),
    )?;
    let task: Value = serde_json::from_slice(&fs::read(noted)?)?;
    for (i, (source, seconds)) in [(&hum, 0.5), (&tap, 0.1)].into_iter().enumerate() {
        let name = format!("hum.philoop.note-{}.wav", i + 1);
        let saved = root.join(&name);
        assert_eq!(fs::read(&saved)?, fs::read(source)?);
        assert_eq!(
            task["audio_notes"][i],
            json!({"file":name,"sha256":philoop::hash(&saved)?,"seconds":seconds})
        );
    }
    philoop::harness::verify_request(&root.join("hum.philoop.song.json"), &task)?;
    for (key, value) in [
        ("file", json!("../hum.wav")),
        ("sha256", json!("A".repeat(64))),
        ("seconds", json!(121)),
    ] {
        let mut forged = task.clone();
        forged["audio_notes"][1][key] = value;
        assert!(
            philoop::harness::verify_request(&root.join("hum.philoop.song.json"), &forged).is_err()
        );
    }
    let mut silent = task.clone();
    silent.as_object_mut().unwrap().remove("audio_notes");
    assert!(
        philoop::harness::verify_request(&root.join("hum.philoop.song.json"), &silent).is_err()
    );
    let scope =
        philoop::listen::Listener::new(&path, &edited, json!([[0, 1200]]), Default::default());
    let file = root.join("scope.json");
    let owner = fs::File::create_new(root.join("owner.lock"))?;
    owner.try_lock()?;
    let harness = Client::new(app(root, "philoop-agent"))?;
    let mut permission = scope.scope().clone();
    permission["harness_pid"] = json!(harness.0.id());
    fs::write(&file, serde_json::to_vec(&permission)?)?;
    let mut cmd = app(root, "philoop-agent");
    cmd.arg("--listen").arg(root);
    let mut mcp = Client::new(cmd)?;
    let init = mcp.call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))?;
    assert_eq!(init["result"]["serverInfo"]["name"], "philoop");
    let call = |args: Value| json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"listen","arguments":args}});
    assert_eq!(
        mcp.call(call(json!({"stop":1201})))?["result"]["isError"],
        true
    );
    let heard = mcp.call(call(json!({})))?;
    assert_eq!(heard["result"]["content"][1]["type"], "audio");
    let mut waiting = app(root, "philoop-agent");
    waiting.arg("--listen").arg(root);
    let mut unheard = Client::new(waiting)?;
    unheard.call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))?;
    let missing = unheard.call(call(json!({"windows":[{"note":"absent","after":1}]})))?;
    assert_eq!(missing["result"]["content"].as_array().unwrap().len(), 1);
    cli.call(json!({"op":"edit","token":edited["token"],"edits":[{"path":["notes","n","pitch"],"value":63}]}))?;
    let refused = unheard.call(call(json!({})))?;
    assert_eq!(refused["result"]["isError"], true);
    assert!(refused["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Review the changed song"));
    drop(unheard);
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
    let mut second = Client::new(app(root, "philoop-agent"))?;
    let replacement = root.join("second.sqlite");
    second.call(json!({"op":"new","playlist":false,"path":replacement}))?;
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
    // Exit the actual selected child, leaving the parent and lock alive to
    // emulate a delayed watcher. Both clients must deny even cached audio.
    drop(harness);
    #[cfg(windows)]
    {
        assert_eq!(mcp.call(call(json!({})))?["result"]["isError"], true);
        let mut next = app(root, "philoop-agent");
        next.arg("--listen").arg(root);
        let mut fresh = Client::new(next)?;
        fresh.call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))?;
        assert_eq!(fresh.call(call(json!({})))?["result"]["isError"], true);
    }
    // Simulate a host dying before it could remove the scope file.
    drop(owner);
    assert_eq!(mcp.call(call(json!({})))?["result"]["isError"], true);
    let mut next = app(root, "philoop-agent");
    next.arg("--listen").arg(root);
    let mut fresh = Client::new(next)?;
    fresh.call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))?;
    assert_eq!(fresh.call(call(json!({})))?["result"]["isError"], true);
    fs::remove_file(file)?;
    assert_eq!(mcp.call(call(json!({})))?["result"]["isError"], true);
    Ok(())
}

#[test]
#[ignore = "build reviewed C and Faust sources with explicit external toolchains"]
fn native_proof_standalone() -> Result<()> {
    checked_build(false)
}

#[test]
#[ignore = "build the reviewed Flare and Veil files with the optional Philoop Python compiler"]
fn typed_python_standalone() -> Result<()> {
    checked_build(true)
}

#[test]
#[ignore = "reviewed DSP source and trusted typed compiler over MCP"]
fn typed_python_mcp_build() -> Result<()> {
    processor_build(true, true)
}

fn checked_build(typed: bool) -> Result<()> {
    processor_build(typed, false)
}

fn processor_build(typed: bool, via_mcp: bool) -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let path = root.join("test.sqlite");
    let mut cmd = app(root, "philoop-agent");
    if typed {
        let compiler = std::env::var_os("PHILOOP_PYTHON_COMPILER")
            .expect("Supply a reviewed Philoop compiler");
        #[cfg(any(windows, target_os = "macos"))]
        {
            let _copy = EXECUTABLES.write().unwrap();
            fs::copy(compiler, program(root, "philoop-python"))?;
            cmd.env("PATH", "").current_dir(root.join("data"));
            fs::create_dir_all(root.join("data"))?;
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        cmd.env("PHILOOP_PYTHON_COMPILER", compiler);
    } else {
        let tc = philoop_engine::processor::Toolchain::discover();
        for (key, value) in [
            ("PHILOOP_CLANG", tc.clang),
            ("PHILOOP_WASM_LD", tc.wasm_ld),
            ("PHILOOP_FAUST", tc.faust),
        ] {
            cmd.env(
                key,
                value.expect("Set trusted compiler paths for this opt-in test"),
            );
        }
    }
    if via_mcp {
        cmd.arg("--mcp");
    }
    let mut client = Client::new(cmd)?;
    if via_mcp {
        client.call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))?;
    }
    let mut id = 1;
    let mut call = |input: Value| -> Result<Value> {
        if !via_mcp {
            return client.call(input);
        }
        id += 1;
        let reply=client.call(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"philoop","arguments":input}}))?;
        let r = &reply["result"];
        let text = r["content"][0]["text"].as_str().unwrap_or_default();
        ensure!(r["isError"] != true, "{text}");
        Ok(serde_json::from_str(text)?)
    };
    let new = call(json!({"op":"new","bpm":108,"path":path}))?;
    let processors = if typed {
        let mut specs = vec![];
        for (id, kind, text, params) in [
            (
                "rush",
                "instrument",
                include_str!("../src/templates/flare.py"),
                json!({"edge":0.4}),
            ),
            (
                "bloom",
                "effect",
                include_str!("../src/templates/veil.py"),
                json!({"drive":0.4}),
            ),
        ] {
            let file = root.join(format!("{kind}.py"));
            fs::write(&file, text)?;
            let read = call(json!({"op":"read_python","path":file}))?;
            let spec = call(json!({"op":"typed_template","kind":kind}))?;
            assert_eq!(read["source"], text);
            assert_eq!(spec, philoop::typed::template(kind)?);
            assert_eq!(spec["source"], text);
            let review: philoop_engine::processor::Spec = serde_json::from_value(spec.clone())?;
            specs.push(json!({"id":id,"spec":spec,"authorized_digest":review.digest(),"params":params,"previous":null}));
        }
        specs
    } else {
        [
            (
                "rush",
                include_str!("../src/templates/rush.json"),
                json!({"edge":0.4}),
            ),
            (
                "bloom",
                include_str!("../src/templates/bloom.json"),
                json!({"drive":0.4}),
            ),
        ]
        .map(|(id, source, params)| {
            let spec: philoop_engine::processor::Spec = serde_json::from_str(source).unwrap();
            json!({"id":id,"spec":spec,"authorized_digest":spec.digest(),"params":params})
        })
        .to_vec()
    };
    if typed {
        let mut bad = processors[0].clone();
        bad["spec"]["source"] = json!("# rejected DSP draft\nimport numpy\n");
        let spec: philoop_engine::processor::Spec = serde_json::from_value(bad["spec"].clone())?;
        bad["authorized_digest"] = json!(spec.digest());
        let error =
            call(json!({"op":"propose","token":new["token"],"processors":[bad]})).unwrap_err();
        assert!(error.to_string().contains("processor.py:2:1"), "{error}");
        assert_eq!(call(json!({"op":"inspect"}))?["token"], new["token"]);
    }
    let proposal = call(
        json!({"op":"propose","token":new["token"],"processors":processors,"edits":[
            {"path":["tracks","lead"],"value":{"instruments":["rush"],"effects":["bloom"]}},
            {"path":["playlist","channels","rush"],"value":{"name":"Rush","position":1,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
            {"path":["notes","hit"],"value":{"instrument":"rush","pitch":60,"velocity":95,"span":[0,24000]}}
        ]}),
    )?;
    // JSON clients round-trip only an opaque ticket and an exact digest.
    // Candidate numbers and compiled bytes stay inside the authoring worker.
    let built = call(
        json!({"op":"adopt","ticket":proposal["ticket"],"token":new["token"],"checked":proposal["checked"]}),
    )?;
    assert_eq!(built["checked"], proposal["checked"]);
    if typed {
        for (i, kind) in ["instrument", "effect"].iter().enumerate() {
            let original = fs::read(root.join(format!("{kind}.py")))?;
            let retained = fs::read(built["source_files"][i].as_str().unwrap())?;
            assert_eq!(original, retained);
            assert_eq!(
                original,
                processors[i]["spec"]["source"].as_str().unwrap().as_bytes()
            );
        }
    }
    drop(client);
    #[cfg(windows)]
    if typed {
        fs::remove_file(program(root, "philoop-python"))?;
    }
    let ids: Vec<String> = serde_json::from_value(built["identities"].clone())?;
    assert_eq!(desktop(root, &path, &[], false)?["token"], built["token"]);
    assert!(desktop(root, &path, &[], true).is_err());
    let mut cli = Client::new(app(root, "philoop-agent"))?;
    let saved = cli.call(json!({"op":"open","path":path}))?;
    assert_eq!(saved["digest"], proposal["checked"]);
    assert_eq!(saved["token"], built["token"]);
    for id in &ids {
        cli.call(json!({"op":"authorize","token":saved["token"],"identity":id}))?;
    }
    let wav: PathBuf = root.join("mix.wav");
    cli.call(json!({"op":"export","token":saved["token"],"path":wav}))?;
    let heard = cli.call(json!({"op":"listen","token":saved["token"]}))?;
    verify_listen(&heard, &saved["token"], &wav)?;
    verify_mix(root, &path, &ids, &wav)?;
    let version = root.join("editable.json");
    cli.call(json!({"op":"publish","token":saved["token"],"path":version}))?;
    drop(cli);
    let mut fresh = Client::new(app(root, "philoop-agent"))?;
    let report = fresh.call(json!({"op":"inspect","path":version}))?;
    let copy = fresh
        .call(json!({"op":"open","path":version,"digest":report["report"]["project_sha256"]}))?;
    let checkout = Path::new(copy["workspace"].as_str().unwrap());
    assert_eq!(copy["score"], saved["score"]);
    for id in &ids {
        fresh.call(json!({"op":"authorize","token":copy["token"],"identity":id}))?;
    }
    let mut peer = Client::new(app(root, "philoop-agent"))?;
    let peer_view = peer.call(json!({"op":"open","path":checkout}))?;
    assert!(peer
        .call(json!({"op":"listen","token":peer_view["token"]}))
        .is_err());
    let before = desktop(root, checkout, &ids, true)?;
    let initial = fresh.call(json!({"op":"listen","token":copy["token"]}))?;
    verify_listen(&initial, &copy["token"], &wav)?;
    let edited=fresh.call(json!({"op":"edit","token":copy["token"],"edits":[
        {"path":["notes","hit","pitch"],"value":66},{"path":["effects","bloom","params","drive"],"value":0.75}
    ]}))?;
    assert!(peer.call(json!({"op":"edit","token":peer_view["token"],"edits":[{"path":["notes","hit","pitch"],"value":70}]})).is_err());
    assert_eq!(
        peer.call(json!({"op":"inspect"}))?["score"]["notes"]["hit"]["pitch"],
        66
    );
    let reviewed = peer.call(json!({"op":"inspect"}))?;
    assert_eq!(reviewed["token"], edited["token"]);
    for id in &ids {
        peer.call(json!({"op":"authorize","token":reviewed["token"],"identity":id}))?;
    }
    let first = peer.call(json!({"op":"listen","token":reviewed["token"]}))?;
    assert_eq!(first["content"].as_array().unwrap().len(), 2);
    drop(peer);
    let after = desktop(root, checkout, &ids, true)?;
    assert_eq!(after["token"], edited["token"]);
    assert_ne!(after["pcm_sha256"], before["pcm_sha256"]);
    let edited_wav = root.join("edited.wav");
    fresh.call(json!({"op":"export","token":edited["token"],"path":edited_wav}))?;
    verify_listen(&first, &edited["token"], &edited_wav)?;
    verify_mix(root, checkout, &ids, &edited_wav)?;
    let paired = fresh.call(json!({"op":"listen","token":edited["token"]}))?;
    assert_eq!(paired["content"][1], initial["content"][1]);
    verify_listen(&paired, &edited["token"], &edited_wav)?;
    eprintln!("Checked-out editable revision after note and drive edits on isolated PATH: {after}");
    let previous = fresh.call(json!({"op":"inspect","token":edited["token"],"offset":-1}))?;
    fresh.call(json!({"op":"undo","token":edited["token"],"checked":previous["digest"]}))?;
    assert_eq!(
        desktop(root, checkout, &ids, true)?["pcm_sha256"],
        before["pcm_sha256"]
    );
    let bundle = root.join("bundle");
    let current = fresh.call(json!({"op":"inspect"}))?;
    let neutral=fresh.call(json!({"op":"edit","token":current["token"],"edits":[{"path":["effects","bloom","params","drive"],"value":0.4}]}))?;
    assert_eq!(neutral["token"], current["token"]);
    for spelling in ["0.400", "4.0e-01"] {
        let equivalent: Value = serde_json::from_str(spelling)?;
        let write=fresh.call(json!({"op":"edit","token":current["token"],"edits":[{"path":["effects","bloom","params","drive"],"value":equivalent}]}))?;
        assert_eq!(write["token"], current["token"]);
        assert_ne!(write["reversible"], true);
    }
    assert_eq!(
        fresh.call(json!({"op":"inspect","token":neutral["token"],"offset":1}))?["digest"],
        edited["digest"]
    );
    fresh.call(json!({"op":"bundle","token":current["token"],"path":bundle}))?;
    assert!(bundle.join("play.json").is_file() && bundle.join("edit/revision.json").is_file());
    assert_eq!(fs::read(&wav)?, fs::read(bundle.join("mix.wav"))?);
    Ok(())
}

#[test]
fn exact_section_scope_and_checked_global_history() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let mut cli = Client::new(app(root, "philoop-agent"))?;
    let path = root.join("agent.sqlite");
    let sound = cli.call(json!({"op":"new","playlist":false,"path":path,"bpm":120}))?;
    let wav = root.join("tone.wav");
    cli.call(json!({"op":"export","token":sound["token"],"path":wav}))?;
    let imported = cli.call(json!({"op":"import","token":sound["token"],"path":wav,"start":0}))?;
    let clip = imported["score"]["clips"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap();
    let section = json!([{"beat":0.25},{"beat":1.25}]);
    let original=cli.call(json!({"op":"edit","token":imported["token"],"edits":[
      {"path":["regions"],"value":{"Turn":[1000,12800]," Turn ":section}},
      {"path":["notes","bare"],"value":{"pitch":56,"velocity":88,"instrument":"01","span":"Turn"}},
      {"path":["notes","second"],"value":{"pitch":65,"velocity":90,"instrument":"01","span":" Turn "}},
      {"path":["clips",clip,"span"],"value":" Turn "}
    ]}))?;
    let portion = root.join("exact.wav");
    cli.call(json!({"op":"export","path":portion,"token":original["token"],"regions":[" Turn "],"tail":"cut"}))?;
    assert_eq!(hound::WavReader::open(portion)?.duration(), 24000);
    // Like the whole song, the section keeps the release after it by default.
    let kept = root.join("kept.wav");
    cli.call(json!({"op":"export","path":kept,"token":original["token"],"regions":[" Turn "]}))?;
    assert!(hound::WavReader::open(kept)?.duration() > 24000);
    let bad = root.join("wrong.wav");
    for fields in [
        json!({"regions":"Turn"}),
        json!({"span":[12,18]}),
        json!({"regions":[1,2]}),
        json!({"regions":[["a",7]]}),
    ] {
        let mut cmd = json!({"op":"export","token":original["token"],"path":bad});
        cmd.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        assert!(cli.call(cmd).is_err());
        assert!(!bad.exists());
    }
    let task = root.join("bad.json");
    assert!(cli.call(json!({"op":"handoff","token":original["token"],"text":"Change pitch","path":task,"notes":["bare"],"frames":[1000,12800]})).is_err());
    assert!(!task.exists() && !root.join("bad.song.json").exists());
    let removed =
        cli.call(json!({"op":"section","token":original["token"],"name":" Turn ","remove":true}))?;
    assert_eq!(removed["score"]["regions"], json!({"Turn":[1000,12800]}));
    assert_eq!(removed["score"]["notes"]["bare"]["span"], "Turn");
    assert_eq!(removed["score"]["notes"]["second"]["span"], section);
    assert_eq!(removed["score"]["clips"][clip]["span"], section);
    let mut head = removed.clone();
    for (op, offset, expected) in [("undo", -1, &original), ("redo", 1, &removed)] {
        let reviewed = cli.call(json!({"op":"inspect","token":head["token"],"offset":offset}))?;
        assert_eq!(reviewed["digest"], expected["digest"]);
        for extra in [
            json!({}),
            json!({"checked":"wrong"}),
            json!({"checked":reviewed["digest"],"target":original["token"]}),
            json!({"checked":reviewed["digest"],"global":false}),
        ] {
            let mut cmd = json!({"op":op,"token":head["token"]});
            cmd.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(cli.call(cmd).is_err());
        }
        head = cli.call(json!({"op":op,"token":head["token"],"checked":reviewed["digest"]}))?;
        assert_eq!(head["score"], expected["score"]);
    }
    Ok(())
}

#[test]
#[ignore = "explicit builds with all six trusted toolchains"]
fn six_language_project() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let path = root.join("six.sqlite");
    let mut cmd = app(root, "philoop-agent");
    for (key, v) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("PHILOOP_") {
            cmd.env(key, v);
        }
    }
    let mut agent = Client::new(cmd)?;
    let song = agent.call(json!({"op":"new","bpm":108,"path":path}))?;
    let mut processors = Vec::new();
    for (id, source) in [
        ("rush", include_str!("../src/templates/rush.json")),
        ("bloom", include_str!("../src/templates/bloom.json")),
        ("lift", include_str!("../src/templates/lift.json")),
        ("dusk", include_str!("../src/templates/dusk.json")),
        ("cross", include_str!("../src/templates/cross.json")),
    ] {
        let spec: philoop_engine::processor::Spec = serde_json::from_str(source)?;
        processors.push(json!({"id":id,"spec":spec,"authorized_digest":spec.digest(),"params":{}}));
    }
    for (id, kind) in [("flare", "instrument"), ("veil", "effect")] {
        let spec: philoop_engine::processor::Spec =
            serde_json::from_value(philoop::typed::template(kind)?)?;
        processors.push(json!({"id":id,"spec":spec,"authorized_digest":spec.digest(),"params":{}}));
    }
    let built=agent.call(json!({"op":"change","token":song["token"],"processors":processors,"edits":[
 {"path":["tracks","lead"],"value":{"instruments":["rush","flare"],"effects":["bloom","lift","dusk","cross","veil"]}},
 {"path":["playlist","channels","rush"],"value":{"name":"Rush","position":1,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
 {"path":["playlist","channels","flare"],"value":{"name":"Flare","position":2,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
 {"path":["notes","first"],"value":{"instrument":"rush","pitch":57,"velocity":87,"span":[0,16500]}},
 {"path":["notes","last"],"value":{"instrument":"flare","pitch":64,"velocity":88,"span":[16400,45000]}}
 ]}))?;
    drop(agent);
    let ids: Vec<String> = serde_json::from_value(built["identities"].clone())?;
    assert_eq!(ids.len(), 7);
    let mut replay = Client::new(app(root, "philoop-agent"))?;
    let saved = replay.call(json!({"op":"open","path":path}))?;
    for id in &ids {
        replay.call(json!({"op":"authorize","identity":id,"token":saved["token"]}))?;
    }
    let review = replay.call(json!({"op":"source","token":saved["token"]}))?;
    for p in &processors {
        let row = review["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == p["id"])
            .unwrap();
        assert_eq!(row["node"]["spec"]["source"], p["spec"]["source"]);
    }
    let wav = root.join("six.wav");
    replay.call(json!({"op":"export","path":wav,"token":saved["token"]}))?;
    verify_mix(root, &path, &ids, &wav)?;
    verify_listen(
        &replay.call(json!({"op":"listen","token":saved["token"]}))?,
        &saved["token"],
        &wav,
    )
}

#[test]
fn first_launch_ignores_unrelated_environment() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let old = root.join("unrelated");
    let demo = Path::new("Demos/After Hours").join("After Hours.sqlite");
    fs::create_dir_all(old.join(demo.parent().unwrap()))?;
    fs::write(old.join(&demo), b"existing song")?;

    let mut cmd = app(root, "philoop-agent");
    cmd.env_remove("PHILOOP_HOME").env("ROOMFUL_HOME", &old);
    let mut agent = Client::new(cmd)?;
    let opened = agent.call(json!({"op":"demo"}))?;
    #[cfg(target_os = "macos")]
    let base = root.join("Library/Application Support");
    #[cfg(not(target_os = "macos"))]
    let base = root;
    let expected = base.join("Philoop").join(&demo).canonicalize()?;
    assert_eq!(Path::new(opened["workspace"].as_str().unwrap()), expected);
    assert_eq!(fs::read(old.join(&demo))?, b"existing song");
    Ok(())
}

#[test]
fn the_demo_song_waits_in_home_with_its_own_tempo() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let mut agent = Client::new(app(root, "philoop-agent"))?;
    // New songs start at 140 BPM, but After Hours keeps its 120.
    let demo = agent.call(json!({"op":"demo","playlist":true}))?;
    let expected = root
        .join("data/Demos/After Hours/After Hours.sqlite")
        .canonicalize()?;
    assert_eq!(Path::new(demo["workspace"].as_str().unwrap()), expected);
    assert_eq!(demo["score"]["tempo"], json!([[0, 120]]));
    // Asking again reopens the same song.
    let again = agent.call(json!({"op":"demo","playlist":true}))?;
    assert_eq!(again["token"], demo["token"]);
    Ok(())
}

#[test]
fn a_demo_song_this_philoop_cannot_open_stays_as_it_is() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    // After Hours as an earlier Philoop left it, in a format this one
    // does not open.
    let folder = root.join("data/Demos/After Hours");
    fs::create_dir_all(&folder)?;
    let earlier = folder.join("After Hours.sqlite");
    fs::write(&earlier, b"an earlier song")?;
    let mut agent = Client::new(app(root, "philoop-agent"))?;
    let error = agent
        .call(json!({"op":"demo","playlist":true}))
        .unwrap_err()
        .to_string();
    assert!(error.contains("move that folder away"), "{error}");
    assert_eq!(fs::read(&earlier)?, b"an earlier song");
    assert_eq!(fs::read_dir(&folder)?.count(), 1);
    Ok(())
}

#[test]
fn failed_demo_allows_new_song_and_clean_pipe_shutdown() -> Result<()> {
    let dir = package()?;
    let root = dir.path();
    let home = root.join("data");
    fs::create_dir_all(&home)?;
    let occupied = home.join("Demos");
    fs::write(&occupied, b"untouched")?;
    let mut agent = Client::new(app(root, "philoop-agent"))?;
    assert!(agent.call(json!({"op":"demo"})).is_err());
    let path = root.join("first.sqlite");
    let new = agent.call(json!({"op":"new","playlist":false,"path":path}))?;
    drop(agent.0.stdin.take());
    assert!(agent.0.wait()?.success());
    assert_eq!(new["token"], philoop::snapshot(&path, None)?["token"]);
    assert_eq!(fs::read(occupied)?, b"untouched");
    Ok(())
}

#[test]
fn workstation_monitor_cli_and_mcp() -> Result<()> {
    for mcp in [false, true] {
        let root = package()?;
        let path = root.path().join("session.sqlite");
        let mut command = app(root.path(), "philoop-agent");
        if mcp {
            command.arg("--mcp");
        }
        let mut process = Client::new(command)?;
        if mcp {
            process.call(json!({"jsonrpc":"2.0","method":"initialize","params":{},"id":1}))?;
        }
        let mut run = |q: Value| -> Result<Value> {
            if !mcp {
                return process.call(q);
            }
            let r=process.call(json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":"philoop","arguments":q},"id":2}))?;
            ensure!(r["result"]["isError"] != true, "{r}");
            Ok(serde_json::from_str(
                r["result"]["content"][0]["text"].as_str().unwrap(),
            )?)
        };
        let v = run(json!({"op":"new","playlist":true,"demo":true,"bpm":120,"path":path}))?;
        let token = &v["token"];
        let reference = philoop_music::render(
            &path,
            token.as_str().unwrap(),
            672000,
            676096,
            philoop::starter::registry(),
        )?;
        run(json!({"op":"start_monitor","token":token,"visits":[[672000,676096]],"repeat":true}))?;
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch("BEGIN IMMEDIATE")?;
        let mut at = 0;
        let ride = |gain: f64| json!({"op":"audition","token":token,"gesture":"ride","edits":[{"path":["tracks","1","gain"],"value":gain}]});
        let pull = json!({"op":"pull","frames":512,"token":token});
        for gain in [0.2, 0.9, 0.45] {
            let t = std::time::Instant::now();
            run(ride(gain))?;
            let result = run(pull.clone())?;
            let audio: Vec<[f32; 2]> = serde_json::from_value(result["audio"].clone())?;
            let first = audio
                .iter()
                .zip(&reference[at..])
                .position(|(a, b)| (a[0] - b[0]).abs() > 1e-5);
            eprintln!(
                "Manual MCP={mcp} gain={gain} first delta {first:?} response {:?}",
                t.elapsed()
            );
            assert!(first.is_some());
            assert_eq!(result["state"]["gaps"], 0);
            at += 512;
        }
        run(json!({"op":"cancel","gesture":"ride","token":token}))?;
        let audio: Vec<[f32; 2]> = serde_json::from_value(run(pull)?["audio"].clone())?;
        assert_eq!(audio[128..], reference[at + 128..at + 512]);
        run(ride(0.33))?;
        drop(db);
        let t = std::time::Instant::now();
        let saved = run(json!({"op":"commit","gesture":"ride","token":token}))?;
        eprintln!("Manual MCP={mcp} persistence {:?}", t.elapsed());
        let reopened = run(json!({"op":"open","path":path}))?;
        assert_eq!(reopened["token"], saved["token"]);
        let history = run(json!({"op":"edit_history","token":saved["token"]}))?;
        assert_eq!(history["history"], json!([[saved["token"]], []]));
        let undo =
            run(json!({"op":"reverse_edit","token":saved["token"],"target":saved["token"]}))?;
        assert_eq!(undo["score"], v["score"]);
        let token = &undo["token"];
        run(json!({"op":"start_monitor","token":token,"visits":[[672000,676096]],"repeat":true}))?;
        let lock = rusqlite::Connection::open(&path)?;
        lock.execute_batch("BEGIN IMMEDIATE")?;
        for (i, value) in [0.14, 1.25].into_iter().enumerate() {
            let id = format!("fast-{i}");
            run(
                json!({"op":"audition","gesture":id,"token":token,"edits":[{"path":["tracks","1","gain"],"value":value}]}),
            )?;
            let r = run(json!({"op":"release","gesture":id,"token":token}))?;
            assert_eq!(r["state"]["pending"], i + 1);
            let audio = run(json!({"op":"pull","frames":4096,"token":token}))?;
            assert_eq!(audio["state"]["gaps"], 0);
            let samples: Vec<[f32; 2]> = serde_json::from_value(audio["audio"].clone())?;
            let peak = samples[128..]
                .iter()
                .flatten()
                .map(|s| s.abs())
                .fold(0f32, f32::max);
            eprintln!("Manual MCP={mcp} release {i} pending peak {peak}");
            assert_eq!(peak > 0.3, i == 1);
        }
        drop(lock);
        let mut head = token.clone();
        let start = std::time::Instant::now();
        loop {
            let status = run(json!({"op":"monitor_status","token":head}))?;
            head = status["token"].clone();
            if status["pending"] == 0 {
                break;
            }
            ensure!(start.elapsed().as_secs() < 10, "Writer timeout");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let after = run(json!({"op":"open","path":path}))?;
        assert_eq!(after["score"]["tracks"]["1"]["gain"], 1.25);
        let first = run(json!({"op":"reverse_edit","target":head,"token":head}))?;
        assert_eq!(first["score"]["tracks"]["1"]["gain"], 0.14);
    }
    Ok(())
}
