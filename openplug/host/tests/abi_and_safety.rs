//! Synthetic WebAssembly OpenPlug v1 compliance, determinism, performance,
//! and adversarial vibe-code safety tests (built directly with `wasm-encoder`,
//! zero external compilers required).
use anyhow::Result;
use openplug_host::{
    spec::{
        abi::{exports, math_imports, ABI_VERSION},
        BusSpec, Capabilities, Event, Manifest, ParamCurve, ParamKind, ParamSpec, PluginBundle,
        PluginCategory, TelemetryKind, TelemetrySpec, ToolSpec, Transport,
    },
    HostConfig, OpenPlugEngine,
};
use serde_json::json;
use std::time::Instant;
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, ExportKind, ExportSection, Function,
    FunctionSection, GlobalSection, GlobalType, Ieee32, Ieee64, ImportSection, Instruction as I,
    MemArg, MemArgTarget, MemorySection, MemoryType, Module, TypeSection, ValType,
};

fn mem(offset: u64, align: u32) -> MemArg {
    MemArg {
        offset,
        align,
        target: MemArgTarget::Memory(0),
        ordering: None,
    }
}

fn f32c(v: f32) -> I<'static> {
    I::F32Const(Ieee32::from(v))
}

fn f64c(v: f64) -> I<'static> {
    I::F64Const(Ieee64::from(v))
}

/// Build a compact (<1.5 KB) OpenPlug v1 stereo saturating gain effect `.wasm`:
/// - Imports `openplug_math::tanh_f32`
/// - Param 1 (`gain`): 0..4, default 1.0
/// - Telemetry 0 (`peak`, len 2): stereo peak meter
/// - Tool `"boost"`: doubles gain and returns `{"boosted":true}`
/// - Supports sample-accurate `Event::ParamChange` inside `op_process`
fn build_stereo_effect_wasm(manifest: &Manifest) -> Vec<u8> {
    let manifest_bytes = serde_json::to_vec(manifest).unwrap();
    let tool_reply = br#"{"boosted":true}"#;
    let desc_offset = 64u32;
    let tool_offset = desc_offset + manifest_bytes.len() as u32 + 16;
    let io_base = ((tool_offset + tool_reply.len() as u32 + 31) / 16) * 16;

    // Linear memory static slots:
    // 0..8:   f64 gain
    // 8..12:  f32 peak_l
    // 12..16: f32 peak_r
    let mut m = Module::new();

    // Types:
    let mut types = TypeSection::new();
    types.ty().function([ValType::F32], [ValType::F32]); // 0: tanh_f32
    types.ty().function([], [ValType::I32]); // 1: () -> u32
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I32]); // 2: (ptr, cap) -> i32
    types.ty().function(
        [ValType::F64, ValType::I32, ValType::I32, ValType::I32],
        [ValType::I32],
    ); // 3: init
    types.ty().function([], []); // 4: reset
    types.ty().function(
        [
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
        ],
        [ValType::I32],
    ); // 5: process
    types.ty().function([ValType::I32, ValType::F64], []); // 6: set_param
    types.ty().function([ValType::I32], [ValType::F64]); // 7: get_param
    types
        .ty()
        .function([ValType::I32, ValType::I32, ValType::I32], [ValType::I32]); // 8: read_telemetry
    types.ty().function(
        [
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
        ],
        [ValType::I32],
    ); // 9: invoke_tool
    m.section(&types);

    // Import 0: openplug_math::tanh_f32
    let mut imports = ImportSection::new();
    imports.import(
        math_imports::MODULE,
        math_imports::TANH_F32,
        wasm_encoder::EntityType::Function(0),
    );
    m.section(&imports);

    // Functions (indices 1..=10):
    let mut funcs = FunctionSection::new();
    funcs.function(1); // 1: op_abi_version
    funcs.function(1); // 2: op_io_base
    funcs.function(2); // 3: op_describe
    funcs.function(3); // 4: op_init
    funcs.function(4); // 5: op_reset
    funcs.function(5); // 6: op_process
    funcs.function(6); // 7: op_set_param
    funcs.function(7); // 8: op_get_param
    funcs.function(8); // 9: op_read_telemetry
    funcs.function(9); // 10: op_invoke_tool
    m.section(&funcs);

    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    m.section(&memories);

    let mut exps = ExportSection::new();
    exps.export(exports::MEMORY, ExportKind::Memory, 0);
    exps.export(exports::ABI_VERSION, ExportKind::Func, 1);
    exps.export(exports::IO_BASE, ExportKind::Func, 2);
    exps.export(exports::DESCRIBE, ExportKind::Func, 3);
    exps.export(exports::INIT, ExportKind::Func, 4);
    exps.export(exports::RESET, ExportKind::Func, 5);
    exps.export(exports::PROCESS, ExportKind::Func, 6);
    exps.export(exports::SET_PARAM, ExportKind::Func, 7);
    exps.export(exports::GET_PARAM, ExportKind::Func, 8);
    exps.export(exports::READ_TELEMETRY, ExportKind::Func, 9);
    exps.export(exports::INVOKE_TOOL, ExportKind::Func, 10);
    m.section(&exps);

    let mut code = CodeSection::new();

    // 1: op_abi_version() -> 1
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(ABI_VERSION as i32));
    f.instruction(&I::End);
    code.function(&f);

    // 2: op_io_base() -> io_base
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(io_base as i32));
    f.instruction(&I::End);
    code.function(&f);

    // 3: op_describe(out_ptr, out_cap) -> len
    let mut f = Function::new([]);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::I32GeU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(desc_offset as i32));
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    f.instruction(&I::End);
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::End);
    code.function(&f);

    // 4: op_init(rate, max_block, in_ch, out_ch) -> 0
    // Initialize gain = 1.0, peaks = 0.0
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(0));
    f.instruction(&f64c(1.0));
    f.instruction(&I::F64Store(mem(0, 3)));
    f.instruction(&I::I32Const(8));
    f.instruction(&f32c(0.0));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::I32Const(12));
    f.instruction(&f32c(0.0));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::End);
    code.function(&f);

    // 5: op_reset()
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(8));
    f.instruction(&f32c(0.0));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::I32Const(12));
    f.instruction(&f32c(0.0));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::End);
    code.function(&f);

    // 6: op_process(in_ptr=0, out_ptr=1, frames=2, ev_ptr=3, ev_count=4) -> 0
    // Locals: 5=i, 6=ev_idx, 7=gain_f32, 8=sample, 9=peak_l, 10=peak_r, 11=ev_addr
    let mut f = Function::new([(2, ValType::I32), (4, ValType::F32), (1, ValType::I32)]);
    // Reset block peaks.
    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(9));
    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(10));
    // i = 0, ev_idx = 0
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(5));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalSet(6));

    f.instruction(&I::Block(BlockType::Empty)); // outer break
    f.instruction(&I::Loop(BlockType::Empty)); // frame loop
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));

    // Apply all ParamChange events at frame <= i
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    // ev_addr = ev_ptr + ev_idx * 24
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(24));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalTee(11));
    // ev.frame > i => break
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32GtU);
    f.instruction(&I::BrIf(1));
    // If kind == 4 (ParamChange) && param_id == 1: store gain
    f.instruction(&I::LocalGet(11));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Eq);
    f.instruction(&I::LocalGet(11));
    f.instruction(&I::I32Load(mem(8, 2)));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::I32And);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalGet(11));
    f.instruction(&I::F64Load(mem(16, 3)));
    f.instruction(&I::F64Store(mem(0, 3)));
    f.instruction(&I::End);
    // ev_idx += 1
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::Br(0));
    f.instruction(&I::End); // end ev loop
    f.instruction(&I::End); // end ev block

    // gain_f32 = f32(mem[0])
    f.instruction(&I::I32Const(0));
    f.instruction(&I::F64Load(mem(0, 3)));
    f.instruction(&I::F32DemoteF64);
    f.instruction(&I::LocalSet(7));

    // Left channel: out[i] = tanh_f32(in[i] * gain_f32)
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::Call(0)); // tanh_f32
    f.instruction(&I::LocalTee(8));
    f.instruction(&I::F32Store(mem(0, 2)));
    // peak_l = max(peak_l, abs(sample))
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::F32Abs);
    f.instruction(&I::F32Max);
    f.instruction(&I::LocalSet(9));

    // Right channel: offset = (frames + i) * 4
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F32Mul);
    f.instruction(&I::Call(0)); // tanh_f32
    f.instruction(&I::LocalTee(8));
    f.instruction(&I::F32Store(mem(0, 2)));
    // peak_r = max(peak_r, abs(sample))
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::F32Abs);
    f.instruction(&I::F32Max);
    f.instruction(&I::LocalSet(10));

    // i += 1
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(5));
    f.instruction(&I::Br(0));
    f.instruction(&I::End); // end frame loop
    f.instruction(&I::End); // end outer block

    // Store peaks
    f.instruction(&I::I32Const(8));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::I32Const(12));
    f.instruction(&I::LocalGet(10));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::End);
    code.function(&f);

    // 7: op_set_param(id, val)
    let mut f = Function::new([]);
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::F64Store(mem(0, 3)));
    f.instruction(&I::End);
    f.instruction(&I::End);
    code.function(&f);

    // 8: op_get_param(id) -> f64
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(0));
    f.instruction(&I::F64Load(mem(0, 3)));
    f.instruction(&I::End);
    code.function(&f);

    // 9: op_read_telemetry(id, out_ptr, cap_f32) -> 2
    let mut f = Function::new([]);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32Const(8));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32Const(12));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Store(mem(4, 2)));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::End);
    code.function(&f);

    // 10: op_invoke_tool(name_ptr, name_len, args_ptr, args_len, out_ptr, out_cap)
    // Doubles gain only when actually writing the reply (`out_cap >= reply.len()`).
    let mut f = Function::new([]);
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(tool_reply.len() as i32));
    f.instruction(&I::I32GeU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::F64Load(mem(0, 3)));
    f.instruction(&f64c(2.0));
    f.instruction(&I::F64Mul);
    f.instruction(&I::F64Store(mem(0, 3)));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32Const(tool_offset as i32));
    f.instruction(&I::I32Const(tool_reply.len() as i32));
    f.instruction(&I::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    f.instruction(&I::End);
    f.instruction(&I::I32Const(tool_reply.len() as i32));
    f.instruction(&I::End);
    code.function(&f);

    m.section(&code);

    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(desc_offset as i32), manifest_bytes);
    data.active(
        0,
        &ConstExpr::i32_const(tool_offset as i32),
        tool_reply.to_vec(),
    );
    m.section(&data);
    m.finish()
}

/// Build an adversarial `.wasm` with selectable misbehavior in `op_process`.
#[derive(Clone, Copy)]
enum Misbehavior {
    InfiniteLoop,
    OutOfBoundsRead,
    MemoryBomb,
    EmitNan,
}

fn build_adversarial_wasm(kind: Misbehavior) -> Vec<u8> {
    let manifest = Manifest {
        id: "org.openplug.test.adversarial".into(),
        name: "Adversarial".into(),
        vendor: "Test".into(),
        version: "0.1.0".into(),
        category: PluginCategory::Effect,
        description: String::new(),
        audio_inputs: vec![BusSpec {
            name: "Main".into(),
            channels: 2,
            main: true,
        }],
        audio_outputs: vec![BusSpec {
            name: "Main".into(),
            channels: 2,
            main: true,
        }],
        latency_samples: 0,
        tail_samples: 0,
        voices: 0,
        capabilities: Capabilities::default(),
        params: vec![],
        telemetry: vec![],
        tools: vec![],
        state_schema: None,
    };
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let desc_offset = 64u32;
    let io_base = ((desc_offset + manifest_bytes.len() as u32 + 31) / 16) * 16;

    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I32]); // 0
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I32]); // 1
    types.ty().function(
        [ValType::F64, ValType::I32, ValType::I32, ValType::I32],
        [ValType::I32],
    ); // 2
    types.ty().function([], []); // 3
    types.ty().function(
        [
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
        ],
        [ValType::I32],
    ); // 4
    types.ty().function([ValType::I32, ValType::F64], []); // 5
    types.ty().function([ValType::I32], [ValType::F64]); // 6
    m.section(&types);

    let mut funcs = FunctionSection::new();
    for ty in [0, 0, 1, 2, 3, 4, 5, 6] {
        funcs.function(ty);
    }
    m.section(&funcs);

    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    m.section(&memories);

    let mut globals = GlobalSection::new();
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(0),
    );
    m.section(&globals);

    let mut exps = ExportSection::new();
    exps.export(exports::MEMORY, ExportKind::Memory, 0);
    exps.export(exports::ABI_VERSION, ExportKind::Func, 0);
    exps.export(exports::IO_BASE, ExportKind::Func, 1);
    exps.export(exports::DESCRIBE, ExportKind::Func, 2);
    exps.export(exports::INIT, ExportKind::Func, 3);
    exps.export(exports::RESET, ExportKind::Func, 4);
    exps.export(exports::PROCESS, ExportKind::Func, 5);
    exps.export(exports::SET_PARAM, ExportKind::Func, 6);
    exps.export(exports::GET_PARAM, ExportKind::Func, 7);
    m.section(&exps);

    let mut code = CodeSection::new();
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(ABI_VERSION as i32));
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&I::I32Const(io_base as i32));
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::I32GeU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(desc_offset as i32));
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    f.instruction(&I::End);
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&I::I32Const(0));
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&I::End);
    code.function(&f);

    // 5: op_process with requested misbehavior
    let mut f = Function::new([]);
    match kind {
        Misbehavior::InfiniteLoop => {
            f.instruction(&I::Loop(BlockType::Empty));
            f.instruction(&I::Br(0));
            f.instruction(&I::End);
            f.instruction(&I::I32Const(0));
        }
        Misbehavior::OutOfBoundsRead => {
            f.instruction(&I::I32Const(0x0FFF_FFF0));
            f.instruction(&I::I32Load(mem(0, 2)));
        }
        Misbehavior::MemoryBomb => {
            // Try to grow by 1000 pages (64 MiB), which must fail (-1) under ResourceLimiter.
            f.instruction(&I::I32Const(1000));
            f.instruction(&I::MemoryGrow(0));
        }
        Misbehavior::EmitNan => {
            f.instruction(&I::LocalGet(1));
            f.instruction(&f32c(f32::NAN));
            f.instruction(&I::F32Store(mem(0, 2)));
            f.instruction(&I::I32Const(0));
        }
    }
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&f64c(0.0));
    f.instruction(&I::End);
    code.function(&f);

    m.section(&code);

    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(desc_offset as i32), manifest_bytes);
    m.section(&data);
    m.finish()
}

/// Build a tiny 0-input stereo instrument `.wasm` that responds to NoteOn/NoteOff
/// using `openplug_math::sin_f32` and `openplug_math::exp2_f32`.
fn build_instrument_wasm() -> Vec<u8> {
    let manifest = Manifest {
        id: "org.openplug.test.tone".into(),
        name: "Test Tone".into(),
        vendor: "OpenPlug".into(),
        version: "0.1.0".into(),
        category: PluginCategory::Instrument,
        description: "0-input note-driven sine instrument".into(),
        audio_inputs: vec![],
        audio_outputs: vec![BusSpec {
            name: "Main".into(),
            channels: 2,
            main: true,
        }],
        latency_samples: 0,
        tail_samples: 0,
        voices: 1,
        capabilities: Capabilities {
            note_input: true,
            ..Default::default()
        },
        params: vec![],
        telemetry: vec![],
        tools: vec![],
        state_schema: None,
    };
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let desc_offset = 64u32;
    let io_base = ((desc_offset + manifest_bytes.len() as u32 + 31) / 16) * 16;

    // Memory slots:
    // 0..8:  f64 sample_rate
    // 8..12: i32 gate (0/1)
    // 12..16: f32 freq
    // 16..20: f32 velocity
    // 20..24: f32 phase
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([ValType::F32], [ValType::F32]); // 0: sin_f32 / exp2_f32
    types.ty().function([], [ValType::I32]); // 1
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I32]); // 2
    types.ty().function(
        [ValType::F64, ValType::I32, ValType::I32, ValType::I32],
        [ValType::I32],
    ); // 3
    types.ty().function([], []); // 4
    types.ty().function(
        [
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
        ],
        [ValType::I32],
    ); // 5
    types.ty().function([ValType::I32, ValType::F64], []); // 6
    types.ty().function([ValType::I32], [ValType::F64]); // 7
    m.section(&types);

    let mut imports = ImportSection::new();
    imports.import(
        math_imports::MODULE,
        math_imports::SIN_F32,
        wasm_encoder::EntityType::Function(0),
    ); // func 0
    imports.import(
        math_imports::MODULE,
        math_imports::EXP2_F32,
        wasm_encoder::EntityType::Function(0),
    ); // func 1
    m.section(&imports);

    let mut funcs = FunctionSection::new();
    for ty in [1, 1, 2, 3, 4, 5, 6, 7] {
        funcs.function(ty);
    }
    m.section(&funcs);

    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    m.section(&memories);

    let mut exps = ExportSection::new();
    exps.export(exports::MEMORY, ExportKind::Memory, 0);
    exps.export(exports::ABI_VERSION, ExportKind::Func, 2);
    exps.export(exports::IO_BASE, ExportKind::Func, 3);
    exps.export(exports::DESCRIBE, ExportKind::Func, 4);
    exps.export(exports::INIT, ExportKind::Func, 5);
    exps.export(exports::RESET, ExportKind::Func, 6);
    exps.export(exports::PROCESS, ExportKind::Func, 7);
    exps.export(exports::SET_PARAM, ExportKind::Func, 8);
    exps.export(exports::GET_PARAM, ExportKind::Func, 9);
    m.section(&exps);

    let mut code = CodeSection::new();
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(ABI_VERSION as i32));
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&I::I32Const(io_base as i32));
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::I32GeU);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::I32Const(desc_offset as i32));
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    f.instruction(&I::End);
    f.instruction(&I::I32Const(manifest_bytes.len() as i32));
    f.instruction(&I::End);
    code.function(&f);

    // op_init(rate, ...)
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(0));
    f.instruction(&I::LocalGet(0));
    f.instruction(&I::F64Store(mem(0, 3)));
    f.instruction(&I::I32Const(8));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::I32Store(mem(0, 2)));
    f.instruction(&I::I32Const(20));
    f.instruction(&f32c(0.0));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::End);
    code.function(&f);

    // op_reset
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(8));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::I32Store(mem(0, 2)));
    f.instruction(&I::I32Const(20));
    f.instruction(&f32c(0.0));
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::End);
    code.function(&f);

    // op_process(in_ptr=0, out_ptr=1, frames=2, ev_ptr=3, ev_count=4)
    // locals: 5=i, 6=ev_idx, 7=ev_addr, 8=sample, 9=phase
    let mut f = Function::new([(3, ValType::I32), (2, ValType::F32)]);
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));

    // Process events at frame <= i
    f.instruction(&I::Block(BlockType::Empty));
    f.instruction(&I::Loop(BlockType::Empty));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::LocalGet(4));
    f.instruction(&I::I32GeU);
    f.instruction(&I::BrIf(1));
    f.instruction(&I::LocalGet(3));
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(24));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalTee(7));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32GtU);
    f.instruction(&I::BrIf(1));
    // NoteOn (kind == 1)
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(8));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Store(mem(0, 2))); // gate = 1
                                            // freq = 440.0 * exp2((key - 69) / 12)
    f.instruction(&I::I32Const(12));
    f.instruction(&f32c(440.0));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::I32Load(mem(8, 2)));
    f.instruction(&I::I32Const(0xFF));
    f.instruction(&I::I32And);
    f.instruction(&I::I32Const(69));
    f.instruction(&I::I32Sub);
    f.instruction(&I::F32ConvertI32S);
    f.instruction(&f32c(12.0));
    f.instruction(&I::F32Div);
    f.instruction(&I::Call(1)); // exp2_f32
    f.instruction(&I::F32Mul);
    f.instruction(&I::F32Store(mem(0, 2)));
    // velocity
    f.instruction(&I::I32Const(16));
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::F64Load(mem(16, 3)));
    f.instruction(&I::F32DemoteF64);
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::I32Const(20));
    f.instruction(&f32c(0.0));
    f.instruction(&I::F32Store(mem(0, 2))); // phase = 0
    f.instruction(&I::End);
    // NoteOff (kind == 2)
    f.instruction(&I::LocalGet(7));
    f.instruction(&I::I32Load(mem(4, 2)));
    f.instruction(&I::I32Const(2));
    f.instruction(&I::I32Eq);
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(8));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::I32Store(mem(0, 2)));
    f.instruction(&I::End);
    f.instruction(&I::LocalGet(6));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(6));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);

    // sample = gate ? sin(phase * TAU) * vel : 0
    f.instruction(&f32c(0.0));
    f.instruction(&I::LocalSet(8));
    f.instruction(&I::I32Const(8));
    f.instruction(&I::I32Load(mem(0, 2)));
    f.instruction(&I::If(BlockType::Empty));
    f.instruction(&I::I32Const(20));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::LocalTee(9));
    f.instruction(&f32c(std::f32::consts::TAU));
    f.instruction(&I::F32Mul);
    f.instruction(&I::Call(0)); // sin_f32
    f.instruction(&I::I32Const(16));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::F32Mul);
    f.instruction(&I::LocalSet(8));
    // phase += freq / rate
    f.instruction(&I::I32Const(20));
    f.instruction(&I::LocalGet(9));
    f.instruction(&I::I32Const(12));
    f.instruction(&I::F32Load(mem(0, 2)));
    f.instruction(&I::I32Const(0));
    f.instruction(&I::F64Load(mem(0, 3)));
    f.instruction(&I::F32DemoteF64);
    f.instruction(&I::F32Div);
    f.instruction(&I::F32Add);
    f.instruction(&I::F32Store(mem(0, 2)));
    f.instruction(&I::End);

    // Write L and R
    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::F32Store(mem(0, 2)));

    f.instruction(&I::LocalGet(1));
    f.instruction(&I::LocalGet(2));
    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Add);
    f.instruction(&I::I32Const(4));
    f.instruction(&I::I32Mul);
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalGet(8));
    f.instruction(&I::F32Store(mem(0, 2)));

    f.instruction(&I::LocalGet(5));
    f.instruction(&I::I32Const(1));
    f.instruction(&I::I32Add);
    f.instruction(&I::LocalSet(5));
    f.instruction(&I::Br(0));
    f.instruction(&I::End);
    f.instruction(&I::End);
    f.instruction(&I::I32Const(0));
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&I::End);
    code.function(&f);

    let mut f = Function::new([]);
    f.instruction(&f64c(0.0));
    f.instruction(&I::End);
    code.function(&f);

    m.section(&code);
    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(desc_offset as i32), manifest_bytes);
    m.section(&data);
    m.finish()
}

#[test]
fn stereo_effect_params_math_telemetry_state_tool_and_determinism() -> Result<()> {
    let manifest = Manifest {
        id: "org.openplug.test.sat".into(),
        name: "Tanh Saturator".into(),
        vendor: "OpenPlug".into(),
        version: "0.1.0".into(),
        category: PluginCategory::Effect,
        description: "Stereo saturating gain".into(),
        audio_inputs: vec![BusSpec {
            name: "Main".into(),
            channels: 2,
            main: true,
        }],
        audio_outputs: vec![BusSpec {
            name: "Main".into(),
            channels: 2,
            main: true,
        }],
        latency_samples: 0,
        tail_samples: 0,
        voices: 0,
        capabilities: Capabilities {
            structured_state: true,
            custom_tools: true,
            ..Default::default()
        },
        params: vec![ParamSpec {
            id: 1,
            key: "drive/gain".into(),
            name: "Gain".into(),
            group: "Drive".into(),
            unit: "x".into(),
            kind: ParamKind::Float,
            min: 0.0,
            max: 4.0,
            default: 1.0,
            curve: ParamCurve::Linear,
            skew: None,
            labels: vec![],
            automatable: true,
            modulatable: true,
            readonly: false,
        }],
        telemetry: vec![TelemetrySpec {
            id: 0,
            key: "meter/peak".into(),
            name: "Output Peak".into(),
            kind: TelemetryKind::Meter,
            len: 2,
        }],
        tools: vec![ToolSpec {
            name: "boost".into(),
            description: "Double the drive gain".into(),
            input_schema: json!({"type": "object"}),
        }],
        state_schema: None,
    };

    let wasm = build_stereo_effect_wasm(&manifest);
    // Size check: full stereo saturator + telemetry + tool + JSON manifest fits in < 2 KB!
    assert!(wasm.len() < 2048, "unexpected wasm size {}", wasm.len());
    let bundle = PluginBundle::from_wasm(manifest, &wasm).unwrap();
    // No views shipped -> host supplies its own stock UI.
    assert!(bundle.views.is_empty());

    let engine = OpenPlugEngine::new(HostConfig::default())?;
    let compiled = engine.compile_bundle(&bundle)?;
    let mut inst_a = compiled.instantiate(48_000.0, 256, None, None)?;
    let mut inst_b = compiled.instantiate(48_000.0, 256, None, None)?;

    assert_eq!(inst_a.manifest().id, "org.openplug.test.sat");
    assert_eq!(inst_a.format_param(1, 1.5)?, "1.50 x");
    assert_eq!(inst_a.parse_param(1, "2.25")?, Some(2.25));

    // Sample-accurate mid-block ParamChange: frames 0..64 at gain 0.5, 64..128 at gain 2.0.
    let in_l = vec![0.4f32; 128];
    let in_r = vec![-0.25f32; 128];
    let mut out_la = vec![0.0f32; 128];
    let mut out_ra = vec![0.0f32; 128];
    let mut out_lb = vec![0.0f32; 128];
    let mut out_rb = vec![0.0f32; 128];
    let events = [
        Event::ParamChange {
            frame: 0,
            id: 1,
            value: 0.5,
        },
        Event::ParamChange {
            frame: 64,
            id: 1,
            value: 2.0,
        },
    ];
    let t = Transport::default();
    inst_a.process(
        &[&in_l, &in_r],
        &mut [&mut out_la, &mut out_ra],
        128,
        &events,
        &t,
    )?;
    inst_b.process(
        &[&in_l, &in_r],
        &mut [&mut out_lb, &mut out_rb],
        128,
        &events,
        &t,
    )?;

    // Exact bit-for-bit determinism across independent instances & libm reference.
    assert_eq!(out_la, out_lb);
    assert_eq!(out_ra, out_rb);
    let want_l0 = libm::tanhf(0.4 * 0.5);
    let want_l1 = libm::tanhf(0.4 * 2.0);
    let want_r1 = libm::tanhf(-0.25 * 2.0);
    assert_eq!(out_la[0].to_bits(), want_l0.to_bits());
    assert_eq!(out_la[63].to_bits(), want_l0.to_bits());
    assert_eq!(out_la[64].to_bits(), want_l1.to_bits());
    assert_eq!(out_ra[127].to_bits(), want_r1.to_bits());

    // Live telemetry matches exact stereo peaks.
    let peaks = inst_a.read_telemetry(0)?;
    assert_eq!(peaks.len(), 2);
    assert_eq!(peaks[0].to_bits(), want_l1.abs().to_bits());
    assert_eq!(peaks[1].to_bits(), want_r1.abs().to_bits());

    // Default synthesized structured JSON state round-trips cleanly.
    let saved = inst_a.get_state()?;
    assert_eq!(saved, json!({"params": {"drive/gain": 2.0}}));
    inst_a.set_param(1, 0.25)?;
    assert_eq!(inst_a.get_param(1)?, 0.25);
    inst_a.set_state(&saved)?;
    assert_eq!(inst_a.get_param(1)?, 2.0);

    // Semantic agent tool call modifies DSP state directly.
    let reply = inst_a.invoke_tool("boost", &json!({}))?;
    assert_eq!(reply, json!({"boosted": true}));
    assert_eq!(inst_a.get_param(1)?, 4.0);

    // Cranelift JIT throughput sanity check: 1 full second (48,000 stereo frames in 128-frame blocks).
    let start = Instant::now();
    for _ in 0..(48_000 / 128) {
        inst_a.process(
            &[&in_l, &in_r],
            &mut [&mut out_la, &mut out_ra],
            128,
            &[],
            &t,
        )?;
    }
    let elapsed = start.elapsed();
    eprintln!(
        "OpenPlug Phase A benchmark: stereo tanh saturator wasm = {} bytes, 1s @ 48 kHz processed in {:?}",
        wasm.len(),
        elapsed
    );
    assert!(
        elapsed.as_millis() < 250,
        "1s of Cranelift JIT stereo DSP took unexpectedly long: {elapsed:?}"
    );
    Ok(())
}

#[test]
fn instrument_receives_sample_accurate_notes() -> Result<()> {
    let wasm = build_instrument_wasm();
    let engine = OpenPlugEngine::new(HostConfig::default())?;
    let compiled = engine.compile(&wasm)?;
    let mut inst = compiled.instantiate(48_000.0, 256, None, None)?;
    assert_eq!(inst.input_channels(), 0);
    assert_eq!(inst.output_channels(), 2);

    let mut out_l = vec![0.0f32; 256];
    let mut out_r = vec![0.0f32; 256];
    let events = [
        Event::NoteOn {
            frame: 16,
            channel: 0,
            key: 69, // A4 = 440 Hz
            note_id: 1,
            velocity: 0.8,
        },
        Event::NoteOff {
            frame: 200,
            channel: 0,
            key: 69,
            note_id: 1,
            velocity: 0.0,
        },
    ];
    inst.process(
        &[],
        &mut [&mut out_l, &mut out_r],
        256,
        &events,
        &Transport::default(),
    )?;
    assert!(out_l[..16].iter().all(|&s| s == 0.0));
    assert!(out_l[17..200].iter().any(|&s| s.abs() > 0.7));
    assert!(out_l[200..].iter().all(|&s| s == 0.0));
    assert_eq!(out_l, out_r);
    Ok(())
}

#[test]
fn sandbox_forbids_wasi_and_arbitrary_host_imports() -> Result<()> {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], []);
    m.section(&types);
    let mut imports = ImportSection::new();
    imports.import(
        "wasi_snapshot_preview1",
        "fd_read",
        wasm_encoder::EntityType::Function(0),
    );
    m.section(&imports);
    let wasm = m.finish();

    let engine = OpenPlugEngine::new(HostConfig::default())?;
    let err = engine
        .compile(&wasm)
        .err()
        .expect("must reject WASI import");
    assert!(
        err.to_string().contains("forbids host import"),
        "unexpected error: {err:#}"
    );
    Ok(())
}

#[test]
fn sandbox_aborts_infinite_loop_via_epoch_watchdog() -> Result<()> {
    let wasm = build_adversarial_wasm(Misbehavior::InfiniteLoop);
    let engine = OpenPlugEngine::new(HostConfig {
        epoch_tick_ms: 2,
        process_timeout_ms: 30,
        ..Default::default()
    })?;
    let compiled = engine.compile(&wasm)?;
    let mut inst = compiled.instantiate(48_000.0, 128, None, None)?;

    let in_ch = vec![0.5f32; 128];
    let mut out_l = vec![1.0f32; 128];
    let mut out_r = vec![1.0f32; 128];
    let start = Instant::now();
    let err = inst
        .process(
            &[&in_ch, &in_ch],
            &mut [&mut out_l, &mut out_r],
            128,
            &[],
            &Transport::default(),
        )
        .unwrap_err();
    let elapsed = start.elapsed();
    assert!(
        err.to_string().contains("timed out"),
        "expected timeout error, got: {err:#}"
    );
    assert!(
        elapsed.as_millis() < 500,
        "epoch abort took too long: {elapsed:?}"
    );
    assert!(out_l.iter().all(|&s| s == 0.0));
    assert!(out_r.iter().all(|&s| s == 0.0));
    assert!(inst.fault().is_some());
    Ok(())
}

#[test]
fn sandbox_contains_oob_trap_memory_bomb_and_nan_output() -> Result<()> {
    let engine = OpenPlugEngine::new(HostConfig {
        max_memory_bytes: 1024 * 1024, // strict 1 MiB cap for test
        ..Default::default()
    })?;
    let in_ch = vec![0.25f32; 64];

    // 1. Out-of-bounds memory trap.
    let mut oob = engine
        .compile(&build_adversarial_wasm(Misbehavior::OutOfBoundsRead))?
        .instantiate(48_000.0, 64, None, None)?;
    let (mut ol, mut or) = (vec![1.0; 64], vec![1.0; 64]);
    let err = oob
        .process(
            &[&in_ch, &in_ch],
            &mut [&mut ol, &mut or],
            64,
            &[],
            &Transport::default(),
        )
        .unwrap_err();
    assert!(err.to_string().contains("trapped"), "{err:#}");
    assert!(ol.iter().all(|&s| s == 0.0));

    // 2. Memory bomb (trying to grow 64 MiB under 1 MiB cap -> returns -1).
    let mut bomb = engine
        .compile(&build_adversarial_wasm(Misbehavior::MemoryBomb))?
        .instantiate(48_000.0, 64, None, None)?;
    let (mut ol, mut or) = (vec![1.0; 64], vec![1.0; 64]);
    let err = bomb
        .process(
            &[&in_ch, &in_ch],
            &mut [&mut ol, &mut or],
            64,
            &[],
            &Transport::default(),
        )
        .unwrap_err();
    assert!(err.to_string().contains("failed (-1"), "{err:#}");

    // 3. NaN output sanitized & faulted cleanly.
    let mut nan = engine
        .compile(&build_adversarial_wasm(Misbehavior::EmitNan))?
        .instantiate(48_000.0, 64, None, None)?;
    let (mut ol, mut or) = (vec![1.0; 64], vec![1.0; 64]);
    let err = nan
        .process(
            &[&in_ch, &in_ch],
            &mut [&mut ol, &mut or],
            64,
            &[],
            &Transport::default(),
        )
        .unwrap_err();
    assert!(err.to_string().contains("non-finite"), "{err:#}");
    assert!(ol.iter().all(|&s| s == 0.0));
    assert!(or.iter().all(|&s| s == 0.0));
    Ok(())
}
