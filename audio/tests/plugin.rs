//! Pure-Rust CLAP and VST3 plugin hosting, Batch rendering, and crash-safe
//! out-of-process catalog scanning tests.
mod common;

use anyhow::{bail, ensure, Context, Result};
use philoop_engine::{
    batch,
    plugin::{catalog::PluginCatalog, PluginCategory, PluginFormat},
};
use serde_json::json;
use std::{fs, path::Path};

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
    let worker = Path::new(env!("CARGO_BIN_EXE_philoop-output"));
    let cache = root.join("catalog.json");
    let mut catalog = PluginCatalog::load(&cache)?;
    let first =
        catalog.scan_with_worker(std::slice::from_ref(&plugins_dir), worker, 15.0, Some(1024))?;
    catalog.save(&cache)?;
    assert_eq!(first.scanned, 3);
    assert_eq!(first.probed, 3);
    assert_eq!(first.failed, 1);
    assert_eq!(catalog.plugins.len(), 2);
    assert_eq!(catalog.failed.len(), 1);
    let synth_entry = catalog
        .plugins
        .iter()
        .find(|p| p.id == "org.philoop.synth")
        .context("missing synth in catalog")?;
    assert_eq!(synth_entry.format, PluginFormat::Clap);
    assert_eq!(synth_entry.category, PluginCategory::Instrument);
    assert!(synth_entry.capabilities.is_instrument);
    assert!(synth_entry.capabilities.supports_note_input);
    assert!(!synth_entry.capabilities.structured_state);
    assert!(!synth_entry.capabilities.custom_tools);
    let gain_entry = catalog
        .plugins
        .iter()
        .find(|p| p.id == "org.philoop.gain")
        .context("missing gain in catalog")?;
    assert_eq!(gain_entry.category, PluginCategory::Effect);

    // Second scan hits the cache with zero re-probes.
    let mut reloaded = PluginCatalog::load(&cache)?;
    let second =
        reloaded.scan_with_worker(std::slice::from_ref(&plugins_dir), worker, 15.0, Some(1024))?;
    assert_eq!(second.cached, 3);
    assert_eq!(second.probed, 0);

    // 2. Probe checks formatted display string and 0-input instrument layout.
    let info = philoop_engine::plugin::probe(&synth, 0)?.to_probe_json();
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
    let (rendered, _) = batch::local::run(
        &json!({
            "action": "render",
            "project": project,
            "root": root,
            "store": root.join("store"),
            "targets": ["lead"],
        }),
        |_| bail!("unexpected kernel"),
    )?;
    let manifest = Path::new(rendered["manifest"].as_str().unwrap());
    let audio = batch::local::audio(manifest, "lead", [0, 1024])?;
    assert_eq!(audio.channels, 2);
    assert!(audio.row(0)[..16].iter().all(|&s| s == 0.0));
    assert!(audio.row(0)[20..500].iter().any(|&s| s.abs() > 0.4));
    assert!(audio.row(0)[512..].iter().all(|&s| s == 0.0));

    // 4. Direct PluginInstance API: format/parse text and state round-trip.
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
#[ignore = "requires trusted PHILOOP_MSED_VST3"]
fn vst3_steps_bad_index_and_state() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let plugin = Path::new(&std::env::var("PHILOOP_MSED_VST3")?).to_path_buf();
    let empty = root.join("empty.vst3");
    fs::write(&empty, [])?;
    assert!(philoop_engine::plugin::probe(&empty, 0).is_err());

    let info = philoop_engine::plugin::probe(&plugin, 0)?.to_probe_json();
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
    assert!(
        philoop_engine::plugin::probe(&plugin, info["count"].as_u64().unwrap() as u32).is_err()
    );

    common::write(&root.join("mid.wav"), 2, &vec![0.25; 2 * 96035])?;
    let store = root.join("store");
    let mut project = json!({
        "format": "philoop.graph/1",
        "rate": 48000,
        "frames": 96035,
        "output": "wet",
        "nodes": {
            "dry": {"op": "sample", "files": {"audio": "mid.wav"}},
            "wet": {
                "op": "plugin",
                "path": plugin,
                "binary_sha256": info["binary_sha256"],
                "inputs": {"audio": "dry"},
                "automation": {(mid): {"mode": "step", "points": [[0, 0], [48007, 1]]}}
            }
        }
    });
    let (first, _) = batch::local::run(
        &json!({
            "action": "render",
            "project": project,
            "root": root,
            "store": store,
            "targets": ["wet"],
        }),
        |_| bail!("unexpected kernel"),
    )?;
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
    project["nodes"]["wet"]
        .as_object_mut()
        .unwrap()
        .remove("automation");
    project["nodes"]["wet"]["files"] = json!({"state": "mid.state"});
    let (second, _) = batch::local::run(
        &json!({
            "action": "render",
            "project": project,
            "root": root,
            "store": store,
            "targets": ["wet"],
            "fresh": true,
        }),
        |_| bail!("unexpected kernel"),
    )?;
    let restored = batch::local::audio(
        Path::new(second["manifest"].as_str().unwrap()),
        "wet",
        [0, 96035],
    )?;
    assert!(restored.data.iter().all(|s| s.abs() < 1e-6));
    project["nodes"]["wet"]["params"] = json!({"4294967295": 1});
    assert!(batch::local::run(
        &json!({
            "action": "render",
            "project": project,
            "root": root,
            "store": store,
            "targets": ["wet"],
        }),
        |_| bail!("unexpected kernel"),
    )
    .is_err());
    Ok(())
}
