# Built-in VST3 hosting

Philoop includes a pure-Rust VST3 host inside `philoop-engine` (using the MIT/Apache-2.0 `vst3` bindings crate), supporting instruments and effects on Windows, macOS, and Linux with no external Steinberg SDK download or C++ adapter DLL required.

Use `philoop-render scan --catalog`, `philoop-render probe MODULE`, and `philoop-render render PROJECT` with trusted binaries. Scanning, probing, and Batch renders execute plugins inside disposable worker subprocesses with timeout and memory limits.

## Capabilities

- **Instruments and effects:** Supports 0-input instruments with event/MIDI note inputs (`kNoteOnEvent`, `kNoteOffEvent`, plus MIDI CC and pitch bend via `IMidiMapping`) as well as single-bus and multi-bus/sidechain audio effects.
- **Parameters and units:** Exposes parameter IDs, titles, unit groups (`IUnitInfo`), normalized `[0.0, 1.0]` values, discrete step counts, flags, and human-readable formatting/parsing (`getParamStringByValue` / `getParamValueByString`).
- **Presets and state:** Discovers standard `IUnitInfo` program lists and saves/restores both `IComponent` and `IEditController` state (using a `PHV3` envelope when separate controller state is present, and remaining compatible with raw component state blobs up to 64 MiB).
- **Step automation:** Splits processing sub-blocks at parameter-change sample boundaries so step changes arrive at sample offset 0 without implying linear interpolation ramps.
- **Transport and GUI hooks:** Supplies `ProcessContext` (sample rate, sample position, tempo, PPQ, bar position, time signature, playing state) and implements `IPlugView` + `IPlugFrame` attachment/resize hooks for desktop hosting.

## Local verification

Synthetic VST3 unit tests run on every platform in `cargo test -p philoop-engine --release --locked --lib plugin::vst3::tests` without requiring installed third-party binaries.

To exercise an installed `MSED.vst3` locally:

```powershell
$env:PHILOOP_MSED_VST3 = 'C:\Program Files\Common Files\VST3\MSED.vst3'
cargo test -p philoop-engine --release --locked --test native_batch vst3_steps -- --ignored
```
