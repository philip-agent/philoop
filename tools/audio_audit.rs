//! Native distribution and dependency audit. Run from a staged checkout.
use anyhow::{ensure, Context, Result};
use std::{fs, path::Path, process::Command};

fn capture(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program).args(args).output()?;
    ensure!(
        output.status.success(),
        "{program}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}
fn main() -> Result<()> {
    std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"))?;
    let files = capture(
        "git",
        &[
            "ls-files",
            "-z",
            "--",
            ".",
            "../tests/fixtures/gain.clap.c",
            "../tests/fixtures/processors/arc.*",
            "../tests/fixtures/processors/glaze.*",
            "../tests/fixtures/processors/fold.json",
            "../tests/fixtures/processors/echo.json",
            "../tests/fixtures/processors/warm.json",
            "../tests/fixtures/processors/width.json",
            "../tools/build_vst3.rs",
            "../tools/iteration.rs",
            "../tools/session_latency.rs",
        ],
    )?;
    let mut sources = Vec::new();
    for path in files.split_terminator('\0') {
        let name = path.to_ascii_lowercase();
        if name.ends_with(".py") {
            sources.push(path);
        }
        ensure!(
            ![
                ".pyc",
                ".pyo",
                ".pyw",
                ".pyd",
                ".pyz",
                ".whl",
                ".ipynb",
                "pyproject.toml",
                "requirements.txt",
                "pipfile",
                "uv.lock",
                ".exe",
                ".dll",
                ".so",
                ".dylib"
            ]
            .iter()
            .any(|ext| name.ends_with(ext)),
            "unexpected artifact {path}"
        );
        if name.ends_with(".md") || name.ends_with(".py") {
            continue;
        }
        let body = fs::read_to_string(path)?.to_ascii_lowercase();
        for bad in [
            "pyo3",
            "cpython",
            "python3",
            "libpython",
            "python.exe",
            "python -",
            "pythonpath",
            "pythonhome",
            "philoop_python\"",
            "maturin",
            "setuptools",
            "pip install",
            "import numpy",
            "numpy==",
            "--python-host",
            "python:3",
            "\"python\" =>",
            "\"op\":\"python\"",
            "\"op\": \"python\"",
        ] {
            ensure!(!body.contains(bad), "{path}: forbidden host marker {bad}");
        }
        if body.contains("python") {
            ensure!(
                path.starts_with("python-compiler/")
                    || matches!(
                        path,
                        "../tests/fixtures/processors/arc.json"
                            | "../tests/fixtures/processors/glaze.json"
                            | "src/processor/mod.rs"
                            | "src/processor/build.rs"
                            | "src/cli.rs"
                            | "src/lib.rs"
                            | "tests/python_dsp.rs"
                            | "sandbox/Dockerfile"
                            | "sandbox/Dockerfile.dockerignore"
                    ),
                "{path}: unexpected language reference"
            );
        }
    }
    ensure!(
        sources
            == [
                "../tests/fixtures/processors/arc.py",
                "../tests/fixtures/processors/glaze.py"
            ],
        "unexpected source set {sources:?}"
    );
    for path in &sources {
        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(Path::new(path).with_extension("json"))?)?;
        ensure!(
            json["language"] == "python"
                && json["source"] == fs::read_to_string(path)?.replace("\r\n", "\n"),
            "DSP fixture changed: {path}"
        );
    }
    let version = capture("rustc", &["-vV"])?;
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .context("unknown Rust host")?;
    for manifest in ["Cargo.toml", "python-compiler/Cargo.toml"] {
        let metadata: serde_json::Value = serde_json::from_str(&capture(
            "cargo",
            &[
                "metadata",
                "--locked",
                "--offline",
                "--all-features",
                "--manifest-path",
                manifest,
                "--format-version",
                "1",
                "--filter-platform",
                host,
            ],
        )?)?;
        let packages = metadata["packages"]
            .as_array()
            .context("missing Cargo packages")?;
        let resolved = metadata["resolve"]["nodes"]
            .as_array()
            .context("missing resolved features")?;
        for node in resolved {
            ensure!(
                !node.to_string().to_ascii_lowercase().contains("pyo3"),
                "unexpected binding feature or dependency in {}",
                node["id"]
            );
        }
        let mut builds = 0;
        for package in packages {
            for target in package["targets"].as_array().context("missing targets")? {
                if target["kind"][0] != "custom-build" {
                    continue;
                }
                builds += 1;
                let file = target["src_path"]
                    .as_str()
                    .context("missing build script")?;
                let body = fs::read_to_string(file)?.to_ascii_lowercase();
                // The parser's integer library has a build hook behind an
                // inactive feature. Require both the guard and the exact hook.
                if package["name"] == "malachite-nz" {
                    let code: Vec<_> = body
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.starts_with("//"))
                        .collect();
                    ensure!(
                        code == [
                            "fn main() {",
                            r#"#[cfg(feature = "enable_pyo3")]"#,
                            "pyo3_build_config::use_pyo3_cfgs();",
                            "}"
                        ],
                        "changed integer library build script requires review"
                    );
                    continue;
                }
                for bad in [
                    "\"python\"",
                    "\"python3",
                    "\"py\"",
                    "\"pip\"",
                    "python.exe",
                    "python -",
                    "pyo3",
                    "libpython",
                    ".py\"",
                ] {
                    ensure!(
                        !body.contains(bad),
                        "{} build script requires review: {bad}",
                        package["name"]
                    );
                }
            }
        }
        println!(
            "{manifest}: {} packages, {builds} build scripts on {host}",
            packages.len()
        );
        let tree = capture(
            "cargo",
            &[
                "tree",
                "--locked",
                "--offline",
                "--all-features",
                "--manifest-path",
                manifest,
                "--edges",
                "normal,build,dev,features",
            ],
        )?;
        for line in tree.lines() {
            let line = line.to_ascii_lowercase();
            ensure!(
                ![
                    "pyo3",
                    "cpython",
                    "python-sys",
                    "libpython",
                    "numpy",
                    "python-build",
                    "python3"
                ]
                .iter()
                .any(|bad| line.contains(bad)),
                "{line}"
            );
            if manifest == "Cargo.toml" {
                ensure!(
                    !line.contains("python") && !line.contains("waspy"),
                    "optional dependency leaked into audio: {line}"
                );
            }
        }
        println!(
            "{manifest}: {} resolved feature and dependency lines",
            tree.lines().count()
        );
    }
    if let Some(folder) = std::env::args_os().nth(1) {
        let mut actual = Vec::new();
        for item in fs::read_dir(folder)? {
            let item = item?;
            ensure!(
                item.file_type()?.is_file(),
                "expected flat release directory"
            );
            actual.push(
                item.file_name()
                    .into_string()
                    .ok()
                    .context("invalid artifact name")?,
            );
        }
        actual.sort();
        let mut expected: Vec<_> = ["philoop-render", "philoop-output"]
            .map(|name| format!("{name}{}", std::env::consts::EXE_SUFFIX))
            .into();
        expected.extend(["LICENSE-APACHE".to_owned(), "LICENSE-MIT".to_owned()]);
        expected.sort();
        ensure!(actual == expected, "unexpected release contents {actual:?}");
        println!("release {actual:?}");
    }
    println!(
        "checked {} tracked files, DSP inputs {sources:?}",
        files.split_terminator('\0').count()
    );
    Ok(())
}
