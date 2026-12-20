//! High-performance, sandboxed Cranelift JIT host for PACT v1 `.wasm`
//! portable audio cores.
//!
//! Safety and determinism guarantees:
//! - Zero WASI, filesystem, network, or OS syscalls (only pure `pact_math` imports allowed).
//! - Deterministic IEEE-754 NaN canonicalization + `libm` transcendentals across CPUs/OSes.
//! - Bounded linear memory via `wasmtime::ResourceLimiter`.
//! - Background epoch watchdog aborts runaway loops cleanly without hanging audio or UI.
//! - Pre-allocated linear-memory I/O arena so real-time `process()` performs zero allocations.
mod engine;
mod instance;
mod math;

pub use engine::{CompiledCore, HostConfig, PactEngine};
pub use instance::PactInstance;
pub use pact_spec as spec;

pub(crate) fn wt<T>(
    result: std::result::Result<T, wasmtime::Error>,
    ctx: &str,
) -> anyhow::Result<T> {
    result.map_err(|e| anyhow::anyhow!("{ctx}: {e:#}"))
}
