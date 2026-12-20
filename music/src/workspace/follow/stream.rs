//! Bounded manual playback. Each revision owns a prepared engine. One block
//! can be in flight while the caller consumes the current one.
use super::super::{import, root};
use crate::{score::Score, Audio, Output, Registry, Stop};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, SyncSender},
};

struct Block {
    start: usize,
    data: Vec<[f32; 2]>,
}
impl Block {
    fn sample(&self, frame: usize) -> Option<[f32; 2]> {
        self.data.get(frame.checked_sub(self.start)?).copied()
    }
}

pub(super) struct Stream {
    current: Block,
    pending: usize,
    frames: usize,
    request: SyncSender<usize>,
    completed: Receiver<Result<Block>>,
    stop: Stop,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

impl Stream {
    pub(super) fn open(
        path: &Path,
        v: &Value,
        [start, end]: [u64; 2],
        registry: Registry,
        size: usize,
    ) -> Result<Self> {
        ensure!(
            (1..=1_000_000).contains(&size),
            "bounded requires 1..1000000 frames"
        );
        let frames = usize::try_from(end - start)?;
        let mut data = v.clone();
        let dir = root(path)?;
        import(&mut data, &dir)?;
        let score = Score::load(data)?;
        ensure!(end <= score.horizon(), "invalid render range");
        let stop = Stop::default();
        let handle = stop.clone();
        let (request, rx) = mpsc::sync_channel::<usize>(1);
        let (tx, completed) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("philoop-stream".into())
            .spawn(move || {
                let epoch = handle.epoch();
                let run = || -> Result<()> {
                    let mut audio = Audio::prepare(
                        &score,
                        &dir,
                        128,
                        Output::Manual,
                        registry,
                        handle.clone(),
                        1,
                    )?;
                    let mut cursor = None;
                    while let Ok(position) = rx.recv() {
                        if handle.epoch() != epoch {
                            break;
                        }
                        let frame = start + position as u64;
                        if cursor != Some(position) {
                            // Like a fresh render, play from the song's
                            // start, so echoes ring into the range.
                            audio.engine.play(epoch, vec![[0, end]], false)?;
                            let mut skip = frame;
                            while skip > 0 {
                                ensure!(handle.epoch() == epoch, "stream stopped");
                                let n = skip.min(1 << 16);
                                audio.engine.pull(n as usize)?;
                                skip -= n;
                            }
                        }
                        let count = size.min(frames - position);
                        let data = audio.engine.pull(count)?;
                        let status = audio.engine.status();
                        ensure!(
                            !status.failed
                                && status.fault.is_none()
                                && status.gaps == 0
                                && status.misses == 0
                                && status.revision == 1
                                && data.iter().flatten().all(|x| x.is_finite()),
                            "stream playback at {frame} failed: {status:?}"
                        );
                        cursor = Some(position + count);
                        if tx
                            .send(Ok(Block {
                                start: position,
                                data,
                            }))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    let _ = tx.send(Err(e));
                }
            })?;
        request.send(0)?;
        let current = completed.recv().context("stream preparation stopped")??;
        let pending = current.data.len() % frames;
        request.send(pending)?;
        Ok(Self {
            current,
            pending,
            frames,
            request,
            completed,
            stop,
        })
    }

    pub(super) fn sample(&mut self, position: usize, wait: bool) -> Result<Option<[f32; 2]>> {
        if let Some(value) = self.current.sample(position) {
            return Ok(Some(value));
        }
        loop {
            let block = if wait {
                self.completed.recv().context("stream stopped")??
            } else {
                match self.completed.try_recv() {
                    Ok(result) => result?,
                    Err(mpsc::TryRecvError::Empty) => return Ok(None),
                    Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("stream stopped"),
                }
            };
            ensure!(block.start == self.pending, "unexpected stream block");
            if let Some(value) = block.sample(position) {
                self.pending = (block.start + block.data.len()) % self.frames;
                self.current = block;
                self.request.send(self.pending)?;
                return Ok(Some(value));
            }
            // A seek or a newly staged revision can invalidate lookahead.
            // Never publish the stale block or advance the emitted clock.
            self.pending = position;
            self.request.send(position)?;
        }
    }
}
