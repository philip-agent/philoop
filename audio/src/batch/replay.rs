//! Turn a transport report into an ordinary, independently replayable v1 graph.
use super::*;

fn chain(nodes: &Value) -> Result<&[Value]> {
    let nodes = list(nodes);
    ensure!(!nodes.is_empty(), "effects must be a nonempty list");
    for node in nodes {
        ensure!(
            node.is_object() && node.get("inputs").is_none(),
            "expected a monitor effect node without inputs"
        );
        match text(node, "op") {
            "processor" => {}
            "plugin" => {
                let path = Path::new(text(node, "path"));
                ensure!(
                    path.is_absolute()
                        && path
                            .extension()
                            .is_some_and(|v| v.eq_ignore_ascii_case("clap")),
                    "monitor plugins require an absolute .clap file path"
                );
            }
            _ => bail!("monitor effects support only stereo processor stages and CLAP plugins"),
        }
    }
    Ok(nodes)
}

fn pin_effects(mut nodes: Value) -> Result<Value> {
    chain(&nodes)?;
    for node in nodes.as_array_mut().unwrap() {
        if node["op"] == "plugin" {
            let path = text(node, "path");
            let hash = sha(Path::new(path))?;
            ensure!(
                node.get("binary_sha256").is_none_or(|v| v == &hash),
                "plugin binary changed: {path}"
            );
            node["binary_sha256"] = json!(hash);
        }
    }
    Ok(nodes)
}

pub(crate) fn monitor_width(channels: usize, effects: &Value) -> Result<usize> {
    ensure!(
        (1..=256).contains(&channels),
        "expected 1 to 256 monitor channels"
    );
    // CLAP streams preserve their input layout. A Stage broadcasts mono to
    // both lanes and returns stereo for every downstream insert.
    if chain(effects)?.iter().any(|node| node["op"] == "processor") {
        ensure!(
            channels <= 2,
            "processor monitor requires mono or stereo input"
        );
        Ok(2)
    } else {
        Ok(channels)
    }
}

pub(super) fn monitor(config: &Value, source: &Value) -> Result<Value> {
    let wet = monitor_width(num(&config["channels"]), &config["chain"])?;
    ensure!(
        config.get("wet_channels").is_none_or(|n| n == wet),
        "inconsistent monitor output width"
    );
    let mut nodes = json!({"dry":{"op":"sample","files":{"audio":source}}});
    let mut previous = "dry".to_string();
    for (i, spec) in list(&config["chain"]).iter().enumerate() {
        let mut node = spec.clone();
        let name = format!("fx{}", i + 1);
        node["inputs"] = json!({"audio":previous});
        nodes[&name] = node;
        previous = name;
    }
    let project = json!({"format":"philoop.graph/1","rate":config["rate"],"frames":config["frames"],"nodes":nodes,"output":previous});
    project::validate(&project, &[previous])?;
    Ok(project)
}

fn frame(v: &Value) -> Result<u64> {
    v.as_u64().context("expected a nonnegative frame")
}

fn span(pair: &Value, limit: u64) -> Result<(u64, u64)> {
    ensure!(list(pair).len() == 2, "invalid frame interval");
    let (a, b) = (frame(&pair[0])?, frame(&pair[1])?);
    ensure!(a < b && b <= limit, "invalid frame interval");
    Ok((a, b))
}

// A seek indexes the concatenated route. Output time can keep advancing
// after the last segment ends, until a subsequent seek resumes playback.
fn slices(report: &Value) -> Result<Value> {
    let frames = frame(&report["backing_frames"])?;
    ensure!(frames > 0, "expected a session with a backing WAV");
    let played = frame(&report["played_frames"])?;
    for value in [&report["route"], &report["graph"]["seeks"]] {
        ensure!(
            value.is_null() || value.is_array(),
            "invalid route or seek list"
        );
    }
    let mut segments = Vec::new();
    let mut end = 0u64;
    for pair in list(&report["route"]) {
        let (a, b) = span(pair, frames)?;
        end = end.checked_add(b - a).context("route too long")?;
        segments.push((end, b));
    }
    if segments.is_empty() {
        segments.push((frames, frames));
    }
    let (mut cursor, mut position) = (0, 0);
    let mut out = Vec::new();
    let last = json!({"frame":played,"position":0});
    for seek in list(&report["graph"]["seeks"]).iter().chain([&last]) {
        let stop = frame(&seek["frame"])?;
        ensure!((cursor..=played).contains(&stop), "invalid seek order");
        let start = segments.partition_point(|&(end, _)| end <= position);
        for &(end, b) in &segments[start..] {
            if cursor == stop {
                break;
            }
            let length = (end - position).min(stop - cursor);
            out.push([cursor, cursor + length, b - (end - position)]);
            cursor += length;
            position += length;
        }
        cursor = stop;
        position = frame(&seek["position"])?;
    }
    Ok(json!(out))
}

fn performance(report: &Value, source: &Value, backing: &Value) -> Result<Value> {
    let graph = &report["graph"];
    let frames = frame(&report["played_frames"])?;
    ensure!(
        graph["patch"].is_object()
            && frames > 0
            && graph["nonfinite_frames"] == 0
            && report["stream_error"] == false,
        "expected a played, finite Live graph"
    );
    let capture = matches!(text(report, "mode"), "rehearse" | "record");
    ensure!(
        capture == source.is_string()
            && (num(&report["backing_frames"]) > 0) == backing.is_string(),
        "provide exactly the session's source and backing WAV paths"
    );
    let mut nodes = json!({});
    let mut inputs = json!({});
    ensure!(
        report["monitor_gaps"].is_null() || report["monitor_gaps"].is_array(),
        "invalid monitor gap list"
    );
    let gaps = list(&report["monitor_gaps"]);
    if capture {
        let mut missing = 0;
        let mut end = 0;
        for gap in gaps {
            let (a, b) = span(gap, frames)?;
            ensure!(end <= a, "overlapping monitor gaps");
            end = b;
            missing += b - a;
        }
        let consumed = frames - missing;
        ensure!(
            frame(&report["frames"])? >= consumed
                && report["gaps"] == json!([])
                && frame(&report["monitor_underflow_frames"])? == missing
                && report["monitor_overflow_frames"] == 0,
            "cannot reconstruct interrupted monitor input from dry audio"
        );
        let effects = &report["effects"];
        if effects.is_null() {
            nodes["dry"] = json!({"op":"sample","files":{"audio":source}});
            inputs["input"] = json!("dry");
        } else {
            ensure!(
                effects.get("error").is_some_and(Value::is_null)
                    && frame(&effects["processed_frames"])? >= consumed
                    && effects["frames"] == frames,
                "incomplete monitor effects"
            );
            let mut project = monitor(effects, source)?;
            nodes = project["nodes"].take();
            inputs["input"] = project["output"].take();
        }
    }
    if !backing.is_null() {
        nodes["backing"] =
            json!({"op":"sample","files":{"audio":backing},"params":{"slices":slices(report)?}});
        inputs["backing"] = json!("backing");
    }
    nodes["monitor"] = graph["patch"].clone();
    nodes["monitor"]["inputs"] = inputs;
    if !gaps.is_empty() {
        nodes["monitor"]["input_gaps"] = json!(gaps);
    }
    let project = json!({"format":"philoop.graph/1","frames":frames,"rate":report["rate"],"output":"monitor","nodes":nodes});
    project::validate(&project, &["monitor".into()])?;
    Ok(project)
}

pub(super) fn dispatch(r: &Value) -> Result<Value> {
    match text(r, "action") {
        "pin_effects" => pin_effects(r["chain"].clone()),
        "monitor_project" => monitor(&r["config"], &r["source"]),
        "backing_slices" => slices(&r["report"]),
        "performance_project" => performance(&r["report"], &r["source"], &r["backing"]),
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seek_after_silence_uses_concatenated_position() {
        let mut r = json!({"backing_frames":16,"played_frames":12,"route":[[4,6],[7,10]],
            "graph":{"seeks":[{"frame":8,"position":2}]}});
        assert_eq!(
            slices(&r).unwrap(),
            json!([[0, 2, 4], [2, 5, 7], [8, 11, 7]])
        );
        r["graph"]["seeks"][0]["frame"] = json!(13);
        assert!(slices(&r).is_err());
        r["route"][0] = json!([0, 17]);
        r["graph"]["seeks"] = json!([]);
        assert!(slices(&r).is_err());
    }
    #[test]
    fn monitor_processor_expands_mono_but_rejects_unknown_surround_mapping() -> Result<()> {
        let effect = json!([{"op":"processor"}]);
        assert_eq!(monitor_width(1, &effect)?, 2);
        assert_eq!(monitor_width(2, &effect)?, 2);
        assert!(monitor_width(4, &effect).is_err());
        Ok(())
    }
    #[test]
    fn monitor_chain_preserves_width_and_order() {
        let node = json!({"op":"plugin","path":std::env::temp_dir().join("effect.clap")});
        let mut cfg = json!({"rate":48000,"frames":1000,"channels":2,"chain":vec![node;11]});
        let p = monitor(&cfg, &json!("dry.wav")).unwrap();
        assert_eq!(p["nodes"]["fx10"]["inputs"]["audio"], "fx9");
        cfg["channels"] = json!(0);
        assert!(monitor(&cfg, &json!("dry.wav")).is_err());
    }
}
