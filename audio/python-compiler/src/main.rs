//! Optional, operator-selected authoring compiler. Project text is data, never
//! a Python script or a Cargo project. See docs/processors.md for the profile.
use anyhow::{ensure, Context, Result};
use std::{env, fs};

mod lower;
mod profile;

fn compile() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    ensure!(
        (2..=34).contains(&args.len())
            && args[0] == "--philoop-compile-v1"
            && matches!(args[1].as_str(), "instrument" | "effect"),
        "use Philoop or philoop_engine::processor::Toolchain::compile with an authorized Spec"
    );
    let effect = args[1] == "effect";
    let mut names = vec!["rate"];
    if effect {
        names.push("sample");
    }
    names.extend(args[2..].iter().map(String::as_str));
    let source = fs::read_to_string("processor.py")?;
    ensure!(source.len() <= 262144, "source exceeds 256 KiB");
    let (tick_location, tree) = profile::check(&source, &names)?;
    let ir = waspy::ir::lower_ast_to_ir(&tree)
        .with_context(|| format!("{tick_location}: Waspy lowering failed"))?;
    let raw = waspy::compiler::compile_ir_module(&ir)
        .with_context(|| format!("{tick_location}: Waspy compilation failed"))?;
    fs::write("waspy.wasm", &raw)?;
    let unit = lower::adapt(&raw, effect, names.len())
        .with_context(|| format!("{tick_location}: unsupported Waspy output"))?;
    fs::write("compiler.lock", include_bytes!("../../../Cargo.lock"))?;

    fs::write("unit.wasm", unit)?;
    Ok(())
}

fn main() {
    if let Err(err) = compile() {
        eprintln!("{err:#}");
        std::process::exit(1);
    }
}
