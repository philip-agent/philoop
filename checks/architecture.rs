use crate::capture;
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const MEMBERS: &[(&str, &str)] = &[
    ("philoop", "app"),
    ("philoop-agent", "agent"),
    ("philoop-music", "music"),
    ("philoop-engine", "audio"),
    ("oac-spec", "oac/spec"),
    ("oac-ui", "oac/ui"),
    ("pact-spec", "pact/spec"),
    ("pact-host", "pact/host"),
    ("pact-lang", "pact/lang"),
    ("xtask", "checks"),
];

fn local_edge(owner: &str, name: &str, kind: &str) -> bool {
    match owner {
        "philoop" => matches!(
            name,
            "philoop-agent" | "philoop-music" | "philoop-engine" | "oac-spec" | "oac-ui"
        ),
        "philoop-agent" => matches!(name, "philoop-music" | "philoop-engine"),
        "philoop-music" => name == "philoop-engine",
        "philoop-engine" => matches!(name, "oac-spec" | "pact-spec" | "pact-host" | "pact-lang"),
        "pact-lang" => name == "pact-spec" || (kind == "dev" && name == "pact-host"),
        "pact-host" => name == "pact-spec",
        "pact-spec" | "oac-ui" => name == "oac-spec",
        _ => false,
    }
}

fn gui(name: &str) -> bool {
    matches!(name, "oac-ui" | "iced" | "slint")
        || [
            "eframe", "egui", "rfd", "winit", "glutin", "wayland", "x11", "gtk",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn device(name: &str) -> bool {
    ["cpal", "audio_thread_priority", "alsa"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn check_layer(owner: &str, name: &str) -> Result<()> {
    if !matches!(owner, "philoop" | "oac-ui" | "xtask") {
        ensure!(
            !gui(name),
            "{owner} depends on {name}. Keep GUI dependencies in philoop or oac-ui."
        );
    }
    if matches!(owner, "pact-spec" | "oac-spec") {
        ensure!(
            !["wasmtime", "wasmer", "wasmi", "cranelift", "wasm-encoder"]
                .iter()
                .any(|prefix| name.starts_with(prefix)),
            "{owner} depends on {name}. Keep runtimes and compilers out of specifications."
        );
    }
    Ok(())
}

fn declaration(owner: &str, dep: &Value) -> Result<()> {
    let name = dep["name"].as_str().context("dependency package name")?;
    let kind = dep["kind"].as_str().unwrap_or("normal");
    if !dep["path"].is_null() || MEMBERS.iter().any(|m| m.0 == name) {
        ensure!(
            local_edge(owner, name, kind),
            "{owner} cannot have a {kind} dependency on {name}"
        );
    }
    if owner == "philoop-agent" && kind != "dev" {
        let enables = |feature: &str| {
            dep["features"]
                .as_array()
                .is_some_and(|list| list.iter().any(|f| f == feature))
        };
        let engine_defaults = name == "philoop-engine"
            && (dep["uses_default_features"] == true || enables("default"));
        let devices = matches!(name, "philoop-engine" | "philoop-music") && enables("devices");
        ensure!(
            !device(name) && !engine_defaults && !devices,
            "philoop-agent enables devices through {name} ({kind} dependency)"
        );
    }
    check_layer(owner, name)
}

fn resolved(packages: &[Value], nodes: &[Value]) -> Result<()> {
    let mut names = HashMap::new();
    for pkg in packages {
        names.insert(
            pkg["id"].as_str().context("package id")?,
            pkg["name"].as_str().context("package name")?,
        );
    }
    let mut edges = HashMap::new();
    for node in nodes {
        let id = node["id"].as_str().context("node id")?;
        let mut deps = Vec::new();
        for dep in node["deps"].as_array().context("resolved dependencies")? {
            let kinds = dep["dep_kinds"].as_array().context("dependency kinds")?;
            if kinds.iter().any(|kind| kind["kind"] != "dev") {
                deps.push(dep["pkg"].as_str().context("dependency id")?);
            }
        }
        edges.insert(id, deps);
    }
    for (&root, &owner) in &names {
        if !MEMBERS.iter().any(|m| m.0 == owner) {
            continue;
        }
        let mut seen = HashSet::new();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                check_layer(owner, names.get(id).context("unresolved dependency")?)?;
                stack.extend(edges.get(id).context("missing dependency node")?);
            }
        }
    }
    Ok(())
}

pub fn workspace(metadata: &Value) -> Result<()> {
    let root = Path::new(
        metadata["workspace_root"]
            .as_str()
            .context("workspace root")?,
    );
    let packages = metadata["packages"].as_array().context("packages")?;
    for &(name, dir) in MEMBERS {
        let manifest = root.join(dir).join("Cargo.toml");
        let mut found = packages.iter().filter(|p| p["name"] == name);
        let pkg = found.next().with_context(|| format!("Missing {name}"))?;
        ensure!(
            found.next().is_none()
                && pkg["source"].is_null()
                && pkg["manifest_path"].as_str().map(Path::new) == Some(&manifest),
            "Expected one local {name} at {}",
            manifest.display()
        );
        for key in ["workspace_members", "workspace_default_members"] {
            let ids = metadata[key].as_array().context("workspace members")?;
            ensure!(
                ids.len() == MEMBERS.len() && ids.contains(&pkg["id"]),
                "Unexpected {key} for {name}. Check the root Cargo.toml"
            );
        }
        for dep in pkg["dependencies"].as_array().context("dependencies")? {
            declaration(name, dep)?;
        }
    }
    resolved(
        packages,
        metadata["resolve"]["nodes"]
            .as_array()
            .context("resolved packages")?,
    )
}

fn check_tree(tree: &str) -> Result<()> {
    for name in tree
        .lines()
        .filter_map(|line| line.split_whitespace().next())
    {
        ensure!(
            !gui(name) && !device(name),
            "philoop-agent depends on {name}. Keep GUI and device features in the desktop build."
        );
    }
    Ok(())
}

pub fn headless() -> Result<()> {
    let tree = capture(
        "cargo",
        &[
            "tree",
            "-p",
            "philoop-agent",
            "--locked",
            "-e",
            "normal,build",
            "--prefix",
            "none",
        ],
    )?;
    check_tree(&tree)?;
    println!("Checked the isolated philoop-agent dependency tree");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn headless_checks_package_names_only() {
        check_tree("philoop-agent v1 (/work/egui)\nserde v1\niced-x86 v1").unwrap();
        for name in ["cpal", "egui-winit", "alsa-sys", "wayland-client", "x11rb"] {
            assert!(check_tree(&format!("{name} v1")).is_err());
        }
    }

    #[test]
    fn agent_does_not_request_devices_on_other_targets() {
        let mut dep = json!({"name":"philoop-engine", "target":"cfg(windows)",
            "rename":"engine", "uses_default_features":false, "features":["preserve-order"]});
        declaration("philoop-agent", &dep).unwrap();
        dep["uses_default_features"] = json!(true);
        assert!(declaration("philoop-agent", &dep).is_err());
        dep["name"] = json!("philoop-music");
        declaration("philoop-agent", &dep).unwrap();
        dep["features"] = json!(["devices"]);
        assert!(declaration("philoop-agent", &dep).is_err());
        declaration("philoop", &dep).unwrap();
    }

    #[test]
    fn local_edges_follow_the_layers_including_tests_and_build_scripts() {
        let mut dep = json!({"name":"pact-host","rename":"host","kind":"dev"});
        declaration("pact-lang", &dep).unwrap();
        for kind in [json!(null), json!("build")] {
            dep["kind"] = kind;
            assert!(declaration("pact-lang", &dep).is_err());
        }
        for (owner, name) in [
            ("philoop-music", "philoop-agent"),
            ("philoop-engine", "philoop-music"),
            ("oac-spec", "pact-spec"),
            ("pact-host", "pact-lang"),
            ("pact-spec", "pact-host"),
            ("philoop-agent", "oac-ui"),
            ("oac-ui", "philoop"),
            ("xtask", "philoop"),
        ] {
            let dep = json!({"name":name, "path":"repo/lib", "kind":"dev"});
            assert!(declaration(owner, &dep).is_err(), "{owner} -> {name}");
        }
    }

    #[test]
    fn platform_and_optional_dependencies_use_the_package_name() {
        for (owner, name) in [
            ("philoop-agent", "cpal"),
            ("philoop-music", "egui"),
            ("philoop-engine", "winit"),
            ("pact-spec", "wasmtime"),
            ("oac-spec", "wasm-encoder"),
        ] {
            let dep = json!({"name":name, "rename":"support", "kind":"build",
                "target":"cfg(unix)", "optional":true});
            assert!(declaration(owner, &dep).is_err(), "{owner} -> {name}");
        }
        declaration("oac-ui", &json!({"name":"egui"})).unwrap();
        declaration("pact-host", &json!({"name":"wasmtime"})).unwrap();
        declaration("pact-lang", &json!({"name":"wasm-encoder"})).unwrap();
    }

    #[test]
    fn resolved_edges_follow_build_dependencies_but_not_dev_only_dependencies() {
        let mut packages = [
            json!({"id":"root", "name":"philoop-engine"}),
            json!({"id":"helper", "name":"helper"}),
            json!({"id":"leaf", "name":"cpal"}),
        ];
        let mut nodes = [
            json!({"id":"root", "deps":[{"pkg":"helper", "dep_kinds":[{"kind":null}]}]}),
            json!({"id":"helper", "deps":[{"name":"alias", "pkg":"leaf",
                "dep_kinds":[{"kind":"dev"}, {"kind":"build"}]}]}),
            json!({"id":"leaf", "deps":[]}),
        ];
        resolved(&packages, &nodes).unwrap();
        packages[2]["name"] = json!("egui");
        assert!(resolved(&packages, &nodes).is_err());
        packages[0]["name"] = json!("pact-spec");
        packages[2]["name"] = json!("cranelift-codegen");
        assert!(resolved(&packages, &nodes).is_err());
        nodes[1]["deps"][0]["dep_kinds"] = json!([{"kind":"dev"}]);
        resolved(&packages, &nodes).unwrap();
    }

    #[test]
    fn all_local_packages_are_default_members() {
        let ids: Vec<_> = MEMBERS.iter().map(|m| m.0).collect();
        let packages: Vec<_> = MEMBERS.iter().map(|(name, dir)| json!({
            "id":name, "name":name, "source":null, "dependencies":[], "manifest_path":format!("repo/{dir}/Cargo.toml")
        })).collect();
        let nodes: Vec<_> = ids.iter().map(|id| json!({"id":id,"deps":[]})).collect();
        let mut metadata = json!({"workspace_root":"repo","packages":packages,
            "workspace_members":ids,"workspace_default_members":ids,"resolve":{"nodes":nodes}});
        workspace(&metadata).unwrap();
        metadata["workspace_default_members"][0] = json!("other");
        assert!(workspace(&metadata).is_err());
        metadata["workspace_default_members"] = json!(ids);
        metadata["packages"][0]["manifest_path"] = json!("repo/other/Cargo.toml");
        assert!(workspace(&metadata).is_err());
    }
}
