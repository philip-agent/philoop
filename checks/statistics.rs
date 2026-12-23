use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};

struct Summary {
    median: f64,
    mad: f64,
    stats: Value,
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let n = values.len();
    values[(n - 1) / 2].midpoint(values[n / 2])
}

fn summarize_values(mut values: Vec<f64>) -> Summary {
    let n = values.len();
    let center = median(&mut values);
    let mut deviations: Vec<_> = values.iter().map(|v| (v - center).abs()).collect();
    let mad = median(&mut deviations);
    Summary {
        median: center,
        mad,
        stats: json!({
            "value": center, "mad": mad, "n": n, "min": values[0], "max": values[n - 1]
        }),
    }
}

pub fn summarize(name: &str, unit: &str, pairs: &[(f64, f64)]) -> Result<Value> {
    let (absolute, relative): (f64, f64) = match unit {
        "µs" => (5., 0.10),
        "ms" => (0.5, 0.10),
        "s" => (0.05, 0.10),
        "MiB" => (4., 0.10),
        "blocks" => (2., 0.25),
        _ => bail!("unknown measurement unit {unit}"),
    };
    ensure!(!pairs.is_empty(), "no paired measurements for {name}");
    for &(a, b) in pairs {
        ensure!(
            a.is_finite() && b.is_finite() && a >= 0. && b >= 0.,
            "invalid pair for {name}: {a}, {b}"
        );
    }

    let base = summarize_values(pairs.iter().map(|&(a, _)| a).collect());
    let head = summarize_values(pairs.iter().map(|&(_, b)| b).collect());
    let floor = absolute.max(relative * base.median);
    let changes: Vec<_> = pairs.iter().map(|&(a, b)| b - a).collect();
    let slower = changes.iter().filter(|&&d| d > floor).count();
    let faster = changes.iter().filter(|&&d| d < -floor).count();
    let delta = summarize_values(changes);
    let threshold = floor.max(3. * delta.mad);
    let percent =
        (unit != "blocks" && base.median > absolute).then(|| delta.median / base.median * 100.);
    ensure!(
        threshold.is_finite() && percent.is_none_or(f64::is_finite),
        "measurement overflow for {name}"
    );

    let consistent = |count| pairs.len() >= 4 && count >= (3 * pairs.len()).div_ceil(4);
    let regression = consistent(slower) && delta.median > threshold && head.median > base.median;
    let improvement = consistent(faster) && delta.median < -threshold && head.median < base.median;
    Ok(json!({
        "name": name, "unit": unit, "pairs": pairs,
        "base": base.stats, "head": head.stats, "delta": delta.stats,
        "floor": floor, "threshold": threshold, "percent": percent,
        "slower": slower, "faster": faster,
        "regression": regression, "improvement": improvement
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(unit: &str, pairs: &[(f64, f64)]) -> Value {
        summarize("Example", unit, pairs).unwrap()
    }

    #[test]
    fn preserves_pair_order_and_summarizes_the_actual_differences() {
        let pairs = [(30., 18.), (1., 4.), (20., 23.), (2., 5.)];
        let r = row("ms", &pairs);
        assert_eq!(r["pairs"], json!(pairs));
        assert_eq!(
            r["base"],
            json!({"value":11.,"mad":9.5,"min":1.,"max":30.,"n":4})
        );
        assert_eq!(r["head"]["value"], 11.5);
        assert_eq!(
            r["delta"],
            json!({"value":3.,"mad":0.,"min":-12.,"max":3.,"n":4})
        );
        assert_eq!(r["slower"], 3);
        assert_eq!(r["faster"], 1);
        assert_eq!(r["regression"], true);
        assert_eq!(r["improvement"], false);
    }

    #[test]
    fn contradictory_or_flat_side_medians_do_not_trigger_a_warning() {
        for head in [1., 17.] {
            let r = row("ms", &[(1., 4.), (2., 5.), (20., 23.), (30., head)]);
            assert_eq!(r["delta"]["value"], 3.);
            assert_eq!(r["regression"], false);
            assert_eq!(r["improvement"], false);
        }
    }

    #[test]
    fn needs_four_pairs_and_three_quarters_beyond_the_floor() {
        let mut pairs = vec![(10., 8.); 3];
        assert_eq!(row("ms", &pairs)["improvement"], false);
        pairs.push((10., 1000.));
        let r = row("ms", &pairs);
        assert_eq!(r["percent"], -20.);
        assert_eq!(r["improvement"], true);
        assert_eq!(r["regression"], false);
        pairs.push((10., 9.5));
        let r = row("ms", &pairs);
        assert_eq!(r["faster"], 3);
        assert_eq!(r["delta"]["value"], -2.);
        assert_eq!(r["improvement"], false);
    }

    #[test]
    fn isolated_spikes_and_high_variability_are_inconclusive() {
        let spike = row("ms", &[(10., 10.), (10., 999.), (10., 10.), (10., 10.)]);
        assert_eq!(spike["regression"], false);
        let noisy = row("ms", &[(10., 12.), (10., 13.), (10., 25.), (10., 26.)]);
        assert_eq!(noisy["slower"], 4);
        assert_eq!(noisy["delta"]["mad"], 6.5);
        assert_eq!(noisy["threshold"], 19.5);
        assert_eq!(noisy["regression"], false);
    }

    #[test]
    fn respects_absolute_and_relative_floors_and_suppresses_unstable_percentages() {
        for (unit, minimum, relative) in [
            ("µs", 5., 10.),
            ("ms", 0.5, 10.),
            ("s", 0.05, 10.),
            ("MiB", 4., 10.),
            ("blocks", 2., 25.),
        ] {
            let zero = row(unit, &[(0., minimum); 4]);
            assert_eq!(zero["floor"], minimum);
            assert_eq!(zero["regression"], false);
            assert!(zero["percent"].is_null());
            let small = row(unit, &[(minimum, 3. * minimum); 4]);
            assert_eq!(small["regression"], true);
            assert!(small["percent"].is_null());
            let large = row(unit, &[(100., 100. + relative); 4]);
            assert_eq!(large["floor"], relative);
            assert_eq!(large["regression"], false);
            assert_eq!(large["percent"].is_null(), unit == "blocks");
        }
    }

    #[test]
    fn rejects_unusable_measurements() {
        assert!(summarize("Example", "frames", &[(1., 2.)]).is_err());
        assert!(summarize("Example", "ms", &[]).is_err());
        for invalid in [-1., f64::NAN, f64::INFINITY] {
            assert!(summarize("Example", "ms", &[(1., invalid)]).is_err());
            assert!(summarize("Example", "ms", &[(invalid, 1.)]).is_err());
        }
    }
}
