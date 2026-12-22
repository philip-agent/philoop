//! Time late edits through first usable clips. Only synthetic temporary inputs.
use anyhow::{ensure, Result};
use philoop_engine::batch::{
    self,
    local::{self, Block},
    Signal,
};
use serde_json::json;
use std::{fs, path::Path, time::Instant};

fn synth(c: Block<'_>) -> Result<Signal> {
    let mut out = Signal::new(1, c.stop - c.start)?;
    if c.name == "hit" {
        for event in c.events {
            let offset = event["frame"].as_u64().unwrap() as usize;
            for i in c.start.max(offset)..c.stop.min(offset + 2400) {
                let t = (i - offset) as f64 / c.rate as f64;
                let hz = event["hz"].as_f64().unwrap();
                out.data[i - c.start] +=
                    (0.2 * (std::f64::consts::TAU * t * hz).sin() * (-60. * t).exp()) as f32;
            }
        }
    } else {
        let mut y = if c.state.is_empty() {
            0f32
        } else {
            f32::from_le_bytes(c.state[..].try_into()?)
        };
        for (dst, dry) in out.data.iter_mut().zip(&c.inputs["dry"].data) {
            y += (*dry - y) * 0.08;
            *dst = y;
        }
        *c.state = y.to_le_bytes().to_vec();
    }
    Ok(out)
}

fn main() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let store = dir.join("store");
    let frames = 48_000 * 30;
    let onset = frames - 48_000;
    fs::write(dir.join("iteration.rs"), include_bytes!("iteration.rs"))?;
    let notes: Vec<_> = (0..frames)
        .step_by(24000)
        .map(|i| json!({"frame":i,"hz":330.}))
        .collect();
    let mut request = json!({"action":"render","store":store,"root":dir,"project":{
        "format":"philoop.graph/1","rate":48000,"frames":frames,"output":"tail","nodes":{
            "hit":{"op":"kernel","source":"iteration.rs","events":notes,"capabilities":{"range":true,"event_causal":true,"channels":1}},
            "tail":{"op":"kernel","source":"iteration.rs","inputs":{"dry":"hit"},"capabilities":{"block":512,"checkpoint_every":32,"channels":1}}
        }
    }});
    let (base, _) = local::run(&request, synth)?;
    let inventory =
        || batch::collection::run(&json!({"action":"inventory","store":store,"retire":[]}));
    let before = inventory()?;
    request["project"]["nodes"]["hit"]["events"][58]["hz"] = json!(495.);
    request["base"] = base["manifest"].clone();
    let (edit, _) = local::run(&request, synth)?;
    let after = inventory()?;
    let mut cold = request.clone();
    cold["fresh"] = json!(true);
    let (reference, _) = local::run(&cold, synth)?;
    let path = Path::new(reference["manifest"].as_str().unwrap());
    ensure!(
        edit["nodes"]["tail"]["sha256"] == reference["nodes"]["tail"]["sha256"],
        "revision drift"
    );
    // Distinct empty destination so the committed edit cannot mask DSP work.
    request["action"] = json!("preview");
    request["store"] = json!(dir.join("preview"));
    let windows: Vec<_> = (0..8)
        .map(|k| [onset + k * 5000, onset + k * 5000 + 1200])
        .collect();
    let mut rows = Vec::new();
    for method in ["separate", "continuous", "sparse", "fresh"] {
        let sets = match method {
            "separate" => windows.iter().map(|w| vec![*w]).collect::<Vec<_>>(),
            "continuous" => vec![vec![[onset, windows[7][1]]]],
            _ => vec![windows.clone()],
        };
        let mut elapsed = 0.;
        let mut computed = 0;
        for set in sets {
            request["windows"] = json!(set);
            request["fresh"] = json!(method == "fresh");
            let now = Instant::now();
            let (plan, clips) = local::run(&request, synth)?;
            elapsed += now.elapsed().as_secs_f64();
            let spans: Vec<[usize; 2]> =
                serde_json::from_value(plan["plan"]["nodes"]["tail"]["spans"].clone())?;
            computed += spans.into_iter().map(|[a, b]| b - a).sum::<usize>();
            for (w, clip) in set.iter().zip(plan["clips"].as_array().unwrap()) {
                let at = clip["offset"].as_u64().unwrap() as usize;
                ensure!(
                    local::audio(path, "tail", *w)?.data
                        == clips["tail"].data[at..at + w[1] - w[0]],
                    "clip drift"
                );
            }
        }
        rows.push(json!({"method":method,"seconds":elapsed,"processed":computed}));
    }
    println!(
        "{}",
        json!({"edits":rows,"bytes_before":before["bytes"],"bytes_after":after["bytes"],"commit":edit["storage"]})
    );
    Ok(())
}
