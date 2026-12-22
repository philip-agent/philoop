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
4. **Deterministic & Bit-Identical:** For the same inputs, host information and parameters, a core produces bit-identical output in live playback, offline rendering and on every OS, whatever block sizes the host chooses. This rests on `NaN` canonicalization, the deterministic `"pact_math"` imports, no wall clock or WASI, and the per-frame position rule of §4.4. A core that changes its DSP between the realtime and offline render modes (§4.5) gives up identity between those modes by design, so a host that compares a performance with a render renders it in the same mode.
5. **Mandatory Modular Style (`theme`) & Optional Monolithic Faceplate (`FaceplateSpec`):** DSP cores remain pure sandboxed `.wasm` with zero OS GUI syscalls. Every PACT v1 bundle **MUST** include a validated modular OAC Layer 3 `theme` (`ThemeSpec` — palette, gradient stops, recessed screen tone, glow, and modular knob/control skins). That single `theme` is the sole styling source of truth for **both** the plugin's optional monolithic `ui` (`FaceplateSpec`) and any dynamic OAC Agent View (`ViewSpec`) rendered by an OAC-compatible DAW. Headless cores without `ui` fall back cleanly to the host's Stock UI, while **OAC** remains strictly the AI-agent control & dynamic micro-UI layer.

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
| `pact_io_base` | `() -> u32` | Byte offset where host-owned I/O arena starts (8-byte aligned). A core that exports `pact_alloc` need not export it. |
| `pact_describe` | `(out_ptr: u32, out_cap: u32) -> i32` | If `out_cap < len`, return required byte length `len` without writing; otherwise write UTF-8 OAC `Manifest` JSON into `out_ptr` and return `len`. |
| `pact_init` | `(sample_rate: f64, max_block_frames: u32, in_channels: u32, out_channels: u32) -> i32` | Initialize DSP state for `sample_rate`, `max_block_frames`, and active channel counts. Return `0` on success. |
| `pact_reset` | `() -> ()` | Clear filter/delay/voice state for seek/restart determinism. |
| `pact_process` | `(in_ptr: u32, out_ptr: u32, frames: u32, ev_ptr: u32, ev_count: u32) -> i32` | Process planar non-interleaved `f32` buffers (`ch * frames * 4` bytes) and `ev_count` packed 24-byte events (§5). Return `0` on success. |
| `pact_set_param` | `(id: u32, value: f64) -> ()` | Set parameter `id` to plain `value` immediately. |
| `pact_get_param` | `(id: u32) -> f64` | Read current plain value of parameter `id`. |

### Optional Exports

| Symbol | Signature (`wasm32`) | Semantics |
| --- | --- | --- |
| `pact_alloc` | `(bytes: u32) -> u32` | Optional allocator for modules managing a heap instead of static `pact_io_base`. The host calls it while it instantiates the core and when a control buffer must grow, never per block. |
| `pact_format_param` | `(id: u32, value: f64, out_ptr: u32, out_cap: u32) -> i32` | Custom human-readable parameter display string (<= 256 bytes). |
| `pact_parse_param` | `(id: u32, in_ptr: u32, in_len: u32, out_val_ptr: u32) -> i32` | Parse user text into plain `f64` written at `out_val_ptr`. |
| `pact_get_state` | `(out_ptr: u32, out_cap: u32) -> i32` | Serialize full structured JSON state (`<= 4 MiB`); if `out_cap < len`, return `len`. |
| `pact_set_state` | `(in_ptr: u32, in_len: u32) -> i32` | Restore full structured JSON state atomically. |
| `pact_read_telemetry` | `(id: u32, out_ptr: u32, max_floats: u32) -> i32` | Copy up to `max_floats` `f32` telemetry values into `out_ptr`; return float count. |
| `pact_invoke_tool` | `(name_ptr: u32, name_len: u32, args_ptr: u32, args_len: u32, out_ptr: u32, out_cap: u32) -> i32` | Execute semantic OAC tool with UTF-8 JSON args; write UTF-8 JSON reply to `out_ptr`. |
| `pact_set_transport` | `(info_ptr: u32, info_len: u32) -> ()` | Receive the host's transport for the next block, a 128-byte record (§4.2). The record stays valid until the next `pact_set_transport`. |
| `pact_set_render_mode` | `(mode: u32) -> i32` | Learn whether the host plays in real time (`0`) or renders offline (`1`) (§4.5). Return `0`, or `ERR_INVALID_ARG` for an unknown mode. |
| `pact_set_track_info` | `(info_ptr: u32, info_len: u32) -> ()` | Learn about the track the core is on, a 280-byte record (§4.6). The record is valid only during the call. |

A host MUST refuse a core whose optional export has a signature other than the one listed, rather than skip the export.

### ABI Version

`pact_abi_version` names the ABI a core implements. This document defines ABI `1`. A host MUST call `pact_abi_version` before any other export. If the host doesn't implement the version returned, it MUST refuse the core without calling any other export, and SHOULD report both the core's version and its own.

### Error Codes
- `0`: OK
- `-1`: `ERR_INVALID_ARG`
- `-2`: `ERR_NOT_FOUND`
- `-3`: `ERR_BUFFER_TOO_SMALL`
- `-4`: `ERR_INTERNAL`
- `-5`: `ERR_UNSUPPORTED`

---

## 4. Host Information

A host tells a core where it plays: the transport, whether it renders in real time or offline, and the track the core is on. Every value is optional. A host fills in what it knows and says so with flags. A core MUST work when a value is missing.

### 4.1 Call Order and Threads

1. `pact_abi_version`, then `pact_describe` and `pact_init`, as in §3.
2. `pact_set_render_mode`, if exported, before the first `pact_process`.
3. `pact_set_track_info`, if exported and the host knows anything about the track, before the first `pact_process`.
4. For every block: `pact_set_transport`, if exported, then `pact_process`.
5. Whenever the render mode or the track information changes: `pact_set_render_mode` or `pact_set_track_info` again, between two blocks.

A host never calls a core from two threads at once. `pact_reset` keeps the render mode and the track information, so the host need not send them again.

The host places every record in memory it owns: the I/O arena above `pact_io_base`, or a buffer from `pact_alloc` reserved once at instantiation. It never allocates per block.

### 4.2 Transport Record (128 bytes, little-endian)

| Offset | Type | Field | Valid when |
| --- | --- | --- | --- |
| `0` | `u32` | `flags` (below) | always |
| `4` | `u32` | `time_sig_num`: beats per bar, `>= 1` | `HAS_TIME_SIGNATURE` |
| `8` | `u32` | `time_sig_den`: the note value of a beat, `1`, `2`, `4`, `8`, `16` or `32` | `HAS_TIME_SIGNATURE` |
| `12` | `i32` | `bar_number`: the bar containing the block's first frame. The bar starting at quarter note `0` is bar `0`. | `HAS_BAR_POSITION` |
| `16` | `i64` | `sample_pos`: song position in samples at the host sample rate. It can be negative before the song's start and can jump. | always (`0` without a timeline) |
| `24` | `f64` | `tempo` in BPM (quarter notes per minute), positive and finite | `HAS_TEMPO` |
| `32` | `f64` | `ppq_pos`: song position in quarter notes, `0` at the song's start | `HAS_BEATS_TIMELINE` |
| `40` | `f64` | `bar_start_ppq`: start of the bar containing the block's first frame, in quarter notes | `HAS_BAR_POSITION` |
| `48` | `f64` | `seconds`: song position in seconds | `HAS_SECONDS_TIMELINE` |
| `56` | `i64` | `tempo_start_sample`: the sample where the block's tempo took effect, `<= sample_pos` | `HAS_TEMPO` and `HAS_BEATS_TIMELINE` |
| `64` | `f64` | `tempo_start_ppq`: the song position there, in quarter notes | `HAS_TEMPO` and `HAS_BEATS_TIMELINE` |
| `72` | `i64` | `loop_start_sample`: first sample of the loop range | `IS_LOOP_ACTIVE` |
| `80` | `i64` | `loop_end_sample`: first sample after the loop range, greater than the start | `IS_LOOP_ACTIVE` |
| `88` | `f64` | `loop_start_ppq` | `IS_LOOP_ACTIVE` and `HAS_BEATS_TIMELINE` |
| `96` | `f64` | `loop_end_ppq` | `IS_LOOP_ACTIVE` and `HAS_BEATS_TIMELINE` |
| `104` | `f64` | `loop_start_seconds` | `IS_LOOP_ACTIVE` and `HAS_SECONDS_TIMELINE` |
| `112` | `f64` | `loop_end_seconds` | `IS_LOOP_ACTIVE` and `HAS_SECONDS_TIMELINE` |
| `120` | `u32` | reserved, `0` | |
| `124` | `u32` | reserved, `0` | |

| Bit | Flag | Meaning |
| --- | --- | --- |
| `1 << 0` | `HAS_TEMPO` | `tempo` is valid. |
| `1 << 1` | `HAS_BEATS_TIMELINE` | `ppq_pos` is valid. |
| `1 << 2` | `HAS_SECONDS_TIMELINE` | `seconds` is valid. |
| `1 << 3` | `HAS_TIME_SIGNATURE` | `time_sig_num` and `time_sig_den` are valid. |
| `1 << 4` | `HAS_BAR_POSITION` | `bar_start_ppq` and `bar_number` are valid. |
| `1 << 5` | `IS_PLAYING` | The transport runs: the host plays the song or renders it. Clear while it is stopped, even if the core still processes, for example to sound a note the user presses. |
| `1 << 6` | `IS_RECORDING` | The host records during this block. |
| `1 << 7` | `IS_LOOP_ACTIVE` | The transport loops over the loop range. |
| `1 << 8` | `IS_WITHIN_PRE_ROLL` | The block lies in a pre-roll or count-in before the start position. |
| `1 << 9` | `IS_OFFLINE` | The block renders offline. Always the last mode given to `pact_set_render_mode` (§4.5). |

All other bits are `0`, and so is every field whose flag is clear. `info_len` is `128`. A core MUST NOT read past `info_len`.

### 4.3 Blocks and Transport Changes

Every field describes the block's first frame. Within a block the transport only moves forward at the block's tempo. A host MUST end a block, and send a new record, at every frame where anything else happens:
- the tempo or the time signature changes;
- the loop wraps;
- the position jumps;
- playing, recording, looping, pre-roll or the render mode switch on or off.

A host need not end a block at a bar line. A core finds the next bar line from `bar_start_ppq` and the time signature: a bar lasts `time_sig_num * 4 / time_sig_den` quarter notes.

### 4.4 The Position of Every Frame

Frame `f` of a block (`0 <= f < frames`) is at song sample `sample_pos + f`. With `HAS_TEMPO` and `HAS_BEATS_TIMELINE` its position in quarter notes is, in `f64` and in this order:

```text
ppq(f) = tempo_start_ppq + (((sample_pos + f) - tempo_start_sample) as f64) * (tempo / (60.0 * sample_rate))
```

A host MUST set `ppq_pos` to `ppq(0)`. The anchor stays fixed until the tempo changes, so `ppq(f)` is the same however the host splits blocks. A core that needs a per-frame position SHOULD use this formula rather than add up block increments, which round differently for different block sizes.

With `HAS_SECONDS_TIMELINE`, frame `f` is at `seconds + f / sample_rate` seconds. Until the position jumps, `seconds - sample_pos / sample_rate` stays the same, so a core gets the same time for a frame however blocks are split by adding that offset to `(sample_pos + f) / sample_rate`.

### 4.5 Render Mode

| Value | Mode |
| --- | --- |
| `0` | `RENDER_REALTIME`: the output is heard as it is produced, within a real-time deadline. |
| `1` | `RENDER_OFFLINE`: the output is rendered for a file or a bounce, at any speed. |

A core MUST accept both modes. It MAY use them, for example to raise its oversampling offline. A host calls `pact_set_render_mode` before the first block and between blocks whenever the mode changes. Without the call a core assumes `RENDER_REALTIME`. The transport's `IS_OFFLINE` flag always matches the last mode given.

### 4.6 Track Information (280 bytes, little-endian)

| Offset | Type | Field | Valid when |
| --- | --- | --- | --- |
| `0` | `u32` | `flags` (below) | always |
| `4` | `u32` | `kind`: `0` unknown, `1` audio, `2` instrument, `3` bus (a group or submix fed by tracks' outputs), `4` return (an auxiliary bus fed by sends), `5` master (the main output) | always |
| `8` | `u32` | `location`: `0` unknown, `1` the track's instrument (it makes the track's sound), `2` an insert before the track's fader, `3` an insert after it | always |
| `12` | `u8[4]` | `color`: sRGB red, green, blue and alpha (`255` is opaque) | `HAS_COLOR` |
| `16` | `u32` | `channels`: the track's audio channel count | `HAS_CHANNELS` |
| `20` | `u32` | `name_len`: bytes of `name` in use, `<= 256` | `HAS_NAME` |
| `24` | `u8[256]` | `name`: UTF-8, cut by the host at a character boundary, with no terminating `0`. The rest is `0`. | `HAS_NAME` |

| Bit | Flag |
| --- | --- |
| `1 << 0` | `HAS_NAME` |
| `1 << 1` | `HAS_COLOR` |
| `1 << 2` | `HAS_CHANNELS` |

All other bits are `0`. `info_len` is `280`. A host sends the record when it opens the core and again whenever any field changes, for example when the user renames or recolours the track or moves the core to another track. A core copies what it needs during the call. A core on a track the host can't describe receives no call.

### 4.7 Hosts That Know Less

A host without a song timeline, such as a live performance tool, sends `sample_pos` only, as a running sample count, with the `HAS_*` flags clear. A host that never loops, records or pre-rolls never sets those flags. A host without tracks doesn't call `pact_set_track_info`.

### 4.8 Mapping to CLAP and VST3 (informative)

A host that also hosts CLAP or VST3 plugins can fill both from the same source:

| PACT | CLAP | VST3 |
| --- | --- | --- |
| `HAS_TEMPO`, `tempo` | `CLAP_TRANSPORT_HAS_TEMPO`, `tempo` (`tempo_inc = 0`) | `kTempoValid`, `tempo` |
| `HAS_BEATS_TIMELINE`, `ppq_pos` | `CLAP_TRANSPORT_HAS_BEATS_TIMELINE`, `song_pos_beats = round(ppq_pos * 2^31)` | `kProjectTimeMusicValid`, `projectTimeMusic` |
| `HAS_SECONDS_TIMELINE`, `seconds` | `CLAP_TRANSPORT_HAS_SECONDS_TIMELINE`, `song_pos_seconds = round(seconds * 2^31)` | (none) |
| `HAS_TIME_SIGNATURE`, `time_sig_num`, `time_sig_den` | `CLAP_TRANSPORT_HAS_TIME_SIGNATURE`, `tsig_num`, `tsig_denom` | `kTimeSigValid`, `timeSigNumerator`, `timeSigDenominator` |
| `HAS_BAR_POSITION`, `bar_start_ppq`, `bar_number` | `bar_start` (fixed point), `bar_number` | `kBarPositionValid`, `barPositionMusic` |
| `IS_PLAYING`, `IS_RECORDING`, `IS_WITHIN_PRE_ROLL` | `CLAP_TRANSPORT_IS_PLAYING`, `CLAP_TRANSPORT_IS_RECORDING`, `CLAP_TRANSPORT_IS_WITHIN_PRE_ROLL` | `kPlaying`, `kRecording`, (none) |
| `IS_LOOP_ACTIVE` and the loop range | `CLAP_TRANSPORT_IS_LOOP_ACTIVE`, `loop_start_beats`, `loop_end_beats`, `loop_start_seconds`, `loop_end_seconds` | `kCycleActive`, `kCycleValid`, `cycleStartMusic`, `cycleEndMusic` |
| `sample_pos` | (none; `steady_time` is separate) | `projectTimeSamples` |
| render mode | `clap.render` `set(CLAP_RENDER_REALTIME / CLAP_RENDER_OFFLINE)` | `processMode` in `setupProcessing` and in each `ProcessData` |
| track information | `clap.track-info`: `name`, `color`, `audio_channel_count`, `IS_FOR_BUS`, `IS_FOR_RETURN_TRACK`, `IS_FOR_MASTER`, with `changed()` | `IInfoListener::setChannelContextInfos`: `kChannelNameKey`, `kChannelColorKey`, `kChannelPluginLocationKey` |

---

## 5. Packed 24-Byte Binary Event Wire Format

Events passed to `pact_process` are tightly packed, little-endian 24-byte records sorted by `frame`:

| Byte Offset | Type | Field |
| --- | --- | --- |
| `0..4` | `u32` | `frame` (sample offset within current block, `0..frames`) |
| `4..8` | `u32` | `kind`: `1` = NoteOn, `2` = NoteOff, `3` = NoteChoke, `4` = ParamChange, `5` = MidiCc, `6` = PitchBend, `7` = NoteExpression |
| `8..12` | `u32` | `a`: `(channel << 16) \| key` for notes, `(channel << 16) \| cc` for `MidiCc`, `(channel << 16) \| expression` for `NoteExpression`, `channel` for `PitchBend`, `param_id` for `ParamChange` (channel `0..15`, key and cc `0..127`) |
| `12..16` | `i32` | `b`: `note_id` for notes and `NoteExpression`, otherwise `0` |
| `16..24` | `f64` | `value` (`velocity` `0..1`, plain param value, CC `0..1`, pitch bend `-1..1`, or expression value; `0` for `NoteChoke`) |

Expression IDs: `0` volume, `1` pan, `2` tuning in semitones, `3` vibrato, `4` brightness, `5` pressure.

---

## 6. Portable Bundle Format (`.pact`, `pact.bundle/1`)

Decoding checks the package without executing Wasm. When opening a song or using a bundle, the host checks each wrapper against the sandboxed `pact_describe` result, including when the Wasm is cached. The plugin ID, category, audio bus layout, latency, tail and parameter contract must agree. Match parameters by ID and require the same key, kind, bounds, curve, units, labels and behavior flags. A preset may change display names, presentation, order and valid defaults without recompiling the core. A disagreement rejects the bundle before DSP initialization or state restoration.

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
    "palette": { "background": "#191e2a", "background_top": "#0f1219", "panel": "#1d2331", "screen": "#07090e", "border": "#30394d", "accent": "#ff6b2b", "accent_secondary": "#ffc145", "text": "#eef2f8", "muted": "#8a95aa", "warn": "#e25d5d", "meter_low": "#4ec26b", "meter_mid": "#ffc145", "meter_high": "#e25050", "glow": true },
    "default_control": { "cap": "hardware", "sweep_degrees": 270, "arc_width": 3.0, "tick_marks": true, "corner_radius": 8.0 }
  },
  "default_state": { "params": { "filter/cutoff": 2400.0 } },
  "ui": {
    "width": 540,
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

## 7. Embedded `pact-lang` DSP Language Reference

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
    // A gentle tremolo, once per quarter note of the song.
    let wobble = 0.9 + 0.1 * sine(beat_phase(1.0));
    emit(peak, l, r);
    (l * wobble, r * wobble)
}

tool "brighten" ("Open filter and boost drive") {
    cutoff = clamp(cutoff * arg("multiplier", 2.0), 40.0, 18000.0);
    drive = clamp(drive + arg("drive_db", 6.0), 0.0, 24.0);
}
```

### Built-In DSP Standard Library
- **Oscillators & Math:** `saw_blep(phase, dt)`, `square_blep(phase, dt, pw)`, `tri(phase)`, `sine(phase)`, `noise()`, `wrap(x)`, `clamp(x, lo, hi)`, `lerp(a, b, t)`, `db_to_lin(db)`, `lin_to_db(x)`, `midi_to_hz(note)`, `sin`, `cos`, `tan`, `tanh`, `exp`, `exp2`, `ln`, `log2`, `pow`, `sqrt`, `abs`, `min`, `max`, `floor`, `ceil`, `sample_rate`, `inv_sample_rate`, `pi`, `tau`.
- **Stateful Units:** `Svf` (`lowpass`, `highpass`, `bandpass`, `notch`), `Biquad` (`lowpass`, `highpass`, `bandpass`, `peak`, `lowshelf`, `highshelf`), `OnePole` (`lowpass`, `highpass`), `Adsr` (`tick(gate, a_ms, d_ms, sustain, r_ms)`), `Smooth` (`tick(target, ms)`), `EnvFollower` (`tick(x, a_ms, r_ms)`), `Delay(N)` (`write`, `read(samples)`), `Allpass(N)` (`tick(x, samples, coeff)`), and bounds-clamped fixed arrays `[f32; N]`.

### Host Information

Read-only `f32` values from the host information of §4, available everywhere a plugin's code runs. `beat`, `bar`, `bar_start`, `seconds` and `beat_phase` hold the values at the frame being processed in `process` and in a voice's `on_note` and `render`; every other value holds for the whole block. In a tool or in `track_changed` each holds its latest value. A value the host doesn't give holds its default.

| Identifier | Meaning | Default |
| --- | --- | --- |
| `playing`, `recording`, `looping`, `pre_roll`, `offline` | `1.0` while the transport plays, records, loops or is in a pre-roll, or while the host renders offline | `0.0` |
| `tempo` | tempo in BPM | `120.0` |
| `beat` | song position in quarter notes at this frame (§4.4). With a beats timeline but no tempo it holds `ppq_pos`. | `0.0` |
| `bar`, `bar_start` | the bar at this frame: its number, and its start in quarter notes | `0.0` |
| `time_sig_num`, `time_sig_den` | time signature | `4.0`, `4.0` (also for an invalid one) |
| `seconds` | song position in seconds at this frame | `0.0` |
| `loop_start`, `loop_end` | the loop range in quarter notes, while the transport loops | `0.0` |
| `has_tempo`, `has_beats`, `has_seconds`, `has_time_sig`, `has_bar` | `1.0` when the host gives that value | `0.0` |
| `on_audio`, `on_instrument`, `on_bus`, `on_return`, `on_master` | `1.0` on a track of that kind | `0.0` |
| `track_red`, `track_green`, `track_blue`, `has_track_color` | the track's colour, `0.0..1.0` each, and whether the host gives it | `0.0` |
| `track_channels` | the track's channel count | `0.0` |

`beat_phase(period)` returns the position within a cycle of `period` quarter notes at this frame, from `0.0` up to but not including `1.0`, worked out in `f64` from §4.4. It keeps a tempo-synced oscillator exact late in long songs, where `beat` in `f32` loses precision.

An optional `fn track_changed() { ... }` runs whenever the host sends track information, between blocks, and again after `pact_reset` once the host has sent it. It may assign `state` fields, for example to fall back to a fully wet mix on a return track. It may not assign parameters, and nothing may call it.

---

## 8. Targeting PACT ABI v1 from Rust or C (Without `pact-lang`)

External developers can compile any `no_std` Rust (`--target wasm32-unknown-unknown`) or C (`clang --target=wasm32 -nostdlib -Wl,--no-entry`) crate directly to PACT ABI v1:

```c
// Minimal standalone C PACT v1 stereo gain effect:
// clang --target=wasm32 -O3 -nostdlib -Wl,--no-entry -Wl,--export-dynamic gain.c -o gain.wasm
#include <stdint.h>

extern unsigned char __heap_base;
static double g_gain = 1.0;
static double g_tempo = 120.0;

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
// Optional: the host's transport before each block (§4.2). A tempo-synced
// effect would time itself from g_tempo.
__attribute__((export_name("pact_set_transport")))
void pact_set_transport(const uint8_t* info, uint32_t len) {
    if (len < 128) return;
    uint32_t flags; double tempo;
    __builtin_memcpy(&flags, info + 0, 4);
    __builtin_memcpy(&tempo, info + 24, 8);
    g_tempo = (flags & 1u) ? tempo : 120.0;   /* HAS_TEMPO */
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
