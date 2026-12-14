//! Source and immutable build result travel together. Opening checks data only.
use crate::{
    arrange::{digest, object},
    score::Score,
};
use airlathe_core::processor::{Event, Kind, Program, Spec, Toolchain};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

fn role(spec: &Spec) -> &'static str {
    match spec.kind {
        Kind::Instrument => "instruments",
        Kind::Effect => "effects",
    }
}
fn spec(request: &Value) -> Result<Spec> {
    let mut s: Spec = serde_json::from_value(request["spec"].clone())?;
    if let Some(deps) = request.get("dependencies") {
        let mut text = String::new();
        for (label, source) in object(deps)?
            .iter()
            .collect::<std::collections::BTreeMap<_, _>>()
        {
            ensure!(
                !label.contains(['/', '\\', ':']),
                "dependency labels cannot be paths"
            );
            text.push_str(
                source
                    .as_str()
                    .context("expected inline dependency source")?,
            );
            text.push('\n');
            ensure!(text.len() <= 262144, "oversized processor dependencies");
        }
        text.push_str(&s.source);
        s.source = text;
    }
    s.validate()?;
    Ok(s)
}
pub fn source_digest(r: &Value) -> Result<Value> {
    Ok(json!({"digest":spec(r)?.digest()}))
}
/// JavaScript serializes e.g. a 440.0 Hz default as 440. Restore the
/// wire representation of *typed* integral controls at candidate ingress.
/// Leave every other number (including v1 graph data) and hash untouched.
pub fn normalize_candidate(candidate: &mut Value) -> Result<()> {
    let spec = candidate
        .pointer_mut("/node/spec")
        .context("missing candidate spec")?;
    let typed = serde_json::to_value(serde_json::from_value::<Spec>(spec.clone())?)?;
    for (i, c) in spec["controls"]
        .as_array_mut()
        .context("controls")?
        .iter_mut()
        .enumerate()
    {
        for key in ["min", "max", "default"] {
            if let Some(integer) = c[key].as_i64() {
                let canonical = &typed["controls"][i][key];
                if integer.unsigned_abs() < 1 << 53 && canonical.as_f64() == Some(integer as f64) {
                    c[key] = canonical.clone();
                }
            }
        }
    }
    Ok(())
}
fn identity(node: &Value) -> Result<String> {
    let mut declaration = json!({"spec":node["spec"],"artifact":node["artifact"]});
    if !object(&node["dependencies"])?.is_empty() {
        declaration["dependencies"] = node["dependencies"].clone();
    }
    digest(&declaration)
}
pub fn build(v: &Value, r: &Value) -> Result<Value> {
    let s = spec(r)?;
    let kind = role(&s);
    ensure!(
        r.get("kind").is_none_or(|k| k == kind),
        "processor role mismatch"
    );
    let id = r["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("processor id")?;
    let auth = r["authorized_digest"]
        .as_str()
        .context("explicit source digest authorization required")?;
    ensure!(auth == s.digest(), "source digest mismatch");
    // Catch common accidental host dependencies before launching a compiler.
    // This is a diagnostic only. Compilers run with the caller's authority.
    let compact: String = s.source.chars().filter(|c| !c.is_whitespace()).collect();
    ensure!(
        ![
            "#include",
            "#embed",
            "#import",
            "include_bytes!",
            "include_str!",
            "include!",
            "import(",
            "library(",
            "component("
        ]
        .iter()
        .any(|op| compact.contains(op)),
        "use inline dependencies instead of host file imports"
    );
    let program = Toolchain::discover().compile(&s, auth)?;
    let mut original = s.clone();
    original.source = r["spec"]["source"].as_str().context("source")?.into();
    let mut node = json!({"op":"processor","spec":original,"channels":{"inputs":if s.kind==Kind::Effect {2}else{0},"outputs":2},"dependencies":r.get("dependencies").unwrap_or(&json!({})),"artifact":program.archive()?,
        "params":r.get("params").unwrap_or(&json!({})),
        "voices":r.get("voices").unwrap_or(&json!(1)),"release":r.get("release").unwrap_or(&json!(0))});
    node["identity"] = json!(identity(&node)?);
    verify(&node, kind)?;
    Ok(
        json!({"candidate":{"expected":v["token"],"base":v["digest"],"kind":kind,"id":id,"node":node}}),
    )
}
pub fn verify(n: &Value, kind: &str) -> Result<()> {
    ensure!(
        object(n)?.len() == 9
            && n["identity"] == identity(n)?
            && n["channels"] == json!({"inputs":if kind=="effects"{2}else{0},"outputs":2}),
        "invalid processor identity"
    );
    let s = spec(n)?;
    ensure!(kind == role(&s), "processor role mismatch");
    Program::verify_archive(&s, &n["artifact"])?;
    let voices = n["voices"].as_u64().context("voice count")?;
    let release = n["release"].as_u64().context("release frames")?;
    ensure!(
        (1..=16).contains(&voices) && (s.kind == Kind::Instrument || (voices == 1 && release == 0)),
        "invalid polyphony or release"
    );
    initial(n, &s)?;
    Ok(())
}
fn initial(node: &Value, s: &Spec) -> Result<Vec<Event>> {
    let mut events = vec![];
    for (name, v) in object(&node["params"])? {
        let i = s
            .controls
            .iter()
            .position(|c| &c.name == name)
            .with_context(|| format!("unknown control {name}"))?;
        events.push(Event {
            frame: 0,
            index: i as u32,
            value: v.as_f64().context("numeric control")? as f32,
        });
    }
    s.validate_events(&events)?;
    Ok(events)
}
pub fn restore(node: &Value) -> Result<Program> {
    Program::restore(&spec(node)?, &node["artifact"])
}
/// Allocate bounded independent state in onset / literal ID order. Never steal
/// a sounding note. Release reserves the voice after gate-off for its tail.
pub fn schedules(score: &Score, kind: &str, id: &str) -> Result<Vec<Vec<Event>>> {
    let node = &score.raw[kind][id];
    // Source and artifact were verified on the cold path. Parameter or
    // note changes do not restore, compile or inspect the artifact.
    let s: Spec = serde_json::from_value(node["spec"].clone())?;
    let count = node["voices"]
        .as_u64()
        .filter(|v| (1..=16).contains(v))
        .context("voices")? as usize;
    let mut lanes = vec![initial(node, &s)?; count];
    if s.kind == Kind::Effect {
        return Ok(lanes);
    }
    // Every lane, including one whose last note was deleted, starts closed.
    // An explicit gate parameter on a free-running source remains in charge.
    if node["params"].get("gate").is_none() {
        if let Some(index) = s
            .controls
            .iter()
            .position(|c| c.name == "gate" && c.default != 0.)
        {
            for events in &mut lanes {
                events.push(Event {
                    frame: 0,
                    index: index as u32,
                    value: 0.,
                });
            }
        }
    }
    let mut notes = vec![];
    for key in score
        .scheduled_notes
        .get(id)
        .context("missing note index")?
    {
        let n = &score.raw["notes"][key];
        if n["instrument"] == id {
            let [a, b] = score.span(&n["span"])?;
            notes.push((a, key, b, n));
        }
    }
    notes.sort_by_key(|(a, k, _, _)| (*a, *k));
    let mut free = vec![0; count];
    let release = node["release"].as_u64().context("release")?;
    for (a, key, b, n) in notes {
        let lane = free
            .iter()
            .position(|&f| f <= a)
            .with_context(|| format!("instrument {id}: polyphony exceeded at note {key}"))?;
        free[lane] = b.saturating_add(release);
        let events = &mut lanes[lane];
        let pitch = n["pitch"].as_f64().context("pitch")?;
        let velocity = n["velocity"].as_f64().context("velocity")?;
        let level = node["params"]["level"].as_f64().unwrap_or(1.);
        ensure!(
            node["params"].get("freq").is_none() && node["params"].get("gate").is_none(),
            "freq and gate are driven by notes"
        );
        let control = |name: &str| {
            s.controls
                .iter()
                .position(|c| c.name == name)
                .map(|i| i as u32)
                .with_context(|| format!("instrument {id} needs {name} control for notes"))
        };
        let gate = control("gate")?;
        events.push(Event {
            frame: a,
            index: control("freq")?,
            value: (440. * 2f64.powf((pitch - 69.) / 12.)) as f32,
        });
        events.push(Event {
            frame: a,
            index: control("level")?,
            value: (level * velocity / 127.) as f32,
        });
        events.push(Event {
            frame: a,
            index: gate,
            value: 1.,
        });
        if b < score.frames {
            events.push(Event {
                frame: b,
                index: gate,
                value: 0.,
            });
        }
    }
    for events in &lanes {
        s.validate_events(events)?;
    }
    Ok(lanes)
}
