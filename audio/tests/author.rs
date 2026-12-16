//! Portable replacements for authoring callbacks and reference signals.
use anyhow::Result;
use philoop_engine::batch::{
    self,
    local::{self, Block},
    Signal,
};
use serde_json::{json, Value};
use std::{fs, path::Path};

#[test]
fn delay_feedback_is_partition_independent() -> Result<()> {
    for block in [1, 4, 4096] {
        let audio = batch::network::run(
            &json!({"frames":11,"block":block,"nodes":[["a",1,[["echo","b",3]]],["b",1,[["in","a",0]]]]}),
            |id, range, ports| {
                if id == "b" {
                    return Ok(ports["in"].clone());
                }
                let mut samples = ports["echo"][0].clone();
                for x in &mut samples {
                    *x *= 0.5;
                }
                if range.start == 0 {
                    samples[0] = 1.;
                }
                Ok(vec![samples])
            },
        )?;
        assert_eq!(
            audio["b"][0],
            [1., 0., 0., 0.5, 0., 0., 0.25, 0., 0., 0.125, 0.]
        );
    }
    Ok(())
}

fn accumulate(c: Block<'_>) -> Result<Signal> {
    let mut out = Signal::new(1, c.stop - c.start)?;
    if c.name == "source" {
        for event in c.events {
            let at = event["frame"].as_u64().unwrap() as usize;
            if (c.start..c.stop).contains(&at) {
                out.data[at - c.start] = event["gain"].as_f64().unwrap() as f32;
            }
        }
    } else {
        let mut sum = if c.state.is_empty() {
            0.
        } else {
            f32::from_le_bytes(c.state[..].try_into()?)
        };
        let input = &c.inputs["in"].data;
        let next = c.future.get("in");
        let gains = c.curve("gain", 1.)?;
        for (i, y) in out.data.iter_mut().enumerate() {
            sum += input[i]
                + input
                    .get(i + 1)
                    .or_else(|| next.map(|s| &s.data[0]))
                    .copied()
                    .unwrap_or(0.);
            *y = sum * gains[i] as f32;
        }
        *c.state = sum.to_le_bytes().to_vec();
    }
    Ok(out)
}
#[test]
fn late_edit_restores_verified_state_with_future_and_sparse_reads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(root.join("author.rs"), include_bytes!("author.rs"))?;
    let mut q = json!({"action":"render","root":root,"store":root.join("cache"),
    "project":{"format":"philoop.graph/1","frames":83,"rate":48000,"output":"fx","nodes":{
        "source":{"op":"kernel","source":"author.rs","capabilities":{"range":true,"event_causal":true},
        "events":[{"frame":8,"gain":1.0},{"frame":65,"gain":0.25}]},
        "fx":{"op":"kernel","source":"author.rs","inputs":{"in":"source"},"capabilities":{"block":8,"checkpoint_every":2,"lookahead":1},
        "automation":{"gain":{"mode":"step","points":[[0,1.0],[66,0.5]]}}}
    }}});
    let (first, _) = local::run(&q, accumulate)?;
    q["base"] = first["manifest"].clone();
    q["project"]["nodes"]["source"]["events"][1]["gain"] = json!(0.5);
    let mut preview = q.clone();
    preview["action"] = json!("preview");
    preview["windows"] = json!([[63, 70], [27, 33], [63, 70]]);
    let (result, clips) = local::run(&preview, accumulate)?;
    let (edited, _) = local::run(&q, accumulate)?;
    let (cold, _) = local::run(
        &{
            q["fresh"] = json!(true);
            q
        },
        accumulate,
    )?;
    assert_eq!(
        cold["nodes"]["fx"]["sha256"],
        edited["nodes"]["fx"]["sha256"]
    );
    let path = Path::new(edited["manifest"].as_str().unwrap());
    batch::verify(path, None, None)?;
    assert_eq!(
        local::state(path, "fx", Some(16))?,
        Some(2f32.to_le_bytes().to_vec())
    );
    assert!(local::state(path, "fx", Some(17)).is_err());
    let signal = local::audio(path, "fx", [0, 83])?;
    assert_eq!(&signal.data[63..70], &[2., 2.5, 3., 1.5, 1.5, 1.5, 1.5]);
    for entry in result["clips"].as_array().unwrap() {
        let at = |k: &str| entry[k].as_u64().unwrap() as usize;
        assert_eq!(
            &clips["fx"].data[at("offset")..at("offset") + at("frames")],
            &signal.data[at("start")..at("stop")]
        );
    }
    assert!(result["plan"]["nodes"]["fx"]["resume"]["frame"]
        .as_u64()
        .is_some_and(|n| n > 0));
    Ok(())
}

#[test]
fn fixed_block_score_views_survive_late_edits_and_short_tail() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(root.join("voice.rs"), include_bytes!("author.rs"))?;
    let mut q = json!({"action":"render","root":root,"store":root.join("cache"),
    "project":{"format":"philoop.graph/1","rate":48000,"frames":15,"output":"a","nodes":{
        "a":{"op":"kernel","source":"voice.rs","capabilities":{"block":4,"checkpoint_every":1},
                "events":[{"frame":9,"v":2},{"frame":1,"v":1},{"frame":9,"v":3},{"frame":12,"v":0}]}
    }}});
    let voice = |b: Block<'_>| -> Result<Signal> {
        let visible = b.node["events"].as_array().unwrap();
        assert_eq!(visible, b.events);
        let mut state = b.state.first().copied().unwrap_or(0);
        for e in visible {
            assert!((b.start..b.stop).contains(&(e["frame"].as_u64().unwrap() as usize)));
            state = state * 3 + e["v"].as_u64().unwrap() as u8;
        }
        *b.state = vec![state];
        let mut signal = Signal::new(1, b.stop - b.start)?;
        signal.data.fill(f32::from(state));
        Ok(signal)
    };
    let (mut base, _) = local::run(&q, voice)?;
    assert_eq!(base["environment"]["block_events"], "local-v1");
    for (edit, resume, tail) in [(0, 12, 166.), (1, 12, 58.), (2, 8, 64.)] {
        let events = q["project"]["nodes"]["a"]["events"].as_array_mut().unwrap();
        match edit {
            0 => events.insert(0, json!({"frame":14,"v":4})),
            1 => {
                events.remove(4);
            }
            _ => events.swap(1, 3),
        }
        q["base"] = base["manifest"].clone();
        let mut preview = q.clone();
        preview["action"] = json!("preview");
        preview["start"] = json!(13);
        preview["stop"] = json!(15);
        let (plan, clips) = local::run(&preview, voice)?;
        assert_eq!(plan["plan"]["nodes"]["a"]["resume"]["frame"], resume);
        let (edited, _) = local::run(&q, voice)?;
        assert_eq!(edited["nodes"]["a"]["resume"]["frame"], resume);
        let mut fresh = q.clone();
        fresh["fresh"] = json!(true);
        let (cold, _) = local::run(&fresh, voice)?;
        let path = Path::new(edited["manifest"].as_str().unwrap());
        let other = Path::new(cold["manifest"].as_str().unwrap());
        batch::verify(path, None, None)?;
        let audio = local::audio(other, "a", [0, 15])?;
        assert_eq!(local::audio(path, "a", [0, 15])?.data, audio.data);
        assert_eq!(clips["a"].data, audio.data[13..]);
        assert_eq!(&audio.data[12..], &[tail; 3]);
        for frame in [4, 8, 12] {
            assert_eq!(
                local::state(path, "a", Some(frame))?,
                local::state(other, "a", Some(frame))?
            );
        }
        let copy = batch::checkout(
            &root.join("cache"),
            &edited,
            &root.join(format!("copy{edit}")),
        )?;
        assert_eq!(batch::read_json(&copy)?, q["project"]);
        base = edited;
    }
    Ok(())
}

#[test]
fn discovery_and_midi_round_trip() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let request = tmp.path().join("q.json");
    let call = |args: &[&str]| -> Result<Value> {
        let result = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-render"))
            .env("PATH", "")
            .current_dir(tmp.path())
            .args(args)
            .output()?;
        anyhow::ensure!(result.status.success(), "{result:?}");
        Ok(serde_json::from_slice(&result.stdout)?)
    };
    assert!(call(&["describe", "--section", "api"])?["actions"]["session"].is_string());
    let transport = call(&["describe", "--section", "transport"])?;
    assert_eq!(transport["binary_present"], true);
    assert_eq!(transport["device_support"], cfg!(feature = "devices"));
    let commands = if cfg!(feature = "devices") {
        json!(["devices", "record", "play", "perform", "rehearse"])
    } else {
        assert_eq!(
            transport["build_working_directory"],
            "Philoop workspace root (parent of audio/)"
        );
        assert!(transport["build"]
            .as_str()
            .unwrap()
            .contains("--no-default-features --target-dir target/file-only"));
        json!(["rehearse"])
    };
    assert_eq!(transport["commands"], commands);
    let standalone = tmp
        .path()
        .join(format!("cli{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_philoop-render"), &standalone)?;
    let report = philoop_engine::helper(standalone)
        .args(["describe", "--section", "transport"])
        .output()?;
    let missing: Value = serde_json::from_slice(&report.stdout)?;
    assert_eq!(missing["binary_present"], false);
    assert_eq!(missing["device_support"], transport["device_support"]);
    let mut q = json!({"action":"media","op":"midi_write","rate":48000,"path":"notes.mid","events":[{"frame":24000,"track":0,"midi":[144,60,99]}]});
    fs::write(&request, serde_json::to_vec(&q)?)?;
    call(&["request", "q.json"])?;
    assert!(call(&["request", "q.json"]).is_err());
    q["op"] = json!("midi_read");
    fs::write(&request, serde_json::to_vec(&q)?)?;
    let events = call(&["request", "q.json"])?;
    assert_eq!(events[0]["midi"], json!([144, 60, 99]));
    assert_eq!(events[0]["frame"], 24000);
    Ok(())
}
