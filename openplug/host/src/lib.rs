//! High-performance, sandboxed Cranelift JIT host for OpenPlug v1 `.wasm`
//! audio plugins.
//!
//! Safety and determinism guarantees:
//! - Zero WASI, filesystem, network, or OS syscalls (only pure `openplug_math` imports allowed).
//! - Deterministic IEEE-754 NaN canonicalization + `libm` transcendentals across CPUs/OSes.
//! - Bounded linear memory via `wasmtime::ResourceLimiter`.
//! - Background epoch watchdog aborts runaway loops cleanly without hanging audio or UI.
//! - Pre-allocated linear-memory I/O arena so real-time `process()` performs zero allocations.
mod engine;
mod instance;
mod math;

pub use engine::{CompiledPlugin, HostConfig, OpenPlugEngine};
pub use instance::OpenPlugInstance;
pub use openplug_spec as spec;

pub(crate) fn wt<T>(
    result: std::result::Result<T, wasmtime::Error>,
    ctx: &str,
) -> anyhow::Result<T> {
    result.map_err(|e| anyhow::anyhow!("{ctx}: {e:#}"))
}
