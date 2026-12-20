//! Shared WAV helpers for integration tests.
#![allow(dead_code)]
use anyhow::Result;
use hound::{SampleFormat, WavSpec, WavWriter};
use std::path::Path;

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
