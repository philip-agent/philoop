//! Embedded zero-install pure-Rust audio DSP compiler targeting PACT v1
//! (Portable Audio Core Technology) WebAssembly binaries and `.pact` bundles.
pub mod ast;
pub mod check;
pub mod codegen;
pub mod diag;
pub mod lexer;
pub mod parser;
pub mod stdlib;

pub use diag::{CompileDiagnostics, Diagnostic, Span};
use pact_spec::{Manifest, PluginBundle, ViewSpec};

/// Result of compiling a PACT DSP source file directly into a portable `.pact`
/// bundle and standalone `.wasm` binary (with zero external toolchains).
#[derive(Debug, Clone)]
pub struct CompileOutput {
    pub wasm: Vec<u8>,
    pub manifest: Manifest,
    pub views: Vec<ViewSpec>,
    pub bundle: PluginBundle,
}

/// Compile PACT DSP source text into a PACT ABI v1 `.wasm` binary and
/// self-contained `PluginBundle` (carrying source + optional semantic views).
pub fn compile(source: &str) -> Result<CompileOutput, CompileDiagnostics> {
    let map = diag::SourceMap::new(source);
    let tokens =
        lexer::tokenize(source, &map).map_err(|diagnostics| CompileDiagnostics { diagnostics })?;
    let program =
        parser::parse(&tokens, &map).map_err(|diagnostics| CompileDiagnostics { diagnostics })?;
    let checked =
        check::check(program, &map).map_err(|diagnostics| CompileDiagnostics { diagnostics })?;
    let wasm = codegen::emit_wasm(&checked);

    let mut bundle = PluginBundle::from_wasm(checked.manifest.clone(), &wasm).map_err(|msg| {
        CompileDiagnostics::single(Diagnostic {
            line: 1,
            col: 1,
            len: 1,
            message: format!("failed to package PACT bundle: {msg}"),
            suggestion: None,
        })
    })?;
    bundle.source_language = Some("pact".into());
    bundle.source = Some(source.to_string());
    bundle.views = checked.views.clone();

    Ok(CompileOutput {
        wasm,
        manifest: checked.manifest,
        views: checked.views,
        bundle,
    })
}
