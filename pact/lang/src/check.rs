//! Semantic checking, type validation, Manifest/ViewSpec synthesis, and
//! deterministic linear-memory layout for PACT DSP programs.
use crate::{
    ast::*,
    diag::{Diagnostic, SourceMap, Span},
};
use pact_spec::{
    BusSpec, Capabilities, ControlKind, ControlSize, Emphasis, LayoutKind, Manifest, ParamKind,
    ParamSpec, PluginCategory, TelemetrySpec, ToolSpec, ViewNode, ViewSpec, VisualizerKind,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

pub const HEADER_BYTES: u32 = 64;
pub const VOICE_HEADER_BYTES: u32 = 32;
pub const MAX_VOICES: u32 = 64;
pub const MAX_DELAY_CAP: u32 = 262_144; // 1 MiB per delay line
pub const MAX_ARRAY_LEN: u32 = 65_536;
pub const MAX_STATIC_MEM: u32 = 8 * 1024 * 1024; // 8 MiB ceiling for static state/voices

/// Byte offsets inside the fixed 64-byte engine header at linear memory address 0.
pub mod header {
    pub const SAMPLE_RATE_F64: u32 = 0;
    pub const SAMPLE_RATE_F32: u32 = 8;
    pub const INV_SAMPLE_RATE_F32: u32 = 12;
    pub const MAX_BLOCK: u32 = 16;
    pub const IN_CHANNELS: u32 = 20;
    pub const OUT_CHANNELS: u32 = 24;
    pub const RNG_STATE: u32 = 28;
    pub const PLAYING: u32 = 32;
    pub const TEMPO: u32 = 36;
    pub const BEAT: u32 = 40;
    pub const PITCH_BEND_ST: u32 = 44;
    pub const BIRTH_COUNTER: u32 = 48;
}

/// Relative byte offsets inside each voice slot.
pub mod voice_hdr {
    pub const ACTIVE: u32 = 0;
    pub const GATE: u32 = 4;
    pub const KEY: u32 = 8;
    pub const NOTE_ID: u32 = 12;
    pub const BASE_HZ: u32 = 16;
    pub const VELOCITY: u32 = 20;
    pub const AGE_SEC: u32 = 24;
    pub const BIRTH_SEQ: u32 = 28;
}

#[derive(Debug, Clone)]
pub struct CheckedParam {
    pub decl: ParamDecl,
    pub id: u32,
    pub offset: u32,
}

#[derive(Debug, Clone)]
pub struct CheckedTelemetry {
    pub decl: TelemetryDecl,
    pub id: u32,
    pub offset: u32,
}

#[derive(Debug, Clone)]
pub struct CheckedField {
    pub decl: FieldDecl,
    pub offset: u32, // absolute for state fields; relative to voice_ptr for voice fields
    pub size: u32,
}

#[derive(Debug, Clone)]
pub struct CheckedTool {
    pub decl: ToolDecl,
    pub name_offset: u32,
    pub reply_offset: u32,
    pub reply_bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct DataBlob {
    pub offset: u32,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct UsedFeatures {
    pub math_imports: BTreeSet<&'static str>,
    pub polyblep: bool,
    pub svf: bool,
    pub onepole: bool,
    pub biquad: bool,
    pub adsr: bool,
    pub smooth: bool,
    pub env_follower: bool,
    pub delay: bool,
    pub allpass: bool,
    pub noise: bool,
    pub arg_parser: bool,
}

#[derive(Debug, Clone)]
pub struct CheckedProgram {
    pub program: Program,
    pub manifest: Manifest,
    pub manifest_bytes: Vec<u8>,
    pub manifest_offset: u32,
    pub views: Vec<ViewSpec>,

    pub params: Vec<CheckedParam>,
    pub param_by_name: BTreeMap<String, usize>,
    pub telemetry: Vec<CheckedTelemetry>,
    pub telemetry_by_name: BTreeMap<String, usize>,
    pub state_fields: Vec<CheckedField>,
    pub state_by_name: BTreeMap<String, usize>,

    pub voice_count: u32,
    pub voice_stride: u32,
    pub voice_fields: Vec<CheckedField>,
    pub voice_by_name: BTreeMap<String, usize>,
    pub voice_adsr_offsets: Vec<u32>,

    pub process_fn: Option<usize>, // index into program.functions
    pub helper_fns: Vec<usize>,    // indices into program.functions
    pub fn_by_name: BTreeMap<String, usize>,

    pub tools: Vec<CheckedTool>,
    pub arg_patterns: BTreeMap<String, (u32, u32)>, // key -> (offset, byte_len) for `"key":`
    pub data_blobs: Vec<DataBlob>,

    pub params_base: u32,
    pub telemetry_base: u32,
    pub state_base: u32,
    pub voices_base: u32,
    pub dynamic_end: u32, // reset zeros [state_base..dynamic_end]
    pub io_base: u32,
    pub initial_pages: u32,

    pub used: UsedFeatures,
}

fn align_up(v: u32, align: u32) -> u32 {
    let m = align - 1;
    (v + m) & !m
}

pub fn field_size(ty: &FieldType) -> Result<u32, String> {
    match ty {
        FieldType::F32 | FieldType::I32 | FieldType::Bool => Ok(4),
        FieldType::ArrayF32(n) => {
            if *n == 0 || *n > MAX_ARRAY_LEN {
                return Err(format!("array length {n} must be in 1..={MAX_ARRAY_LEN}"));
            }
            Ok(n * 4)
        }
        FieldType::Dsp(d) => match d {
            DspType::Svf => Ok(8),
            DspType::OnePole => Ok(4),
            DspType::Biquad => Ok(8),
            DspType::Adsr => Ok(16),
            DspType::Smooth => Ok(8),
            DspType::EnvFollower => Ok(4),
            DspType::Delay(cap) | DspType::Allpass(cap) => {
                if *cap < 2 || *cap > MAX_DELAY_CAP {
                    return Err(format!(
                        "delay/allpass capacity {cap} must be in 2..={MAX_DELAY_CAP}"
                    ));
                }
                Ok(8 + cap * 4)
            }
        },
    }
}

pub fn param_value_type(kind: ParamKind) -> ValueType {
    match kind {
        ParamKind::Float => ValueType::F32,
        ParamKind::Int | ParamKind::Enum => ValueType::I32,
        ParamKind::Bool => ValueType::Bool,
    }
}

pub fn check(program: Program, map: &SourceMap<'_>) -> Result<CheckedProgram, Vec<Diagnostic>> {
    let mut checker = Checker {
        map,
        errors: Vec::new(),
        used: UsedFeatures::default(),
        arg_keys: BTreeSet::new(),
    };
    checker.run(program)
}

struct Checker<'a> {
    map: &'a SourceMap<'a>,
    errors: Vec<Diagnostic>,
    used: UsedFeatures,
    arg_keys: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContextKind {
    Helper,
    Process,
    VoiceOnNote,
    VoiceRender,
    Tool,
}

impl<'a> Checker<'a> {
    fn error(&mut self, span: Span, msg: impl Into<String>, suggestion: Option<String>) {
        self.errors.push(self.map.diag(span, msg, suggestion));
    }

    fn run(&mut self, program: Program) -> Result<CheckedProgram, Vec<Diagnostic>> {
        // 1. Validate plugin header & entry points.
        let is_instrument = program.plugin.category == PluginCategory::Instrument;
        let in_ch = program
            .plugin
            .inputs
            .unwrap_or(if is_instrument { 0 } else { 2 });
        let out_ch = program.plugin.outputs.unwrap_or(2);
        if in_ch != 0 && in_ch != 2 {
            self.error(
                program.plugin.span,
                format!("inputs must be 0 or 2 in OpenPlug lang v1, got {in_ch}"),
                Some("use `inputs: 0` for instruments or `inputs: 2` for stereo effects".into()),
            );
        }
        if out_ch != 2 {
            self.error(
                program.plugin.span,
                format!("outputs must be 2 (stereo) in OpenPlug lang v1, got {out_ch}"),
                Some("set `outputs: 2` or omit `outputs`".into()),
            );
        }

        let voice_count = if is_instrument {
            let v = program.plugin.voices.unwrap_or(8);
            if v == 0 || v > MAX_VOICES {
                self.error(
                    program.plugin.span,
                    format!("`voices` must be in 1..={MAX_VOICES}, got {v}"),
                    None,
                );
            }
            v.clamp(1, MAX_VOICES)
        } else {
            if let Some(vb) = &program.voice {
                self.error(
                    vb.span,
                    "`voice` blocks are only allowed when `kind: instrument`",
                    Some("change `kind: instrument` in `plugin { ... }`".into()),
                );
            }
            0
        };

        // 2. Index functions & locate optional `process`.
        let mut fn_by_name = BTreeMap::new();
        let mut process_fn = None;
        let mut helper_fns = Vec::new();
        for (i, f) in program.functions.iter().enumerate() {
            if fn_by_name.insert(f.name.clone(), i).is_some() {
                self.error(f.span, format!("duplicate function `{}`", f.name), None);
            }
            if f.name == "process" {
                process_fn = Some(i);
                if f.params.len() != 2
                    || f.params[0].ty != ValueType::F32
                    || f.params[1].ty != ValueType::F32
                    || f.ret != ValueType::Stereo
                {
                    self.error(
                        f.span,
                        "`process` must have signature `fn process(l: f32, r: f32) -> (f32, f32)`",
                        None,
                    );
                }
            } else {
                helper_fns.push(i);
            }
        }

        if is_instrument && program.voice.is_none() && process_fn.is_none() {
            self.error(
                program.plugin.span,
                "instrument plugin must define a `voice { fn render(note: Note) -> (f32, f32) { ... } }` block",
                None,
            );
        }
        if !is_instrument && process_fn.is_none() {
            self.error(
                program.plugin.span,
                "effect plugin must define `fn process(l: f32, r: f32) -> (f32, f32)`",
                None,
            );
        }

        if let Some(vb) = &program.voice {
            if vb.render.params.len() != 1
                || vb.render.params[0].ty != ValueType::Note
                || vb.render.ret != ValueType::Stereo
            {
                self.error(
                    vb.render.span,
                    "`voice::render` must have signature `fn render(note: Note) -> (f32, f32)`",
                    None,
                );
            }
            if let Some(on_note) = &vb.on_note {
                if on_note.params.len() != 1
                    || on_note.params[0].ty != ValueType::Note
                    || on_note.ret != ValueType::Unit
                {
                    self.error(
                        on_note.span,
                        "`voice::on_note` must have signature `fn on_note(note: Note)`",
                        None,
                    );
                }
            }
        }

        // 3. Lay out params, telemetry, state, voices.
        let mut cursor = HEADER_BYTES;
        let params_base = align_up(cursor, 8);
        cursor = params_base;
        let mut params = Vec::new();
        let mut param_by_name = BTreeMap::new();
        for (i, p) in program.params.iter().enumerate() {
            if p.min >= p.max {
                self.error(
                    p.span,
                    format!(
                        "parameter `{}` min ({}) must be < max ({})",
                        p.name, p.min, p.max
                    ),
                    None,
                );
            }
            if p.default < p.min || p.default > p.max {
                self.error(
                    p.span,
                    format!(
                        "parameter `{}` default ({}) is outside {}..{}",
                        p.name, p.default, p.min, p.max
                    ),
                    None,
                );
            }
            if p.curve == pact_spec::ParamCurve::Log && p.min <= 0.0 {
                self.error(
                    p.span,
                    format!("logarithmic parameter `{}` must have min > 0", p.name),
                    Some("use `linear` or `exp`, or raise the minimum above 0".into()),
                );
            }
            if param_by_name.insert(p.name.clone(), i).is_some() {
                self.error(p.span, format!("duplicate parameter `{}`", p.name), None);
            }
            params.push(CheckedParam {
                decl: p.clone(),
                id: (i + 1) as u32,
                offset: cursor,
            });
            cursor += 8;
        }

        let telemetry_base = align_up(cursor, 4);
        cursor = telemetry_base;
        let mut telemetry = Vec::new();
        let mut telemetry_by_name = BTreeMap::new();
        for (i, t) in program.telemetry.iter().enumerate() {
            if t.len == 0 || t.len > 4096 {
                self.error(
                    t.span,
                    format!(
                        "telemetry `{}` length {} must be in 1..=4096",
                        t.name, t.len
                    ),
                    None,
                );
            }
            if telemetry_by_name.insert(t.name.clone(), i).is_some() {
                self.error(t.span, format!("duplicate telemetry `{}`", t.name), None);
            }
            telemetry.push(CheckedTelemetry {
                decl: t.clone(),
                id: i as u32,
                offset: cursor,
            });
            cursor += t.len.clamp(1, 4096) * 4;
        }

        let state_base = align_up(cursor, 8);
        cursor = state_base;
        let mut state_fields = Vec::new();
        let mut state_by_name = BTreeMap::new();
        for (i, f) in program.state.iter().enumerate() {
            if state_by_name.insert(f.name.clone(), i).is_some() {
                self.error(f.span, format!("duplicate state field `{}`", f.name), None);
            }
            if param_by_name.contains_key(&f.name) {
                self.error(
                    f.span,
                    format!(
                        "state field `{}` conflicts with parameter of the same name",
                        f.name
                    ),
                    None,
                );
            }
            let sz = match field_size(&f.ty) {
                Ok(s) => s,
                Err(msg) => {
                    self.error(f.span, msg, None);
                    4
                }
            };
            self.mark_dsp_type(&f.ty);
            cursor = align_up(cursor, 4);
            state_fields.push(CheckedField {
                decl: f.clone(),
                offset: cursor,
                size: sz,
            });
            cursor += sz;
        }

        let voices_base = align_up(cursor, 8);
        let mut voice_fields = Vec::new();
        let mut voice_by_name = BTreeMap::new();
        let mut voice_adsr_offsets = Vec::new();
        let mut voice_stride = VOICE_HEADER_BYTES;
        if let Some(vb) = &program.voice {
            for (i, f) in vb.fields.iter().enumerate() {
                if voice_by_name.insert(f.name.clone(), i).is_some() {
                    self.error(f.span, format!("duplicate voice field `{}`", f.name), None);
                }
                if param_by_name.contains_key(&f.name) || state_by_name.contains_key(&f.name) {
                    self.error(
                        f.span,
                        format!(
                            "voice field `{}` conflicts with an existing parameter or state field",
                            f.name
                        ),
                        None,
                    );
                }
                let sz = match field_size(&f.ty) {
                    Ok(s) => s,
                    Err(msg) => {
                        self.error(f.span, msg, None);
                        4
                    }
                };
                self.mark_dsp_type(&f.ty);
                voice_stride = align_up(voice_stride, 4);
                if matches!(f.ty, FieldType::Dsp(DspType::Adsr)) {
                    voice_adsr_offsets.push(voice_stride);
                }
                voice_fields.push(CheckedField {
                    decl: f.clone(),
                    offset: voice_stride,
                    size: sz,
                });
                voice_stride += sz;
            }
            voice_stride = align_up(voice_stride, 8);
            cursor = voices_base.saturating_add(voice_stride.saturating_mul(voice_count));
        }
        let dynamic_end = align_up(cursor, 8);
        if dynamic_end > MAX_STATIC_MEM {
            self.error(
                program.plugin.span,
                format!(
                    "plugin static state + voices require {dynamic_end} bytes, exceeding limit {MAX_STATIC_MEM}"
                ),
                Some("reduce `voices` count or `Delay(N)` / array capacities".into()),
            );
        }

        // 4. Validate field initializers & all function/voice/tool bodies.
        let env = TypeEnv {
            params: &params,
            param_by_name: &param_by_name,
            telemetry: &telemetry,
            telemetry_by_name: &telemetry_by_name,
            state_fields: &state_fields,
            state_by_name: &state_by_name,
            voice_fields: &voice_fields,
            voice_by_name: &voice_by_name,
            functions: &program.functions,
            fn_by_name: &fn_by_name,
        };

        for f in &state_fields {
            if let Some(init) = &f.decl.init {
                self.check_field_init(&env, &f.decl, init);
            }
        }
        for f in &voice_fields {
            if let Some(init) = &f.decl.init {
                self.check_field_init(&env, &f.decl, init);
            }
        }

        // Check helper functions & process
        for (idx, f) in program.functions.iter().enumerate() {
            let ctx = if Some(idx) == process_fn {
                ContextKind::Process
            } else {
                ContextKind::Helper
            };
            self.check_fn(&env, f, ctx);
        }

        // Check voice functions
        if let Some(vb) = &program.voice {
            if let Some(on_note) = &vb.on_note {
                self.check_fn(&env, on_note, ContextKind::VoiceOnNote);
            }
            self.check_fn(&env, &vb.render, ContextKind::VoiceRender);
            // Voice allocator uses exp2_f32 for MIDI -> Hz (and pitch bend).
            self.used
                .math_imports
                .insert(pact_spec::abi::math_imports::EXP2_F32);
        }

        // Check tools
        let mut seen_tools = BTreeSet::new();
        for t in &program.tools {
            if !seen_tools.insert(t.name.clone()) {
                self.error(t.span, format!("duplicate tool `{}`", t.name), None);
            }
            let mut locals = BTreeMap::new();
            let ty = self.check_block(
                &env,
                &t.body,
                &mut locals,
                ContextKind::Tool,
                &ValueType::Unit,
            );
            if ty != ValueType::Unit {
                self.error(t.span, "tool body should not return a value", None);
            }
        }

        // 5. Build Manifest & validate optional declarative Views.
        let audio_inputs = if in_ch > 0 {
            vec![BusSpec {
                name: "Main".into(),
                channels: in_ch,
                main: true,
            }]
        } else {
            vec![]
        };
        let audio_outputs = vec![BusSpec {
            name: "Main".into(),
            channels: out_ch,
            main: true,
        }];
        let manifest_params: Vec<ParamSpec> = params
            .iter()
            .map(|p| {
                let key = if p.decl.group.is_empty() {
                    p.decl.name.clone()
                } else {
                    format!(
                        "{}/{}",
                        p.decl.group.to_ascii_lowercase().replace(' ', "_"),
                        p.decl.name
                    )
                };
                ParamSpec {
                    id: p.id,
                    key,
                    name: p.decl.display_name.clone(),
                    group: p.decl.group.clone(),
                    unit: p.decl.unit.clone(),
                    kind: p.decl.kind,
                    min: p.decl.min,
                    max: p.decl.max,
                    default: p.decl.default,
                    curve: p.decl.curve,
                    skew: None,
                    labels: p.decl.labels.clone(),
                    automatable: true,
                    modulatable: p.decl.kind == ParamKind::Float,
                    readonly: false,
                }
            })
            .collect();

        let manifest_telemetry: Vec<TelemetrySpec> = telemetry
            .iter()
            .map(|t| TelemetrySpec {
                id: t.id,
                key: t.decl.name.clone(),
                name: t.decl.display_name.clone(),
                kind: t.decl.kind,
                len: t.decl.len,
            })
            .collect();

        let manifest_tools: Vec<ToolSpec> = program
            .tools
            .iter()
            .map(|t| ToolSpec {
                name: t.name.clone(),
                description: t.description.clone(),
                input_schema: json!({"type": "object"}),
            })
            .collect();

        let manifest = Manifest {
            id: program.plugin.id.clone(),
            name: program.plugin.name.clone(),
            vendor: program.plugin.vendor.clone(),
            version: program.plugin.version.clone(),
            category: program.plugin.category,
            description: program.plugin.description.clone(),
            audio_inputs,
            audio_outputs,
            latency_samples: program.plugin.latency,
            tail_samples: program.plugin.tail,
            voices: voice_count,
            capabilities: Capabilities {
                note_input: is_instrument,
                poly_expression: false,
                structured_state: true,
                custom_tools: !manifest_tools.is_empty(),
                transport: true,
                sidechain: false,
            },
            params: manifest_params.clone(),
            telemetry: manifest_telemetry,
            tools: manifest_tools,
            state_schema: None,
        };

        if let Err(msg) = manifest.validate() {
            self.error(
                program.plugin.span,
                format!("invalid manifest: {msg}"),
                None,
            );
        }

        // Convert optional declarative `view` blocks into `openplug_spec::ViewSpec`.
        let mut views = Vec::new();
        let mut seen_views = BTreeSet::new();
        for v in &program.views {
            if !seen_views.insert(v.id.clone()) {
                self.error(v.span, format!("duplicate view id `{}`", v.id), None);
            }
            let root = self.lower_view_stmt(&env, &manifest_params, &seen_tools, &v.root);
            views.push(ViewSpec {
                id: v.id.clone(),
                title: v.title.clone(),
                preferred_width: None,
                preferred_height: None,
                root,
            });
        }

        if !self.errors.is_empty() {
            return Err(std::mem::take(&mut self.errors));
        }

        // 6. Lay out static read-only data blobs AFTER dynamic state/voices.
        let mut data_cursor = align_up(dynamic_end, 16);
        let mut data_blobs = Vec::new();

        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let manifest_offset = data_cursor;
        data_blobs.push(DataBlob {
            offset: manifest_offset,
            bytes: manifest_bytes.clone(),
        });
        data_cursor = align_up(data_cursor + manifest_bytes.len() as u32, 8);

        let mut tools = Vec::new();
        for t in &program.tools {
            let name_bytes = t.name.as_bytes().to_vec();
            let name_offset = data_cursor;
            data_blobs.push(DataBlob {
                offset: name_offset,
                bytes: name_bytes.clone(),
            });
            data_cursor = align_up(data_cursor + name_bytes.len() as u32, 8);

            let reply_bytes = serde_json::to_vec(&json!({"ok": true, "tool": t.name})).unwrap();
            let reply_offset = data_cursor;
            data_blobs.push(DataBlob {
                offset: reply_offset,
                bytes: reply_bytes.clone(),
            });
            data_cursor = align_up(data_cursor + reply_bytes.len() as u32, 8);

            tools.push(CheckedTool {
                decl: t.clone(),
                name_offset,
                reply_offset,
                reply_bytes,
            });
        }

        let mut arg_patterns = BTreeMap::new();
        for key in &self.arg_keys {
            let pat = format!("\"{key}\"");
            let bytes = pat.into_bytes();
            let len = bytes.len() as u32;
            let offset = data_cursor;
            data_blobs.push(DataBlob { offset, bytes });
            data_cursor = align_up(data_cursor + len, 8);
            arg_patterns.insert(key.clone(), (offset, len));
        }

        let io_base = align_up(data_cursor + 16, 16);
        let initial_pages = (io_base as usize).div_ceil(65_536).max(1) as u32;

        Ok(CheckedProgram {
            program,
            manifest,
            manifest_bytes,
            manifest_offset,
            views,
            params,
            param_by_name,
            telemetry,
            telemetry_by_name,
            state_fields,
            state_by_name,
            voice_count,
            voice_stride,
            voice_fields,
            voice_by_name,
            voice_adsr_offsets,
            process_fn,
            helper_fns,
            fn_by_name,
            tools,
            arg_patterns,
            data_blobs,
            params_base,
            telemetry_base,
            state_base,
            voices_base,
            dynamic_end,
            io_base,
            initial_pages,
            used: std::mem::take(&mut self.used),
        })
    }

    fn mark_dsp_type(&mut self, ty: &FieldType) {
        use pact_spec::abi::math_imports as m;
        if let FieldType::Dsp(d) = ty {
            match d {
                DspType::Svf => {
                    self.used.svf = true;
                    self.used.math_imports.insert(m::TAN_F32);
                }
                DspType::OnePole => {
                    self.used.onepole = true;
                    self.used.math_imports.insert(m::EXP_F32);
                }
                DspType::Biquad => {
                    self.used.biquad = true;
                    self.used.math_imports.insert(m::SIN_F32);
                    self.used.math_imports.insert(m::COS_F32);
                    self.used.math_imports.insert(m::EXP2_F32);
                }
                DspType::Adsr => {
                    self.used.adsr = true;
                }
                DspType::Smooth => {
                    self.used.smooth = true;
                    self.used.math_imports.insert(m::EXP_F32);
                }
                DspType::EnvFollower => {
                    self.used.env_follower = true;
                    self.used.math_imports.insert(m::EXP_F32);
                }
                DspType::Delay(_) => {
                    self.used.delay = true;
                }
                DspType::Allpass(_) => {
                    self.used.allpass = true;
                }
            }
        }
    }

    fn check_field_init(&mut self, env: &TypeEnv<'_>, field: &FieldDecl, init: &Expr) {
        let expected = match field.ty {
            FieldType::F32 => ValueType::F32,
            FieldType::I32 => ValueType::I32,
            FieldType::Bool => ValueType::Bool,
            FieldType::ArrayF32(_) | FieldType::Dsp(_) => {
                self.error(
                    field.span,
                    format!(
                        "field `{}` of array/DSP type is zero-initialized automatically and does not take `= ...`",
                        field.name
                    ),
                    Some(format!("write `let {}: ...;` without `= ...`", field.name)),
                );
                return;
            }
        };
        let locals = BTreeMap::new();
        let got = self.check_expr(env, init, &locals, ContextKind::Helper, Some(&expected));
        if !types_compatible(&expected, &got, init) {
            self.error(
                init.span,
                format!(
                    "initializer for `{}` expects {expected:?}, got {got:?}",
                    field.name
                ),
                None,
            );
        }
    }

    fn check_fn(&mut self, env: &TypeEnv<'_>, f: &FnDecl, ctx: ContextKind) {
        let mut locals = BTreeMap::new();
        for p in &f.params {
            if locals.insert(p.name.clone(), p.ty.clone()).is_some() {
                self.error(
                    p.span,
                    format!("duplicate parameter `{}` in `{}`", p.name, f.name),
                    None,
                );
            }
        }
        let body_ty = self.check_block(env, &f.body, &mut locals, ctx, &f.ret);
        if f.ret != ValueType::Unit {
            let has_explicit_return = block_ends_with_return(&f.body);
            if !has_explicit_return && body_ty != f.ret {
                if let Some(tail) = &f.body.tail {
                    if !types_compatible(&f.ret, &body_ty, tail) {
                        self.error(
                            tail.span,
                            format!(
                                "function `{}` expects return type {:?}, got {:?}",
                                f.name, f.ret, body_ty
                            ),
                            None,
                        );
                    }
                } else {
                    self.error(
                        f.span,
                        format!("function `{}` must return {:?}", f.name, f.ret),
                        Some("add a trailing return expression or `return ...;`".into()),
                    );
                }
            }
        }
    }

    fn check_block(
        &mut self,
        env: &TypeEnv<'_>,
        block: &Block,
        outer_locals: &mut BTreeMap<String, ValueType>,
        ctx: ContextKind,
        fn_ret: &ValueType,
    ) -> ValueType {
        let mut locals = outer_locals.clone();
        for stmt in &block.stmts {
            self.check_stmt(env, stmt, &mut locals, ctx, fn_ret);
        }
        if let Some(tail) = &block.tail {
            self.check_expr(env, tail, &locals, ctx, Some(fn_ret))
        } else {
            ValueType::Unit
        }
    }

    fn check_stmt(
        &mut self,
        env: &TypeEnv<'_>,
        stmt: &Stmt,
        locals: &mut BTreeMap<String, ValueType>,
        ctx: ContextKind,
        fn_ret: &ValueType,
    ) {
        match stmt {
            Stmt::Let {
                name,
                ty,
                value,
                span,
            } => {
                let got = self.check_expr(env, value, locals, ctx, ty.as_ref());
                let resolved = if let Some(ann) = ty {
                    if !types_compatible(ann, &got, value) {
                        self.error(
                            *span,
                            format!("`let {name}` expects {ann:?}, got {got:?}"),
                            None,
                        );
                    }
                    ann.clone()
                } else {
                    if got == ValueType::Unit {
                        self.error(*span, format!("cannot bind `{name}` to unit value"), None);
                        ValueType::F32
                    } else {
                        got
                    }
                };
                locals.insert(name.clone(), resolved);
            }
            Stmt::Assign {
                name,
                op,
                value,
                span,
            } => {
                let target_ty = self.resolve_assign_target(env, name, locals, ctx, *span);
                let got = self.check_expr(env, value, locals, ctx, target_ty.as_ref());
                if let Some(expected) = target_ty {
                    if !matches!(op, AssignOp::Assign)
                        && expected != ValueType::F32
                        && expected != ValueType::I32
                    {
                        self.error(
                            *span,
                            format!("compound assignment requires numeric target, `{name}` is {expected:?}"),
                            None,
                        );
                    }
                    if !types_compatible(&expected, &got, value) {
                        self.error(
                            *span,
                            format!("assignment to `{name}` expects {expected:?}, got {got:?}"),
                            None,
                        );
                    }
                }
            }
            Stmt::IndexAssign {
                name,
                index,
                op: _,
                value,
                span,
            } => {
                let is_array = self.resolve_array_field(env, name, ctx).is_some();
                if !is_array {
                    self.error(
                        *span,
                        format!("`{name}` is not a state/voice `[f32; N]` array in this scope"),
                        None,
                    );
                }
                let idx_ty = self.check_expr(env, index, locals, ctx, Some(&ValueType::I32));
                if idx_ty != ValueType::I32 {
                    self.error(
                        index.span,
                        format!("array index must be `i32`, got {idx_ty:?}"),
                        None,
                    );
                }
                let val_ty = self.check_expr(env, value, locals, ctx, Some(&ValueType::F32));
                if !types_compatible(&ValueType::F32, &val_ty, value) {
                    self.error(
                        value.span,
                        format!("array element expects `f32`, got {val_ty:?}"),
                        None,
                    );
                }
            }
            Stmt::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                let cty = self.check_expr(env, cond, locals, ctx, Some(&ValueType::Bool));
                if cty != ValueType::Bool {
                    self.error(
                        cond.span,
                        format!("`if` condition must be `bool`, got {cty:?}"),
                        None,
                    );
                }
                self.check_block(env, then_block, locals, ctx, fn_ret);
                if let Some(eb) = else_block {
                    self.check_block(env, eb, locals, ctx, fn_ret);
                }
            }
            Stmt::For {
                var,
                start,
                end,
                body,
                ..
            } => {
                let sty = self.check_expr(env, start, locals, ctx, Some(&ValueType::I32));
                let ety = self.check_expr(env, end, locals, ctx, Some(&ValueType::I32));
                if sty != ValueType::I32 {
                    self.error(
                        start.span,
                        format!("`for` start must be `i32`, got {sty:?}"),
                        None,
                    );
                }
                if ety != ValueType::I32 {
                    self.error(
                        end.span,
                        format!("`for` end must be `i32`, got {ety:?}"),
                        None,
                    );
                }
                let mut inner = locals.clone();
                inner.insert(var.clone(), ValueType::I32);
                self.check_block(env, body, &mut inner, ctx, fn_ret);
            }
            Stmt::Return { value, span } => match (value, fn_ret) {
                (None, ValueType::Unit) => {}
                (Some(_), ValueType::Unit) => {
                    self.error(*span, "function does not return a value", None);
                }
                (Some(v), expected) => {
                    let got = self.check_expr(env, v, locals, ctx, Some(expected));
                    if !types_compatible(expected, &got, v) {
                        self.error(
                            *span,
                            format!("`return` expects {expected:?}, got {got:?}"),
                            None,
                        );
                    }
                }
                (None, expected) => {
                    self.error(
                        *span,
                        format!("`return` missing value of type {expected:?}"),
                        None,
                    );
                }
            },
            Stmt::Emit {
                target,
                values,
                span,
            } => {
                if let Some(&idx) = env.telemetry_by_name.get(target) {
                    let decl = &env.telemetry[idx].decl;
                    if values.len() != decl.len as usize {
                        self.error(
                            *span,
                            format!(
                                "`emit({target}, ...)` expects {} value(s), got {}",
                                decl.len,
                                values.len()
                            ),
                            None,
                        );
                    }
                    for v in values {
                        let got = self.check_expr(env, v, locals, ctx, Some(&ValueType::F32));
                        if !types_compatible(&ValueType::F32, &got, v) {
                            self.error(
                                v.span,
                                format!("`emit` values must be `f32`, got {got:?}"),
                                None,
                            );
                        }
                    }
                } else {
                    self.error(
                        *span,
                        format!("unknown telemetry target `{target}`"),
                        Some(format!(
                            "declare `telemetry {target}: meter[{}]` at top level",
                            values.len().max(1)
                        )),
                    );
                }
            }
            Stmt::Expr { expr, .. } => {
                self.check_expr(env, expr, locals, ctx, None);
            }
        }
    }

    fn resolve_assign_target(
        &mut self,
        env: &TypeEnv<'_>,
        name: &str,
        locals: &BTreeMap<String, ValueType>,
        ctx: ContextKind,
        span: Span,
    ) -> Option<ValueType> {
        if let Some(ty) = locals.get(name) {
            return Some(ty.clone());
        }
        if matches!(ctx, ContextKind::VoiceRender | ContextKind::VoiceOnNote) {
            if let Some(&idx) = env.voice_by_name.get(name) {
                return scalar_field_type(&env.voice_fields[idx].decl.ty);
            }
        }
        if let Some(&idx) = env.state_by_name.get(name) {
            return scalar_field_type(&env.state_fields[idx].decl.ty);
        }
        if let Some(&idx) = env.param_by_name.get(name) {
            if ctx == ContextKind::Tool {
                return Some(param_value_type(env.params[idx].decl.kind));
            }
            self.error(
                span,
                format!("cannot mutate parameter `{name}` inside DSP code"),
                Some("parameters are read-only in DSP; mutate them inside a `tool` block or copy to a `let`/`state` variable".into()),
            );
            return None;
        }
        self.error(
            span,
            format!("cannot assign to unknown variable `{name}`"),
            None,
        );
        None
    }

    fn resolve_array_field<'b>(
        &self,
        env: &'b TypeEnv<'_>,
        name: &str,
        ctx: ContextKind,
    ) -> Option<&'b CheckedField> {
        if matches!(ctx, ContextKind::VoiceRender | ContextKind::VoiceOnNote) {
            if let Some(&idx) = env.voice_by_name.get(name) {
                if matches!(env.voice_fields[idx].decl.ty, FieldType::ArrayF32(_)) {
                    return Some(&env.voice_fields[idx]);
                }
            }
        }
        if let Some(&idx) = env.state_by_name.get(name) {
            if matches!(env.state_fields[idx].decl.ty, FieldType::ArrayF32(_)) {
                return Some(&env.state_fields[idx]);
            }
        }
        None
    }

    fn resolve_dsp_field<'b>(
        &self,
        env: &'b TypeEnv<'_>,
        name: &str,
        ctx: ContextKind,
    ) -> Option<&'b DspType> {
        if matches!(ctx, ContextKind::VoiceRender | ContextKind::VoiceOnNote) {
            if let Some(&idx) = env.voice_by_name.get(name) {
                if let FieldType::Dsp(d) = &env.voice_fields[idx].decl.ty {
                    return Some(d);
                }
            }
        }
        if let Some(&idx) = env.state_by_name.get(name) {
            if let FieldType::Dsp(d) = &env.state_fields[idx].decl.ty {
                return Some(d);
            }
        }
        None
    }

    fn check_expr(
        &mut self,
        env: &TypeEnv<'_>,
        expr: &Expr,
        locals: &BTreeMap<String, ValueType>,
        ctx: ContextKind,
        hint: Option<&ValueType>,
    ) -> ValueType {
        use pact_spec::abi::math_imports as m;
        match &expr.kind {
            ExprKind::Float(_) => ValueType::F32,
            ExprKind::Int(_) => {
                if hint == Some(&ValueType::F32) {
                    ValueType::F32
                } else {
                    ValueType::I32
                }
            }
            ExprKind::Bool(_) => ValueType::Bool,
            ExprKind::Str(_) => {
                self.error(
                    expr.span,
                    "string literals are only supported as the first argument to `arg(\"key\", default)`",
                    None,
                );
                ValueType::F32
            }
            ExprKind::Ident(name) => {
                if let Some(ty) = locals.get(name) {
                    return ty.clone();
                }
                if matches!(ctx, ContextKind::VoiceRender | ContextKind::VoiceOnNote) {
                    if let Some(&idx) = env.voice_by_name.get(name) {
                        if let Some(st) = scalar_field_type(&env.voice_fields[idx].decl.ty) {
                            return st;
                        }
                        self.error(
                            expr.span,
                            format!("voice field `{name}` is a DSP/array object, call a method or index it"),
                            None,
                        );
                        return ValueType::F32;
                    }
                }
                if let Some(&idx) = env.state_by_name.get(name) {
                    if let Some(st) = scalar_field_type(&env.state_fields[idx].decl.ty) {
                        return st;
                    }
                    self.error(
                        expr.span,
                        format!(
                            "state field `{name}` is a DSP/array object, call a method or index it"
                        ),
                        None,
                    );
                    return ValueType::F32;
                }
                if let Some(&idx) = env.param_by_name.get(name) {
                    return param_value_type(env.params[idx].decl.kind);
                }
                match name.as_str() {
                    "sample_rate" | "inv_sample_rate" | "tempo" | "playing" | "beat" | "pi"
                    | "tau" => ValueType::F32,
                    _ => {
                        self.error(expr.span, format!("unknown identifier `{name}`"), None);
                        ValueType::F32
                    }
                }
            }
            ExprKind::Field { target, field } => {
                let tty = self.check_expr(env, target, locals, ctx, None);
                if tty == ValueType::Note {
                    match field.as_str() {
                        "hz" | "key" | "velocity" | "gate" | "active" | "age" => ValueType::F32,
                        _ => {
                            self.error(
                                expr.span,
                                format!("unknown `Note` field `.{field}`"),
                                Some("valid `Note` fields: `hz`, `key`, `velocity`, `gate`, `active`, `age`".into()),
                            );
                            ValueType::F32
                        }
                    }
                } else {
                    self.error(
                        expr.span,
                        format!("cannot access field `.{field}` on value of type {tty:?}"),
                        None,
                    );
                    ValueType::F32
                }
            }
            ExprKind::Index { target, index } => {
                if self.resolve_array_field(env, target, ctx).is_none() {
                    self.error(
                        expr.span,
                        format!("`{target}` is not an indexable `[f32; N]` array in this scope"),
                        None,
                    );
                }
                let ity = self.check_expr(env, index, locals, ctx, Some(&ValueType::I32));
                if ity != ValueType::I32 {
                    self.error(
                        index.span,
                        format!("array index must be `i32`, got {ity:?}"),
                        None,
                    );
                }
                ValueType::F32
            }
            ExprKind::Unary { op, expr: inner } => {
                let ity = self.check_expr(env, inner, locals, ctx, hint);
                match op {
                    UnaryOp::Neg => {
                        if ity != ValueType::F32 && ity != ValueType::I32 {
                            self.error(
                                expr.span,
                                format!("unary `-` requires number, got {ity:?}"),
                                None,
                            );
                        }
                        ity
                    }
                    UnaryOp::Not => {
                        if ity != ValueType::Bool {
                            self.error(
                                expr.span,
                                format!("unary `!` requires `bool`, got {ity:?}"),
                                None,
                            );
                        }
                        ValueType::Bool
                    }
                }
            }
            ExprKind::Binary { op, left, right } => {
                let lty = self.check_expr(env, left, locals, ctx, None);
                let rty = self.check_expr(env, right, locals, ctx, Some(&lty));
                // Allow Int literal on left to promote to F32 if right is F32.
                let lty = if lty == ValueType::I32
                    && rty == ValueType::F32
                    && matches!(left.kind, ExprKind::Int(_))
                {
                    ValueType::F32
                } else {
                    lty
                };
                match op {
                    BinOp::And | BinOp::Or => {
                        if lty != ValueType::Bool || rty != ValueType::Bool {
                            self.error(
                                expr.span,
                                format!(
                                    "logical operator requires `bool`, got {lty:?} and {rty:?}"
                                ),
                                None,
                            );
                        }
                        ValueType::Bool
                    }
                    BinOp::Eq | BinOp::Ne => {
                        if lty != rty {
                            self.error(
                                expr.span,
                                format!("cannot compare {lty:?} with {rty:?}"),
                                None,
                            );
                        }
                        ValueType::Bool
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        if lty != rty || (lty != ValueType::F32 && lty != ValueType::I32) {
                            self.error(
                                expr.span,
                                format!("ordered comparison requires matching numbers, got {lty:?} and {rty:?}"),
                                None,
                            );
                        }
                        ValueType::Bool
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                        if lty != rty || (lty != ValueType::F32 && lty != ValueType::I32) {
                            self.error(
                                expr.span,
                                format!(
                                    "arithmetic requires matching numbers, got {lty:?} and {rty:?}"
                                ),
                                Some(
                                    "cast explicitly with `f32(...)` or `i32(...)` if mixing types"
                                        .into(),
                                ),
                            );
                            ValueType::F32
                        } else {
                            lty
                        }
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                // Builtin casts
                if callee == "f32" {
                    if args.len() != 1 {
                        self.error(expr.span, "`f32(...)` expects 1 argument", None);
                    } else {
                        let t = self.check_expr(env, &args[0], locals, ctx, None);
                        if !matches!(t, ValueType::F32 | ValueType::I32 | ValueType::Bool) {
                            self.error(args[0].span, format!("cannot cast {t:?} to `f32`"), None);
                        }
                    }
                    return ValueType::F32;
                }
                if callee == "i32" {
                    if args.len() != 1 {
                        self.error(expr.span, "`i32(...)` expects 1 argument", None);
                    } else {
                        let t = self.check_expr(env, &args[0], locals, ctx, None);
                        if !matches!(t, ValueType::F32 | ValueType::I32 | ValueType::Bool) {
                            self.error(args[0].span, format!("cannot cast {t:?} to `i32`"), None);
                        }
                    }
                    return ValueType::I32;
                }
                if callee == "arg" {
                    if ctx != ContextKind::Tool {
                        self.error(
                            expr.span,
                            "`arg(...)` may only be called inside a `tool` block",
                            None,
                        );
                    }
                    if args.len() != 2 {
                        self.error(expr.span, "`arg(key, default)` expects 2 arguments", None);
                    } else {
                        if let ExprKind::Str(k) = &args[0].kind {
                            self.arg_keys.insert(k.clone());
                            self.used.arg_parser = true;
                        } else {
                            self.error(
                                args[0].span,
                                "first argument to `arg` must be a string literal key",
                                None,
                            );
                        }
                        let dt = self.check_expr(env, &args[1], locals, ctx, Some(&ValueType::F32));
                        if !types_compatible(&ValueType::F32, &dt, &args[1]) {
                            self.error(
                                args[1].span,
                                "default argument to `arg` must be `f32`",
                                None,
                            );
                        }
                    }
                    return ValueType::F32;
                }

                // Builtin scalar & oscillator functions
                let builtin_arity: Option<usize> = match callee.as_str() {
                    "sin" => {
                        self.used.math_imports.insert(m::SIN_F32);
                        Some(1)
                    }
                    "cos" => {
                        self.used.math_imports.insert(m::COS_F32);
                        Some(1)
                    }
                    "tan" => {
                        self.used.math_imports.insert(m::TAN_F32);
                        Some(1)
                    }
                    "tanh" => {
                        self.used.math_imports.insert(m::TANH_F32);
                        Some(1)
                    }
                    "exp" => {
                        self.used.math_imports.insert(m::EXP_F32);
                        Some(1)
                    }
                    "exp2" | "db_to_lin" | "midi_to_hz" => {
                        self.used.math_imports.insert(m::EXP2_F32);
                        Some(1)
                    }
                    "ln" => {
                        self.used.math_imports.insert(m::LN_F32);
                        Some(1)
                    }
                    "log2" | "lin_to_db" => {
                        self.used.math_imports.insert(m::LOG2_F32);
                        Some(1)
                    }
                    "pow" => {
                        self.used.math_imports.insert(m::POW_F32);
                        Some(2)
                    }
                    "sqrt" | "abs" | "floor" | "ceil" | "trunc" | "wrap" | "soft_clip" | "tri" => {
                        Some(1)
                    }
                    "sine" => {
                        self.used.math_imports.insert(m::SIN_F32);
                        Some(1)
                    }
                    "min" | "max" => Some(2),
                    "clamp" | "lerp" => Some(3),
                    "saw_blep" | "tri_blep" => {
                        self.used.polyblep = true;
                        Some(2)
                    }
                    "square_blep" => {
                        self.used.polyblep = true;
                        if args.len() == 2 || args.len() == 3 {
                            Some(args.len())
                        } else {
                            Some(2)
                        }
                    }
                    "noise" => {
                        self.used.noise = true;
                        Some(0)
                    }
                    _ => None,
                };

                if let Some(arity) = builtin_arity {
                    if args.len() != arity {
                        self.error(
                            expr.span,
                            format!("`{callee}` expects {arity} argument(s), got {}", args.len()),
                            None,
                        );
                    }
                    for a in args {
                        let t = self.check_expr(env, a, locals, ctx, Some(&ValueType::F32));
                        if !types_compatible(&ValueType::F32, &t, a) {
                            self.error(
                                a.span,
                                format!("`{callee}` argument must be `f32`, got {t:?}"),
                                None,
                            );
                        }
                    }
                    return ValueType::F32;
                }

                // User helper function
                if let Some(&idx) = env.fn_by_name.get(callee) {
                    let f = &env.functions[idx];
                    if f.name == "process" {
                        self.error(expr.span, "cannot call `process` directly", None);
                    }
                    if args.len() != f.params.len() {
                        self.error(
                            expr.span,
                            format!(
                                "`{callee}` expects {} argument(s), got {}",
                                f.params.len(),
                                args.len()
                            ),
                            None,
                        );
                    }
                    for (a, p) in args.iter().zip(&f.params) {
                        let got = self.check_expr(env, a, locals, ctx, Some(&p.ty));
                        if !types_compatible(&p.ty, &got, a) {
                            self.error(
                                a.span,
                                format!(
                                    "argument `{}` to `{callee}` expects {:?}, got {:?}",
                                    p.name, p.ty, got
                                ),
                                None,
                            );
                        }
                    }
                    return f.ret.clone();
                }

                self.error(expr.span, format!("unknown function `{callee}`"), None);
                ValueType::F32
            }
            ExprKind::MethodCall {
                target,
                method,
                args,
            } => {
                let Some(dsp_ty) = self.resolve_dsp_field(env, target, ctx).cloned() else {
                    self.error(
                        expr.span,
                        format!("`{target}` is not a DSP struct field in this scope"),
                        None,
                    );
                    return ValueType::F32;
                };
                let sig: Option<(usize, ValueType)> = match (&dsp_ty, method.as_str()) {
                    (DspType::Svf, "lowpass" | "highpass" | "bandpass" | "notch") => {
                        Some((3, ValueType::F32))
                    }
                    (DspType::OnePole, "lowpass" | "highpass") => Some((2, ValueType::F32)),
                    (DspType::Biquad, "lowpass" | "highpass" | "bandpass") => {
                        Some((3, ValueType::F32))
                    }
                    (DspType::Biquad, "peak" | "lowshelf" | "highshelf") => {
                        Some((4, ValueType::F32))
                    }
                    (DspType::Adsr, "tick") => Some((5, ValueType::F32)),
                    (DspType::Adsr, "is_active") => Some((0, ValueType::Bool)),
                    (DspType::Smooth, "tick") => Some((2, ValueType::F32)),
                    (DspType::EnvFollower, "tick") => Some((3, ValueType::F32)),
                    (DspType::Delay(_), "write") => Some((1, ValueType::Unit)),
                    (DspType::Delay(_), "read" | "tap") => Some((1, ValueType::F32)),
                    (DspType::Delay(_), "process") => Some((3, ValueType::F32)),
                    (DspType::Allpass(_), "tick") => Some((3, ValueType::F32)),
                    _ => None,
                };
                let Some((arity, ret)) = sig else {
                    self.error(
                        expr.span,
                        format!("unknown method `.{method}` on {dsp_ty:?} `{target}`"),
                        None,
                    );
                    return ValueType::F32;
                };
                if args.len() != arity {
                    self.error(
                        expr.span,
                        format!(
                            "`{target}.{method}` expects {arity} argument(s), got {}",
                            args.len()
                        ),
                        None,
                    );
                }
                for a in args {
                    let t = self.check_expr(env, a, locals, ctx, Some(&ValueType::F32));
                    if !types_compatible(&ValueType::F32, &t, a) {
                        self.error(
                            a.span,
                            format!("`{target}.{method}` argument must be `f32`, got {t:?}"),
                            None,
                        );
                    }
                }
                ret
            }
            ExprKind::Tuple(a, b) => {
                let ta = self.check_expr(env, a, locals, ctx, Some(&ValueType::F32));
                let tb = self.check_expr(env, b, locals, ctx, Some(&ValueType::F32));
                if !types_compatible(&ValueType::F32, &ta, a) {
                    self.error(
                        a.span,
                        format!("left channel must be `f32`, got {ta:?}"),
                        None,
                    );
                }
                if !types_compatible(&ValueType::F32, &tb, b) {
                    self.error(
                        b.span,
                        format!("right channel must be `f32`, got {tb:?}"),
                        None,
                    );
                }
                ValueType::Stereo
            }
            ExprKind::IfExpr {
                cond,
                then_branch,
                else_branch,
            } => {
                let cty = self.check_expr(env, cond, locals, ctx, Some(&ValueType::Bool));
                if cty != ValueType::Bool {
                    self.error(
                        cond.span,
                        format!("`if` condition must be `bool`, got {cty:?}"),
                        None,
                    );
                }
                let t1 = self.check_expr(env, then_branch, locals, ctx, hint);
                let t2 = self.check_expr(env, else_branch, locals, ctx, Some(&t1));
                if t1 != t2 {
                    self.error(
                        expr.span,
                        format!("`if`/`else` branches have incompatible types {t1:?} and {t2:?}"),
                        None,
                    );
                }
                t1
            }
        }
    }

    fn lower_view_stmt(
        &mut self,
        env: &TypeEnv<'_>,
        manifest_params: &[ParamSpec],
        tools: &BTreeSet<String>,
        stmt: &ViewStmt,
    ) -> ViewNode {
        match stmt {
            ViewStmt::Row { children, .. } => ViewNode::Layout {
                kind: LayoutKind::Row,
                title: None,
                columns: None,
                children: children
                    .iter()
                    .map(|c| self.lower_view_stmt(env, manifest_params, tools, c))
                    .collect(),
            },
            ViewStmt::Col { children, .. } => ViewNode::Layout {
                kind: LayoutKind::Column,
                title: None,
                columns: None,
                children: children
                    .iter()
                    .map(|c| self.lower_view_stmt(env, manifest_params, tools, c))
                    .collect(),
            },
            ViewStmt::Grid { cols, children, .. } => ViewNode::Layout {
                kind: LayoutKind::Grid,
                title: None,
                columns: Some(*cols),
                children: children
                    .iter()
                    .map(|c| self.lower_view_stmt(env, manifest_params, tools, c))
                    .collect(),
            },
            ViewStmt::Group {
                title, children, ..
            } => ViewNode::Layout {
                kind: LayoutKind::Group,
                title: Some(title.clone()),
                columns: None,
                children: children
                    .iter()
                    .map(|c| self.lower_view_stmt(env, manifest_params, tools, c))
                    .collect(),
            },
            ViewStmt::Knob { param, label, span }
            | ViewStmt::Fader { param, label, span }
            | ViewStmt::Toggle { param, label, span }
            | ViewStmt::Select { param, label, span } => {
                let kind = match stmt {
                    ViewStmt::Knob { .. } => ControlKind::Knob,
                    ViewStmt::Fader { .. } => ControlKind::Fader,
                    ViewStmt::Toggle { .. } => ControlKind::Toggle,
                    _ => ControlKind::Select,
                };
                let key = if let Some(&idx) = env.param_by_name.get(param) {
                    manifest_params[idx].key.clone()
                } else {
                    self.error(
                        *span,
                        format!("view references unknown parameter `{param}`"),
                        None,
                    );
                    param.clone()
                };
                ViewNode::Control {
                    kind,
                    param: Some(key),
                    params: vec![],
                    tool: None,
                    tool_args: None,
                    label: label.clone(),
                    size: ControlSize::Md,
                    emphasis: Emphasis::Normal,
                    skin: None,
                }
            }
            ViewStmt::Meter {
                telemetry,
                label,
                span,
            }
            | ViewStmt::Scope {
                telemetry,
                label,
                span,
            } => {
                if !env.telemetry_by_name.contains_key(telemetry) {
                    self.error(
                        *span,
                        format!("view references unknown telemetry `{telemetry}`"),
                        None,
                    );
                }
                ViewNode::Visualizer {
                    kind: if matches!(stmt, ViewStmt::Meter { .. }) {
                        VisualizerKind::Meter
                    } else {
                        VisualizerKind::Scope
                    },
                    telemetry: telemetry.clone(),
                    label: label.clone(),
                    height: Some(64.0),
                }
            }
            ViewStmt::Button { tool, label, span } => {
                if !tools.contains(tool) {
                    self.error(
                        *span,
                        format!("view button references unknown tool `{tool}`"),
                        None,
                    );
                }
                ViewNode::Control {
                    kind: ControlKind::Button,
                    param: None,
                    params: vec![],
                    tool: Some(tool.clone()),
                    tool_args: None,
                    label: Some(label.clone()),
                    size: ControlSize::Md,
                    emphasis: Emphasis::Normal,
                    skin: None,
                }
            }
            ViewStmt::Label { text, .. } => ViewNode::Label {
                text: text.clone(),
                emphasis: Emphasis::Normal,
            },
            ViewStmt::Spacer { .. } => ViewNode::Spacer {
                size: ControlSize::Md,
            },
        }
    }
}

struct TypeEnv<'a> {
    params: &'a [CheckedParam],
    param_by_name: &'a BTreeMap<String, usize>,
    telemetry: &'a [CheckedTelemetry],
    telemetry_by_name: &'a BTreeMap<String, usize>,
    state_fields: &'a [CheckedField],
    state_by_name: &'a BTreeMap<String, usize>,
    voice_fields: &'a [CheckedField],
    voice_by_name: &'a BTreeMap<String, usize>,
    functions: &'a [FnDecl],
    fn_by_name: &'a BTreeMap<String, usize>,
}

fn scalar_field_type(ty: &FieldType) -> Option<ValueType> {
    match ty {
        FieldType::F32 => Some(ValueType::F32),
        FieldType::I32 => Some(ValueType::I32),
        FieldType::Bool => Some(ValueType::Bool),
        FieldType::ArrayF32(_) | FieldType::Dsp(_) => None,
    }
}

fn types_compatible(expected: &ValueType, got: &ValueType, expr: &Expr) -> bool {
    expected == got
        || (*expected == ValueType::F32
            && *got == ValueType::I32
            && matches!(expr.kind, ExprKind::Int(_)))
}

fn block_ends_with_return(block: &Block) -> bool {
    if block.tail.is_some() {
        return false;
    }
    matches!(block.stmts.last(), Some(Stmt::Return { .. }))
}
