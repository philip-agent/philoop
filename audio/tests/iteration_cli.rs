//! Exercise planning, excerpts and retention from fresh standalone processes.
mod common;

use anyhow::Result;
use common::{check_audio, cli, fails, write};
use serde_json::json;
use std::{fs, path::Path};

fn score(root: &Path, gain: f32) -> Result<()> {
    let project = json!({"format":"philoop.graph/1","rate":48000,"frames":32,"output":"print","nodes":{
        "dry":{"op":"sample","files":{"audio":"dry.wav"}},
        "print":{"op":"mix","inputs":{"x":"dry"},"params":{"x":gain}}
    }});
    Ok(fs::write(root.join("score.json"), project.to_string())?)
}

fn fixture() -> Result<(tempfile::TempDir, [f32; 32])> {
    let tmp = tempfile::tempdir()?;
    let dry = std::array::from_fn(|i| i as f32 / 32.);
    write(&tmp.path().join("dry.wav"), 1, &dry)?;
    score(tmp.path(), 0.25)?;
    Ok((tmp, dry))
}

fn args<'a>(op: &'a str, options: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![op, "score.json", "--store", "store"];
    args.extend_from_slice(options);
    args
}

#[test]
fn preview_exports_the_first_requested_target_without_a_store() -> Result<()> {
    let (tmp, dry) = fixture()?;
    let root = tmp.path();
    let info = cli(root, &["describe", "--section", "execution", "--pretty"])?;
    assert!(info["preview"].is_string());
    assert_eq!(cli(root, &args("plan", &[]))?["retain"], "all");
    let span = [
        "--start", "5", "--stop", "17", "--target", "dry", "--target", "print", "--pretty",
    ];
    let plan = cli(root, &args("plan", &span))?;
    assert_eq!(plan["span"], json!([5, 17]));
    assert_eq!(plan["targets"], json!(["dry", "print"]));
    assert_eq!(plan["retain"], "targets");
    let mut preview = args("preview", &span);
    preview.extend(["--wav", "clip.wav"]);
    assert_eq!(cli(root, &preview)?["targets"], plan["targets"]);
    check_audio(&root.join("clip.wav"), 1, &dry[5..17])?;
    let mut metrics = args("preview", &span);
    metrics.extend(["--retain", "metrics"]);
    assert_eq!(cli(root, &metrics)?["retain"], "metrics");
    assert!(!root.join("store").exists());
    Ok(())
}

#[test]
fn windows_export_first_target_in_request_order() -> Result<()> {
    let (tmp, dry) = fixture()?;
    let root = tmp.path();
    let options = [
        "--window", "28", "32", "--window", "1", "7", "--window", "3", "6", "--target", "dry",
        "--target", "print",
    ];
    let plan = cli(root, &args("plan", &options))?;
    assert_eq!(plan["totals"]["compute_frames"], 20);
    assert_eq!(plan["windows"], json!([[28, 32], [1, 7], [3, 6]]));
    let mut preview = args("preview", &options);
    preview.extend([
        "--wav",
        "first.wav",
        "--wav",
        "second.wav",
        "--wav",
        "third.wav",
    ]);
    let result = cli(root, &preview)?;
    assert_eq!(result["plan"]["windows"], plan["windows"]);
    check_audio(&root.join("first.wav"), 1, &dry[28..])?;
    check_audio(&root.join("second.wav"), 1, &dry[1..7])?;
    check_audio(&root.join("third.wav"), 1, &dry[3..6])?;
    let mut metrics = args("preview", &options);
    metrics.extend(["--retain", "metrics"]);
    assert_eq!(
        cli(root, &metrics)?["clips"][2]["stats"]["dry"]["frames"],
        3
    );
    assert!(!root.join("store").exists());
    Ok(())
}

#[test]
fn invalid_window_exports_do_not_write_files() -> Result<()> {
    let (tmp, dry) = fixture()?;
    let root = tmp.path();
    let mut request = args(
        "preview",
        &[
            "--window", "1", "7", "--window", "28", "32", "--wav", "clip.wav",
        ],
    );
    fails(root, &request, "one --wav")?;
    request.extend(["--wav", "./clip.wav"]);
    fails(root, &request, "different --wav")?;
    *request.last_mut().unwrap() = "dry.wav";
    fails(root, &request, "already exists")?;
    check_audio(&root.join("dry.wav"), 1, &dry)?;
    assert!(!root.join("clip.wav").exists());
    assert!(!root.join("store").exists());
    Ok(())
}

#[test]
fn metrics_plan_compares_gain_with_a_targets_only_baseline() -> Result<()> {
    let (tmp, _) = fixture()?;
    let root = tmp.path();
    let run = cli(root, &args("render", &["--retain", "targets"]))?;
    assert_eq!(run["nodes"]["print"]["retained"], true);
    assert_eq!(run["nodes"]["dry"]["retained"], false);
    score(root, 0.5)?;
    let base = run["manifest"].as_str().unwrap();
    let plan = cli(
        root,
        &args("plan", &["--base", base, "--retain", "metrics"]),
    )?;
    assert_eq!(plan["nodes"]["print"]["reasons"], json!(["params"]));
    assert_eq!(plan["totals"]["retained_nodes"], json!([]));
    let batch = cli(
        root,
        &args("batch", &["--retain", "metrics", "--jobs", "1"]),
    )?;
    assert_eq!(batch[0]["nodes"]["print"]["retained"], false);
    Ok(())
}

#[test]
fn invalid_requests_leave_no_store_or_export() -> Result<()> {
    let (tmp, _) = fixture()?;
    let root = tmp.path();
    for mut request in [
        args("render", &[]),
        args("preview", &["--start", "0", "--stop", "2"]),
    ] {
        request.extend(["--retain", "metrics", "--wav", "clip.wav"]);
        fails(root, &request, "--wav")?;
    }
    fails(root, &args("plan", &["--start", "1"]), "start < stop")?;
    fails(
        root,
        &args("preview", &["--start", "2", "--stop", "1"]),
        "start < stop",
    )?;
    assert!(!root.join("store").exists());
    assert!(!root.join("clip.wav").exists());
    Ok(())
}
