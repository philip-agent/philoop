# Portable Audio Core Technology (PACT) v1 Specification

**Status:** Draft v1 (implemented in `pact-spec`, `pact-host`, `pact-lang`)  
**Scope:** Sandboxed, deterministic, cross-platform headless WebAssembly (`wasm32`) binary audio plugin format, positioned as a sibling to VST3, CLAP, and AU, natively implementing **OAC (Open Audio Control) v1**.

---

## 1. Design Goals

1. **Vibe-Code & Sandbox Safe:** Every DSP core runs inside a strict `wasm32` Cranelift JIT sandbox. Out-of-bounds memory access, integer divide-by-zero, infinite loops (epoch watchdog), memory bombs (`ResourceLimiter`), and `NaN`/denormal outputs are trapped or sanitized without ever crashing the host DAW or glitching the OS audio thread.
2. **Zero External Compiler Required (`pact-lang`):** Hosts can embed the pure-Rust `pact-lang` compiler to compile PACT DSP source directly into a `<10 KB` `.wasm` binary in `<1 ms` with structured JSON diagnostics (`line`, `col`, `message`, `suggestion`). External developers can also compile to PACT ABI v1 from Rust, C, C++, Zig, or Faust.
3. **Optional Project Portability (`redistributable` & `CoreRef`):**
   - When `redistributable: true` (default for custom, open, vibe-coded, and promo cores), the self-contained `.pact` bundle embeds directly inside a DAW project (e.g., `Plugins/<slug>.pact` inside `.phlp`) and plays bit-identically on Windows, macOS, and Linux with zero installation.
   - When `redistributable: false` (commercial/licensed indie cores installed locally), hosts store a lightweight `CoreRef` (`id`, `version`, `wasm_sha256`, optional `frozen_stem`) instead of copying the binary into shared projects.
4. **Deterministic & Bit-Identical:** Live playback, offline rendering, and cross-OS project reloads produce bit-identical stereo float output (`NaN` canonicalization + deterministic `"pact_math"` `libm` imports + zero wall-clock/WASI nondeterminism).
5. **Mandatory Modular Style (`theme`) & Optional Monolithic Faceplate (`FaceplateSpec`):** DSP cores remain pure sandboxed `.wasm` with zero OS GUI syscalls. Every PACT v1 bundle **MUST** include a validated modular OAC Layer 3 `theme` (`ThemeSpec` — palette, gradient stops, and modular knob/control skins) so any OAC-compatible DAW renders dynamic Agent Views (`ViewSpec`) in the plugin's visual identity. Bundles may also optionally carry a bespoke monolithic `ui` (`FaceplateSpec`) loaded deterministically by the host; when `ui` is supplied, `theme` can be derived automatically from it via `FaceplateSpec::to_oac_theme`. Headless cores without `ui` fall back cleanly to the host's Stock UI, while **OAC** remains strictly the AI-agent control & dynamic micro-UI layer.

---

## 2. Sandbox & Permitted Host Imports

A valid PACT v1 `.wasm` module:
- **MUST NOT** import WASI (`wasi_snapshot_preview1`, etc.), filesystem, sockets, threads, or clocks.
- **MAY ONLY** import deterministic pure-math functions from the `"pact_math"` module:
  - `f32`: `sin_f32`, `cos_f32`, `tan_f32`, `tanh_f32`, `exp_f32`, `exp2_f32`, `ln_f32`, `log2_f32`, `pow_f32`
  - `f64`: `sin_f64`, `cos_f64`, `tan_f64`, `tanh_f64`, `exp_f64`, `ln_f64`, `pow_f64`
- **MUST** export linear memory named `"memory"`.
- **Limits:** `MAX_WASM_BYTES = 16 MiB`, `DEFAULT_MAX_MEMORY_BYTES = 16 MiB`, `MAX_BLOCK_FRAMES = 4096`, `MAX_EVENTS_PER_BLOCK = 4096`, `MAX_CHANNELS = 64`.

---

## 3. Binary C-ABI v1 Exports

### Required Exports

| Symbol | Signature (`wasm32`) | Semantics |
| --- | --- | --- |
| `memory` | exported linear memory | Shared audio/event/JSON buffer memory. |
| `pact_abi_version` | `() -> u32` | MUST return `1`. |
| `pact_io_base` | `() -> u32` | Byte offset where host-owned I/O arena starts (8-byte aligned). |
| `pact_describe` | `(out_ptr: u32, out_cap: u32) -> i32` | If `out_cap < len`, return required byte length `len` without writing; otherwise write UTF-8 OAC `Manifest` JSON into `out_ptr` and return `len`. |
| `pact_init` | `(sample_rate: f64, max_block_frames: u32, in_channels: u32, out_channels: u32) -> i32` | Initialize DSP state for `sample_rate`, `max_block_frames`, and active channel counts. Return `0` on success. |
| `pact_reset` | `() -> ()` | Clear filter/delay/voice state for seek/restart determinism. |
| `pact_process` | `(in_ptr: u32, out_ptr: u32, frames: u32, ev_ptr: u32, ev_count: u32) -> i32` | Process planar non-interleaved `f32` buffers (`ch * frames * 4` bytes) and `ev_count` packed 24-byte events. Return `0` on success. |
| `pact_set_param` | `(id: u32, value: f64) -> ()` | Set parameter `id` to plain `value` immediately. |
| `pact_get_param` | `(id: u32) -> f64` | Read current plain value of parameter `id`. |

### Optional Exports

| Symbol | Signature (`wasm32`) | Semantics |
| --- | --- | --- |
| `pact_alloc` | `(bytes: u32) -> u32` | Optional allocator for modules managing a heap instead of static `pact_io_base`. |
| `pact_format_param` | `(id: u32, value: f64, out_ptr: u32, out_cap: u32) -> i32` | Custom human-readable parameter display string (<= 256 bytes). |
| `pact_parse_param` | `(id: u32, in_ptr: u32, in_len: u32, out_val_ptr: u32) -> i32` | Parse user text into plain `f64` written at `out_val_ptr`. |
| `pact_get_state` | `(out_ptr: u32, out_cap: u32) -> i32` | Serialize full structured JSON state (`<= 4 MiB`); if `out_cap < len`, return `len`. |
| `pact_set_state` | `(in_ptr: u32, in_len: u32) -> i32` | Restore full structured JSON state atomically. |
| `pact_read_telemetry` | `(id: u32, out_ptr: u32, max_floats: u32) -> i32` | Copy up to `max_floats` `f32` telemetry values into `out_ptr`; return float count. |
| `pact_invoke_tool` | `(name_ptr: u32, name_len: u32, args_ptr: u32, args_len: u32, out_ptr: u32, out_cap: u32) -> i32` | Execute semantic OAC tool with UTF-8 JSON args; write UTF-8 JSON reply to `out_ptr`. |
| `pact_set_transport` | `(playing: u32, sample_pos: i64, tempo: f64, ppq_pos: f64, bar_start_ppq: f64, time_sig_num: u32, time_sig_den: u32) -> ()` | Receive host transport, sample position, tempo, PPQ, and time signature before `pact_process`. |

### Error Codes
- `0`: OK
- `-1`: `ERR_INVALID_ARG`
- `-2`: `ERR_NOT_FOUND`
- `-3`: `ERR_BUFFER_TOO_SMALL`
- `-4`: `ERR_INTERNAL`
- `-5`: `ERR_UNSUPPORTED`

---

## 4. Packed 24-Byte Binary Event Wire Format

Events passed to `pact_process` are tightly packed, little-endian 24-byte records sorted by `frame`:

| Byte Offset | Type | Field |
| --- | --- | --- |
| `0..4` | `u32` | `frame` (sample offset within current block, `0..frames`) |
| `4` | `u8` | `tag`: `1` = NoteOn, `2` = NoteOff, `3` = NoteChoke, `4` = ParamChange, `5` = MidiCc, `6` = PitchBend, `7` = NoteExpression |
| `5` | `u8` | `channel` (MIDI channel `0..15`, or `0` for `ParamChange`) |
| `6` | `u8` | `a` (`key` `0..127` for notes, `cc` for `MidiCc`, expression ID for `NoteExpression`) |
| `7` | `u8` | `b` (reserved, `0`) |
| `8..12` | `u32` / `i32` | `id` (`note_id: i32` for notes/expression, `param_id: u32` for `ParamChange`) |
| `12..16` | `u32` | padding (`0`) |
| `16..24` | `f64` | `value` (`velocity` `0..1`, plain param value, CC `0..1`, pitch bend `-1..1`, or expression value) |

---

## 5. Portable Bundle Format (`.pact`, `pact.bundle/1`)

```json
{
  "format": "pact.bundle/1",
  "manifest": { "...OAC v1 Manifest..." },
  "wasm_sha256": "<64-char lowercase hex SHA-256 of decoded wasm bytes>",
  "wasm_b64": "<standard base64-encoded .wasm binary>",
  "redistributable": true,
  "source_language": "pact",
  "source": "plugin \"Acid Sub\" { ... }",
  "theme": {
    "id": "org.pact.acid-sub.theme",
    "name": "Acid Sub",
    "palette": { "background": "#191e2a", "background_top": "#0f1219", "panel": "#1d2331", "border": "#30394d", "accent": "#ff6b2b", "accent_secondary": "#ffc145", "text": "#eef2f8", "muted": "#8a95aa", "warn": "#e25d5d", "meter_low": "#4ec26b", "meter_mid": "#ffc145", "meter_high": "#e25050", "glow": true },
    "default_control": { "cap": "hardware", "sweep_degrees": 270, "arc_width": 3.0, "tick_marks": true, "corner_radius": 8.0 }
  },
  "default_state": { "params": { "filter/cutoff": 2400.0 } },
  "ui": {
    "width": 540,
    "style": { "bg_top": "#0f1219", "bg_bottom": "#191e2a", "accent": "#ff6b2b", "glow": true },
    "header": { "title": "ACID SUB", "subtitle": "SUB-BASS ENGINE", "meter": "peak" },
    "body": { "type": "column", "gap": 10, "children": [ "..." ] }
  },
  "assets": {
    "ir/hall": { "mime": "audio/wav", "sha256": "...", "data_b64": "..." }
  }
}
```

When `redistributable == false`, hosts reference the locally installed plugin in project files using `CoreRef`:

```json
{
  "id": "com.vendor.commercial-synth",
  "version": "2.1.0",
  "wasm_sha256": "<sha256>",
  "frozen_stem": "Stems/lead-frozen.wav"
}
```

---

## 6. Embedded `pact-lang` DSP Language Reference

`pact-lang` compiles directly to PACT ABI v1 `.wasm` in pure Rust with zero external toolchains.

```text
plugin "Warm Sub" {
    id: "org.pact.examples.warm-sub",
    kind: instrument,   // instrument | effect | utility
    voices: 8,          // auto polyphonic allocator + oldest-releasing voice stealing
    tail: 4800,
}

param cutoff: hz = 900.0 (40.0..18000.0, log, group: "Filter")
param drive:  db = 2.0   (0.0..24.0, group: "Tone")
telemetry peak: meter[2] ("Peak")

voice {
    let phase: f32 = 0.0;
    let env: Adsr;
    let filt: Svf;

    fn render(note: Note) -> (f32, f32) {
        let dt = note.hz * inv_sample_rate;
        phase = wrap(phase + dt);
        let osc = saw_blep(phase, dt);
        let g = env.tick(note.gate, 3.0, 25.0, 0.8, 80.0);
        let y = filt.lowpass(tanh(osc * db_to_lin(drive)), cutoff, 0.25) * g * note.velocity * 0.4;
        (y, y)
    }
}

fn process(l: f32, r: f32) -> (f32, f32) {
    emit(peak, l, r);
    (l, r)
}

tool "brighten" ("Open filter and boost drive") {
    cutoff = clamp(cutoff * arg("multiplier", 2.0), 40.0, 18000.0);
    drive = clamp(drive + arg("drive_db", 6.0), 0.0, 24.0);
}
```

### Built-In DSP Standard Library
- **Oscillators & Math:** `saw_blep(phase, dt)`, `square_blep(phase, dt, pw)`, `tri(phase)`, `sine(phase)`, `noise()`, `wrap(x)`, `clamp(x, lo, hi)`, `lerp(a, b, t)`, `db_to_lin(db)`, `lin_to_db(x)`, `midi_to_hz(note)`, `sin`, `cos`, `tan`, `tanh`, `exp`, `exp2`, `ln`, `log2`, `pow`, `sqrt`, `abs`, `min`, `max`, `floor`, `ceil`, `sample_rate`, `inv_sample_rate`.
- **Stateful Units:** `Svf` (`lowpass`, `highpass`, `bandpass`, `notch`), `Biquad` (`lowpass`, `highpass`, `bandpass`, `peak`, `lowshelf`, `highshelf`), `OnePole` (`lowpass`, `highpass`), `Adsr` (`tick(gate, a_ms, d_ms, sustain, r_ms)`), `Smooth` (`tick(target, ms)`), `EnvFollower` (`tick(x, a_ms, r_ms)`), `Delay(N)` (`write`, `read(samples)`), `Allpass(N)` (`tick(x, samples, coeff)`), and bounds-clamped fixed arrays `[f32; N]`.

---

## 7. Targeting PACT ABI v1 from Rust or C (Without `pact-lang`)

External developers can compile any `no_std` Rust (`--target wasm32-unknown-unknown`) or C (`clang --target=wasm32 -nostdlib -Wl,--no-entry`) crate directly to PACT ABI v1:

```c
// Minimal standalone C PACT v1 stereo gain effect:
// clang --target=wasm32 -O3 -nostdlib -Wl,--no-entry -Wl,--export-dynamic gain.c -o gain.wasm
#include <stdint.h>

extern unsigned char __heap_base;
static double g_gain = 1.0;

static const char MANIFEST[] =
    "{\"id\":\"com.example.c-gain\",\"name\":\"C Gain\",\"version\":\"1.0.0\","
    "\"category\":\"effect\",\"audio_inputs\":[{\"name\":\"In\",\"channels\":2,\"main\":true}],"
    "\"audio_outputs\":[{\"name\":\"Out\",\"channels\":2,\"main\":true}],"
    "\"params\":[{\"id\":0,\"key\":\"gain\",\"name\":\"Gain\",\"min\":0.0,\"max\":2.0,\"default\":1.0}]}";

__attribute__((export_name("pact_abi_version"))) uint32_t pact_abi_version(void) { return 1; }
__attribute__((export_name("pact_io_base"))) uint32_t pact_io_base(void) {
    uintptr_t p = (uintptr_t)&__heap_base;
    return (uint32_t)((p + 7u) & ~7u);
}
__attribute__((export_name("pact_describe"))) int32_t pact_describe(uint8_t* out, uint32_t cap) {
    uint32_t len = sizeof(MANIFEST) - 1;
    if (cap < len) return (int32_t)len;
    for (uint32_t i = 0; i < len; ++i) out[i] = (uint8_t)MANIFEST[i];
    return (int32_t)len;
}
__attribute__((export_name("pact_init")))
int32_t pact_init(double sr, uint32_t max_frames, uint32_t in_ch, uint32_t out_ch) {
    (void)sr; (void)max_frames; (void)in_ch; (void)out_ch; return 0;
}
__attribute__((export_name("pact_reset"))) void pact_reset(void) {}
__attribute__((export_name("pact_set_param"))) void pact_set_param(uint32_t id, double val) {
    if (id == 0) g_gain = val < 0.0 ? 0.0 : (val > 2.0 ? 2.0 : val);
}
__attribute__((export_name("pact_get_param"))) double pact_get_param(uint32_t id) {
    return id == 0 ? g_gain : 0.0;
}
__attribute__((export_name("pact_process")))
int32_t pact_process(const float* in_buf, float* out_buf, uint32_t frames,
                     const uint8_t* ev_ptr, uint32_t ev_count) {
    (void)ev_ptr; (void)ev_count;
    float g = (float)g_gain;
    for (uint32_t i = 0; i < frames * 2; ++i) out_buf[i] = in_buf[i] * g;
    return 0;
}
```

Wrap the resulting `.wasm` with `pact_spec::PluginBundle::from_wasm(manifest, &wasm)` (setting `redistributable: true` for portable bundling or `false` for locally installed commercial distribution) and any PACT-compatible DAW loads it natively.
