//! Bounded interleaved WAV decoding shared by Batch and persistent sessions.
//! Convert to native f32 once, rejecting non-finite and overflowing values.
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
};

pub(crate) struct Wave {
    stream: BufReader<fs::File>,
    offset: u64,
    pub channels: usize,
    pub(crate) bytes: usize,
    float: bool,
    pub(crate) pcm24_in_32: bool,
    pub(crate) rate: usize,
    pub(crate) frames: usize,
}

impl Wave {
    #[cfg(test)]
    pub(crate) fn at_data_start(&self) -> Result<bool> {
        Ok(self.stream.get_ref().stream_position()? == self.offset)
    }

    pub fn open(path: &Path) -> Result<Self> {
        // Avoid reading ahead into the samples when only metadata is requested.
        let mut stream = fs::File::open(path)?;
        let mut h = [0u8; 12];
        stream.read_exact(&mut h)?;
        ensure!(
            &h[..4] == b"RIFF" && &h[8..] == b"WAVE",
            "expected RIFF WAV"
        );
        let end = 8 + u32::from_le_bytes(h[4..8].try_into()?) as u64;
        ensure!(end <= stream.metadata()?.len(), "truncated WAV");
        let (mut pos, mut fmt, mut data) = (12, Vec::new(), None);
        while pos + 8 <= end {
            stream.seek(SeekFrom::Start(pos))?;
            stream.read_exact(&mut h[..8])?;
            let size = u32::from_le_bytes(h[4..8].try_into()?) as u64;
            pos += 8;
            ensure!(pos + size <= end, "truncated WAV chunk");
            match &h[..4] {
                b"fmt " => {
                    fmt.resize(size.min(40) as usize, 0);
                    stream.read_exact(&mut fmt)?;
                }
                b"data" => data = Some((pos, size as usize)),
                _ => {}
            }
            if !fmt.is_empty() && data.is_some() {
                break;
            }
            pos += size + size % 2;
        }
        let (offset, size) = data.context("missing WAV data")?;
        ensure!(
            fmt.len() >= 16 && size != 0,
            "missing or incomplete WAV fmt or data"
        );
        let word = |i: usize| u16::from_le_bytes([fmt[i], fmt[i + 1]]) as usize;
        let (mut tag, channels, align, bits) = (word(0), word(2), word(12), word(14));
        let rate = u32::from_le_bytes(fmt[4..8].try_into()?) as usize;
        let mut pcm24_in_32 = false;
        if tag == 65534 {
            ensure!(
                fmt.len() >= 40
                    && word(16) >= 22
                    && fmt[26..40] == [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113],
                "unsupported extensible WAV format"
            );
            tag = word(24);
            pcm24_in_32 = tag == 1 && bits == 32 && word(18) == 24;
        }
        ensure!(
            rate > 0
                && channels > 0
                && align > 0
                && align * 8 == channels * bits
                && size % align == 0,
            "invalid WAV layout"
        );
        ensure!(
            matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32 | 64)),
            "unsupported WAV tag {tag}, {bits} bits"
        );
        Ok(Self {
            stream: BufReader::new(stream),
            offset,
            channels,
            bytes: bits / 8,
            float: tag == 3,
            pcm24_in_32,
            rate,
            frames: size / align,
        })
    }

    /// Deliver a bounded interleaved window without decoding any other samples.
    pub(crate) fn stream(
        &mut self,
        first: usize,
        end: usize,
        mut send: impl FnMut(&[f32]) -> Result<()>,
    ) -> Result<()> {
        ensure!(first < end && end <= self.frames, "invalid WAV range");
        let step = 262144 / self.channels;
        for start in (first..end).step_by(step) {
            send(&self.read(start, start.saturating_add(step).min(end))?)?;
        }
        Ok(())
    }

    pub(crate) fn read(&mut self, first: usize, end: usize) -> Result<Vec<f32>> {
        let align = self.channels * self.bytes;
        let mut data = vec![0; (end - first) * align];
        self.stream
            .seek(SeekFrom::Start(self.offset + (first * align) as u64))?;
        self.stream.read_exact(&mut data)?;
        data.chunks_exact(self.bytes)
            .map(|s| {
                let value = match (self.float, s.len()) {
                    (true, 8) => f64::from_le_bytes(s.try_into()?) as f32,
                    (true, 4) => f32::from_le_bytes(s.try_into()?),
                    (false, 1) => (s[0] as f32 - 128.) / 128.,
                    (false, 2) => i16::from_le_bytes(s.try_into()?) as f32 / 32768.,
                    (false, 3) => i32::from_le_bytes([0, s[0], s[1], s[2]]) as f32 / 2147483648.,
                    (false, 4) => {
                        ensure!(
                            !self.pcm24_in_32 || s[0] == 0,
                            "nonzero low padding in left-aligned 24-in-32 PCM; for a known Hound 3.5.1 source use convert_hound_24_in_32 on a copy"
                        );
                        i32::from_le_bytes(s.try_into()?) as f32 / 2147483648.
                    }
                    _ => unreachable!(),
                };
                ensure!(value.is_finite(), "audio contains nonfinite samples");
                Ok(value)
            })
            .collect()
    }
}

/// Whether the extensible PCM header declares 24 valid bits in 32 bits.
/// The header alone cannot distinguish a right-justified legacy writer.
pub fn is_pcm24_in_32(path: &Path) -> Result<bool> {
    Ok(Wave::open(path)?.pcm24_in_32)
}

/// Copy a known Hound 3.5.1 WavSpecEx 24-in-32 source to packed PCM24.
/// This is an explicit choice of packing, never an automatic fallback.
/// The destination must be new. Ancillary metadata is not copied.
pub fn convert_hound_24_in_32(source: &Path, destination: &Path) -> Result<()> {
    use std::io::BufWriter;
    let mut wave = Wave::open(source)?;
    ensure!(
        wave.pcm24_in_32,
        "expected extensible PCM with 24 valid bits in a 32-bit container"
    );
    ensure!(
        wave.rate as u64 * wave.channels as u64 * 3 <= u32::MAX as u64,
        "WAV byte rate too large"
    );
    let parent = destination.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut writer = hound::WavWriter::new(
        BufWriter::new(tmp.as_file_mut()),
        hound::WavSpec {
            channels: wave.channels as u16,
            sample_rate: wave.rate as u32,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    wave.stream.seek(SeekFrom::Start(wave.offset))?;
    let mut left = wave.frames * wave.channels * 4;
    let mut buffer = vec![0; 65536];
    while left != 0 {
        let n = left.min(buffer.len());
        wave.stream.read_exact(&mut buffer[..n])?;
        for s in buffer[..n].as_chunks::<4>().0 {
            ensure!(
                s[3] == 0,
                "nonzero high padding is inconsistent with Hound 3.5.1 right-justified PCM24"
            );
            let signed = i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8;
            writer.write_sample(signed)?;
        }
        left -= n;
    }
    writer.finalize()?;
    tmp.persist_noclobber(destination)?;
    Ok(())
}
