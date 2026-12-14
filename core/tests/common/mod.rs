//! Drive Cargo's standalone binary from an isolated project directory.
use anyhow::{ensure, Context, Result};
use hound::{SampleFormat, WavSpec, WavWriter};
use serde_json::Value;
use std::{path::Path, process::Command};

fn invoke(root: &Path, args: &[&str], status: i32) -> Result<Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_airlathe"))
        .current_dir(root)
        .args(args)
        .env("PATH", "")
        .env("PYTHONPATH", "")
        .env("AIRLATHE_PYTHON", "missing-interpreter")
        .env_remove("AIRLATHE_VST3_ADAPTER")
        .output()?;
    ensure!(
        output.status.code() == Some(status),
        "airlathe {args:?}: {output:?}"
    );
    let bytes = if status == 0 {
        &output.stdout
    } else {
        &output.stderr
    };
    serde_json::from_slice(bytes).with_context(|| format!("airlathe {args:?}: {output:?}"))
}

pub fn cli(root: &Path, args: &[&str]) -> Result<Value> {
    invoke(root, args, 0)
}

pub fn fails(root: &Path, args: &[&str], message: &str) -> Result<()> {
    let error = invoke(root, args, 1)?;
    ensure!(
        error["message"]
            .as_str()
            .is_some_and(|s| s.contains(message)),
        "airlathe {args:?}: expected {message:?}, got {error}"
    );
    Ok(())
}

pub fn write(path: &Path, channels: u16, data: &[f32]) -> Result<()> {
    let mut wav = WavWriter::create(
        path,
        WavSpec {
            channels,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        },
    )?;
    for &s in data {
        wav.write_sample(s)?;
    }
    Ok(wav.finalize()?)
}

pub fn read(path: &Path, channels: u16) -> Result<Vec<f32>> {
    read_at(path, channels, 48000)
}

pub fn read_at(path: &Path, channels: u16, rate: u32) -> Result<Vec<f32>> {
    let mut wav = hound::WavReader::open(path)?;
    assert_eq!(wav.spec().sample_rate, rate);
    assert_eq!(wav.spec().channels, channels);
    Ok(wav.samples().collect::<hound::Result<_>>()?)
}

pub fn check_audio(path: &Path, channels: u16, expected: &[f32]) -> Result<()> {
    let actual = read(path, channels)?;
    assert_eq!(actual.len(), expected.len(), "{}", path.display());
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "{} sample {i}: {a} vs {b}",
            path.display()
        );
    }
    Ok(())
}
