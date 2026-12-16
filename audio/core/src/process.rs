//! Batch execution of the same compiled graph and sample clock used by Live.
use crate::{control, plan::Audio};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs::File, io::BufWriter, path::PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(deserialize_with = "control::read_graph")]
    graph: Value,
    #[serde(default)]
    edits: Vec<control::Request>,
    #[serde(default)]
    input_gaps: Vec<[u64; 2]>,
    rate: u32,
    frames: u64,
    input: Option<PathBuf>,
    backing: Option<PathBuf>,
    output: PathBuf,
}

pub fn process(line: &str) -> Result<Value> {
    ensure!(
        line.trim_start().starts_with('{'),
        "expected process object"
    );
    let Request {
        graph,
        edits,
        input_gaps,
        rate,
        frames,
        input,
        backing,
        output,
    } = serde_json::from_str(line)?;
    let channels = graph
        .get("outputs")
        .and_then(Value::as_array)
        .context("expected graph outputs")?
        .len();
    ensure!((1..=256).contains(&channels), "invalid output width");
    ensure!(
        rate > 0 && rate.checked_mul(4 * channels as u32).is_some(),
        "invalid WAV byte rate"
    );
    // The 512 MiB decoded limit also keeps the output within classic RIFF.
    ensure!(
        frames > 0 && frames <= (128 * 1024 * 1024) / channels as u64,
        "empty output or over 512 MiB decoded"
    );

    let input = input
        .as_deref()
        .map(Audio::read)
        .transpose()
        .context("invalid input")?;
    let backing = backing
        .as_deref()
        .map(Audio::read)
        .transpose()
        .context("invalid backing")?;
    for audio in [&input, &backing].into_iter().flatten() {
        ensure!(
            audio.rate == rate && (audio.samples().len() / audio.channels) as u64 == frames,
            "input and backing WAVs must match graph rate and frame count"
        );
    }
    ensure!(
        input_gaps.is_empty() || (input.is_some() && input_gaps.len() <= 65536),
        "invalid input gap count or missing input"
    );
    let mut end = 0;
    for &[a, b] in &input_gaps {
        ensure!(end <= a && a < b && b <= frames, "invalid input gap");
        end = b;
    }
    let mut graph = control::Replay::compile(
        graph,
        edits,
        rate,
        input.as_ref().map_or(0, |a| a.channels),
        backing.as_ref().map_or(0, |a| a.channels),
        channels,
        frames,
    )?;
    let spec = hound::WavSpec {
        channels: channels as u16,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    philoop_engine::batch::project::editable(&output)?;
    let mut writer = hound::WavWriter::new(BufWriter::new(File::create_new(output)?), spec)?;
    let mut out = vec![0.; channels];
    let (mut cursor, mut gap) = (0, 0);
    for frame in 0..frames {
        let src = if input_gaps.get(gap).is_some_and(|p| frame >= p[0]) {
            if frame + 1 == input_gaps[gap][1] {
                gap += 1;
            }
            &[][..]
        } else {
            let samples = input.as_ref().map_or(&[][..], |a| a.frame(cursor));
            cursor += 1;
            samples
        };
        let track = backing.as_ref().map_or(&[][..], |a| a.frame(frame));
        ensure!(
            graph.tick(frame, src, track, &mut out)?,
            "non-finite graph signal at frame {frame}"
        );
        for &sample in &out {
            writer.write_sample(sample)?;
        }
    }
    writer.finalize()?;
    Ok(json!({"rate":rate,"frames":frames,"channels":channels}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_writes_interleaved_float_and_requires_matching_sources() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.wav");
        let output = dir.path().join("output.wav");
        let request = json!({
            "graph":{"nodes":{"x":{"op":"control","value":2,"events":[{"frame":1,"value":1}]},
                              "y":{"op":"control","value":-0.25}},"outputs":["x","y"]},
            "rate":48000,"frames":2,"output":source
        });
        assert_eq!(
            process(&request.to_string()).unwrap(),
            json!({"rate":48000,"frames":2,"channels":2})
        );
        assert!(process(&request.to_string()).is_err()); // Never overwrite a source.
        let mut patch = json!({
            "graph":{"nodes":{"x":{"op":"input","channel":1},"y":{"op":"backing","channel":0},
                              "z":{"op":"sub","a":"y","b":"x"}},"outputs":["z","x"]},
            "rate":44100,"frames":2,"input":source,"backing":source,"output":output
        });
        assert!(process(&patch.to_string()).is_err());
        patch["rate"] = json!(48000);
        patch["frames"] = json!(3);
        assert!(process(&patch.to_string()).is_err());
        assert!(!output.exists());
        patch["frames"] = json!(2);
        process(&patch.to_string()).unwrap();
        assert_eq!(
            Audio::read(&output).unwrap().samples(),
            &[2.25, -0.25, 1.25, -0.25]
        );
    }

    #[test]
    fn reject_bad_dimensions_fields_and_arithmetic_overflow() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("invalid.wav");
        let mut request = json!({
            "graph":{"nodes":{"x":{"op":"control","value":1e30},"y":{"op":"mul","a":"x","b":"x"}},"outputs":["y"]},
            "rate":48000,"frames":u64::MAX,"output":output
        });
        assert!(process(&request.to_string()).is_err());
        request["frames"] = json!(1);
        request["rate"] = json!(u32::MAX);
        assert!(process(&request.to_string()).is_err());
        request["rate"] = json!(48000);
        let mut bad = request.clone();
        bad["extra"] = json!(false);
        assert!(process(&bad.to_string()).is_err());
        assert!(!output.exists());
        let error = process(&request.to_string()).unwrap_err();
        assert!(error.to_string().contains("non-finite graph signal"));
    }
}
