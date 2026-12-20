//! Source and immutable build result travel together. Opening checks data only.
use crate::{
    arrange::{digest, object},
    mixer::PanLaw,
    score::Score,
};
use anyhow::{ensure, Context, Result};
use philoop_engine::processor::{Event, Kind, Language, Program, Spec, Toolchain};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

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
    normalize_spec(spec)
}
fn normalize_spec(spec: &mut Value) -> Result<()> {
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

// Only editable input passes here. A sealed revision is always verified
// against its original representation. Never repair a hash or a signature.
pub fn normalize_score(score: &mut Value) -> Result<()> {
    for kind in ["instruments", "effects"] {
        if let Some(rows) = score.get_mut(kind).and_then(Value::as_object_mut) {
            for node in rows.values_mut().filter(|n| n["op"] == "processor") {
                if node["identity"] != identity(node)? {
                    normalize_spec(&mut node["spec"])?;
                    verify(node, kind)?;
                }
            }
        }
    }
    Ok(())
}

/// Recover typed floating-point fields lost to a JSON number-only client
/// before arrange verifies the existing score/ node signature.
pub fn editable_graph(input: &Value) -> Result<Value> {
    let mut graph = input.clone();
    ensure!(
        graph["metadata"].get("philoop").is_none(),
        "open the sealed revision first"
    );
    if let Some(rows) = graph.get_mut("nodes").and_then(Value::as_object_mut) {
        for node in rows.values_mut().filter(|n| n["op"] == "processor") {
            if node["identity"] != identity(node)? {
                normalize_spec(&mut node["spec"])?;
                ensure!(
                    node["identity"] == identity(node)?,
                    "invalid processor identity"
                );
            }
            for lane in node["schedules"]
                .as_array_mut()
                .context("processor schedules")?
            {
                for event in lane.as_array_mut().context("processor schedule")? {
                    if let Some(n) = event["value"].as_i64() {
                        if n.unsigned_abs() < 1 << 53 && n as f32 as f64 == n as f64 {
                            event["value"] = json!(n as f32);
                        }
                    }
                }
            }
        }
    }
    Ok(graph)
}
fn identity(node: &Value) -> Result<String> {
    let mut declaration = json!({"spec":node["spec"],"artifact":node["artifact"]});
    if !object(&node["dependencies"])?.is_empty() {
        declaration["dependencies"] = node["dependencies"].clone();
    }
    digest(&declaration)
}
fn location<'a>(r: &'a Value, kind: &str) -> Result<&'a str> {
    ensure!(
        matches!(kind, "instruments" | "effects") && r.get("kind").is_none_or(|k| k == kind),
        "processor role mismatch"
    );
    r["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("processor id")
}

pub fn previous(v: &Value, r: &Value, kind: &str, id: &str) -> Result<()> {
    if let Some(identity) = r.get("previous") {
        let found = v["score"][kind].get(id);
        ensure!(
            match found {
                None => identity.is_null(),
                Some(n) =>
                    n["op"] == "processor" && identity.is_string() && n["identity"] == *identity,
            },
            "{kind}/{id}: source changed or ID already occupied"
        );
    }
    Ok(())
}

/// Read a verified declaration without exposing executable bytes as source or
/// invoking either initialization or a toolchain. The view may be a history preview.
pub fn source(v: &Value, r: &Value, root: &std::path::Path) -> Result<Value> {
    let kind = r["kind"].as_str().context("processor kind")?;
    let id = location(r, kind)?;
    let node = v["score"][kind]
        .get(id)
        .with_context(|| format!("unknown {kind}/{id}"))?;
    if node["op"] == "native" {
        use std::io::Read;
        let name = node["source"].as_str().context("native source")?;
        let hash = v["files"][name]
            .as_str()
            .context("missing native source pin")?;
        ensure!(
            r.get("previous").is_none_or(|value| value == hash),
            "{kind}/{id}: native source changed"
        );
        // read_base verified the pins. Verify the actual bytes returned to
        // the reviewer as well, in case a file changed after that check.
        let path = root.join(name).canonicalize()?;
        ensure!(
            path.starts_with(root) && path.is_file(),
            "invalid native source path"
        );
        let mut bytes = Vec::new();
        const LIMIT: u64 = 4 * 1024 * 1024;
        std::fs::File::open(path)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= LIMIT as usize, "native source exceeds 4 MiB");
        ensure!(
            format!("{:x}", Sha256::digest(&bytes)) == hash,
            "native source changed"
        );
        let builtin = (crate::starter::DIGEST.as_str() == hash)
            .then(|| json!({"name":"starter","version":crate::starter::VERSION}));
        return Ok(json!({
            "kind":kind,"id":id,"token":v["token"],"digest":v["digest"],
            "offset":v.get("offset").unwrap_or(&json!(0)),
            "op":"native","source":name,"source_digest":hash,"text":String::from_utf8(bytes)?,
            "params":node["params"],"builtin":builtin
        }));
    }
    ensure!(
        node["op"] == "processor",
        "{kind}/{id} has no source processor"
    );
    previous(v, r, kind, id)?;
    let mut hashes = json!({});
    for (name, text) in object(&node["dependencies"])? {
        hashes[name] = json!(format!(
            "{:x}",
            Sha256::digest(text.as_str().context("dependency text")?.as_bytes())
        ));
    }
    let mut result = json!({
        "kind":kind,"id":id,"token":v["token"],"digest":v["digest"],
        "offset":v.get("offset").unwrap_or(&json!(0)),
        "source_digest":spec(node)?.digest(),"artifact_digest":node["artifact"]["digest"],
        "recipe":node["artifact"]["recipe"],"dependency_hashes":hashes
    });
    for field in [
        "identity",
        "spec",
        "dependencies",
        "voices",
        "release",
        "params",
        "channels",
    ] {
        result[field] = node[field].clone();
    }
    Ok(result)
}

/// A portable, non-executable review request. The digest covers the base,
/// literal source unit boundaries, target ID, polyphony and parameter values.
pub fn draft(v: &Value, r: &Value) -> Result<Value> {
    let s = spec(r)?;
    let kind = role(&s);
    let id = location(r, kind)?;
    previous(v, r, kind, id)?;
    let mut draft = json!({"version":1,"kind":kind,"id":id,"expected":v["token"],"base":v["digest"],
        "spec":r["spec"],"dependencies":r.get("dependencies").unwrap_or(&json!({})),
        "voices":r.get("voices").unwrap_or(&json!(1)),"release":r.get("release").unwrap_or(&json!(0)),
        "params":r.get("params").unwrap_or(&json!({}))});
    normalize_spec(&mut draft["spec"])?;
    if let Some(old) = v["score"][kind].get(id) {
        if old["op"] == "processor" {
            draft["previous"] = old["identity"].clone();
        }
    } else {
        draft["previous"] = Value::Null;
    }
    validate_settings(&draft, &s)?;
    Ok(json!({"draft_digest":digest(&draft)?,"source_digest":s.digest(),"draft":draft}))
}

pub fn build(v: &Value, request: &Value) -> Result<Value> {
    let mut normalized;
    let r = if let Some(d) = request.get("draft") {
        ensure!(
            object(request)?.keys().all(|k| matches!(
                k.as_str(),
                "op" | "expected" | "draft" | "draft_digest" | "authorized_digest"
            )),
            "cannot override fields of a reviewed draft"
        );
        ensure!(
            d["expected"] == v["token"] && d["base"] == v["digest"],
            "stale source draft"
        );
        normalized = d.clone();
        normalize_spec(normalized.get_mut("spec").context("missing draft spec")?)?;
        let d = &normalized;
        ensure!(
            request["draft_digest"] == digest(d)? && draft(v, d)?["draft"] == *d,
            "source draft changed; review again"
        );
        d
    } else {
        request
    };
    let s = spec(r)?;
    let kind = role(&s);
    let id = location(r, kind)?;
    previous(v, r, kind, id)?;
    let auth = request["authorized_digest"]
        .as_str()
        .context("explicit source digest authorization required")?;
    ensure!(auth == s.digest(), "source digest mismatch");
    // Catch common accidental host dependencies before launching a compiler.
    // This is a diagnostic only. Compilers run with the caller's authority.
    let compact: String = s.source.chars().filter(|c| !c.is_whitespace()).collect();
    ensure!(
        s.language == Language::Python
            || ![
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
    let program = Toolchain::discover().compile(&s, auth).map_err(|e| {
        anyhow::anyhow!("{kind}/{id} {} build failed: {e:#}", r["spec"]["language"])
    })?;
    let mut original = s.clone();
    original.source = r["spec"]["source"].as_str().context("source")?.into();
    let mut node = json!({"op":"processor","spec":original,"channels":{"inputs":if s.kind==Kind::Effect {2}else{0},"outputs":2},"dependencies":r.get("dependencies").unwrap_or(&json!({})),"artifact":program.archive()?,
        "params":r.get("params").unwrap_or(&json!({})),
        "voices":r.get("voices").unwrap_or(&json!(1)),"release":r.get("release").unwrap_or(&json!(0))});
    node["identity"] = json!(identity(&node)?);
    verify(&node, kind)?;
    let mut candidate =
        json!({"expected":v["token"],"base":v["digest"],"kind":kind,"id":id,"node":node});
    if let Some(old) = r.get("previous") {
        candidate["previous"] = old.clone();
    }
    Ok(json!({"candidate":candidate}))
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
    validate_settings(n, &s)
}
fn validate_settings(n: &Value, s: &Spec) -> Result<()> {
    let voices = n["voices"].as_u64().context("voice count")?;
    let release = n["release"].as_u64().context("release frames")?;
    ensure!(
        (1..=16).contains(&voices) && (s.kind == Kind::Instrument || (voices == 1 && release == 0)),
        "invalid polyphony or release"
    );
    initial(n, s)?;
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
pub(crate) struct Voices {
    pub events: Vec<Vec<Event>>,
    /// Each lane's left and right gains from the onsets of its panned notes.
    pub balance: Vec<Vec<(u64, [f32; 2])>>,
}
/// A note's left and right gains under the project's pan law, as stock
/// voices and Samplers take them. Triangular keeps the f32 arithmetic
/// compiled voices have always used.
fn note_sides(score: &Score, note: &Value) -> [f32; 2] {
    match score.pan_law {
        PanLaw::Triangular => {
            let pan = note["pan"].as_f64().unwrap_or_default() as f32;
            [1. - pan.max(0.), 1. + pan.min(0.)]
        }
        PanLaw::Circular => score.pan_balance(note),
    }
}
/// Allocate bounded independent state in onset / literal ID order. Never steal
/// a sounding note. Release reserves the voice after gate-off for its tail.
/// A note that ends at `bound` keeps its gate open to the end of the
/// render. Prepared audio passes the horizon, so every gate closes.
pub(crate) fn schedules(score: &Score, kind: &str, id: &str, bound: u64) -> Result<Voices> {
    let node = &score.raw[kind][id];
    // Source and artifact were verified on the cold path. Parameter or
    // note changes do not restore, compile or inspect the artifact.
    let s: Spec = serde_json::from_value(node["spec"].clone())?;
    let count = node["voices"]
        .as_u64()
        .filter(|v| (1..=16).contains(v))
        .context("voices")? as usize;
    let mut lanes = vec![initial(node, &s)?; count];
    let mut balance = vec![Vec::<(u64, [f32; 2])>::new(); count];
    if s.kind == Kind::Effect {
        return Ok(Voices {
            events: lanes,
            balance,
        });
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
        // Use the very same lane allocation as pitch and gate. Keep the
        // last balance through release, until the next onset on that lane.
        let sides = note_sides(score, n);
        if balance[lane].last().map_or([1.; 2], |p| p.1) != sides {
            balance[lane].push((a, sides));
        }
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
        if b < bound {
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
    Ok(Voices {
        events: lanes,
        balance,
    })
}

/// Expand polyphony into independent Philoop stages with the original
/// approved sources, compiled images and schedules. No compilation or DSP.
pub(crate) fn stages(
    project: &Value,
    registry: &crate::Registry,
    request: &Value,
) -> Result<Value> {
    // Philoop validates every node. Keep alternatives in the verified
    // revision, then lower only the requested outputs of the playback copy.
    let mut roots = if request.get("targets").is_some() {
        crate::arrange::names(request, "targets")?.collect::<Vec<_>>()
    } else {
        vec![project["output"].as_str().context("output")?]
    };
    let first = *roots.first().context("expected at least one target")?;
    let mut reachable = std::collections::BTreeSet::new();
    let nodes = object(&project["nodes"])?;
    while let Some(name) = roots.pop() {
        if reachable.insert(name) {
            let node = nodes
                .get(name)
                .with_context(|| format!("unknown target {name}"))?;
            roots.extend(philoop_engine::batch::project::parents(node));
        }
    }
    let mut result = project.clone();
    result["nodes"]
        .as_object_mut()
        .unwrap()
        .retain(|id, _| reachable.contains(id.as_str()));
    if !reachable.contains(project["output"].as_str().context("output")?) {
        result["output"] = json!(first);
    }
    for name in reachable {
        let node = &nodes[name];
        ensure!(
            !matches!(node["op"].as_str(), Some("native" | "stock")),
            "{name} requires the native session"
        );
        if node["op"] != "processor" {
            continue;
        }
        registry.check(node)?;
        let source = spec(node)?;
        let lanes = node["schedules"].as_array().context("missing schedules")?;
        ensure!(!lanes.is_empty(), "empty schedules");
        let mut inputs = json!({});
        for (i, events) in lanes.iter().enumerate() {
            let mut stage = json!({"op":"processor","stage":{"spec":source,"artifact":node["artifact"],"events":events}});
            if let Some(ports) = node.get("inputs") {
                stage["inputs"] = ports.clone();
            }
            if let Some(points) = node["voice_balance"]
                .get(i)
                .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
            {
                let points: Vec<(u64, [f32; 2])> = serde_json::from_value(points.clone())?;
                let curve = |side: usize| {
                    points
                        .iter()
                        .map(|(frame, sides)| json!({"frame":frame,"value":sides[side]}))
                        .collect::<Vec<_>>()
                };
                let dry = format!("score/dry/{i}/{name}");
                ensure!(result["nodes"].get(&dry).is_none(), "duplicate dry voice");
                result["nodes"][&dry] = stage;
                stage = json!({"op":"patch","inputs":{"input":dry},"graph":{"nodes":{
                    "L":{"op":"input","channel":0},"R":{"op":"input","channel":1},
                    "l":{"op":"control","value":1,"events":curve(0)},"r":{"op":"control","value":1,"events":curve(1)},
                    "left":{"op":"mul","a":"L","b":"l"},"right":{"op":"mul","a":"R","b":"r"}
                },"outputs":["left","right"]}});
            }
            if lanes.len() == 1 {
                result["nodes"][name] = stage;
            } else {
                let id = format!("score/voice/{i}/{name}");
                ensure!(result["nodes"].get(&id).is_none(), "duplicate voice ID");
                result["nodes"][&id] = stage;
                inputs[format!("lane{i:03}")] = json!(id);
            }
        }
        if lanes.len() > 1 {
            result["nodes"][name] = json!({"op":"mix","inputs":inputs});
        }
    }
    // An independent playback graph is not itself an editable revision.
    if let Some(meta) = result["metadata"].as_object_mut() {
        meta.remove("arrangement");
    }
    Ok(result)
}
