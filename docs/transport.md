# Recording, playback and the Rust core

In [Live mode](design.md#execution-modes), a separate Rust process handles each recording or playback session. An agent can keep editing, analyzing or rendering in Batch mode while a take runs. The `rehearse` command tests the Live recording path with files and never opens audio devices. There is no model service or network listener.

## Build and discover

From the repository root, use current stable Rust and a platform linker. On Windows the tested build uses x64 MSVC. Linux device builds require the development files for the selected CPAL host, typically ALSA. Other platforms have not been exercised here.

~~~sh
cargo build --release --locked --manifest-path core/Cargo.toml
core/target/release/airlathe describe --section transport --pretty
core/target/release/airlathe devices
~~~

The [Rust session controller](../core/src/batch/session.rs) launches `airlathe-audio`, sends commands, checks replies and returns the final report. The standalone CLI runs without Python. For Python scripting, use the [editable installation](../README.md#python-interface) and inspect `python -m airlathe describe --section api --pretty`.

On Windows the checkout launcher also accepts these commands, for example `.\airlathe.cmd devices`. Device enumeration reports local names, IDs and default formats. Keep those details private. A listed default format is only a starting point for selection. Opening fails if the exact rate and channel count are unavailable.

A headless build adds `--no-default-features` to the Cargo command. It supplies Batch and file rehearsal and rejects physical device operations. Python looks for the shared library, Batch executable and Live executable inside the installed package, then in `core/target/release` relative to the checkout. Use the standard Cargo target directory for an editable installation. Platform wheels include all three artifacts. The Batch executable also serves as the [standalone CLI](../README.md#start-from-a-checkout).

* `AIRLATHE_MIX=auto` uses Rust in a built installation. The low-level mix test helper can use NumPy without a build. Project validation and execution always require the library.
* `AIRLATHE_MIX=rust` requires the library. `AIRLATHE_MIX=numpy` pins the fallback. Set the variable before rendering.
* Discovery reports `mixer_requested`, `mixer_library_present` and the selected `mixer` without loading the library. An unavailable or invalid selection gives a null mixer. Rendering still enforces the requested backend.
* Inspect `run.manifest["environment"]["mix"]` for the choice and native SHA-256. A backend change invalidates cached graph objects. The mixer processes sorted ports in float64, then the worker stores float32. No project migration is required.

## Rehearse without a microphone

~~~sh
python examples/overdub.py
python -m airlathe rehearse source.wav new-take.wav --backing backing.wav --monitor-file monitor.wav --monitor-gain 0.25
~~~

The [example](../examples/overdub.py) generates its own inputs, checks placement at frame 137, then independently renders the saved project again. The second command expects existing source and backing WAVs. The source determines the rate, width and duration. Without `--paced`, rehearsal waits for writer capacity and runs as quickly as possible. With `--paced` it submits blocks against a wall clock. Both modes use the Rust callback processing and writer code. File rehearsal has no device access, device jitter or independent hardware clocks.

## Record, play and perform

See [Live graphs](live.md) for instruments and effects. Pass `--graph graph.json` to `rehearse`, `record` or `play`, or use `perform graph.json --frames 480000` for a physical output without capture. A graph replaces the two gain controls and routes its own channels. Recording with a graph opens an output device even with no backing WAV. Rehearsing one requires `--monitor-file`.

The following commands access real hardware. The first records at most ten seconds from the default input. The second produces sound. Choose a new path for every take. The parent directory must exist.

~~~sh
python -m airlathe record take-01.wav --frames 480000 --rate 48000 --channels 2
python -m airlathe play take-01.wav --gain 0.25
~~~

Use `--input-device` or `--output-device` with an ID returned by `devices`. Omit either to select that direction's default. Ctrl+C in either CLI requests a graceful stop. Wait for the final report before using the file. Recording defaults to dry capture only. Add `--backing accompaniment.wav` to hear a prepared backing mix, or a nonzero `--monitor-gain` to hear the input. Use headphones when monitoring a microphone. The dry WAV always contains the unprocessed input. Keep private takes and their metadata outside public archives.

~~~python
import airlathe as ep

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

## Play order and replay

Backing frames identify positions in the original WAV. Output frames count
elapsed playback from zero across repetitions and jumps. Capture frames
index a separate, continuously recorded dry WAV. During recording the input
stays open across jumps in the backing.

After building the Rust core, try this file-only example. It repeats 4,000
frames of a backing WAV three times, adds synthetic input, checks the actual
play order and compares the monitor WAV against a fresh Batch render.

~~~python
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np
import airlathe as ep
from airlathe import audio

graph = dict(nodes=dict(a=dict(op="input", channel=0),
                        b=dict(op="backing", channel=0),
                        total=dict(op="add", a="a", b="b")), outputs=["total"])
with TemporaryDirectory() as tmp:
    root = Path(tmp)
    rng = np.random.default_rng(7)
    audio.write(root / "source.wav", rng.normal(0, .03, 12000), 48000)
    audio.write(root / "backing.wav", rng.normal(0, .03, 8000), 48000)
    report = ep.rehearse(root / "source.wav", root / "dry.wav",
                         backing=root / "backing.wav", route=[[2000, 6000]] * 3,
                         monitor_file=root / "heard.wav", graph=graph, output_channels=1)
    assert report["complete"]
    assert list(ep.backing_slices(report)) == [
        [0, 4000, 2000], [4000, 8000, 2000], [8000, 12000, 2000]]
    project = ep.performance_project(report, source="dry.wav", backing="backing.wav")
    run = ep.render(project, root=root, store=root / "store", fresh=True)
    assert audio.compare(run.audio(), audio.read(root / "heard.wav")[1])["equal"]
~~~

* In Python, pass `route` to `play`, `record` or `rehearse` as 1–65,536 half-open
  `[start, stop]` backing frame pairs. The transport revisits the same
  preloaded audio without duplicating it. Playback lasts for the sum of
  the lengths. Recording and rehearsal keep their own duration, cutting
  the route short or continuing with silence. Joins are hard cuts. Leave
  enough post-roll for capture latency. Use a prepared crossfade if needed.
* In a running [graph session](live.md) with a backing WAV, call
  `session.seek(position, frame=when)` to reposition the backing on an
  absolute output frame. Omit `frame` for the next opportunity. Position
  counts from zero in the concatenated route, or in the original file
  when no route is supplied. It must be inside that interval. This keeps
  the output deadline, DSP history, automation and dry input advancing.
  Actual jumps appear in `report["graph"]["seeks"]`.
* Iterate `ep.backing_slices(report)` to get every played
  `[output_start, output_stop, backing_start]` triple, excluding padded
  silence. These triples map output time to backing frames. To map them
  to hardware capture time, measure the relationship between the device
  clocks separately. Retain the take report and any timing reference
  for later analysis by a producer such as Endpin.
* To keep the Live sound, call `ep.performance_project(report, source="dry.wav",
  backing="backing.wav")` for a graph session. Omit absent ports. Keep
  project-relative files, the report and [effect sources](monitor.md)
  together. This constructs a project without executing processors. Review
  the declarations before trusted rendering. The sidecar can contain paths,
  plugin identifiers and graph details. It does not freeze external files.
* When the monitor has insufficient input, the graph hears silence and
  resumes consuming queued audio later. The report logs up to 65,536
  such intervals in `monitor_gaps`, or null when unavailable. Replay
  inserts the missing time. It rejects incomplete logs, overflow, dry
  gaps, failed effects and shortened effects timelines. Device conversion,
  physical output timing and room acoustics are outside this replay.

## Boundaries and recovery

* The input callback hands interleaved frames to a preallocated, bounded queue before feeding the monitor. The disk thread writes 32-bit float WAV, checkpoints its header about once per second of data and finalizes on stop. `block` and `slots` default to 256 and 128. They set writer storage, not the device buffer size. Short callbacks can use part of a slot. The queue holds at most 16,777,216 samples. Input and output widths are 1–256 channels, subject to device support.
* Each monitor queue uses up to eight slots' worth of frames. A mono input feeds each output. Wider inputs map in channel order up to the output width. Unmapped monitor channels are silent. A backing WAV must match the rate and be mono or match the output width. By default it plays once and pads with silence or ends at the take limit. File inputs are preloaded, with a 512 MiB decoded limit per WAV. Takes must fit a standard RIFF file under 4 GiB.
* A new `take.wav` gets a neighboring `take.wav.json` report. Existing takes, reports and monitor files are protected against overwriting. When `complete` is false, check `stopped`, `stream_error`, `writer_error` and `gaps`. Recorded gaps are half-open frame ranges replaced with silence to retain placement. The monitor's overflow and underflow frame counts are independent of disk gaps. A monitor error after startup allows dry capture to finish. On device or writer error, the API raises. Inspect the preserved WAV and report. Unknown persisted frame or gap counts after writer failure are null. A failed start may leave an empty take. File-system failure or abrupt termination can prevent the report or final header update. Preserve any partial file before recovery.
* Playback and capture use independent device streams. Airlathe applies no driver latency or clock drift correction. Zero reported gaps establishes queue continuity only. The gain and channel mapping rules above apply to the default monitor. Graphs use explicit channel indices and accept any supported backing width at the session rate.

## Native protocol

Other harnesses can run `airlathe-audio devices` or `airlathe-audio run` from the release directory. Send one UTF-8 JSON line followed by a newline for `run`. Optionally send another line containing `stop`. [Graph sessions](live.md#native-protocol) can accept additional commands and emit one reply per command. All sessions return a final JSON report on success. Startup and transport errors use standard error and a nonzero status. The process runs with local user permissions. No untrusted project should generate device requests automatically.

~~~json
{"mode":"rehearse","source":"source.wav","take":"dry.wav","monitor_file":"monitor.wav","output_channels":2,"monitor_gain":0.25,"backing_gain":1,"block":256,"slots":128}
~~~

The common fields are `mode`, `output_channels`, `monitor_gain`, `backing_gain`, `block` and `slots`. `record` requires `take`, `frames`, `rate` and `channels`, with optional `input_device`, `backing` and `output_device`. `play` requires `backing` and accepts `output_device`. `rehearse` requires `source` and `take` and accepts `paced`, `monitor_file` and `backing`. See [the plan validator](../core/src/plan.rs) and [the Python adapter](../airlathe/transport.py).

## Verification

~~~sh
cargo test --locked --manifest-path core/Cargo.toml
cargo test --locked --manifest-path core/Cargo.toml --no-default-features
python -m unittest discover -v
~~~

Cargo builds the test executables for the [file-based transport tests](../core/tests/live.rs). Before running the Python suite, build the release executable and library with `cargo build --locked --release --manifest-path core/Cargo.toml`. These tests use generated inputs exclusively for transport. They cover sample equality, controller EOF, concurrent wait and stop, disk queue overflow, loss reporting, checkpoint readability, device sample conversion, partial blocks and fresh snapshot replay. The next hardware check is a physical loopback pulse measurement at multiple buffer sizes under concurrent rendering. Verify device loss, disk exhaustion and long-duration drift before relying on live sessions.
