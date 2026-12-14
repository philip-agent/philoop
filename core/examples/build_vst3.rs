//! Build the optional Windows x64 VST3 adapter against external SDK headers.
use anyhow::{bail, ensure, Context, Result};
use std::{env, path::Path, process::Command};

const USAGE: &str = "cargo run --manifest-path core/Cargo.toml --locked --example build_vst3 -- \
    [--sdk SDK_DIRECTORY] [--compiler g++]";

fn main() -> Result<()> {
    let mut sdk = env::var_os("VST3_SDK");
    let mut compiler = "g++".into();
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{USAGE}\nThe SDK directory defaults to VST3_SDK.");
                return Ok(());
            }
            Some("--sdk") => sdk = Some(args.next().context("missing --sdk directory")?),
            Some("--compiler") => compiler = args.next().context("missing --compiler path")?,
            Some(s) if s.starts_with("--sdk=") => sdk = Some(s[6..].into()),
            Some(s) if s.starts_with("--compiler=") => compiler = s[11..].into(),
            _ => bail!("unknown argument {arg:?}\n{USAGE}"),
        }
    }
    let sdk = sdk.context("set VST3_SDK or supply --sdk")?;
    ensure!(
        Path::new(&sdk)
            .join("pluginterfaces/vst/ivstaudioprocessor.h")
            .is_file(),
        "expected VST3 headers under {sdk:?}/pluginterfaces"
    );
    let native = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("native");
    let target = native.join("airlathe_vst3.dll");
    let status = Command::new(&compiler)
        .args(["-std=c++17", "-O2", "-Wall", "-Wextra", "-isystem"])
        .arg(sdk)
        .args(["-shared", "-static", "-s"])
        .arg(native.join("vst3.cpp"))
        .arg("-o")
        .arg(&target)
        .status()
        .with_context(|| format!("could not start {compiler:?}"))?;
    ensure!(status.success(), "adapter build failed with {status}");
    println!("{}", target.display());
    Ok(())
}
