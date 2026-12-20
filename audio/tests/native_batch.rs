//! Exercise the standalone binaries without a compiler or audio device.
mod common;

use anyhow::{ensure, Context, Result};
use common::{check_audio, cli, fails, read};
use philoop_engine::batch;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Stdio};

const EXAMPLE: &str = include_str!("../examples/native.json");

fn save(root: &Path, project: &Value) -> Result<()> {
    fs::write(root.join("score.json"), serde_json::to_vec(project)?)?;
    Ok(())
}

#[test]
fn cold_preview_matches_committed_audio_and_warm_plan_reuses_it() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let store = root.join(".philoop");
    fs::write(root.join("score.json"), EXAMPLE)?;
    assert_eq!(
        cli(root, &["check", "score.json"])?["order"],
        json!(["tone", "out"])
    );
    let plan = || {
        cli(
            root,
            &["plan", "score.json", "--start", "47990", "--stop", "48111"],
        )
    };
    assert_eq!(plan()?["totals"]["full_fallbacks"], json!(["tone"]));
    cli(
        root,
        &[
            "preview",
            "score.json",
            "--start",
            "47990",
            "--stop",
            "48111",
            "--wav",
            "clip.wav",
        ],
    )?;
    assert!(!store.exists());

    let run = cli(root, &["render", "score.json"])?;
    let manifest = run["manifest"].as_str().unwrap();
    assert_eq!(cli(root, &["verify", manifest])?["verified"], true);
    let copied = cli(root, &["checkout", manifest, "editable"])?;
    let project = root.join(copied["project"].as_str().unwrap());
    assert_eq!(
        batch::read_json(&project)?,
        batch::read_json(&root.join("score.json"))?
    );
    fs::write(&project, b"independent copy")?;
    assert_eq!(cli(root, &["verify", manifest])?["verified"], true);
    let export = ["export", manifest, "mix.wav"];
    cli(root, &export)?;
    assert_eq!(cli(root, &["analyze", "mix.wav"])?["frames"], 96000);
    assert_eq!(
        cli(root, &["compare", "mix.wav", "mix.wav"])?["equal"],
        true
    );
    let mix = read(&root.join("mix.wav"), 1)?;
    assert_eq!(mix.len(), 96000);
    check_audio(&root.join("clip.wav"), 1, &mix[47990..48111])?;
    // An existing file must survive a second export, even if its contents changed.
    fs::write(root.join("mix.wav"), "mine")?;
    fails(root, &export, "failed to persist")?;
    assert_eq!(fs::read(root.join("mix.wav"))?, b"mine");

    let warm = cli(root, &["render", "score.json"])?;
    for node in ["tone", "out"] {
        assert_eq!(warm["nodes"][node]["cached"], true);
    }
    assert_eq!(plan()?["totals"]["compute_frames"], 0);
    let chunk = run["nodes"]["out"]["chunks"]["hashes"][0].as_str().unwrap();
    fs::write(store.join("chunks").join(chunk), b"changed")?;
    fails(root, &["verify", manifest], "corrupt")
}

#[test]
fn inspect_does_not_open_inputs_or_load_modules() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let p = json!({"format":"philoop.graph/1","rate":48000,"frames":10,"output":"x","nodes":{
        "x":{"op":"kernel","source":"missing.rs","files":{"resource":"absent.wav"}}
    }});
    save(root, &p)?;
    let report = cli(root, &["inspect", "score.json"])?;
    assert_eq!(report["files"], json!(["absent.wav", "missing.rs"]));
    assert_eq!(report["executed"], false);
    assert_eq!(report["executable"][0]["node"], "x");
    assert!(!root.join(".philoop").exists());
    Ok(())
}

#[test]
fn option_like_names_and_private_json_keys_survive_graph_replacement() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let control = |id: &str, value: f64| {
        json!({
            "nodes":{(id):{"op":"control","value":value}},"outputs":[id]
        })
    };
    let graph = control("$serde_json::private::Number", 0.5);
    let replacement = control("$serde_json::private::RawValue", -0.25);
    let edits = json!([{"op":"replace","graph":replacement,"frame":2,"fade":0}]);
    let project = json!({"format":"philoop.graph/1","rate":48000,"frames":4,"output":"--pretty",
      "metadata":[{"$serde_json::private::Number":"123"},
                  {"$serde_json::private::RawValue":"123"}],
      "nodes":{"--pretty":{"op":"patch","graph":graph,"edits":edits}}});
    // A JSON escape must not let a real object key become a serde token.
    fs::write(
        root.join("--pretty"),
        project.to_string().replace('$', r"\u0024"),
    )?;
    let run = cli(
        root,
        &["render", "--pretty", "--target", "--pretty", "--pretty"],
    )?;
    let manifest = run["manifest"].as_str().unwrap();
    assert_eq!(
        batch::read_json(Path::new(run["project"].as_str().unwrap()))?,
        project
    );
    cli(
        root,
        &[
            "export", manifest, "mix.wav", "--node", "--pretty", "--pretty",
        ],
    )?;
    let expected = [0.5, 0.5, -0.25, -0.25];
    check_audio(&root.join("mix.wav"), 1, &expected)?;

    // The audio executable has its own request parser for the same graph.
    let request = json!({"graph":graph,"edits":edits,"rate":48000,"frames":4,"output":"patch.wav"});
    let mut child = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-output"))
        .current_dir(root)
        .arg("process")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    serde_json::to_writer(child.stdin.take().unwrap(), &request)?;
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "process: {output:?}");
    check_audio(&root.join("patch.wav"), 1, &expected)
}

#[test]
fn worker_envelope_preserves_project_nesting_limit() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut p: Value = serde_json::from_str(EXAMPLE)?;
    let mut nested = json!("literal brackets [[[[[ and quotes \"");
    for _ in 0..127 {
        nested = Value::Array(vec![nested]);
    }
    p["metadata"] = nested;
    save(root, &p)?;
    assert_eq!(
        cli(root, &["check", "score.json"])?["order"],
        json!(["tone", "out"])
    );
    let run = cli(root, &["render", "score.json", "--timeout", "10"])?;
    assert_eq!(
        batch::read_json(Path::new(run["project"].as_str().unwrap()))?,
        p
    );
    let nested = p["metadata"].take();
    p["metadata"] = Value::Array(vec![nested]);
    save(root, &p)?;
    fails(root, &["check", "score.json"], "nesting")
}

#[test]
fn controls_must_fit_f64_but_custom_payloads_can_use_wide_integers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let huge: Value = serde_json::from_str(&format!("1{}", "0".repeat(400)))?;
    let mut p = json!({"format":"philoop.graph/1","rate":48000,"frames":8,"output":"x",
        "nodes":{"x":{"op":"kernel","source":"custom.rs","params":{"big":huge},
                      "events":[{"frame":0,"big":huge}]}}});
    save(root, &p)?;
    assert_eq!(cli(root, &["check", "score.json"])?["order"], json!(["x"]));
    p["nodes"]["x"] = json!({"op":"sample","files":{"audio":"x.wav"}});
    for key in ["speed", "gain"] {
        p["nodes"]["x"]["params"] = json!({(key):huge});
        save(root, &p)?;
        fails(root, &["check", "score.json"], "invalid sample parameters")?;
    }
    p["nodes"]["x"]["params"] = json!({});
    p["nodes"]["bus"] = json!({"op":"mix","inputs":{"a":"x"},"params":{"a":huge}});
    save(root, &p)?;
    fails(root, &["check", "score.json"], "matching gain controls")
}

#[test]
fn selected_native_target_skips_kernel_but_checks_unreachable_cycles() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("custom.rs"), "// not requested")?;
    let mut p: Value = serde_json::from_str(EXAMPLE)?;
    p["nodes"]["external"] = json!({"op":"kernel","source":"custom.rs"});
    p["output"] = json!("external");
    save(root, &p)?;
    fails(root, &["render", "score.json"], "kernel")?;
    assert!(!root.join(".philoop").exists());
    let run = cli(
        root,
        &[
            "render",
            "score.json",
            "--target",
            "out",
            "--retain",
            "targets",
        ],
    )?;
    assert!(run["nodes"].get("external").is_none());
    assert_eq!(run["nodes"]["tone"]["retained"], false);
    assert_eq!(run["nodes"]["out"]["retained"], true);
    cli(root, &["verify", run["manifest"].as_str().unwrap()])?;
    p["nodes"]["external"]["inputs"] = json!({"loop":"external"});
    save(root, &p)?;
    fails(root, &["check", "score.json", "--target", "tone"], "cycle")
}

#[test]
fn exclusive_store_lock_and_timeout_prevent_publication_then_allow_retry() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("score.json"), EXAMPLE)?;
    let store = root.join(".philoop");
    fs::create_dir(&store)?;
    let lock = fs::File::create_new(store.join(".philoop.lock"))?;
    std::io::Write::write_all(&mut &lock, b"philoop.store/1")?;
    lock.try_lock()?;
    fails(root, &["render", "score.json"], "busy")?;
    drop(lock);
    fails(
        root,
        &["render", "score.json", "--timeout", "0.000001"],
        "exceeded",
    )?;
    assert!(!store.join("runs").exists());
    let run = cli(root, &["render", "score.json", "--timeout", "10"])?;
    cli(root, &["verify", run["manifest"].as_str().unwrap()])?;
    assert_eq!(fs::read_dir(store.join("runs"))?.count(), 1);
    Ok(())
}

#[test]
fn clap_recalls_state_checks_pins_and_recovers_from_worker_death() -> Result<()> {
    let Some(cc) = ["gcc", "clang"].into_iter().find(|cc| {
        philoop_engine::helper(cc)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    }) else {
        eprintln!("skipping CLAP fixture: gcc or clang required");
        return Ok(());
    };
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let gain = root.join("gain.clap");
    let crash = root.join("crash.clap");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/gain.clap.c");
    for (path, flag) in [
        (&gain, "-DTEST_WORKER_OUTPUT"),
        (&crash, "-DTEST_WORKER_DEATH"),
    ] {
        let mut compiler = philoop_engine::helper(cc);
        if !cfg!(windows) {
            compiler.arg("-fPIC");
        }
        let status = compiler
            .current_dir(root)
            .args(["-std=c11", "-shared", "-O2", flag])
            .arg(&fixture)
            .arg("-o")
            .arg(path)
            .status()?;
        ensure!(status.success(), "failed to build {}", path.display());
    }
    let info = cli(root, &["probe", "gain.clap"])?;
    assert_eq!(info["binary_sha256"], batch::sha(&gain)?);
    assert_eq!(info["id"], "org.philoop.gain");
    assert_eq!(info["input_ports"][0]["channels"], 2);
    assert_eq!(info["output_ports"][0]["main"], true);
    assert_eq!(info["params"]["41"]["name"], "Gain");
    assert_eq!(info["state"], true);
    fails(
        root,
        &["probe", "gain.clap", "--index", "1"],
        "invalid CLAP index",
    )?;
    common::write(&root.join("dry.wav"), 2, &[1.; 2 * 1031])?;
    let mut p = json!({"format":"philoop.graph/1","rate":48000,"frames":1031,"output":"wet","nodes":{
        "dry":{"op":"sample","files":{"audio":"dry.wav"}},
        "wet":{"op":"plugin","path":gain,"binary_sha256":batch::sha(&gain)?,"inputs":{"audio":"dry"},
               "automation":{"41":{"mode":"step","points":[[2,0.25],[511,1.5],[513,0.75]]}}}
    }});
    save(root, &p)?;
    let plan = cli(
        root,
        &["plan", "score.json", "--start", "510", "--stop", "514"],
    )?;
    assert_eq!(plan["nodes"]["wet"]["key"], Value::Null);
    assert_eq!(plan["totals"]["full_fallbacks"], json!(["wet"]));
    assert_eq!(plan["nodes"]["dry"]["span"], json!([0, 1031]));
    let run = cli(root, &["render", "score.json", "--wav", "wet.wav"])?;
    let mut mixed = p.clone();
    fs::write(root.join("voice.rs"), include_bytes!("native_batch.rs"))?;
    mixed["nodes"]["dry"] = json!({"op":"kernel","source":"voice.rs"});
    let (combined, _) = batch::local::run(
        &json!({"action":"render","project":mixed,"root":root,"store":root.join("mixed"),"plugin_worker":env!("CARGO_BIN_EXE_philoop-render")}),
        |c| {
            let mut s = batch::Signal::new(2, c.stop - c.start)?;
            s.data.fill(1.);
            Ok(s)
        },
    )?;
    for key in ["state_sha256", "sha256"] {
        assert_eq!(combined["nodes"]["wet"][key], run["nodes"]["wet"][key]);
    }
    assert!(batch::local::state(
        Path::new(combined["manifest"].as_str().unwrap()),
        "wet",
        None
    )?
    .is_some());
    let mut expected = [0.75; 2 * 1031];
    expected[..2 * 511].fill(0.25);
    expected[2 * 511..2 * 513].fill(1.5);
    check_audio(&root.join("wet.wav"), 2, &expected)?;
    let store = root.join(".philoop");
    let object = store
        .join("objects")
        .join(run["nodes"]["wet"]["key"].as_str().unwrap());
    fs::copy(object.join("state.bin"), root.join("preset"))?;
    p["nodes"]["wet"]
        .as_object_mut()
        .unwrap()
        .remove("automation");
    p["nodes"]["wet"]["files"] = json!({"state":"preset"});
    save(root, &p)?;
    let restored = cli(root, &["render", "score.json", "--wav", "restored.wav"])?;
    check_audio(&root.join("restored.wav"), 2, &[0.75; 2 * 1031])?;

    p["nodes"]["wet"]["path"] = json!(crash);
    save(root, &p)?;
    fails(root, &["render", "score.json"], "binary changed")?;
    p["nodes"]["wet"]
        .as_object_mut()
        .unwrap()
        .remove("binary_sha256");
    save(root, &p)?;
    fails(root, &["render", "score.json"], "worker exited")?;
    assert_eq!(fs::read_dir(store.join("runs"))?.count(), 2);
    cli(root, &["verify", run["manifest"].as_str().unwrap()])?;
    p["nodes"]["wet"]["path"] = json!(gain);
    save(root, &p)?;
    let again = cli(root, &["render", "score.json"])?;
    assert_eq!(again["nodes"]["dry"]["cached"], true);
    assert_eq!(again["nodes"]["wet"]["cached"], false);
    for key in ["sha256", "state_sha256"] {
        assert_eq!(again["nodes"]["wet"][key], restored["nodes"]["wet"][key]);
    }
    rehearse_clap(root, &gain, &crash, &expected)
}

fn rehearse_clap(root: &Path, gain: &Path, crash: &Path, expected: &[f32]) -> Result<()> {
    use std::io::Write;
    let run = |name: &str, node: Value| -> Result<std::process::Output> {
        let request = json!({"mode":"rehearse","source":"dry.wav","take":format!("{name}.wav"),
            "monitor_file":format!("{name}-wet.wav"),"output_channels":2,"block":512,"slots":8,
            "monitor_gain":1,"backing_gain":1,"effects":{"root":root,"chain":[node]}});
        let mut child = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-output"))
            .current_dir(root)
            .env("PATH", "")
            .args(["run", "--clap-monitor"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        writeln!(child.stdin.as_mut().unwrap(), "{request}")?;
        Ok(child.wait_with_output()?)
    };
    let mut node = json!({"op":"plugin","path":gain,"binary_sha256":batch::sha(gain)?,
        "files":{"state":"preset"}});
    let preset = run("preset", node.clone())?;
    ensure!(preset.status.success(), "{preset:?}");
    check_audio(&root.join("preset-wet.wav"), 2, &[0.75; 2 * 1031])?;
    // Native stdout diagnostics stay out of the signal, including the partial block.
    node["automation"] = json!({"41":{"mode":"step","points":[[2,0.25],[511,1.5],[513,0.75]]}});
    let output = run("steps", node.clone())?;
    ensure!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["effects"]["processed_frames"], 1031);
    assert!(report["effects"]["error"].is_null());
    assert_eq!(report["effects"]["chain"][0], node);
    check_audio(&root.join("steps-wet.wav"), 2, expected)?;
    node["path"] = json!(crash);
    let rejected = run("wrong-pin", node.clone())?;
    assert!(!rejected.status.success() && !root.join("wrong-pin.wav").exists());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("binary changed"));
    node["binary_sha256"] = json!(batch::sha(crash)?);
    let died = run("crash", node)?;
    ensure!(died.status.success(), "{died:?}");
    let report: Value = serde_json::from_slice(&died.stdout)?;
    assert_eq!(report["complete"], true);
    assert!(report["effects"]["error"].is_string());
    assert_eq!(report["effects"]["processed_frames"], 0);
    check_audio(&root.join("crash.wav"), 2, &[1.; 2 * 1031])?;
    Ok(())
}

#[test]
fn clap_instrument_notes_params_and_catalog() -> Result<()> {
    let Some(cc) = ["gcc", "clang"].into_iter().find(|cc| {
        philoop_engine::helper(cc)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    }) else {
        eprintln!("skipping CLAP synth fixture: gcc or clang required");
        return Ok(());
    };
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let plugins_dir = root.join("plugins");
    fs::create_dir(&plugins_dir)?;
    let synth = plugins_dir.join("synth.clap");
    let gain = plugins_dir.join("gain.clap");
    let broken = plugins_dir.join("broken.clap");
    fs::write(&broken, b"not a valid binary")?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures");
    for (out, src) in [
        (&synth, fixtures.join("synth.clap.c")),
        (&gain, fixtures.join("gain.clap.c")),
    ] {
        let mut compiler = philoop_engine::helper(cc);
        if !cfg!(windows) {
            compiler.arg("-fPIC");
        }
        compiler
            .current_dir(root)
            .args(["-std=c11", "-shared", "-O2"])
            .arg(&src)
            .arg("-o")
            .arg(out);
        if !cfg!(windows) {
            compiler.arg("-lm");
        }
        let status = compiler.status()?;
        ensure!(status.success(), "failed to build {}", out.display());
    }

    // 1. Out-of-process crash-safe catalog scan skips broken binary and caches results.
    let cache = root.join("catalog.json");
    let first = cli(
        root,
        &[
            "scan",
            plugins_dir.to_str().unwrap(),
            "--catalog",
            "--cache",
            cache.to_str().unwrap(),
        ],
    )?;
    assert_eq!(first["summary"]["scanned"], 3);
    assert_eq!(first["summary"]["probed"], 3);
    assert_eq!(first["summary"]["failed"], 1);
    assert_eq!(first["plugins"].as_array().unwrap().len(), 2);
    assert_eq!(first["failed"].as_array().unwrap().len(), 1);
    let synth_entry = first["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "org.philoop.synth")
        .context("missing synth in catalog")?;
    assert_eq!(synth_entry["category"], "instrument");
    assert_eq!(synth_entry["capabilities"]["is_instrument"], true);
    assert_eq!(synth_entry["capabilities"]["supports_note_input"], true);
    assert_eq!(synth_entry["capabilities"]["structured_state"], false);
    assert_eq!(synth_entry["capabilities"]["custom_tools"], false);
    let gain_entry = first["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "org.philoop.gain")
        .context("missing gain in catalog")?;
    assert_eq!(gain_entry["category"], "effect");

    // Second scan hits the cache with zero re-probes.
    let second = cli(
        root,
        &[
            "scan",
            plugins_dir.to_str().unwrap(),
            "--catalog",
            "--cache",
            cache.to_str().unwrap(),
        ],
    )?;
    assert_eq!(second["summary"]["cached"], 3);
    assert_eq!(second["summary"]["probed"], 0);

    // 2. Probe checks formatted display string and 0-input instrument layout.
    let info = cli(root, &["probe", synth.to_str().unwrap()])?;
    assert_eq!(info["format"], "clap");
    assert_eq!(info["category"], "instrument");
    assert_eq!(info["inputs"], 0);
    assert_eq!(info["outputs"], 2);
    assert_eq!(info["params"]["1"]["display"], "50%");

    // 3. Batch render of a 0-input CLAP instrument with MIDI note events.
    let project = json!({
        "format": "philoop.graph/1",
        "rate": 48000,
        "frames": 1024,
        "output": "lead",
        "nodes": {
            "lead": {
                "op": "plugin",
                "path": synth,
                "binary_sha256": info["binary_sha256"],
                "params": {"1": 0.8},
                "events": [
                    {"frame": 16, "midi": [144, 69, 127]},
                    {"frame": 512, "midi": [128, 69, 0]}
                ]
            }
        }
    });
    save(root, &project)?;
    let rendered = cli(root, &["render", "score.json", "--wav", "lead.wav"])?;
    let manifest = Path::new(rendered["manifest"].as_str().unwrap());
    let audio = batch::local::audio(manifest, "lead", [0, 1024])?;
    assert_eq!(audio.channels, 2);
    assert!(audio.row(0)[..16].iter().all(|&s| s == 0.0));
    assert!(audio.row(0)[20..500].iter().any(|&s| s.abs() > 0.4));
    assert!(audio.row(0)[512..].iter().all(|&s| s == 0.0));

    // 4. Direct PluginInstance API: format/parse text, state round-trip, reset.
    let mut inst = philoop_engine::plugin::open(&synth, 0)?;
    assert_eq!(inst.format_param(1, 0.75).as_deref(), Some("75%"));
    assert_eq!(inst.parse_param(1, "40%"), Some(0.4));
    inst.set_param(1, 0.4)?;
    let state = inst.save_state()?.context("expected CLAP synth state")?;
    inst.set_param(1, 0.9)?;
    inst.load_state(&state)?;
    assert!((inst.get_param(1)? - 0.4).abs() < 1e-9);
    Ok(())
}

#[test]
#[cfg(windows)]
fn checkout_discovers_builtin_vst3_without_compilers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = &temp.path().join("philoop");
    fs::create_dir(root)?;
    let bin = temp.path().join("target/release");
    fs::create_dir_all(&bin)?;
    fs::copy(
        env!("CARGO_BIN_EXE_philoop-render"),
        bin.join("philoop-render.exe"),
    )?;
    fs::write(
        root.join("philoop-render.cmd"),
        include_bytes!("../philoop-render.cmd"),
    )?;
    // Named from the checkout, as cmd won't look in the current folder for
    // a bare name where NoDefaultCurrentDirectoryInExePath is set.
    let probe = |args: &str| -> Result<Value> {
        let result = philoop_engine::helper("cmd.exe")
            .current_dir(root)
            .args(["/d", "/c", r".\philoop-render.cmd", "describe"])
            .args(args.split_whitespace())
            .output()?;
        ensure!(result.status.success(), "{result:?}");
        Ok(serde_json::from_slice(&result.stdout)?)
    };
    assert_eq!(probe("--section plugins")?["vst3_build_present"], true);
    assert_eq!(
        probe("--pretty --section plugins")?["vst3_build_present"],
        true
    );
    Ok(())
}

#[test]
fn discovery_batch_and_pcm_export_need_no_interpreter() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let info = cli(root, &["describe"])?;
    let checkout = cli(root, &["describe"])?;
    for name in ["example", "example_files", "plugins", "transport"] {
        assert_eq!(cli(root, &["describe", "--section", name])?, checkout[name]);
    }
    assert_eq!(checkout["example"], info["example"]);
    assert_eq!(checkout["example_files"], json!({}));
    assert!(info["execution"]["core"]["standalone"]
        .as_array()
        .unwrap()
        .contains(&json!("batch")));
    assert_eq!(
        cli(root, &["describe", "--section", "schema"])?,
        info["schema"]
    );
    save(root, &info["example"])?;
    let mut second = info["example"].clone();
    second["frames"] = json!(97);
    fs::write(root.join("short.json"), serde_json::to_vec(&second)?)?;
    let runs = cli(root, &["batch", "score.json", "short.json", "--jobs", "2"])?;
    assert_eq!(runs[0]["frames"], 48000);
    assert_eq!(runs[1]["frames"], 97);
    let manifest = runs[1]["manifest"].as_str().unwrap();
    cli(root, &["export", manifest, "clip.wav", "--pcm16"])?;
    let mut wave = hound::WavReader::open(root.join("clip.wav"))?;
    assert_eq!(wave.spec().bits_per_sample, 16);
    assert_eq!(
        wave.samples::<i16>().collect::<Result<Vec<_>, _>>()?.len(),
        97
    );
    assert_eq!(cli(root, &["render", "short.json"])?["frames"], 97);
    fails(
        root,
        &["batch", "short.json", "--jobs", "0"],
        "jobs must be positive",
    )?;
    Ok(())
}

#[test]
#[ignore = "requires trusted PHILOOP_MSED_VST3"]
fn vst3_steps_bad_index_and_state() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let plugin = std::env::var("PHILOOP_MSED_VST3")?;
    let run = |args: &[&str], success: bool| -> Result<Value> {
        let result = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-render"))
            .current_dir(root)
            .args(args)
            .output()?;
        ensure!(result.status.success() == success, "{result:?}");
        Ok(serde_json::from_slice(if success {
            &result.stdout
        } else {
            &result.stderr
        })?)
    };
    fs::write(root.join("empty.vst3"), [])?;
    run(&["probe", "empty.vst3"], false)?;
    let info = run(&["probe", &plugin], true)?;
    assert_eq!(info["name"], "MSED");
    assert_eq!(info["inputs"], 2);
    assert_eq!(info["outputs"], 2);
    assert_eq!(info["state"], true);
    let (mid, param) = info["params"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, p)| p["name"] == "MidMute")
        .unwrap();
    assert_eq!(param["min"].as_f64(), Some(0.));
    assert_eq!(param["max"].as_f64(), Some(1.));
    run(
        &["probe", &plugin, "--index", &info["count"].to_string()],
        false,
    )?;
    common::write(&root.join("mid.wav"), 2, &vec![0.25; 2 * 96035])?;
    let mut p = json!({"format":"philoop.graph/1","rate":48000,"frames":96035,"output":"wet","nodes":{
        "dry":{"op":"sample","files":{"audio":"mid.wav"}},
        "wet":{"op":"plugin","path":plugin,"binary_sha256":info["binary_sha256"],"inputs":{"audio":"dry"},
               "automation":{(mid):{"mode":"step","points":[[0,0],[48007,1]]}}}
    }});
    save(root, &p)?;
    let first = run(&["render", "score.json"], true)?;
    let path = Path::new(first["manifest"].as_str().unwrap());
    let output = batch::local::audio(path, "wet", [0, 96035])?;
    for ch in 0..2 {
        assert!(output.row(ch)[..48007]
            .iter()
            .all(|s| (*s - 0.25).abs() < 1e-6));
        assert!(output.row(ch)[50000..].iter().all(|s| s.abs() < 1e-6));
    }
    let bytes = batch::local::state(path, "wet", None)?.unwrap();
    assert!(!bytes.is_empty());
    fs::write(root.join("mid.state"), bytes)?;
    p["nodes"]["wet"]
        .as_object_mut()
        .unwrap()
        .remove("automation");
    p["nodes"]["wet"]["files"] = json!({"state":"mid.state"});
    save(root, &p)?;
    let second = run(&["render", "score.json", "--fresh"], true)?;
    let restored = batch::local::audio(
        Path::new(second["manifest"].as_str().unwrap()),
        "wet",
        [0, 96035],
    )?;
    assert!(restored.data.iter().all(|s| s.abs() < 1e-6));
    p["nodes"]["wet"]["params"] = json!({"4294967295":1});
    save(root, &p)?;
    run(&["render", "score.json"], false)?;
    Ok(())
}

#[test]
fn reject_nested_stores_and_all_protected_waves_before_publication() -> Result<()> {
    fn tree(root: &Path) -> Result<std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>> {
        let mut files = std::collections::BTreeMap::new();
        for entry in fs::read_dir(root)? {
            let p = entry?.path();
            if p.is_dir() {
                files.extend(tree(&p)?);
                files.insert(p, vec![]);
            } else {
                files.insert(p.clone(), fs::read(p)?);
            }
        }
        Ok(files)
    }
    let wave = |path: &Path, x: f32| {
        batch::media::write_wav(
            path,
            &json!({"rate":48000,"channels":1,"frames":4,"pcm16":false}),
            &x.to_le_bytes().repeat(4),
        )
    };
    for name in [".philoop", "renamed"] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let input = root.join("pulse.wav");
        wave(&input, 0.5)?;
        save(
            root,
            &json!({"format":"philoop.graph/1","frames":4,"rate":48000,"output":"p","nodes":{"p":{"op":"sample","files":{"audio":"pulse.wav"}}}}),
        )?;
        let rendered = cli(
            root,
            &[
                "render",
                "score.json",
                "--store",
                name,
                "--wav",
                "first.wav",
            ],
        )?;
        let manifest = rendered["manifest"].as_str().unwrap();
        let snap = Path::new(rendered["project"].as_str().unwrap())
            .parent()
            .unwrap();
        let protected = snap.join("copy.wav");
        let dest = protected.to_str().unwrap();
        let before = tree(root)?;
        fails(snap, &["render", "project.json"], "snapshot")?;
        for op in ["plan", "render"] {
            fails(
                root,
                &[
                    op,
                    "score.json",
                    "--store",
                    snap.join("new").to_str().unwrap(),
                ],
                "snapshot",
            )?;
        }
        cli(root, &["plan", "score.json", "--store", "future/store"])?;
        assert_eq!(tree(root)?, before);
        for store in [name, "elsewhere"] {
            fails(
                root,
                &["render", "score.json", "--store", store, "--wav", dest],
                "snapshot",
            )?;
        }
        fails(
            root,
            &[
                "render",
                "score.json",
                "--store",
                "new",
                "--wav",
                "new/out.wav",
            ],
            "outside",
        )?;
        fails(
            root,
            &[
                "preview",
                "score.json",
                "--window",
                "0",
                "2",
                "--window",
                "2",
                "4",
                "--wav",
                "no.wav",
                "--wav",
                dest,
            ],
            "snapshot",
        )?;
        for bad in [
            protected,
            snap.join("pulse.wav"),
            snap.join("missing/child.wav"),
        ] {
            assert!(wave(&bad, 0.25).is_err());
        }
        assert_eq!(tree(root)?, before);
        cli(root, &["verify", manifest])?;
        cli(root, &["collect", "--store", name])?;
        cli(root, &["checkout", manifest, "writable"])?;
        let editable = root.join("writable/pulse.wav");
        assert_eq!(fs::read(&editable)?, fs::read(&input)?);
        wave(&editable, 0.25)?;
        assert_eq!(read(&editable, 1)?, [0.25; 4]);
        assert_eq!(read(&input, 1)?, [0.5; 4]);
        let reused = cli(
            root,
            &[
                "render",
                "score.json",
                "--store",
                name,
                "--base",
                manifest,
                "--wav",
                "second.wav",
            ],
        )?;
        assert_eq!(reused["nodes"]["p"]["cached"], true);
        assert_eq!(
            fs::read(root.join("first.wav"))?,
            fs::read(root.join("second.wav"))?
        );
    }
    Ok(())
}
