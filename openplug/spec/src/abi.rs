//! Flat `wasm32` C-ABI v1 constants and limits for OpenPlug DSP modules.
//!
//! Any language targeting `wasm32-unknown-unknown` (the embedded `openplug-lang`
//! compiler, Rust, C, C++, Zig, or Faust) can emit a compliant `.wasm` binary.

/// Current OpenPlug binary ABI version returned by `op_abi_version`.
pub const ABI_VERSION: u32 = 1;

/// Default maximum linear memory per plugin instance (16 MiB).
pub const DEFAULT_MAX_MEMORY_BYTES: usize = 16 * 1024 * 1024;
/// Maximum allowed `.wasm` module size (16 MiB).
pub const MAX_WASM_BYTES: usize = 16 * 1024 * 1024;
/// Maximum UTF-8 JSON manifest size (1 MiB).
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
/// Maximum UTF-8 JSON state payload size (4 MiB).
pub const MAX_STATE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum UTF-8 JSON tool request/response size (1 MiB).
pub const MAX_TOOL_BYTES: usize = 1024 * 1024;
/// Maximum formatted parameter string size in bytes.
pub const MAX_FORMAT_BYTES: usize = 256;
/// Maximum telemetry floats per readout call.
pub const MAX_TELEMETRY_FLOATS: usize = 4096;
/// Maximum frames per `op_process` block.
pub const MAX_BLOCK_FRAMES: u32 = 4096;
/// Maximum audio channels per direction (in or out).
pub const MAX_CHANNELS: u32 = 64;
/// Maximum packed events per `op_process` call.
pub const MAX_EVENTS_PER_BLOCK: usize = 4096;

/// Negative return codes from OpenPlug ABI functions.
pub const ERR_INVALID_ARG: i32 = -1;
pub const ERR_NOT_FOUND: i32 = -2;
pub const ERR_BUFFER_TOO_SMALL: i32 = -3;
pub const ERR_INTERNAL: i32 = -4;
pub const ERR_UNSUPPORTED: i32 = -5;

/// Required and optional Wasm export symbol names.
pub mod exports {
    pub const MEMORY: &str = "memory";
    pub const ABI_VERSION: &str = "op_abi_version";
    /// Returns the byte offset where host-owned I/O arena may begin (zero-allocator modules).
    pub const IO_BASE: &str = "op_io_base";
    /// Optional bump/heap allocator for modules that manage their own linear-memory heap.
    pub const ALLOC: &str = "op_alloc";
    pub const DESCRIBE: &str = "op_describe";
    pub const INIT: &str = "op_init";
    pub const RESET: &str = "op_reset";
    pub const PROCESS: &str = "op_process";
    pub const SET_PARAM: &str = "op_set_param";
    pub const GET_PARAM: &str = "op_get_param";

    // Optional exports:
    pub const FORMAT_PARAM: &str = "op_format_param";
    pub const PARSE_PARAM: &str = "op_parse_param";
    pub const GET_STATE: &str = "op_get_state";
    pub const SET_STATE: &str = "op_set_state";
    pub const READ_TELEMETRY: &str = "op_read_telemetry";
    pub const INVOKE_TOOL: &str = "op_invoke_tool";
    pub const SET_TRANSPORT: &str = "op_set_transport";
}

/// Optional deterministic pure-math host import module (`"openplug_math"`).
/// No filesystem, network, clock, or WASI imports are permitted by the spec.
pub mod math_imports {
    pub const MODULE: &str = "openplug_math";

    pub const SIN_F32: &str = "sin_f32";
    pub const COS_F32: &str = "cos_f32";
    pub const TAN_F32: &str = "tan_f32";
    pub const TANH_F32: &str = "tanh_f32";
    pub const EXP_F32: &str = "exp_f32";
    pub const EXP2_F32: &str = "exp2_f32";
    pub const LN_F32: &str = "ln_f32";
    pub const LOG2_F32: &str = "log2_f32";
    pub const POW_F32: &str = "pow_f32";

    pub const SIN_F64: &str = "sin_f64";
    pub const COS_F64: &str = "cos_f64";
    pub const TAN_F64: &str = "tan_f64";
    pub const TANH_F64: &str = "tanh_f64";
    pub const EXP_F64: &str = "exp_f64";
    pub const LN_F64: &str = "ln_f64";
    pub const POW_F64: &str = "pow_f64";
}
