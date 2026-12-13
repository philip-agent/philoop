//! One transport per process. A request is one JSON line. "stop" gracefully
//! closes a running session. Losing stdin alone never abandons a bounded take.
#[cfg(feature = "devices")]
mod device;
#[cfg(feature = "devices")]
mod live;
mod plan;
mod record;
mod transport;

use anyhow::{bail, ensure, Context, Result};
use plan::{Mode, Plan, Request};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering::Relaxed},
    Arc,
};
use std::time::{Duration, Instant};
use transport::{Clock, Input, Output};

fn rehearse(
    plan: &Plan,
    mut src: Input,
    mut out: Option<Output>,
    writer: &record::Writer,
    stop: &AtomicBool,
) -> Result<()> {
    let req = &plan.req;
    let mut monitor = if let Some(path) = &req.monitor_file {
        let spec = hound::WavSpec {
            channels: req.output_channels as u16,
            sample_rate: plan.rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        Some(hound::WavWriter::new(
            BufWriter::new(File::create_new(path)?),
            spec,
        )?)
    } else {
        None
    };
    let mut buf = vec![0.0; req.block * req.output_channels];
    let input = plan.source.as_ref().context("missing rehearsal input")?;
    let start = Instant::now();
    let mut sent = 0;
    for chunk in input.samples().chunks(req.block * plan.channels) {
        if req.paced {
            let target = Duration::from_secs_f64(sent as f64 / f64::from(plan.rate));
            while start.elapsed() < target && !stop.load(Relaxed) {
                ensure!(!writer.failed(), "recording writer failed");
                std::thread::sleep(
                    target
                        .saturating_sub(start.elapsed())
                        .min(Duration::from_millis(5)),
                );
            }
        } else {
            while !src.capture.ready() && !stop.load(Relaxed) {
                ensure!(!writer.failed(), "recording writer failed");
                std::thread::sleep(Duration::from_micros(100));
            }
        }
        if stop.load(Relaxed) {
            break;
        }
        ensure!(!writer.failed(), "recording writer failed");
        src.process(chunk);
        let frames = chunk.len() / plan.channels;
        sent += frames;
        if let (Some(sink), Some(wav)) = (&mut out, &mut monitor) {
            let data = &mut buf[..frames * req.output_channels];
            sink.process(data, true);
            for &x in data.iter() {
                wav.write_sample(x)?;
            }
        }
    }
    if let Some(wav) = monitor {
        wav.finalize()?;
    }
    Ok(())
}

fn run(req: Request, stop: &AtomicBool) -> Result<Value> {
    #[cfg(not(feature = "devices"))]
    ensure!(
        req.mode == Mode::Rehearse,
        "built without audio device support"
    );
    let mut plan = Plan::prepare(req)?;
    let (capture, writer, sidecar) = if let Some(path) = &plan.req.take {
        let mut filename = path.as_os_str().to_os_string();
        filename.push(".json");
        let sidecar = std::path::PathBuf::from(filename);
        ensure!(
            !sidecar.try_exists()? && Some(&sidecar) != plan.req.monitor_file.as_ref(),
            "take report destination is not new"
        );
        let (capture, writer) = record::start(
            path,
            plan.rate,
            plan.channels,
            plan.req.block,
            plan.req.slots,
        )?;
        (Some(capture), Some(writer), Some(sidecar))
    } else {
        (None, None, None)
    };
    let clock = Arc::new(Clock::default());
    let (input, output) = transport::connect(&mut plan, capture, &clock);
    let result = match plan.req.mode {
        Mode::Rehearse => rehearse(
            &plan,
            input.unwrap(),
            output,
            writer.as_ref().unwrap(),
            stop,
        ),
        #[cfg(feature = "devices")]
        _ => live::stream(&plan, input, output, writer.as_ref(), &clock, stop),
        #[cfg(not(feature = "devices"))]
        _ => unreachable!(),
    };
    // All capture handles have been dropped, including on a device error.
    let saved = writer.map(record::Writer::finish).transpose();
    let take = saved.as_ref().ok().and_then(Option::as_ref);
    let played = clock.played.load(Relaxed);
    let frames = take.map_or(played, |t| t.frames);
    let gaps = take.map(|t| t.gaps.as_slice()).unwrap_or_default();
    let report = json!({
        "version":1, "mode":plan.req.mode, "rate":plan.rate,
        "channels":if plan.channels == 0 {plan.req.output_channels} else {plan.channels},
        "output_channels":if plan.output {plan.req.output_channels} else {0},
        "requested_frames":plan.frames, "frames":saved.is_ok().then_some(frames), "played_frames":played,
        "stopped":stop.load(Relaxed) && frames<plan.frames,
        "complete":saved.is_ok() && result.is_ok() && frames==plan.frames && gaps.is_empty(),
        "gaps":saved.is_ok().then_some(gaps), "monitor_underflow_frames":clock.underruns.load(Relaxed),
        "monitor_overflow_frames":clock.overruns.load(Relaxed),
        "stream_error":result.is_err(), "writer_error":saved.is_err()
    });
    if let Some(path) = sidecar {
        let mut file = File::create_new(path).context("cannot create take report")?;
        serde_json::to_writer(&mut file, &report)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    saved?;
    result?;
    Ok(report)
}

fn execute() -> Result<Value> {
    match std::env::args().nth(1).as_deref() {
        #[cfg(feature = "devices")]
        Some("devices") => device::devices(),
        #[cfg(not(feature = "devices"))]
        Some("devices") => bail!("built without audio device support"),
        Some("run") => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            let req: Request = serde_json::from_str(&line)?;
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut line = String::new();
                if std::io::stdin().read_line(&mut line).is_ok() && line.trim() == "stop" {
                    flag.store(true, Relaxed);
                }
            });
            run(req, &stop)
        }
        _ => bail!("expected devices or run"),
    }
}

fn main() {
    match execute() {
        Ok(value) => println!("{value}"),
        Err(err) => {
            eprintln!("{err:#}");
            std::process::exit(1)
        }
    }
}
