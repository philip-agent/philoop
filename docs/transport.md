# Recording, playback and the Rust core

In [Live mode](design.md#execution-modes), a separate Rust process handles each recording or playback session. An agent can keep editing, analyzing or rendering in Batch mode while a take runs. The `rehearse` command tests the Live recording path with files and never opens audio devices. There is no model service or network listener.

## Build and discover

From the repository root, use the editable Python installation from the [quick start](../README.md), current stable Rust and a platform linker. On Windows the tested build uses x64 MSVC. Linux device builds require the development files for the selected CPAL host, typically ALSA. Other platforms have not been exercised here.

~~~sh
cargo build --release --locked --manifest-path core/Cargo.toml
python -m endpin describe --section transport --pretty
python -m endpin describe --section api --pretty
python -m endpin devices
~~~

On Windows the checkout launcher also accepts these commands, for example `.\endpin.cmd devices`. Device enumeration reports local names, IDs and default formats. Keep those details private. A listed default format is only a starting point for selection. Opening fails if the exact rate and channel count are unavailable.

A headless build adds `--no-default-features` to the Cargo command. It supplies the mixer and file rehearsal and rejects physical device operations. Python looks for native artifacts in `core/target/release` relative to the checkout or extracted source archive. Use the standard Cargo target directory. The Python wheel contains the Python API and schema only. To use the Rust core, run from the built source tree or install that tree in editable mode.

* `ENDPIN_MIX=auto` selects a local release library when present, otherwise NumPy. A broken library fails visibly.
* `ENDPIN_MIX=rust` requires the library. `ENDPIN_MIX=numpy` pins the fallback. Set the variable before rendering.
* Discovery reports `mixer_requested`, `mixer_library_present` and the selected `mixer` without loading the library. An unavailable or invalid selection gives a null mixer. Rendering still enforces the requested backend.
* Inspect `run.manifest["environment"]["mix"]` for the choice and native SHA-256. A backend change invalidates cached graph objects. The mixer processes sorted ports in float64, then the worker stores float32. No project migration is required.

## Rehearse without a microphone

~~~sh
python examples/overdub.py
python -m endpin rehearse source.wav new-take.wav --backing backing.wav --monitor-file monitor.wav --monitor-gain 0.25
~~~

The [example](../examples/overdub.py) generates its own inputs, checks placement at frame 137, then independently renders the saved project again. The second command expects existing source and backing WAVs. The source determines the rate, width and duration. Without `--paced`, rehearsal waits for writer capacity and runs as quickly as possible. With `--paced` it submits blocks against a wall clock. Both modes use the Rust callback processing and writer code. File rehearsal has no device access, device jitter or independent hardware clocks.

## Record, play and perform

See [Live graphs](live.md) for instruments and effects. Pass `--graph graph.json` to `rehearse`, `record` or `play`, or use `perform graph.json --frames 480000` for a physical output without capture. A graph replaces the two gain controls and routes its own channels. Recording with a graph opens an output device even with no backing WAV. Rehearsing one requires `--monitor-file`.

The following commands access real hardware. The first records at most ten seconds from the default input. The second produces sound. Choose a new path for every take. The parent directory must exist.

~~~sh
python -m endpin record take-01.wav --frames 480000 --rate 48000 --channels 2
python -m endpin play take-01.wav --gain 0.25
~~~

Use `--input-device` or `--output-device` with an ID returned by `devices`. Omit either to select that direction's default. Ctrl+C in the Python CLI requests a graceful stop. Wait for the final report before using the file. Recording defaults to dry capture only. Add `--backing accompaniment.wav` to hear a prepared backing mix, or a nonzero `--monitor-gain` to hear the input. Use headphones when monitoring a microphone. The dry WAV always contains the unprocessed input. Keep private takes and their metadata outside public archives.

~~~python
import endpin as ep

# The caller has selected a device with two 48 kHz input channels.
session = ep.record("take-02.wav", frames=48000 * 60, channels=2,
                    backing="accompaniment.wav", monitor_gain=0.15, wait=False)
# The caller may also use session.running() and session.stop() from a control thread.
report = session.wait()
print(report["frames"], report["gaps"])
~~~

`wait=False` returns a Session immediately. Inspect its final result for startup and device errors. `wait(timeout=seconds)` leaves the session running on timeout. `stop(timeout=seconds)` sends one stop request, then waits for finalization. A stop is asynchronous at block granularity. Losing the controller pipe alone lets the bounded transport finish. An OS process group or job can still end the child. Never rely on closing Python to stop a recording.

### Put a take in a project

Use a relative audio path under the editable project root. Keep placement reversible with `start` in project frames and `offset` in source frames. For example, given an editable project in a directory containing the take, after reviewing the capture report, add

~~~python
p = ep.load("project.json")
p["nodes"]["voice"] = {"op": "sample", "files": {"audio": "take-02.wav"},
                       "params": {"start": 137, "offset": 0}}
p["nodes"]["with_voice"] = {"op": "mix", "inputs": {"band": p["output"], "voice": "voice"}}
p["output"] = "with_voice"
p["frames"] = max(p["frames"], 137 + report["frames"])  # same sample rate
p.setdefault("metadata", {})["take-02"] = report
ep.save(p, "overdub.json")
~~~

Choose unused node names and match the bus widths. The example assumes a stereo project at the capture rate and object-valued metadata. Existing snapshots remain unchanged. A new render snapshots the WAV and the metadata embedded in the project.

## Boundaries and recovery

* The input callback hands interleaved frames to a preallocated, bounded queue before feeding the monitor. The disk thread writes 32-bit float WAV, checkpoints its header about once per second of data and finalizes on stop. `block` and `slots` default to 256 and 128. They set writer storage, not the device buffer size. Short callbacks can use part of a slot. The queue holds at most 16,777,216 samples. Input and output widths are 1–256 channels, subject to device support.
* The separate monitor queue uses up to eight slots' worth of frames. A mono input feeds each output. Wider inputs map in channel order up to the output width. Unmapped monitor channels are silent. A backing WAV must match the rate and be mono or match the output width. It plays once and pads with silence or ends at the take limit. File inputs are preloaded, with a 512 MiB decoded limit per WAV. Takes must fit a standard RIFF file under 4 GiB.
* A new `take.wav` gets a neighboring `take.wav.json` report. Existing takes, reports and monitor files are protected against overwriting. When `complete` is false, check `stopped`, `stream_error`, `writer_error` and `gaps`. Recorded gaps are half-open frame ranges replaced with silence to retain placement. The monitor's overflow and underflow frame counts are independent of disk gaps. A monitor error after startup allows dry capture to finish. On device or writer error, the API raises. Inspect the preserved WAV and report. Unknown persisted frame or gap counts after writer failure are null. A failed start may leave an empty take. File-system failure or abrupt termination can prevent the report or final header update. Preserve any partial file before recovery.
* Playback and capture use independent device streams. No driver latency calibration, clock drift correction, hardware timestamp alignment or automatic dropout reconstruction is implemented. Zero reported gaps establishes queue continuity only. The gain and channel mapping rules above apply to the default monitor. Graphs use explicit channel indices and accept any supported backing width at the session rate.

## Native protocol

Other harnesses can run `endpin-audio devices` or `endpin-audio run` from the release directory. Send one UTF-8 JSON line followed by a newline for `run`. Optionally send another line containing `stop`. [Graph sessions](live.md#native-protocol) can accept additional commands and emit one reply per command. All sessions return a final JSON report on success. Startup and transport errors use standard error and a nonzero status. The process runs with local user permissions. No untrusted project should generate device requests automatically.

~~~json
{"mode":"rehearse","source":"source.wav","take":"dry.wav","monitor_file":"monitor.wav","output_channels":2,"monitor_gain":0.25,"backing_gain":1,"block":256,"slots":128}
~~~

The common fields are `mode`, `output_channels`, `monitor_gain`, `backing_gain`, `block` and `slots`. `record` requires `take`, `frames`, `rate` and `channels`, with optional `input_device`, `backing` and `output_device`. `play` requires `backing` and accepts `output_device`. `rehearse` requires `source` and `take` and accepts `paced`, `monitor_file` and `backing`. See [the plan validator](../core/src/plan.rs) and [the Python adapter](../endpin/transport.py).

## Verification

~~~sh
cargo test --locked --manifest-path core/Cargo.toml
cargo test --locked --manifest-path core/Cargo.toml --no-default-features
python -m unittest discover -v
~~~

Build a release first so the Python suite exercises the real executable and library. These tests use generated inputs exclusively for transport. They cover sample equality, controller EOF, concurrent wait and stop, disk queue overflow, loss reporting, checkpoint readability, device sample conversion, partial blocks and fresh snapshot replay. The next hardware check is a physical loopback pulse measurement at multiple buffer sizes under concurrent rendering. Verify device loss, disk exhaustion and long-duration drift before relying on live sessions.
