//! One audio producer and one disk consumer. Only the consumer touches the WAV.

use anyhow::{anyhow, ensure, Context, Result};
use hound::{SampleFormat, WavSpec, WavWriter};
use rtrb::{Consumer, Producer, RingBuffer};
use serde::Serialize;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Serialize)]
pub struct Summary {
    pub frames: u64,
    /// Missing half-open frame ranges, including any drops just before stop.
    pub gaps: Vec<[u64; 2]>,
}

struct Block {
    start: u64,
    len: usize,
    samples: Box<[f32]>,
}

const OPEN: u64 = u64::MAX;

pub struct Capture {
    channels: usize,
    block_samples: usize,
    frames: u64,
    end: Arc<AtomicU64>,
    free: Consumer<Block>,
    ready: Producer<Block>,
}

impl Capture {
    /// Offline sources can wait for a free block. Device callbacks must never wait.
    pub fn ready(&self) -> bool {
        !self.free.is_empty()
    }

    /// Copy whole interleaved frames. Never allocate, wait or overwrite a queued block.
    pub fn push(&mut self, interleaved: &[f32]) {
        debug_assert_eq!(interleaved.len() % self.channels, 0);
        for chunk in interleaved.chunks(self.block_samples) {
            if let Ok(mut block) = self.free.pop() {
                block.start = self.frames;
                block.len = chunk.len();
                block.samples[..chunk.len()].copy_from_slice(chunk);
                // Both rings fit the entire pool. Holding one block guarantees space.
                self.ready.push(block).expect("reserved recording slot");
            }
            self.frames += (chunk.len() / self.channels) as u64;
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Publish the full timeline even if the final block could not be queued.
        self.end.store(self.frames, Ordering::Release);
    }
}

pub struct Writer {
    worker: JoinHandle<Result<Summary>>,
    complete: Arc<AtomicBool>,
}

impl Writer {
    pub fn failed(&self) -> bool {
        self.worker.is_finished() && !self.complete.load(Ordering::Acquire)
    }

    /// Drop Capture first so the disk thread can drain and finish.
    pub fn finish(self) -> Result<Summary> {
        self.worker
            .join()
            .map_err(|_| anyhow!("recording thread panicked"))?
            .context("writing recording")
    }
}

pub fn start(
    path: &Path,
    rate: u32,
    channels: usize,
    block: usize,
    slots: usize,
) -> Result<(Capture, Writer)> {
    let (capture, sink) = prepare(path, rate, channels, block, slots)?;
    let complete = Arc::new(AtomicBool::new(false));
    let finished = Arc::clone(&complete);
    let worker = thread::Builder::new()
        .name("philoop-record".into())
        .spawn(move || {
            let summary = sink.drain()?;
            finished.store(true, Ordering::Release);
            Ok(summary)
        })?;
    Ok((capture, Writer { worker, complete }))
}

struct Sink {
    wav: WavWriter<BufWriter<File>>,
    file: File,
    checkpoint: u64,
    gaps: Vec<[u64; 2]>,
    end: Arc<AtomicU64>,
    free: Producer<Block>,
    ready: Consumer<Block>,
}

fn prepare(
    path: &Path,
    rate: u32,
    channels: usize,
    block: usize,
    slots: usize,
) -> Result<(Capture, Sink)> {
    ensure!(
        (1..=256).contains(&channels) && rate > 0,
        "invalid WAV format"
    );
    ensure!(
        rate.checked_mul(4 * channels as u32).is_some(),
        "WAV byte rate exceeds 32 bits"
    );
    ensure!(
        (1..=65536).contains(&slots) && block > 0 && block <= (1 << 24) / slots / channels,
        "invalid recording queue dimensions"
    );
    let spec = WavSpec {
        channels: channels as u16,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: SampleFormat::Float,
    };
    crate::batch::project::editable(path)?;
    let file = File::create_new(path).with_context(|| format!("create take {}", path.display()))?;
    let mut wav = WavWriter::new(BufWriter::with_capacity(65536, file.try_clone()?), spec)?;
    wav.flush()?;
    file.sync_all()?;

    let block_samples = channels * block;
    let (mut recycle, free) = RingBuffer::new(slots);
    let (ready, pending) = RingBuffer::new(slots);
    for _ in 0..slots {
        recycle
            .push(Block {
                start: 0,
                len: 0,
                samples: vec![0.0; block_samples].into_boxed_slice(),
            })
            .expect("pool fits the free ring");
    }
    let end = Arc::new(AtomicU64::new(OPEN));
    Ok((
        Capture {
            channels,
            block_samples,
            frames: 0,
            end: Arc::clone(&end),
            free,
            ready,
        },
        Sink {
            wav,
            file,
            checkpoint: 0,
            gaps: Vec::new(),
            end,
            free: recycle,
            ready: pending,
        },
    ))
}

impl Sink {
    fn fill_gap(&mut self, until: u64) -> Result<()> {
        let start = u64::from(self.wav.duration());
        if start < until {
            self.gaps.push([start, until]);
            let count = (until - start) * u64::from(self.wav.spec().channels);
            for _ in 0..count {
                self.wav.write_sample(0.0_f32)?;
            }
        }
        Ok(())
    }

    fn check_size(&self, frames: u64) -> Result<()> {
        // Hound's float WAV has a 68-byte header. Keep the RIFF length and
        // data length representable, including when filling a trailing gap.
        let max = (u64::from(u32::MAX) - 68) / (4 * u64::from(self.wav.spec().channels));
        ensure!(frames <= max, "take exceeds the 4 GiB RIFF WAV limit");
        Ok(())
    }

    fn write_block(&mut self, block: Block) -> Result<()> {
        let spec = self.wav.spec();
        let end = block.start + block.len as u64 / u64::from(spec.channels);
        self.check_size(end)?;
        self.fill_gap(block.start)?;
        for &sample in &block.samples[..block.len] {
            self.wav.write_sample(sample)?;
        }
        self.free.push(block).expect("reserved recycle slot");
        if end - self.checkpoint >= u64::from(spec.sample_rate) {
            self.wav.flush()?;
            self.file.sync_data()?;
            self.checkpoint = end;
        }
        Ok(())
    }

    fn drain(mut self) -> Result<Summary> {
        loop {
            // Observe the stop marker BEFORE checking the queue. A published
            // final frame count guarantees every successful push is visible.
            let frames = self.end.load(Ordering::Acquire);
            if let Ok(block) = self.ready.pop() {
                self.write_block(block)?;
            } else if frames == OPEN {
                thread::sleep(Duration::from_millis(1));
            } else {
                self.check_size(frames)?;
                self.fill_gap(frames)?;
                self.wav.finalize()?;
                self.file.sync_all()?;
                return Ok(Summary {
                    frames,
                    gaps: self.gaps,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::WavReader;
    use tempfile::tempdir;

    fn samples(path: &Path) -> Vec<f32> {
        WavReader::open(path)
            .unwrap()
            .into_samples::<f32>()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn drop_drains_split_callbacks_and_partial_tail_without_clipping() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("take.wav");
        let (mut capture, writer) = start(&path, 48000, 2, 2, 4)?;
        let input = [0.0, -1.25, 0.5, 0.75, -0.125, 2.0, 0.0, 1.0, 0.5, 0.0];
        capture.push(&input[..4]);
        capture.push(&[]);
        capture.push(&input[4..]);
        assert!(!writer.failed());
        drop(capture);
        let summary = writer.finish()?;
        assert_eq!(summary.frames, 5);
        assert!(summary.gaps.is_empty());
        assert_eq!(samples(&path), input);
        assert!(start(&path, 48000, 2, 2, 4).is_err());
        assert_eq!(samples(&path), input);
        Ok(())
    }

    #[test]
    fn overflow_preserves_interior_and_trailing_gaps() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("overflow.wav");
        // Drive the consumer manually so backpressure is deterministic.
        let (mut capture, mut sink) = prepare(&path, 48000, 2, 2, 1)?;
        assert!(capture.ready());
        capture.push(&[1., 2., 3., 4., 5., 6.]);
        assert!(!capture.ready());
        capture.push(&[7., 8., 9., 10.]);
        let first = sink.ready.pop()?;
        sink.write_block(first)?;
        assert!(capture.ready());
        capture.push(&[11., 12.]);
        capture.push(&[13., 14.]);
        drop(capture);
        let summary = sink.drain()?;
        assert_eq!(summary.frames, 7);
        assert_eq!(summary.gaps, [[2, 5], [6, 7]]);
        assert_eq!(
            samples(&path),
            [1., 2., 3., 4., 0., 0., 0., 0., 0., 0., 11., 12., 0., 0.]
        );
        Ok(())
    }

    #[test]
    fn checkpoint_is_readable_before_stop_and_capture_can_resume() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("checkpoint.wav");
        let (mut capture, mut sink) = prepare(&path, 4, 1, 4, 1)?;
        capture.push(&[1., 2., 3., 4.]);
        let block = sink.ready.pop()?;
        sink.write_block(block)?;
        assert_eq!(samples(&path), [1., 2., 3., 4.]);
        capture.push(&[5.]);
        drop(capture);
        assert_eq!(sink.drain()?.frames, 5);
        assert_eq!(samples(&path), [1., 2., 3., 4., 5.]);
        Ok(())
    }

    #[test]
    fn rejects_oversized_tail_before_writing_it() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("limit.wav");
        let (mut capture, writer) = start(&path, 48000, 16, 64, 4)?;
        capture.frames = 1 << 26;
        drop(capture);
        assert!(format!("{:#}", writer.finish().unwrap_err()).contains("RIFF"));
        Ok(())
    }
}
