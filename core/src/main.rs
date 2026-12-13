//! One transport per process. A request is one JSON line. "stop" gracefully
//! closes a running session. Losing stdin alone never abandons a bounded take.
mod control;
#[cfg(feature = "devices")]
mod device;
mod graph;
#[cfg(feature = "devices")]
mod live;
mod plan;
mod process;
mod record;
mod transport;

use anyhow::{bail, ensure, Context, Result};
use plan::{Mode, Plan, Request};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufRead, BufWriter, Read, Write};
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

const LINE_LIMIT: usize = 16 * 1024 * 1024;

// Drain a malformed command without growing memory with it. Keep protocol
// errors separate from I/O failure so the next edit (or stop) still works.
fn read_message(
    reader: &mut impl BufRead,
    limit: usize,
) -> std::io::Result<Option<Result<String>>> {
    let mut bytes = Vec::new();
    let n = reader
        .by_ref()
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut bytes)?;
    if n == 0 {
        return Ok(None);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    if bytes.len() > limit {
        reader.skip_until(b'\n')?;
        return Ok(Some(Err(anyhow::anyhow!("message exceeds {limit} bytes"))));
    }
    Ok(Some(
        String::from_utf8(bytes).context("invalid UTF-8 message"),
    ))
}

fn first_message() -> Result<String> {
    read_message(&mut std::io::stdin().lock(), LINE_LIMIT)?.context("missing request")?
}

fn commands(
    mut controller: Option<control::Controller>,
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) {
    let mut input = std::io::stdin().lock();
    while let Ok(Some(line)) = read_message(&mut input, LINE_LIMIT) {
        if finished.load(Relaxed) {
            break;
        }
        if line.as_ref().is_ok_and(|s| s.trim() == "stop") {
            stop.store(true, Relaxed);
            break;
        }
        if let Some(c) = &mut controller {
            let msg = match line.and_then(|s| c.command(&s)) {
                Ok(reply) => json!({"reply": reply}),
                Err(err) => json!({"error":format!("{err:#}")}),
            };
            let mut out = std::io::stdout().lock();
            if finished.load(Relaxed) || writeln!(out, "{msg}").is_err() {
                break;
            }
        }
    }
}

fn run(req: Request) -> Result<Value> {
    #[cfg(not(feature = "devices"))]
    ensure!(
        req.mode == Mode::Rehearse,
        "built without audio device support"
    );
    let mut plan = Plan::prepare(req)?;
    let clock = Arc::new(Clock::default());
    // Validate and allocate the graph before opening a take or any devices.
    let (graph, controller, stats) = if plan.req.graph.is_some() {
        let (graph, controller, stats) = control::prepare(&mut plan, &clock)?;
        (Some(graph), Some(controller), Some(stats))
    } else {
        (None, None, None)
    };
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
    let (input, output) = transport::connect(&mut plan, capture, &clock, graph);
    let stop = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let (flag, done) = (Arc::clone(&stop), Arc::clone(&finished));
    std::thread::spawn(move || commands(controller, flag, done));
    let result = match plan.req.mode {
        Mode::Rehearse => rehearse(
            &plan,
            input.unwrap(),
            output,
            writer.as_ref().unwrap(),
            &stop,
        ),
        #[cfg(feature = "devices")]
        _ => live::stream(&plan, input, output, writer.as_ref(), &clock, &stop),
        #[cfg(not(feature = "devices"))]
        _ => unreachable!(),
    };
    finished.store(true, Relaxed);
    // All capture handles have been dropped, including on a device error.
    let saved = writer.map(record::Writer::finish).transpose();
    let take = saved.as_ref().ok().and_then(Option::as_ref);
    let played = clock.played.load(Relaxed);
    let frames = take.map_or(played, |t| t.frames);
    let gaps = take.map(|t| t.gaps.as_slice()).unwrap_or_default();
    let mut report = json!({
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
    if let Some(stats) = stats {
        report["graph"] = stats.status();
    }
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
        Some("process") => process::process(&first_message()?),
        Some("run") => {
            let req = serde_json::from_str(&first_message()?)?;
            run(req)
        }
        _ => bail!("expected devices, run or process"),
    }
}

#[test]
fn bad_message_does_not_consume_the_next_command() {
    let mut input = &b"123456789\n\xff\nstop\n"[..];
    for _ in 0..2 {
        assert!(read_message(&mut input, 4).unwrap().unwrap().is_err());
    }
    assert_eq!(
        read_message(&mut input, 4).unwrap().unwrap().unwrap(),
        "stop"
    );
    assert!(read_message(&mut input, 4).unwrap().is_none());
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
