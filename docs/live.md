# One signal graph for Live and Batch

A patch is a JSON graph of named, single-channel signals. Use it as an instrument, a monitor effect, a bank of modulators or a component of a larger Batch project. Python can generate the entire graph and all its automation in one call. Rust compiles it before opening the take or devices.

## Start with files

Run from a checkout with the [editable Python package](../README.md). No microphone, output device, plugin or model is involved in these commands.

~~~sh
cargo build --release --locked --manifest-path core/Cargo.toml
python -m airlathe describe --section live --pretty
python examples/live_patch.py
python benchmarks/live.py --seconds 180
~~~

The [example](../examples/live_patch.py) generates a mono drum part, an FM instrument and two delay returns. The drum envelope controls how much of the instrument reaches the delays. The program writes a new directory in `artifacts/live/` containing the input, dry capture, monitor, graph, editable project and Batch output. It fails if the two stereo results differ by even one bit. For an installation without device support, add `--no-default-features` to the build.

## Control a running graph

This exercise creates temporary WAVs and uses wall-clock pacing to leave time for interaction. For the fastest file rehearsal omit `paced=True`. The [integration tests](../core/tests/live.rs) check the exact visited samples, including inside a crossfade.

~~~python
from copy import deepcopy
from pathlib import Path
import tempfile
import time
import numpy as np
import airlathe as ep
from airlathe import audio

graph = ep.describe()["live"]["example"]  # quiet sine with hz and level controls
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    audio.write(root/"silence.wav", np.zeros(48000 * 4), 48000)
    s = ep.rehearse(root/"silence.wav", root/"dry.wav", monitor_file=root/"mix.wav",
                    graph=graph, taps=["wave", "out"], paced=True, wait=False)
    try:
        at = s.status()["played_frames"] + 12000
        s.set("hz", 330, frame=at, ramp=2400)
        other = deepcopy(graph)
        other["nodes"]["hz"]["value"] = 440
        other["nodes"]["out"]["a"] = "shape"
        other["nodes"]["shape"] = {"op":"tanh", "input":"wave"}
        s.replace(other, frame=at+12000, fade=960)
        while s.status()["played_frames"] < at+14400:
            time.sleep(.01)
        tap = s.read_tap("out", 2048)
        print(tap["start"], tap["stop"], max(map(abs, tap["samples"])))
    finally:
        print(s.stop()["graph"])
~~~

### Choose the source and destination

| Entry point | Available signals | Destination and clock |
| --- | --- | --- |
| `ep.perform(graph, frames=48000, rate=48000)` | Internal synthesis | Physical output, finite frame limit |
| `ep.play(wav, graph=graph)` | `backing` from the WAV | Physical output, WAV rate and length |
| `ep.record(new_take, frames=48000, graph=graph)` | `input` from microphone or interface, optional `backing` WAV | Independent dry WAV and physical monitor output |
| `ep.rehearse(source, new_take, monitor_file=dest, graph=graph)` | `input` from source WAV and optional `backing` WAV | Independent dry WAV and monitor WAV, source rate and length |
| `ep.render(project)` with a `patch` node | Named upstream signals mapped to either port | Batch worker, project rate and length |

The first three calls access hardware. Use controlled levels and headphones for microphone monitoring. Graphs can produce arbitrary amplitudes. Graph monitoring replaces the default gains, so route and scale signals explicitly. Use a new destination for every take and monitor file. See [transport](transport.md) for device selection, recovery and independent device clocks.

## Signal contract

The [JSON Schema](../airlathe/project.schema.json) defines `$defs.graph` and `$defs.patch`. Inspect both with `ep.describe()["schema"]["$defs"]`. A graph has exactly two fields, `nodes` and `outputs`. Each key in `nodes` is a unique signal ID of 1–128 UTF-8 bytes. Each output is a signal ID in channel order. Repeating IDs is allowed. Live accepts one ID to broadcast or exactly one per output channel. Batch produces exactly one channel per ID. Use two IDs, possibly repeated, for stereo parity.

| Operator | Fields beside `op` | Per-frame behavior |
| --- | --- | --- |
| `input`, `backing` | `channel` | Zero-based channel of the corresponding port. In Live, `input` follows any [monitor effects](monitor.md) and `backing` follows the play order. A missing port or channel fails compilation. A short backing WAV ends in silence. |
| `control` | `value`, optional `events` | Initial number and strictly increasing events like `{"frame":123,"value":0.5,"ramp":16}`. |
| `sine` | `hz` | Frequency signal drives a phase accumulator. Output starts at phase zero, then advances in cycles by Hz divided by the rate. |
| `add`, `sub`, `mul` | `a`, `b` | Sum, first minus second, or product of two signals. |
| `sin`, `abs`, `tanh` | `input` | Pointwise sine in radians, absolute value or hyperbolic tangent of a signal. |
| `lowpass` | `input`, `hz` | One-pole low-pass. Cutoff is a signal clamped between zero and Nyquist. State starts at zero. |
| `delay` | `input`, `frames`, optional `feedback` | Wet delay of at least one frame. Feedback is a constant with magnitude below one, default zero. The buffer starts silent. |

Signal references are names. Use a `control` node for a constant operand. Every node evaluates once per output frame, including branches used only for observation. External edges form an acyclic graph. Stateful operators keep their history across device blocks. The scalar samples are float32. Oscillator phase, control interpolation and filter memory use float64. Nonfinite node results become zero in Live and increment `nonfinite_frames` once per affected output frame. Batch rejects that render.

A graph supports up to 1,024 nodes, 256 channels per port, 256 outputs, 4,194,304 total delay frames and 1,000,000 control events. A Live request must fit in 16 MiB of UTF-8. Each session accepts up to 65,536 edits totaling 16 MiB of command text, including seeks and replacements. The controller rejects edits exceeding either budget before queueing them. Reads and status requests remain available. The separate `airlathe-audio process` command accepts up to 64 MiB of JSON including edits. Each Batch patch signal and each preloaded file input has a 512 MiB decoded limit. Graph size alone cannot guarantee a device deadline.

## Timing and observation

* Frames start at zero on the **output** clock. A step takes effect on its frame. A ramp of N samples advances by 1/N of the transition on its first sample and reaches the target on its Nth. Interrupted ramps begin at the preceding sample's value. Later automation resumes as scheduled. At one frame, the last queued set wins over static automation.
* Pass `wait=False` for a Session. Queue up to 256 pending edits in nondecreasing frame order. An acknowledgment contains `id`, `queued` and the requested `frame`. Leave `frame` out for the next available sample when no later change is pending. Schedule explicit edits ahead of the cursor to allow time for IPC and compilation. The controller rejects frames before the last completed block or beyond the timeline. A command overtaken inside a block applies at the next opportunity and increments `late`. An immediate change does not count as late.
* A replacement compiles off the audio thread. New controls seek to the absolute timeline. Oscillator, filter and delay history start fresh. `fade=0` switches directly. The default 128-frame linear crossfade evaluates both graphs and retires the old one through a return queue. Only one swap may be pending or fading. Subsequent sets address the new graph. Use `set` to preserve existing DSP state.
* Request up to 16 distinct tap names at startup. Every replacement must supply them. During a fade they describe the incoming graph before output blending. `read_tap(name, frames)` copies the latest 1–65,536 samples ending at the last completed block, possibly fewer at startup. It returns `node`, `rate`, `start`, `stop` and `samples` for the half-open interval. A stamped circular buffer detects overwrite during a read. Retry if the producer lapped the reader.
* `status()` returns counters during playback. The final report contains them under `graph`. Compare `queued` and `applied` after a stop. `applied` is the last applied command ID and pairs with `last_applied_frame`. Other counters can change independently. `played_frames` advances on completed processing blocks. `blocks`, `total_ns`, `max_ns` and `over_budget` measure output graph work including taps and routing. They exclude device scheduling, disk I/O and sample format conversion. A short final block uses its actual frame count.
* The dry recording is independent. Inspect `gaps`, `monitor_underflow_frames`, `monitor_overflow_frames` and graph counters separately. A successful dry take alone says nothing about monitor alignment. Controllers can query taps while running. Keep the monitor WAV from a file rehearsal for later inspection.

## Save the calculation in Batch

~~~python
import airlathe as ep
graph = ep.describe()["live"]["example"]
graph["nodes"]["hz"]["events"] = [{"frame":12000, "value":330, "ramp":2400}]
project = dict(version=1, rate=48000, frames=48000, output="synth",
               nodes={"synth":dict(op="patch", graph=graph)})
ep.save(project, "synth.json")
run = ep.render("synth.json")
print(run.verify(), run.manifest["environment"]["patch_sha256"])
~~~

Add `"inputs":{"input":"vocal","backing":"band"}` on the patch node to consume two upstream signals. Uncached patch previews run from frame zero through the full timeline. Batch passes the upstream samples directly to the Rust replay code. In the Python interface, the Live executable hash also enters patch recipes. Changing only that executable leaves other branches eligible for reuse.

### Reopen a spontaneous performance

The final report and the take's JSON sidecar include an editable patch at `report["graph"]["patch"]`. The original caller's graph stays unchanged. The controller keeps the edit payloads. The callback records each **actual output frame** in preallocated memory. A late edit therefore replays when heard. Stopping drops any queued edits and static automation beyond the played interval. The report expands the initial output list to the monitor width, including mono broadcasts.

For the file rehearsal above, read the sidecar while the temporary directory still exists. Keep the WAVs, code and project together.

~~~python
import json

report = json.loads((root/"dry.wav.json").read_bytes())
project = ep.performance_project(report, source="dry.wav")
path = ep.save(project, root/"performance.json")
render = ep.render(path, fresh=True)
assert audio.compare(audio.read(root/"mix.wav")[1], render.audio())["equal"]
~~~

To use the patch on a different signal, copy it into a project with the same rate and `played_frames` length. Wire its `inputs` to any needed `input` and `backing` signals. For instance, these edits raise a control, replace the graph during the ramp and adjust the incoming graph on its first frame.

~~~json
[
  {"op":"set","frame":100,"node":"level","value":0.5,"ramp":200},
  {"op":"replace","frame":200,"fade":128,"graph":{"nodes":{"gain":{"op":"control","value":0.1}},"outputs":["gain"]}},
  {"op":"set","frame":200,"node":"gain","value":0.2}
]
~~~

Place this list in the patch's `edits` field. Frames must be nondecreasing. Equal-frame edits execute in list order. A replacement supplies one output or the initial patch width, and the outgoing graph keeps processing through the fade. The next replacement must wait until that fade ends and at least one frame has elapsed. Replaying the same input reproduces the graph's arithmetic. Device timing, dropouts, nonfinite samples and changes to external files or plugin behavior can still change the sound. Check the counters and compare against a recorded monitor where available.

Backing seeks are stored separately in `report["graph"]["seeks"]` in applied order. Use the [transport](transport.md) to reconstruct the backing signal before feeding it to the patch. A seek changes the backing cursor only. Control ramps, delay buffers and the recorded input keep advancing on the output timeline.

## Native protocol

Start `airlathe-audio run` and send one [transport request](transport.md#native-protocol) with `graph`, optional `taps`, `monitor_gain: 0` and `backing_gain: 1`. Mode `perform` requires `frames` and `rate`, accepts an optional `output_device` and has no capture or file sources. Other modes retain their existing source fields. Each message occupies one UTF-8 line. Keep draining stdout. Example subsequent commands follow.

~~~json
{"op":"status"}
{"op":"set","node":"hz","value":330,"frame":24000,"ramp":240}
{"op":"read","node":"wave","frames":1024}
~~~

For a swap send `op` equal to `replace`, the new `graph`, an optional absolute `frame` and an integer `fade`. For a seek send `{"op":"seek","position":0,"frame":48000}` to restart the backing play order at output frame 48000. Omit `frame` for an immediate seek.

Responses are `{"reply":{...}}` or `{"error":"..."}`. A rejected edit leaves the current graph running. Python serializes commands and disables further edits after a 15-second reply timeout. A timed-out edit may still execute. The plain line `stop` requests shutdown. EOF leaves a bounded take running. A final successful report has a top-level `mode` field. A command racing shutdown can miss its reply. Call `wait()` to retrieve the final result.

For file-only processing, `airlathe-audio process` accepts one object with `graph`, `rate`, `frames`, a new `output` WAV path, optional `edits` and optional `input` and `backing` WAV paths matching the rate and frame count exactly. Success returns `rate`, `frames` and `channels`. Discard partial output on error. Batch calls the shared graph code directly.
