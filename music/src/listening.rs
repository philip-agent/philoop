//! Compare raw measurements before deriving separate peak-safe listening copies.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

fn measurements(samples: &[f32], rate: u64, width: usize) -> Value {
    let mut peak = 0f64;
    let mut energy = 0.;
    let mut sum = 0.;
    let mut clipped = 0usize;
    let mut channels = vec![0f64; width];
    let mut dc = vec![0f64; width];
    for (i, &x) in samples.iter().enumerate() {
        let x = x as f64;
        sum += x;
        energy += x * x;
        peak = peak.max(x.abs());
        channels[i % width] += x * x;
        dc[i % width] += x;
        clipped += usize::from(x.abs() > 1.);
    }
    let n = samples.len() as f64;
    let frames = samples.len() / width;
    let mut stats = json!({"rate":rate,"channels":width,"frames":frames,"seconds":frames as f64/rate as f64,
    "peak":peak,"rms":(energy/n).sqrt(),"dc":sum/n,"clipped":clipped,
    "channel_dc":dc.iter().map(|x|x/frames as f64).collect::<Vec<_>>(),
    "channel_rms":channels.iter().map(|e|(e/frames as f64).sqrt()).collect::<Vec<_>>()});
    if width == 2 && channels[0] > 0. && channels[1] > 0. {
        let dot = samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|x| f64::from(x[0]) * f64::from(x[1]))
            .sum::<f64>();
        stats["lr_cosine"] = json!(dot / (channels[0] * channels[1]).sqrt());
    }
    stats
}

fn samples(v: &Value, frames: u64) -> Result<(usize, Vec<f32>)> {
    let rows = v.as_array().context("expected audio")?;
    ensure!(
        frames > 0 && frames == rows.len() as u64,
        "wrong frame count"
    );
    let width = rows[0]
        .as_array()
        .filter(|row| !row.is_empty())
        .context("audio must be frame-major")?
        .len();
    let mut out = Vec::new();
    for row in rows {
        for v in row
            .as_array()
            .filter(|row| row.len() == width)
            .context("channel mismatch")?
        {
            let x = v.as_f64().context("invalid sample")? as f32;
            ensure!(x.is_finite(), "nonfinite sample");
            out.push(x);
        }
    }
    Ok((width, out))
}
pub fn analyze(audio: &Value, rate: u64) -> Result<Value> {
    ensure!(rate > 0, "expected positive rate");
    let (width, s) = samples(audio, audio.as_array().context("audio")?.len() as u64)?;
    Ok(measurements(&s, rate, width))
}
/// Each clip has name, rate, start, stop and frame-major audio, or a targets map.
pub fn compare_phrases(clips: &[Value], target: Option<&str>, matched: bool) -> Result<Value> {
    ensure!(clips.len() >= 2, "expected at least two clips");
    let first = &clips[0];
    let rate = first["rate"].as_u64().filter(|n| *n > 0).context("rate")?;
    let start = first["start"].as_u64().context("start")?;
    let stop = first["stop"]
        .as_u64()
        .filter(|n| *n > start)
        .context("stop")?;
    let mut versions = json!({});
    let mut signals: Vec<(&str, usize, Vec<f32>)> = vec![];
    let mut common = 1f64;
    let mut quietest = f64::INFINITY;
    for clip in clips {
        let id = clip["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .context("clip name")?;
        ensure!(versions.get(id).is_none(), "duplicate name");
        ensure!(
            clip["rate"] == rate && clip["start"] == start && clip["stop"] == stop,
            "incompatible clocks or intervals"
        );
        let only = clip["targets"]
            .as_object()
            .filter(|m| m.len() == 1)
            .and_then(|m| m.keys().next())
            .map(String::as_str);
        let node = target
            .or(clip["target"].as_str())
            .or(only)
            .unwrap_or("score/mix");
        let audio = if clip.get("targets").is_some() {
            clip["targets"]
                .get(node)
                .with_context(|| format!("{id}: missing target {node}"))?
        } else {
            ensure!(
                node == clip["target"].as_str().unwrap_or("score/mix"),
                "{id}: missing target {node}"
            );
            &clip["audio"]
        };
        let (width, s) = samples(audio, stop - start)?;
        let mut error = 0f64;
        let mut energy = 0.;
        if let Some((_, w, reference)) = signals.first() {
            ensure!(width == *w, "channel mismatch");
            for (&x, &y) in s.iter().zip(reference) {
                let d = x as f64 - y as f64;
                error = error.max(d.abs());
                energy += d * d;
            }
        }
        let levels = measurements(&s, rate, width);
        let rms = levels["rms"].as_f64().unwrap();
        let gain = 1. / levels["peak"].as_f64().unwrap().max(1.);
        common = common.min(gain);
        if rms > 0. {
            quietest = quietest.min(gain * rms);
        }
        versions[id] = json!({"target":node,"levels":levels,"wall_seconds":clip["wall_seconds"],
            "difference":{"equal":error==0.,"peak_error":error,"rms_error":(energy/s.len() as f64).sqrt()}});
        signals.push((id, width, s));
    }
    let mut audio = json!({});
    for (id, w, mut s) in signals {
        let rms = versions[id]["levels"]["rms"].as_f64().unwrap();
        let gain = if matched && rms > 0. {
            quietest / rms
        } else {
            common
        };
        versions[id]["gain"] = json!(gain);
        for x in &mut s {
            *x = (*x as f64 * gain) as f32;
        }
        audio[id] = json!(s.chunks(w).collect::<Vec<_>>());
    }
    Ok(
        json!({"audio":audio,"report":{"rate":rate,"start":start,"stop":stop,"reference":first["name"],"match":matched,"versions":versions}}),
    )
}
