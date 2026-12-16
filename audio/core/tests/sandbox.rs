//! A failed standalone sandbox request must never become a trusted render.
use anyhow::Result;
use serde_json::{json, Value};
use std::fs;

#[test]
fn missing_local_engine_rejects_native_preview_before_export() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let p = json!({"format":"philoop.graph/1","rate":48000,"frames":100,"output":"voice",
    "nodes":{"voice":{"op":"patch","graph":{
        "nodes":{"level":{"op":"control","value":0.125}},"outputs":["level"]
    }}}});
    fs::write(root.join("score.json"), serde_json::to_vec(&p)?)?;
    let image = format!("sha256:{}", "3".repeat(64));
    for (id, reason) in [("latest", "image"), (image.as_str(), "local Docker")] {
        let output = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-render"))
            .current_dir(&root)
            .env("PATH", "")
            .env("PHILOOP_SANDBOX_IMAGE", id)
            .args([
                "sandbox",
                "score.json",
                "--start",
                "97",
                "--stop",
                "100",
                "--wav",
                "preview.wav",
            ])
            .output()?;
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
        let error: Value = serde_json::from_slice(&output.stderr)?;
        assert!(
            error["message"].as_str().unwrap().contains(reason),
            "{error}"
        );
        assert!(!root.join("preview.wav").exists());
        assert!(!root.join(".philoop").exists());
    }
    Ok(())
}
