//! Flat `wasm32` C-ABI v1 constants and limits for PACT (Portable Audio Core
//! Technology) headless DSP modules.
//!
//! Any language targeting `wasm32-unknown-unknown` (the embedded `pact-lang`
//! compiler, Rust, C, C++, Zig, or Faust) can emit a compliant `.wasm` binary.

/// Current PACT binary ABI version returned by `pact_abi_version`.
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
/// Maximum telemetry floats per readout call, matching OAC.
pub use oac_spec::MAX_TELEMETRY_FLOATS;
/// Maximum frames per `pact_process` block.
pub const MAX_BLOCK_FRAMES: u32 = 4096;
/// Maximum audio channels per direction (in or out), matching OAC.
pub use oac_spec::MAX_CHANNELS;
/// Maximum packed events per `pact_process` call.
pub const MAX_EVENTS_PER_BLOCK: usize = 4096;
/// Bytes of the transport record `pact_set_transport` receives.
pub const TRANSPORT_SIZE: usize = 128;
/// Bytes of the track record `pact_set_track_info` receives.
pub const TRACK_INFO_SIZE: usize = 280;
/// Longest track name in bytes, UTF-8.
pub const MAX_TRACK_NAME_BYTES: usize = 256;

/// `pact_set_render_mode` values: the output is heard as it is produced,
/// within a real-time deadline.
pub const RENDER_REALTIME: u32 = 0;
/// The output is rendered for a file or a bounce, at any speed.
pub const RENDER_OFFLINE: u32 = 1;

/// Negative return codes from PACT ABI functions.
pub const ERR_INVALID_ARG: i32 = -1;
pub const ERR_NOT_FOUND: i32 = -2;
pub const ERR_BUFFER_TOO_SMALL: i32 = -3;
pub const ERR_INTERNAL: i32 = -4;
pub const ERR_UNSUPPORTED: i32 = -5;

/// Required and optional Wasm export symbol names.
pub mod exports {
    pub const MEMORY: &str = "memory";
    pub const ABI_VERSION: &str = "pact_abi_version";
    /// Returns the byte offset where host-owned I/O arena may begin (zero-allocator modules).
    pub const IO_BASE: &str = "pact_io_base";
    /// Optional bump/heap allocator for modules that manage their own linear-memory heap.
    pub const ALLOC: &str = "pact_alloc";
    pub const DESCRIBE: &str = "pact_describe";
    pub const INIT: &str = "pact_init";
    pub const RESET: &str = "pact_reset";
    pub const PROCESS: &str = "pact_process";
    pub const SET_PARAM: &str = "pact_set_param";
    pub const GET_PARAM: &str = "pact_get_param";

    // Optional exports:
    pub const FORMAT_PARAM: &str = "pact_format_param";
    pub const PARSE_PARAM: &str = "pact_parse_param";
    pub const GET_STATE: &str = "pact_get_state";
    pub const SET_STATE: &str = "pact_set_state";
    pub const READ_TELEMETRY: &str = "pact_read_telemetry";
    pub const INVOKE_TOOL: &str = "pact_invoke_tool";
    /// `(info_ptr: u32, info_len: u32) -> ()`: the transport record for the
    /// next block.
    pub const SET_TRANSPORT: &str = "pact_set_transport";
    /// `(mode: u32) -> i32`: realtime or offline rendering.
    pub const SET_RENDER_MODE: &str = "pact_set_render_mode";
    /// `(info_ptr: u32, info_len: u32) -> ()`: the track the core is on.
    pub const SET_TRACK_INFO: &str = "pact_set_track_info";
}

/// Optional deterministic pure-math host import module (`"pact_math"`).
/// No filesystem, network, clock, or WASI imports are permitted by the spec.
pub mod math_imports {
    pub const MODULE: &str = "pact_math";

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
