//! Validate and schedule the delayed networks hosted by Rust kernel processors.
use super::*;

type Node = (String, usize, Vec<(String, String, Value)>);

// Larger-than-addressable delays never reach the start of any input array.
// A positive block that large simply means one block for the whole signal.
fn duration(v: &Value) -> Option<usize> {
    if let Some(i) = v.as_u64() {
        return Some(i.try_into().unwrap_or(usize::MAX));
    }
    match v {
        Value::Number(n) if n.as_str().bytes().all(|b| b.is_ascii_digit()) => Some(usize::MAX),
        _ => None,
    }
}

/// All zero-delay predecessors have to run in this slice. A delayed edge
/// imposes no order because the shortest delay bounds the length of a slice.
pub(super) fn plan(req: &Value) -> Result<Value> {
    let frames = num(&req["frames"]);
    let mut block = duration(&req["block"]).unwrap_or(0);
    ensure!(
        frames > 0 && block > 0,
        "frames and block must be positive integers"
    );
    let nodes: Vec<Node> =
        serde_json::from_value(req["nodes"].clone()).context("invalid network node")?;
    let n = nodes.len();
    ensure!(n > 0, "expected a nonempty mapping of nodes");
    let mut index = BTreeMap::new();
    for (i, (name, channels, _)) in nodes.iter().enumerate() {
        ensure!(
            !name.is_empty() && *channels > 0 && index.insert(name, i).is_none(),
            "invalid network node {name:?}"
        );
    }

    // v1 callbacks observe the insertion order of each ready group. A source
    // first mentioned by an immediate port enters before later declarations.
    // Delayed ports never cause an early insertion.
    let mut inserted = vec![false; n];
    let mut first_seen = Vec::with_capacity(n);
    let mut insert = |i: usize| {
        if !std::mem::replace(&mut inserted[i], true) {
            first_seen.push(i);
        }
    };
    let mut successors = vec![Vec::new(); n];
    let mut pending = vec![0usize; n];
    for (i, (name, _, inputs)) in nodes.iter().enumerate() {
        insert(i);
        for (port, source, delay) in inputs {
            let (Some(&src), Some(d)) = (index.get(source), duration(delay)) else {
                bail!("{name}: invalid input {port:?} from {source:?} at delay {delay}");
            };
            ensure!(!port.is_empty(), "{name}: invalid input {port:?}");
            if d == 0 {
                insert(src);
                successors[src].push(i);
                pending[i] += 1;
            } else {
                block = block.min(d);
            }
        }
    }
    let mut order: Vec<usize> = first_seen
        .into_iter()
        .filter(|&i| pending[i] == 0)
        .collect();
    let mut cursor = 0;
    while let Some(&i) = order.get(cursor) {
        cursor += 1;
        for &next in &successors[i] {
            pending[next] -= 1;
            if pending[next] == 0 {
                order.push(next);
            }
        }
    }
    if order.len() != n {
        // Follow unresolved predecessor edges until one repeats. Reverse
        // that loop so the diagnostic lists the actual signal direction.
        let mut path = Vec::new();
        let mut positions = vec![None; n];
        let mut i = pending.iter().position(|&p| p > 0).unwrap();
        loop {
            if let Some(at) = positions[i] {
                path.push(&nodes[i].0);
                let cycle = &mut path[at..];
                cycle.reverse();
                bail!("zero-delay cycle {cycle:?}, add a positive delay");
            }
            positions[i] = Some(path.len());
            path.push(&nodes[i].0);
            i = nodes[i]
                .2
                .iter()
                .find_map(|(_, source, d)| {
                    let source = index[source];
                    (pending[source] > 0 && d == 0).then_some(source)
                })
                .unwrap();
        }
    }
    let order: Vec<_> = order.into_iter().map(|i| &nodes[i].0).collect();
    Ok(json!({"order":order,"block":block}))
}

/// Execute a delay network using the same layout as network_plan. Each
/// callback receives planar f64 channels and returns exactly one block.
pub type Channels = Vec<Vec<f64>>;
pub type Ports = BTreeMap<String, Channels>;
pub fn run(
    req: &Value,
    mut process: impl FnMut(&str, std::ops::Range<usize>, &Ports) -> Result<Channels>,
) -> Result<Ports> {
    let schedule = plan(req)?;
    let frames = num(&req["frames"]);
    let nodes: Vec<Node> = serde_json::from_value(req["nodes"].clone())?;
    let mut audio = Ports::new();
    let mut edges = BTreeMap::new();
    for (name, width, inputs) in nodes {
        audio.insert(name.clone(), vec![vec![0.; frames]; width]);
        edges.insert(name, inputs);
    }
    for a in (0..frames).step_by(num(&schedule["block"])) {
        let b = frames.min(a.saturating_add(num(&schedule["block"])));
        for key in list(&schedule["order"]) {
            let id = key.as_str().unwrap();
            let mut ports = Ports::new();
            for (port, src, delay) in &edges[id] {
                let d = duration(delay).unwrap();
                let input = audio[src]
                    .iter()
                    .map(|row| {
                        (a..b)
                            .map(|i| if i >= d { row[i - d] } else { 0. })
                            .collect()
                    })
                    .collect();
                ensure!(
                    ports.insert(port.clone(), input).is_none(),
                    "duplicate port {port}"
                );
            }
            let block = process(id, a..b, &ports)?;
            let dest = audio.get_mut(id).unwrap();
            ensure!(block.len() == dest.len(), "{id}: invalid block width");
            for (row, data) in dest.iter_mut().zip(block) {
                ensure!(
                    data.len() == b - a && data.iter().all(|x| x.is_finite()),
                    "{id}: invalid samples"
                );
                row[a..b].copy_from_slice(&data);
            }
        }
    }
    Ok(audio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_mentions_and_duplicate_ports_preserve_ready_order() -> Result<()> {
        let req = json!({"frames":35,"block":16,"nodes":[
            ["mix",1,[["back","b",9],["one","z",0],["two","z",0],["three","x",0]]],
            ["a",1,[]],["y",1,[["tap","z",0]]],["b",1,[]],["x",1,[]],["z",1,[]]
        ]});
        assert_eq!(
            plan(&req)?,
            json!({"order":["z","x","a","b","y","mix"],"block":9})
        );
        Ok(())
    }

    #[test]
    fn cycles_require_delay_and_shortest_delay_controls_block() -> Result<()> {
        let mut req = json!({"frames":64,"block":512,"nodes":[
            ["downstream",1,[["in","a",0]]],
            ["a",1,[["in","b",0],["older","a",14]]],
            ["b",1,[["in","a",0]]]
        ]});
        let message = plan(&req).unwrap_err().to_string();
        assert!(message.contains("zero-delay cycle") && !message.contains("downstream"));
        req["nodes"][1][2][0][2] = json!(7);
        assert_eq!(
            plan(&req)?,
            json!({"order":["a","downstream","b"],"block":7})
        );
        req["block"] = json!(3);
        assert_eq!(plan(&req)?["block"], 3);
        for invalid in [json!(-1), json!(false), json!(0.5), Value::Null] {
            req["nodes"][1][2][0][2] = invalid;
            assert!(plan(&req).is_err());
        }
        req["nodes"][1][2][0] = json!(["in", "missing", 11]);
        assert!(plan(&req).is_err());
        Ok(())
    }
}
