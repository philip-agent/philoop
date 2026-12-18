use crate::{
    device,
    plan::Plan,
    record::Writer,
    transport::{Clock, Input, Output},
};
use anyhow::{bail, ensure, Result};
use cpal::traits::StreamTrait;
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Arc,
};
use std::time::{Duration, Instant};

pub fn stream(
    plan: &Plan,
    input: Option<Input>,
    output: Option<Output>,
    writer: Option<&Writer>,
    clock: &Clock,
    stop: &AtomicBool,
) -> Result<()> {
    let req = &plan.req;
    // A refused real-time request or a glitch is a warning. Only failures stop a take.
    let in_error = Arc::new(device::Health::default());
    let out_error = Arc::new(device::Health::default());
    // Publish glitch counts on every exit, after both streams have closed.
    let _glitches = scopeguard::guard((), |()| {
        let count = |h: &device::Health| h.xruns.load(Relaxed);
        clock.input_xruns.store(count(&in_error), Relaxed);
        clock.output_xruns.store(count(&out_error), Relaxed);
    });
    let mic = input
        .map(|mut src| {
            device::input(
                req.input_device.as_deref(),
                plan.rate,
                plan.channels,
                Arc::clone(&in_error),
                move |data| src.process(data),
            )
        })
        .transpose()?;
    let speakers = output
        .map(|mut sink| {
            device::output(
                req.output_device.as_deref(),
                plan.rate,
                req.output_channels,
                Arc::clone(&out_error),
                move |data, starts_callback| sink.process(data, starts_callback),
            )
        })
        .transpose()?;

    if let Some(stream) = &mic {
        stream.play()?;
    }
    if let Some(stream) = &speakers {
        stream.play()?;
    }
    let mut progress = Instant::now();
    let mut last = 0;
    loop {
        ensure!(
            !in_error.failed.load(Relaxed),
            "input stream error{}, part of the take may be missing",
            in_error.because()
        );
        ensure!(
            !writer.is_some_and(Writer::failed),
            "recording writer failed"
        );
        if stop.load(Relaxed) {
            break;
        }
        // Failure of an already running monitor cannot terminate a dry take.
        let position = if mic.is_some() {
            clock.captured.load(Relaxed)
        } else {
            ensure!(
                !out_error.failed.load(Relaxed),
                "output stream error{}",
                out_error.because()
            );
            clock.played.load(Relaxed)
        };
        if position == plan.frames {
            break;
        }
        if position != last {
            last = position;
            progress = Instant::now();
        } else if progress.elapsed() > Duration::from_secs(5) {
            bail!("device stopped delivering frames");
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    drop(mic);
    ensure!(
        !in_error.failed.load(Relaxed),
        "input stream error during shutdown{}",
        in_error.because()
    );
    // Allow queued output to reach the device after the final non-silent block.
    if speakers.is_some() && !stop.load(Relaxed) {
        let start = Instant::now();
        while clock.silence.load(Relaxed) < 2 && !out_error.failed.load(Relaxed) {
            ensure!(
                start.elapsed() < Duration::from_secs(2),
                "output did not drain"
            );
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    drop(speakers);
    ensure!(
        !out_error.failed.load(Relaxed),
        "output stream error{}",
        out_error.because()
    );
    Ok(())
}
