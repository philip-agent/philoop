mod rust;

use crate::{capture, repository};
use anyhow::{ensure, Context, Result};
use std::process::Command;

const OWNERS: &str = include_str!("../.github/CODEOWNERS");

fn protected(path: &str) -> Result<bool> {
    let mut matched = false;
    for line in OWNERS.lines() {
        let pattern = line
            .strip_suffix(" @philip-roy-jones")
            .context("Missing policy owner")?;
        ensure!(
            !pattern.is_empty()
                && pattern
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c)),
            "Unsupported CODEOWNERS pattern {pattern}"
        );
        matched |= match pattern.strip_prefix('/') {
            Some(root) if root.ends_with('/') => path.starts_with(root),
            Some(file) => path == file,
            None => path.rsplit('/').next() == Some(pattern),
        };
    }
    Ok(matched)
}

fn blob(hash: &str) -> Result<Vec<u8>> {
    if hash == "0000000000000000000000000000000000000000" {
        return Ok(Vec::new());
    }
    let output = Command::new("git")
        .args(["cat-file", "blob", hash])
        .output()?;
    ensure!(output.status.success(), "Cannot read Git blob {hash}");
    Ok(output.stdout)
}

fn review(path: &str, before: &[u8], after: Option<&[u8]>) -> Result<Vec<String>> {
    if protected(path)? {
        return Ok(vec!["Protected by CODEOWNERS".into()]);
    }
    let mut reasons = Vec::new();
    if let Some(bytes) = after {
        if let Err(e) =
            repository::check_path(path).and_then(|()| repository::check_source(path, bytes))
        {
            reasons.push(format!("Violates a rule on main: {e}"));
        }
    }
    if path.ends_with(".rs") {
        reasons.extend(rust::review(
            path,
            std::str::from_utf8(before)?,
            std::str::from_utf8(after.unwrap_or_default())?,
        ));
    }
    Ok(reasons)
}

fn findings(base: &str, head: &str) -> Result<Vec<String>> {
    let resolve = |rev: &str| -> Result<String> {
        Ok(capture(
            "git",
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{rev}^{{commit}}"),
            ],
        )?
        .trim()
        .into())
    };
    let (base, head) = (resolve(base)?, resolve(head)?);
    let raw = capture(
        "git",
        &[
            "diff",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-z",
            &base,
            &head,
            "--",
        ],
    )?;
    let mut records = raw.split_terminator('\0');
    let mut reasons = Vec::new();
    while let Some(header) = records.next() {
        let path = records.next().context("Missing change path")?;
        let fields: Vec<_> = header.split_whitespace().collect();
        let [_, mode, old, new, _] = fields.as_slice() else {
            anyhow::bail!("Invalid Git change record");
        };
        let after = match *mode {
            "000000" => None,
            "100644" | "100755" => Some(blob(new)?),
            _ => anyhow::bail!("Expected a regular file at {path:?}"),
        };
        let before = if path.ends_with(".rs") {
            blob(old)?
        } else {
            vec![]
        };
        for reason in review(path, &before, after.as_deref())? {
            reasons.push(format!("{path}: {reason}").escape_default().to_string());
        }
    }
    Ok(reasons)
}

pub fn run(base: &str, head: &str) -> Result<()> {
    for line in findings(base, head)? {
        println!("    {line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_is_itself_owned() -> Result<()> {
        for path in [
            ".github/CODEOWNERS",
            ".github/workflows/rust.yml",
            ".cargo/config.toml",
            ".claude/settings.json",
            ".codex/hooks.json",
            "hooks/guard.awk",
            "tools/run.sh",
            "checks/policy/rust.rs",
            "checks/main.rs",
            "checks/statistics.rs",
            "checks/repository.rs",
            "AGENTS.md",
            "PHILOSOPHY.md",
            "audio/Cargo.toml",
            "benches/session_latency.rs",
            "app/src/tests/timing.rs",
            "Cargo.lock",
            "app/build.rs",
        ] {
            assert!(protected(path)?, "{path}");
        }
        for path in [
            "checksums.rs",
            "app/src/controls.rs",
            "audio/tests/mix.rs",
            "README.md",
        ] {
            assert!(!protected(path)?, "{path}");
        }
        Ok(())
    }

    #[test]
    fn old_rules_apply_even_when_the_proposal_changes_the_checker() -> Result<()> {
        let test = b"#[test] fn playback() { assert!(started()); }";
        assert!(review("audio/tests/device.rs", b"", Some(test))?.is_empty());
        assert!(!review("audio/tests/device.rs", test, None)?.is_empty());
        assert!(!review("guide.md", b"", Some(b""))?.is_empty());
        assert!(!review("app/src/add.rs", b"", Some(b"// explanation"))?.is_empty());
        assert!(!review(".github/CODEOWNERS", b"", None)?.is_empty());
        assert!(!review("checks/main.rs", b"", Some(b"fn main() {}"))?.is_empty());
        assert!(!review("checks/statistics.rs", b"0.5", Some(b"5.0"))?.is_empty());
        assert!(!review("benches/session_latency.rs", b"0..8", Some(b"0..1"))?.is_empty());
        Ok(())
    }
}
