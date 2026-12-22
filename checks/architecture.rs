use crate::capture;
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::path::Path;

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

pub fn workspace(metadata: &Value) -> Result<()> {
    let root = Path::new(
        metadata["workspace_root"]
            .as_str()
            .context("workspace root")?,
    );
    let packages = metadata["packages"].as_array().context("packages")?;
    for key in ["workspace_members", "workspace_default_members"] {
        let ids = metadata[key].as_array().context("workspace members")?;
        ensure!(
            ids.len() == MEMBERS.len(),
            "Unexpected {key}. Check the root Cargo.toml"
        );
        for &(name, dir) in MEMBERS {
            let manifest = root.join(dir).join("Cargo.toml");
            let mut found = packages.iter().filter(|p| p["name"] == name);
            let pkg = found.next().with_context(|| format!("Missing {name}"))?;
            ensure!(
                found.next().is_none()
                    && pkg["source"].is_null()
                    && pkg["manifest_path"].as_str().map(Path::new) == Some(&manifest)
                    && ids.contains(&pkg["id"]),
                "Expected one local {name} at {} in {key}",
                manifest.display()
            );
        }
    }
    Ok(())
}

fn check_tree(tree: &str) -> Result<()> {
    for name in tree
        .lines()
        .filter_map(|line| line.split_whitespace().next())
    {
        ensure!(
            ![
                "eframe",
                "egui",
                "rfd",
                "cpal",
                "audio_thread_priority",
                "alsa",
                "wayland",
                "x11"
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix)),
            "philoop-agent depends on {name}. Keep GUI and device features in the desktop build."
        );
    }
    Ok(())
}

pub fn headless() -> Result<()> {
    // Resolving the whole workspace enables the desktop's audio-device features.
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
        check_tree("philoop-agent v1 (/work/egui)\nserde v1").unwrap();
        for name in ["cpal", "egui-winit", "alsa-sys", "wayland-client", "x11rb"] {
            assert!(check_tree(&format!("{name} v1")).is_err());
        }
    }

    #[test]
    fn all_local_packages_are_default_members() {
        let ids: Vec<_> = MEMBERS.iter().map(|m| m.0).collect();
        let packages: Vec<_> = MEMBERS.iter().map(|(name, dir)| json!({
            "id":name, "name":name, "source":null, "manifest_path":format!("repo/{dir}/Cargo.toml")
        })).collect();
        let mut metadata = json!({"workspace_root":"repo","packages":packages,
            "workspace_members":ids,"workspace_default_members":ids});
        workspace(&metadata).unwrap();
        metadata["workspace_default_members"][0] = json!("other");
        assert!(workspace(&metadata).is_err());
        metadata["workspace_default_members"] = json!(ids);
        metadata["packages"][0]["manifest_path"] = json!("repo/other/Cargo.toml");
        assert!(workspace(&metadata).is_err());
    }
}
