//! Reproducible release inventory. Run in the checkout after staging source changes.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn command(root: &Path, bin: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(bin).current_dir(root).args(args).output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}
fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = root.parent().context("missing Philoop root")?;
    let tracked = command(
        workspace,
        "git",
        &[
            "ls-files",
            "-z",
            "--",
            "music",
            "audio/src/processor/reed.json",
            "tests/fixtures/processors/fold.json",
            "tests/fixtures/processors/pulse.*",
            "tests/fixtures/processors/shimmer.*",
        ],
    )?;
    let mut retained = vec![];
    let mut release = vec![];
    for name in tracked.split_terminator('\0') {
        let lower = name.to_ascii_lowercase();
        let path = workspace.join(name);
        ensure!(!path.is_symlink(), "unexpected symlink {name}");
        let text =
            fs::read_to_string(&path).with_context(|| format!("unexpected binary {name}"))?;
        if lower.ends_with(".py") {
            ensure!(
                matches!(
                    name,
                    "tests/fixtures/processors/pulse.py" | "tests/fixtures/processors/shimmer.py"
                ),
                "unexpected source {name}"
            );
            let spec: Value =
                serde_json::from_str(&fs::read_to_string(path.with_extension("json"))?)?;
            ensure!(
                spec["language"] == "python" && spec["source"] == text.replace("\r\n", "\n"),
                "fixture mismatch {name}"
            );
            retained.push(name);
        }
        ensure!(
            ![
                ".whl",
                ".pyz",
                ".pyc",
                ".pyw",
                ".pyo",
                ".pyd",
                ".pyt",
                ".ipynb",
                "pyproject.toml",
                "requirements.txt",
                "setup.cfg"
            ]
            .iter()
            .any(|suffix| lower.ends_with(suffix)),
            "unexpected artifact {name}"
        );
        if !name.ends_with(".md") {
            let folded = text.to_ascii_lowercase();
            ensure!(
                folded
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .all(|word| !word.contains("philoop_python")
                        || word == "philoop_python_compiler"),
                "unexpected Python bridge in {name}"
            );
            for bad in [
                "pyo3",
                "python3-sys",
                "rust-cpython",
                "python -m",
                "python3 -m",
                "pip install",
                "setup-python",
                "#!/usr/bin/env python",
                "pythonpath",
                "py_initialize",
                "cdylib",
                "maturin",
                "import philoop",
                "from philoop",
            ] {
                ensure!(!folded.contains(bad), "{name} mentions {bad}");
            }
            if name.starts_with("music/src/")
                || name.ends_with(".yml")
                || name.ends_with(".toml")
                || name.ends_with(".lock")
            {
                for line in folded.lines().filter(|l| l.contains("python")) {
                    ensure!(
                        matches!(name, "music/src/program.rs" | "music/src/workspace.rs")
                            && (line.contains("language::python")
                                || line.contains("\"python\"")
                                || line.contains("philoop_python_compiler")),
                        "review runtime reference {name}: {line}"
                    );
                }
            }
        }
        if name.starts_with("music/docs/")
            || name == "audio/src/processor/reed.json"
            || name.starts_with("tests/fixtures/processors/")
            || name.starts_with("music/LICENSE-")
            || name == "music/README.md"
        {
            release.push(name);
        }
    }
    ensure!(retained.len() == 2, "missing typed fixtures");
    let tree = command(
        root,
        "cargo",
        &[
            "tree",
            "--locked",
            "--all-features",
            "--manifest-path",
            "Cargo.toml",
            "--edges",
            "normal,build,dev",
            "--prefix",
            "none",
        ],
    )?;
    let deps: std::collections::BTreeSet<_> = tree
        .lines()
        .filter_map(|s| s.split_whitespace().next())
        .collect();
    for name in &deps {
        ensure!(
            !["python", "pyo3", "maturin", "numpy", "pybind"]
                .iter()
                .any(|s| name.to_lowercase().contains(s)),
            "unexpected dependency {name}"
        );
    }
    let mut files = json!({});
    if let Some(dir) = std::env::args_os().nth(1) {
        let dir = Path::new(&dir);
        fs::create_dir(dir)?;
        let exe = format!("philoop-score{}", std::env::consts::EXE_SUFFIX);
        let bin = std::env::current_exe()?
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(&exe);
        // The headless CLI statically links the workspace audio engine.
        for name in ["audio/LICENSE-MIT", "audio/LICENSE-APACHE"] {
            let dest = dir.join(name);
            fs::create_dir_all(dest.parent().unwrap())?;
            let mut src = fs::File::open(workspace.join(name))?;
            std::io::copy(&mut src, &mut fs::File::create_new(&dest)?)?;
            files[name] = json!(philoop_engine::batch::sha(&dest)?);
        }
        release.push(&exe);
        for name in release {
            let dest = dir.join(name);
            fs::create_dir_all(dest.parent().unwrap())?;
            let source = if name == exe {
                bin.clone()
            } else {
                workspace.join(name)
            };
            let mut input = fs::File::open(source)?;
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            if name == exe {
                use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
                // Request only ordinary source permissions and let umask restrict them.
                options.mode(input.metadata()?.permissions().mode() & 0o777);
            }
            std::io::copy(&mut input, &mut options.open(&dest)?)?;
            files[name] = json!(philoop_engine::batch::sha(&dest)?);
        }
        let smoke = Command::new(dir.join(exe))
            .arg("describe")
            .env_clear()
            .env("PATH", "")
            .output()?;
        ensure!(
            smoke.status.success()
                && serde_json::from_slice::<Value>(&smoke.stdout)?["operations"].is_array(),
            "discovery failed"
        );
    }
    let report = json!({"tracked":tracked.split_terminator('\0').count(),"dependencies":deps,"typed_dsp":retained,"release":files});
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
