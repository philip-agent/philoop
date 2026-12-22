//! Third-party PACT ABI v1 conformance tests (no `pact-lang` dependency).
//!
//! Emits standalone `wasm32` modules matching the C/Rust ABI reference in
//! `pact/SPEC.md` and verifies:
//! - Custom `pact_format_param` display formatting
//! - Host transport sync via `pact_set_transport`
//! - Non-redistributable commercial bundle metadata (`redistributable: false`)
//!   and `CoreRef` project reference generation with optional `frozen_stem`.
//! - The host information of §4: the version gate, the transport and track
//!   records, the render mode, missing and wrongly typed optional exports,
//!   and no allocation per block.
use pact_host::{HostConfig, PactEngine};
use pact_spec::{
    abi::{
        exports, ABI_VERSION, ERR_BUFFER_TOO_SMALL, ERR_INTERNAL, ERR_INVALID_ARG, ERR_NOT_FOUND,
        RENDER_OFFLINE, RENDER_REALTIME, TRACK_INFO_SIZE, TRANSPORT_SIZE,
    },
    transport_flags, BusSpec, Capabilities, Manifest, ParamCurve, ParamKind, ParamSpec,
    PluginBundle, PluginCategory, TrackInfo, TrackKind, TrackLocation, Transport,
};
use wasm_encoder::{
    CodeSection, ConstExpr, DataSection, ExportKind, ExportSection, Function, FunctionSection,
    GlobalSection, GlobalType, Ieee64, Instruction, MemArg, MemArgTarget, MemorySection,
    MemoryType, Module, TypeSection, ValType,
};

fn mem(offset: u64, align: u32) -> MemArg {
    MemArg {
        offset,
        align,
        target: MemArgTarget::Memory(0),
        ordering: None,
    }
}

/// Build a minimal third-party stereo gain `.wasm` exporting `pact_format_param`
/// and `pact_set_transport` (as an external C or Rust plugin would).
fn build_third_party_gain_wasm(manifest_json: &[u8]) -> Vec<u8> {
    // Static memory layout:
    //   0x0100.. : manifest JSON bytes
    //   0x0800.. : formatted label "UNITY" (5 bytes)
    //   0x1000.. : host I/O arena (`pact_io_base`)
    const MANIFEST_ADDR: u32 = 0x0100;
    const FMT_ADDR: u32 = 0x0800;
    const IO_BASE: u32 = 0x1000;
    const FMT_STR: &[u8] = b"UNITY";

    let mut module = Module::new();

    // Types:
    // 0: () -> u32
    // 1: (u32, u32) -> i32
    // 2: (f64, u32, u32, u32) -> i32   (pact_init)
    // 3: () -> ()
    // 4: (u32, u32, u32, u32, u32) -> i32
    // 5: (u32, f64) -> ()              (pact_set_param)
    // 6: (u32) -> f64
    // 7: (u32, f64, u32, u32) -> i32   (pact_format_param)
    // 8: (u32, u32) -> ()              (pact_set_transport)
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I32]);
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I32]);
    types.ty().function(
        [ValType::F64, ValType::I32, ValType::I32, ValType::I32],
        [ValType::I32],
    );
    types.ty().function([], []);
    types.ty().function(
        [
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
            ValType::I32,
        ],
        [ValType::I32],
    );
    types.ty().function([ValType::I32, ValType::F64], []);
    types.ty().function([ValType::I32], [ValType::F64]);
    types.ty().function(
        [ValType::I32, ValType::F64, ValType::I32, ValType::I32],
        [ValType::I32],
    );
    types.ty().function([ValType::I32, ValType::I32], []);
    module.section(&types);

    let mut funcs = FunctionSection::new();
    funcs.function(0); // 0: pact_abi_version
    funcs.function(0); // 1: pact_io_base
    funcs.function(1); // 2: pact_describe
    funcs.function(2); // 3: pact_init
    funcs.function(3); // 4: pact_reset
    funcs.function(4); // 5: pact_process
    funcs.function(5); // 6: pact_set_param
    funcs.function(6); // 7: pact_get_param
    funcs.function(7); // 8: pact_format_param
    funcs.function(8); // 9: pact_set_transport
    module.section(&funcs);

    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 4,
        maximum: Some(16),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    module.section(&memories);

    // Globals: 0 = gain (f64, default 1.0), 1 = last_bpm (f64, default 120.0)
    let mut globals = GlobalSection::new();
    globals.global(
        GlobalType {
            val_type: ValType::F64,
            mutable: true,
            shared: false,
        },
        &ConstExpr::f64_const(Ieee64::from(1.0)),
    );
    globals.global(
        GlobalType {
            val_type: ValType::F64,
            mutable: true,
            shared: false,
        },
        &ConstExpr::f64_const(Ieee64::from(120.0)),
    );
    module.section(&globals);

    let mut exports_sec = ExportSection::new();
    exports_sec.export(exports::MEMORY, ExportKind::Memory, 0);
    exports_sec.export(exports::ABI_VERSION, ExportKind::Func, 0);
    exports_sec.export(exports::IO_BASE, ExportKind::Func, 1);
    exports_sec.export(exports::DESCRIBE, ExportKind::Func, 2);
    exports_sec.export(exports::INIT, ExportKind::Func, 3);
    exports_sec.export(exports::RESET, ExportKind::Func, 4);
    exports_sec.export(exports::PROCESS, ExportKind::Func, 5);
    exports_sec.export(exports::SET_PARAM, ExportKind::Func, 6);
    exports_sec.export(exports::GET_PARAM, ExportKind::Func, 7);
    exports_sec.export(exports::FORMAT_PARAM, ExportKind::Func, 8);
    exports_sec.export(exports::SET_TRANSPORT, ExportKind::Func, 9);
    module.section(&exports_sec);

    let mut code = CodeSection::new();

    // 0: pact_abi_version
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(ABI_VERSION as i32));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 1: pact_io_base
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(IO_BASE as i32));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 2: pact_describe(out_ptr, out_cap)
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32Const(manifest_json.len() as i32));
    f.instruction(&Instruction::I32LtU);
    f.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
    f.instruction(&Instruction::I32Const(manifest_json.len() as i32));
    f.instruction(&Instruction::Return);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32Const(MANIFEST_ADDR as i32));
    f.instruction(&Instruction::I32Const(manifest_json.len() as i32));
    f.instruction(&Instruction::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    f.instruction(&Instruction::I32Const(manifest_json.len() as i32));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 3: pact_init
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 4: pact_reset
    let mut f = Function::new([]);
    f.instruction(&Instruction::End);
    code.function(&f);

    // 5: pact_process(in_ptr, out_ptr, frames, ev_ptr, ev_count)
    // Multiplies every sample across both stereo planes by `gain * (last_bpm / 120.0)`.
    let mut f = Function::new([(2, ValType::I32), (1, ValType::F32)]);
    // local 5 = total_samples = frames * 2, local 6 = idx, local 7 = scale
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I32Const(2));
    f.instruction(&Instruction::I32Mul);
    f.instruction(&Instruction::LocalSet(5));
    f.instruction(&Instruction::GlobalGet(0));
    f.instruction(&Instruction::GlobalGet(1));
    f.instruction(&Instruction::F64Const(Ieee64::from(120.0)));
    f.instruction(&Instruction::F64Div);
    f.instruction(&Instruction::F64Mul);
    f.instruction(&Instruction::F32DemoteF64);
    f.instruction(&Instruction::LocalSet(7));
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::LocalSet(6));

    f.instruction(&Instruction::Block(wasm_encoder::BlockType::Empty));
    f.instruction(&Instruction::Loop(wasm_encoder::BlockType::Empty));
    f.instruction(&Instruction::LocalGet(6));
    f.instruction(&Instruction::LocalGet(5));
    f.instruction(&Instruction::I32GeU);
    f.instruction(&Instruction::BrIf(1));

    // out[idx] = in[idx] * scale
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::LocalGet(6));
    f.instruction(&Instruction::I32Const(4));
    f.instruction(&Instruction::I32Mul);
    f.instruction(&Instruction::I32Add);

    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::LocalGet(6));
    f.instruction(&Instruction::I32Const(4));
    f.instruction(&Instruction::I32Mul);
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::F32Load(mem(0, 2)));
    f.instruction(&Instruction::LocalGet(7));
    f.instruction(&Instruction::F32Mul);
    f.instruction(&Instruction::F32Store(mem(0, 2)));

    f.instruction(&Instruction::LocalGet(6));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::I32Add);
    f.instruction(&Instruction::LocalSet(6));
    f.instruction(&Instruction::Br(0));
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 6: pact_set_param(id, val) -> ()
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32Eqz);
    f.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::GlobalSet(0));
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::End);
    code.function(&f);

    // 7: pact_get_param(id)
    let mut f = Function::new([]);
    f.instruction(&Instruction::GlobalGet(0));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 8: pact_format_param(id, val, out_ptr, out_cap) -> i32
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::I32Ne);
    f.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
    f.instruction(&Instruction::I32Const(ERR_NOT_FOUND));
    f.instruction(&Instruction::Return);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(3));
    f.instruction(&Instruction::I32Const(FMT_STR.len() as i32));
    f.instruction(&Instruction::I32LtU);
    f.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
    f.instruction(&Instruction::I32Const(ERR_BUFFER_TOO_SMALL));
    f.instruction(&Instruction::Return);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::I32Const(FMT_ADDR as i32));
    f.instruction(&Instruction::I32Const(FMT_STR.len() as i32));
    f.instruction(&Instruction::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    f.instruction(&Instruction::I32Const(FMT_STR.len() as i32));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 9: pact_set_transport(info_ptr, info_len): the tempo at byte 24, when
    // the record is whole and its HAS_TEMPO flag (bit 0) is set.
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32Const(TRANSPORT_SIZE as i32));
    f.instruction(&Instruction::I32GeU);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32Load(mem(0, 2)));
    f.instruction(&Instruction::I32Const(1));
    f.instruction(&Instruction::I32And);
    f.instruction(&Instruction::I32And);
    f.instruction(&Instruction::If(wasm_encoder::BlockType::Empty));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::F64Load(mem(24, 3)));
    f.instruction(&Instruction::GlobalSet(1));
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::End);
    code.function(&f);

    module.section(&code);

    let mut data = DataSection::new();
    data.active(
        0,
        &ConstExpr::i32_const(MANIFEST_ADDR as i32),
        manifest_json.iter().copied(),
    );
    data.active(
        0,
        &ConstExpr::i32_const(FMT_ADDR as i32),
        FMT_STR.iter().copied(),
    );
    module.section(&data);

    module.finish()
}

#[test]
fn third_party_wasm_conforms_to_pact_abi_v1_format_transport_and_core_ref() {
    let manifest = Manifest {
        id: "com.thirdparty.gain".into(),
        name: "Third-Party Gain".into(),
        vendor: "ThirdParty Audio".into(),
        version: "1.2.3".into(),
        category: PluginCategory::Effect,
        description: "Hand-compiled C/Rust ABI v1 conformance module".into(),
        audio_inputs: vec![BusSpec {
            name: "In".into(),
            channels: 2,
            main: true,
        }],
        audio_outputs: vec![BusSpec {
            name: "Out".into(),
            channels: 2,
            main: true,
        }],
        latency_samples: 0,
        tail_samples: 0,
        voices: 0,
        capabilities: Capabilities {
            transport: true,
            ..Default::default()
        },
        params: vec![ParamSpec {
            id: 0,
            key: "gain".into(),
            name: "Gain".into(),
            group: "Output".into(),
            unit: "x".into(),
            kind: ParamKind::Float,
            min: 0.0,
            max: 4.0,
            default: 1.0,
            curve: ParamCurve::Linear,
            skew: None,
            labels: vec![],
            automatable: true,
            modulatable: false,
            readonly: false,
        }],
        telemetry: vec![],
        tools: vec![],
        state_schema: None,
    };

    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let wasm = build_third_party_gain_wasm(&manifest_bytes);

    // Commercial non-redistributable packaging (`redistributable: false`) + `CoreRef`.
    let mut bundle = PluginBundle::from_wasm(manifest, &wasm).unwrap();
    bundle.redistributable = false;
    let core_ref = bundle.core_ref(Some("Stems/gain-frozen.wav".into()));
    assert_eq!(core_ref.id, "com.thirdparty.gain");
    assert_eq!(core_ref.version, "1.2.3");
    assert_eq!(
        core_ref.wasm_sha256.as_deref(),
        Some(bundle.wasm_sha256.as_str())
    );
    assert_eq!(
        core_ref.frozen_stem.as_deref(),
        Some("Stems/gain-frozen.wav")
    );

    let engine = PactEngine::new(HostConfig::default()).unwrap();
    let compiled = engine.compile_bundle(&bundle).unwrap();
    let mut inst = compiled.instantiate(48_000.0, 64, None, None).unwrap();

    // Custom `pact_format_param` export overrides default formatting.
    assert_eq!(inst.format_param(0, 1.0).unwrap(), "UNITY");

    // Set param = 0.5 and transport tempo = 240.0 -> combined scale = 0.5 * (240 / 120) = 1.0.
    inst.set_param(0, 0.5).unwrap();
    let transport = Transport {
        flags: transport_flags::IS_PLAYING
            | transport_flags::HAS_TEMPO
            | transport_flags::HAS_BEATS_TIMELINE
            | transport_flags::HAS_TIME_SIGNATURE,
        tempo: 240.0,
        ppq_pos: 4.0,
        time_sig_num: 4,
        time_sig_den: 4,
        ..Transport::default()
    };
    let in_l = [0.25_f32; 16];
    let in_r = [-0.5_f32; 16];
    let mut out_l = [0.0_f32; 16];
    let mut out_r = [0.0_f32; 16];
    inst.process(
        &[&in_l, &in_r],
        &mut [&mut out_l, &mut out_r],
        16,
        &[],
        &transport,
    )
    .unwrap();
    assert!((out_l[0] - 0.25).abs() < 1e-6);
    assert!((out_r[0] - (-0.5)).abs() < 1e-6);
}

/// How the host-information conformance module is built.
#[derive(Clone, Copy)]
struct Recorder {
    /// What `pact_abi_version` returns.
    version: u32,
    /// Export `pact_set_transport(info_ptr, info_len)`; `scalar` exports a
    /// wrong, seven-scalar signature instead.
    transport: bool,
    scalar: bool,
    /// Export `pact_set_render_mode`, returning this status for a known mode.
    render_mode: Option<i32>,
    /// Export `pact_set_track_info`.
    track_info: bool,
    /// Manage memory through `pact_alloc` instead of `pact_io_base`.
    guest_alloc: bool,
    /// `pact_describe` traps, so a host must refuse the core before it.
    describe_traps: bool,
}

impl Default for Recorder {
    fn default() -> Self {
        Self {
            version: ABI_VERSION,
            transport: true,
            scalar: false,
            render_mode: Some(0),
            track_info: true,
            guest_alloc: false,
            describe_traps: false,
        }
    }
}

const TRACK_ADDR: u32 = 0x2000;
const ARENA: u32 = 0x4000;

/// A third-party module that reports what the host tells it. Each block's
/// left output holds the transport record's 128 bytes, read during
/// `pact_process` from the pointer `pact_set_transport` was given, then the
/// record's length, the call counts and the render mode. The right output
/// holds the 280 track bytes `pact_set_track_info` copied during its call.
fn recorder_wasm(manifest_json: &[u8], r: Recorder) -> Vec<u8> {
    use wasm_encoder::BlockType;
    const MANIFEST_ADDR: u32 = 0x0100;
    let mut module = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I32]); // 0: () -> i32
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I32]); // 1
    types.ty().function(
        [ValType::F64, ValType::I32, ValType::I32, ValType::I32],
        [ValType::I32],
    ); // 2: pact_init
    types.ty().function([], []); // 3
    types.ty().function([ValType::I32; 5], [ValType::I32]); // 4: pact_process
    types.ty().function([ValType::I32, ValType::F64], []); // 5
    types.ty().function([ValType::I32], [ValType::F64]); // 6
    types.ty().function([ValType::I32, ValType::I32], []); // 7: records
    types.ty().function([ValType::I32], [ValType::I32]); // 8: render mode, alloc
    types.ty().function(
        [
            ValType::I32,
            ValType::I64,
            ValType::F64,
            ValType::F64,
            ValType::F64,
            ValType::I32,
            ValType::I32,
        ],
        [],
    ); // 9: the wrong scalar transport
    module.section(&types);

    // Functions: 0 abi, 1 io_base or alloc, 2 describe, 3 init, 4 reset,
    // 5 process, 6 set_param, 7 get_param, 8 set_transport, 9 render mode,
    // 10 track info.
    let mut funcs = FunctionSection::new();
    funcs.function(0);
    funcs.function(if r.guest_alloc { 8 } else { 0 });
    for ty in [1, 2, 3, 4, 5, 6] {
        funcs.function(ty);
    }
    funcs.function(if r.scalar { 9 } else { 7 });
    funcs.function(8);
    funcs.function(7);
    funcs.function(1); // Accept a JSON preset.
    module.section(&funcs);

    let mut memories = MemorySection::new();
    memories.memory(MemoryType {
        minimum: 16,
        maximum: Some(64),
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    module.section(&memories);

    // Globals: 0 transport ptr, 1 transport len, 2 transport calls, 3 mode,
    // 4 mode calls, 5 track calls, 6 bump pointer, 7 alloc calls.
    let mut globals = GlobalSection::new();
    for init in [0, 0, 0, 0, 0, 0, ARENA as i32, 0] {
        globals.global(
            GlobalType {
                val_type: ValType::I32,
                mutable: true,
                shared: false,
            },
            &ConstExpr::i32_const(init),
        );
    }
    module.section(&globals);

    let mut exports_sec = ExportSection::new();
    exports_sec.export(exports::MEMORY, ExportKind::Memory, 0);
    exports_sec.export(exports::ABI_VERSION, ExportKind::Func, 0);
    if r.guest_alloc {
        exports_sec.export(exports::ALLOC, ExportKind::Func, 1);
    } else {
        exports_sec.export(exports::IO_BASE, ExportKind::Func, 1);
    }
    exports_sec.export(exports::DESCRIBE, ExportKind::Func, 2);
    exports_sec.export(exports::INIT, ExportKind::Func, 3);
    exports_sec.export(exports::RESET, ExportKind::Func, 4);
    exports_sec.export(exports::PROCESS, ExportKind::Func, 5);
    exports_sec.export(exports::SET_PARAM, ExportKind::Func, 6);
    exports_sec.export(exports::GET_PARAM, ExportKind::Func, 7);
    if r.transport {
        exports_sec.export(exports::SET_TRANSPORT, ExportKind::Func, 8);
    }
    if r.render_mode.is_some() {
        exports_sec.export(exports::SET_RENDER_MODE, ExportKind::Func, 9);
    }
    if r.track_info {
        exports_sec.export(exports::SET_TRACK_INFO, ExportKind::Func, 10);
    }
    exports_sec.export(exports::SET_STATE, ExportKind::Func, 11);
    module.section(&exports_sec);

    let count = |f: &mut Function, global: u32| {
        f.instruction(&Instruction::GlobalGet(global));
        f.instruction(&Instruction::I32Const(1));
        f.instruction(&Instruction::I32Add);
        f.instruction(&Instruction::GlobalSet(global));
    };
    let mut code = CodeSection::new();

    // 0: pact_abi_version
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(r.version as i32));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 1: pact_io_base, or pact_alloc(bytes) bumping 16-byte blocks
    let mut f = Function::new([]);
    if r.guest_alloc {
        count(&mut f, 7);
        f.instruction(&Instruction::GlobalGet(6));
        f.instruction(&Instruction::GlobalGet(6));
        f.instruction(&Instruction::LocalGet(0));
        f.instruction(&Instruction::I32Const(15));
        f.instruction(&Instruction::I32Add);
        f.instruction(&Instruction::I32Const(-16));
        f.instruction(&Instruction::I32And);
        f.instruction(&Instruction::I32Add);
        f.instruction(&Instruction::GlobalSet(6));
    } else {
        f.instruction(&Instruction::I32Const(ARENA as i32));
    }
    f.instruction(&Instruction::End);
    code.function(&f);

    // 2: pact_describe(out_ptr, out_cap)
    let mut f = Function::new([]);
    if r.describe_traps {
        f.instruction(&Instruction::Unreachable);
    }
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32Const(manifest_json.len() as i32));
    f.instruction(&Instruction::I32LtU);
    f.instruction(&Instruction::If(BlockType::Empty));
    f.instruction(&Instruction::I32Const(manifest_json.len() as i32));
    f.instruction(&Instruction::Return);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32Const(MANIFEST_ADDR as i32));
    f.instruction(&Instruction::I32Const(manifest_json.len() as i32));
    f.instruction(&Instruction::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    f.instruction(&Instruction::I32Const(manifest_json.len() as i32));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 3: pact_init
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 4: pact_reset
    let mut f = Function::new([]);
    f.instruction(&Instruction::End);
    code.function(&f);

    // 5: pact_process(in_ptr, out_ptr, frames, ev_ptr, ev_count)
    // local 5 = i
    let mut f = Function::new([(1, ValType::I32)]);
    // Store `value` (f32 on the stack after `addr`) into out[channel][i].
    let byte_loop = |f: &mut Function, n: u32, source: &dyn Fn(&mut Function), right: bool| {
        f.instruction(&Instruction::I32Const(0));
        f.instruction(&Instruction::LocalSet(5));
        f.instruction(&Instruction::Block(BlockType::Empty));
        f.instruction(&Instruction::Loop(BlockType::Empty));
        f.instruction(&Instruction::LocalGet(5));
        f.instruction(&Instruction::I32Const(n as i32));
        f.instruction(&Instruction::I32GeU);
        f.instruction(&Instruction::BrIf(1));
        // out address
        f.instruction(&Instruction::LocalGet(1));
        if right {
            f.instruction(&Instruction::LocalGet(2));
            f.instruction(&Instruction::LocalGet(5));
            f.instruction(&Instruction::I32Add);
        } else {
            f.instruction(&Instruction::LocalGet(5));
        }
        f.instruction(&Instruction::I32Const(4));
        f.instruction(&Instruction::I32Mul);
        f.instruction(&Instruction::I32Add);
        // the byte at source + i
        source(f);
        f.instruction(&Instruction::LocalGet(5));
        f.instruction(&Instruction::I32Add);
        f.instruction(&Instruction::I32Load8U(mem(0, 0)));
        f.instruction(&Instruction::F32ConvertI32U);
        f.instruction(&Instruction::F32Store(mem(0, 2)));
        f.instruction(&Instruction::LocalGet(5));
        f.instruction(&Instruction::I32Const(1));
        f.instruction(&Instruction::I32Add);
        f.instruction(&Instruction::LocalSet(5));
        f.instruction(&Instruction::Br(0));
        f.instruction(&Instruction::End);
        f.instruction(&Instruction::End);
    };
    // Report the ABI event count at left[150]. For nonempty blocks
    // report the first four event slots on the right instead of track info.
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::LocalGet(4));
    f.instruction(&Instruction::F32ConvertI32U);
    f.instruction(&Instruction::F32Store(mem(150 * 4, 2)));
    f.instruction(&Instruction::LocalGet(4));
    f.instruction(&Instruction::If(BlockType::Empty));
    byte_loop(
        &mut f,
        4 * pact_spec::EVENT_SIZE as u32,
        &|f| {
            f.instruction(&Instruction::LocalGet(3));
        },
        true,
    );
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::Return);
    f.instruction(&Instruction::End);
    // Left: the transport record, read through the host's pointer now.
    f.instruction(&Instruction::GlobalGet(1));
    f.instruction(&Instruction::I32Const(TRANSPORT_SIZE as i32));
    f.instruction(&Instruction::I32GeU);
    f.instruction(&Instruction::If(BlockType::Empty));
    byte_loop(
        &mut f,
        TRANSPORT_SIZE as u32,
        &|f: &mut Function| {
            f.instruction(&Instruction::GlobalGet(0));
        },
        false,
    );
    f.instruction(&Instruction::End);
    // Then the length and the counts, at left 128..134.
    for (i, global) in [1u32, 2, 3, 4, 5, 7].into_iter().enumerate() {
        f.instruction(&Instruction::LocalGet(1));
        f.instruction(&Instruction::I32Const(((TRANSPORT_SIZE + i) * 4) as i32));
        f.instruction(&Instruction::I32Add);
        f.instruction(&Instruction::GlobalGet(global));
        f.instruction(&Instruction::F32ConvertI32U);
        f.instruction(&Instruction::F32Store(mem(0, 2)));
    }
    // Right: the track record as copied during `pact_set_track_info`.
    byte_loop(
        &mut f,
        TRACK_INFO_SIZE as u32,
        &|f: &mut Function| {
            f.instruction(&Instruction::I32Const(TRACK_ADDR as i32));
        },
        true,
    );
    f.instruction(&Instruction::I32Const(0));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 6: pact_set_param, 7: pact_get_param
    let mut f = Function::new([]);
    f.instruction(&Instruction::End);
    code.function(&f);
    let mut f = Function::new([]);
    f.instruction(&Instruction::F64Const(Ieee64::from(0.0)));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 8: pact_set_transport(info_ptr, info_len): keep the pointer, no copy.
    let mut f = Function::new([]);
    if !r.scalar {
        f.instruction(&Instruction::LocalGet(0));
        f.instruction(&Instruction::GlobalSet(0));
        f.instruction(&Instruction::LocalGet(1));
        f.instruction(&Instruction::GlobalSet(1));
        count(&mut f, 2);
    }
    f.instruction(&Instruction::End);
    code.function(&f);

    // 9: pact_set_render_mode(mode) -> status
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::I32Const(RENDER_OFFLINE as i32));
    f.instruction(&Instruction::I32GtU);
    f.instruction(&Instruction::If(BlockType::Empty));
    f.instruction(&Instruction::I32Const(ERR_INVALID_ARG));
    f.instruction(&Instruction::Return);
    f.instruction(&Instruction::End);
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::GlobalSet(3));
    count(&mut f, 4);
    f.instruction(&Instruction::I32Const(r.render_mode.unwrap_or(0)));
    f.instruction(&Instruction::End);
    code.function(&f);

    // 10: pact_set_track_info(info_ptr, info_len): copy it now.
    let mut f = Function::new([]);
    f.instruction(&Instruction::I32Const(TRACK_ADDR as i32));
    f.instruction(&Instruction::LocalGet(0));
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32Const(TRACK_INFO_SIZE as i32));
    f.instruction(&Instruction::LocalGet(1));
    f.instruction(&Instruction::I32Const(TRACK_INFO_SIZE as i32));
    f.instruction(&Instruction::I32LtU);
    f.instruction(&Instruction::Select);
    f.instruction(&Instruction::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    count(&mut f, 5);
    f.instruction(&Instruction::End);
    code.function(&f);
    let mut accept = Function::new([]);
    accept.instruction(&Instruction::I32Const(0x3000));
    accept.instruction(&Instruction::GlobalGet(0));
    accept.instruction(&Instruction::I32Const(TRANSPORT_SIZE as i32));
    accept.instruction(&Instruction::MemoryCopy {
        src_mem: 0,
        dst_mem: 0,
    });
    accept.instruction(&Instruction::I32Const(0));
    accept.instruction(&Instruction::End);
    code.function(&accept);
    module.section(&code);

    let mut data = DataSection::new();
    data.active(
        0,
        &ConstExpr::i32_const(MANIFEST_ADDR as i32),
        manifest_json.iter().copied(),
    );
    module.section(&data);
    module.finish()
}

fn recorder_manifest() -> Vec<u8> {
    let manifest = Manifest {
        id: "com.thirdparty.recorder".into(),
        name: "Host Recorder".into(),
        vendor: "ThirdParty Audio".into(),
        version: "1.0.0".into(),
        category: PluginCategory::Effect,
        description: "Reports the host information it receives".into(),
        audio_inputs: vec![BusSpec {
            name: "In".into(),
            channels: 2,
            main: true,
        }],
        audio_outputs: vec![BusSpec {
            name: "Out".into(),
            channels: 2,
            main: true,
        }],
        latency_samples: 0,
        tail_samples: 0,
        voices: 0,
        capabilities: Capabilities {
            transport: true,
            ..Default::default()
        },
        params: vec![],
        telemetry: vec![],
        tools: vec![],
        state_schema: None,
    };
    serde_json::to_vec(&manifest).unwrap()
}

/// What one block of the recorder reports.
struct Report {
    transport: Transport,
    counts: [u32; 6],
    track: [u8; TRACK_INFO_SIZE],
}

fn record(inst: &mut pact_host::PactInstance, transport: &Transport) -> Report {
    const FRAMES: usize = 512;
    let silence = [0.0f32; FRAMES];
    let (mut l, mut r) = ([0.0f32; FRAMES], [0.0f32; FRAMES]);
    inst.process(
        &[&silence, &silence],
        &mut [&mut l, &mut r],
        FRAMES,
        &[],
        transport,
    )
    .unwrap();
    let mut bytes = [0u8; TRANSPORT_SIZE];
    for (b, x) in bytes.iter_mut().zip(&l) {
        *b = *x as u8;
    }
    let mut track = [0u8; TRACK_INFO_SIZE];
    for (b, x) in track.iter_mut().zip(&r) {
        *b = *x as u8;
    }
    let counts = std::array::from_fn(|i| l[TRANSPORT_SIZE + i] as u32);
    Report {
        transport: Transport::decode(&bytes),
        counts,
        track,
    }
}

fn recorder(r: Recorder) -> anyhow::Result<pact_host::PactInstance> {
    let wasm = recorder_wasm(&recorder_manifest(), r);
    let engine = PactEngine::new(HostConfig::default())?;
    engine
        .compile(&wasm)?
        .instantiate(48_000.0, 512, None, None)
}

/// A host refuses a core whose ABI version it doesn't implement before
/// calling anything else, and names both versions.
#[test]
fn a_core_of_another_abi_version_is_refused_before_any_other_call() {
    for version in [0, ABI_VERSION + 1] {
        let error = recorder(Recorder {
            version,
            describe_traps: true,
            ..Recorder::default()
        })
        .err()
        .expect("refused");
        let message = format!("{error:#}");
        assert!(
            message.contains(&format!("version {version}"))
                && message.contains(&ABI_VERSION.to_string()),
            "{message}"
        );
        assert!(!message.contains("trap"), "{message}");
    }
}

/// Every block, `pact_set_transport` receives the 128-byte record in the
/// documented little-endian layout, valid through `pact_process`, with the
/// flags saying which values the host gives.
#[test]
fn the_transport_record_reaches_the_core_before_every_block() {
    let mut inst = recorder(Recorder::default()).unwrap();
    let full = Transport {
        flags: transport_flags::ALL & !transport_flags::IS_OFFLINE,
        time_sig_num: 7,
        time_sig_den: 8,
        bar_number: -1,
        sample_pos: -480,
        tempo: 97.5,
        ppq_pos: -0.5,
        bar_start_ppq: -3.5,
        seconds: -0.01,
        tempo_start_sample: -960,
        tempo_start_ppq: -1.0,
        loop_start_sample: 48_000,
        loop_end_sample: 96_000,
        loop_start_ppq: 2.0,
        loop_end_ppq: 4.0,
        loop_start_seconds: 1.0,
        loop_end_seconds: 2.0,
    };
    let first = record(&mut inst, &full);
    assert_eq!(first.transport, full);
    // The transport pointer remains valid until the next transport call.
    let mut bytes = [0u8; TRANSPORT_SIZE];
    full.encode(&mut bytes);
    let offset = 0x3000;
    inst.set_state(&serde_json::json!({"table":"a".repeat(100_000)}))
        .unwrap();
    assert_eq!(
        &inst.snapshot_memory()[offset..offset + bytes.len()],
        &bytes
    );
    assert_eq!(first.counts[0] as usize, TRANSPORT_SIZE);
    assert_eq!(first.counts[1], 1, "one call per block");
    // A host that gives nothing sends zeros.
    let empty = record(&mut inst, &Transport::default());
    assert_eq!(empty.transport, Transport::default());
    assert_eq!(empty.counts[1], 2);
}

/// `pact_set_render_mode` comes once before the first block and again only
/// when the mode changes, and `IS_OFFLINE` follows it in every record. A
/// core's error comes back to the host.
#[test]
fn the_render_mode_comes_before_the_first_block_and_on_change() {
    let mut inst = recorder(Recorder::default()).unwrap();
    inst.set_render_mode(RENDER_OFFLINE).unwrap();
    let block = record(&mut inst, &Transport::default());
    assert_eq!((block.counts[2], block.counts[3]), (RENDER_OFFLINE, 1));
    assert!(block.transport.has(transport_flags::IS_OFFLINE));
    let block = record(&mut inst, &Transport::default());
    assert_eq!(block.counts[3], 1, "no call without a change");
    inst.set_render_mode(RENDER_REALTIME).unwrap();
    let block = record(&mut inst, &Transport::default());
    assert_eq!((block.counts[2], block.counts[3]), (RENDER_REALTIME, 2));
    assert!(!block.transport.has(transport_flags::IS_OFFLINE));
    // A mode the ABI doesn't define never reaches the core, and a core's
    // error status is the host's error.
    assert!(inst.set_render_mode(2).is_err());
    let mut failing = recorder(Recorder {
        render_mode: Some(ERR_INTERNAL),
        ..Recorder::default()
    })
    .unwrap();
    assert!(failing.set_render_mode(RENDER_OFFLINE).is_err());
}

/// `pact_set_track_info` receives the 280-byte track record when the host
/// opens the core and on each change, the name cut at a character within
/// 256 bytes. The core copies it during the call.
#[test]
fn the_track_record_reaches_the_core_on_open_and_on_change() {
    let mut inst = recorder(Recorder::default()).unwrap();
    let verb = TrackInfo {
        kind: TrackKind::Return,
        location: TrackLocation::PreFader,
        name: Some("Verb".into()),
        color: Some([0x33, 0x66, 0x99, 255]),
        channels: Some(2),
    };
    inst.set_track_info(&verb).unwrap();
    inst.set_state(&serde_json::json!({"table":"a".repeat(100_000)}))
        .unwrap();
    let block = record(&mut inst, &Transport::default());
    assert_eq!(TrackInfo::decode(&block.track), Some(verb.clone()));
    assert_eq!(block.counts[4], 1);
    // A 300-byte name with a two-byte character across byte 256.
    let long = TrackInfo {
        name: Some(format!("{}\u{e9}{}", "a".repeat(255), "b".repeat(43))),
        ..verb
    };
    inst.set_track_info(&long).unwrap();
    let block = record(&mut inst, &Transport::default());
    let back = TrackInfo::decode(&block.track).unwrap();
    assert_eq!(back.name.unwrap(), "a".repeat(255));
    assert!(block.track[24 + 255..].iter().all(|&b| b == 0));
    assert_eq!(block.counts[4], 2);
}

/// A core without the host-information exports still loads and plays,
/// and the host skips their calls.
#[test]
fn a_core_without_host_information_exports_still_plays() {
    let mut inst = recorder(Recorder {
        transport: false,
        render_mode: None,
        track_info: false,
        ..Recorder::default()
    })
    .unwrap();
    inst.set_render_mode(RENDER_OFFLINE).unwrap();
    inst.set_track_info(&TrackInfo::default()).unwrap();
    let block = record(&mut inst, &Transport::default());
    assert_eq!(block.counts[..5], [0; 5]);
}

/// A core whose optional export has another signature, such as an old
/// scalar `pact_set_transport`, is refused rather than skipped.
#[test]
fn a_wrong_signature_for_an_optional_export_is_refused() {
    let error = recorder(Recorder {
        scalar: true,
        ..Recorder::default()
    })
    .err()
    .expect("refused");
    let message = format!("{error:#}");
    assert!(
        message.contains("pact_set_transport") && message.contains("wrong signature"),
        "{message}"
    );
}

/// For a core with its own allocator, the host reserves the transport and
/// track buffers once, at instantiation, however many blocks play.
#[test]
fn a_host_never_allocates_per_block() {
    let mut inst = recorder(Recorder {
        guest_alloc: true,
        ..Recorder::default()
    })
    .unwrap();
    inst.set_track_info(&TrackInfo::default()).unwrap();
    let first = record(&mut inst, &Transport::default());
    for _ in 0..8 {
        record(&mut inst, &Transport::default());
    }
    let later = record(&mut inst, &Transport::default());
    assert!(first.counts[5] > 0);
    assert_eq!(later.counts[5], first.counts[5]);
}

#[test]
fn event_count_and_bytes_follow_writable_ids_even_after_a_full_block() -> anyhow::Result<()> {
    use pact_spec::{Event, EVENT_SIZE};
    let mut manifest: Manifest = serde_json::from_slice(&recorder_manifest())?;
    manifest.params = serde_json::from_value(serde_json::json!([
        {"id":20,"key":"meter","name":"Meter","min":0.0,"max":1.0,"default":0.0,"readonly":true},
        {"id":799,"key":"level","name":"Level","min":0.0,"max":1.0,"default":0.0}
    ]))?;
    let wasm = recorder_wasm(&serde_json::to_vec(&manifest)?, Recorder::default());
    let engine = PactEngine::new(HostConfig::default())?;
    let mut inst = engine
        .compile(&wasm)?
        .instantiate(48000., 512, None, None)?;
    let mut check = |events: &[Event], expected: &[Event]| -> anyhow::Result<()> {
        let (mut l, mut r) = ([0.; 512], [0.; 512]);
        inst.process(
            &[&[0.; 512], &[0.; 512]],
            &mut [&mut l, &mut r],
            512,
            events,
            &Transport::default(),
        )?;
        assert_eq!(l[150], expected.len() as f32);
        for (bytes, event) in r.as_chunks::<EVENT_SIZE>().0.iter().zip(expected) {
            let mut packed = [0; EVENT_SIZE];
            event.encode(&mut packed);
            assert_eq!(*bytes, packed.map(f32::from));
        }
        Ok(())
    };
    let change = |id| Event::ParamChange {
        frame: 8,
        id,
        value: 0.5,
    };
    let note = Event::NoteOn {
        frame: 0,
        channel: 1,
        key: 51,
        note_id: 3,
        velocity: 0.25,
    };
    let cc = Event::MidiCc {
        frame: 8,
        channel: 0,
        cc: 10,
        value: 0.5,
    };
    let bend = Event::PitchBend {
        frame: 511,
        channel: 0,
        value: 0.3,
    };
    check(
        &[note, change(20), cc, change(799), change(1), bend],
        &[note, cc, change(799), bend],
    )?;
    check(&[change(20), change(1)], &[])
}
