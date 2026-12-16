//! Device-free operations share the same JSON protocol as workspaces.
use crate::{alignment::*, listening::*, midi::*, takes::*};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;
pub(crate) fn batch(request: Value) -> Result<Value> {
    philoop_engine::batch::run(request, &mut |_| bail!("unexpected foreign processor"))
}
pub(crate) fn tool(op: &str, path: &Path, r: &Value) -> Result<Value> {
    let string = |k: &str| r[k].as_str().with_context(|| format!("expected {k}"));
    let integer = |k: &str| r[k].as_u64().with_context(|| format!("expected {k}"));
    let list = |k: &str| r[k].as_array().with_context(|| format!("expected {k}"));
    let rate = || -> Result<u32> { Ok(integer("rate")?.try_into()?) };
    let prefix = || r.get("prefix").map_or(Ok("note"), |_| string("prefix"));
    match op {
        "calibrate" => calibrate(
            &serde_json::from_value::<Vec<f64>>(r["reference"].clone())?,
            &serde_json::from_value::<Vec<f64>>(r["recorded"].clone())?,
            &serde_json::from_value::<Vec<_>>(r["windows"].clone())?,
            integer("max_lag")?.try_into()?,
        ),
        "passes" => Ok(json!(passes(
            &r["report"],
            string("take")?,
            serde_json::from_value(r["region"].clone())?,
            r.get("alignment")
        )?)),
        "punch" => punch(
            &r["report"],
            string("take")?,
            serde_json::from_value(r["region"].clone())?,
            r.get("visit")
                .map_or(Ok(0), |_| integer("visit"))?
                .try_into()?,
            r.get("alignment"),
        ),
        "import_notes" => import_notes(list("events")?, string("instrument")?, prefix()?),
        "read_midi" => Ok(Value::Array(read_midi(path, rate()?)?)),
        "import_midi" if r.get("track").is_some() => import_midi_track(
            path,
            rate()?,
            integer("track")?.try_into()?,
            string("instrument")?,
            prefix()?,
        ),
        "import_midi" => import_midi(path, rate()?, string("instrument")?, prefix()?),
        "export_midi" => export_midi(path, rate()?, list("events")?),
        "note_events" => Ok(json!(note_events(
            &r["score"],
            rate()?,
            integer("frames")?,
            string("instrument")?
        )?)),
        "capture" => capture(path, &r["plan"]),
        "performance_project" | "monitor_project" | "backing_slices" => batch(
            json!({"action":op,"report":r["report"],"source":r["source"],"backing":r["backing"]}),
        ),
        "compare_phrases" => compare_phrases(
            list("clips")?,
            r.get("target").map(|_| string("target")).transpose()?,
            r.get("match")
                .map_or(Ok(false), |v| v.as_bool().context("expected bool"))?,
        ),
        "analyze" => analyze(&r["audio"], integer("rate")?),
        "analyze_wav" => philoop_engine::batch::media::analyze(path),
        "compare_wav" => philoop_engine::batch::media::compare(path, Path::new(string("right")?)),
        _ => bail!("unknown tool"),
    }
}
