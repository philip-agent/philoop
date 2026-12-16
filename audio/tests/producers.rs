//! Host-independent producer contracts, with absolute reference samples.
use anyhow::Result;
use philoop_engine::batch::{
    self,
    local::{self, Block},
    Signal,
};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn project(root: &Path) -> Result<Value> {
    fs::write(root.join("event.rs"), include_bytes!("producers.rs"))?;
    Ok(
        json!({"action":"render","root":root,"store":root.join("cache"),
        "project":{"format":"philoop.graph/1","rate":48000,"frames":48011,"output":"mix","seed":773,
        "nodes":{"tone":{"op":"kernel","source":"event.rs","capabilities":{"range":true},
            "events":[{"frame":202,"id":1},{"frame":0,"id":2},{"frame":202,"id":3}]},
            "mix":{"op":"mix","inputs":{"direct":"tone"},"params":{"direct":0.5}}}}}),
    )
}

fn noise(c: Block<'_>) -> Result<Signal> {
    assert_eq!(
        c.events
            .iter()
            .map(|e| e["id"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [2, 1, 3]
    );
    let mut s = Signal::new(1, c.stop - c.start)?;
    for i in c.start..c.stop {
        s.data[i - c.start] = (c.uniform(i as u64) - 0.5) as f32;
    }
    Ok(s)
}

#[test]
fn seeded_windows_duplicate_offsets_and_active_notes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut q = project(tmp.path())?;
    let (r, _) = local::run(&q, noise)?;
    let path = Path::new(r["manifest"].as_str().unwrap());
    q["action"] = json!("preview");
    q["fresh"] = json!(true);
    q["windows"] = json!([[47998, 48011], [201, 204], [3, 9], [201, 204]]);
    let (m, clips) = local::run(&q, noise)?;
    for clip in m["clips"].as_array().unwrap() {
        let get = |k: &str| clip[k].as_u64().unwrap() as usize;
        let expected = local::audio(path, "mix", [get("start"), get("stop")])?;
        let at = get("offset");
        assert_eq!(expected.data, clips["mix"].data[at..at + get("frames")]);
    }
    q["project"]["seed"] = json!(122);
    assert_ne!(clips["mix"].data, local::run(&q, noise)?.1["mix"].data);
    Ok(())
}

#[test]
fn checkout_and_fresh_replay_without_original_sources() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut q = project(root)?;
    fs::write(root.join("prompt.txt"), "use paired velocities")?;
    q["project"]["attachments"] = json!({"notes":"prompt.txt"});
    let (a, _) = local::run(&q, noise)?;
    fs::write(root.join("prompt.txt"), "alternate velocities")?;
    let (b, _) = local::run(&q, |_| unreachable!())?;
    assert_ne!(a["snapshot"], b["snapshot"]);
    assert_eq!(b["nodes"]["mix"]["cached"], true);
    fs::remove_file(root.join("event.rs"))?;
    fs::remove_file(root.join("prompt.txt"))?;
    let path = batch::checkout(&root.join("cache"), &a, &root.join("checkout"))?;
    assert_eq!(
        fs::read_to_string(root.join("checkout/prompt.txt"))?,
        "use paired velocities"
    );
    let (new, _) = local::run(
        &json!({"action":"render","path":path,"store":root.join("fresh"),"fresh":true}),
        noise,
    )?;
    assert_eq!(a["nodes"]["mix"]["sha256"], new["nodes"]["mix"]["sha256"]);
    Ok(())
}

#[test]
fn malformed_output_never_commits_a_manifest() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let q = project(root)?;
    for invalid in 0..3 {
        let r = local::run(&q, |c| {
            let mut s = Signal::new(1, c.stop - c.start)?;
            match invalid {
                0 => s.data[1024] = f32::NAN,
                1 => s.channels = 2,
                _ => s.frames += 1,
            }
            Ok(s)
        });
        assert!(r.is_err());
    }
    let runs = root.join("cache/runs");
    assert!(!runs.exists() || fs::read_dir(&runs)?.next().is_none());
    local::run(&q, noise)?;
    assert_eq!(fs::read_dir(runs)?.count(), 1);
    Ok(())
}

#[test]
fn local_whole_timeline_survives_playback_restrictions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut q = project(tmp.path())?;
    q["project"]["nodes"]["tone"]["capabilities"] = json!({"channels":4});
    q["action"] = json!("preview");
    q["start"] = json!(5000);
    q["stop"] = json!(5004);
    let (m, clips) = local::run(&q, |c| {
        assert_eq!((c.start, c.stop), (0, 48011));
        let mut s = Signal::new(4, c.stop)?;
        s.row_mut(3)[5002] = 0.5;
        Ok(s)
    })?;
    assert_eq!(m["plan"]["nodes"]["tone"]["action"], "full");
    assert_eq!(clips["mix"].row(3), [0., 0., 0.25, 0.]);
    Ok(())
}

#[test]
fn channel_precision_and_nonfinite_rejection() -> Result<()> {
    let left = [1f64, 1. + f64::EPSILON, -1., -1.];
    let right = [1f64, 1., -1., -1.];
    let req = json!({"op":"compare","channels":2});
    let measure = |x: &[f64]| {
        batch::media::measure::<f64>(&req, bytemuck::cast_slice(x), bytemuck::cast_slice(&right))
    };
    let diff = measure(&left)?;
    assert_eq!(diff["equal"], false);
    assert_eq!(diff["peak_error"].as_f64(), Some(f64::EPSILON));
    assert_eq!(diff["rms_error"].as_f64(), Some(f64::EPSILON * 0.5));
    assert!(measure(&[f64::NAN; 4]).is_err());
    assert!(measure(&left[..3]).is_err());
    Ok(())
}

#[test]
fn network_rejects_wrong_width_and_nonfinite_channels() {
    let req = json!({"block":512,"frames":13,"nodes":[["a",1,[]]]});
    for data in [vec![], vec![vec![0.; 12]], vec![vec![f64::INFINITY; 13]]] {
        assert!(batch::network::run(&req, |_, _, _| Ok(data.clone())).is_err());
    }
}

#[test]
#[ignore = "requires a pinned local Docker image in PHILOOP_SANDBOX_TEST_IMAGE"]
fn real_container_transfers_only_ephemeral_finite_patch_audio() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = std::env::var("PHILOOP_SANDBOX_TEST_IMAGE")?;
    let project = json!({"format":"philoop.graph/1","rate":48000,"frames":100,"output":"voice","nodes":{
        "voice":{"op":"patch","graph":{"nodes":{"level":{"op":"control","value":0.125}},"outputs":["level"]}},
        "unused":{"op":"sample","files":{"audio":"absent.wav"}}}});
    let req = json!({"action":"host_sandbox","project":project,"root":tmp.path(),"image":image,"start":97,"stop":100});
    let mut result = None;
    let r = batch::iteration::dispatch(&req, &mut |clip| {
        result = Some(batch::read_npy(
            Path::new(clip["path"].as_str().unwrap()),
            1,
            3,
            [0, 3],
        )?);
        Ok(())
    })?;
    assert_eq!(result.unwrap().data, [0.125; 3]);
    assert_eq!(r["manifest"]["execution"], "sandboxed");
    assert!(fs::read_dir(tmp.path())?.next().is_none());
    Ok(())
}
