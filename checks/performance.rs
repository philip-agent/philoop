use crate::statistics;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{Read, Seek},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(windows)]
fn resident_kib(child: &Child) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // SAFETY: Child owns the process handle and counters is writable for size bytes.
    let ok = unsafe { GetProcessMemoryInfo(child.as_raw_handle(), &mut counters, size) };
    (ok != 0).then_some((counters.WorkingSetSize / 1024) as u64)
}

#[cfg(target_os = "linux")]
fn resident_kib(child: &Child) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.id())).ok()?;
    status
        .lines()
        .find_map(|s| s.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn resident_kib(child: &Child) -> Option<u64> {
    let output = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &child.id().to_string()])
        .output()
        .ok()?;
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

const PAIRS: usize = 4;
const OFFSETS_US: [u64; 3] = [150, 1150, 2150];
const STARTS: usize = 8 * OFFSETS_US.len();

#[derive(Debug)]
struct Measurement {
    name: String,
    unit: &'static str,
    values: Vec<f64>,
    samples: usize,
}

type Measurements = Vec<Measurement>;

pub fn paired<T>(label: &str, mut measure: impl FnMut(usize) -> Result<T>) -> Result<Vec<(T, T)>> {
    let mut pairs = Vec::with_capacity(PAIRS);
    for round in 0..PAIRS {
        let mut run = |side: usize| {
            let build = ["base", "candidate"][side];
            println!("{label} · pair {}/{PAIRS} · {build}", round + 1);
            measure(side).with_context(|| format!("{label}, pair {}, {build}", round + 1))
        };
        let first = round % 2;
        let a = run(first)?;
        let b = run(1 - first)?;
        pairs.push(if first == 0 { (a, b) } else { (b, a) });
    }
    Ok(pairs)
}

fn milliseconds(line: &str, field: &str) -> Result<f64> {
    let value: f64 = line
        .split_once(field)
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .with_context(|| format!("missing {field} in {line}"))?
        .parse()?;
    ensure!(value.is_finite() && value >= 0., "invalid timing {line}");
    Ok(value)
}

fn timings(log: &str) -> Result<Measurements> {
    let mut lines = log.lines().filter(|line| {
        ![
            "First Play ms ",
            "prepare ms ",
            "out-of-route move submit ",
            "trim submit ",
            "next PCM ",
            "Timing {",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
    });
    let mut next = |prefix: &str| {
        lines
            .next()
            .and_then(|line| line.strip_prefix(prefix))
            .with_context(|| format!("expected benchmark line starting with {prefix}"))
    };
    let mut rows = vec![];
    for size in [1, 10, 50] {
        let starts: [[u64; 3]; STARTS] = serde_json::from_str(next(&format!(
            "{size}000 future events, First Play [offset_us, elapsed_ns, processing_ns]="
        ))?)
        .with_context(|| format!("invalid First Play measurements at {size}k events"))?;
        let mut play = Vec::with_capacity(STARTS);
        let mut processing = Vec::with_capacity(STARTS);
        let mut overhead = Vec::with_capacity(STARTS);
        for (i, [offset, elapsed, process]) in starts.into_iter().enumerate() {
            ensure!(
                offset == OFFSETS_US[i % OFFSETS_US.len()] && process > 0 && process <= elapsed,
                "invalid First Play sample {i} at {size}k events"
            );
            play.push(elapsed as f64 / 1e6);
            processing.push(process as f64 / 1e3);
            overhead.push((elapsed - process) as f64 / 1e6);
        }
        let fader = milliseconds(next("trim PCM ms ")?, " p95=")?;
        let stop = milliseconds(next("stop PCM ms ")?, " p95=")?;
        let state = next("active misses=")?;
        let (misses, clock) = state
            .split_once(" gaps=0 dropped=0 clock=")
            .with_context(|| format!("audio capture failed at {size}k events, misses={state}"))?;
        ensure!(clock.parse::<u64>()? > 0, "empty audio capture");
        for (name, unit, values, samples) in [
            ("First Play", "ms", play, STARTS),
            ("Startup processing", "µs", processing, STARTS),
            ("Startup overhead", "ms", overhead, STARTS),
            ("Fader p95", "ms", vec![fader], 100),
            ("Stop p95", "ms", vec![stop], 100),
            (
                "Missed deadlines",
                "blocks",
                vec![misses.parse::<u64>()? as f64],
                1,
            ),
        ] {
            rows.push(Measurement {
                name: format!("{size}k · {name}"),
                unit,
                values,
                samples,
            });
        }
    }
    ensure!(lines.next().is_none(), "unexpected benchmark output");
    Ok(rows)
}

fn measure(executable: &Path) -> Result<Measurements> {
    let mut log = tempfile::tempfile()?;
    let mut child = Command::new(executable)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .spawn()?;
    let start = Instant::now();
    let (mut peak, mut samples) = (0, 0);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "benchmark failed with {status}");
            break;
        }
        if start.elapsed() > Duration::from_secs(120) {
            let _ = child.kill();
            child.wait()?;
            bail!("benchmark exceeded two minutes");
        }
        if let Some(kib) = resident_kib(&child).filter(|&n| n > 0) {
            peak = peak.max(kib);
            samples += 1;
        }
        thread::sleep(Duration::from_millis(100));
    }
    ensure!(samples > 0, "no resident memory measurements");
    log.rewind()?;
    let mut rows = timings(&std::io::read_to_string(log.take(65536))?)?;
    rows.push(Measurement {
        name: "Peak sampled memory".into(),
        unit: "MiB",
        values: vec![peak as f64 / 1024.],
        samples,
    });
    Ok(rows)
}

pub fn compare(base: &Path, head: &Path) -> Result<Vec<Value>> {
    with_confirmation("Playback", || {
        let runs = paired("Playback", |side| measure([base, head][side]))?;
        summarize(&runs)
    })
}

pub fn with_confirmation(
    label: &str,
    mut measure: impl FnMut() -> Result<Vec<Value>>,
) -> Result<Vec<Value>> {
    let mut rows = measure()?;
    if !rows.iter().any(|row| row["regression"] == true) {
        return Ok(rows);
    }
    println!("{label} · repeating measurements to check suspected regressions");
    let repeat = measure().with_context(|| format!("Repeating {label} measurements"))?;
    ensure!(rows.len() == repeat.len(), "Incomplete {label} repeat");
    for (initial, second) in rows.iter_mut().zip(repeat) {
        ensure!(
            initial["name"] == second["name"]
                && initial["unit"] == second["unit"]
                && initial["delta"]["n"] == second["delta"]["n"]
                && initial["offsets_us"] == second["offsets_us"]
                && second["regression"].is_boolean(),
            "Mismatched {label} repeat for {}",
            initial["name"]
        );
        if initial["regression"] == true {
            initial["regression"] = second["regression"].clone();
            initial["confirmation"] = second;
        }
    }
    Ok(rows)
}

fn summarize(runs: &[(Measurements, Measurements)]) -> Result<Vec<Value>> {
    let expected = &runs.first().context("No paired measurements")?.0;
    for side in runs.iter().flat_map(|(a, b)| [a, b]) {
        ensure!(
            side.len() == expected.len()
                && side.iter().zip(expected).all(|(a, b)| a.name == b.name
                    && a.unit == b.unit
                    && a.values.len() == b.values.len()),
            "Playback measurements differ between runs"
        );
    }
    let mut rows = Vec::new();
    for (i, metric) in expected.iter().enumerate() {
        let pairs: Vec<_> = runs
            .iter()
            .flat_map(|(a, b)| a[i].values.iter().copied().zip(b[i].values.iter().copied()))
            .collect();
        let mut row = statistics::summarize(&metric.name, metric.unit, &pairs)?;
        if metric.values.len() == STARTS {
            row["offsets_us"] = json!(OFFSETS_US);
        }
        row["samples"] = json!({
            "base":runs.iter().map(|(a,_)| a[i].samples).sum::<usize>(),
            "head":runs.iter().map(|(_,b)| b[i].samples).sum::<usize>()
        });
        rows.push(row);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> String {
        let starts: Vec<_> = (0..24)
            .map(|i| [[150, 1150, 2150][i % 3], 1_250_000 + i * 1_000, 15_000])
            .collect();
        let starts = json!(starts);
        [1000, 10000, 50000]
            .map(|n| {
                format!(
                    "{n} future events, First Play [offset_us, elapsed_ns, processing_ns]={starts}\n\
                     First Play ms p50=1.25 p95=1.27\n\
                     prepare ms 1.15\n\
                     trim submit ms p50=0.01 p95=0.05\n\
                     trim PCM ms p50=1 p95=2.01 p99=3 max=4\n\
                     stop PCM ms p50=1 p95=2.15 p99=3 max=4\n\
                     Timing {{ blocks: 10 }}\n\
                     active misses=2 gaps=0 dropped=0 clock=1280\n"
                )
            })
            .concat()
    }

    #[test]
    fn reports_observed_audio_latency_and_deadlines_for_each_size() {
        let rows = timings(&sample()).unwrap();
        assert_eq!(rows.len(), 18);
        assert_eq!(rows[0].values[0], 1.25);
        assert_eq!(rows[1].unit, "µs");
        assert_eq!(rows[1].values, vec![15.; 24]);
        assert_eq!(rows[2].values[0], 1.235);
        assert_eq!(rows[9].values, [2.01]);
        assert_eq!(rows[16].values, [2.15]);
        assert_eq!(rows[17].name, "50k · Missed deadlines");
        assert_eq!(rows[17].values, [2.]);
    }

    #[test]
    fn balanced_order_preserves_the_identity_of_each_build() -> Result<()> {
        let mut order = Vec::new();
        let mut measurements = paired("test", |side| {
            order.push(side);
            let mut metrics = timings(&sample())?;
            metrics[0].values[0] += side as f64;
            metrics[3].values[0] += side as f64;
            Ok(metrics)
        })?;
        assert_eq!(order, [0, 1, 1, 0, 0, 1, 1, 0]);
        let rows = summarize(&measurements)?;
        for row in &rows[..3] {
            assert_eq!(row["samples"], json!({"base":96,"head":96}));
            assert_eq!(row["offsets_us"], json!([150, 1150, 2150]));
            assert_eq!(row["delta"]["n"], 96);
        }
        assert_eq!(rows[0]["pairs"][23], json!([1.273, 1.273]));
        assert_eq!(rows[0]["pairs"][24], json!([1.25, 2.25]));
        assert_eq!(rows[0]["regression"], false);
        assert_eq!(rows[3]["samples"], json!({"base":400,"head":400}));
        assert_eq!(rows[3]["head"]["n"], 4);
        assert_eq!(rows[3]["regression"], true);
        measurements[0].0[0].values.pop();
        assert!(summarize(&measurements).is_err());
        measurements[0].0 = timings(&sample())?;
        measurements[1].1.swap(0, 1);
        assert!(summarize(&measurements).is_err());
        Ok(())
    }

    #[test]
    fn fails_on_invalid_measurements_or_incomplete_audio() {
        for (from, to) in [
            ("gaps=0", "gaps=1"),
            ("dropped=0", "dropped=128"),
            ("clock=1280", "clock=0"),
            ("2.01", "NaN"),
            ("2.15", "-1"),
            ("[150,1250000,15000],", ""),
            ("[150,1250000", "[1150,1250000"),
            ("1250000,15000", "0,15000"),
            ("1250000,15000", "1250000,0"),
            ("1250000,15000", "10000,15000"),
            ("1250000,15000", "NaN,15000"),
            ("50000 future", "1000 future"),
            ("stop PCM", "missing"),
        ] {
            assert!(timings(&sample().replacen(from, to, 1)).is_err(), "{from}");
        }
    }

    fn metric(name: &str, head: f64) -> Value {
        statistics::summarize(name, "ms", &[(1., head); PAIRS]).unwrap()
    }

    #[test]
    fn stable_results_and_improvements_need_no_repeat() -> Result<()> {
        let mut calls = 0;
        let rows = with_confirmation("test", || {
            calls += 1;
            Ok(vec![metric("stable", 1.), metric("faster", 0.2)])
        })?;
        assert_eq!(calls, 1);
        assert!(rows.iter().all(|row| row.get("confirmation").is_none()));
        Ok(())
    }

    #[test]
    fn only_persistent_slowdowns_are_flagged_after_one_shared_repeat() -> Result<()> {
        let mut runs = [
            vec![metric("a", 2.), metric("b", 3.), metric("c", 1.)],
            vec![metric("a", 3.), metric("b", 1.), metric("c", 4.)],
        ]
        .into_iter();
        let rows = with_confirmation("test", || Ok(runs.next().unwrap()))?;
        assert_eq!(rows[0]["regression"], true);
        assert_eq!(rows[0]["confirmation"], metric("a", 3.));
        assert_eq!(rows[1]["regression"], false);
        assert_eq!(rows[1]["delta"]["value"], 2.);
        assert_eq!(rows[1]["confirmation"], metric("b", 1.));
        assert_eq!(rows[2], metric("c", 1.));
        Ok(())
    }

    #[test]
    fn failed_or_incompatible_repeats_fail_verification() {
        for repeat in [
            Err(anyhow::anyhow!("benchmark failed")),
            Ok(vec![]),
            Ok(vec![metric("b", 2.)]),
            Ok(vec![statistics::summarize("a", "ms", &[(1., 2.)]).unwrap()]),
        ] {
            let mut runs = [Ok(vec![metric("a", 2.)]), repeat].into_iter();
            assert!(with_confirmation("test", || runs.next().unwrap()).is_err());
        }
    }
}
