use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use serde_json::{json, Value};
use std::{io::Cursor, path::Path};

const RATE: u32 = 16_000;
const FRAMES: usize = 67_200;
const BIN_FRAMES: usize = 160;
const SPEC: WavSpec = WavSpec {
    channels: 2,
    sample_rate: RATE,
    bits_per_sample: 32,
    sample_format: SampleFormat::Float,
};

fn read(dir: &Path, name: &str) -> Result<Vec<f32>> {
    let path = dir.join(name);
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Expected a file for {name}"
    );
    let wav = WavReader::open(path).with_context(|| format!("Read {name}"))?;
    ensure!(
        wav.spec() == SPEC && wav.len() as usize == FRAMES * 2,
        "Expected {FRAMES} stereo frames at {RATE} Hz in {name}"
    );
    let samples = wav.into_samples::<f32>().collect::<Result<Vec<_>, _>>()?;
    ensure!(
        samples.iter().all(|s| s.is_finite()),
        "Nonfinite audio in {name}"
    );
    Ok(samples)
}

fn clip(samples: &[f32]) -> Result<Value> {
    let mut bytes = Cursor::new(Vec::new());
    let mut writer = WavWriter::new(
        &mut bytes,
        WavSpec {
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
            ..SPEC
        },
    )?;
    let mut clipped = 0;
    let mut peaks = Vec::new();
    for bin in samples.chunks(BIN_FRAMES * 2) {
        let mut peak = 0f32;
        for &sample in bin {
            peak = peak.max(sample.abs());
            clipped += usize::from(sample.abs() > 1.);
            writer.write_sample((sample * 32768.).round() as i16)?;
        }
        peaks.push(peak);
    }
    writer.finalize()?;
    let wav = format!(
        "data:audio/wav;base64,{}",
        STANDARD.encode(bytes.into_inner())
    );
    Ok(json!({"wav":wav,"peaks":peaks,"clipped":clipped}))
}

fn difference(a: &[f32], b: &[f32]) -> Value {
    let mut peaks = vec![0f64; FRAMES.div_ceil(BIN_FRAMES)];
    let mut energy = 0.;
    let mut changed_frames = 0;
    let (mut start, mut stop) = (None, None);
    for (frame, (left, right)) in a
        .as_chunks::<2>()
        .0
        .iter()
        .zip(b.as_chunks::<2>().0)
        .enumerate()
    {
        if left == right {
            continue;
        }
        changed_frames += 1;
        start.get_or_insert(frame);
        stop = Some(frame + 1);
        for (&x, &y) in left.iter().zip(right) {
            let error = f64::from(x) - f64::from(y);
            energy += error * error;
            let peak = &mut peaks[frame / BIN_FRAMES];
            *peak = peak.max(error.abs());
        }
    }
    json!({
        "equal":changed_frames == 0, "start":start, "stop":stop, "changed_frames":changed_frames,
        "peak_error":peaks.iter().copied().fold(0., f64::max),
        "rms_error":(energy/a.len() as f64).sqrt(), "peaks":peaks
    })
}

pub fn compare(base: Option<&Path>, candidate: &Path) -> Result<Value> {
    let original = read(candidate, "first.wav")?;
    let edited = read(candidate, "second.wav")?;
    let undo = read(candidate, "undo.wav")?;
    ensure!(
        original != edited,
        "The lead note edit left the render unchanged"
    );
    ensure!(undo == original, "Undo changed the original audio");
    let base = if let Some(dir) = base {
        let a = read(dir, "first.wav")?;
        let b = read(dir, "second.wav")?;
        Some(json!({
            "original":clip(&a)?, "edited":clip(&b)?,
            "original_change":difference(&a, &original), "edited_change":difference(&b, &edited)
        }))
    } else {
        None
    };
    Ok(json!({
        "rate":RATE, "frames":FRAMES, "base":base,
        "original":clip(&original)?, "edited":clip(&edited)?, "undo":clip(&undo)?,
        "edit":difference(&original, &edited)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, note: f32) -> Result<()> {
        let mut out = WavWriter::create(dir.join(name), SPEC)?;
        for frame in 0..FRAMES {
            let value = if frame == 40_001 { note } else { 0. };
            out.write_sample(value)?;
            out.write_sample(-value)?;
        }
        out.finalize()?;
        Ok(())
    }

    #[test]
    fn playback_copies_preserve_levels_and_report_clipping() -> Result<()> {
        let rendered = clip(&[1.2, -1.3, 0.25, -0.5])?;
        assert_eq!(rendered["clipped"], 2);
        let wav = rendered["wav"]
            .as_str()
            .unwrap()
            .strip_prefix("data:audio/wav;base64,")
            .unwrap();
        let reader = WavReader::new(Cursor::new(STANDARD.decode(wav)?))?;
        assert_eq!(reader.spec().sample_rate, RATE);
        assert_eq!(reader.spec().channels, 2);
        let pcm = reader
            .into_samples::<i16>()
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(pcm, [i16::MAX, i16::MIN, 8192, -16384]);
        Ok(())
    }

    #[test]
    fn compare_both_revisions_before_quantizing_the_listening_copies() -> Result<()> {
        let prior = tempfile::tempdir()?;
        let change = tempfile::tempdir()?;
        let (a, b) = (prior.path(), change.path());
        write(a, "first.wav", 0.25)?;
        write(a, "second.wav", 0.5)?;
        write(b, "first.wav", 0.25)?;
        write(b, "second.wav", 0.500001)?;
        write(b, "undo.wav", 0.25)?;
        let report = compare(Some(a), b)?;
        let base = &report["base"];
        assert_eq!(base["original_change"]["equal"], true);
        assert!(base["original_change"]["start"].is_null());
        assert_eq!(base["edited"]["wav"], report["edited"]["wav"]);
        let change = &base["edited_change"];
        assert_eq!(change["changed_frames"], 1);
        assert_eq!(change["start"], 40_001);
        assert_eq!(change["stop"], 40_002);
        assert_eq!(change["peaks"][250], change["peak_error"]);
        assert!(change["rms_error"].as_f64().unwrap() > 0.);
        assert_eq!(report["undo"], report["original"]);
        write(b, "undo.wav", 0.5)?;
        assert!(compare(None, b).is_err());
        write(b, "undo.wav", f32::NAN)?;
        assert!(read(b, "undo.wav").is_err());
        Ok(())
    }
}
