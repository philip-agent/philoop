//! Native session API, exercised with synthetic audio and no devices.
mod common;
use anyhow::Result;
use common::{check_audio, write};
use philoop_engine::batch::session;
use serde_json::json;

#[test]
fn standalone_rehearsal_uses_the_live_controller_without_an_interpreter() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let dry = [0.375f32; 1031];
    write(&root.join("source.wav"), 1, &dry)?;
    let graph = json!({
        "nodes":{"a":{"op":"input","channel":0},"b":{"op":"control","value":0.25}},
        "outputs":["a","b"]
    });
    let mut req = json!({
        "binary": env!("CARGO_BIN_EXE_philoop-output"),
        "mode": "rehearse",
        "wait": true,
        "source": root.join("source.wav"),
        "take": root.join("take.wav"),
        "graph": graph,
        "taps": ["a", "b"],
    });
    assert!(session::run(&req)
        .unwrap_err()
        .to_string()
        .contains("monitor_file"));
    assert!(!root.join("take.wav").exists());
    req["monitor_file"] = json!(root.join("mix.wav"));
    let report = session::run(&req)?;
    assert_eq!(report["graph"]["taps"], json!(["a", "b"]));
    assert_eq!(report["complete"], true);
    check_audio(&root.join("take.wav"), 1, &dry)?;
    check_audio(
        &root.join("mix.wav"),
        2,
        &[0.375f32, 0.25].repeat(dry.len()),
    )?;
    Ok(())
}

#[test]
fn host_tokens_isolate_sessions_and_preserve_startup_failures() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let token = "test-controller";
    let mut req = json!({"binary":env!("CARGO_BIN_EXE_philoop-output"),"mode":"rehearse","wait":false,
        "source":root.join("missing.wav"),"take":root.join("dry.wav"),"monitor_file":root.join("monitor.wav"),
        "graph":{"nodes":{"a":{"op":"input","channel":0}},"outputs":["a"]},"token":token});
    session::run(&req)?;
    let status = json!({"token":token,"control":"command","message":{"op":"status"}});
    let wait = json!({"token":token,"control":"wait","timeout":4});
    assert!(session::run(&status)
        .unwrap_err()
        .to_string()
        .contains("cannot open WAV"));
    assert!(session::run(&wait)
        .unwrap_err()
        .to_string()
        .contains("cannot open WAV"));
    // Reusing a token without releasing it must fail before another take can start.
    req["source"] = json!(root.join("available.wav"));
    write(&root.join("available.wav"), 1, &[0.25; 80])?;
    assert!(session::run(&req).is_err());
    session::run(&json!({"control":"release","token":token}))?;
    assert!(session::run(&wait).is_err());
    session::run(&req)?;
    assert_eq!(session::run(&wait)?["frames"], 80);
    session::run(&json!({"control":"release","token":token}))?;
    check_audio(&root.join("dry.wav"), 1, &[0.25; 80])?;
    Ok(())
}
