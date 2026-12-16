use super::*;

fn project_with(node: Value) -> Value {
    json!({"format":"philoop.graph/1", "rate":48000, "frames":73, "output":"fx", "nodes":{
        "dry":{"op":"sample","files":{"audio":"a.wav"}},
        "fx": node
    }})
}

fn validate(p: &Value) -> Result<Vec<String>> {
    project::validate(p, &[text(p, "output").into()])
}

#[test]
fn processor_capabilities_are_checked_without_opening_sources() -> Result<()> {
    let mut p = project_with(json!({"op":"kernel","source":"fx.rs"}));
    for caps in [
        json!({}),
        json!({"channels":1}),
        json!({"block":1}),
        json!({"block":1024,"range":false}),
        json!({"block":32,"checkpoint_every":3,"lookahead":70,"channels":2}),
        json!({"range":true,"event_causal":true,"history":17,"lookahead":0}),
        json!({"range":true,"event_causal":false}),
    ] {
        p["nodes"]["fx"]["capabilities"] = caps;
        assert_eq!(validate(&p)?, ["fx"]);
    }
    for caps in [
        json!({"range":true,"block":1}),
        json!({"range":false,"lookahead":0}),
        json!({"block":32,"history":0}),
        json!({"block":32,"event_causal":true}),
        json!({"event_causal":false}),
        json!({"range":true,"event_causal":1}),
        json!({"checkpoint_every":2}),
        json!({"range":true,"checkpoint_every":1}),
        json!({"block":32,"checkpoint":1}),
        json!({"range":1}),
        json!({"history":1}),
        json!({"range":true,"lookahead":-1}),
        json!({"unknown":7}),
    ] {
        p["nodes"]["fx"]["capabilities"] = caps;
        let err = validate(&p).unwrap_err();
        assert!(format!("{err:#}").contains("fx"), "{p}: {err:#}");
    }
    Ok(())
}

#[test]
fn capability_counts_require_integers_and_positive_sizes() {
    for field in [
        "block",
        "checkpoint_every",
        "history",
        "lookahead",
        "channels",
    ] {
        let mut caps = if field == "history" {
            json!({"range":true})
        } else {
            json!({"block":32})
        };
        for bad in [
            json!(false),
            json!(true),
            json!(-1),
            json!(1.0),
            Value::Null,
            json!("1"),
            json!(0),
        ] {
            if bad == 0 && matches!(field, "history" | "lookahead") {
                continue;
            }
            caps[field] = bad;
            let p =
                project_with(json!({"op":"kernel","source":"processor.rs","capabilities":caps}));
            let err = validate(&p).unwrap_err();
            assert!(format!("{err:#}").contains(field), "{caps}: {err:#}");
        }
    }
}

#[test]
fn deep_chains_are_sorted_and_cycles_rejected() -> Result<()> {
    let names: Vec<_> = (0..2000).map(|i| i.to_string()).collect();
    let mut nodes = json!({"0":{"op":"kernel","source":"source.rs"}});
    for pair in names.windows(2) {
        nodes[&pair[1]] = json!({"op":"mix","inputs":{"prev":pair[0]}});
    }
    let mut p =
        json!({"format":"philoop.graph/1","frames":100,"rate":48000,"nodes":nodes,"output":"1999"});
    assert_eq!(validate(&p)?, names);
    p["nodes"]["0"] = json!({"op":"mix","inputs":{"cycle":"1999"}});
    assert!(validate(&p).unwrap_err().to_string().contains("cycle"));
    Ok(())
}

#[test]
fn unused_branches_are_validated_before_execution() -> Result<()> {
    let mut p = project_with(json!({"op":"kernel","source":"fx.rs","inputs":{"in":"dry"}}));
    p["nodes"]["bus"] = json!({"op":"mix","inputs":{"wet":"fx"}});
    let targets = ["dry".into()];
    assert_eq!(project::validate(&p, &targets)?, ["dry"]);
    for (node, key, invalid) in [
        ("fx", "inputs", json!({"loop":"bus"})),
        ("fx", "inputs", json!({"bad":"missing"})),
        ("fx", "source", json!("../escape.rs")),
        ("fx", "events", json!([{"frame":73}])),
        ("fx", "events", json!([{"frame":true}])),
        ("fx", "cache", json!(1)),
        ("fx", "unexpected", json!(1)),
        (
            "bus",
            "automation",
            json!({"wet":{"mode":"step","points":[[0,0],[0,2]]}}),
        ),
    ] {
        let mut bad = p.clone();
        bad["nodes"][node][key] = invalid;
        assert!(project::validate(&bad, &targets).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn attachment_names_and_paths_are_validated() -> Result<()> {
    let mut p = project_with(json!({"op":"kernel","source":"fx.rs"}));
    p["attachments"] = json!({"notes":"folder/notes.txt"});
    validate(&p)?;
    for bad in [
        Value::Null,
        json!([]),
        json!({"":"notes.txt"}),
        json!({"script":"../file"}),
        json!({"alias":"project.json"}),
        json!({"script":"/absolute"}),
        json!({"script":7}),
    ] {
        p["attachments"] = bad;
        assert!(validate(&p).is_err(), "{p}");
    }
    Ok(())
}

fn patch() -> Value {
    project_with(
        json!({"op":"patch","inputs":{"input":"dry","backing":"dry"},
        "graph":{"nodes":{"in":{"op":"input","channel":0},"ref":{"op":"backing","channel":0},
        "echo":{"op":"delay","input":"in","frames":7,"feedback":0.5}},"outputs":["echo","ref"]}}),
    )
}

#[test]
fn patches_require_known_ports_fields_and_outputs() -> Result<()> {
    let p = patch();
    assert_eq!(validate(&p)?, ["dry", "fx"]);
    for field in [
        "params",
        "files",
        "automation",
        "capabilities",
        "events",
        "graph",
    ] {
        let mut bad = p.clone();
        bad["nodes"]["fx"][field] = json!({});
        assert!(validate(&bad).is_err(), "{bad}");
    }
    let mut extra = p.clone();
    extra["nodes"]["fx"]["graph"]["left"] = json!(1);
    assert!(validate(&extra).is_err());
    let mut bad = p.clone();
    bad["nodes"]["fx"]["inputs"] = json!({"x":"dry"});
    assert!(validate(&bad).is_err());
    for outputs in [json!(["bad"]), json!([]), json!(vec!["echo"; 257])] {
        let mut bad = p.clone();
        bad["nodes"]["fx"]["graph"]["outputs"] = outputs;
        assert!(validate(&bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn patch_edits_follow_the_active_graph_and_cannot_overlap_fades() -> Result<()> {
    let mut p = patch();
    let swap = json!({"op":"replace","frame":4,"fade":8,"graph":{"nodes":{"v":{"op":"control","value":0.25}},"outputs":["v"]}});
    let change = json!({"op":"set","frame":4,"node":"v","value":0.5,"ramp":1});
    let mut next = swap.clone();
    next["frame"] = json!(12);
    p["nodes"]["fx"]["edits"] = json!([swap, change, change, next]);
    validate(&p)?;
    next["frame"] = json!(11);
    let changed = |original: &Value, field: &str, value: Value| {
        let mut edited = original.clone();
        edited[field] = value;
        edited
    };
    let mut wider = swap.clone();
    wider["graph"]["outputs"] = json!(["v", "v", "v"]);
    for edits in [
        Value::Null,
        json!({}),
        json!([change]),
        json!([changed(&change, "node", json!("echo"))]),
        json!([changed(&swap, "fade", json!(-1))]),
        json!([swap, next]),
        json!([swap, changed(&change, "frame", json!(3))]),
        json!([swap, changed(&change, "frame", json!(73))]),
        json!([wider]),
        json!([swap, changed(&change, "ramp", json!(false))]),
        json!([changed(&swap, "op", json!("seek"))]),
        json!([changed(&swap, "bad", json!(0))]),
    ] {
        p["nodes"]["fx"]["edits"] = edits;
        assert!(validate(&p).is_err(), "{p}");
    }
    Ok(())
}
