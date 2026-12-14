# Project format and processor API

Start with [a complete project](../examples/pulse/project.json) and its [processor source](../examples/pulse/sound.py). `python -m airlathe describe` or `airlathe.describe()` returns the [2020-12 JSON Schema](../airlathe/project.schema.json), callable signatures and capabilities. Use `airlathe.validate(project)` after schema validation. It also checks references, cycles, input names, integer types, host paths and frame ranges. `python -m airlathe check project.json` returns the default dependency order without executing code. File existence, plugin availability, signal layouts and output lengths are render-time checks.

## Editable state

The required fields are `version` (1), positive integer `rate` in Hz, positive integer `frames`, `nodes` keyed by nonempty IDs, and `output` naming one node. Optional `seed` is a nonnegative integer, default 0. Optional `metadata` can hold any JSON value. Project JSON supports up to 128 nested objects and arrays including the outer project object. The Python and standalone interfaces reserve separate space for worker requests. This nesting limit is independent of the number of nodes in a dependency chain. For deeper legacy metadata, keep the original as an attachment or replay with the earlier runtime at `6c7d2cd`. Keep numbers finite. Write frame counts as integers, e.g. `24000`, because the runtime distinguishes them from `24000.0`. Every node produces exactly `frames` samples per channel. Reserve any silence needed for tails.

Each node names its `op`. Its `inputs` map local port names to upstream IDs. Fan out by referencing a node multiple times. Use named ports for sidechains and sends. Put feedback or stateful recurrence inside a processor. The graph must be acyclic even on unused branches. `render(..., targets=["wet", "dry"])` computes only those nodes and their dependencies. The first target becomes the default for `run.audio()` and `run.export(path)`.

`params` holds constants and `automation` maps control names to curves. Each curve has a `mode` of `step` or `linear` and one or more `[frame, value]` points in strictly increasing order. Frames start at zero and end at `frames - 1`. Step changes take effect on the specified frame. Outside the points, the nearest endpoint holds. A curve overrides the corresponding constant for the **whole render**, including before the first point. Insert an explicit point at frame zero to start from another value.

### Keep the producer's work with the project

Use an optional top-level `attachments` map to archive supporting files.
For example, `"attachments":{"producer":"choose.py","guide":"timing/guide.wav"}`
preserves a selection program and a calibration reference. Use nonempty
labels and project-relative file paths. List each file explicitly. An
attached script or second project does not pull in its own dependencies.

`inspect` lists these declarations without opening files. Trusted planning,
preview and rendering require them to exist. A committed render freezes
their bytes in the snapshot and `checkout` restores them. Updating an
attachment alone changes the snapshot and allows unchanged audio to be
reused. Airlathe does not execute attachments or pass them to processors.
Declare any file needed for DSP separately on its node so changes enter the
node's cache key. Sandbox previews omit attachments and use only selected
node dependencies. Review private material before sharing a checkout.

## Python nodes

Add the following node under `nodes` as `ducked`, with upstream nodes `pads` and `pulse`. Save the function beside the project as `duck.py`.

```json
{
  "op": "python",
  "source": "duck.py",
  "inputs": {"signal": "pads", "key": "pulse"},
  "params": {"drive": 3},
  "automation": {"depth": {"mode": "linear", "points": [[0, 0.2], [24000, 0.9]]}},
  "events": [{"frame": 12007, "reset": true}]
}
```

```python
import numpy as np

def process(c):
    side = np.abs(c.inputs["key"]).max(axis=0)
    resets = {e["frame"] for e in c.events if e.get("reset")}
    release = np.exp(-1 / (0.08 * c.rate))
    envelope = np.empty(c.frames)
    peak = 0.0
    for i, level in enumerate(side):
        peak = level if i in resets else max(level, peak * release)
        envelope[i] = peak
    reduction = c.curve("depth", 0.5) * np.tanh(c.params["drive"] * envelope)
    return c.inputs["signal"] * (1 - reduction)
```

On each cache miss the worker executes `source` in a fresh namespace with `__file__` set to the snapshot path and `__name__` set to `"__endpin__"`. Set `function` to select a different callable in the same file. By default it receives one context for the full timeline, including during a preview. Choose the [range contract](incremental.md#writing-a-range-processor) for arbitrary windows or [fixed blocks](checkpoints.md) for explicit state and resumable previews.

For [older v1 projects](../README.md#moving-from-the-former-endpin-runtime), the Batch, monitor and sandbox Python workers reserve `endpin` for Airlathe. An unchanged Glass Orchard source can import `endpin.network`, and `endpin.audio` and `endpin.midi` refer to the same modules as their Airlathe equivalents. Use `airlathe` in new processors. These aliases stay inside the worker. Host scripts and attached producer programs use ordinary Python imports.

| Context | Contract |
| --- | --- |
| `c.name`, `c.rate`, `c.frames` | Node ID, project Hz and exact output length. |
| `c.start`, `c.stop`, `c.project_frames` | Absolute bounds of this call, end exclusive, and total project length. |
| `c.inputs[port]` | Read-only float32 NumPy array shaped `(channels, c.frames)`. Opaque Python processors receive memory maps. Range and block processors may receive array slices assembled from chunks. Copy before mutating. |
| `c.files[alias]` | Snapshot `pathlib.Path` for a declared file. |
| `c.module(alias)` | Load a declared Python file once per processor. This captures the helper source in the snapshot and the node key. Ordinary imports resolve against the worker environment. |
| `c.events` | Stable frame-sorted list of arbitrary JSON objects with required integer `frame`. Fixed blocks see only events within the block. The processor interprets payloads, including [MIDI](midi.md). |
| `c.params`, `c.automation` | Raw mappings. Python params can be structured JSON. Treat all project data as immutable. |
| `c.curve(name, default=0.0)` | Float64 vector of length `c.frames`. Falls back to a numeric param, then the provided default. |
| `c.rng` | NumPy generator seeded from the project seed and node ID. Renaming the node changes the stream. |

Return a finite real array shaped `(channels, frames)` or a mono vector. A block processor returns the pair `(array, state_bytes)`. Results become contiguous little-endian float32 without clipping. For a new layout, stack, slice or matrix-multiply channels in Python. Each output is a single array. Split it downstream to expose separate buses.

## Other nodes

These entries form a node map for a project with at least 24,001 frames. Substitute actual asset and module paths. The plugin entry assumes the [stereo CLAP gain fixture](clap.md) and a stereo WAV.

```json
{
  "dry": {
    "op": "sample", "files": {"audio": "takes/bell.wav"},
    "params": {"start": 13, "offset": 20, "speed": 0.8, "gain": 0.6}
  },
  "wet": {
    "op": "plugin", "path": "C:/audio/gain.clap", "inputs": {"audio": "dry"},
    "automation": {"41": {"mode": "step", "points": [[0, 0.4], [517, 1.2]]}}
  },
  "bus": {
    "op": "mix", "inputs": {"a": "dry", "b": "wet"},
    "params": {"a": 0.2},
    "automation": {"b": {"mode": "linear", "points": [[0, 0], [24000, 0.8]]}}
  }
}
```

* **sample** reads PCM or IEEE float WAV. Destination frame `start + i` reads source frame `offset + i * source_rate * speed / rate` using linear interpolation. Positions outside the file are silent. Defaults are zero for start and offset and one for speed and gain. Set a negative speed and an appropriate offset for reverse playback. Zero speed holds the offset. Pitch follows playback speed. The [persistent session](session.md#playback-rate) shares these position and endpoint rules. Only gain accepts automation. Use a custom processor for band-limited resampling.
* **mix** sums one or more inputs in sorted port order with linear gain controls named after the ports. Unspecified gains are one. Mono broadcasts to match the other channels. All non-mono widths must match. There is no automatic normalization.
* **patch** runs a [Rust signal graph](live.md) from frame zero. Put the graph in `graph` and route upstream nodes to its optional `input` and `backing` ports. Each output entry becomes one channel. Control nodes support static automation. Optional [`edits`](live.md#reopen-a-spontaneous-performance) replay control sets and graph replacements in applied order. The Rust project validator checks the wrapper, names, output references and edit sequence. The graph compiler checks the internal routing, resources and event timeline when executing. In the Python interface, planning a target that depends on a patch requires the release executable so its hash can enter the recipe.
* **plugin** hosts an effect in [Batch mode](design.md#execution-modes) with one graph input named `audio`. Use `airlathe.scan()` to locate binary files and `airlathe.probe(path, index=0)` to inspect a class. Use decimal ID strings without leading zeroes. [CLAP](clap.md) accepts plain values at sample offsets within blocks. Windows x64 VST3 takes normalized values in [0, 1] and splits blocks so each step lands at offset zero. Both support step automation only, in blocks of up to 512 frames. Plugins may smooth or delay the changes internally. Handle latency explicitly. CLAP accepts compatible packed buses or the main port. VST3 requires one matching input and output bus.

Use an absolute module **file** path, including the inner binary for bundles. `index` defaults to zero. The snapshot pins `binary_sha256` and checks an existing pin. Initial `files.state` bytes load before parameter overrides. `run.state("wet")` returns the final opaque state if available. To start a subsequent revision there, write those bytes under the project root and declare the file. A plugin may omit live DSP memory or external samples from state.

### Replaying a performance

A `sample` can use `params.slices` instead of start, offset and speed. Each
`[start, stop, offset]` copies source frames starting at offset into the
half-open project interval. Require matching WAV and project rates, complete
source coverage and ordered disjoint destination intervals. Uncovered frames
are silent. Gain and gain automation still apply. This represents a repeated
or interrupted backing in one node. The planner reports the bounding source
span and the reader loads only the requested slices.

On a `patch` with an input port, optional `input_gaps` lists up to 65,536
ordered disjoint output intervals `[start, stop]`, end exclusive. Supply
silence there and pause consumption of input frames. Backing, controls and
DSP state continue. [Performance replay](transport.md#play-order-and-replay)
uses these fields together with the applied graph edits.

## Reproduction and cache boundaries

Use forward slashes in `source` and `files` values relative to the project file's parent, or `root` for a dict (default working directory). Empty, dot and parent components, backslashes, colons and root `project.json` are reserved. All declared dependencies, even on unused branches, must be available. The worker freezes these files and processor sources in a content-addressed snapshot. Files may be hard-linked across revisions. Never edit inside the store. Use `run.checkout(directory)` for a writable copy. Keep plugins installed separately.

The default store is `.airlathe` in the working directory. `airlathe.open_run(run.path)` reopens the manifest. `run.audio("dry")` returns a read-only array. It memory-maps a single-file signal and assembles a chunked signal in RAM. Use `run.audio("dry", start=a, stop=b)` to read only the requested [interval](revisions.md). The node key includes runtime and platform identity, the core and worker hashes, Python and NumPy versions when applicable, rate, frames, seed, node ID and definition, declared dependency hashes and upstream keys. Metadata changes can create a different snapshot while reusing unchanged signals.

Reuse defaults to on for Python, sample and mix, off for plugins. Set `cache: false` on a node with untracked dependencies or randomness. This gives its consumers new keys too. `fresh=True` bypasses reuse throughout the requested graph. Neither mode captures external packages, environment variables, system time or undeclared files. Pin those inputs separately. Use fresh renders and `airlathe.audio.compare` to test determinism.

Workers contain crashes and apply resource limits. Python and native modules retain the user's filesystem permissions. Execute only trusted projects and plugins.
