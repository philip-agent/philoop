//! Source-backed stereo processors. Build only explicitly reviewed source on
//! the control thread. Restoring an archive never invokes a compiler.
//! See docs/processors.md for the ABI, admission and trust boundaries.
use crate::session::{Effect, Fault};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use wasmi::{Config, Engine, Linker, Memory, Module, Store, TypedFunc};

mod build;
mod chain;
pub use build::Toolchain;
pub use chain::{Chain, Stage};

const MAX_MODULE: usize = 128 * 1024;
const MAX_CONTROLS: usize = 32;
const FUEL: u64 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    C,
    Cpp,
    Rust,
    Faust,
    Cmajor,
    Python,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Instrument,
    Effect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub abi: u32,
    pub language: Language,
    pub kind: Kind,
    pub controls: Vec<Control>,
    pub latency: u32,
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub frame: u64,
    pub index: u32,
    pub value: f32,
}

impl Spec {
    pub fn digest(&self) -> String {
        format!("{:x}", Sha256::digest(serde_json::to_vec(self).unwrap()))
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.abi == 1 && self.latency == 0,
            "expected ABI 1, zero latency"
        );
        ensure!(
            (1..=262144).contains(&self.source.len()) && !self.source.contains('\0'),
            "invalid processor source length or NUL"
        );
        ensure!(self.controls.len() <= MAX_CONTROLS, "too many controls");
        for (i, c) in self.controls.iter().enumerate() {
            ensure!(
                (1..=64).contains(&c.name.len())
                    && c.name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && self.controls[..i].iter().all(|other| other.name != c.name)
                    && c.min.is_finite()
                    && c.max.is_finite()
                    && (c.min..=c.max).contains(&c.default),
                "invalid control {i}"
            );
        }
        Ok(())
    }
    pub fn validate_events(&self, events: &[Event]) -> Result<()> {
        self.validate()?;
        self.check_events(events)
    }
    fn check_events(&self, events: &[Event]) -> Result<()> {
        ensure!(events.len() <= 1_000_000, "too many events");
        let mut prev = 0;
        let mut count = 0;
        for e in events {
            let c = self
                .controls
                .get(e.index as usize)
                .context("unknown event control")?;
            ensure!(
                (c.min..=c.max).contains(&e.value),
                "out of range event for {}",
                c.name
            );
            ensure!(e.frame >= prev, "unordered events");
            count = if e.frame == prev { count + 1 } else { 1 };
            ensure!(count <= 64, "too many events at frame {}", e.frame);
            prev = e.frame;
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct Program(Arc<Artifact>);
struct Artifact {
    spec: Spec,
    bytes: Vec<u8>,
    digest: String,
    module: Module,
    recipe: Recipe,
}

type Recipe = std::collections::BTreeMap<String, String>;
impl Program {
    pub fn digest(&self) -> &str {
        &self.0.digest
    }
    pub fn spec(&self) -> &Spec {
        &self.0.spec
    }
    pub fn archive(&self) -> Result<Value> {
        Ok(
            json!({"format":"philoop.processor/1","spec":self.spec().digest(),"digest":self.digest(),"recipe":self.0.recipe,"wasm":STANDARD.encode(&self.0.bytes)}),
        )
    }
    /// Integrity is not authority. Independently pin/review the expected
    /// artifact digest before playback. A self-consistent archive can lie.
    pub fn restore(spec: &Spec, archive: &Value) -> Result<Self> {
        let (bytes, recipe) = Self::decode(spec, archive)?;
        Self::load(spec, bytes, recipe)
    }
    pub fn verify_archive(spec: &Spec, archive: &Value) -> Result<()> {
        Self::decode(spec, archive).map(drop)
    }
    fn decode(spec: &Spec, archive: &Value) -> Result<(Vec<u8>, Recipe)> {
        spec.validate()?;
        ensure!(
            archive["format"] == "philoop.processor/1" && archive["spec"] == spec.digest(),
            "processor archive/spec mismatch"
        );
        let data = archive["wasm"].as_str().context("missing wasm")?;
        ensure!(
            data.len() <= MAX_MODULE.div_ceil(3) * 4,
            "oversized archive"
        );
        let bytes = STANDARD.decode(data)?;
        ensure!(
            bytes.len() <= MAX_MODULE && archive.as_object().is_some_and(|o| o.len() == 5),
            "invalid archive size or fields"
        );
        let map = archive["recipe"]
            .as_object()
            .context("missing build recipe")?;
        ensure!(
            (1..=8).contains(&map.len())
                && map.iter().all(|(k, v)| {
                    k.len() <= 32
                        && v.as_str().is_some_and(|s| {
                            s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                }),
            "invalid recipe"
        );
        let recipe: Recipe = serde_json::from_value(archive["recipe"].clone())?;
        if spec.language == Language::Python {
            ensure!(
                ["waspy-1.0.0", "compiler_lock", "intermediate"]
                    .iter()
                    .all(|key| recipe.contains_key(*key)),
                "missing typed Python build provenance"
            );
        }
        ensure!(
            archive["digest"] == Self::identity(spec, &bytes, &recipe),
            "processor artifact mismatch"
        );
        Ok((bytes, recipe))
    }
    fn identity(spec: &Spec, bytes: &[u8], recipe: &Recipe) -> String {
        format!(
            "{:x}",
            Sha256::new()
                .chain_update(b"philoop.processor/1")
                .chain_update(spec.digest())
                .chain_update(serde_json::to_vec(recipe).unwrap())
                .chain_update(bytes)
                .finalize()
        )
    }
    fn load(spec: &Spec, bytes: Vec<u8>, recipe: Recipe) -> Result<Self> {
        use wasmparser::{Parser, Payload::*};
        ensure!(bytes.len() <= MAX_MODULE, "oversized module");
        // Bound allocations before instantiation. Only the stack pointer may
        // be mutable outside linear memory. No passive segment state.
        let mut mutable = None;
        let mut stack = None;
        for p in Parser::new(0).parse_all(&bytes) {
            match p? {
                StartSection { .. } | ImportSection(_) | DataCountSection { .. } => {
                    bail!("unsupported start, imports or passive data")
                }
                TableSection(t) => {
                    for t in t {
                        let t = t?.ty;
                        ensure!(
                            t.initial <= 128 && t.maximum == Some(t.initial),
                            "unbounded table"
                        );
                    }
                }
                MemorySection(m) => {
                    for m in m {
                        let m = m?;
                        ensure!(
                            m.initial == 2 && m.maximum == Some(2),
                            "expected fixed 128 KiB memory"
                        );
                    }
                }
                GlobalSection(gs) => {
                    for (i, g) in gs.into_iter().enumerate() {
                        if g?.ty.mutable {
                            ensure!(
                                mutable.replace(i as u32).is_none(),
                                "multiple mutable globals"
                            );
                        }
                    }
                }
                ExportSection(es) => {
                    for e in es {
                        let e = e?;
                        if e.name == "__stack_pointer" && e.kind == wasmparser::ExternalKind::Global
                        {
                            stack = Some(e.index);
                        }
                    }
                }
                CodeSectionEntry(body) => {
                    let mut total = 0u64;
                    for local in body.get_locals_reader()? {
                        total += u64::from(local?.0);
                        ensure!(total <= 2048, "processor local budget exceeded");
                    }
                }
                TypeSection(types) => ensure!(types.count() <= 256, "too many types"),
                FunctionSection(fs) => ensure!(fs.count() <= 256, "too many functions"),
                _ => (),
            }
        }
        ensure!(mutable == stack, "unexpected mutable global");
        let mut config = Config::default();
        config
            .consume_fuel(true)
            .allow_start_fn(false)
            .wasm_multi_memory(false)
            .wasm_reference_types(false)
            .wasm_bulk_memory(false)
            .set_max_recursion_depth(32)
            .set_max_stack_height(65536)
            .set_min_stack_height(65536)
            .compilation_mode(wasmi::CompilationMode::Eager);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, &bytes[..])?;
        let digest = Self::identity(spec, &bytes, &recipe);
        let program = Self(Arc::new(Artifact {
            spec: spec.clone(),
            bytes,
            digest,
            module,
            recipe,
        }));
        // Validate export signatures and control layout before publication.
        program.instantiate(48000)?;
        Ok(program)
    }
    pub fn instantiate(&self, rate: u32) -> Result<Processor> {
        ensure!((1..=768000).contains(&rate), "invalid rate");
        let module = &self.0.module;
        let mut store = Store::new(module.engine(), ());
        store.set_fuel(500_000)?;
        let instance = Linker::new(module.engine()).instantiate_and_start(&mut store, module)?;
        let tick = instance.get_typed_func::<(f32, f32, f32), u64>(&store, "philoop_tick")?;
        let memory = instance
            .get_memory(&store, "memory")
            .context("missing memory")?;
        let init = instance.get_typed_func::<u32, u32>(&store, "philoop_init")?;
        let offset = init
            .call(&mut store, rate)
            .context("processor initialization failed")? as usize;
        ensure!(
            memory.data(&store).len() == 131072 && offset <= 131072 - MAX_CONTROLS * 4,
            "invalid control layout or channel count"
        );
        for (i, c) in self.spec().controls.iter().enumerate() {
            memory.write(&mut store, offset + 4 * i, &c.default.to_le_bytes())?;
        }
        let stack = instance
            .get_global(&store, "__stack_pointer")
            .map(|g| (g, g.get(&store)));
        let initial = memory.data(&store).to_vec();
        Ok(Processor {
            program: self.clone(),
            rate: rate as f32,
            store,
            tick,
            memory,
            offset,
            initial,
            stack,
            fault: None,
        })
    }
    pub fn scheduled(&self, rate: u32, events: Vec<Event>) -> Result<Scheduled> {
        let spec = self.spec();
        Ok(Scheduled {
            processor: self.instantiate(rate)?,
            schedule: Schedule::new(spec, events)?,
            chase: true,
            gate: spec
                .controls
                .iter()
                .position(|c| c.name == "gate")
                .filter(|_| spec.kind == Kind::Instrument),
            held: false,
            frozen: false,
            sides: [1.; 2],
            lease: None,
        })
    }
}

/// A control-thread checkpoint, scoped to one artifact and sample rate.
/// The caller owns the corresponding frame and any pending automation.
#[derive(Clone)]
pub struct State {
    digest: String,
    rate: f32,
    memory: Vec<u8>,
    stack: Option<wasmi::Val>,
}

pub struct Processor {
    program: Program,
    rate: f32,
    store: Store<()>,
    tick: TypedFunc<(f32, f32, f32), u64>,
    memory: Memory,
    offset: usize,
    initial: Vec<u8>,
    stack: Option<(wasmi::Global, wasmi::Val)>,
    fault: Option<Fault>,
}
impl Processor {
    pub fn checkpoint(&self) -> Result<State> {
        ensure!(self.fault.is_none(), "cannot checkpoint faulted processor");
        Ok(State {
            digest: self.program.digest().to_owned(),
            rate: self.rate,
            memory: self.memory.data(&self.store).to_vec(),
            stack: self.stack.as_ref().map(|(g, _)| g.get(&self.store)),
        })
    }
    pub fn resume(&mut self, state: &State) -> Result<()> {
        ensure!(
            self.program.digest() == state.digest && self.rate == state.rate,
            "incompatible processor checkpoint"
        );
        if let (Some((g, _)), Some(value)) = (&self.stack, &state.stack) {
            g.set(&mut self.store, value.clone())?;
        }
        self.memory
            .data_mut(&mut self.store)
            .copy_from_slice(&state.memory);
        self.fault = None;
        Ok(())
    }
    pub fn reset(&mut self) -> Result<()> {
        self.memory
            .data_mut(&mut self.store)
            .copy_from_slice(&self.initial);
        if let Some((g, v)) = &self.stack {
            g.set(&mut self.store, v.clone())?;
        }
        self.fault = None;
        Ok(())
    }
    fn set(&mut self, index: usize, value: f32) {
        let i = self.offset + 4 * index;
        self.memory.data_mut(&mut self.store)[i..i + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn get(&self, index: usize) -> f32 {
        let i = self.offset + 4 * index;
        let bytes = &self.memory.data(&self.store)[i..i + 4];
        f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }
    fn sample(&mut self, input: [f32; 2]) -> Result<[f32; 2], Fault> {
        if let Some(f) = self.fault {
            return Err(f);
        }
        self.store
            .set_fuel(FUEL)
            .map_err(|_| Fault::ProcessorTrap)?;
        let [l, r] = if self.program.spec().kind == Kind::Instrument {
            [0.; 2]
        } else {
            input
        };
        let bits = self
            .tick
            .call(&mut self.store, (self.rate, l, r))
            .map_err(|e| match e.as_trap_code() {
                Some(wasmi::TrapCode::OutOfFuel) => Fault::ProcessorFuel,
                _ => Fault::ProcessorTrap,
            })?;
        let out = [
            f32::from_bits(bits as u32),
            f32::from_bits((bits >> 32) as u32),
        ];
        if out.iter().all(|x| x.is_finite()) {
            Ok(out)
        } else {
            Err(Fault::NonFinite)
        }
    }
    /// Events must fall inside the block. On trap the suffix is silenced
    /// and further processing requires reset.
    pub fn process(
        &mut self,
        start: u64,
        audio: &mut [[f32; 2]],
        mut events: &[Event],
    ) -> Result<()> {
        ensure!(
            audio.len() <= 1024 && events.len() <= 64 * audio.len(),
            "processor block too large"
        );
        let end = start
            .checked_add(audio.len() as u64)
            .context("block overflow")?;
        self.program.spec().check_events(events)?;
        ensure!(
            events.iter().all(|e| (start..end).contains(&e.frame)),
            "event outside block"
        );
        ensure!(
            audio.iter().flatten().all(|x| x.is_finite()),
            "non-finite input"
        );
        for i in 0..audio.len() {
            let frame = start + i as u64;
            while let Some(e) = events.first().filter(|e| e.frame == frame) {
                self.set(e.index as usize, e.value);
                events = &events[1..];
            }
            match self.sample(audio[i]) {
                Ok(y) => audio[i] = y,
                Err(f) => {
                    self.fault = Some(f);
                    audio[i..].fill([0.; 2]);
                    bail!("processor {f:?} at frame {frame}")
                }
            }
        }
        Ok(())
    }
}

// Prepared entirely on the writer. Per-control binary searches make seeking
// and replacing a long automation curve independent of elapsed time.
pub(crate) struct Schedule {
    lanes: Arc<Vec<Vec<Event>>>,
    balance: Arc<[(u64, [f32; 2])]>,
    lease: Option<Lease>,
}

// Reservations follow the object across both session rings. Admission and
// retirement happen on the writer. A swap on the render side only moves them.
#[derive(Default)]
pub(crate) struct Budget {
    instances: Arc<AtomicUsize>,
    events: Arc<AtomicUsize>,
}
struct Lease(Arc<AtomicUsize>, usize);

// Keep this usable on toolchains predating stable AtomicUsize::try_update.
pub(crate) fn reserve_budget(
    counter: &AtomicUsize,
    amount: usize,
    limit: usize,
    order: Ordering,
) -> Option<()> {
    let mut used = counter.load(order);
    loop {
        let next = used.checked_add(amount).filter(|&n| n <= limit)?;
        match counter.compare_exchange_weak(used, next, order, order) {
            Ok(_) => return Some(()),
            Err(current) => used = current,
        }
    }
}

impl Lease {
    fn reserve(counter: &Arc<AtomicUsize>, n: usize, limit: usize) -> Result<Self> {
        reserve_budget(counter, n, limit, Ordering::Relaxed)
            .context("session processor or automation budget exceeded")?;
        Ok(Self(counter.clone(), n))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, Ordering::Relaxed);
    }
}
impl Schedule {
    pub(crate) fn new(spec: &Spec, events: Vec<Event>) -> Result<Self> {
        spec.check_events(&events)?;
        let mut lanes = vec![Vec::new(); spec.controls.len()];
        for e in events {
            lanes[e.index as usize].push(e);
        }
        Ok(Self {
            lanes: Arc::new(lanes),
            balance: Arc::default(),
            lease: None,
        })
    }
    pub(crate) fn set_balance(&mut self, points: Vec<(u64, [f32; 2])>) -> Result<()> {
        ensure!(
            points.windows(2).all(|w| w[0].0 < w[1].0)
                && points
                    .iter()
                    .all(|(_, sides)| sides.iter().all(|g| (0.0..=1.0).contains(g))),
            "Invalid voice balance"
        );
        self.balance = points.into();
        Ok(())
    }
    pub(crate) fn admit(&mut self, budget: &Budget) -> Result<()> {
        self.lease = Some(Lease::reserve(
            &budget.events,
            self.lanes.iter().map(Vec::len).sum::<usize>() + self.balance.len(),
            2_000_000,
        )?);
        Ok(())
    }
}
impl Schedule {
    pub(crate) fn shared(&self) -> Self {
        Self {
            lanes: self.lanes.clone(),
            balance: self.balance.clone(),
            lease: None,
        }
    }
}
pub struct Scheduled {
    processor: Processor,
    schedule: Schedule,
    chase: bool,
    /// An instrument's note control.
    gate: Option<usize>,
    /// Since a loop point, the voice keeps its last note's controls and
    /// side until it plays its next note.
    held: bool,
    /// The route ended. The schedule plays no further.
    frozen: bool,
    /// The left and right gains of the note the voice plays.
    sides: [f32; 2],
    lease: Option<Lease>,
}
impl Scheduled {
    /// The scheduled value of control `index` at `frame`.
    fn scheduled_at(&self, index: usize, frame: u64) -> f32 {
        let lane = &self.schedule.lanes[index];
        match lane.partition_point(|e| e.frame <= frame) {
            0 => self.processor.program.spec().controls[index].default,
            n => lane[n - 1].value,
        }
    }
    pub fn with_balance(mut self, points: Vec<(u64, [f32; 2])>) -> Result<Self> {
        self.schedule.set_balance(points)?;
        Ok(self)
    }
    pub(crate) fn template(&self) -> (Program, Schedule) {
        (self.processor.program.clone(), self.schedule.shared())
    }
    pub(crate) fn checkpoint(&self) -> Result<State> {
        self.processor.checkpoint()
    }
    pub(crate) fn restore(&mut self, state: &State) {
        if self.processor.resume(state).is_err() {
            self.processor.fault = Some(Fault::ProcessorTrap);
        }
        // Re-apply current lanes, including any edits since preparation.
        self.chase = true;
        self.held = false;
        self.frozen = false;
    }
    pub(crate) fn admit(&mut self, budget: &Budget, rate: u32) -> Result<()> {
        ensure!(
            rate as f32 == self.processor.rate,
            "processor rate mismatch"
        );
        self.lease = Some(Lease::reserve(&budget.instances, 1, 64)?);
        self.schedule.admit(budget)
    }
    pub(crate) fn replace(&mut self, schedule: &mut Schedule) {
        std::mem::swap(&mut self.schedule, schedule);
        self.chase = !self.frozen;
        self.held = self.frozen;
    }
    pub(crate) fn spec(&self) -> &Spec {
        self.processor.program.spec()
    }
    pub(crate) fn fault(&self) -> Option<Fault> {
        self.processor.fault
    }
}
impl Effect for Scheduled {
    fn scheduled(&mut self) -> Option<&mut Self> {
        Some(self)
    }
    fn reset(&mut self) {
        if self.processor.reset().is_err() {
            self.processor.fault = Some(Fault::ProcessorTrap);
        }
        self.chase = true;
        self.held = false;
        self.frozen = false;
    }
    // At a loop point a held note ends, like a note-off, and its release
    // keeps its pitch, level and side until the voice plays its next note.
    // A note that sounds where the loop starts over strikes again, on a
    // fresh voice if this one was still holding. Effects follow automation.
    fn relocate(&mut self, frame: u64) {
        let Some(gate) = self.gate else {
            self.chase = true;
            return;
        };
        let holding = self.processor.get(gate) > 0.;
        if self.scheduled_at(gate, frame) > 0. {
            if holding {
                return self.reset();
            }
            self.chase = true;
            self.held = false;
        } else {
            self.processor.set(gate, 0.);
            self.held = true;
        }
    }
    // Like an all-notes-off at the end of a render, then nothing new.
    fn ring_out(&mut self) {
        if let Some(gate) = self.gate {
            self.processor.set(gate, 0.);
        }
        self.held = true;
        self.frozen = true;
    }
    fn tick(&mut self, frame: u64, input: [f32; 2]) -> [f32; 2] {
        let lanes = if self.frozen {
            &[][..]
        } else {
            &self.schedule.lanes[..]
        };
        for (i, lane) in lanes.iter().enumerate() {
            let n = lane.partition_point(|e| e.frame <= frame);
            if n == 0 {
                if self.chase {
                    self.processor
                        .set(i, self.processor.program.spec().controls[i].default);
                }
            } else if self.chase || lane[n - 1].frame == frame {
                let value = lane[n - 1].value;
                if Some(i) == self.gate && value > 0. {
                    self.held = false;
                }
                self.processor.set(i, value);
            }
        }
        self.chase = false;
        let mut out = self.processor.sample(input).unwrap_or_else(|f| {
            self.processor.fault = Some(f);
            [f32::NAN; 2]
        });
        if !self.held {
            let balance = &self.schedule.balance;
            self.sides = match balance.partition_point(|(at, _)| *at <= frame) {
                0 => [1.; 2],
                n => balance[n - 1].1,
            };
        }
        out[0] *= self.sides[0];
        out[1] *= self.sides[1];
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_checksum_cannot_admit_malformed_or_unbounded_guest() {
        let spec: Spec = serde_json::from_str(include_str!("reed.json")).unwrap();
        let recipe = Recipe::from([("adapter".to_string(), "0".repeat(64))]);
        for (suffix, reason) in [
            (&[5, 3, 1, 0, 2][..], "fixed 128 KiB"), // min two pages, no maximum
            (&[5, 4, 1, 1, 3, 3], "fixed 128 KiB"),  // too many pages
            (&[4, 4, 1, 0x70, 0, 1], "unbounded table"),
            (&[2, 1, 0], "unsupported start, imports"),
            (&[8, 1, 0], "unsupported start, imports"),
            (&[1, 1, 1], "unexpected end"),
        ] {
            let mut bytes = b"\0asm\x01\0\0\0".to_vec();
            bytes.extend_from_slice(suffix);
            let archive = json!({"format":"philoop.processor/1","spec":spec.digest(),"recipe":recipe,"wasm":STANDARD.encode(&bytes),"digest":Program::identity(&spec,&bytes,&recipe)});
            Program::verify_archive(&spec, &archive).unwrap();
            let err = Program::restore(&spec, &archive).err().unwrap();
            assert!(err.to_string().contains(reason), "{err}");
        }
    }

    #[test]
    fn leases_account_for_retired_revisions() {
        let budget = Budget::default();
        let old = Lease::reserve(&budget.events, 1_000_000, 2_000_000).unwrap();
        let _new = Lease::reserve(&budget.events, 1_000_000, 2_000_000).unwrap();
        assert!(Lease::reserve(&budget.events, 1, 2_000_000).is_err());
        drop(old);
        assert!(Lease::reserve(&budget.events, 1_000_000, 2_000_000).is_ok());
    }
}
