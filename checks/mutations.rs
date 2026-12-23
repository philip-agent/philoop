use crate::capture;
use anyhow::{bail, ensure, Context, Result};
use std::{fs, path::Path, process::Command};

struct Mutation {
    file: &'static str,
    original: &'static str,
    replacement: &'static str,
    test: &'static str,
    assertion: &'static str,
}

const CASES: &[Mutation] = &[
    Mutation {
        file: "music/src/workspace/snapshot.rs",
        original: "digest == song.stamp",
        replacement: "!digest.is_empty()",
        test: "workspace::saving::only_the_verified_song_can_be_saved_again",
        assertion: "a stale save must not replace another writer's song",
    },
    Mutation {
        file: "music/src/workspace/reversal.rs",
        original: "undo.push(receipt);\n    redo.clear();",
        replacement: "undo.push(receipt);",
        test: "workspace::reversal::a_new_edit_after_undo_replaces_the_redo_branch",
        assertion: "a new edit must discard the abandoned redo branch",
    },
    Mutation {
        file: "app/src/transport.rs",
        original: "self.transport.playback = Playback::Stopped;\n        self.visit = 0;",
        replacement: "if !self.play_pending() { self.transport.playback = Playback::Stopped; }\n        self.visit = 0;",
        test: "tests::browser::preview_cannot_replace_a_song_and_stop_cancels_its_deferred_start",
        assertion: "stop must cancel the queued start",
    },
    Mutation {
        file: "app/src/pages/saves.rs",
        original: "saves.commands.iter().all(PendingEdit::previewable)",
        replacement: "saves.commands.front().is_none_or(PendingEdit::previewable)",
        test: "tests::sync::a_new_bus_and_its_send_are_queued_together_without_previewing_either",
        assertion: "a preview must wait for every queued file edit",
    },
];

fn copy_sources(root: &Path) -> Result<()> {
    let files = capture(
        "git",
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    for name in files.split_terminator('\0') {
        if !matches!(name, "Cargo.lock" | "Cargo.toml")
            && !(name.ends_with("/Cargo.toml")
                || name.ends_with(".rs")
                || name.ends_with(".json") && name.contains("/src/"))
        {
            continue;
        }
        ensure!(
            Path::new(name).symlink_metadata()?.is_file(),
            "expected a source file at {name}"
        );
        let dest = root.join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(name, dest)?;
    }
    Ok(())
}

impl Mutation {
    fn change(&self, source: &str) -> Result<String> {
        ensure!(
            source.matches(self.original).count() == 1,
            "Update the mutation for {} in {}. Expected exactly one match for {:?}",
            self.test,
            self.file,
            self.original
        );
        Ok(source.replacen(self.original, self.replacement, 1))
    }

    fn test(&self, root: &Path, target: &Path, mutated: bool) -> Result<()> {
        let mut command = Command::new("cargo");
        command
            .current_dir(root)
            .env("CARGO_PROFILE_TEST_DEBUG", "0")
            .env("CARGO_PROFILE_TEST_INCREMENTAL", "true")
            .args(["test", "--locked", "--target-dir"])
            .arg(target);
        if self.file.starts_with("music/") {
            command.args(["-p", "philoop-music", "--lib"]);
        } else {
            command.args(["-p", "philoop", "--bin", "philoop"]);
        }
        let output = command
            .args([
                self.test,
                "--",
                "--exact",
                "--format=pretty",
                "--color=never",
            ])
            .output()
            .context("run mutation test")?;
        let log = String::from_utf8_lossy(&output.stdout);
        let passed = output.status.success() && log.contains(&format!("test {} ... ok", self.test));
        if mutated && passed {
            bail!(
                "Mutation survived in {}. Strengthen {}",
                self.file,
                self.test
            );
        }
        let caught = output.status.code() == Some(101)
            && log.contains(&format!("test {} ... FAILED", self.test))
            && log.contains(self.assertion);
        ensure!(
            if mutated { caught } else { passed },
            "Unexpected {} result for {}\n{log}\n{}",
            if mutated { "mutation" } else { "baseline" },
            self.test,
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }
}

pub fn run() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path();
    let target = std::env::current_dir()?.join("target/mutations");
    copy_sources(root)?;
    for case in CASES {
        let path = root.join(case.file);
        let original = fs::read_to_string(&path)?.replace("\r\n", "\n");
        let mutant = case.change(&original)?;
        println!("Checking {}", case.test);
        case.test(root, &target, false)?;
        fs::write(&path, mutant)?;
        case.test(root, &target, true)?;
        fs::write(&path, original)?;
        println!("Caught mutation in {} — {}", case.file, case.assertion);
    }
    println!("Caught all {} mutations", CASES.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_mutation_changes_exactly_one_site_and_has_a_distinct_assertion() {
        for case in CASES {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
            let source = fs::read_to_string(root.join(case.file))
                .unwrap()
                .replace("\r\n", "\n");
            let changed = case.change(&source).unwrap();
            assert_ne!(source, changed);
            assert!(case.change(&changed).is_err());
            assert!(case.change(&source.repeat(2)).is_err());
            assert_eq!(
                CASES
                    .iter()
                    .filter(|c| c.assertion == case.assertion)
                    .count(),
                1
            );
        }
    }
}
