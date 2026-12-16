//! Trusted monitor worker. The callbacks touch only the two ring buffers.
//! A failed worker can silence the input monitor, never stall dry capture.
use crate::{plan::Plan, transport::Clock};
use anyhow::{ensure, Context, Result};
use rtrb::{Consumer, Producer, RingBuffer};
use serde_json::{json, Value};

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Release},
};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

pub type Ports = (Producer<f32>, Consumer<f32>);

fn wait_for_block(
    raw: &Consumer<f32>,
    wet: &Producer<f32>,
    input_size: usize,
    output_size: usize,
    mut idle: impl FnMut(),
) -> bool {
    while raw.slots() < input_size || wet.slots() < output_size {
        // The microphone can close before the output finishes draining.
        // Recheck buffered input after observing the end of capture.
        if wet.is_abandoned() || (raw.is_abandoned() && raw.slots() < input_size) {
            return false;
        }
        idle();
    }
    true
}

#[test]
fn buffered_audio_survives_capture_shutdown_while_output_is_full() {
    let (mut input, raw) = RingBuffer::new(1024);
    let (mut wet, mut output) = RingBuffer::new(1024);
    for _ in 0..1024 {
        wet.push(0.0).unwrap();
    }
    for _ in 0..512 {
        input.push(1.0).unwrap();
    }
    drop(input);
    assert!(wait_for_block(&raw, &wet, 512, 1024, || {
        for _ in 0..512 {
            output.pop().unwrap();
        }
    }));
    assert_eq!(wet.slots(), 1024);
    assert!(!wait_for_block(&raw, &wet, 513, 513, || unreachable!()));
}

#[derive(serde::Serialize)]
pub struct Payload<'a> {
    rate: u32,
    frames: u64,
    channels: usize,
    wet_channels: usize,
    chain: &'a serde_json::value::RawValue,
    #[serde(flatten)]
    details: Value,
}

fn payload(plan: &Plan, details: Value) -> Payload<'_> {
    Payload {
        rate: plan.rate,
        frames: plan.frames,
        channels: plan.channels,
        wet_channels: plan.wet_channels,
        chain: &plan.req.effects.as_ref().unwrap().chain,
        details,
    }
}

pub struct Monitor {
    child: Child,
    processed: Arc<AtomicU64>,
    thread: Option<thread::JoinHandle<Result<()>>>,
    timeout: bool,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // Never depend on a plugin returning from a blocked read or shutdown.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Monitor {
    pub fn start_clap(plan: &Plan, clock: Arc<Clock>) -> Result<(Self, Ports)> {
        Self::launch(
            plan,
            clock,
            crate::helper(std::env::current_exe()?).arg("clap-monitor"),
        )
    }

    fn launch(plan: &Plan, clock: Arc<Clock>, command: &mut Command) -> Result<(Self, Ports)> {
        let req = &plan.req;
        let effects = req.effects.as_ref().context("missing monitor chain")?;
        let channels = plan.channels;
        let wet_channels = plan.wet_channels;
        let frames = plan.frames;
        let config = serde_json::to_string(&payload(plan, json!({"root":effects.root})))?;
        let capacity = 512 * req.slots.min(8);
        let (input, mut raw) = RingBuffer::<f32>::new(capacity * channels);
        let (mut wet, output) = RingBuffer::new(capacity * wet_channels);
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut monitor = Self {
            child,
            processed: Arc::default(),
            thread: None,
            timeout: false,
        };
        let mut send = monitor.child.stdin.take().unwrap();
        let mut recv = monitor.child.stdout.take().unwrap();
        let processed = Arc::clone(&monitor.processed);
        let (ready, started) = mpsc::sync_channel(1);
        monitor.thread = Some(
            thread::Builder::new()
                .name("airlathe-monitor".into())
                .spawn(move || {
                    writeln!(send, "{config}")?;
                    let mut header = [0; 6];
                    recv.read_exact(&mut header)?;
                    ensure!(&header == b"ready\n", "invalid monitor handshake");
                    ready.send(())?;
                    let mut bytes = vec![0; 512 * channels.max(wet_channels) * 4];
                    let mut cursor = 0;
                    while cursor < frames {
                        let n = (frames - cursor).min(512) as usize;
                        let size = n * channels;
                        if !wait_for_block(&raw, &wet, size, n * wet_channels, || {
                            thread::sleep(Duration::from_micros(100))
                        }) {
                            return Ok(());
                        }
                        ensure!(clock.overruns.load(Acquire) == 0, "monitor input overflow");
                        let buf = &mut bytes[..size * 4];
                        for sample in buf.as_chunks_mut::<4>().0 {
                            sample.copy_from_slice(&raw.pop().unwrap().to_le_bytes());
                        }
                        send.write_all(buf)?;
                        let buf = &mut bytes[..n * wet_channels * 4];
                        recv.read_exact(buf)?;
                        for sample in buf.as_chunks::<4>().0 {
                            let x = f32::from_le_bytes(*sample);
                            ensure!(x.is_finite(), "invalid monitor audio");
                            wet.push(x).unwrap();
                        }
                        cursor += n as u64;
                        processed.store(cursor, Release);
                    }
                    Ok(())
                })?,
        );
        started
            .recv_timeout(Duration::from_secs(15))
            .context("monitor worker failed to start")?;
        Ok((monitor, (input, output)))
    }

    // File rehearsal can wait for exact alignment. Hardware always consumes
    // whatever is available, counting silence separately from dry gaps.
    pub fn wait_for(&mut self, end: u64, stop: &AtomicBool) {
        let start = Instant::now();
        while !self.timeout
            && self.processed.load(Acquire) < end
            && !self.thread.as_ref().unwrap().is_finished()
            && !stop.load(Acquire)
        {
            if start.elapsed() >= Duration::from_secs(5) {
                self.timeout = true;
                break;
            }
            thread::sleep(Duration::from_micros(100));
        }
    }

    pub fn report(mut self, plan: &Plan) -> Payload<'_> {
        let worker = self.thread.take().unwrap();
        let start = Instant::now();
        while !self.timeout && start.elapsed() < Duration::from_secs(1) {
            if self.child.try_wait().ok().flatten().is_some() && worker.is_finished() {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let error = if self.timeout {
            Some("monitor timeout".to_string())
        } else if worker.is_finished() {
            worker
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("monitor panicked")))
                .err()
                .map(|e| e.to_string())
                .or_else(|| match self.child.try_wait() {
                    Ok(Some(status)) if status.success() => None,
                    _ => Some("monitor worker failed to exit cleanly".to_string()),
                })
        } else {
            Some("monitor worker stalled".to_string())
        };
        let processed = self.processed.load(Acquire);
        payload(plan, json!({"processed_frames":processed,"error":error}))
    }
}
