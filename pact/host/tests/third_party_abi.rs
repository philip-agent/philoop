//! Third-party PACT ABI v1 conformance test (no `pact-lang` dependency).
//!
//! Emits a standalone `wasm32` module matching the C/Rust ABI reference in
//! `pact/SPEC.md` and verifies:
//! - Custom `pact_format_param` display formatting
//! - Host transport sync via `pact_set_transport`
//! - Non-redistributable commercial bundle metadata (`redistributable: false`)
//!   and `CoreRef` project reference generation with optional `frozen_stem`.
use pact_host::{HostConfig, PactEngine};
use pact_spec::{
    abi::{exports, ABI_VERSION, ERR_BUFFER_TOO_SMALL, ERR_NOT_FOUND},
    BusSpec, Capabilities, Manifest, ParamCurve, ParamKind, ParamSpec, PluginBundle,
    PluginCategory, Transport,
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
    // 8: (u32, i64, f64, f64, f64, u32, u32) -> () (pact_set_transport)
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
    );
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

    // 9: pact_set_transport(playing, sample_pos, tempo, ppq_pos, bar_start_ppq, num, den)
    let mut f = Function::new([]);
    f.instruction(&Instruction::LocalGet(2));
    f.instruction(&Instruction::GlobalSet(1));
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
        playing: true,
        sample_pos: 0,
        tempo: 240.0,
        ppq_pos: 4.0,
        bar_start_ppq: 0.0,
        time_sig_num: 4,
        time_sig_den: 4,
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
