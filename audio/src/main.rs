//! One transport per process. A request is one JSON line. "stop" gracefully
//! closes a running session. Losing stdin alone never abandons a bounded take.
use philoop_engine::{control, monitor, plan, record, transport, LINE_LIMIT};
#[cfg(feature = "devices")]
mod device;
#[cfg(feature = "devices")]
mod live;
mod process;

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
    mut effects: Option<&mut monitor::Monitor>,
) -> Result<()> {
    let req = &plan.req;
    let mut monitor = if let Some(path) = &req.monitor_file {
        philoop_engine::batch::project::editable(path)?;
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
        if let Some(worker) = &mut effects {
            worker.wait_for(sent as u64, stop);
        }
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

fn first_message(limit: usize) -> Result<String> {
    read_message(&mut std::io::stdin().lock(), limit)?.context("missing request")?
}

fn clap_monitor() -> Result<()> {
    use std::io::{stdin, stdout, BufReader};
    // Keep private copies of the PCM pipes. Redirect both descriptors before
    // loading any native library so a plugin's diagnostics never become audio.
    #[cfg(unix)]
    let (source, sink, null) = {
        use std::os::fd::AsFd;
        (
            File::from(stdin().as_fd().try_clone_to_owned()?),
            File::from(stdout().as_fd().try_clone_to_owned()?),
            c"/dev/null",
        )
    };
    #[cfg(windows)]
    let (source, sink, null) = {
        use std::os::windows::io::AsHandle;
        (
            File::from(stdin().as_handle().try_clone_to_owned()?),
            File::from(stdout().as_handle().try_clone_to_owned()?),
            c"NUL",
        )
    };
    // SAFETY: This is a new worker's single thread. No stdio references
    // survive the redirection and all private pipes are independently owned.
    unsafe {
        let fd = libc::open(null.as_ptr(), libc::O_RDWR);
        ensure!(fd >= 2, "cannot open null device");
        let redirected = libc::dup2(fd, 0) >= 0 && libc::dup2(fd, 1) >= 0;
        libc::close(fd);
        ensure!(redirected, "cannot isolate monitor pipes");
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{
                SetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
            };
            // Also redirect DLLs using Win32 instead of the process C runtime.
            for (id, fd) in [(STD_INPUT_HANDLE, 0), (STD_OUTPUT_HANDLE, 1)] {
                let handle = libc::get_osfhandle(fd);
                ensure!(
                    handle != -1 && SetStdHandle(id, handle as _) != 0,
                    "cannot isolate monitor handles"
                );
            }
        }
    }
    philoop_engine::batch::serve_clap(BufReader::new(source), sink)
}

fn commands(
    mut controller: Option<control::Controller>,
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    stop_on_eof: bool,
) {
    let mut input = std::io::stdin().lock();
    loop {
        let Ok(Some(line)) = read_message(&mut input, LINE_LIMIT) else {
            // A bounded take normally outlives its host's pipe.
            if stop_on_eof {
                stop.store(true, Relaxed);
            }
            break;
        };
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

/// The transport fields of a report, once both streams have closed.
fn outcome(
    plan: &Plan,
    clock: &Clock,
    saved: &Result<Option<record::Summary>>,
    failed: bool,
    stop: bool,
) -> Value {
    let take = saved.as_ref().ok().and_then(Option::as_ref);
    let played = clock.played.load(Relaxed);
    let frames = take.map_or(played, |t| t.frames);
    let gaps = take.map(|t| t.gaps.as_slice()).unwrap_or_default();
    // A device glitch can lose input the dry take cannot place.
    let input_xruns = clock.input_xruns.load(Relaxed);
    json!({
        "version":1, "mode":plan.req.mode, "rate":plan.rate,
        "channels":if plan.channels == 0 {plan.req.output_channels} else {plan.channels},
        "output_channels":if plan.output {plan.req.output_channels} else {0},
        "requested_frames":plan.frames, "frames":saved.is_ok().then_some(frames), "played_frames":played,
        "stopped":stop && frames<plan.frames,
        "complete":saved.is_ok() && !failed && frames==plan.frames && gaps.is_empty() && input_xruns==0,
        "input_xruns":input_xruns, "output_xruns":clock.output_xruns.load(Relaxed),
        "gaps":saved.is_ok().then_some(gaps), "monitor_underflow_frames":clock.underruns.load(Relaxed),
        "monitor_overflow_frames":clock.overruns.load(Relaxed),
        "stream_error":failed, "writer_error":saved.is_err()
    })
}

fn run(req: Request) -> Result<String> {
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
    // Executables are explicit launch arguments, never selected by file data.
    let (mut effects, ports) = if plan.req.effects.is_some() {
        let mut args = std::env::args_os().skip(2);
        let (worker, ports) = match args.next().as_deref().and_then(|v| v.to_str()) {
            Some("--clap-monitor") => monitor::Monitor::start_clap(&plan, Arc::clone(&clock))?,
            _ => bail!("monitor effects require explicit worker launch"),
        };
        (Some(worker), Some(ports))
    } else {
        (None, None)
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
    let (input, output) = transport::connect(&mut plan, capture, &clock, graph, ports);
    let stop = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let (flag, done) = (Arc::clone(&stop), Arc::clone(&finished));
    let stop_on_eof = plan.req.stop_on_eof;
    std::thread::spawn(move || commands(controller, flag, done, stop_on_eof));
    let result = match plan.req.mode {
        Mode::Rehearse => rehearse(
            &plan,
            input.unwrap(),
            output,
            writer.as_ref().unwrap(),
            &stop,
            effects.as_mut(),
        ),
        #[cfg(feature = "devices")]
        _ => live::stream(&plan, input, output, writer.as_ref(), &clock, &stop),
        #[cfg(not(feature = "devices"))]
        _ => unreachable!(),
    };
    finished.store(true, Relaxed);
    // All capture handles have been dropped, including on a device error.
    let saved = writer.map(record::Writer::finish).transpose();
    let mut report = outcome(&plan, &clock, &saved, result.is_err(), stop.load(Relaxed));
    if let Some(stats) = stats {
        report["graph"] = stats.report();
    }
    if plan.output {
        report["monitor_gaps"] = json!(clock.monitor_gaps());
        report["route"] = json!(plan.req.route);
        report["backing_frames"] = json!(plan.backing_frames);
        report["backing_gain"] = json!(plan.req.backing_gain);
        report["monitor_gain"] = json!(plan.req.monitor_gain);
    }
    #[derive(serde::Serialize)]
    struct Report<'a> {
        #[serde(flatten)]
        transport: Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        effects: Option<monitor::Payload<'a>>,
    }
    let report = serde_json::to_string(&Report {
        transport: report,
        effects: effects.map(|worker| worker.report(&plan)),
    })?;
    if let Some(path) = sidecar {
        philoop_engine::batch::project::editable(&path)?;
        let mut file = File::create_new(path).context("cannot create take report")?;
        file.write_all(report.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }
    saved?;
    result?;
    Ok(report)
}

fn execute() -> Result<String> {
    match std::env::args().nth(1).as_deref() {
        #[cfg(feature = "devices")]
        Some("philoop-output-v1") => {
            use cpal::traits::StreamTrait;
            use philoop_engine::session::bridge::Receiver;
            let (receiver, rate) = Receiver::connect()?;
            let mut sink = receiver.clone();
            let health = Arc::new(device::Health::default());
            let stream = device::output(None, rate, 2, health.clone(), move |data, starts| {
                sink.consume(data, starts);
            })?;
            stream.play()?;
            receiver.ready();
            // Closing the parent's lifetime pipe also terminates orphaned streams.
            let closed = Arc::new(AtomicBool::new(false));
            let eof = closed.clone();
            std::thread::spawn(move || {
                let _ = std::io::stdin().read(&mut [0u8]);
                eof.store(true, Relaxed);
            });
            while !closed.load(Relaxed) {
                ensure!(
                    !health.failed.load(Relaxed),
                    "output stream error{}",
                    health.because()
                );
                if health.realtime_denied.load(Relaxed) {
                    receiver.realtime_denied();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(String::new())
        }
        #[cfg(feature = "devices")]
        Some("devices") => Ok(device::devices()?.to_string()),
        #[cfg(not(feature = "devices"))]
        Some("devices") => bail!("built without audio device support"),
        // A replay contains both the initial graph and the applied journal.
        Some("process") => Ok(process::process(&first_message(4 * LINE_LIMIT)?)?.to_string()),
        Some("run") => {
            let req = serde_json::from_str(&first_message(LINE_LIMIT)?)?;
            run(req)
        }
        Some("plugin-probe") => {
            // Bounded disposable probe worker used by PluginCatalog::scan_with_worker.
            // Wait for EOF on stdin so the parent's job object / rlimits are active
            // before loading any third-party dynamic library.
            let mut sink = Vec::new();
            let _ = std::io::stdin().read_to_end(&mut sink);
            let mut args = std::env::args_os().skip(2);
            let module = std::path::PathBuf::from(args.next().context("missing plugin path")?);
            let index: u32 = args
                .next()
                .context("missing plugin index")?
                .to_string_lossy()
                .parse()
                .context("invalid plugin index")?;
            let result_path =
                std::path::PathBuf::from(args.next().context("missing probe result path")?);
            let payload = match philoop_engine::plugin::probe(&module, index) {
                Ok(desc) => json!({ "ok": desc.to_probe_json() }),
                Err(err) => json!({ "error": format!("{err:#}") }),
            };
            std::fs::write(&result_path, serde_json::to_vec(&payload)?)?;
            Ok(String::new())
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

#[test]
fn an_input_glitch_leaves_a_whole_take_incomplete() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let plan = Plan::prepare(serde_json::from_value(json!({
        "mode":"record","take":dir.path().join("take.wav"),"rate":48000,"channels":1,"frames":48000,
        "output_channels":2,"monitor_gain":0,"backing_gain":1,"block":256,"slots":128
    }))?)?;
    // Every frame the device delivered reached the disk.
    let saved = Ok(Some(record::Summary {
        frames: 48000,
        gaps: vec![],
    }));
    for (input, output, complete) in [(0, 0, true), (1, 0, false), (0, 1, true)] {
        let clock = Clock::default();
        clock.played.store(48000, Relaxed);
        clock.input_xruns.store(input, Relaxed);
        clock.output_xruns.store(output, Relaxed);
        let report = outcome(&plan, &clock, &saved, false, false);
        assert_eq!(report["input_xruns"], input);
        assert_eq!(report["output_xruns"], output);
        assert_eq!(report["gaps"], json!([]));
        assert_eq!(report["complete"], complete, "{input} {output}");
    }
    Ok(())
}

fn main() {
    let result = if std::env::args().nth(1).as_deref() == Some("clap-monitor") {
        clap_monitor()
    } else {
        execute().map(|value| println!("{value}"))
    };
    if let Err(err) = result {
        eprintln!("{err:#}");
        std::process::exit(1)
    }
}
