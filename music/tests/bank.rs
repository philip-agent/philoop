use anyhow::Result;
use philoop_music::{capture, mix_graph, project};
use serde_json::{json, Value};
use std::path::Path;

/// Each insert plays one take of full-scale DC through a clip at its own gain.
fn bank(root: &Path, count: usize, frames: u64) -> Result<Value> {
    let take = root.join("dc.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&take, spec)?;
    for _ in 0..frames.min(4096) {
        w.write_sample(1f32)?;
    }
    w.finalize()?;
    let mut score = json!({"tracks":{},"takes":{"dc":"dc.wav"},"clips":{}});
    for i in (0..count).rev() {
        let id = if i == 0 {
            "backing".to_string()
        } else {
            format!("t{i:03}")
        };
        score["tracks"][&id] = json!({"solo":i+1==count,"pan":0.5});
        score["clips"][format!("c{i:03}")] =
            json!({"take":"dc","track":id,"span":[0,frames],"gain":(i+1) as f64/256.});
    }
    let db = root.join("song.sqlite");
    let v = project(
        &db,
        json!({"op":"create","files":{"dc.wav":philoop_engine::batch::sha(&take)?},"score":score}),
    )?;
    let out = root.join("packed.wav");
    project(
        &db,
        json!({"op":"prepare_mix","expected":v["token"],"out":out,"stop":frames}),
    )
}

#[test]
fn stereo_pairs_in_sorted_order_and_bounded_files() -> Result<()> {
    for count in [32, 33, 128] {
        let root = tempfile::tempdir()?;
        let packed = bank(root.path(), count, 1031)?;
        let mut audio = hound::WavReader::open(root.path().join("packed.wav"))?;
        assert_eq!(audio.spec().channels as usize, count * 2);
        assert_eq!(audio.duration(), 1031);
        for (j, sample) in audio.samples::<f32>().enumerate() {
            assert_eq!(sample?, ((j / 2) % count + 1) as f32 / 256.);
        }
        assert_eq!(
            packed["graph"]["nodes"][format!("s{}", count * 2 - 1)]["channel"],
            count * 2 - 1
        );
        let mut controls = packed["controls"].clone();
        if count == 128 {
            controls["z"] = controls["backing"].clone();
            assert!(mix_graph(&controls).is_err());
        }
    }
    for (count, frames, reason) in [(129, 16, "1..128"), (128, 4_194_304, "bank too long")] {
        let root = tempfile::tempdir()?;
        let error = bank(root.path(), count, frames).unwrap_err();
        assert!(error.to_string().contains(reason), "{error:#}");
        assert!(!root.path().join("packed.wav").exists());
    }
    Ok(())
}

#[test]
#[ignore = "trusted PHILOOP_OUTPUT for a file-only backing graph rehearsal"]
fn replay_last_pair_through_renderer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let packed = bank(root, 128, 128)?;
    let source = root.join("source.wav");
    let mut writer = hound::WavWriter::create(
        &source,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for _ in 0..128 {
        writer.write_sample(0i16)?;
    }
    writer.finalize()?;
    let output = root.join("heard.wav");
    let plan = json!({"mode":"rehearse","source":source,"take":root.join("dry.wav"),"monitor_file":output,
        "backing":packed["path"],"graph":packed["graph"],"output_channels":2});
    capture(Path::new(&std::env::var("PHILOOP_OUTPUT")?), &plan)?;
    let mut wav = hound::WavReader::open(output)?;
    assert_eq!(wav.duration(), 128);
    // The soloed last insert, [0.25, 0.5], joins Master's own stem, 1/256,
    // and Master's half-left pan scales the sum, as FL's Master does.
    for (i, x) in wav.samples::<f32>().enumerate() {
        assert_eq!(x?, [65. / 512., 129. / 256.][i % 2]);
    }
    Ok(())
}

#[test]
fn master_scales_the_sum_of_the_inserts() -> Result<()> {
    let row = |gain: f64| json!({"gain":gain,"pan":0,"mute":false,"solo":false});
    let graph = mix_graph(&json!({"a":row(0.5),"b":row(1.),"backing":row(0.25)}))?;
    let nodes = &graph["nodes"];
    // The inserts at their faders sum first. Master's own stem joins them
    // and its fader scales the whole mix.
    let left = &nodes[graph["outputs"][0].as_str().unwrap()];
    assert_eq!(left["op"], "mul");
    assert_eq!(
        nodes[left["b"].as_str().unwrap()]["value"].as_f64(),
        Some(0.25)
    );
    let sum = &nodes[left["a"].as_str().unwrap()];
    assert_eq!(
        (sum["op"].clone(), sum["b"].clone()),
        (json!("add"), json!("s4"))
    );
    assert_eq!(nodes[sum["a"].as_str().unwrap()]["op"], "add");
    Ok(())
}
