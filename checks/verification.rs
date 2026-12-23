use crate::{capture, desktop_benchmark, frames::SCENES, listening, performance};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const TEMPLATE: &str = include_str!("report.html");
const DATA: &str = "__PHILOOP_DATA__";

#[derive(Default, Debug, PartialEq)]
struct Plan {
    desktop: bool,
    audio: bool,
    performance: bool,
}

impl Plan {
    const ALL: Self = Self {
        desktop: true,
        audio: true,
        performance: true,
    };

    fn select(files: &BTreeSet<&str>, all: bool) -> Self {
        let mut plan = Self::default();
        if all || files.is_empty() {
            return Self::ALL;
        }
        for file in files {
            if file.ends_with(".md") {
                continue;
            }
            match file.split('/').next().unwrap() {
                "app" | "agent" => plan.desktop = true,
                "benches" => plan.performance = true,
                _ => return Self::ALL,
            }
        }
        plan
    }
}

fn revision(name: &str) -> Result<String> {
    let sha = capture(
        "git",
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{name}^{{commit}}"),
        ],
    )?;
    Ok(sha.trim().to_owned())
}

fn default_base() -> Result<String> {
    for branch in ["main", "origin/main"] {
        if let Ok(commit) = capture("git", &["merge-base", "HEAD", branch]) {
            return Ok(commit.trim().to_owned());
        }
    }
    revision("HEAD")
}

fn checked(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("Start {command:?}"))?;
    ensure!(status.success(), "{command:?} exited with {status}");
    Ok(())
}

fn extract(base: &str, dir: &Path) -> Result<PathBuf> {
    let root = dir.join("base");
    fs::create_dir(&root)?;
    let archive = dir.join("base.tar");
    checked(
        Command::new("git")
            .args(["archive", "--format=tar", "--output"])
            .arg(&archive)
            .arg(format!("{base}^{{tree}}")),
    )?;
    checked(
        Command::new("tar")
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(&root),
    )?;
    Ok(root)
}

fn install_frame_driver(source: &mut String) -> Result<()> {
    use syn::spanned::Spanned;

    if source.lines().any(|s| s.trim() == "mod frames;") {
        return Ok(());
    }
    let mut methods = Vec::new();
    for item in syn::parse_file(source)?.items {
        let syn::Item::Impl(block) = item else {
            continue;
        };
        if !matches!(*block.self_ty, syn::Type::Path(ref ty) if ty.path.is_ident("Desktop")) {
            continue;
        }
        for item in block.items {
            if let syn::ImplItem::Fn(method) = item {
                if matches!(
                    method.sig.ident.to_string().as_str(),
                    "frame_output" | "files" | "wait"
                ) {
                    methods.push(method.span().byte_range());
                }
            }
        }
    }
    ensure!(
        methods.len() == 3,
        "Unrecognized desktop frame driver in base"
    );
    for range in methods.into_iter().rev() {
        source.replace_range(range, "");
    }
    source.push_str("\nmod frames;\n");
    Ok(())
}

fn replay_test(source: &str, name: &str) -> Result<std::ops::Range<usize>> {
    use syn::spanned::Spanned;

    for item in syn::parse_file(source)?.items {
        if let syn::Item::Fn(test) = item {
            if test.sig.ident == name && test.attrs.iter().any(|a| a.path().is_ident("test")) {
                return Ok(test.span().byte_range());
            }
        }
    }
    bail!("Missing desktop replay test {name}")
}

fn legacy_editor_field(script: &str) -> String {
    use rustc_lexer::{tokenize, FrontmatterAllowed, TokenKind};

    let mut result = String::with_capacity(script.len());
    let mut rest = script;
    let mut previous = ["", "", ""];
    for token in tokenize(script, FrontmatterAllowed::No) {
        let (text, tail) = rest.split_at(token.len as usize);
        rest = tail;
        if previous == [".", "app", "."] && text == "editor" {
            result.push_str("fl");
        } else {
            result.push_str(text);
        }
        if token.kind != TokenKind::Whitespace {
            previous = [previous[1], previous[2], text];
        }
    }
    result
}

fn install_replay(candidate: &Path, base: &Path, test: &str) -> Result<()> {
    let (module, name) = test.split_once("::").context("Expected module::test")?;
    let file = format!("{module}.rs");
    let script = fs::read_to_string(candidate.join(&file))?;
    let script = &script[replay_test(&script, name)?];
    let target = base.join(file);
    let mut source = fs::read_to_string(&target)?;
    let range = replay_test(&source, name)?;
    if base.ends_with("rehearsal") {
        source.replace_range(range, &legacy_editor_field(script));
    } else {
        source.replace_range(range, script);
    }
    fs::write(target, source)?;
    Ok(())
}

fn install_desktop_checks(root: &Path) -> Result<()> {
    let tests = ["app/src/tests.rs", "app/src/rehearsal.rs"]
        .iter()
        .map(|name| root.join(name))
        .find(|p| p.is_file())
        .context("Base revision has no desktop test harness")?;
    let mut source = fs::read_to_string(&tests)?;
    install_frame_driver(&mut source)?;
    let modules = tests.with_extension("");
    for scene in SCENES {
        install_replay(Path::new("app/src/tests"), &modules, scene.test)
            .with_context(|| format!("Install shared replay {}", scene.test))?;
    }
    fs::write(
        modules.join("frames.rs"),
        include_str!("../app/src/tests/frames.rs"),
    )?;
    if !source.lines().any(|s| s.trim() == "mod confirmation;") {
        source.push_str("\n#[path = \"../../checks/confirmation.rs\"]\nmod confirmation;\n");
    }
    fs::write(tests, source)?;
    fs::create_dir_all(root.join("checks"))?;
    fs::write(
        root.join("checks/confirmation.rs"),
        include_str!("confirmation.rs"),
    )?;
    Ok(())
}

fn install_playback_benchmark(candidate: &Path, base: &Path) -> Result<()> {
    let mut targets = ["benches/session_latency.rs", "tools/session_latency.rs"]
        .into_iter()
        .map(|name| base.join(name))
        .filter(|path| path.is_file());
    let target = targets
        .next()
        .context("Base revision has no session_latency benchmark")?;
    ensure!(
        targets.next().is_none(),
        "Base revision has multiple session_latency benchmarks"
    );
    ensure!(
        target.canonicalize()?.starts_with(base.canonicalize()?),
        "Base session_latency benchmark resolves outside the extracted revision"
    );
    fs::copy(candidate.join("benches/session_latency.rs"), target)
        .context("Install the candidate session_latency benchmark in the extracted base")?;
    Ok(())
}

struct Checkout {
    root: PathBuf,
    target: PathBuf,
    examples: PathBuf,
    output: PathBuf,
}

impl Checkout {
    fn desktop_binary(&self) -> Result<PathBuf> {
        let result = Command::new("cargo")
            .current_dir(&self.root)
            .args([
                "test",
                "--no-run",
                "--message-format=json-render-diagnostics",
                "--locked",
                "--release",
                "-p",
                "philoop",
                "--bin",
                "philoop",
                "--target-dir",
            ])
            .arg(&self.target)
            .stderr(Stdio::inherit())
            .output()?;
        ensure!(
            result.status.success(),
            "Could not build desktop test binary"
        );
        for line in result
            .stdout
            .split(|&b| b == b'\n')
            .filter(|line| !line.is_empty())
        {
            let event: Value = serde_json::from_slice(line)?;
            if event["reason"] == "compiler-artifact"
                && event["target"]["name"] == "philoop"
                && event["target"]["kind"] == json!(["bin"])
                && event["profile"]["test"] == true
            {
                return Ok(event["executable"]
                    .as_str()
                    .context("Missing desktop binary path")?
                    .into());
            }
        }
        bail!("No desktop test binary produced")
    }

    fn desktop(&self, binary: &Path) -> Result<()> {
        fs::create_dir_all(&self.output)?;
        let result = Command::new(binary)
            .current_dir(self.root.join("app"))
            .env("PHILOOP_TRACE_DIR", &self.output)
            .args(["--test-threads=1", "--format=pretty", "--color=never"])
            .args(SCENES.iter().map(|s| s.test))
            .stderr(Stdio::inherit())
            .output()?;
        let log = String::from_utf8_lossy(&result.stdout);
        print!("{log}");
        ensure!(result.status.success(), "Desktop scenario failed");
        for scene in SCENES {
            ensure!(
                log.contains(&format!("::{} ... ok", scene.test)),
                "Missing scenario {}",
                scene.test
            );
        }
        Ok(())
    }

    fn example(&self, package: &str, name: &str) -> Result<PathBuf> {
        let target = &self.examples;
        checked(
            Command::new("cargo")
                .current_dir(&self.root)
                .args([
                    "build",
                    "--release",
                    "--locked",
                    "--no-default-features",
                    "-p",
                    package,
                    "--example",
                    name,
                    "--target-dir",
                ])
                .arg(target),
        )?;
        Ok(target
            .join("release/examples")
            .join(format!("{name}{}", env::consts::EXE_SUFFIX)))
    }

    fn audio(&self, base: Option<&Path>) -> Result<PathBuf> {
        let output = self.output.join("audio");
        fs::create_dir_all(&self.output)?;
        checked(
            Command::new(self.example("philoop-music", "production")?)
                .current_dir(&self.root)
                .arg(&output)
                .args(base)
                .stdout(Stdio::null()),
        )?;
        Ok(output)
    }
}

fn attempt<T>(
    errors: &mut Vec<String>,
    label: &str,
    action: impl FnOnce() -> Result<T>,
) -> Option<T> {
    println!("Verifying {label}");
    match action() {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("{label}: {e:#}");
            errors.push(format!("{label} failed. See the verification log."));
            None
        }
    }
}

fn html(report: &Value) -> String {
    TEMPLATE.replacen(DATA, &report.to_string().replace('<', "\\u003c"), 1)
}

pub fn run(args: &[String]) -> Result<()> {
    let mut args = args.iter();
    let (mut base, mut all) = (None, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--base" => base = Some(revision(args.next().context("Supply a base revision")?)?),
            "--all" => all = true,
            _ => bail!("Use cargo xtask verify [--base <revision>] [--all]"),
        }
    }
    let base = match base {
        Some(id) => id,
        None => default_base()?,
    };
    let head = revision("HEAD")?;
    let diff = capture(
        "git",
        &["diff", "--name-only", "--find-renames", "-z", &base, "--"],
    )?;
    let untracked = capture("git", &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let files = diff
        .split_terminator('\0')
        .chain(untracked.split_terminator('\0'))
        .collect();
    let plan = Plan::select(&files, all);
    let dirty = !capture(
        "git",
        &["status", "--porcelain", "--untracked-files=normal"],
    )?
    .is_empty();
    let label = format!(
        "{}{}",
        &head[..10],
        if dirty { " + local edits" } else { "" }
    );
    println!(
        "Comparing {} to {label} across {} files",
        &base[..10],
        files.len()
    );
    let root = env::current_dir()?;
    let target = root.join("target");
    let report_dir = target.join("verification");
    fs::create_dir_all(&report_dir)?;
    let scratch = tempfile::tempdir()?;
    let before = Checkout {
        root: if plan == Plan::default() {
            scratch.path().to_owned()
        } else {
            extract(&base, scratch.path())?
        },
        target: target.join("verify-base"),
        examples: target.join("verify-base"),
        output: scratch.path().join("before"),
    };
    let after = Checkout {
        root,
        examples: target.join("file-only"),
        target,
        output: scratch.path().join("after"),
    };
    let mut areas = Vec::new();
    let mut errors = Vec::new();
    let mut scenes = Vec::new();
    let mut sound = None;
    let mut measurements = Vec::new();
    let mut desktops = None;
    if plan.desktop {
        areas.push("Desktop");
        let previous = attempt(&mut errors, "Base desktop build", || {
            install_desktop_checks(&before.root)?;
            before.desktop_binary()
        });
        let candidate = attempt(&mut errors, "Candidate desktop build", || {
            after.desktop_binary()
        });
        if let Some(binary) = &previous {
            attempt(&mut errors, "Base desktop", || before.desktop(binary));
        }
        if let Some(binary) = &candidate {
            attempt(&mut errors, "Candidate desktop", || after.desktop(binary));
        }
        desktops = previous.zip(candidate);
        for scene in SCENES {
            scenes.push(scene.compare(&before.output, &after.output, &mut errors)?);
        }
    }
    if plan.audio {
        areas.push("Audio");
        let prior = attempt(&mut errors, "Base render", || before.audio(None));
        sound = attempt(&mut errors, "Edit, undo and compare audio", || {
            let candidate = after.audio(prior.as_deref())?;
            listening::compare(prior.as_deref(), &candidate)
        });
    }
    if plan.performance || plan.desktop {
        areas.push("Performance");
    }
    if plan.performance {
        if let Some(rows) = attempt(&mut errors, "Playback performance", || {
            install_playback_benchmark(&after.root, &before.root)?;
            let binary = |side: &Checkout| side.example("philoop-engine", "session_latency");
            performance::compare(&binary(&before)?, &binary(&after)?)
        }) {
            measurements.extend(rows);
        }
    }
    if let Some((base, head)) = desktops {
        if let Some(rows) = attempt(&mut errors, "Desktop edit confirmation", || {
            desktop_benchmark::compare(&base, &head)
        }) {
            measurements.extend(rows);
        }
    }
    for row in &measurements {
        if row["regression"] == true {
            eprintln!("Performance regression to review: {}", row["name"]);
        }
    }
    let report = json!({
        "base":&base[..10], "head":label, "changedFiles":files.len(), "areas":areas,
        "platform":format!("{} / {}",env::consts::OS,env::consts::ARCH),
        "errors":errors, "scenarios":scenes, "audio":sound, "performance":measurements
    });
    let path = report_dir.join("index.html");
    fs::write(&path, html(&report))?;
    println!("Review {}", path.display());
    ensure!(errors.is_empty(), "{} verification failures", errors.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_engines_run_the_candidate_playback_benchmark() -> Result<()> {
        let candidate = tempfile::tempdir()?;
        fs::create_dir(candidate.path().join("benches"))?;
        let source = candidate.path().join("benches/session_latency.rs");
        fs::write(&source, "shared benchmark")?;
        for layout in ["tools", "benches"] {
            let base = tempfile::tempdir()?;
            let folder = base.path().join(layout);
            fs::create_dir(&folder)?;
            let target = folder.join("session_latency.rs");
            assert!(install_playback_benchmark(candidate.path(), base.path()).is_err());
            assert!(!target.exists());
            fs::write(&target, "old benchmark")?;
            install_playback_benchmark(candidate.path(), base.path())?;
            assert_eq!(fs::read_to_string(target)?, "shared benchmark");
        }
        assert_eq!(fs::read_to_string(source)?, "shared benchmark");
        Ok(())
    }

    #[test]
    fn ambiguous_playback_benchmark_paths_are_left_untouched() -> Result<()> {
        let base = tempfile::tempdir()?;
        let candidate = tempfile::tempdir()?;
        fs::create_dir(candidate.path().join("benches"))?;
        fs::write(candidate.path().join("benches/session_latency.rs"), "new")?;
        for folder in ["tools", "benches"] {
            let dir = base.path().join(folder);
            fs::create_dir(&dir)?;
            fs::write(dir.join("session_latency.rs"), "old")?;
        }
        assert!(install_playback_benchmark(candidate.path(), base.path()).is_err());
        for folder in ["tools", "benches"] {
            let path = base.path().join(folder).join("session_latency.rs");
            assert_eq!(fs::read_to_string(path)?, "old");
        }
        Ok(())
    }

    #[test]
    fn both_desktops_run_the_same_gestures_with_their_own_helpers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let candidate = dir.path().join("candidate");
        fs::create_dir(&candidate)?;
        fs::write(
            candidate.join("mixer.rs"),
            r#"fn open() { candidate() } #[test] fn ride() {
                let mut d = open();
                d.space();
                assert_eq!(d.app
                    .editor.label, "d.app.editor.label");
            }"#,
        )?;
        for (layout, field) in [("rehearsal", "fl"), ("tests", "editor")] {
            let base = dir.path().join(layout);
            fs::create_dir(&base)?;
            let path = base.join("mixer.rs");
            fs::write(
                &path,
                "fn open() { original() } #[test] fn ride() { raw_play() }",
            )?;
            install_replay(&candidate, &base, "mixer::ride")?;
            let source = fs::read_to_string(&path)?;
            assert!(source.starts_with("fn open() { original() } #[test] fn ride()"));
            assert!(source.contains("d.space();"));
            assert!(!source.contains("raw_play()"));
            assert!(source.contains(&format!(r#".{field}.label, "d.app.editor.label""#)));
            assert!(install_replay(&candidate, &base, "mixer::missing").is_err());
        }
        Ok(())
    }

    #[test]
    fn install_the_same_clock_once_without_changing_other_base_methods() -> Result<()> {
        let mut source = String::from(
            "impl Desktop { fn frame_output() {} fn files() {} fn wait() {} fn frame() {} }
             impl Other { fn wait() {} }",
        );
        install_frame_driver(&mut source)?;
        install_frame_driver(&mut source)?;
        syn::parse_file(&source)?;
        assert_eq!(source.matches("mod frames;").count(), 1);
        assert!(source.contains("fn frame()"));
        assert_eq!(source.matches("fn wait()").count(), 1);
        assert!(!source.contains("fn files()"));
        assert!(!source.contains("fn frame_output()"));
        assert!(install_frame_driver(&mut String::new()).is_err());
        Ok(())
    }

    #[test]
    fn select_scenarios_by_changed_files() {
        let select = |files: &[&str], all| Plan::select(&files.iter().copied().collect(), all);
        let full = Plan {
            desktop: true,
            audio: true,
            performance: true,
        };
        assert_eq!(select(&["music/src/lib.rs"], false), full);
        assert_eq!(select(&["README.md"], true), full);
        assert_eq!(select(&["README.md"], false), Plan::default());
        assert_eq!(
            select(&["app/src/main.rs", "benches/session_latency.rs"], false),
            Plan {
                desktop: true,
                audio: false,
                performance: true
            }
        );
    }

    #[test]
    fn report_data_cannot_close_its_script_element() {
        assert_eq!(TEMPLATE.matches(DATA).count(), 1);
        let out = html(&json!({"head":"</script><script>alert(1)</script>"}));
        assert!(!out.contains(DATA));
        assert!(!out.contains("<script>alert(1)"));
        assert!(out.contains("\\u003c/script>"));
    }
}
