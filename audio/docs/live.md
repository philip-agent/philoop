# One signal graph for Live and Batch

Begin with [the editable FM network](../examples/live.json). The [file rehearsal](../examples/takes.rs) adds absolute pitch, envelope and modulation events. It compares two block sizes with an independently rendered Batch project and preserves a new dry performance.

## Signal contract

The [JSON Schema](../schema/project.schema.json) defines `$defs.graph` and `$defs.patch`. Inspect both with `philoop-render describe --section schema`. A graph has exactly two fields, `nodes` and `outputs`. Each key in `nodes` is a unique signal ID of 1–128 UTF-8 bytes. Each output is a signal ID in channel order. Repeating IDs is allowed. Live accepts one ID to broadcast or exactly one per output channel. Batch produces exactly one channel per ID. Use two IDs, possibly repeated, for stereo parity.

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

A graph supports up to 1,024 nodes, 256 channels per port, 256 outputs, 4,194,304 total delay frames and 1,000,000 control events. A Live request must fit in 16 MiB of UTF-8. Each session accepts up to 65,536 edits totaling 16 MiB of command text, including seeks and replacements. The controller rejects edits exceeding either budget before queueing them. Reads and status requests remain available. The separate `philoop-output process` command accepts up to 64 MiB of JSON including edits. Each Batch patch signal and each preloaded file input has a 512 MiB decoded limit. Graph size alone cannot guarantee a device deadline.

## Timing and observation

* Frames start at zero on the **output** clock. A step takes effect on its frame. A ramp of N samples advances by 1/N of the transition on its first sample and reaches the target on its Nth. Interrupted ramps begin at the preceding sample's value. Later automation resumes as scheduled. At one frame, the last queued set wins over static automation.
* Pass `wait:false` with a unique session token. Queue up to 256 pending edits in nondecreasing frame order. An acknowledgment contains `id`, `queued` and the requested `frame`. Leave `frame` out for the next available sample when no later change is pending. Schedule explicit edits ahead of the cursor to allow time for IPC and compilation. The controller rejects frames before the last completed block or beyond the timeline. A command overtaken inside a block applies at the next opportunity and increments `late`. An immediate change does not count as late.
* A replacement compiles off the audio thread. New controls seek to the absolute timeline. Oscillator, filter and delay history start fresh. `fade=0` switches directly. The default 128-frame linear crossfade evaluates both graphs and retires the old one through a return queue. Only one swap may be pending or fading. Subsequent sets address the new graph. Use `set` to preserve existing DSP state.
* Request up to 16 distinct tap names at startup. Every replacement must supply them. During a fade they describe the incoming graph before output blending. The `read` command copies the latest 1–65,536 samples ending at the last completed block, possibly fewer at startup. It returns `node`, `rate`, `start`, `stop` and `samples` for the half-open interval. A stamped circular buffer detects overwrite during a read. Retry if the producer lapped the reader.
* The `status` command returns counters during playback. The final report contains them under `graph`. Compare `queued` and `applied` after a stop. `applied` is the last applied command ID and pairs with `last_applied_frame`. Other counters can change independently. `played_frames` advances on completed processing blocks. `blocks`, `total_ns`, `max_ns` and `over_budget` measure output graph work including taps and routing. They exclude device scheduling, disk I/O and sample format conversion. A short final block uses its actual frame count.
* The dry recording is independent. Inspect `gaps`, `monitor_underflow_frames`, `monitor_overflow_frames`, the device glitch counts `input_xruns` and `output_xruns`, and graph counters separately. A successful dry take alone says nothing about monitor alignment. Controllers can query taps while running. Keep the monitor WAV from a file rehearsal for later inspection.

## Reopen a spontaneous performance

Use `philoop-render request replay.json` with `action` set to `performance_project`, the complete `report` object, and project-relative `source` and `backing` filenames when recorded. This reconstructs applied graph edits, input gaps, monitor effects and backing slices. Archive the original report as an attachment. The compiler rejects missing data, incomplete effects and irrecoverable timing gaps. Keep a monitor reference even when dry capture succeeds.

## Native protocol

Start `philoop-output run` and send one [transport request](transport.md#native-protocol) with `graph`, optional `taps`, `monitor_gain: 0` and `backing_gain: 1`. Mode `perform` requires `frames` and `rate`, accepts an optional `output_device` and has no capture or file sources. Other modes retain their existing source fields. Each message occupies one UTF-8 line. Keep draining stdout. Example subsequent commands follow.

~~~json
{"op":"status"}
{"op":"set","node":"hz","value":330,"frame":24000,"ramp":240}
{"op":"read","node":"wave","frames":1024}
~~~

For a swap send `op` equal to `replace`, the new `graph`, an optional absolute `frame` and an integer `fade`. For a seek send `{"op":"seek","position":0,"frame":48000}` to restart the backing play order at output frame 48000. Omit `frame` for an immediate seek.

Responses are `{"reply":{...}}` or `{"error":"..."}`. A rejected edit leaves the current graph running. The Rust controller serializes commands and disables further edits after a 15-second reply timeout. A timed-out edit may still execute. The plain line `stop` requests shutdown. EOF leaves a bounded take running unless the request sets `stop_on_eof`. A final successful report has a top-level `mode` field. A command racing shutdown can miss its reply. Send `control: "wait"` to retrieve the final result.

For file-only processing, `philoop-output process` accepts one object with `graph`, `rate`, `frames`, a new `output` WAV path, optional `edits` and optional `input` and `backing` WAV paths matching the rate and frame count exactly. Success returns `rate`, `frames` and `channels`. Discard partial output on error. Batch calls the shared graph code directly.
