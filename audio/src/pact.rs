//! Shared PACT Cranelift JIT runtime, `.pact` bundle loader, and real-time
//! `session::Effect` bridges for both PACT instruments and stereo effects.
//!
//! Because `PactInstance::process` is block-size independent and deterministic
//! (NaN-canonicalized Cranelift JIT + `libm`), live `Session` playback and
//! offline `Batch` renders match bit-for-bit.
use crate::session::{Controls, Effect};
use anyhow::{ensure, Context, Result};
use pact_host::{CompiledCore, HostConfig, PactEngine, PactInstance};
use pact_spec::{Event, Manifest, PluginBundle, PluginCategory, Transport};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{Arc, OnceLock},
};

pub use pact_lang as lang;
pub use pact_spec as spec;

const MAX_BUNDLE_BYTES: usize = 32 * 1024 * 1024;

static ENGINE: OnceLock<Result<PactEngine, String>> = OnceLock::new();

/// Process-wide reusable Cranelift JIT engine + SHA-256 compiled-module cache.
pub fn shared_engine() -> Result<&'static PactEngine> {
    ENGINE
        .get_or_init(|| PactEngine::new(HostConfig::default()).map_err(|e| format!("{e:#}")))
        .as_ref()
        .map_err(|msg| anyhow::anyhow!("{msg}"))
}

/// Read, deserialize, and SHA-256 verify a `.pact` [`PluginBundle`] from disk.
pub fn load_bundle(path: &Path) -> Result<PluginBundle> {
    let meta =
        fs::metadata(path).with_context(|| format!("missing PACT bundle {}", path.display()))?;
    ensure!(
        meta.len() <= MAX_BUNDLE_BYTES as u64,
        "PACT bundle {} exceeds {MAX_BUNDLE_BYTES} byte limit",
        path.display()
    );
    let bytes = fs::read(path).with_context(|| format!("failed reading {}", path.display()))?;
    let bundle: PluginBundle = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid PACT bundle JSON in {}", path.display()))?;
    bundle
        .decode_wasm()
        .map_err(|e| anyhow::anyhow!("corrupt PACT bundle {}: {e}", path.display()))?;
    Ok(bundle)
}

/// Apply optional saved `state` and `params` map (by OAC key or numeric ID string)
/// onto a live [`PactInstance`].
pub fn apply_spec_state(
    inst: &mut PactInstance,
    state: Option<&Value>,
    params: Option<&Value>,
) -> Result<()> {
    if let Some(s) = state.filter(|v| !v.is_null()) {
        inst.set_state(s)?;
    }
    if let Some(map) = params.and_then(Value::as_object) {
        for (k, v) in map {
            let num = if let Some(f) = v.as_f64() {
                f
            } else if let Some(b) = v.as_bool() {
                if b {
                    1.0
                } else {
                    0.0
                }
            } else {
                continue;
            };
            if inst.manifest().param_by_key(k).is_some() {
                inst.set_param_by_key(k, num)?;
            } else if let Ok(id) = k.parse::<u32>() {
                if inst.manifest().param_by_id(id).is_some() {
                    inst.set_param(id, num)?;
                }
            }
        }
    }
    Ok(())
}

/// Apply a bundle's baked `default_state` (if present) before applying optional
/// song-level `state` and `params` overrides onto a live [`PactInstance`].
pub fn apply_bundle_and_spec_state(
    inst: &mut PactInstance,
    bundle: &PluginBundle,
    state: Option<&Value>,
    params: Option<&Value>,
) -> Result<()> {
    if let Some(default_state) = bundle.default_state.as_ref().filter(|v| !v.is_null()) {
        inst.set_state(default_state)?;
    }
    apply_spec_state(inst, state, params)
}

/// Inspect a `.pact` bundle's OAC manifest, current params, structured JSON state,
/// and bundled modular Views.
pub fn inspect_bundle(
    bundle: &PluginBundle,
    state: Option<&Value>,
    params: Option<&Value>,
) -> Result<Value> {
    let compiled = shared_engine()?.compile_bundle(bundle)?;
    let mut inst = compiled.instantiate(48_000.0, 128, None, None)?;
    apply_bundle_and_spec_state(&mut inst, bundle, state, params)?;
    let current_state = inst.get_state()?;
    let mut param_values = serde_json::Map::new();
    let specs = bundle.manifest.params.clone();
    for p in &specs {
        let val = inst.get_param(p.id)?;
        let display = inst.format_param(p.id, val)?;
        param_values.insert(
            p.key.clone(),
            json!({
                "id": p.id,
                "name": p.name,
                "group": p.group,
                "unit": p.unit,
                "kind": p.kind,
                "min": p.min,
                "max": p.max,
                "default": p.default,
                "value": val,
                "display": display,
            }),
        );
    }
    Ok(json!({
        "format": "pact",
        "redistributable": bundle.redistributable,
        "wasm_sha256": bundle.wasm_sha256,
        "manifest": &bundle.manifest,
        "params": Value::Object(param_values),
        "state": current_state,
        "views": bundle.views,
        "has_source": bundle.source.is_some(),
    }))
}

/// Execute a semantic OAC/PACT tool against a bundle's current state and return
/// `(tool_reply, updated_state, updated_params_map)`.
pub fn invoke_bundle_tool(
    bundle: &PluginBundle,
    state: Option<&Value>,
    params: Option<&Value>,
    tool_name: &str,
    args: &Value,
) -> Result<(Value, Value, serde_json::Map<String, Value>)> {
    let compiled = shared_engine()?.compile_bundle(bundle)?;
    let mut inst = compiled.instantiate(48_000.0, 128, None, None)?;
    apply_bundle_and_spec_state(&mut inst, bundle, state, params)?;
    let reply = inst.invoke_tool(tool_name, args)?;
    let next_state = inst.get_state()?;
    let mut next_params = serde_json::Map::new();
    let specs = inst.manifest().params.clone();
    for p in &specs {
        let val = inst.get_param(p.id)?;
        next_params.insert(p.key.clone(), json!(val));
    }
    Ok((reply, next_state, next_params))
}

/// Scheduled sample-accurate PACT timeline event (absolute song frame).
#[derive(Debug, Clone, Copy)]
pub struct TimelineEvent {
    pub frame: u64,
    pub event: Event,
}

/// Convert a score/graph `events` JSON array (`{"frame": u64, "midi": [status, d1, d2], "note_id": ...}`)
/// into sorted [`TimelineEvent`]s, ordering `NoteOff` before `NoteOn` on identical frames.
pub fn parse_midi_events(raw_events: &Value) -> Result<Vec<TimelineEvent>> {
    let Some(items) = raw_events.as_array() else {
        return Ok(Vec::new());
    };
    let mut note_ids: BTreeMap<String, i32> = BTreeMap::new();
    let mut next_nid = 1i32;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let frame = item["frame"].as_u64().context("PACT event missing frame")?;
        let Some(midi) = item.get("midi").and_then(Value::as_array) else {
            continue;
        };
        if midi.len() < 3 {
            continue;
        }
        let status = midi[0].as_u64().context("invalid midi status")? as u8;
        let d1 = (midi[1].as_u64().context("invalid midi data1")? as u8) & 0x7F;
        let d2 = (midi[2].as_u64().context("invalid midi data2")? as u8) & 0x7F;
        let kind = status & 0xF0;
        let ch = status & 0x0F;
        let note_id = match item.get("note_id") {
            Some(Value::Number(n)) => n.as_i64().unwrap_or(-1) as i32,
            Some(Value::String(s)) => *note_ids.entry(s.clone()).or_insert_with(|| {
                let id = next_nid;
                next_nid = next_nid.saturating_add(1);
                id
            }),
            _ => -1,
        };
        match kind {
            0x90 if d2 > 0 => out.push(TimelineEvent {
                frame,
                event: Event::NoteOn {
                    frame: 0,
                    channel: ch,
                    key: d1,
                    note_id,
                    velocity: f64::from(d2) / 127.0,
                },
            }),
            0x80 | 0x90 => out.push(TimelineEvent {
                frame,
                event: Event::NoteOff {
                    frame: 0,
                    channel: ch,
                    key: d1,
                    note_id,
                    velocity: f64::from(d2) / 127.0,
                },
            }),
            0xB0 => out.push(TimelineEvent {
                frame,
                event: Event::MidiCc {
                    frame: 0,
                    channel: ch,
                    cc: d1,
                    value: f64::from(d2) / 127.0,
                },
            }),
            0xE0 => {
                let raw14 = (i32::from(d2) << 7) | i32::from(d1);
                out.push(TimelineEvent {
                    frame,
                    event: Event::PitchBend {
                        frame: 0,
                        channel: ch,
                        value: f64::from(raw14 - 8192) / 8192.0,
                    },
                });
            }
            _ => {}
        }
    }
    sort_timeline_events(&mut out);
    Ok(out)
}

pub fn sort_timeline_events(events: &mut [TimelineEvent]) {
    events.sort_by_key(|te| {
        let priority = match te.event {
            Event::NoteOff { .. } | Event::NoteChoke { .. } => 0u8,
            Event::ParamChange { .. } | Event::PitchBend { .. } | Event::MidiCc { .. } => 1u8,
            Event::NoteOn { .. } => 2u8,
            Event::NoteExpression { .. } => 3u8,
        };
        (te.frame, priority)
    });
}

fn param_table(manifest: &Manifest) -> (BTreeMap<String, usize>, Vec<u32>) {
    let mut names = BTreeMap::new();
    let mut ids = Vec::new();
    for p in &manifest.params {
        if !p.readonly {
            let idx = ids.len();
            ids.push(p.id);
            names.insert(p.key.clone(), idx);
        }
    }
    (names, ids)
}

const INSTRUMENT_CHUNK: usize = 64;

fn with_event_frame(ev: Event, frame: u32) -> Event {
    match ev {
        Event::NoteOn {
            channel,
            key,
            note_id,
            velocity,
            ..
        } => Event::NoteOn {
            frame,
            channel,
            key,
            note_id,
            velocity,
        },
        Event::NoteOff {
            channel,
            key,
            note_id,
            velocity,
            ..
        } => Event::NoteOff {
            frame,
            channel,
            key,
            note_id,
            velocity,
        },
        Event::NoteChoke {
            channel,
            key,
            note_id,
            ..
        } => Event::NoteChoke {
            frame,
            channel,
            key,
            note_id,
        },
        Event::ParamChange { id, value, .. } => Event::ParamChange { frame, id, value },
        Event::MidiCc {
            channel, cc, value, ..
        } => Event::MidiCc {
            frame,
            channel,
            cc,
            value,
        },
        Event::PitchBend { channel, value, .. } => Event::PitchBend {
            frame,
            channel,
            value,
        },
        Event::NoteExpression {
            channel,
            expression,
            note_id,
            value,
            ..
        } => Event::NoteExpression {
            frame,
            channel,
            expression,
            note_id,
            value,
        },
    }
}

/// Blueprint kept by `session::context` so PACT effects can be instantiated off
/// the audio thread for contextual seek preparation without touching disk.
#[derive(Clone)]
pub(crate) struct PactEffectBlueprint {
    compiled: Arc<CompiledCore>,
    sample_rate: u32,
    default_state: Option<Value>,
    initial_state: Option<Value>,
    initial_params: Option<Value>,
    tempo: f64,
    bypassed: bool,
}

impl PactEffectBlueprint {
    pub(crate) fn instantiate(&self) -> Result<PactEffect> {
        let mut inst =
            self.compiled
                .instantiate(f64::from(self.sample_rate), 128, Some(2), Some(2))?;
        if let Some(ds) = self.default_state.as_ref().filter(|v| !v.is_null()) {
            inst.set_state(ds)?;
        }
        apply_spec_state(
            &mut inst,
            self.initial_state.as_ref(),
            self.initial_params.as_ref(),
        )?;
        let (control_names, control_ids) = param_table(inst.manifest());
        Ok(PactEffect {
            inst,
            blueprint: self.clone(),
            bypassed: self.bypassed,
            control_names,
            control_ids,
            transport: Transport {
                playing: true,
                tempo: self.tempo,
                ..Transport::default()
            },
        })
    }
}

pub(crate) struct PactEffectSnapshot {
    memory: Vec<u8>,
}

/// Real-time safe stereo PACT effect plugged directly into `session::Session`.
pub struct PactEffect {
    inst: PactInstance,
    blueprint: PactEffectBlueprint,
    bypassed: bool,
    control_names: BTreeMap<String, usize>,
    control_ids: Vec<u32>,
    transport: Transport,
}

impl PactEffect {
    pub fn open(
        bundle: &PluginBundle,
        sample_rate: u32,
        state: Option<&Value>,
        params: Option<&Value>,
        tempo: f64,
        bypassed: bool,
    ) -> Result<Self> {
        ensure!(
            bundle.manifest.category != PluginCategory::Instrument,
            "PACT bundle {:?} is an instrument, not a mixer effect",
            bundle.manifest.name
        );
        let compiled = shared_engine()?.compile_bundle(bundle)?;
        let blueprint = PactEffectBlueprint {
            compiled,
            sample_rate,
            default_state: bundle.default_state.clone(),
            initial_state: state.cloned(),
            initial_params: params.cloned(),
            tempo,
            bypassed,
        };
        blueprint.instantiate()
    }

    pub(crate) fn snapshot_bytes(&self) -> usize {
        self.inst.snapshot_len()
    }

    pub(crate) fn blueprint(&self) -> PactEffectBlueprint {
        self.blueprint.clone()
    }

    pub(crate) fn capture_snapshot(&self) -> PactEffectSnapshot {
        PactEffectSnapshot {
            memory: self.inst.snapshot_memory(),
        }
    }

    pub(crate) fn restore_snapshot(&mut self, snap: &PactEffectSnapshot) {
        self.inst.restore_memory(&snap.memory);
    }
}

impl Controls for PactEffect {
    fn names(&self) -> BTreeMap<String, usize> {
        self.control_names.clone()
    }

    fn set(&mut self, index: usize, value: f32, _ramp: u32) {
        if let Some(&id) = self.control_ids.get(index) {
            let _ = self.inst.set_param(id, f64::from(value));
        }
    }
}

impl Effect for PactEffect {
    fn tick(&mut self, position: u64, input: [f32; 2]) -> [f32; 2] {
        if self.bypassed || self.inst.fault().is_some() {
            return input;
        }
        let in_l = [input[0]];
        let in_r = [input[1]];
        let mut out_l = [0.0f32];
        let mut out_r = [0.0f32];
        self.transport.sample_pos = position as i64;
        if self
            .inst
            .process(
                &[&in_l, &in_r],
                &mut [&mut out_l, &mut out_r],
                1,
                &[],
                &self.transport,
            )
            .is_ok()
        {
            [out_l[0], out_r[0]]
        } else {
            [0.0, 0.0]
        }
    }

    fn reset(&mut self) {
        let _ = self.inst.reset();
    }

    fn controls(&mut self) -> Option<&mut dyn Controls> {
        Some(self)
    }
}

/// Blueprint kept by `session::context` so PACT instruments can be instantiated
/// off the audio thread for contextual seek preparation without touching disk.
#[derive(Clone)]
pub(crate) struct PactInstrumentBlueprint {
    compiled: Arc<CompiledCore>,
    sample_rate: u32,
    events: Arc<Vec<TimelineEvent>>,
    default_state: Option<Value>,
    initial_state: Option<Value>,
    initial_params: Option<Value>,
    tempo: f64,
}

impl PactInstrumentBlueprint {
    pub(crate) fn instantiate(&self) -> Result<PactInstrument> {
        let mut inst =
            self.compiled
                .instantiate(f64::from(self.sample_rate), 128, Some(0), Some(2))?;
        if let Some(ds) = self.default_state.as_ref().filter(|v| !v.is_null()) {
            inst.set_state(ds)?;
        }
        apply_spec_state(
            &mut inst,
            self.initial_state.as_ref(),
            self.initial_params.as_ref(),
        )?;
        let (control_names, control_ids) = param_table(inst.manifest());
        Ok(PactInstrument {
            inst,
            blueprint: self.clone(),
            events: self.events.clone(),
            cursor: 0,
            ringing: false,
            held: Vec::with_capacity(64),
            frame_events: Vec::with_capacity(64),
            buf_l: [0.0; INSTRUMENT_CHUNK],
            buf_r: [0.0; INSTRUMENT_CHUNK],
            buf_start: 0,
            buf_len: 0,
            buf_pos: 0,
            control_names,
            control_ids,
            transport: Transport {
                playing: true,
                tempo: self.tempo,
                ..Transport::default()
            },
        })
    }
}

pub(crate) struct PactInstrumentSnapshot {
    memory: Vec<u8>,
    cursor: usize,
    ringing: bool,
    held: Vec<(u8, u8, i32)>,
    buf_l: [f32; INSTRUMENT_CHUNK],
    buf_r: [f32; INSTRUMENT_CHUNK],
    buf_start: u64,
    buf_len: usize,
    buf_pos: usize,
}

/// Real-time safe polyphonic PACT instrument plugged directly onto a channel bus
/// in `session::Session`, rendering in 64-frame Wasm blocks for high-speed live
/// playback and fast contextual seeks while staying bit-identical to Batch.
pub struct PactInstrument {
    inst: PactInstance,
    blueprint: PactInstrumentBlueprint,
    events: Arc<Vec<TimelineEvent>>,
    cursor: usize,
    ringing: bool,
    held: Vec<(u8, u8, i32)>,
    frame_events: Vec<Event>,
    buf_l: [f32; INSTRUMENT_CHUNK],
    buf_r: [f32; INSTRUMENT_CHUNK],
    buf_start: u64,
    buf_len: usize,
    buf_pos: usize,
    control_names: BTreeMap<String, usize>,
    control_ids: Vec<u32>,
    transport: Transport,
}

impl PactInstrument {
    pub fn open(
        bundle: &PluginBundle,
        sample_rate: u32,
        mut events: Vec<TimelineEvent>,
        state: Option<&Value>,
        params: Option<&Value>,
        tempo: f64,
    ) -> Result<Self> {
        ensure!(
            bundle.manifest.category == PluginCategory::Instrument,
            "PACT bundle {:?} is not an instrument",
            bundle.manifest.name
        );
        sort_timeline_events(&mut events);
        let compiled = shared_engine()?.compile_bundle(bundle)?;
        let blueprint = PactInstrumentBlueprint {
            compiled,
            sample_rate,
            events: Arc::new(events),
            default_state: bundle.default_state.clone(),
            initial_state: state.cloned(),
            initial_params: params.cloned(),
            tempo,
        };
        blueprint.instantiate()
    }

    pub(crate) fn snapshot_bytes(&self) -> usize {
        self.inst.snapshot_len() + std::mem::size_of::<PactInstrumentSnapshot>()
    }

    pub(crate) fn blueprint(&self) -> PactInstrumentBlueprint {
        self.blueprint.clone()
    }

    pub(crate) fn capture_snapshot(&self) -> PactInstrumentSnapshot {
        PactInstrumentSnapshot {
            memory: self.inst.snapshot_memory(),
            cursor: self.cursor,
            ringing: self.ringing,
            held: self.held.clone(),
            buf_l: self.buf_l,
            buf_r: self.buf_r,
            buf_start: self.buf_start,
            buf_len: self.buf_len,
            buf_pos: self.buf_pos,
        }
    }

    pub(crate) fn restore_snapshot(&mut self, snap: &PactInstrumentSnapshot) {
        self.inst.restore_memory(&snap.memory);
        self.cursor = snap.cursor;
        self.ringing = snap.ringing;
        self.held.clear();
        for &h in &snap.held {
            if self.held.len() < self.held.capacity() {
                self.held.push(h);
            }
        }
        self.frame_events.clear();
        self.buf_l = snap.buf_l;
        self.buf_r = snap.buf_r;
        self.buf_start = snap.buf_start;
        self.buf_len = snap.buf_len;
        self.buf_pos = snap.buf_pos;
    }

    fn render_chunk(&mut self, position: u64) -> bool {
        let chunk_end = position.saturating_add(INSTRUMENT_CHUNK as u64);
        if !self.ringing {
            self.frame_events.clear();
            while let Some(te) = self.events.get(self.cursor) {
                if te.frame >= chunk_end {
                    break;
                }
                if te.frame >= position {
                    match te.event {
                        Event::NoteOn {
                            channel,
                            key,
                            note_id,
                            ..
                        } => {
                            if self.held.len() < self.held.capacity() {
                                self.held.push((channel, key, note_id));
                            }
                        }
                        Event::NoteOff {
                            channel,
                            key,
                            note_id,
                            ..
                        }
                        | Event::NoteChoke {
                            channel,
                            key,
                            note_id,
                            ..
                        } => {
                            self.held.retain(|&(c, k, nid)| {
                                if note_id >= 0 {
                                    nid != note_id
                                } else {
                                    !(c == channel && k == key)
                                }
                            });
                        }
                        _ => {}
                    }
                    let offset = (te.frame - position) as u32;
                    if self.frame_events.len() < self.frame_events.capacity() {
                        self.frame_events.push(with_event_frame(te.event, offset));
                    }
                }
                self.cursor += 1;
            }
        }

        self.transport.sample_pos = position as i64;
        let ok = self
            .inst
            .process(
                &[],
                &mut [&mut self.buf_l[..], &mut self.buf_r[..]],
                INSTRUMENT_CHUNK,
                &self.frame_events,
                &self.transport,
            )
            .is_ok();
        if self.ringing {
            self.frame_events.clear();
        }
        if ok {
            self.buf_start = position;
            self.buf_len = INSTRUMENT_CHUNK;
            self.buf_pos = 0;
        } else {
            self.buf_len = 0;
            self.buf_pos = 0;
        }
        ok
    }
}

impl Controls for PactInstrument {
    fn names(&self) -> BTreeMap<String, usize> {
        self.control_names.clone()
    }

    fn set(&mut self, index: usize, value: f32, _ramp: u32) {
        if let Some(&id) = self.control_ids.get(index) {
            let _ = self.inst.set_param(id, f64::from(value));
        }
    }
}

impl Effect for PactInstrument {
    fn tick(&mut self, position: u64, input: [f32; 2]) -> [f32; 2] {
        if self.inst.fault().is_some() {
            return input;
        }
        if (self.buf_pos >= self.buf_len || self.buf_start + self.buf_pos as u64 != position)
            && !self.render_chunk(position)
        {
            return input;
        }
        let out = [self.buf_l[self.buf_pos], self.buf_r[self.buf_pos]];
        self.buf_pos += 1;
        [input[0] + out[0], input[1] + out[1]]
    }

    fn reset(&mut self) {
        let _ = self.inst.reset();
        self.cursor = 0;
        self.ringing = false;
        self.held.clear();
        self.frame_events.clear();
        self.buf_len = 0;
        self.buf_pos = 0;
    }

    fn relocate(&mut self, position: u64) {
        self.ringing = false;
        self.frame_events.clear();
        self.buf_len = 0;
        self.buf_pos = 0;
        self.cursor = self.events.partition_point(|te| te.frame < position);
    }

    fn ring_out(&mut self) {
        self.ringing = true;
        self.buf_len = 0;
        self.buf_pos = 0;
        self.frame_events.clear();
        for (channel, key, note_id) in self.held.drain(..) {
            if self.frame_events.len() < self.frame_events.capacity() {
                self.frame_events.push(Event::NoteOff {
                    frame: 0,
                    channel,
                    key,
                    note_id,
                    velocity: 0.0,
                });
            }
        }
    }

    fn controls(&mut self) -> Option<&mut dyn Controls> {
        Some(self)
    }
}
