//! Store collection must be safe without a compiler or audio device.
mod common;

use anyhow::Result;
use common::{check_audio, cli, fails, write};
use philoop_engine::batch;
use serde_json::{json, Value};
use std::{fs, path::Path};

fn score(root: &Path, frames: usize, gain: f64) -> Result<()> {
    let voice = root.join("voice.wav");
    if !voice.exists() {
        write(&voice, 1, &vec![0.25; frames])?;
    }
    let project = json!({"format":"philoop.graph/1","rate":48000,"frames":frames,"output":"out","nodes":{
        "v":{"op":"sample","files":{"audio":"voice.wav"}},
        "out":{"op":"mix","inputs":{"x":"v"},"params":{"x":gain}}
    }});
    fs::write(root.join("score.json"), serde_json::to_vec(&project)?)?;
    Ok(())
}

fn render(root: &Path) -> Result<Value> {
    cli(root, &["render", "score.json"])
}

fn manifest(run: &Value) -> &str {
    run["manifest"].as_str().unwrap()
}

fn retire(root: &Path, run: &Value) -> Result<Value> {
    cli(root, &["collect", "--apply", "--retire", manifest(run)])
}

#[test]
fn retirement_preserves_shared_content_and_predicts_physical_usage() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let store = root.join(".philoop");
    assert_eq!(cli(root, &["inventory"])?["bytes"], 0);
    assert_eq!(cli(root, &["collect", "--apply"])?["reclaimable_bytes"], 0);
    assert!(!store.exists());

    score(root, 64, 1.0)?;
    let first = render(root)?;
    let shared = render(root)?;
    score(root, 64, 0.75)?;
    let edited = render(root)?;
    let usage = cli(root, &["inventory", "--budget-bytes", "1"])?;
    assert_eq!(usage["counts"]["runs"], 3);
    assert_eq!(usage["counts"]["projects"], 2);
    assert_eq!(usage["counts"]["objects"], 3);
    assert_eq!(
        usage["over_budget_bytes"],
        usage["bytes"].as_u64().unwrap() - 1
    );
    if first["storage"]["fallback_bytes"] == 0 && edited["storage"]["fallback_bytes"] == 0 {
        assert_eq!(
            usage["logical_bytes"].as_u64().unwrap() - usage["bytes"].as_u64().unwrap(),
            2 * root.join("voice.wav").metadata()?.len()
        );
    }

    let mut args = vec![
        "collect",
        "--budget-bytes",
        "0",
        "--retire",
        manifest(&first),
    ];
    let plan = cli(root, &args)?;
    assert_eq!(
        plan["reclaimable_bytes"],
        fs::metadata(manifest(&first))?.len()
    );
    args.extend(["--retire", manifest(&shared), "--retire", manifest(&first)]);
    let mut plan = cli(root, &args)?;
    assert_eq!(plan["applied"], false);
    assert_eq!(plan["retired"].as_array().unwrap().len(), 2);
    assert_eq!(plan["candidates"]["assets"], json!([]));
    assert_eq!(plan["candidates"]["projects"], json!([first["snapshot"]]));
    assert_eq!(
        plan["candidates"]["objects"],
        json!([first["nodes"]["out"]["key"]])
    );
    assert_eq!(cli(root, &["inventory"])?["bytes"], usage["bytes"]);
    args.push("--apply");
    plan["applied"] = json!(true);
    assert_eq!(cli(root, &args)?, plan);
    assert!(!Path::new(manifest(&first)).exists());
    assert!(!Path::new(manifest(&shared)).exists());
    assert_eq!(cli(root, &["inventory"])?["bytes"], plan["projected_bytes"]);
    cli(root, &["verify", manifest(&edited)])?;
    cli(root, &["export", manifest(&edited), "result.wav"])?;
    check_audio(&root.join("result.wav"), 1, &[0.1875; 64])?;
    retire(root, &edited)?;
    assert_eq!(cli(root, &["inventory"])?["bytes"], 0);
    check_audio(&root.join("voice.wav"), 1, &[0.25; 64])?;
    Ok(())
}

#[test]
fn metrics_and_targets_keep_only_retained_objects() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    score(root, 64, 1.0)?;
    let run = render(root)?;
    let metrics = cli(root, &["render", "score.json", "--retain", "metrics"])?;
    let targets = cli(root, &["render", "score.json", "--retain", "targets"])?;
    let report = retire(root, &run)?;
    assert_eq!(
        report["candidates"]["objects"],
        json!([run["nodes"]["v"]["key"]])
    );
    cli(root, &["verify", manifest(&targets)])?;
    retire(root, &targets)?;
    cli(root, &["verify", manifest(&metrics)])?;
    assert!(Path::new(metrics["project"].as_str().unwrap()).is_file());
    assert_eq!(cli(root, &["inventory"])?["counts"]["objects"], 0);
    cli(root, &["verify", manifest(&render(root)?)])?;
    Ok(())
}

#[test]
fn repeated_chunks_survive_retiring_the_base() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let frames = 48000 * 3 + 17;
    score(root, frames, 1.0)?;
    let first = render(root)?;
    assert_eq!(cli(root, &["inventory"])?["counts"]["chunks"], 2);
    score(root, frames, 0.75)?;
    let edited = cli(root, &["render", "score.json", "--base", manifest(&first)])?;
    let plan = retire(root, &first)?;
    assert_eq!(plan["candidates"]["chunks"], json!([]));
    assert_eq!(plan["candidates"]["objects"].as_array().unwrap().len(), 1);
    cli(root, &["verify", manifest(&edited)])?;
    assert_eq!(cli(root, &["inventory"])?["counts"]["chunks"], 4);
    let plan = retire(root, &edited)?;
    assert_eq!(plan["candidates"]["chunks"].as_array().unwrap().len(), 4);
    assert_eq!(cli(root, &["inventory"])?["bytes"], 0);
    Ok(())
}

#[test]
fn unknown_foreign_and_tampered_runs_block_all_deletions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    score(root, 64, 1.0)?;
    let a = render(root)?;
    let b = render(root)?;
    let path = Path::new(manifest(&a));
    let outside = root.join(path.file_name().unwrap());
    fs::copy(path, &outside)?;
    for bad in [outside.to_str().unwrap(), a["project"].as_str().unwrap()] {
        fails(
            root,
            &["collect", "--apply", "--retire", bad],
            "directly inside",
        )?;
    }
    fails(
        root,
        &[
            "collect",
            "--apply",
            "--retire",
            &format!(".philoop/runs/{}.json", "1".repeat(32)),
        ],
        "unknown run",
    )?;
    let raw = fs::read_to_string(manifest(&b))?;
    let args = ["collect", "--apply", "--retire", manifest(&a)];
    for (field, replacement, reason) in [
        ("snapshot", json!("../outside"), "missing project snapshot"),
        ("nodes", json!({}), "run differs from snapshot"),
        ("retain", json!("metrics"), "invalid run retention"),
    ] {
        let mut edited: Value = serde_json::from_str(&raw)?;
        edited[field] = replacement;
        fs::write(manifest(&b), serde_json::to_vec(&edited)?)?;
        fails(root, &args, reason)?;
        assert!(path.is_file());
    }
    let mut edited: Value = serde_json::from_str(&raw)?;
    edited["nodes"]["out"]["key"] = json!("../other");
    fs::write(manifest(&b), serde_json::to_vec(&edited)?)?;
    fails(root, &args, "invalid object identifier")?;
    fs::write(manifest(&b), raw.replacen('{', r#"{"\u0072ate":48000,"#, 1))?;
    fails(root, &args, "duplicate JSON field")?;
    cli(root, &["verify", manifest(&a)])?;
    assert_eq!(fs::read(outside)?, fs::read(path)?);
    Ok(())
}

#[test]
fn unexpected_files_and_corruption_prevent_even_orphan_removal() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    score(root, 64, 1.0)?;
    let run = render(root)?;
    let store = root.join(".philoop");
    let obj = store
        .join("objects")
        .join(run["nodes"]["v"]["key"].as_str().unwrap());
    let project = Path::new(run["project"].as_str().unwrap())
        .parent()
        .unwrap();
    let args = ["collect", "--retire", manifest(&run), "--apply"];
    for path in [obj.join("notes"), project.join("extra.wav")] {
        fs::write(&path, b"user data")?;
        fails(root, &args, "unexpected file")?;
        assert_eq!(fs::read(&path)?, b"user data");
        assert!(Path::new(manifest(&run)).is_file());
        fs::remove_file(&path)?;
    }
    let (audio, reason) = if let Some(hash) = run["nodes"]["v"]["chunks"]["hashes"][0].as_str() {
        (store.join("chunks").join(hash), "corrupt object")
    } else {
        (obj.join("audio.npy"), "invalid audio file")
    };
    fs::write(&audio, b"edited")?;
    cli(root, &["inventory"])?;
    fails(root, &args, reason)?;
    assert!(Path::new(manifest(&run)).is_file());
    fs::remove_file(manifest(&run))?;
    fails(root, &["collect", "--apply"], reason)?;
    assert_eq!(fs::read(&audio)?, b"edited");
    assert!(obj.is_dir() && project.is_dir());
    Ok(())
}

#[test]
fn orphan_cleanup_leaves_unmanaged_files_alone() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    score(root, 64, 1.0)?;
    let run = render(root)?;
    let store = root.join(".philoop");
    let pending = store.join("objects/tmp-scratch");
    fs::create_dir(&pending)?;
    let paths = [
        store.join("README"),
        store.join("assets/notes"),
        pending.join("work"),
    ];
    for path in &paths {
        fs::write(path, b"foreign")?;
    }
    fs::remove_file(manifest(&run))?;
    assert!(
        cli(root, &["collect"])?["reclaimable_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    cli(root, &["collect", "--apply"])?;
    assert_eq!(cli(root, &["inventory"])?["bytes"], 0);
    for path in paths {
        assert_eq!(fs::read(path)?, b"foreign");
    }
    Ok(())
}

#[test]
fn unmarked_stores_are_never_adopted() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let store = root.join(".philoop");
    let lock = store.join(".philoop.lock");
    let chunks = store.join("chunks");
    fs::create_dir_all(&chunks)?;
    let raw = root.join("unrelated");
    fs::write(&raw, b"belongs to another program")?;
    let item = chunks.join(batch::sha(&raw)?);
    fs::copy(&raw, &item)?;
    fs::create_dir(store.join("runs"))?;
    let bad = store.join("runs").join(format!("{}.json", "0".repeat(32)));
    fs::write(&bad, "{}")?;
    fails(root, &["collect", "--apply"], "unrecognized store")?;
    assert!(!lock.exists());
    assert_eq!(fs::read_to_string(&bad)?, "{}");
    fs::remove_file(bad)?;
    fails(root, &["collect", "--apply"], "unrecognized store")?;
    assert_eq!(fs::read(&item)?, fs::read(raw)?);
    assert!(!lock.exists());
    score(root, 64, 1.0)?;
    assert!(render(root).is_err());
    assert!(!lock.exists());
    let fresh = tempfile::tempdir()?;
    let root = fresh.path();
    score(root, 64, 1.0)?;
    let run = render(root)?;
    let lock = root.join(".philoop/.philoop.lock");
    fs::remove_file(&lock)?;
    assert!(retire(root, &run).is_err());
    assert!(Path::new(manifest(&run)).is_file());
    assert!(!lock.exists());
    Ok(())
}

#[test]
fn linked_markers_must_never_authorize_deletion() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    score(root, 64, 1.0)?;
    let run = render(root)?;
    let marker = root.join(".philoop/.philoop.lock");
    fs::hard_link(&marker, root.join("other.lock"))?;
    fails(
        root,
        &["collect", "--apply", "--retire", manifest(&run)],
        "invalid Philoop lock file",
    )?;
    assert!(Path::new(manifest(&run)).is_file());
    Ok(())
}

#[cfg(unix)]
#[test]
fn path_normalization_never_hides_links_to_a_store_or_chunk() -> Result<()> {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    score(root, 64, 1.0)?;
    let run = render(root)?;
    let store = root.join(".philoop");
    symlink(&store, root.join("alias"))?;
    for (alias, reason) in [
        ("alias", "plain store entry"),
        ("missing/../alias", "missing directory"),
        ("alias/../.philoop", "plain store entry"),
    ] {
        fails(
            root,
            &[
                "collect",
                "--store",
                alias,
                "--apply",
                "--retire",
                manifest(&run),
            ],
            reason,
        )?;
    }
    let outside = root.join("foreign");
    fs::write(&outside, b"foreign")?;
    fs::create_dir_all(store.join("chunks"))?;
    symlink(&outside, store.join("chunks").join(batch::sha(&outside)?))?;
    fails(
        root,
        &["collect", "--apply", "--retire", manifest(&run)],
        "plain store entry",
    )?;
    assert!(Path::new(manifest(&run)).is_file());
    assert_eq!(fs::read(outside)?, b"foreign");
    Ok(())
}
