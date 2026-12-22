use crate::{architecture, capture, repository};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::fs;

fn check_lock(lock: &str) -> Result<()> {
    for line in lock.lines() {
        ensure!(
            !line.trim_start().starts_with("source = \"git+"),
            "Unexpected Git dependency in Cargo.lock: {line}"
        );
        // Include packages that are inactive on the current platform.
        if let Some(name) = line.trim_start().strip_prefix("name = ") {
            check_name(name).context("Inspect Cargo.lock")?;
        }
    }
    Ok(())
}

fn check_name(name: &str) -> Result<()> {
    let lower = name.to_ascii_lowercase();
    ensure!(
        ![
            "python",
            "pyo3",
            "waspy",
            "wasmi",
            "numpy",
            "pybind",
            "maturin",
            "setuptools"
        ]
        .iter()
        .any(|marker| lower.contains(marker)),
        "Review dependency or enabled feature {name}"
    );
    Ok(())
}

pub fn check() -> Result<()> {
    check_lock(&fs::read_to_string("Cargo.lock")?)?;
    let version = capture("rustc", &["-vV"])?;
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .context("Missing rustc host triple")?;
    let metadata: Value = serde_json::from_str(&capture(
        "cargo",
        &[
            "metadata",
            "--locked",
            "--all-features",
            "--format-version",
            "1",
            "--filter-platform",
            host,
        ],
    )?)?;
    architecture::workspace(&metadata)?;
    for node in metadata["resolve"]["nodes"]
        .as_array()
        .context("resolved packages")?
    {
        for feature in node["features"].as_array().context("enabled features")? {
            check_name(feature.as_str().context("feature name")?)
                .with_context(|| format!("Inspect enabled features on {}", node["id"]))?;
        }
        for dep in node["deps"].as_array().context("resolved dependencies")? {
            check_name(dep["name"].as_str().context("dependency name")?)?;
        }
    }
    let packages = metadata["packages"].as_array().context("packages")?;
    let mut builds = 0;
    for package in packages {
        let name = package["name"].as_str().context("package name")?;
        check_name(name)?;
        for target in package["targets"].as_array().context("package targets")? {
            if target["kind"][0] == "custom-build" {
                let path = target["src_path"].as_str().context("build script path")?;
                let body = fs::read_to_string(path).with_context(|| format!("read {path}"))?;
                repository::check_script(path, &body).with_context(|| format!("Inspect {name}"))?;
                builds += 1;
            }
        }
    }
    println!(
        "Checked {} packages and {builds} build scripts for {host}",
        packages.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_inactive_lock_entries_and_active_features() {
        check_lock("name = \"wasmtime\"").unwrap();
        for line in [
            "source = \"git+https://example.org/pkg\"",
            "name = \"wasmi\"",
            "name = \"pyo3-ffi\"",
        ] {
            assert!(check_lock(line).is_err(), "{line}");
        }
        for name in [
            "python3-sys",
            "pybind",
            "with-numpy",
            "rust-cpython",
            "PYO3",
        ] {
            assert!(check_name(name).is_err(), "{name}");
        }
    }
}
