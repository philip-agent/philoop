use crate::{capture, comments};
use anyhow::{ensure, Context, Result};
use regex::Regex;
use std::{borrow::Cow, fs, io::ErrorKind, path::Path, sync::LazyLock};

const MARKDOWN_ALLOWLIST: &[&str] = &[
    "AGENTS.md",
    "PHILOSOPHY.md",
    "README.md",
    "oac/SPEC.md",
    "pact/SPEC.md",
];
static MARKDOWN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\.(md|markdown|mdx|mdown|mdwn|mkd|mkdn|mkdown)$").unwrap());

static ARTIFACT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(\.(py[co]?|pyw|whl|pyd|pyz|pyt|ipynb|egg|exe|dll|so|dylib)|",
        r"(^|/)(pipfile|uv\.lock|setup\.cfg|pyproject\.toml|requirements.*\.txt|manifest\.in))$"
    ))
    .unwrap()
});
static LANGUAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)python|\.py\b|\bpip\b|pybind|pyo3|^#!.*\bpy\b|import numpy|numpy==").unwrap()
});

static INTERPRETER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)pyo3|cpython|python[-_]sys|libpython|pythonnet|rustpython-vm|",
        r"maturin|setuptools|philoop_python|legacy_export|",
        r#"(^|[^\w-])python\d*(\.\d+)?\.(exe|dll)|command::new\(\s*"(python[0-9.]*|py|pip)"|"#,
        r"(^|\s)(python[0-9.]*|pip[0-9.]*|py)\s+(-[a-z]|[^\s]*\.py\b)"
    ))
    .unwrap()
});

pub fn check_script(path: &str, body: &str) -> Result<()> {
    let lower = body.to_ascii_lowercase();
    ensure!(
        !INTERPRETER.is_match(body)
            && ![
                r#""python""#,
                r#""python3"#,
                r#""py""#,
                r#""pip""#,
                "python -",
                ".py\""
            ]
            .iter()
            .any(|s| lower.contains(s)),
        "Review interpreter use in build script {path}"
    );
    Ok(())
}

pub(crate) fn check_source(path: &str, bytes: &[u8]) -> Result<()> {
    if path.ends_with(".rs") {
        let source = std::str::from_utf8(bytes).with_context(|| format!("read {path}"))?;
        comments::check(path, source)?;
        if path.starts_with("audio/src/realtime/") {
            crate::realtime::check(path, source)?;
        }
        if path.starts_with("app/src/") && !path.contains("/tests/") && !path.ends_with("/tests.rs")
        {
            crate::desktop::check(path, source)?;
        }
    }
    if matches!(path, "checks/repository.rs" | "checks/dependencies.rs") {
        return Ok(());
    }
    let contents = String::from_utf8_lossy(bytes);
    if path.starts_with("music/")
        || path.starts_with("audio/")
        || path.starts_with("benches/")
        || path.ends_with(".clap.c")
    {
        ensure!(
            matches!(contents, Cow::Borrowed(_)),
            "Expected UTF-8 in {path}"
        );
    }
    let text = contents.as_ref();
    if let Some(hit) = INTERPRETER.find(text) {
        anyhow::bail!("Review interpreter reference in {path}: {}", hit.as_str());
    }
    if !matches!(
        path,
        ".gitattributes"
            | ".gitignore"
            | ".github/workflows/rust.yml"
            | "README.md"
            | "music/tests/project.rs"
    ) {
        if let Some(hit) = LANGUAGE.find(text) {
            anyhow::bail!("Unexpected language reference in {path}: {}", hit.as_str());
        }
    }
    if path.starts_with("music/") {
        let lower = text.to_ascii_lowercase();
        for marker in [
            "py_initialize",
            "cdylib",
            "import philoop",
            "from philoop",
            "python3-sys",
            "pip install",
            "setup-python",
            "#!/usr/bin/env python",
            "pythonpath",
        ] {
            ensure!(
                !lower.contains(marker),
                "{path}: remove {marker} from the native music library"
            );
        }
    }
    Ok(())
}

pub(crate) fn check_path(path: &str) -> Result<()> {
    ensure!(
        !MARKDOWN.is_match(path) || MARKDOWN_ALLOWLIST.contains(&path),
        "Unapproved Markdown file {path}. Only add a path to MARKDOWN_ALLOWLIST in checks/repository.rs when explicitly requested."
    );
    ensure!(
        !ARTIFACT.is_match(path),
        "Unexpected source or binary {path}"
    );
    let filename = path.rsplit('/').next().unwrap();
    ensure!(
        path == "Cargo.lock" || !filename.eq_ignore_ascii_case("Cargo.lock"),
        "Remove {path} and use the shared root Cargo.lock"
    );
    Ok(())
}

fn untracked_sources(files: &str) -> impl Iterator<Item = &str> {
    files
        .split_terminator('\0')
        .filter(|path| path.ends_with(".rs") || MARKDOWN.is_match(path))
}

pub fn check() -> Result<()> {
    let files = capture("git", &["ls-files", "-z"])?;
    let untracked = capture("git", &["ls-files", "-z", "--others", "--exclude-standard"])?;
    let mut count = 0;
    let mut lock = false;
    for name in files
        .split_terminator('\0')
        .chain(untracked_sources(&untracked))
    {
        check_path(name)?;
        let path = Path::new(name);
        let metadata = match fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            result => result.with_context(|| format!("inspect {name}"))?,
        };
        ensure!(metadata.is_file(), "Expected a regular file at {name}");
        let bytes = fs::read(path).with_context(|| format!("read {name}"))?;
        check_source(name, &bytes)?;
        lock |= name == "Cargo.lock";
        count += 1;
    }
    ensure!(lock, "Expected a tracked root Cargo.lock");
    println!("Checked {count} repository files");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_untracked_rust_and_markdown_before_staging() {
        let files = "app/new.rs\0notes/new guide.MD\0scratch.txt\0more.markdown\0";
        assert_eq!(
            untracked_sources(files).collect::<Vec<_>>(),
            ["app/new.rs", "notes/new guide.MD", "more.markdown"]
        );
    }

    #[test]
    fn markdown_is_allowed_only_at_approved_paths() {
        for path in [
            "AGENTS.md",
            "PHILOSOPHY.md",
            "README.md",
            "oac/SPEC.md",
            "pact/SPEC.md",
            "app/src/assistant/markdown.rs",
            "README.md.bak",
        ] {
            check_path(path).unwrap();
        }
        for path in [
            "ARCHITECTURE.md",
            "readme.md",
            "agent/README.md",
            "docs/oac/SPEC.md",
            "notes/plan.MD",
            ".github/pull_request_template.Md",
            "docs/new guide.Markdown",
            "guide.mdx",
            "notes.mdown",
        ] {
            let error = check_path(path).unwrap_err().to_string();
            assert!(
                error.contains(path) && error.contains("Markdown"),
                "{error}"
            );
        }
    }

    #[test]
    fn reject_nested_locks_and_foreign_artifacts() {
        check_path("Cargo.lock").unwrap();
        for path in [
            "audio/Cargo.lock",
            "music/cargo.lock",
            "music/x.pyt",
            "foo bar/x.PY",
            "audio/Pipfile",
            "audio/uv.lock",
            "plug.DLL",
            "lib.so",
            "tests/requirements-dev.txt",
        ] {
            assert!(check_path(path).is_err(), "{path}");
        }
    }

    #[test]
    fn allow_artwork_outside_native_source_trees() {
        let header = b"\x89PNG\r\n\x1a\n";
        check_source("app/icon.png", header).unwrap();
        for path in [
            "music/src/lib.rs",
            "audio/src/lib.rs",
            "benches/iteration.rs",
        ] {
            assert!(check_source(path, header).is_err(), "{path}");
        }
    }

    #[test]
    fn restrict_callbacks_but_allow_setup_to_prepare_buffers() {
        let setup = b"fn scratch() { let _ = vec![0f32; 128]; }";
        check_source("audio/src/bin/philoop-output/device.rs", setup).unwrap();
        assert!(check_source("audio/src/realtime/callback.rs", setup).is_err());
        assert!(check_source("audio/src/realtime/nested/extra.rs", setup).is_err());
    }

    #[test]
    fn audit_sources_follow_the_same_comment_policy() {
        for path in [
            "checks/repository.rs",
            "checks/dependencies.rs",
            "app/src/lib.rs",
        ] {
            assert!(check_source(path, b"// Just trust this value.").is_err());
        }
    }

    #[test]
    fn distinguish_format_signatures_from_interpreter_use() {
        check_source("audio/src/batch/store.rs", br#"\x93NUMPY"#).unwrap();
        check_source("README.md", b"No Python interpreter is required.").unwrap();
        for (path, text) in [
            ("README.md", "python3 -m pip"),
            ("music/tests/project.rs", "import philoop"),
            ("music/tests/project.rs", "pip install"),
            ("music/Cargo.toml", "cdylib"),
            ("benches/iteration.rs", "import numpy"),
            ("app/src/lib.rs", "pyo3"),
            ("tests/fixtures/gain.clap.c", "Python.h"),
        ] {
            assert!(check_source(path, text.as_bytes()).is_err(), "{path}");
        }
        assert!(check_script("build.rs", r#"Command::new("py")"#).is_err());
        assert!(check_script("build.rs", r#""setup.py""#).is_err());
    }
}
