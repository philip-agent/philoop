//! Portable replacements for authoring callbacks and reference signals.
use airlathe_core::batch::{
    self,
    local::{self, Block},
    Signal,
};
use anyhow::Result;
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
    "project":{"version":1,"frames":83,"rate":48000,"output":"fx","nodes":{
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
fn discovery_and_midi_round_trip() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let request = tmp.path().join("q.json");
    let call = |args: &[&str]| -> Result<Value> {
        let result = airlathe_core::helper(env!("CARGO_BIN_EXE_airlathe"))
            .env("PATH", "")
            .current_dir(tmp.path())
            .args(args)
            .output()?;
        anyhow::ensure!(result.status.success(), "{result:?}");
        Ok(serde_json::from_slice(&result.stdout)?)
    };
    assert!(call(&["describe", "--section", "api"])?["actions"]["session"].is_string());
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
