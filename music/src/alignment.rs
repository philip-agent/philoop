//! Drift fit from isolated guide channels. The measured lag maps output to dry time.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

fn center(signal: &[f64]) -> Vec<f64> {
    let scale = signal
        .iter()
        .map(|x| x.abs())
        .fold(f64::MIN_POSITIVE, f64::max);
    let mean = signal.iter().map(|x| x / scale).sum::<f64>() / signal.len() as f64;
    signal.iter().map(|x| x / scale - mean).collect()
}

fn marker(x: &[f64], y: &[f64], start: usize, limit: usize) -> Result<(f64, f64, f64)> {
    let lo = start.saturating_sub(limit);
    let hi = start
        .saturating_add(limit)
        .min(y.len().checked_sub(x.len()).context("short recording")?);
    ensure!(lo <= hi, "no complete window");
    let x = center(x);
    let power = x.iter().map(|v| v * v).sum::<f64>();
    ensure!(
        power > 32. * f64::EPSILON * x.len() as f64,
        "constant guide near {start}"
    );
    let y = center(&y[lo..hi + x.len()]);
    let mut correlations = Vec::with_capacity(hi - lo + 1);
    for window in y.windows(x.len()) {
        let mut dot = 0.;
        let mut sum = 0.;
        let mut squares = 0.;
        for (&a, &b) in x.iter().zip(window) {
            dot += a * b;
            sum += b;
            squares += b * b;
        }
        let energy = squares - sum * sum / x.len() as f64;
        correlations.push(if energy > 32. * f64::EPSILON * y.len() as f64 {
            (dot / (power * energy).sqrt()).clamp(-1., 1.)
        } else {
            0.
        });
    }
    let strongest = |except: Option<usize>, adj: Option<usize>| {
        correlations
            .iter()
            .enumerate()
            .filter(|(k, _)| Some(*k) != except && Some(*k) != adj)
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(k, v)| (k, *v))
    };
    let (i, peak) = strongest(None, None).unwrap();
    ensure!(peak.abs() >= 0.65, "weak guide near {start}");
    let mut runner = strongest(Some(i), None);
    if let Some((j, v)) = runner {
        if i.abs_diff(j) == 1 && peak.abs() < 0.9 && v * peak > 0. {
            runner = strongest(Some(i), Some(j));
        }
    }
    let rival = runner.map_or(0., |(_, v)| v.abs());
    ensure!(peak.abs() - rival >= 0.1, "ambiguous guide near {start}");
    let mut lag = (lo + i) as f64 - start as f64;
    if i > 0 && i + 1 < correlations.len() && peak.abs() < 0.999999 {
        let (a, c) = (correlations[i - 1], correlations[i + 1]);
        lag += (c - a) / (2. * (2. * peak - a - c));
    }
    Ok((lag, peak, rival))
}

pub fn calibrate(
    reference: &[f64],
    recorded: &[f64],
    windows: &[[usize; 2]],
    max_lag: usize,
) -> Result<Value> {
    ensure!(
        windows.len() >= 2
            && max_lag > 0
            && reference.iter().chain(recorded).all(|x| x.is_finite()),
        "expected finite guides, two or more windows and positive max_lag"
    );
    let mut evidence = vec![];
    let mut points = vec![];
    let mut polarity = 0;
    let mut end = 0;
    for &[a, b] in windows {
        ensure!(
            a >= end && b.saturating_sub(a) >= 16 && b <= reference.len(),
            "expected ordered disjoint windows at least 16 frames long"
        );
        end = b;
        let (lag, c, r) = marker(&reference[a..b], recorded, a, max_lag)?;
        ensure!(c * polarity as f64 >= 0., "guide polarity changed");
        polarity = c.signum() as i32;
        points.push(((a + b - 1) as f64 / 2., lag));
        evidence.push(json!({"start":a,"stop":b,"lag":lag,"correlation":c,"runner_up":r}));
    }
    let n = points.len() as f64;
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let drift = points.iter().map(|(x, y)| (x - mx) * (y - my)).sum::<f64>()
        / points.iter().map(|(x, _)| (x - mx).powi(2)).sum::<f64>();
    let offset = my - drift * mx;
    let error = points
        .iter()
        .map(|(x, y)| (y - offset - drift * x).abs())
        .fold(0., f64::max);
    ensure!(
        drift.abs() <= 0.01 && error <= 0.75,
        "excessive drift or inconsistent guide timing"
    );
    Ok(
        json!({"offset":offset,"speed":1.+drift,"drift_ppm":drift*1e6,"polarity":polarity,"max_error":error,"windows":evidence}),
    )
}
