# Optional VST3 effects on Windows x64

Use `airlathe.probe` and `airlathe.render` with trusted binaries. They run the plugin in a disposable worker. A plugin crash can end the current render. Directly invoking `airlathe.vst3` loads native code in the caller's process. A worker limits faults and resource use but does not restrict filesystem access.

## Build from the checkout

Supply an external [Steinberg VST3 SDK](https://github.com/steinbergmedia/vst3sdk) with its `pluginterfaces` submodule present and an x86-64 MinGW-w64 C++17 compiler on PATH. Build the [Rust CLI](../README.md#start-from-a-checkout) first. Only the last command below needs Python. From the repository root in PowerShell, adjust both example locations.

```powershell
$env:VST3_SDK = 'D:\SDKs\vst3sdk'
cargo run --manifest-path core/Cargo.toml --locked --example build_vst3
.\airlathe.cmd scan
$env:AIRLATHE_MSED_VST3 = 'C:\Program Files\Common Files\VST3\MSED.vst3'
.\airlathe.cmd probe $env:AIRLATHE_MSED_VST3
.\airlathe.cmd script -m unittest tests.test_vst3 -v
```

The Cargo command replaces `native/build_vst3.py`. Append `-- --sdk PATH --compiler COMPILER` to override the SDK directory and compiler. It writes `native/airlathe_vst3.dll` locally. Rebuild after changing the adapter or switching SDKs. The source tree holds no SDK or plugin binaries. For a directory bundle, supply the actual file inside it, typically `Name.vst3/Contents/x86_64-win/Name.vst3`. Binary hashes cover that file. Preserve bundle resources and installed dependencies separately.

The standalone Rust CLI uses `AIRLATHE_VST3_ADAPTER` to locate the built DLL. Set it to the full trusted path of `native/airlathe_vst3.dll` before planning or rendering VST3 projects. The CLI loads the adapter and plugin in a disposable Rust worker.

You may use Airlathe's adapter source under either the [MIT License](../LICENSE-MIT) or the [Apache License, Version 2.0](../LICENSE-APACHE). External SDKs and plugins have their own terms. The adapter was tested with MinGW-w64 and external Steinberg 3.7.12 interface headers. It compiles no JUCE source. The [3.7.12 SDK license](https://github.com/steinbergmedia/vst3sdk/blob/v3.7.12_build_20/LICENSE.txt) offers GPLv3 or the Steinberg agreement. [Upstream 3.8.x](https://github.com/steinbergmedia/vst3sdk/blob/master/LICENSE.txt) uses MIT. Only 3.7.12 was exercised here. Check the terms of the specific SDK, plugin and dependencies before redistributing a build.

## Program a processor

The optional integration test uses [Voxengo MSED](https://www.voxengo.com/product/msed/) with its default configuration. This example inserts it after an existing stereo node named `source`. The project must be longer than 48,007 frames.

```python
import os
import airlathe as ep

info = ep.probe(os.environ["AIRLATHE_MSED_VST3"])
mute = next(k for k, p in info["params"].items() if p["name"] == "MidMute")
project["nodes"]["width"] = {
    "op": "plugin",
    "path": info["path"],
    "binary_sha256": info["binary_sha256"],
    "index": info["index"],
    "inputs": {"audio": "source"},
    "automation": {mute: {"mode": "step", "points": [[0, 0], [48007, 1]]}},
}
project["output"] = "width"
run = ep.render(project)
post_effect = run.audio("width")
state = run.state("width")
```

- `index` selects an audio class in factory order from 0 through `count - 1`. Save the returned class `id`, version, vendor and module hash with experiment metadata. The same factory can provide multiple classes.
- Parameter keys are decimal VST3 IDs. Use normalized values from 0 through 1, even for parameters labeled dB or Hz. `steps` counts discrete intervals, with 0 for continuous values. `flags` are the native parameter flags. Explicit settings override restored values. Include a frame-zero point to specify the initial setting.
- The host splits blocks at each step and sends [VST3 parameter queues](https://github.com/steinbergmedia/vst3_pluginterfaces/blob/master/vst/ivstparameterchanges.h) at offset zero. This avoids implying an interpolated ramp. Plugins may smooth, quantize or ignore changes. A step per sample can force single-sample blocks and reduce throughput.
- For recall, write the returned bytes to a project-relative file and reference it as `"files": {"state": "saved.bin"}` on the effect. The adapter restores component state before activation and captures it after deactivation, up to 64 MiB. The probe's `state` flag indicates a nonempty initial state. A plugin can omit internal delay lines, external data, controller state or random seeds. Keep an audio reference when recall matters.

## Boundaries and measurements

The processor needs one default input bus and one default output bus with equal width. Input and output use planar float32, up to 512 frames per block, with exact render length. The host supplies the sample rate, project sample position and playing flag. Latency and tail values are probe-time reports only. Align parallel paths explicitly and add silent input for tails. This adapter does not implement instruments, MIDI, auxiliary buses, dynamic routing changes, tempo sync, editor windows, inter-component messaging or a live callback. Plugins requiring those interfaces may fail.

The isolated test on MSED 3.13 returned 12 parameters and two channels each way. At 48 kHz, a 96,035-frame stereo signal with both channels fixed at 0.25 remained unchanged up to a MidMute step at frame 48,007. The first observed difference was frame 48,008 and both channels settled to silence. A fresh worker loaded a 306-byte state blob and rendered silence with no automation. The test also rejects an invalid class index and an unknown parameter ID. Without `AIRLATHE_MSED_VST3`, the integration test is skipped. The ABI and scheduling tests run without a plugin.
