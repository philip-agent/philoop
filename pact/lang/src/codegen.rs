//! Direct `wasm-encoder` code generator for PACT ABI v1 WebAssembly modules.
use crate::{
    ast::*,
    check::{header, param_value_type, voice_hdr, CheckedProgram},
    stdlib::{self, f32c, mem},
};
use pact_spec::{
    abi::{
        exports, math_imports, ABI_VERSION, ERR_INVALID_ARG, ERR_NOT_FOUND, RENDER_OFFLINE,
        TRACK_INFO_SIZE, TRANSPORT_SIZE,
    },
    track_flags, transport_flags, ParamKind, TelemetryKind, TrackKind,
};
use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, Encode, EntityType, ExportKind, ExportSection,
    Function, FunctionSection, Ieee64, ImportSection, Instruction as I, MemorySection, MemoryType,
    Module, TypeSection, ValType,
};

fn f64c(v: f64) -> I<'static> {
    I::F64Const(Ieee64::from(v))
}

#[derive(Default)]
struct TypePool {
    types: TypeSection,
    index: BTreeMap<(Vec<ValType>, Vec<ValType>), u32>,
    next: u32,
}

impl TypePool {
    fn intern(&mut self, params: &[ValType], results: &[ValType]) -> u32 {
        let key = (params.to_vec(), results.to_vec());
        if let Some(&id) = self.index.get(&key) {
            return id;
        }
        let id = self.next;
        self.next += 1;
        self.types
            .ty()
            .function(params.iter().copied(), results.iter().copied());
        self.index.insert(key, id);
        id
    }
}

#[derive(Default)]
struct StdlibFns {
    polyblep: Option<u32>,
    svf: Option<u32>,
    onepole: Option<u32>,
    biquad: Option<u32>,
    adsr: Option<u32>,
    smooth: Option<u32>,
    env_follower: Option<u32>,
    delay_write: Option<u32>,
    delay_read: Option<u32>,
    delay_process: Option<u32>,
    allpass_tick: Option<u32>,
    noise: Option<u32>,
    bytes_eq: Option<u32>,
    arg_f32: Option<u32>,
}

pub fn emit_wasm(checked: &CheckedProgram) -> Vec<u8> {
    let mut types = TypePool::default();
    let mut imports = ImportSection::new();
    let mut funcs = FunctionSection::new();
    let mut exports_sec = ExportSection::new();
    let mut code = CodeSection::new();

    let mut next_fn = 0u32;
    let mut math_fns: BTreeMap<&'static str, u32> = BTreeMap::new();

    // 1. Emit only used pure-math imports from `"pact_math"`.
    for &name in &checked.used.math_imports {
        let ty = if name == math_imports::POW_F32 {
            types.intern(&[ValType::F32, ValType::F32], &[ValType::F32])
        } else {
            types.intern(&[ValType::F32], &[ValType::F32])
        };
        imports.import(math_imports::MODULE, name, EntityType::Function(ty));
        math_fns.insert(name, next_fn);
        next_fn += 1;
    }

    // Reserve function indices & signatures for all defined functions (in exact order).
    let mut std = StdlibFns::default();
    let mut reg = |funcs: &mut FunctionSection, ty: u32| -> u32 {
        let id = next_fn;
        next_fn += 1;
        funcs.function(ty);
        id
    };

    if checked.used.polyblep {
        let ty = types.intern(&[ValType::F32, ValType::F32], &[ValType::F32]);
        std.polyblep = Some(reg(&mut funcs, ty));
    }
    if checked.used.svf {
        let ty = types.intern(
            &[
                ValType::I32,
                ValType::F32,
                ValType::F32,
                ValType::F32,
                ValType::I32,
            ],
            &[ValType::F32],
        );
        std.svf = Some(reg(&mut funcs, ty));
    }
    if checked.used.onepole {
        let ty = types.intern(
            &[ValType::I32, ValType::F32, ValType::F32, ValType::I32],
            &[ValType::F32],
        );
        std.onepole = Some(reg(&mut funcs, ty));
    }
    if checked.used.biquad {
        let ty = types.intern(
            &[
                ValType::I32,
                ValType::F32,
                ValType::F32,
                ValType::F32,
                ValType::F32,
                ValType::I32,
            ],
            &[ValType::F32],
        );
        std.biquad = Some(reg(&mut funcs, ty));
    }
    if checked.used.adsr {
        let ty = types.intern(
            &[
                ValType::I32,
                ValType::F32,
                ValType::F32,
                ValType::F32,
                ValType::F32,
                ValType::F32,
            ],
            &[ValType::F32],
        );
        std.adsr = Some(reg(&mut funcs, ty));
    }
    if checked.used.smooth {
        let ty = types.intern(&[ValType::I32, ValType::F32, ValType::F32], &[ValType::F32]);
        std.smooth = Some(reg(&mut funcs, ty));
    }
    if checked.used.env_follower {
        let ty = types.intern(
            &[ValType::I32, ValType::F32, ValType::F32, ValType::F32],
            &[ValType::F32],
        );
        std.env_follower = Some(reg(&mut funcs, ty));
    }
    if checked.used.delay || checked.used.allpass {
        let tw = types.intern(&[ValType::I32, ValType::F32], &[]);
        std.delay_write = Some(reg(&mut funcs, tw));
        let tr = types.intern(&[ValType::I32, ValType::F32], &[ValType::F32]);
        std.delay_read = Some(reg(&mut funcs, tr));
    }
    if checked.used.delay {
        let ty = types.intern(
            &[ValType::I32, ValType::F32, ValType::F32, ValType::F32],
            &[ValType::F32],
        );
        std.delay_process = Some(reg(&mut funcs, ty));
    }
    if checked.used.allpass {
        let ty = types.intern(
            &[ValType::I32, ValType::F32, ValType::F32, ValType::F32],
            &[ValType::F32],
        );
        std.allpass_tick = Some(reg(&mut funcs, ty));
    }
    if checked.used.noise {
        let ty = types.intern(&[], &[ValType::F32]);
        std.noise = Some(reg(&mut funcs, ty));
    }
    if !checked.tools.is_empty() || checked.used.arg_parser {
        let ty = types.intern(&[ValType::I32, ValType::I32, ValType::I32], &[ValType::I32]);
        std.bytes_eq = Some(reg(&mut funcs, ty));
    }
    if checked.used.arg_parser {
        let ty = types.intern(
            &[
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::F32,
            ],
            &[ValType::F32],
        );
        std.arg_f32 = Some(reg(&mut funcs, ty));
    }

    // 2. Register user helper functions, process, voice on_note/render, and tools.
    let mut user_fn_ids: BTreeMap<String, u32> = BTreeMap::new();
    for &idx in &checked.helper_fns {
        let decl = &checked.program.functions[idx];
        let p_types = params_to_wasm(&decl.params);
        let r_types = ret_to_wasm(&decl.ret);
        let ty = types.intern(&p_types, &r_types);
        let id = reg(&mut funcs, ty);
        user_fn_ids.insert(decl.name.clone(), id);
    }

    let fn_user_process = checked.process_fn.map(|_| {
        let ty = types.intern(&[ValType::F32, ValType::F32], &[ValType::F32, ValType::F32]);
        reg(&mut funcs, ty)
    });
    let fn_voice_on_note = checked
        .program
        .voice
        .as_ref()
        .and_then(|v| v.on_note.as_ref())
        .map(|_| {
            let ty = types.intern(&[ValType::I32], &[]);
            reg(&mut funcs, ty)
        });
    let fn_voice_render = checked.program.voice.as_ref().map(|_| {
        let ty = types.intern(&[ValType::I32], &[ValType::F32, ValType::F32]);
        reg(&mut funcs, ty)
    });
    let mut fn_tool_bodies = Vec::with_capacity(checked.tools.len());
    for _ in &checked.tools {
        let ty = types.intern(&[ValType::I32, ValType::I32], &[]);
        fn_tool_bodies.push(reg(&mut funcs, ty));
    }
    let fn_track_changed = checked.track_changed_fn.map(|_| {
        let ty = types.intern(&[], &[]);
        reg(&mut funcs, ty)
    });

    // 3. Register PACT ABI v1 exported functions.
    let ty_i32 = types.intern(&[], &[ValType::I32]);
    let ty_desc = types.intern(&[ValType::I32, ValType::I32], &[ValType::I32]);
    let ty_reset = types.intern(&[], &[]);
    let ty_init = types.intern(
        &[ValType::F64, ValType::I32, ValType::I32, ValType::I32],
        &[ValType::I32],
    );
    let ty_set_param = types.intern(&[ValType::I32, ValType::F64], &[]);
    let ty_get_param = types.intern(&[ValType::I32], &[ValType::F64]);
    // `pact_set_transport(info_ptr, info_len)` and `pact_set_track_info(info_ptr, info_len)`.
    let ty_record = types.intern(&[ValType::I32, ValType::I32], &[]);
    let ty_set_render_mode = types.intern(&[ValType::I32], &[ValType::I32]);
    let ty_process = types.intern(
        &[
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
        ],
        &[ValType::I32],
    );

    let fn_abi = reg(&mut funcs, ty_i32);
    let fn_io_base = reg(&mut funcs, ty_i32);
    let fn_describe = reg(&mut funcs, ty_desc);
    let fn_reset = reg(&mut funcs, ty_reset);
    let fn_init = reg(&mut funcs, ty_init);
    let fn_set_param = reg(&mut funcs, ty_set_param);
    let fn_get_param = reg(&mut funcs, ty_get_param);
    let fn_set_transport = reg(&mut funcs, ty_record);
    let fn_process = reg(&mut funcs, ty_process);
    let fn_set_render_mode = reg(&mut funcs, ty_set_render_mode);
    let fn_set_track_info = reg(&mut funcs, ty_record);

    let fn_read_telemetry = if !checked.telemetry.is_empty() {
        let ty = types.intern(&[ValType::I32, ValType::I32, ValType::I32], &[ValType::I32]);
        Some(reg(&mut funcs, ty))
    } else {
        None
    };
    let fn_invoke_tool = if !checked.tools.is_empty() {
        let ty = types.intern(
            &[
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
            ],
            &[ValType::I32],
        );
        Some(reg(&mut funcs, ty))
    } else {
        None
    };

    // Exports
    exports_sec.export(exports::MEMORY, ExportKind::Memory, 0);
    exports_sec.export(exports::ABI_VERSION, ExportKind::Func, fn_abi);
    exports_sec.export(exports::IO_BASE, ExportKind::Func, fn_io_base);
    exports_sec.export(exports::DESCRIBE, ExportKind::Func, fn_describe);
    exports_sec.export(exports::RESET, ExportKind::Func, fn_reset);
    exports_sec.export(exports::INIT, ExportKind::Func, fn_init);
    exports_sec.export(exports::SET_PARAM, ExportKind::Func, fn_set_param);
    exports_sec.export(exports::GET_PARAM, ExportKind::Func, fn_get_param);
    exports_sec.export(exports::SET_TRANSPORT, ExportKind::Func, fn_set_transport);
    exports_sec.export(exports::PROCESS, ExportKind::Func, fn_process);
    exports_sec.export(
        exports::SET_RENDER_MODE,
        ExportKind::Func,
        fn_set_render_mode,
    );
    exports_sec.export(exports::SET_TRACK_INFO, ExportKind::Func, fn_set_track_info);
    if let Some(id) = fn_read_telemetry {
        exports_sec.export(exports::READ_TELEMETRY, ExportKind::Func, id);
    }
    if let Some(id) = fn_invoke_tool {
        exports_sec.export(exports::INVOKE_TOOL, ExportKind::Func, id);
    }

    // ---- Emit Code Bodies in EXACT registration order ----
    let ctx = EmitCtx {
        checked,
        math: &math_fns,
        std: &std,
        user_fns: &user_fn_ids,
    };

    // Stdlib bodies
    if std.polyblep.is_some() {
        code.function(&stdlib::emit_polyblep());
    }
    if std.svf.is_some() {
        code.function(&stdlib::emit_svf(&math_fns));
    }
    if std.onepole.is_some() {
        code.function(&stdlib::emit_onepole(&math_fns));
    }
    if std.biquad.is_some() {
        code.function(&stdlib::emit_biquad(&math_fns));
    }
    if std.adsr.is_some() {
        code.function(&stdlib::emit_adsr());
    }
    if std.smooth.is_some() {
        code.function(&stdlib::emit_smooth(&math_fns));
    }
    if std.env_follower.is_some() {
        code.function(&stdlib::emit_env_follower(&math_fns));
    }
    if std.delay_write.is_some() {
        code.function(&stdlib::emit_delay_write());
        code.function(&stdlib::emit_delay_read());
    }
    if std.delay_process.is_some() {
        code.function(&stdlib::emit_delay_process(
            std.delay_read.unwrap(),
            std.delay_write.unwrap(),
        ));
    }
    if std.allpass_tick.is_some() {
        code.function(&stdlib::emit_allpass_tick(
            std.delay_read.unwrap(),
            std.delay_write.unwrap(),
        ));
    }
    if std.noise.is_some() {
        code.function(&stdlib::emit_noise());
    }
    if std.bytes_eq.is_some() {
        code.function(&stdlib::emit_bytes_eq());
    }
    if std.arg_f32.is_some() {
        code.function(&stdlib::emit_arg_f32(std.bytes_eq.unwrap()));
    }

    // User helper functions
    for &idx in &checked.helper_fns {
        let decl = &checked.program.functions[idx];
        code.function(&emit_user_fn(&ctx, decl, None, None));
    }

    // User `process(l, r) -> (f32, f32)`
    if let Some(idx) = checked.process_fn {
        let decl = &checked.program.functions[idx];
        code.function(&emit_user_fn(&ctx, decl, None, None));
    }

    // Voice `on_note(note)` and `render(note)`
    if let Some(vb) = &checked.program.voice {
        if let Some(on_note) = &vb.on_note {
            code.function(&emit_user_fn(&ctx, on_note, Some(0), None));
        }
        code.function(&emit_user_fn(&ctx, &vb.render, Some(0), None));
    }

    // Tool bodies
    for t in &checked.tools {
        let fake_fn = FnDecl {
            name: t.decl.name.clone(),
            params: vec![],
            ret: ValueType::Unit,
            body: t.decl.body.clone(),
            span: t.decl.span,
        };
        code.function(&emit_user_fn(&ctx, &fake_fn, None, Some((0, 1))));
    }

    // User `track_changed()`
    if let Some(idx) = checked.track_changed_fn {
        let decl = &checked.program.functions[idx];
        code.function(&emit_user_fn(&ctx, decl, None, None));
    }

    // ABI: pact_abi_version
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(ABI_VERSION as i32));
    f.instruction(&I::End);
    code.function(&f);

    // ABI: pact_io_base
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(checked.io_base as i32));
    f.instruction(&I::End);
    code.function(&f);

    // ABI: pact_describe(out_ptr, out_cap) -> len
    let mut f = Function::new([]);
    let mlen = checked.manifest_bytes.len() as i32;
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32Const(mlen));
    f.instruction(&I::I32GeU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(checked.manifest_offset as i32));
    f.instruction(&I::I32Const(mlen));
    f.instruction(&I::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    f.instruction(&I::End);
    f.instruction(&I::I32Const(mlen));
    f.instruction(&I::End);
    code.function(&f);

    // ABI: pact_reset()
    code.function(&emit_reset(&ctx, fn_track_changed));

    // ABI: pact_init(rate, max_block, in_ch, out_ch) -> 0
    code.function(&emit_init(checked, fn_reset));

    // ABI: pact_set_param(id, val)
    code.function(&emit_set_param(checked));

    // ABI: pact_get_param(id) -> f64
    code.function(&emit_get_param(checked));

    // ABI: pact_set_transport(info_ptr, info_len)
    code.function(&emit_set_transport(checked));

    // ABI: pact_process(in_ptr, out_ptr, frames, ev_ptr, ev_count) -> 0
    code.function(&emit_process(
        &ctx,
        fn_set_param,
        fn_voice_on_note,
        fn_voice_render,
        fn_user_process,
    ));

    // ABI: pact_set_render_mode(mode) -> 0
    code.function(&emit_set_render_mode());

    // ABI: pact_set_track_info(info_ptr, info_len)
    code.function(&emit_set_track_info(fn_track_changed));

    // ABI: pact_read_telemetry(id, out_ptr, cap) -> count
    if fn_read_telemetry.is_some() {
        code.function(&emit_read_telemetry(checked));
    }

    // ABI: pact_invoke_tool(...)
    if fn_invoke_tool.is_some() {
        code.function(&emit_invoke_tool(
            checked,
            std.bytes_eq.unwrap(),
            &fn_tool_bodies,
        ));
    }

    // Assemble final Wasm module
    let mut module = Module::new();
    module.section(&types.types);
    if !checked.used.math_imports.is_empty() {
        module.section(&imports);
    }
    module.section(&funcs);

    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: checked.initial_pages as u64,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    module.section(&memories);
    module.section(&exports_sec);
    module.section(&code);

    let mut data = DataSection::new();
    for blob in &checked.data_blobs {
        data.active(
            0,
            &ConstExpr::i32_const(blob.offset as i32),
            blob.bytes.iter().copied(),
        );
    }
    module.section(&data);

    module.finish()
}

struct EmitCtx<'a> {
    checked: &'a CheckedProgram,
    math: &'a BTreeMap<&'static str, u32>,
    std: &'a StdlibFns,
    user_fns: &'a BTreeMap<String, u32>,
}

fn params_to_wasm(params: &[FnParam]) -> Vec<ValType> {
    let mut out = Vec::new();
    for p in params {
        match p.ty {
            ValueType::F32 => out.push(ValType::F32),
            ValueType::I32 | ValueType::Bool | ValueType::Note => out.push(ValType::I32),
            ValueType::Stereo => {
                out.push(ValType::F32);
                out.push(ValType::F32);
            }
            ValueType::Unit => {}
        }
    }
    out
}

fn ret_to_wasm(ret: &ValueType) -> Vec<ValType> {
    match ret {
        ValueType::F32 => vec![ValType::F32],
        ValueType::I32 | ValueType::Bool => vec![ValType::I32],
        ValueType::Stereo => vec![ValType::F32, ValType::F32],
        ValueType::Unit | ValueType::Note => vec![],
    }
}

#[derive(Clone)]
enum LocalSlot {
    Single(u32, ValueType),
    Stereo(u32, u32),
    NotePtr(u32),
}

struct FnBuilder<'a> {
    ctx: &'a EmitCtx<'a>,
    param_count: u32,
    extra_locals: Vec<ValType>,
    bytes: Vec<u8>,
    locals: BTreeMap<String, LocalSlot>,
    voice_ptr: Option<u32>,
    tool_args: Option<(u32, u32)>,
}

impl<'a> FnBuilder<'a> {
    fn new(
        ctx: &'a EmitCtx<'a>,
        param_count: u32,
        voice_ptr: Option<u32>,
        tool_args: Option<(u32, u32)>,
    ) -> Self {
        Self {
            ctx,
            param_count,
            extra_locals: Vec::new(),
            bytes: Vec::new(),
            locals: BTreeMap::new(),
            voice_ptr,
            tool_args,
        }
    }

    fn alloc(&mut self, ty: ValType) -> u32 {
        let id = self.param_count + self.extra_locals.len() as u32;
        self.extra_locals.push(ty);
        id
    }

    fn ins(&mut self, inst: &I<'_>) {
        inst.encode(&mut self.bytes);
    }

    fn finish(mut self) -> Function {
        self.ins(&I::End);
        let mut f = Function::new_with_locals_types(self.extra_locals);
        f.raw(self.bytes);
        f
    }

    fn emit_block(&mut self, block: &Block, expected_ret: Option<&ValueType>) {
        let saved = self.locals.clone();
        for stmt in &block.stmts {
            self.emit_stmt(stmt, expected_ret);
        }
        if let Some(tail) = &block.tail {
            let ty = self.emit_expr(tail, expected_ret);
            if expected_ret.is_none() || expected_ret == Some(&ValueType::Unit) {
                self.drop_type(&ty);
            }
        }
        self.locals = saved;
    }

    fn drop_type(&mut self, ty: &ValueType) {
        match ty {
            ValueType::Unit => {}
            ValueType::Stereo => {
                self.ins(&I::Drop);
                self.ins(&I::Drop);
            }
            _ => self.ins(&I::Drop),
        }
    }

    fn emit_stmt(&mut self, stmt: &Stmt, fn_ret: Option<&ValueType>) {
        match stmt {
            Stmt::Let {
                name, ty, value, ..
            } => {
                let got = self.emit_expr(value, ty.as_ref());
                let resolved = ty.clone().unwrap_or(got);
                match resolved {
                    ValueType::F32 => {
                        let slot = self.alloc(ValType::F32);
                        self.ins(&I::LocalSet(slot));
                        self.locals
                            .insert(name.clone(), LocalSlot::Single(slot, ValueType::F32));
                    }
                    ValueType::I32 | ValueType::Bool => {
                        let slot = self.alloc(ValType::I32);
                        self.ins(&I::LocalSet(slot));
                        self.locals
                            .insert(name.clone(), LocalSlot::Single(slot, resolved));
                    }
                    ValueType::Stereo => {
                        let r = self.alloc(ValType::F32);
                        let l = self.alloc(ValType::F32);
                        self.ins(&I::LocalSet(r));
                        self.ins(&I::LocalSet(l));
                        self.locals.insert(name.clone(), LocalSlot::Stereo(l, r));
                    }
                    ValueType::Unit | ValueType::Note => {}
                }
            }
            Stmt::Assign {
                name, op, value, ..
            } => {
                self.emit_assign(name, op, value);
            }
            Stmt::IndexAssign {
                name,
                index,
                op,
                value,
                ..
            } => {
                let (base_is_voice, offset, len) = self.array_info(name);
                let addr = self.alloc(ValType::I32);
                self.emit_array_elem_addr(base_is_voice, offset, len, index);
                self.ins(&I::LocalTee(addr));
                match op {
                    AssignOp::Assign => {
                        self.emit_expr(value, Some(&ValueType::F32));
                    }
                    _ => {
                        self.ins(&I::LocalGet(addr));
                        self.ins(&I::F32Load(mem(0, 2)));
                        self.emit_expr(value, Some(&ValueType::F32));
                        self.emit_compound_f32(op);
                    }
                }
                self.ins(&I::F32Store(mem(0, 2)));
            }
            Stmt::If {
                cond,
                then_block,
                else_block,
                ..
            } => {
                self.emit_expr(cond, Some(&ValueType::Bool));
                self.ins(&I::If(BlockType::Empty));
                self.emit_block(then_block, None);
                if let Some(eb) = else_block {
                    self.ins(&I::Else);
                    self.emit_block(eb, None);
                }
                self.ins(&I::End);
            }
            Stmt::For {
                var,
                start,
                end,
                body,
                ..
            } => {
                let i_slot = self.alloc(ValType::I32);
                let end_slot = self.alloc(ValType::I32);
                self.emit_expr(start, Some(&ValueType::I32));
                self.ins(&I::LocalSet(i_slot));
                self.emit_expr(end, Some(&ValueType::I32));
                self.ins(&I::LocalSet(end_slot));

                let saved = self.locals.clone();
                self.locals
                    .insert(var.clone(), LocalSlot::Single(i_slot, ValueType::I32));

                self.ins(&I::Block(BlockType::Empty));
                self.ins(&I::Loop(BlockType::Empty));
                self.ins(&I::LocalGet(i_slot));
                self.ins(&I::LocalGet(end_slot));
                self.ins(&I::I32GeS);
                self.ins(&I::BrIf(1));

                self.emit_block(body, None);

                self.ins(&I::LocalGet(i_slot));
                self.ins(&I::I32Const(1));
                self.ins(&I::I32Add);
                self.ins(&I::LocalSet(i_slot));
                self.ins(&I::Br(0));
                self.ins(&I::End);
                self.ins(&I::End);

                self.locals = saved;
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.emit_expr(v, fn_ret);
                }
                self.ins(&I::Return);
            }
            Stmt::Emit { target, values, .. } => {
                let idx = self.ctx.checked.telemetry_by_name[target];
                let t = &self.ctx.checked.telemetry[idx];
                let is_meter = t.decl.kind == TelemetryKind::Meter;
                for (k, v) in values.iter().enumerate() {
                    let addr = (t.offset + (k as u32) * 4) as i32;
                    if is_meter {
                        let tmp = self.alloc(ValType::F32);
                        self.emit_expr(v, Some(&ValueType::F32));
                        self.ins(&I::F32Abs);
                        self.ins(&I::LocalSet(tmp));
                        self.ins(&I::I32Const(addr));
                        self.ins(&I::I32Const(addr));
                        self.ins(&I::F32Load(mem(0, 2)));
                        self.ins(&I::LocalGet(tmp));
                        self.ins(&I::F32Max);
                        self.ins(&I::F32Store(mem(0, 2)));
                    } else {
                        self.ins(&I::I32Const(addr));
                        self.emit_expr(v, Some(&ValueType::F32));
                        self.ins(&I::F32Store(mem(0, 2)));
                    }
                }
            }
            Stmt::Expr { expr, .. } => {
                let ty = self.emit_expr(expr, None);
                self.drop_type(&ty);
            }
        }
    }

    fn emit_compound_f32(&mut self, op: &AssignOp) {
        match op {
            AssignOp::Add => self.ins(&I::F32Add),
            AssignOp::Sub => self.ins(&I::F32Sub),
            AssignOp::Mul => self.ins(&I::F32Mul),
            AssignOp::Div => self.ins(&I::F32Div),
            AssignOp::Assign => {}
        }
    }

    fn emit_compound_i32(&mut self, op: &AssignOp) {
        match op {
            AssignOp::Add => self.ins(&I::I32Add),
            AssignOp::Sub => self.ins(&I::I32Sub),
            AssignOp::Mul => self.ins(&I::I32Mul),
            AssignOp::Div => self.ins(&I::I32DivS),
            AssignOp::Assign => {}
        }
    }

    fn emit_assign(&mut self, name: &str, op: &AssignOp, value: &Expr) {
        if let Some(slot) = self.locals.get(name).cloned() {
            match slot {
                LocalSlot::Single(idx, ty) => {
                    match op {
                        AssignOp::Assign => {
                            self.emit_expr(value, Some(&ty));
                        }
                        _ => {
                            self.ins(&I::LocalGet(idx));
                            self.emit_expr(value, Some(&ty));
                            if ty == ValueType::F32 {
                                self.emit_compound_f32(op);
                            } else {
                                self.emit_compound_i32(op);
                            }
                        }
                    }
                    self.ins(&I::LocalSet(idx));
                }
                LocalSlot::Stereo(l, r) => {
                    self.emit_expr(value, Some(&ValueType::Stereo));
                    self.ins(&I::LocalSet(r));
                    self.ins(&I::LocalSet(l));
                }
                LocalSlot::NotePtr(_) => {}
            }
            return;
        }

        // Voice scalar field
        if let Some(vptr) = self.voice_ptr {
            if let Some(&idx) = self.ctx.checked.voice_by_name.get(name) {
                let f = &self.ctx.checked.voice_fields[idx];
                let ty = field_scalar_ty(&f.decl.ty);
                self.ins(&I::LocalGet(vptr));
                match op {
                    AssignOp::Assign => {
                        self.emit_expr(value, Some(&ty));
                    }
                    _ => {
                        self.ins(&I::LocalGet(vptr));
                        if ty == ValueType::F32 {
                            self.ins(&I::F32Load(mem(f.offset as u64, 2)));
                            self.emit_expr(value, Some(&ty));
                            self.emit_compound_f32(op);
                        } else {
                            self.ins(&I::I32Load(mem(f.offset as u64, 2)));
                            self.emit_expr(value, Some(&ty));
                            self.emit_compound_i32(op);
                        }
                    }
                }
                if ty == ValueType::F32 {
                    self.ins(&I::F32Store(mem(f.offset as u64, 2)));
                } else {
                    self.ins(&I::I32Store(mem(f.offset as u64, 2)));
                }
                return;
            }
        }

        // State scalar field
        if let Some(&idx) = self.ctx.checked.state_by_name.get(name) {
            let f = &self.ctx.checked.state_fields[idx];
            let ty = field_scalar_ty(&f.decl.ty);
            self.ins(&I::I32Const(f.offset as i32));
            match op {
                AssignOp::Assign => {
                    self.emit_expr(value, Some(&ty));
                }
                _ => {
                    self.ins(&I::I32Const(f.offset as i32));
                    if ty == ValueType::F32 {
                        self.ins(&I::F32Load(mem(0, 2)));
                        self.emit_expr(value, Some(&ty));
                        self.emit_compound_f32(op);
                    } else {
                        self.ins(&I::I32Load(mem(0, 2)));
                        self.emit_expr(value, Some(&ty));
                        self.emit_compound_i32(op);
                    }
                }
            }
            if ty == ValueType::F32 {
                self.ins(&I::F32Store(mem(0, 2)));
            } else {
                self.ins(&I::I32Store(mem(0, 2)));
            }
            return;
        }

        // Parameter mutation (inside tool blocks) — auto-clamped to [min, max]
        if let Some(&idx) = self.ctx.checked.param_by_name.get(name) {
            let p = &self.ctx.checked.params[idx];
            let ty = param_value_type(p.decl.kind);
            self.ins(&I::I32Const(p.offset as i32));
            match op {
                AssignOp::Assign => {
                    self.emit_expr(value, Some(&ty));
                }
                _ => {
                    self.emit_load_param(idx);
                    self.emit_expr(value, Some(&ty));
                    if ty == ValueType::F32 {
                        self.emit_compound_f32(op);
                    } else {
                        self.emit_compound_i32(op);
                    }
                }
            }
            // Promote to f64, clamp to [min, max], store.
            match ty {
                ValueType::F32 => self.ins(&I::F64PromoteF32),
                ValueType::I32 | ValueType::Bool => self.ins(&I::F64ConvertI32S),
                _ => {}
            }
            self.ins(&f64c(p.decl.min));
            self.ins(&I::F64Max);
            self.ins(&f64c(p.decl.max));
            self.ins(&I::F64Min);
            self.ins(&I::F64Store(mem(0, 3)));
        }
    }

    /// Push the `f32` at a header offset.
    fn emit_header_f32(&mut self, offset: u32) {
        self.ins(&I::I32Const(offset as i32));
        self.ins(&I::F32Load(mem(0, 2)));
    }

    /// Push `1.0` when any `bits` of the `u32` at a header offset are set,
    /// else `0.0`.
    fn emit_flag(&mut self, offset: u32, bits: u32) {
        self.ins(&I::I32Const(offset as i32));
        self.ins(&I::I32Load(mem(0, 2)));
        self.ins(&I::I32Const(bits as i32));
        self.ins(&I::I32And);
        self.ins(&I::I32Const(0));
        self.ins(&I::I32Ne);
        self.ins(&I::F32ConvertI32U);
    }

    /// Push `1.0` on a track of this kind, else `0.0`.
    fn emit_kind(&mut self, kind: TrackKind) {
        self.ins(&I::I32Const(header::TRACK_KIND as i32));
        self.ins(&I::I32Load(mem(0, 2)));
        self.ins(&I::I32Const(kind as i32));
        self.ins(&I::I32Eq);
        self.ins(&I::F32ConvertI32U);
    }

    fn emit_load_param(&mut self, idx: usize) -> ValueType {
        let p = &self.ctx.checked.params[idx];
        self.ins(&I::I32Const(p.offset as i32));
        self.ins(&I::F64Load(mem(0, 3)));
        match p.decl.kind {
            ParamKind::Float => {
                self.ins(&I::F32DemoteF64);
                ValueType::F32
            }
            ParamKind::Int | ParamKind::Enum => {
                self.ins(&I::F64Nearest);
                self.ins(&I::I32TruncF64S);
                ValueType::I32
            }
            ParamKind::Bool => {
                self.ins(&f64c(0.5));
                self.ins(&I::F64Ge);
                ValueType::Bool
            }
        }
    }

    fn array_info(&self, name: &str) -> (bool, u32, u32) {
        if self.voice_ptr.is_some() {
            if let Some(&idx) = self.ctx.checked.voice_by_name.get(name) {
                let f = &self.ctx.checked.voice_fields[idx];
                if let FieldType::ArrayF32(n) = f.decl.ty {
                    return (true, f.offset, n);
                }
            }
        }
        let idx = self.ctx.checked.state_by_name[name];
        let f = &self.ctx.checked.state_fields[idx];
        let FieldType::ArrayF32(n) = f.decl.ty else {
            unreachable!()
        };
        (false, f.offset, n)
    }

    fn emit_array_elem_addr(&mut self, is_voice: bool, offset: u32, len: u32, index: &Expr) {
        let idx_l = self.alloc(ValType::I32);
        self.emit_expr(index, Some(&ValueType::I32));
        self.ins(&I::LocalTee(idx_l));
        // Clamp index into 0..=(len - 1) so array access can NEVER trap OOB!
        self.ins(&I::I32Const(0));
        self.ins(&I::I32LtS);
        self.ins(&I::If(BlockType::Empty));
        self.ins(&I::I32Const(0));
        self.ins(&I::LocalSet(idx_l));
        self.ins(&I::End);

        self.ins(&I::LocalGet(idx_l));
        self.ins(&I::I32Const(len as i32));
        self.ins(&I::I32GeS);
        self.ins(&I::If(BlockType::Empty));
        self.ins(&I::I32Const((len - 1) as i32));
        self.ins(&I::LocalSet(idx_l));
        self.ins(&I::End);

        if is_voice {
            self.ins(&I::LocalGet(self.voice_ptr.unwrap()));
            self.ins(&I::I32Const(offset as i32));
            self.ins(&I::I32Add);
        } else {
            self.ins(&I::I32Const(offset as i32));
        }
        self.ins(&I::LocalGet(idx_l));
        self.ins(&I::I32Const(4));
        self.ins(&I::I32Mul);
        self.ins(&I::I32Add);
    }

    fn resolve_dsp_ptr(&mut self, target: &str) -> DspType {
        if let Some(vptr) = self.voice_ptr {
            if let Some(&idx) = self.ctx.checked.voice_by_name.get(target) {
                let f = &self.ctx.checked.voice_fields[idx];
                if let FieldType::Dsp(d) = &f.decl.ty {
                    self.ins(&I::LocalGet(vptr));
                    self.ins(&I::I32Const(f.offset as i32));
                    self.ins(&I::I32Add);
                    return d.clone();
                }
            }
        }
        let idx = self.ctx.checked.state_by_name[target];
        let f = &self.ctx.checked.state_fields[idx];
        let FieldType::Dsp(d) = &f.decl.ty else {
            unreachable!()
        };
        self.ins(&I::I32Const(f.offset as i32));
        d.clone()
    }

    fn emit_expr(&mut self, expr: &Expr, hint: Option<&ValueType>) -> ValueType {
        match &expr.kind {
            ExprKind::Float(v) => {
                self.ins(&f32c(*v as f32));
                ValueType::F32
            }
            ExprKind::Int(n) => {
                if hint == Some(&ValueType::F32) {
                    self.ins(&f32c(*n as f32));
                    ValueType::F32
                } else {
                    self.ins(&I::I32Const(*n as i32));
                    ValueType::I32
                }
            }
            ExprKind::Bool(b) => {
                self.ins(&I::I32Const(i32::from(*b)));
                ValueType::Bool
            }
            ExprKind::Str(_) => {
                self.ins(&f32c(0.0));
                ValueType::F32
            }
            ExprKind::Ident(name) => {
                if let Some(slot) = self.locals.get(name).cloned() {
                    return match slot {
                        LocalSlot::Single(idx, ty) => {
                            self.ins(&I::LocalGet(idx));
                            ty
                        }
                        LocalSlot::Stereo(l, r) => {
                            self.ins(&I::LocalGet(l));
                            self.ins(&I::LocalGet(r));
                            ValueType::Stereo
                        }
                        LocalSlot::NotePtr(idx) => {
                            self.ins(&I::LocalGet(idx));
                            ValueType::Note
                        }
                    };
                }
                if let Some(vptr) = self.voice_ptr {
                    if let Some(&idx) = self.ctx.checked.voice_by_name.get(name) {
                        let f = &self.ctx.checked.voice_fields[idx];
                        let ty = field_scalar_ty(&f.decl.ty);
                        self.ins(&I::LocalGet(vptr));
                        if ty == ValueType::F32 {
                            self.ins(&I::F32Load(mem(f.offset as u64, 2)));
                        } else {
                            self.ins(&I::I32Load(mem(f.offset as u64, 2)));
                        }
                        return ty;
                    }
                }
                if let Some(&idx) = self.ctx.checked.state_by_name.get(name) {
                    let f = &self.ctx.checked.state_fields[idx];
                    let ty = field_scalar_ty(&f.decl.ty);
                    self.ins(&I::I32Const(f.offset as i32));
                    if ty == ValueType::F32 {
                        self.ins(&I::F32Load(mem(0, 2)));
                    } else {
                        self.ins(&I::I32Load(mem(0, 2)));
                    }
                    return ty;
                }
                if let Some(&idx) = self.ctx.checked.param_by_name.get(name) {
                    return self.emit_load_param(idx);
                }
                match name.as_str() {
                    "sample_rate" => {
                        self.ins(&I::I32Const(header::SAMPLE_RATE_F32 as i32));
                        self.ins(&I::F32Load(mem(0, 2)));
                    }
                    "inv_sample_rate" => {
                        self.ins(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
                        self.ins(&I::F32Load(mem(0, 2)));
                    }
                    "tempo" => self.emit_header_f32(header::TEMPO),
                    "beat" => self.emit_header_f32(header::BEAT),
                    "bar" => self.emit_header_f32(header::BAR),
                    "bar_start" => self.emit_header_f32(header::BAR_START),
                    "seconds" => self.emit_header_f32(header::SECONDS),
                    "time_sig_num" => self.emit_header_f32(header::TIME_SIG_NUM),
                    "time_sig_den" => self.emit_header_f32(header::TIME_SIG_DEN),
                    "loop_start" => self.emit_header_f32(header::LOOP_START),
                    "loop_end" => self.emit_header_f32(header::LOOP_END),
                    "track_red" => self.emit_header_f32(header::TRACK_RED),
                    "track_green" => self.emit_header_f32(header::TRACK_GREEN),
                    "track_blue" => self.emit_header_f32(header::TRACK_BLUE),
                    "track_channels" => self.emit_header_f32(header::TRACK_CHANNELS),
                    "playing" => {
                        self.emit_flag(header::TRANSPORT_FLAGS, transport_flags::IS_PLAYING)
                    }
                    "recording" => {
                        self.emit_flag(header::TRANSPORT_FLAGS, transport_flags::IS_RECORDING)
                    }
                    "looping" => {
                        self.emit_flag(header::TRANSPORT_FLAGS, transport_flags::IS_LOOP_ACTIVE)
                    }
                    "pre_roll" => {
                        self.emit_flag(header::TRANSPORT_FLAGS, transport_flags::IS_WITHIN_PRE_ROLL)
                    }
                    "offline" => self.emit_flag(header::RENDER_MODE, 1),
                    "has_tempo" => {
                        self.emit_flag(header::TRANSPORT_FLAGS, transport_flags::HAS_TEMPO)
                    }
                    "has_beats" => {
                        self.emit_flag(header::TRANSPORT_FLAGS, transport_flags::HAS_BEATS_TIMELINE)
                    }
                    "has_seconds" => self.emit_flag(
                        header::TRANSPORT_FLAGS,
                        transport_flags::HAS_SECONDS_TIMELINE,
                    ),
                    "has_time_sig" => {
                        self.emit_flag(header::TRANSPORT_FLAGS, transport_flags::HAS_TIME_SIGNATURE)
                    }
                    "has_bar" => {
                        self.emit_flag(header::TRANSPORT_FLAGS, transport_flags::HAS_BAR_POSITION)
                    }
                    "has_track_color" => {
                        self.emit_flag(header::TRACK_FLAGS, pact_spec::track_flags::HAS_COLOR)
                    }
                    "on_audio" => self.emit_kind(TrackKind::Audio),
                    "on_instrument" => self.emit_kind(TrackKind::Instrument),
                    "on_bus" => self.emit_kind(TrackKind::Bus),
                    "on_return" => self.emit_kind(TrackKind::Return),
                    "on_master" => self.emit_kind(TrackKind::Master),
                    "pi" => self.ins(&f32c(PI)),
                    "tau" => self.ins(&f32c(TAU)),
                    _ => self.ins(&f32c(0.0)),
                }
                ValueType::F32
            }
            ExprKind::Field { target, field } => {
                // `note.<field>` — evaluate target (pushes voice_ptr i32)
                let vptr = self.alloc(ValType::I32);
                self.emit_expr(target, Some(&ValueType::Note));
                self.ins(&I::LocalSet(vptr));
                match field.as_str() {
                    "hz" => {
                        // base_hz * exp2(pitch_bend_st / 12.0)
                        self.ins(&I::LocalGet(vptr));
                        self.ins(&I::F32Load(mem(voice_hdr::BASE_HZ as u64, 2)));
                        let bend = self.alloc(ValType::F32);
                        self.ins(&I::I32Const(header::PITCH_BEND_ST as i32));
                        self.ins(&I::F32Load(mem(0, 2)));
                        self.ins(&I::LocalTee(bend));
                        self.ins(&f32c(0.0));
                        self.ins(&I::F32Ne);
                        self.ins(&I::If(BlockType::Result(ValType::F32)));
                        self.ins(&I::LocalGet(bend));
                        self.ins(&f32c(1.0 / 12.0));
                        self.ins(&I::F32Mul);
                        self.ins(&I::Call(self.ctx.math[math_imports::EXP2_F32]));
                        self.ins(&I::Else);
                        self.ins(&f32c(1.0));
                        self.ins(&I::End);
                        self.ins(&I::F32Mul);
                    }
                    "key" => {
                        self.ins(&I::LocalGet(vptr));
                        self.ins(&I::I32Load(mem(voice_hdr::KEY as u64, 2)));
                        self.ins(&I::F32ConvertI32S);
                    }
                    "velocity" => {
                        self.ins(&I::LocalGet(vptr));
                        self.ins(&I::F32Load(mem(voice_hdr::VELOCITY as u64, 2)));
                    }
                    "gate" => {
                        self.ins(&I::LocalGet(vptr));
                        self.ins(&I::I32Load(mem(voice_hdr::GATE as u64, 2)));
                        self.ins(&I::F32ConvertI32S);
                    }
                    "active" => {
                        self.ins(&I::LocalGet(vptr));
                        self.ins(&I::I32Load(mem(voice_hdr::ACTIVE as u64, 2)));
                        self.ins(&I::F32ConvertI32S);
                    }
                    "age" => {
                        self.ins(&I::LocalGet(vptr));
                        self.ins(&I::F32Load(mem(voice_hdr::AGE_SEC as u64, 2)));
                    }
                    _ => self.ins(&f32c(0.0)),
                }
                ValueType::F32
            }
            ExprKind::Index { target, index } => {
                let (is_voice, offset, len) = self.array_info(target);
                self.emit_array_elem_addr(is_voice, offset, len, index);
                self.ins(&I::F32Load(mem(0, 2)));
                ValueType::F32
            }
            ExprKind::Unary { op, expr: inner } => {
                let ty = self.emit_expr(inner, hint);
                match op {
                    UnaryOp::Neg => {
                        if ty == ValueType::F32 {
                            self.ins(&I::F32Neg);
                        } else {
                            let tmp = self.alloc(ValType::I32);
                            self.ins(&I::LocalSet(tmp));
                            self.ins(&I::I32Const(0));
                            self.ins(&I::LocalGet(tmp));
                            self.ins(&I::I32Sub);
                        }
                        ty
                    }
                    UnaryOp::Not => {
                        self.ins(&I::I32Eqz);
                        ValueType::Bool
                    }
                }
            }
            ExprKind::Binary { op, left, right } => {
                if *op == BinOp::And {
                    self.emit_expr(left, Some(&ValueType::Bool));
                    self.ins(&I::If(BlockType::Result(ValType::I32)));
                    self.emit_expr(right, Some(&ValueType::Bool));
                    self.ins(&I::Else);
                    self.ins(&I::I32Const(0));
                    self.ins(&I::End);
                    return ValueType::Bool;
                }
                if *op == BinOp::Or {
                    self.emit_expr(left, Some(&ValueType::Bool));
                    self.ins(&I::If(BlockType::Result(ValType::I32)));
                    self.ins(&I::I32Const(1));
                    self.ins(&I::Else);
                    self.emit_expr(right, Some(&ValueType::Bool));
                    self.ins(&I::End);
                    return ValueType::Bool;
                }
                // Check if left is Int literal promoted to F32 by right
                let promote_left = matches!(left.kind, ExprKind::Int(_)) && self.is_f32_expr(right);
                let lty = self.emit_expr(
                    left,
                    if promote_left {
                        Some(&ValueType::F32)
                    } else {
                        None
                    },
                );
                let _rty = self.emit_expr(right, Some(&lty));
                if lty == ValueType::F32 {
                    match op {
                        BinOp::Add => {
                            self.ins(&I::F32Add);
                            ValueType::F32
                        }
                        BinOp::Sub => {
                            self.ins(&I::F32Sub);
                            ValueType::F32
                        }
                        BinOp::Mul => {
                            self.ins(&I::F32Mul);
                            ValueType::F32
                        }
                        BinOp::Div => {
                            self.ins(&I::F32Div);
                            ValueType::F32
                        }
                        BinOp::Rem => {
                            // a - floor(a / b) * b
                            let b = self.alloc(ValType::F32);
                            let a = self.alloc(ValType::F32);
                            self.ins(&I::LocalSet(b));
                            self.ins(&I::LocalSet(a));
                            self.ins(&I::LocalGet(a));
                            self.ins(&I::LocalGet(a));
                            self.ins(&I::LocalGet(b));
                            self.ins(&I::F32Div);
                            self.ins(&I::F32Floor);
                            self.ins(&I::LocalGet(b));
                            self.ins(&I::F32Mul);
                            self.ins(&I::F32Sub);
                            ValueType::F32
                        }
                        BinOp::Eq => {
                            self.ins(&I::F32Eq);
                            ValueType::Bool
                        }
                        BinOp::Ne => {
                            self.ins(&I::F32Ne);
                            ValueType::Bool
                        }
                        BinOp::Lt => {
                            self.ins(&I::F32Lt);
                            ValueType::Bool
                        }
                        BinOp::Le => {
                            self.ins(&I::F32Le);
                            ValueType::Bool
                        }
                        BinOp::Gt => {
                            self.ins(&I::F32Gt);
                            ValueType::Bool
                        }
                        BinOp::Ge => {
                            self.ins(&I::F32Ge);
                            ValueType::Bool
                        }
                        BinOp::And | BinOp::Or => unreachable!(),
                    }
                } else {
                    match op {
                        BinOp::Add => {
                            self.ins(&I::I32Add);
                            ValueType::I32
                        }
                        BinOp::Sub => {
                            self.ins(&I::I32Sub);
                            ValueType::I32
                        }
                        BinOp::Mul => {
                            self.ins(&I::I32Mul);
                            ValueType::I32
                        }
                        BinOp::Div => {
                            self.ins(&I::I32DivS);
                            ValueType::I32
                        }
                        BinOp::Rem => {
                            self.ins(&I::I32RemS);
                            ValueType::I32
                        }
                        BinOp::Eq => {
                            self.ins(&I::I32Eq);
                            ValueType::Bool
                        }
                        BinOp::Ne => {
                            self.ins(&I::I32Ne);
                            ValueType::Bool
                        }
                        BinOp::Lt => {
                            self.ins(&I::I32LtS);
                            ValueType::Bool
                        }
                        BinOp::Le => {
                            self.ins(&I::I32LeS);
                            ValueType::Bool
                        }
                        BinOp::Gt => {
                            self.ins(&I::I32GtS);
                            ValueType::Bool
                        }
                        BinOp::Ge => {
                            self.ins(&I::I32GeS);
                            ValueType::Bool
                        }
                        BinOp::And | BinOp::Or => unreachable!(),
                    }
                }
            }
            ExprKind::Call { callee, args } => self.emit_call(callee, args),
            ExprKind::MethodCall {
                target,
                method,
                args,
            } => self.emit_method_call(target, method, args),
            ExprKind::Tuple(a, b) => {
                self.emit_expr(a, Some(&ValueType::F32));
                self.emit_expr(b, Some(&ValueType::F32));
                ValueType::Stereo
            }
            ExprKind::IfExpr {
                cond,
                then_branch,
                else_branch,
            } => {
                self.emit_expr(cond, Some(&ValueType::Bool));
                let res_ty = self.infer_expr_ty(then_branch, hint);
                let bt = match res_ty {
                    ValueType::F32 => BlockType::Result(ValType::F32),
                    ValueType::I32 | ValueType::Bool => BlockType::Result(ValType::I32),
                    _ => BlockType::Empty,
                };
                self.ins(&I::If(bt));
                self.emit_expr(then_branch, Some(&res_ty));
                self.ins(&I::Else);
                self.emit_expr(else_branch, Some(&res_ty));
                self.ins(&I::End);
                res_ty
            }
        }
    }

    fn emit_call(&mut self, callee: &str, args: &[Expr]) -> ValueType {
        match callee {
            "f32" => {
                let ty = self.emit_expr(&args[0], None);
                if ty != ValueType::F32 {
                    self.ins(&I::F32ConvertI32S);
                }
                return ValueType::F32;
            }
            "i32" => {
                let ty = self.emit_expr(&args[0], None);
                if ty == ValueType::F32 {
                    self.ins(&I::I32TruncF32S);
                }
                return ValueType::I32;
            }
            "arg" => {
                let (args_ptr, args_len) = self.tool_args.unwrap();
                let ExprKind::Str(key) = &args[0].kind else {
                    unreachable!()
                };
                let (pat_ptr, pat_len) = self.ctx.checked.arg_patterns[key];
                self.ins(&I::LocalGet(args_ptr));
                self.ins(&I::LocalGet(args_len));
                self.ins(&I::I32Const(pat_ptr as i32));
                self.ins(&I::I32Const(pat_len as i32));
                self.emit_expr(&args[1], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.std.arg_f32.unwrap()));
                return ValueType::F32;
            }
            "sin" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::SIN_F32]));
                return ValueType::F32;
            }
            "cos" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::COS_F32]));
                return ValueType::F32;
            }
            "tan" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::TAN_F32]));
                return ValueType::F32;
            }
            "tanh" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::TANH_F32]));
                return ValueType::F32;
            }
            "exp" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::EXP_F32]));
                return ValueType::F32;
            }
            "exp2" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::EXP2_F32]));
                return ValueType::F32;
            }
            "ln" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::LN_F32]));
                return ValueType::F32;
            }
            "log2" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::LOG2_F32]));
                return ValueType::F32;
            }
            "pow" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.emit_expr(&args[1], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.math[math_imports::POW_F32]));
                return ValueType::F32;
            }
            "sqrt" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&f32c(0.0));
                self.ins(&I::F32Max);
                self.ins(&I::F32Sqrt);
                return ValueType::F32;
            }
            "abs" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::F32Abs);
                return ValueType::F32;
            }
            "floor" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::F32Floor);
                return ValueType::F32;
            }
            "ceil" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::F32Ceil);
                return ValueType::F32;
            }
            "trunc" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::F32Trunc);
                return ValueType::F32;
            }
            "min" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.emit_expr(&args[1], Some(&ValueType::F32));
                self.ins(&I::F32Min);
                return ValueType::F32;
            }
            "max" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.emit_expr(&args[1], Some(&ValueType::F32));
                self.ins(&I::F32Max);
                return ValueType::F32;
            }
            "clamp" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.emit_expr(&args[1], Some(&ValueType::F32));
                self.ins(&I::F32Max);
                self.emit_expr(&args[2], Some(&ValueType::F32));
                self.ins(&I::F32Min);
                return ValueType::F32;
            }
            "lerp" => {
                let a = self.alloc(ValType::F32);
                let b = self.alloc(ValType::F32);
                let t = self.alloc(ValType::F32);
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::LocalSet(a));
                self.emit_expr(&args[1], Some(&ValueType::F32));
                self.ins(&I::LocalSet(b));
                self.emit_expr(&args[2], Some(&ValueType::F32));
                self.ins(&I::LocalSet(t));
                self.ins(&I::LocalGet(a));
                self.ins(&I::LocalGet(t));
                self.ins(&I::LocalGet(b));
                self.ins(&I::LocalGet(a));
                self.ins(&I::F32Sub);
                self.ins(&I::F32Mul);
                self.ins(&I::F32Add);
                return ValueType::F32;
            }
            "wrap" => {
                let x = self.alloc(ValType::F32);
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::LocalTee(x));
                self.ins(&I::LocalGet(x));
                self.ins(&I::F32Floor);
                self.ins(&I::F32Sub);
                return ValueType::F32;
            }
            "soft_clip" => {
                let x = self.alloc(ValType::F32);
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::LocalTee(x));
                self.ins(&f32c(1.0));
                self.ins(&I::LocalGet(x));
                self.ins(&I::F32Abs);
                self.ins(&I::F32Add);
                self.ins(&I::F32Div);
                return ValueType::F32;
            }
            "db_to_lin" => {
                // 10^(db/20) = 2^(db * log2(10)/20)
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&f32c(0.166_096_4));
                self.ins(&I::F32Mul);
                self.ins(&I::Call(self.ctx.math[math_imports::EXP2_F32]));
                return ValueType::F32;
            }
            "lin_to_db" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::F32Abs);
                self.ins(&f32c(1e-12));
                self.ins(&I::F32Max);
                self.ins(&I::Call(self.ctx.math[math_imports::LOG2_F32]));
                self.ins(&f32c(6.020_6));
                self.ins(&I::F32Mul);
                return ValueType::F32;
            }
            "midi_to_hz" => {
                self.ins(&f32c(440.0));
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&f32c(69.0));
                self.ins(&I::F32Sub);
                self.ins(&f32c(1.0 / 12.0));
                self.ins(&I::F32Mul);
                self.ins(&I::Call(self.ctx.math[math_imports::EXP2_F32]));
                self.ins(&I::F32Mul);
                return ValueType::F32;
            }
            "sine" => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&f32c(TAU));
                self.ins(&I::F32Mul);
                self.ins(&I::Call(self.ctx.math[math_imports::SIN_F32]));
                return ValueType::F32;
            }
            "tri" | "tri_blep" => {
                // 1.0 - 4.0 * abs(wrap(phase + 0.25) - 0.5)
                let p = self.alloc(ValType::F32);
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&f32c(0.25));
                self.ins(&I::F32Add);
                self.ins(&I::LocalTee(p));
                self.ins(&I::LocalGet(p));
                self.ins(&I::F32Floor);
                self.ins(&I::F32Sub);
                self.ins(&f32c(0.5));
                self.ins(&I::F32Sub);
                self.ins(&I::F32Abs);
                self.ins(&f32c(4.0));
                self.ins(&I::F32Mul);
                self.ins(&I::LocalSet(p));
                self.ins(&f32c(1.0));
                self.ins(&I::LocalGet(p));
                self.ins(&I::F32Sub);
                return ValueType::F32;
            }
            "saw_blep" => {
                // 2*phase - 1 - polyblep(phase, dt)
                let p = self.alloc(ValType::F32);
                let dt = self.alloc(ValType::F32);
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::LocalSet(p));
                self.emit_expr(&args[1], Some(&ValueType::F32));
                self.ins(&I::LocalSet(dt));
                self.ins(&I::LocalGet(p));
                self.ins(&f32c(2.0));
                self.ins(&I::F32Mul);
                self.ins(&f32c(1.0));
                self.ins(&I::F32Sub);
                self.ins(&I::LocalGet(p));
                self.ins(&I::LocalGet(dt));
                self.ins(&I::Call(self.ctx.std.polyblep.unwrap()));
                self.ins(&I::F32Sub);
                return ValueType::F32;
            }
            "square_blep" => {
                let p = self.alloc(ValType::F32);
                let dt = self.alloc(ValType::F32);
                let pw = self.alloc(ValType::F32);
                let p2 = self.alloc(ValType::F32);
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::LocalSet(p));
                self.emit_expr(&args[1], Some(&ValueType::F32));
                self.ins(&I::LocalSet(dt));
                if args.len() == 3 {
                    self.emit_expr(&args[2], Some(&ValueType::F32));
                    self.ins(&f32c(0.05));
                    self.ins(&I::F32Max);
                    self.ins(&f32c(0.95));
                    self.ins(&I::F32Min);
                } else {
                    self.ins(&f32c(0.5));
                }
                self.ins(&I::LocalSet(pw));

                // raw = (p < pw) ? 1.0 : -1.0
                self.ins(&I::LocalGet(p));
                self.ins(&I::LocalGet(pw));
                self.ins(&I::F32Lt);
                self.ins(&I::If(BlockType::Result(ValType::F32)));
                self.ins(&f32c(1.0));
                self.ins(&I::Else);
                self.ins(&f32c(-1.0));
                self.ins(&I::End);
                // + polyblep(p, dt)
                self.ins(&I::LocalGet(p));
                self.ins(&I::LocalGet(dt));
                self.ins(&I::Call(self.ctx.std.polyblep.unwrap()));
                self.ins(&I::F32Add);
                // - polyblep(wrap(p + 1.0 - pw), dt)
                self.ins(&I::LocalGet(p));
                self.ins(&f32c(1.0));
                self.ins(&I::F32Add);
                self.ins(&I::LocalGet(pw));
                self.ins(&I::F32Sub);
                self.ins(&I::LocalTee(p2));
                self.ins(&I::LocalGet(p2));
                self.ins(&I::F32Floor);
                self.ins(&I::F32Sub);
                self.ins(&I::LocalGet(dt));
                self.ins(&I::Call(self.ctx.std.polyblep.unwrap()));
                self.ins(&I::F32Sub);
                return ValueType::F32;
            }
            "noise" => {
                self.ins(&I::Call(self.ctx.std.noise.unwrap()));
                return ValueType::F32;
            }
            // The position in a cycle of `period` quarter notes, in f64 from
            // this frame's beat: x - floor(x) with x = beat / period.
            "beat_phase" => {
                let x = self.alloc(ValType::F64);
                self.ins(&I::I32Const(header::BEAT_F64 as i32));
                self.ins(&I::F64Load(mem(0, 3)));
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::F64PromoteF32);
                self.ins(&I::F64Div);
                self.ins(&I::LocalTee(x));
                self.ins(&I::LocalGet(x));
                self.ins(&I::F64Floor);
                self.ins(&I::F64Sub);
                self.ins(&I::F32DemoteF64);
                // Rounding to f32 never reaches the next cycle.
                self.ins(&f32c(f32::from_bits(0x3F7F_FFFF)));
                self.ins(&I::F32Min);
                return ValueType::F32;
            }
            _ => {}
        }

        // User helper function
        let fn_idx = self.ctx.checked.fn_by_name[callee];
        let decl = &self.ctx.checked.program.functions[fn_idx];
        for (a, p) in args.iter().zip(&decl.params) {
            self.emit_expr(a, Some(&p.ty));
        }
        let wasm_id = self.ctx.user_fns[callee];
        self.ins(&I::Call(wasm_id));
        decl.ret.clone()
    }

    fn emit_method_call(&mut self, target: &str, method: &str, args: &[Expr]) -> ValueType {
        let dsp = self.resolve_dsp_ptr(target);
        match (dsp, method) {
            (DspType::Svf, m @ ("lowpass" | "highpass" | "bandpass" | "notch")) => {
                let mode = match m {
                    "lowpass" => 0,
                    "highpass" => 1,
                    "bandpass" => 2,
                    _ => 3,
                };
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&I::I32Const(mode));
                self.ins(&I::Call(self.ctx.std.svf.unwrap()));
                ValueType::F32
            }
            (DspType::OnePole, m @ ("lowpass" | "highpass")) => {
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&I::I32Const(i32::from(m == "highpass")));
                self.ins(&I::Call(self.ctx.std.onepole.unwrap()));
                ValueType::F32
            }
            (DspType::Biquad, m @ ("lowpass" | "highpass" | "bandpass")) => {
                let mode = match m {
                    "lowpass" => 0,
                    "highpass" => 1,
                    _ => 2,
                };
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&f32c(0.0)); // db unused
                self.ins(&I::I32Const(mode));
                self.ins(&I::Call(self.ctx.std.biquad.unwrap()));
                ValueType::F32
            }
            (DspType::Biquad, m @ ("peak" | "lowshelf" | "highshelf")) => {
                let mode = match m {
                    "peak" => 3,
                    "lowshelf" => 4,
                    _ => 5,
                };
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&I::I32Const(mode));
                self.ins(&I::Call(self.ctx.std.biquad.unwrap()));
                ValueType::F32
            }
            (DspType::Adsr, "tick") => {
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&I::Call(self.ctx.std.adsr.unwrap()));
                ValueType::F32
            }
            (DspType::Adsr, "is_active") => {
                self.ins(&I::I32Load(mem(0, 2)));
                self.ins(&I::I32Const(0));
                self.ins(&I::I32Ne);
                ValueType::Bool
            }
            (DspType::Smooth, "tick") => {
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&I::Call(self.ctx.std.smooth.unwrap()));
                ValueType::F32
            }
            (DspType::EnvFollower, "tick") => {
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&I::Call(self.ctx.std.env_follower.unwrap()));
                ValueType::F32
            }
            (DspType::Delay(_), "write") => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.std.delay_write.unwrap()));
                ValueType::Unit
            }
            (DspType::Delay(_), "read" | "tap") => {
                self.emit_expr(&args[0], Some(&ValueType::F32));
                self.ins(&I::Call(self.ctx.std.delay_read.unwrap()));
                ValueType::F32
            }
            (DspType::Delay(_), "process") => {
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&I::Call(self.ctx.std.delay_process.unwrap()));
                ValueType::F32
            }
            (DspType::Allpass(_), "tick") => {
                for a in args {
                    self.emit_expr(a, Some(&ValueType::F32));
                }
                self.ins(&I::Call(self.ctx.std.allpass_tick.unwrap()));
                ValueType::F32
            }
            _ => unreachable!(),
        }
    }

    fn is_f32_expr(&self, expr: &Expr) -> bool {
        self.infer_expr_ty(expr, None) == ValueType::F32
    }

    fn infer_expr_ty(&self, expr: &Expr, hint: Option<&ValueType>) -> ValueType {
        match &expr.kind {
            ExprKind::Float(_) | ExprKind::Field { .. } | ExprKind::Index { .. } => ValueType::F32,
            ExprKind::Int(_) => hint.cloned().unwrap_or(ValueType::I32),
            ExprKind::Bool(_) => ValueType::Bool,
            ExprKind::Tuple(_, _) => ValueType::Stereo,
            ExprKind::Ident(name) => {
                if let Some(slot) = self.locals.get(name) {
                    return match slot {
                        LocalSlot::Single(_, ty) => ty.clone(),
                        LocalSlot::Stereo(_, _) => ValueType::Stereo,
                        LocalSlot::NotePtr(_) => ValueType::Note,
                    };
                }
                if self.voice_ptr.is_some() {
                    if let Some(&idx) = self.ctx.checked.voice_by_name.get(name) {
                        return field_scalar_ty(&self.ctx.checked.voice_fields[idx].decl.ty);
                    }
                }
                if let Some(&idx) = self.ctx.checked.state_by_name.get(name) {
                    return field_scalar_ty(&self.ctx.checked.state_fields[idx].decl.ty);
                }
                if let Some(&idx) = self.ctx.checked.param_by_name.get(name) {
                    return param_value_type(self.ctx.checked.params[idx].decl.kind);
                }
                ValueType::F32
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Not => ValueType::Bool,
                UnaryOp::Neg => self.infer_expr_ty(inner, hint),
            },
            ExprKind::Binary { op, left, right } => match op {
                BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::And
                | BinOp::Or => ValueType::Bool,
                _ => {
                    let lt = self.infer_expr_ty(left, None);
                    if lt == ValueType::F32 || self.infer_expr_ty(right, None) == ValueType::F32 {
                        ValueType::F32
                    } else {
                        ValueType::I32
                    }
                }
            },
            ExprKind::Call { callee, .. } => {
                if callee == "i32" {
                    ValueType::I32
                } else if let Some(&idx) = self.ctx.checked.fn_by_name.get(callee) {
                    self.ctx.checked.program.functions[idx].ret.clone()
                } else {
                    ValueType::F32
                }
            }
            ExprKind::MethodCall { method, .. } => {
                if method == "is_active" {
                    ValueType::Bool
                } else if method == "write" {
                    ValueType::Unit
                } else {
                    ValueType::F32
                }
            }
            ExprKind::IfExpr { then_branch, .. } => self.infer_expr_ty(then_branch, hint),
            ExprKind::Str(_) => ValueType::F32,
        }
    }
}

fn field_scalar_ty(ty: &FieldType) -> ValueType {
    match ty {
        FieldType::F32 => ValueType::F32,
        FieldType::I32 => ValueType::I32,
        FieldType::Bool => ValueType::Bool,
        _ => ValueType::F32,
    }
}

fn emit_user_fn(
    ctx: &EmitCtx<'_>,
    decl: &FnDecl,
    voice_ptr: Option<u32>,
    tool_args: Option<(u32, u32)>,
) -> Function {
    let param_count = if tool_args.is_some() {
        2
    } else {
        params_to_wasm(&decl.params).len() as u32
    };
    let mut b = FnBuilder::new(ctx, param_count, voice_ptr, tool_args);
    let mut p_idx = 0u32;
    for p in &decl.params {
        match p.ty {
            ValueType::F32 | ValueType::I32 | ValueType::Bool => {
                b.locals
                    .insert(p.name.clone(), LocalSlot::Single(p_idx, p.ty.clone()));
                p_idx += 1;
            }
            ValueType::Note => {
                b.locals.insert(p.name.clone(), LocalSlot::NotePtr(p_idx));
                p_idx += 1;
            }
            ValueType::Stereo => {
                b.locals
                    .insert(p.name.clone(), LocalSlot::Stereo(p_idx, p_idx + 1));
                p_idx += 2;
            }
            ValueType::Unit => {}
        }
    }
    b.emit_block(&decl.body, Some(&decl.ret));
    b.finish()
}

fn emit_reset(ctx: &EmitCtx<'_>, fn_track_changed: Option<u32>) -> Function {
    let checked = ctx.checked;
    let mut b = FnBuilder::new(ctx, 0, None, None);

    // Zero all dynamic state & voice memory `[state_base..dynamic_end]`
    let clear_len = checked.dynamic_end.saturating_sub(checked.state_base);
    if clear_len > 0 {
        b.ins(&I::I32Const(checked.state_base as i32));
        b.ins(&I::I32Const(0));
        b.ins(&I::I32Const(clear_len as i32));
        b.ins(&I::MemoryFill(0));
    }

    // Zero telemetry slots
    let telem_len = checked.state_base.saturating_sub(checked.telemetry_base);
    if telem_len > 0 {
        b.ins(&I::I32Const(checked.telemetry_base as i32));
        b.ins(&I::I32Const(0));
        b.ins(&I::I32Const(telem_len as i32));
        b.ins(&I::MemoryFill(0));
    }

    // Seed deterministic RNG and reset pitch bend & voice birth counter
    b.ins(&I::I32Const(header::RNG_STATE as i32));
    b.ins(&I::I32Const(0x1234_5678));
    b.ins(&I::I32Store(mem(0, 2)));
    b.ins(&I::I32Const(header::PITCH_BEND_ST as i32));
    b.ins(&f32c(0.0));
    b.ins(&I::F32Store(mem(0, 2)));
    b.ins(&I::I32Const(header::BIRTH_COUNTER as i32));
    b.ins(&I::I32Const(0));
    b.ins(&I::I32Store(mem(0, 2)));

    // Initialize Delay / Allpass capacities and state field initializers
    for f in &checked.state_fields {
        match &f.decl.ty {
            FieldType::Dsp(DspType::Delay(cap) | DspType::Allpass(cap)) => {
                b.ins(&I::I32Const((f.offset + 4) as i32));
                b.ins(&I::I32Const(*cap as i32));
                b.ins(&I::I32Store(mem(0, 2)));
            }
            _ => {
                if let Some(init) = &f.decl.init {
                    let ty = field_scalar_ty(&f.decl.ty);
                    b.ins(&I::I32Const(f.offset as i32));
                    b.emit_expr(init, Some(&ty));
                    if ty == ValueType::F32 {
                        b.ins(&I::F32Store(mem(0, 2)));
                    } else {
                        b.ins(&I::I32Store(mem(0, 2)));
                    }
                }
            }
        }
    }

    // State a plugin sets from its track comes back after a reset, once the
    // host has told it the track.
    if let Some(id) = fn_track_changed {
        b.ins(&I::I32Const(header::TRACK_GIVEN as i32));
        b.ins(&I::I32Load(mem(0, 2)));
        b.ins(&I::If(BlockType::Empty));
        b.ins(&I::Call(id));
        b.ins(&I::End);
    }

    b.finish()
}

fn emit_init(checked: &CheckedProgram, fn_reset: u32) -> Function {
    // params: 0=rate (f64), 1=max_block (i32), 2=in_ch (i32), 3=out_ch (i32)
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(header::SAMPLE_RATE_F64 as i32));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F64Store(mem(0, 3)));

    f.instruction(&I::I32Const(header::SAMPLE_RATE_F32 as i32));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32DemoteF64);
    f.instruction(&I::F32Store(mem(0, 2)));

    f.instruction(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
    f.instruction(&f32c(1.0));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F32DemoteF64);
    f.instruction(&I::F32Div);
    f.instruction(&I::F32Store(mem(0, 2)));

    f.instruction(&I::I32Const(header::MAX_BLOCK as i32));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32Store(mem(0, 2)));

    f.instruction(&I::I32Const(header::IN_CHANNELS as i32));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::I32Store(mem(0, 2)));

    f.instruction(&I::I32Const(header::OUT_CHANNELS as i32));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::I32Store(mem(0, 2)));

    // Until the host says otherwise: 120 BPM in 4/4.
    f.instruction(&I::I32Const(header::TEMPO as i32));
    f.instruction(&f32c(120.0));
    f.instruction(&I::F32Store(mem(0, 2)));
    for addr in [header::TIME_SIG_NUM, header::TIME_SIG_DEN] {
        f.instruction(&I::I32Const(addr as i32));
        f.instruction(&f32c(4.0));
        f.instruction(&I::F32Store(mem(0, 2)));
    }
    f.instruction(&I::I32Const(header::BAR_LEN_PPQ as i32));
    f.instruction(&f64c(4.0));
    f.instruction(&I::F64Store(mem(0, 3)));

    for p in &checked.params {
        f.instruction(&I::I32Const(p.offset as i32));
        f.instruction(&f64c(p.decl.default));
        f.instruction(&I::F64Store(mem(0, 3)));
    }

    f.instruction(&I::Call(fn_reset));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::End);
    f
}

fn emit_set_param(checked: &CheckedProgram) -> Function {
    // params: 0=id (i32), 1=val (f64)
    let mut f = Function::new([]);
    for p in &checked.params {
        f.instruction(&I::LocalGet(0));
        f.instruction(&I::I32Const(p.id as i32));
        f.instruction(&I::I32Eq);
        f.instruction(&I::If(BlockType::Empty));
        f.instruction(&I::I32Const(p.offset as i32));
        f.instruction(&I::LocalGet(1));
        f.instruction(&f64c(p.decl.min));
        f.instruction(&I::F64Max);
        f.instruction(&f64c(p.decl.max));
        f.instruction(&I::F64Min);
        f.instruction(&I::F64Store(mem(0, 3)));
        f.instruction(&I::Return);
        f.instruction(&I::End);
    }
    f.instruction(&I::End);
    f
}

fn emit_get_param(checked: &CheckedProgram) -> Function {
    // params: 0=id (i32) -> f64
    let mut f = Function::new([]);
    for p in &checked.params {
        f.instruction(&I::LocalGet(0));
        f.instruction(&I::I32Const(p.id as i32));
        f.instruction(&I::I32Eq);
        f.instruction(&I::If(BlockType::Empty));
        f.instruction(&I::I32Const(p.offset as i32));
        f.instruction(&I::F64Load(mem(0, 3)));
        f.instruction(&I::Return);
        f.instruction(&I::End);
    }
    f.instruction(&f64c(0.0));
    f.instruction(&I::End);
    f
}

/// This frame's `beat`, `bar`, `bar_start` and `seconds` into the header,
/// from the block's transport and the frame index in local `frame` (i32),
/// with scratch locals `pos` (i64) and `x` (f64). The beat follows the tempo
/// anchor in the spec's order, so it is the same however blocks are split.
fn frame_values(frame: u32, pos: u32, x: u32, beats: bool, seconds: bool) -> Vec<I<'static>> {
    let load_f64 = |addr: u32| [I::I32Const(addr as i32), I::F64Load(mem(0, 3))];
    let has = |bit: u32| {
        [
            I::I32Const(header::TRANSPORT_FLAGS as i32),
            I::I32Load(mem(0, 2)),
            I::I32Const(bit as i32),
            I::I32And,
        ]
    };
    let mut out = vec![
        I::I32Const(header::SAMPLE_POS as i32),
        I::I64Load(mem(0, 3)),
        I::LocalGet(frame),
        I::I64ExtendI32U,
        I::I64Add,
        I::LocalSet(pos),
    ];
    if beats {
        out.push(I::I32Const(header::BEAT_F64 as i32));
        out.extend(load_f64(header::TEMPO_START_PPQ));
        out.extend([
            I::LocalGet(pos),
            I::I32Const(header::TEMPO_START_SAMPLE as i32),
            I::I64Load(mem(0, 3)),
            I::I64Sub,
            I::F64ConvertI64S,
        ]);
        out.extend(load_f64(header::PPQ_PER_SAMPLE));
        out.extend([I::F64Mul, I::F64Add, I::LocalTee(x), I::F64Store(mem(0, 3))]);
        out.extend([
            I::I32Const(header::BEAT as i32),
            I::LocalGet(x),
            I::F32DemoteF64,
            I::F32Store(mem(0, 2)),
        ]);
        // The bars crossed since the block's bar started.
        out.extend(has(transport_flags::HAS_BAR_POSITION));
        out.push(I::If(BlockType::Empty));
        out.push(I::LocalGet(x));
        out.extend(load_f64(header::BAR_START_PPQ));
        out.push(I::F64Sub);
        out.extend(load_f64(header::BAR_LEN_PPQ));
        out.extend([I::F64Div, I::F64Floor, I::LocalSet(x)]);
        out.extend([
            I::I32Const(header::BAR as i32),
            I::I32Const(header::BAR_NUMBER as i32),
            I::I32Load(mem(0, 2)),
            I::F64ConvertI32S,
            I::LocalGet(x),
            I::F64Add,
            I::F32DemoteF64,
            I::F32Store(mem(0, 2)),
        ]);
        out.push(I::I32Const(header::BAR_START as i32));
        out.extend(load_f64(header::BAR_START_PPQ));
        out.push(I::LocalGet(x));
        out.extend(load_f64(header::BAR_LEN_PPQ));
        out.extend([
            I::F64Mul,
            I::F64Add,
            I::F32DemoteF64,
            I::F32Store(mem(0, 2)),
            I::Else,
            I::I32Const(header::BAR as i32),
            f32c(0.0),
            I::F32Store(mem(0, 2)),
            I::I32Const(header::BAR_START as i32),
            f32c(0.0),
            I::F32Store(mem(0, 2)),
            I::End,
        ]);
    }
    if seconds {
        out.push(I::I32Const(header::SECONDS as i32));
        out.extend(has(transport_flags::HAS_SECONDS_TIMELINE));
        out.extend([
            I::If(BlockType::Result(ValType::F32)),
            I::LocalGet(pos),
            I::F64ConvertI64S,
        ]);
        out.extend(load_f64(header::SAMPLE_RATE_F64));
        out.push(I::F64Div);
        out.extend(load_f64(header::SECONDS_OFFSET));
        out.extend([
            I::F64Add,
            I::F32DemoteF64,
            I::Else,
            f32c(0.0),
            I::End,
            I::F32Store(mem(0, 2)),
        ]);
    }
    out
}

/// `pact_set_transport(info_ptr, info_len)`: copy the record into the header
/// with the defaults of a value the host doesn't give, and work out the
/// block's first frame.
fn emit_set_transport(checked: &CheckedProgram) -> Function {
    // params: 0=ptr, 1=len
    // locals: 2=flags (i32), 3=pos (i64), 4=x (f64), 5=tempo (f64), 6=frame (i32),
    //         7=num (i32), 8=den (i32)
    let mut f = Function::new([
        (1, ValType::I32),
        (1, ValType::I64),
        (1, ValType::F64),
        (1, ValType::F64),
        (3, ValType::I32),
    ]);
    let (ptr, flags, tempo, num, den) = (0, 2, 5, 7, 8);
    let mut ins = |i: &I<'_>| {
        f.instruction(i);
    };
    let has = |bit: u32| {
        [
            I::LocalGet(flags),
            I::I32Const(bit as i32),
            I::I32And,
            I::If(BlockType::Empty),
        ]
    };
    let store_f64 = |addr: u32, offset: u64| {
        [
            I::I32Const(addr as i32),
            I::LocalGet(ptr),
            I::F64Load(mem(offset, 3)),
            I::F64Store(mem(0, 3)),
        ]
    };
    let store_i64 = |addr: u32, offset: u64| {
        [
            I::I32Const(addr as i32),
            I::LocalGet(ptr),
            I::I64Load(mem(offset, 3)),
            I::I64Store(mem(0, 3)),
        ]
    };
    let set_f64 = |addr: u32, v: f64| [I::I32Const(addr as i32), f64c(v), I::F64Store(mem(0, 3))];
    let set_f32 = |addr: u32, v: f32| [I::I32Const(addr as i32), f32c(v), I::F32Store(mem(0, 2))];

    // A shorter record is not this ABI's.
    for i in [
        I::LocalGet(1),
        I::I32Const(TRANSPORT_SIZE as i32),
        I::I32LtU,
        I::If(BlockType::Empty),
        I::Return,
        I::End,
        I::LocalGet(ptr),
        I::I32Load(mem(0, 2)),
        I::LocalSet(flags),
        I::I32Const(header::TRANSPORT_FLAGS as i32),
        I::LocalGet(flags),
        I::I32Store(mem(0, 2)),
        // The render mode follows `IS_OFFLINE`.
        I::I32Const(header::RENDER_MODE as i32),
        I::LocalGet(flags),
        I::I32Const(9),
        I::I32ShrU,
        I::I32Const(1),
        I::I32And,
        I::I32Store(mem(0, 2)),
    ] {
        ins(&i);
    }
    for i in store_i64(header::SAMPLE_POS, 16) {
        ins(&i);
    }
    // The tempo, 120 BPM without one.
    for i in has(transport_flags::HAS_TEMPO) {
        ins(&i);
    }
    for i in [
        I::LocalGet(ptr),
        I::F64Load(mem(24, 3)),
        I::LocalSet(tempo),
        I::Else,
        f64c(120.0),
        I::LocalSet(tempo),
        I::End,
        I::I32Const(header::TEMPO as i32),
        I::LocalGet(tempo),
        I::F32DemoteF64,
        I::F32Store(mem(0, 2)),
    ] {
        ins(&i);
    }
    // The beat timeline and its tempo anchor. Without a tempo the beat
    // holds still at `ppq_pos`; without a timeline it is 0.
    for i in has(transport_flags::HAS_BEATS_TIMELINE) {
        ins(&i);
    }
    for i in has(transport_flags::HAS_TEMPO) {
        ins(&i);
    }
    for i in store_i64(header::TEMPO_START_SAMPLE, 56)
        .into_iter()
        .chain(store_f64(header::TEMPO_START_PPQ, 64))
    {
        ins(&i);
    }
    for i in [
        I::I32Const(header::PPQ_PER_SAMPLE as i32),
        I::LocalGet(tempo),
        f64c(60.0),
        I::I32Const(header::SAMPLE_RATE_F64 as i32),
        I::F64Load(mem(0, 3)),
        I::F64Mul,
        I::F64Div,
        I::F64Store(mem(0, 3)),
        I::Else,
    ] {
        ins(&i);
    }
    for i in store_i64(header::TEMPO_START_SAMPLE, 16)
        .into_iter()
        .chain(store_f64(header::TEMPO_START_PPQ, 32))
        .chain(set_f64(header::PPQ_PER_SAMPLE, 0.0))
    {
        ins(&i);
    }
    ins(&I::End);
    ins(&I::Else);
    for i in store_i64(header::TEMPO_START_SAMPLE, 16)
        .into_iter()
        .chain(set_f64(header::TEMPO_START_PPQ, 0.0))
        .chain(set_f64(header::PPQ_PER_SAMPLE, 0.0))
    {
        ins(&i);
    }
    ins(&I::End);
    // The time signature, 4/4 without a valid one, and the bar's length.
    for i in [
        I::LocalGet(ptr),
        I::I32Load(mem(4, 2)),
        I::LocalSet(num),
        I::LocalGet(ptr),
        I::I32Load(mem(8, 2)),
        I::LocalSet(den),
        I::LocalGet(flags),
        I::I32Const(transport_flags::HAS_TIME_SIGNATURE as i32),
        I::I32And,
        I::I32Const(0),
        I::I32Ne,
        I::LocalGet(num),
        I::I32Const(0),
        I::I32Ne,
        I::I32And,
        I::LocalGet(den),
        I::I32Const(0),
        I::I32Ne,
        I::I32And,
        I::If(BlockType::Empty),
        I::I32Const(header::TIME_SIG_NUM as i32),
        I::LocalGet(num),
        I::F32ConvertI32U,
        I::F32Store(mem(0, 2)),
        I::I32Const(header::TIME_SIG_DEN as i32),
        I::LocalGet(den),
        I::F32ConvertI32U,
        I::F32Store(mem(0, 2)),
        I::I32Const(header::BAR_LEN_PPQ as i32),
        I::LocalGet(num),
        I::F64ConvertI32U,
        f64c(4.0),
        I::F64Mul,
        I::LocalGet(den),
        I::F64ConvertI32U,
        I::F64Div,
        I::F64Store(mem(0, 3)),
        I::Else,
    ] {
        ins(&i);
    }
    for i in set_f32(header::TIME_SIG_NUM, 4.0)
        .into_iter()
        .chain(set_f32(header::TIME_SIG_DEN, 4.0))
    {
        ins(&i);
    }
    for i in set_f64(header::BAR_LEN_PPQ, 4.0) {
        ins(&i);
    }
    ins(&I::End);
    // The bar at the block's first frame.
    for i in has(transport_flags::HAS_BAR_POSITION) {
        ins(&i);
    }
    for i in store_f64(header::BAR_START_PPQ, 40) {
        ins(&i);
    }
    for i in [
        I::I32Const(header::BAR_NUMBER as i32),
        I::LocalGet(ptr),
        I::I32Load(mem(12, 2)),
        I::I32Store(mem(0, 2)),
        I::Else,
    ] {
        ins(&i);
    }
    for i in set_f64(header::BAR_START_PPQ, 0.0) {
        ins(&i);
    }
    for i in [
        I::I32Const(header::BAR_NUMBER as i32),
        I::I32Const(0),
        I::I32Store(mem(0, 2)),
        I::End,
    ] {
        ins(&i);
    }
    // The seconds timeline's offset from samples.
    for i in has(transport_flags::HAS_SECONDS_TIMELINE) {
        ins(&i);
    }
    for i in [
        I::I32Const(header::SECONDS_OFFSET as i32),
        I::LocalGet(ptr),
        I::F64Load(mem(48, 3)),
        I::LocalGet(ptr),
        I::I64Load(mem(16, 3)),
        I::F64ConvertI64S,
        I::I32Const(header::SAMPLE_RATE_F64 as i32),
        I::F64Load(mem(0, 3)),
        I::F64Div,
        I::F64Sub,
        I::F64Store(mem(0, 3)),
        I::Else,
    ] {
        ins(&i);
    }
    for i in set_f64(header::SECONDS_OFFSET, 0.0) {
        ins(&i);
    }
    ins(&I::End);
    // The loop range in quarter notes.
    for i in [
        I::LocalGet(flags),
        I::I32Const((transport_flags::IS_LOOP_ACTIVE | transport_flags::HAS_BEATS_TIMELINE) as i32),
        I::I32And,
        I::I32Const((transport_flags::IS_LOOP_ACTIVE | transport_flags::HAS_BEATS_TIMELINE) as i32),
        I::I32Eq,
        I::If(BlockType::Empty),
        I::I32Const(header::LOOP_START as i32),
        I::LocalGet(ptr),
        I::F64Load(mem(88, 3)),
        I::F32DemoteF64,
        I::F32Store(mem(0, 2)),
        I::I32Const(header::LOOP_END as i32),
        I::LocalGet(ptr),
        I::F64Load(mem(96, 3)),
        I::F32DemoteF64,
        I::F32Store(mem(0, 2)),
        I::Else,
    ] {
        ins(&i);
    }
    for i in set_f32(header::LOOP_START, 0.0)
        .into_iter()
        .chain(set_f32(header::LOOP_END, 0.0))
    {
        ins(&i);
    }
    ins(&I::End);
    // The values at the block's first frame, for code outside the block.
    ins(&I::I32Const(0));
    ins(&I::LocalSet(6));
    for i in frame_values(
        6,
        3,
        4,
        checked.used.frame_beats,
        checked.used.frame_seconds,
    ) {
        ins(&i);
    }
    ins(&I::End);
    f
}

/// `pact_set_render_mode(mode) -> i32`.
fn emit_set_render_mode() -> Function {
    let mut f = Function::new([]);
    for i in [
        I::LocalGet(0),
        I::I32Const(RENDER_OFFLINE as i32),
        I::I32GtU,
        I::If(BlockType::Empty),
        I::I32Const(ERR_INVALID_ARG),
        I::Return,
        I::End,
        I::I32Const(header::RENDER_MODE as i32),
        I::LocalGet(0),
        I::I32Store(mem(0, 2)),
        I::I32Const(0),
        I::End,
    ] {
        f.instruction(&i);
    }
    f
}

/// `pact_set_track_info(info_ptr, info_len)`: copy the record into the
/// header, then run `track_changed()` if the plugin has one.
fn emit_set_track_info(fn_track_changed: Option<u32>) -> Function {
    // params: 0=ptr, 1=len; local 2=flags
    let mut f = Function::new([(1, ValType::I32)]);
    let colour = |addr: u32, offset: u64| {
        [
            I::I32Const(addr as i32),
            I::LocalGet(0),
            I::I32Load8U(mem(offset, 0)),
            I::F32ConvertI32U,
            f32c(255.0),
            I::F32Div,
            I::F32Store(mem(0, 2)),
        ]
    };
    let zero = |addr: u32| [I::I32Const(addr as i32), f32c(0.0), I::F32Store(mem(0, 2))];
    let mut body = vec![
        I::LocalGet(1),
        I::I32Const(TRACK_INFO_SIZE as i32),
        I::I32LtU,
        I::If(BlockType::Empty),
        I::Return,
        I::End,
        I::LocalGet(0),
        I::I32Load(mem(0, 2)),
        I::LocalSet(2),
        I::I32Const(header::TRACK_FLAGS as i32),
        I::LocalGet(2),
        I::I32Store(mem(0, 2)),
        I::I32Const(header::TRACK_GIVEN as i32),
        I::I32Const(1),
        I::I32Store(mem(0, 2)),
        I::I32Const(header::TRACK_KIND as i32),
        I::LocalGet(0),
        I::I32Load(mem(4, 2)),
        I::I32Store(mem(0, 2)),
        I::LocalGet(2),
        I::I32Const(track_flags::HAS_COLOR as i32),
        I::I32And,
        I::If(BlockType::Empty),
    ];
    body.extend(colour(header::TRACK_RED, 12));
    body.extend(colour(header::TRACK_GREEN, 13));
    body.extend(colour(header::TRACK_BLUE, 14));
    body.push(I::Else);
    body.extend(zero(header::TRACK_RED));
    body.extend(zero(header::TRACK_GREEN));
    body.extend(zero(header::TRACK_BLUE));
    body.extend([
        I::End,
        I::I32Const(header::TRACK_CHANNELS as i32),
        I::LocalGet(2),
        I::I32Const(track_flags::HAS_CHANNELS as i32),
        I::I32And,
        I::If(BlockType::Result(ValType::F32)),
        I::LocalGet(0),
        I::I32Load(mem(16, 2)),
        I::F32ConvertI32U,
        I::Else,
        f32c(0.0),
        I::End,
        I::F32Store(mem(0, 2)),
    ]);
    if let Some(id) = fn_track_changed {
        body.push(I::Call(id));
    }
    body.push(I::End);
    for i in body {
        f.instruction(&i);
    }
    f
}

fn emit_read_telemetry(checked: &CheckedProgram) -> Function {
    // params: 0=id (i32), 1=out_ptr (i32), 2=cap (i32) -> i32
    let mut f = Function::new([(1, ValType::I32)]); // local 3 = n
    for t in &checked.telemetry {
        f.instruction(&I::LocalGet(0));
        f.instruction(&I::I32Const(t.id as i32));
        f.instruction(&I::I32Eq);
        f.instruction(&I::If(BlockType::Empty));
        // n = min(t.len, cap)
        f.instruction(&I::I32Const(t.decl.len as i32));
        f.instruction(&I::LocalGet(2));
        f.instruction(&I::I32LtU);
        f.instruction(&I::If(BlockType::Result(ValType::I32)));
        f.instruction(&I::I32Const(t.decl.len as i32));
        f.instruction(&I::Else);
        f.instruction(&I::LocalGet(2));
        f.instruction(&I::End);
        f.instruction(&I::LocalTee(3));
        f.instruction(&I::I32Const(0));
        f.instruction(&I::I32GtU);
        f.instruction(&I::If(BlockType::Empty));
        f.instruction(&I::LocalGet(1));
        f.instruction(&I::I32Const(t.offset as i32));
        f.instruction(&I::LocalGet(3));
        f.instruction(&I::I32Const(4));
        f.instruction(&I::I32Mul);
        f.instruction(&I::MemoryCopy {
            src_mem: 0,
            dst_mem: 0,
        });
        f.instruction(&I::End);
        f.instruction(&I::LocalGet(3));
        f.instruction(&I::Return);
        f.instruction(&I::End);
    }
    f.instruction(&I::I32Const(ERR_NOT_FOUND));
    f.instruction(&I::End);
    f
}

fn emit_invoke_tool(
    checked: &CheckedProgram,
    fn_bytes_eq: u32,
    fn_tool_bodies: &[u32],
) -> Function {
    // params: 0=name_ptr, 1=name_len, 2=args_ptr, 3=args_len, 4=out_ptr, 5=out_cap
    let mut f = Function::new([]);
    for (t, &body_fn) in checked.tools.iter().zip(fn_tool_bodies) {
        let nlen = t.decl.name.len() as i32;
        let rlen = t.reply_bytes.len() as i32;
        // Match name_len == nlen && bytes_eq(name_ptr, t.name_offset, nlen)
        f.instruction(&I::LocalGet(1));
        f.instruction(&I::I32Const(nlen));
        f.instruction(&I::I32Eq);
        f.instruction(&I::If(BlockType::Empty));
        f.instruction(&I::LocalGet(0));
        f.instruction(&I::I32Const(t.name_offset as i32));
        f.instruction(&I::I32Const(nlen));
        f.instruction(&I::Call(fn_bytes_eq));
        f.instruction(&I::If(BlockType::Empty));
        // Execute tool ONLY when host passes buffer large enough for reply (2nd pass of probe).
        f.instruction(&I::LocalGet(5));
        f.instruction(&I::I32Const(rlen));
        f.instruction(&I::I32GeU);
        f.instruction(&I::If(BlockType::Empty));
        f.instruction(&I::LocalGet(2));
        f.instruction(&I::LocalGet(3));
        f.instruction(&I::Call(body_fn));
        f.instruction(&I::LocalGet(4));
        f.instruction(&I::I32Const(t.reply_offset as i32));
        f.instruction(&I::I32Const(rlen));
        f.instruction(&I::MemoryCopy {
            src_mem: 0,
            dst_mem: 0,
        });
        f.instruction(&I::End);
        f.instruction(&I::I32Const(rlen));
        f.instruction(&I::Return);
        f.instruction(&I::End);
        f.instruction(&I::End);
    }
    f.instruction(&I::I32Const(ERR_NOT_FOUND));
    f.instruction(&I::End);
    f
}

fn emit_process(
    ctx: &EmitCtx<'_>,
    fn_set_param: u32,
    fn_voice_on_note: Option<u32>,
    fn_voice_render: Option<u32>,
    fn_user_process: Option<u32>,
) -> Function {
    let checked = ctx.checked;
    // params: 0=in_ptr, 1=out_ptr, 2=frames, 3=ev_ptr, 4=ev_count
    let mut b = FnBuilder::new(ctx, 5, None, None);

    // Zero all `Meter` telemetry slots at the start of every block.
    for t in &checked.telemetry {
        if t.decl.kind == TelemetryKind::Meter {
            b.ins(&I::I32Const(t.offset as i32));
            b.ins(&I::I32Const(0));
            b.ins(&I::I32Const((t.decl.len * 4) as i32));
            b.ins(&I::MemoryFill(0));
        }
    }

    let i_l = b.alloc(ValType::I32);
    let ev_idx = b.alloc(ValType::I32);
    let ev_addr = b.alloc(ValType::I32);
    let ev_kind = b.alloc(ValType::I32);
    let sig_l = b.alloc(ValType::F32);
    let sig_r = b.alloc(ValType::F32);

    // Voice-management scratch locals (only allocated if instrument has voice block)
    let has_voice = fn_voice_render.is_some();
    let v_idx = b.alloc(ValType::I32);
    let v_ptr = b.alloc(ValType::I32);
    let best_v = b.alloc(ValType::I32);
    let best_score = b.alloc(ValType::I32);
    let cur_score = b.alloc(ValType::I32);
    let ev_key = b.alloc(ValType::I32);
    let ev_nid = b.alloc(ValType::I32);
    let still_active = b.alloc(ValType::I32);

    let has_in = checked.manifest.total_input_channels() >= 2;

    // Frame loop: for i in 0..frames
    b.ins(&I::Block(BlockType::Empty));
    b.ins(&I::Loop(BlockType::Empty));
    b.ins(&I::LocalGet(i_l));
    b.ins(&I::LocalGet(2));
    b.ins(&I::I32GeU);
    b.ins(&I::BrIf(1));

    // ---- This frame's position, for `beat`, `bar`, `bar_start`, `seconds`,
    // before its events so that `on_note` hears it too ----
    let (beats, seconds) = (checked.used.frame_beats, checked.used.frame_seconds);
    if beats || seconds {
        let pos = b.alloc(ValType::I64);
        let x = b.alloc(ValType::F64);
        for i in frame_values(i_l, pos, x, beats, seconds) {
            b.ins(&i);
        }
    }

    // ---- Sample-accurate event dispatch for all events with ev.frame <= i ----
    b.ins(&I::Block(BlockType::Empty));
    b.ins(&I::Loop(BlockType::Empty));
    b.ins(&I::LocalGet(ev_idx));
    b.ins(&I::LocalGet(4));
    b.ins(&I::I32GeU);
    b.ins(&I::BrIf(1));
    // ev_addr = ev_ptr + ev_idx * 24
    b.ins(&I::LocalGet(3));
    b.ins(&I::LocalGet(ev_idx));
    b.ins(&I::I32Const(24));
    b.ins(&I::I32Mul);
    b.ins(&I::I32Add);
    b.ins(&I::LocalTee(ev_addr));
    b.ins(&I::I32Load(mem(0, 2)));
    b.ins(&I::LocalGet(i_l));
    b.ins(&I::I32GtU);
    b.ins(&I::BrIf(1));

    // ev_kind = ev[4..8]
    b.ins(&I::LocalGet(ev_addr));
    b.ins(&I::I32Load(mem(4, 2)));
    b.ins(&I::LocalSet(ev_kind));

    // EventKind::ParamChange (4)
    b.ins(&I::LocalGet(ev_kind));
    b.ins(&I::I32Const(4));
    b.ins(&I::I32Eq);
    b.ins(&I::If(BlockType::Empty));
    b.ins(&I::LocalGet(ev_addr));
    b.ins(&I::I32Load(mem(8, 2)));
    b.ins(&I::LocalGet(ev_addr));
    b.ins(&I::F64Load(mem(16, 3)));
    b.ins(&I::Call(fn_set_param));
    b.ins(&I::End);

    if has_voice {
        let exp2_fn = ctx.math[math_imports::EXP2_F32];

        // EventKind::NoteOn (1): allocate free voice or steal oldest releasing/active voice
        b.ins(&I::LocalGet(ev_kind));
        b.ins(&I::I32Const(1));
        b.ins(&I::I32Eq);
        b.ins(&I::If(BlockType::Empty));
        // ev_key = ev.a & 0xFF, ev_nid = ev.b
        b.ins(&I::LocalGet(ev_addr));
        b.ins(&I::I32Load(mem(8, 2)));
        b.ins(&I::I32Const(0xFF));
        b.ins(&I::I32And);
        b.ins(&I::LocalSet(ev_key));
        b.ins(&I::LocalGet(ev_addr));
        b.ins(&I::I32Load(mem(12, 2)));
        b.ins(&I::LocalSet(ev_nid));

        // Find best voice slot:
        // inactive -> score 0 (pick immediately!)
        // releasing (gate==0) -> score = birth_seq (low)
        // held (gate==1) -> score = birth_seq | 0x8000_0000 (high)
        b.ins(&I::I32Const(0));
        b.ins(&I::LocalSet(best_v));
        b.ins(&I::I32Const(-1)); // 0xFFFF_FFFF unsigned max
        b.ins(&I::LocalSet(best_score));
        b.ins(&I::I32Const(0));
        b.ins(&I::LocalSet(v_idx));

        b.ins(&I::Block(BlockType::Empty));
        b.ins(&I::Loop(BlockType::Empty));
        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(checked.voice_count as i32));
        b.ins(&I::I32GeU);
        b.ins(&I::BrIf(1));

        b.ins(&I::I32Const(checked.voices_base as i32));
        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(checked.voice_stride as i32));
        b.ins(&I::I32Mul);
        b.ins(&I::I32Add);
        b.ins(&I::LocalTee(v_ptr));
        b.ins(&I::I32Load(mem(voice_hdr::ACTIVE as u64, 2)));
        b.ins(&I::I32Eqz);
        b.ins(&I::If(BlockType::Empty));
        // Found a free voice!
        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::LocalSet(best_v));
        b.ins(&I::Br(2));
        b.ins(&I::End);

        // Compute score = birth_seq | (gate ? 0x80000000 : 0)
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Load(mem(voice_hdr::BIRTH_SEQ as u64, 2)));
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Load(mem(voice_hdr::GATE as u64, 2)));
        b.ins(&I::If(BlockType::Result(ValType::I32)));
        b.ins(&I::I32Const(i32::MIN)); // 0x8000_0000
        b.ins(&I::Else);
        b.ins(&I::I32Const(0));
        b.ins(&I::End);
        b.ins(&I::I32Or);
        b.ins(&I::LocalTee(cur_score));
        b.ins(&I::LocalGet(best_score));
        b.ins(&I::I32LtU);
        b.ins(&I::If(BlockType::Empty));
        b.ins(&I::LocalGet(cur_score));
        b.ins(&I::LocalSet(best_score));
        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::LocalSet(best_v));
        b.ins(&I::End);

        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(1));
        b.ins(&I::I32Add);
        b.ins(&I::LocalSet(v_idx));
        b.ins(&I::Br(0));
        b.ins(&I::End);
        b.ins(&I::End);

        // Initialize chosen voice at v_ptr = voices_base + best_v * voice_stride
        b.ins(&I::I32Const(checked.voices_base as i32));
        b.ins(&I::LocalGet(best_v));
        b.ins(&I::I32Const(checked.voice_stride as i32));
        b.ins(&I::I32Mul);
        b.ins(&I::I32Add);
        b.ins(&I::LocalTee(v_ptr));
        b.ins(&I::I32Const(0));
        b.ins(&I::I32Const(checked.voice_stride as i32));
        b.ins(&I::MemoryFill(0));

        // Increment global birth counter (masked to 31 bits so high bit stays free for gate flag)
        b.ins(&I::I32Const(header::BIRTH_COUNTER as i32));
        b.ins(&I::I32Const(header::BIRTH_COUNTER as i32));
        b.ins(&I::I32Load(mem(0, 2)));
        b.ins(&I::I32Const(1));
        b.ins(&I::I32Add);
        b.ins(&I::I32Const(0x7FFF_FFFF));
        b.ins(&I::I32And);
        b.ins(&I::LocalTee(cur_score));
        b.ins(&I::I32Store(mem(0, 2)));

        // Store voice header fields
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Const(1));
        b.ins(&I::I32Store(mem(voice_hdr::ACTIVE as u64, 2)));
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Const(1));
        b.ins(&I::I32Store(mem(voice_hdr::GATE as u64, 2)));
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::LocalGet(ev_key));
        b.ins(&I::I32Store(mem(voice_hdr::KEY as u64, 2)));
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::LocalGet(ev_nid));
        b.ins(&I::I32Store(mem(voice_hdr::NOTE_ID as u64, 2)));

        // base_hz = 440.0 * exp2((key - 69) / 12)
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&f32c(440.0));
        b.ins(&I::LocalGet(ev_key));
        b.ins(&I::I32Const(69));
        b.ins(&I::I32Sub);
        b.ins(&I::F32ConvertI32S);
        b.ins(&f32c(1.0 / 12.0));
        b.ins(&I::F32Mul);
        b.ins(&I::Call(exp2_fn));
        b.ins(&I::F32Mul);
        b.ins(&I::F32Store(mem(voice_hdr::BASE_HZ as u64, 2)));

        // velocity
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::LocalGet(ev_addr));
        b.ins(&I::F64Load(mem(16, 3)));
        b.ins(&I::F32DemoteF64);
        b.ins(&I::F32Store(mem(voice_hdr::VELOCITY as u64, 2)));

        // birth_seq
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::LocalGet(cur_score));
        b.ins(&I::I32Store(mem(voice_hdr::BIRTH_SEQ as u64, 2)));

        // Init voice Delay/Allpass caps and field initializers
        b.voice_ptr = Some(v_ptr);
        for vf in &checked.voice_fields {
            match &vf.decl.ty {
                FieldType::Dsp(DspType::Delay(cap) | DspType::Allpass(cap)) => {
                    b.ins(&I::LocalGet(v_ptr));
                    b.ins(&I::I32Const(*cap as i32));
                    b.ins(&I::I32Store(mem((vf.offset + 4) as u64, 2)));
                }
                _ => {
                    if let Some(init) = &vf.decl.init {
                        let ty = field_scalar_ty(&vf.decl.ty);
                        b.ins(&I::LocalGet(v_ptr));
                        b.emit_expr(init, Some(&ty));
                        if ty == ValueType::F32 {
                            b.ins(&I::F32Store(mem(vf.offset as u64, 2)));
                        } else {
                            b.ins(&I::I32Store(mem(vf.offset as u64, 2)));
                        }
                    }
                }
            }
        }
        b.voice_ptr = None;

        if let Some(on_note) = fn_voice_on_note {
            b.ins(&I::LocalGet(v_ptr));
            b.ins(&I::Call(on_note));
        }
        b.ins(&I::End); // end NoteOn

        // EventKind::NoteOff (2) & NoteChoke (3)
        b.ins(&I::LocalGet(ev_kind));
        b.ins(&I::I32Const(2));
        b.ins(&I::I32Eq);
        b.ins(&I::LocalGet(ev_kind));
        b.ins(&I::I32Const(3));
        b.ins(&I::I32Eq);
        b.ins(&I::I32Or);
        b.ins(&I::If(BlockType::Empty));
        b.ins(&I::LocalGet(ev_addr));
        b.ins(&I::I32Load(mem(8, 2)));
        b.ins(&I::I32Const(0xFF));
        b.ins(&I::I32And);
        b.ins(&I::LocalSet(ev_key));
        b.ins(&I::LocalGet(ev_addr));
        b.ins(&I::I32Load(mem(12, 2)));
        b.ins(&I::LocalSet(ev_nid));

        b.ins(&I::I32Const(0));
        b.ins(&I::LocalSet(v_idx));
        b.ins(&I::Block(BlockType::Empty));
        b.ins(&I::Loop(BlockType::Empty));
        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(checked.voice_count as i32));
        b.ins(&I::I32GeU);
        b.ins(&I::BrIf(1));

        b.ins(&I::I32Const(checked.voices_base as i32));
        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(checked.voice_stride as i32));
        b.ins(&I::I32Mul);
        b.ins(&I::I32Add);
        b.ins(&I::LocalTee(v_ptr));
        b.ins(&I::I32Load(mem(voice_hdr::ACTIVE as u64, 2)));
        b.ins(&I::If(BlockType::Empty));

        // Match by note_id (if >= 0) or by key (if note_id < 0)
        b.ins(&I::LocalGet(ev_nid));
        b.ins(&I::I32Const(0));
        b.ins(&I::I32GeS);
        b.ins(&I::If(BlockType::Result(ValType::I32)));
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Load(mem(voice_hdr::NOTE_ID as u64, 2)));
        b.ins(&I::LocalGet(ev_nid));
        b.ins(&I::I32Eq);
        b.ins(&I::Else);
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Load(mem(voice_hdr::KEY as u64, 2)));
        b.ins(&I::LocalGet(ev_key));
        b.ins(&I::I32Eq);
        b.ins(&I::End);

        b.ins(&I::If(BlockType::Empty));
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Const(0));
        b.ins(&I::I32Store(mem(voice_hdr::GATE as u64, 2)));
        // NoteChoke (kind == 3) immediately silences the voice too
        b.ins(&I::LocalGet(ev_kind));
        b.ins(&I::I32Const(3));
        b.ins(&I::I32Eq);
        b.ins(&I::If(BlockType::Empty));
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Const(0));
        b.ins(&I::I32Store(mem(voice_hdr::ACTIVE as u64, 2)));
        b.ins(&I::End);
        b.ins(&I::End);

        b.ins(&I::End); // if active

        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(1));
        b.ins(&I::I32Add);
        b.ins(&I::LocalSet(v_idx));
        b.ins(&I::Br(0));
        b.ins(&I::End);
        b.ins(&I::End);
        b.ins(&I::End); // end NoteOff / NoteChoke

        // EventKind::PitchBend (6): value in -1..1 -> ±2.0 semitones
        b.ins(&I::LocalGet(ev_kind));
        b.ins(&I::I32Const(6));
        b.ins(&I::I32Eq);
        b.ins(&I::If(BlockType::Empty));
        b.ins(&I::I32Const(header::PITCH_BEND_ST as i32));
        b.ins(&I::LocalGet(ev_addr));
        b.ins(&I::F64Load(mem(16, 3)));
        b.ins(&I::F32DemoteF64);
        b.ins(&f32c(2.0));
        b.ins(&I::F32Mul);
        b.ins(&I::F32Store(mem(0, 2)));
        b.ins(&I::End);
    }

    // ev_idx += 1
    b.ins(&I::LocalGet(ev_idx));
    b.ins(&I::I32Const(1));
    b.ins(&I::I32Add);
    b.ins(&I::LocalSet(ev_idx));
    b.ins(&I::Br(0));
    b.ins(&I::End);
    b.ins(&I::End);

    // ---- Read inputs (if effect / 2-in) or start from silence ----
    if has_in {
        b.ins(&I::LocalGet(0));
        b.ins(&I::LocalGet(i_l));
        b.ins(&I::I32Const(4));
        b.ins(&I::I32Mul);
        b.ins(&I::I32Add);
        b.ins(&I::F32Load(mem(0, 2)));
        b.ins(&I::LocalSet(sig_l));

        b.ins(&I::LocalGet(0));
        b.ins(&I::LocalGet(2));
        b.ins(&I::LocalGet(i_l));
        b.ins(&I::I32Add);
        b.ins(&I::I32Const(4));
        b.ins(&I::I32Mul);
        b.ins(&I::I32Add);
        b.ins(&I::F32Load(mem(0, 2)));
        b.ins(&I::LocalSet(sig_r));
    } else {
        b.ins(&f32c(0.0));
        b.ins(&I::LocalSet(sig_l));
        b.ins(&f32c(0.0));
        b.ins(&I::LocalSet(sig_r));
    }

    // ---- Render and sum all active polyphonic voices ----
    if let Some(render_fn) = fn_voice_render {
        let vr_tmp = b.alloc(ValType::F32);
        let vl_tmp = b.alloc(ValType::F32);
        b.ins(&I::I32Const(0));
        b.ins(&I::LocalSet(v_idx));
        b.ins(&I::Block(BlockType::Empty));
        b.ins(&I::Loop(BlockType::Empty));
        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(checked.voice_count as i32));
        b.ins(&I::I32GeU);
        b.ins(&I::BrIf(1));

        b.ins(&I::I32Const(checked.voices_base as i32));
        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(checked.voice_stride as i32));
        b.ins(&I::I32Mul);
        b.ins(&I::I32Add);
        b.ins(&I::LocalTee(v_ptr));
        b.ins(&I::I32Load(mem(voice_hdr::ACTIVE as u64, 2)));
        b.ins(&I::If(BlockType::Empty));

        // Call render(v_ptr) -> (vl, vr)
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::Call(render_fn));
        b.ins(&I::LocalSet(vr_tmp));
        b.ins(&I::LocalSet(vl_tmp));
        b.ins(&I::LocalGet(sig_l));
        b.ins(&I::LocalGet(vl_tmp));
        b.ins(&I::F32Add);
        b.ins(&I::LocalSet(sig_l));
        b.ins(&I::LocalGet(sig_r));
        b.ins(&I::LocalGet(vr_tmp));
        b.ins(&I::F32Add);
        b.ins(&I::LocalSet(sig_r));

        // age_sec += inv_sample_rate
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::F32Load(mem(voice_hdr::AGE_SEC as u64, 2)));
        b.ins(&I::I32Const(header::INV_SAMPLE_RATE_F32 as i32));
        b.ins(&I::F32Load(mem(0, 2)));
        b.ins(&I::F32Add);
        b.ins(&I::F32Store(mem(voice_hdr::AGE_SEC as u64, 2)));

        // Auto-deactivate voice if gate == 0 and all ADSRs in this voice are idle
        b.ins(&I::LocalGet(v_ptr));
        b.ins(&I::I32Load(mem(voice_hdr::GATE as u64, 2)));
        b.ins(&I::I32Eqz);
        b.ins(&I::If(BlockType::Empty));
        if checked.voice_adsr_offsets.is_empty() {
            b.ins(&I::LocalGet(v_ptr));
            b.ins(&I::I32Const(0));
            b.ins(&I::I32Store(mem(voice_hdr::ACTIVE as u64, 2)));
        } else {
            b.ins(&I::I32Const(0));
            b.ins(&I::LocalSet(still_active));
            for &adsr_off in &checked.voice_adsr_offsets {
                b.ins(&I::LocalGet(still_active));
                b.ins(&I::LocalGet(v_ptr));
                b.ins(&I::I32Load(mem(adsr_off as u64, 2)));
                b.ins(&I::I32Or);
                b.ins(&I::LocalSet(still_active));
            }
            b.ins(&I::LocalGet(still_active));
            b.ins(&I::I32Eqz);
            b.ins(&I::If(BlockType::Empty));
            b.ins(&I::LocalGet(v_ptr));
            b.ins(&I::I32Const(0));
            b.ins(&I::I32Store(mem(voice_hdr::ACTIVE as u64, 2)));
            b.ins(&I::End);
        }
        b.ins(&I::End);

        b.ins(&I::End); // if active

        b.ins(&I::LocalGet(v_idx));
        b.ins(&I::I32Const(1));
        b.ins(&I::I32Add);
        b.ins(&I::LocalSet(v_idx));
        b.ins(&I::Br(0));
        b.ins(&I::End);
        b.ins(&I::End);
    }

    // ---- Optional stereo `process(l, r) -> (l, r)` ----
    if let Some(proc_fn) = fn_user_process {
        b.ins(&I::LocalGet(sig_l));
        b.ins(&I::LocalGet(sig_r));
        b.ins(&I::Call(proc_fn));
        b.ins(&I::LocalSet(sig_r));
        b.ins(&I::LocalSet(sig_l));
    }

    // ---- Store tightly packed planar stereo outputs ----
    b.ins(&I::LocalGet(1));
    b.ins(&I::LocalGet(i_l));
    b.ins(&I::I32Const(4));
    b.ins(&I::I32Mul);
    b.ins(&I::I32Add);
    b.ins(&I::LocalGet(sig_l));
    b.ins(&I::F32Store(mem(0, 2)));

    b.ins(&I::LocalGet(1));
    b.ins(&I::LocalGet(2));
    b.ins(&I::LocalGet(i_l));
    b.ins(&I::I32Add);
    b.ins(&I::I32Const(4));
    b.ins(&I::I32Mul);
    b.ins(&I::I32Add);
    b.ins(&I::LocalGet(sig_r));
    b.ins(&I::F32Store(mem(0, 2)));

    // i += 1
    b.ins(&I::LocalGet(i_l));
    b.ins(&I::I32Const(1));
    b.ins(&I::I32Add);
    b.ins(&I::LocalSet(i_l));
    b.ins(&I::Br(0));
    b.ins(&I::End);
    b.ins(&I::End);

    b.ins(&I::I32Const(0));
    b.finish()
}
