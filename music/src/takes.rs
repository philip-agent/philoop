//! Work from applied output time. A requested route alone is not evidence.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::VecDeque, path::Path};

type Log = Option<VecDeque<[i64; 2]>>;
fn log(v: &Value) -> Result<Log> {
    if v.is_null() {
        return Ok(None);
    }
    let mut rows: Vec<[i64; 2]> = serde_json::from_value(v.clone())?;
    ensure!(rows.iter().all(|[a, b]| 0 <= *a && a < b), "invalid gap");
    rows.sort_unstable();
    Ok(Some(rows.into()))
}
fn overlap(log: &mut Log, start: i64, stop: i64) -> Value {
    let Some(log) = log else { return Value::Null };
    while log.front().is_some_and(|p| p[1] <= start) {
        log.pop_front();
    }
    json!(log
        .iter()
        .take_while(|p| p[0] < stop)
        .filter(|p| p[1] > start)
        .map(|&[a, b]| [a.max(start), b.min(stop)])
        .collect::<Vec<_>>())
}

pub fn passes(
    report: &Value,
    take: &str,
    [start, stop]: [i64; 2],
    fit: Option<&Value>,
) -> Result<Vec<Value>> {
    ensure!(
        matches!(report["mode"].as_str(), Some("record" | "rehearse"))
            && !take.is_empty()
            && 0 <= start
            && start < stop,
        "expected recording, take and phrase"
    );
    ensure!(fit.is_none_or(Value::is_object), "expected alignment");
    let number = |key: &str, default: f64| {
        fit.and_then(|v| v.get(key))
            .map_or(Ok(default), |v| v.as_f64().context("invalid alignment"))
    };
    let (speed, offset) = (number("speed", 1.)?, number("offset", 0.)?);
    ensure!(speed > 0., "speed must be positive");
    let mut dry = log(&report["gaps"])?;
    let mut monitor = log(&report["monitor_gaps"])?;
    let slices: Vec<[i64; 3]> = serde_json::from_value(crate::batch(
        json!({"action":"backing_slices","report":report}),
    )?)?;
    let mut result = vec![];
    for slice @ [a, b, source] in slices {
        ensure!(0 <= a && a < b && source >= 0, "invalid backing slice");
        let lo = start.max(source);
        let hi = stop.min(source.checked_add(b - a).context("slice overflow")?);
        if hi <= lo {
            continue;
        }
        let left = a + (lo - source);
        let right = a + (hi - source);
        let first = (offset + speed * left as f64 + 0.5).floor();
        let last = (first + speed * (hi - lo - 1) as f64).ceil();
        ensure!(
            first.abs() < 9e15 && last.abs() < 9e15,
            "capture index outside exact range"
        );
        let (first, end) = (first as i64, last as i64 + 1);
        let gaps = overlap(&mut dry, first, end);
        let mut reasons = vec![];
        if (lo, hi) != (start, stop) {
            reasons.push("partial");
        }
        if first < 0 {
            reasons.push("before_capture");
        }
        match report["frames"].as_i64() {
            None => reasons.push("unknown_length"),
            Some(n) if end > n => reasons.push("truncated"),
            _ => {}
        }
        if gaps.is_null() {
            reasons.push("unknown_gaps");
        } else if gaps != json!([]) {
            reasons.push("capture_gap");
        }
        // A packet the input device dropped leaves no gap in the take. Each
        // later frame lands earlier than the backing it was played against.
        match report["input_xruns"].as_u64() {
            None => reasons.push("unknown_xruns"),
            Some(0) => {}
            Some(_) => reasons.push("uncertain_input_timing"),
        }
        let clip = reasons
            .is_empty()
            .then(|| json!({"take":take,"span":[lo,hi],"offset":first,"speed":speed}));
        result.push(json!({"id":crate::arrange::digest(&json!([take,slice]))?,"slice":slice,"requested":[start,stop],
            "take":take,"output":[left,right],"backing":[lo,hi],"capture":[first,end],"gaps":gaps,
            "monitor_gaps":overlap(&mut monitor,left,right),"reasons":reasons,"clip":clip}));
    }
    Ok(result)
}
pub fn punch(
    report: &Value,
    take: &str,
    region: [i64; 2],
    visit: usize,
    fit: Option<&Value>,
) -> Result<Value> {
    let mut selected = passes(report, take, region, fit)?
        .into_iter()
        .filter(|p| p["requested"] == p["backing"])
        .nth(visit)
        .context("phrase not played continuously on that visit")?;
    ensure!(
        !selected["clip"].is_null(),
        "unavailable capture: {}",
        selected["reasons"]
    );
    Ok(selected["clip"].take())
}

/// Caller supplies a trusted Philoop audio executable, never a project-selected helper.
pub fn capture(binary: &Path, request: &Value) -> Result<Value> {
    let mut plan = request.clone();
    ensure!(
        plan.is_object()
            && matches!(
                plan["mode"].as_str(),
                Some("rehearse" | "record" | "play" | "perform")
            ),
        "expected transport plan"
    );
    ensure!(
        plan.get("control").is_none()
            && plan.get("env").is_none()
            && plan.get("script").is_none()
            && plan["wait"] != false,
        "use synchronous transport with a live graph"
    );
    if let Some(effects) = plan.get("effects") {
        let chain = effects.get("chain").unwrap_or(effects);
        ensure!(
            chain.as_array().is_some_and(|nodes| !nodes.is_empty()
                && nodes
                    .iter()
                    .all(|n| matches!(n["op"].as_str(), Some("processor" | "plugin")))),
            "expected archived stages or pinned plugins"
        );
    }
    for k in ["take", "monitor_file"] {
        if let Some(dest) = plan[k].as_str() {
            ensure!(
                !Path::new(dest).try_exists()?
                    && !Path::new(&format!("{dest}.json")).try_exists()?,
                "capture destination exists"
            );
        }
    }
    plan["binary"] = json!(binary.canonicalize()?);
    philoop_engine::batch::session::run(&plan)
}
