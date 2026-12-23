mod architecture;
mod comments;
mod dependencies;
mod desktop;
mod desktop_benchmark;
mod frames;
mod listening;
mod mutations;
mod performance;
mod policy;
mod realtime;
mod repository;
mod statistics;
mod verification;

use anyhow::{bail, ensure, Context, Result};
use std::{env, path::Path, process::Command};

fn capture(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("start {program}"))?;
    ensure!(
        output.status.success(),
        "{program} {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn cargo(args: &[&str]) -> Result<()> {
    println!("cargo {}", args.join(" "));
    let status = Command::new("cargo").args(args).status()?;
    ensure!(status.success(), "cargo {} failed", args[0]);
    Ok(())
}

fn main() -> Result<()> {
    env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())?;
    let args: Vec<_> = env::args().skip(1).collect();
    let full = match args.as_slice() {
        [cmd, base, head] if cmd == "policy" => return policy::run(base, head),
        [cmd, rest @ ..] if cmd == "verify" => return verification::run(rest),
        [cmd] if cmd == "headless" => return architecture::headless(),
        [cmd] if cmd == "mutate" => return mutations::run(),
        [cmd] if cmd == "performance" => {
            return cargo(&[
                "test",
                "--release",
                "--locked",
                "-p",
                "philoop",
                "--bin",
                "philoop",
                "tests::timing::",
                "--",
                "--ignored",
                "--test-threads=1",
                "--nocapture",
            ])
        }
        [cmd] if cmd == "audit" => false,
        [cmd] if cmd == "check" => true,
        _ => bail!("Use cargo xtask check, audit, policy <base> <head>, verify, mutate, performance or headless"),
    };
    repository::check()?;
    dependencies::check()?;
    architecture::headless()?;
    if full {
        cargo(&["fmt", "--all", "--check"])?;
        cargo(&[
            "clippy",
            "--workspace",
            "--locked",
            "--release",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ])?;
        cargo(&["build", "--workspace", "--locked", "--release", "--bins"])?;
        cargo(&[
            "test",
            "--workspace",
            "--locked",
            "--release",
            "--no-fail-fast",
        ])?;
        cargo(&[
            "test",
            "-p",
            "philoop-engine",
            "--locked",
            "--release",
            "--lib",
            "--features",
            "preserve-order",
        ])?;
    }
    Ok(())
}
