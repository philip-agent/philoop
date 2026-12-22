//! Shared Cranelift JIT engine, compiled-module cache, and epoch watchdog.
use crate::{instance::PactInstance, math, wt};
use anyhow::{bail, ensure, Context, Result};
use pact_spec::{
    abi::{DEFAULT_MAX_MEMORY_BYTES, MAX_WASM_BYTES},
    bundle::sha256_hex,
    Manifest, PluginBundle,
};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use wasmtime::{Config, Engine, Module, OptLevel};

/// Safety and execution limits for PACT instances created by an engine.
#[derive(Debug, Clone, Copy)]
pub struct HostConfig {
    /// Maximum linear memory a single PACT instance may allocate (bytes).
    pub max_memory_bytes: usize,
    /// Maximum Wasm function table entries per instance.
    pub max_table_elements: usize,
    /// Epoch ticker resolution in milliseconds.
    pub epoch_tick_ms: u64,
    /// Maximum wall time for a single `pact_process` block before epoch-trapping.
    pub process_timeout_ms: u64,
    /// Maximum wall time for control-plane calls (`describe`, `init`, `state`, `tool`).
    pub control_timeout_ms: u64,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            max_memory_bytes: DEFAULT_MAX_MEMORY_BYTES,
            max_table_elements: 4096,
            epoch_tick_ms: 2,
            process_timeout_ms: 50,
            control_timeout_ms: 500,
        }
    }
}

impl HostConfig {
    pub(crate) fn process_ticks(&self) -> u64 {
        self.process_timeout_ms
            .div_ceil(self.epoch_tick_ms.max(1))
            .max(2)
    }

    pub(crate) fn control_ticks(&self) -> u64 {
        self.control_timeout_ms
            .div_ceil(self.epoch_tick_ms.max(1))
            .max(4)
    }
}

/// A Cranelift-compiled, import-verified PACT Wasm module ready for fast
/// instantiation without recompiling.
pub struct CompiledCore {
    pub(crate) engine: Engine,
    pub(crate) module: Module,
    pub(crate) descriptor: OnceLock<Manifest>,
    pub(crate) sha256: String,
    pub(crate) config: HostConfig,
}

impl CompiledCore {
    /// A custom state record is opaque, even if it contains a "params" field.
    pub fn has_state_setter(&self) -> bool {
        self.module
            .get_export(pact_spec::abi::exports::SET_STATE)
            .is_some()
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Create a fresh isolated PACT instance, validate its ABI & manifest,
    /// and pre-allocate its zero-alloc audio I/O arena.
    pub fn instantiate(
        &self,
        sample_rate: f64,
        max_block: u32,
        in_channels: Option<u32>,
        out_channels: Option<u32>,
    ) -> Result<PactInstance> {
        PactInstance::new(self, sample_rate, max_block, in_channels, out_channels)
    }
}

struct Watchdog {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Reusable Cranelift JIT engine shared across all PACT instances in a host.
pub struct PactEngine {
    engine: Engine,
    config: HostConfig,
    cache: Mutex<BTreeMap<String, Arc<CompiledCore>>>,
    _watchdog: Watchdog,
}

impl PactEngine {
    pub fn new(config: HostConfig) -> Result<Self> {
        let mut wt_cfg = Config::new();
        wt_cfg.cranelift_opt_level(OptLevel::Speed);
        wt_cfg.cranelift_nan_canonicalization(true);
        wt_cfg.wasm_simd(true);
        wt_cfg.wasm_multi_value(true);
        wt_cfg.epoch_interruption(true);
        wt_cfg.consume_fuel(false);
        let engine = wt(
            Engine::new(&wt_cfg),
            "failed to initialize PACT Cranelift engine",
        )?;

        let stop = Arc::new(AtomicBool::new(false));
        let tick_stop = Arc::clone(&stop);
        let tick_engine = engine.clone();
        let interval = Duration::from_millis(config.epoch_tick_ms.max(1));
        let handle = thread::Builder::new()
            .name("pact-epoch".into())
            .spawn(move || {
                while !tick_stop.load(Ordering::Acquire) {
                    thread::sleep(interval);
                    tick_engine.increment_epoch();
                }
            })
            .context("failed to start PACT epoch watchdog")?;

        Ok(Self {
            engine,
            config,
            cache: Mutex::new(BTreeMap::new()),
            _watchdog: Watchdog {
                stop,
                handle: Some(handle),
            },
        })
    }

    pub fn config(&self) -> HostConfig {
        self.config
    }

    /// Compile and validate a raw PACT `.wasm` binary (cached by SHA-256).
    /// Rejects any module importing WASI or non-whitelisted host functions.
    pub fn compile(&self, wasm: &[u8]) -> Result<Arc<CompiledCore>> {
        ensure!(
            !wasm.is_empty() && wasm.len() <= MAX_WASM_BYTES,
            "PACT wasm size {} must be in 1..={MAX_WASM_BYTES}",
            wasm.len()
        );
        let sha256 = sha256_hex(wasm);
        if let Some(existing) = self.cache.lock().unwrap().get(&sha256) {
            return Ok(Arc::clone(existing));
        }

        let module = wt(Module::new(&self.engine, wasm), "invalid PACT WebAssembly")?;
        for import in module.imports() {
            if !math::is_allowed_import(import.module(), import.name()) {
                bail!(
                    "PACT sandbox forbids host import {}::{} (only pure pact_math imports are allowed)",
                    import.module(),
                    import.name()
                );
            }
        }

        let compiled = Arc::new(CompiledCore {
            engine: self.engine.clone(),
            module,
            descriptor: OnceLock::new(),
            sha256: sha256.clone(),
            config: self.config,
        });
        self.cache
            .lock()
            .unwrap()
            .insert(sha256, Arc::clone(&compiled));
        Ok(compiled)
    }

    /// Integrity-check and compile a portable `.pact` `PluginBundle`.
    pub fn compile_bundle(&self, bundle: &PluginBundle) -> Result<Arc<CompiledCore>> {
        let wasm = bundle
            .decode_wasm()
            .map_err(|e| anyhow::anyhow!("invalid PACT bundle: {e}"))?;
        let core = self.compile(&wasm)?;
        // The cache identifies the Wasm only. Each wrapper, even for a
        // previously accepted core, must agree before any controls are used.
        check_contract(&bundle.manifest, crate::instance::descriptor(&core)?)?;
        Ok(core)
    }
}

/// Names, presentation, parameter order and baked defaults belong to the
/// preset. The host and guest must agree on routing and parameter semantics.
fn check_contract(bundle: &Manifest, guest: &Manifest) -> Result<()> {
    let layout = |bus: &pact_spec::BusSpec| (bus.channels, bus.main);
    ensure!(
        bundle.id == guest.id
            && bundle.category == guest.category
            && bundle
                .audio_inputs
                .iter()
                .map(layout)
                .eq(guest.audio_inputs.iter().map(layout))
            && bundle
                .audio_outputs
                .iter()
                .map(layout)
                .eq(guest.audio_outputs.iter().map(layout))
            && bundle.latency_samples == guest.latency_samples
            && bundle.tail_samples == guest.tail_samples,
        "PACT manifest mismatch: plugin identity or audio layout"
    );
    ensure!(
        bundle.params.len() == guest.params.len(),
        "PACT manifest mismatch: parameter count"
    );
    let by_id: BTreeMap<_, _> = guest.params.iter().map(|p| (p.id, p)).collect();
    for p in &bundle.params {
        let q = by_id
            .get(&p.id)
            .with_context(|| format!("PACT manifest mismatch: unknown parameter ID {}", p.id))?;
        ensure!(
            p.key == q.key
                && p.kind == q.kind
                && p.min == q.min
                && p.max == q.max
                && p.curve == q.curve
                && (p.curve != pact_spec::ParamCurve::Skew
                    || p.skew.unwrap_or(1.) == q.skew.unwrap_or(1.))
                && p.labels == q.labels
                && p.unit == q.unit
                && p.readonly == q.readonly
                && p.automatable == q.automatable
                && p.modulatable == q.modulatable,
            "PACT manifest mismatch: parameter ID {} disagrees with pact_describe",
            p.id
        );
    }
    Ok(())
}
