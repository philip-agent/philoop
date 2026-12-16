# Project format and processor API

Run `philoop-render describe --section schema` for the [JSON schema](../schema/project.schema.json). `check PROJECT` validates even unused routing. `inspect PROJECT` reports declarations and the canonical project digest without following them. File and layout checks follow at render time.

## Editable state

The required fields are `version` (1), positive integer `rate` in Hz, positive integer `frames`, `nodes` keyed by nonempty IDs, and `output` naming one node. Optional `seed` is a nonnegative integer, default 0. Optional `metadata` can hold any JSON value. Project JSON supports up to 128 nested objects and arrays including the outer project object. The runtime reserves separate space for worker requests. This nesting limit is independent of the number of nodes in a dependency chain. For deeper legacy metadata, keep the original as an attachment or replay with the earlier runtime at `6c7d2cd`. Keep numbers finite. Write frame counts as integers, e.g. `24000`, because the runtime distinguishes them from `24000.0`. Every node produces exactly `frames` samples per channel. Reserve any silence needed for tails.

Each node names its `op`. Its `inputs` map local port names to upstream IDs. Fan out by referencing a node multiple times. Use named ports for sidechains and sends. Put feedback or stateful recurrence inside a processor. The graph must be acyclic even on unused branches. Use `--target wet --target dry` to compute just those branches. The first target is the default export.

`params` holds constants and `automation` maps control names to curves. Each curve has a `mode` of `step` or `linear` and one or more `[frame, value]` points in strictly increasing order. Frames start at zero and end at `frames - 1`. Step changes take effect on the specified frame. Outside the points, the nearest endpoint holds. A curve overrides the corresponding constant for the **whole render**, including before the first point. Insert an explicit point at frame zero to start from another value.

### Keep the producer's work with the project

Use an optional top-level `attachments` map to archive supporting files.
For example, `"attachments":{"producer":"choose.rs","guide":"timing/guide.wav"}`
preserves a selection program and a calibration reference. Use nonempty
labels and project-relative file paths. List each file explicitly. An
attached script or second project does not pull in its own dependencies.

`inspect` lists these declarations without opening files. Trusted planning,
preview and rendering require them to exist. A committed render freezes
their bytes in the snapshot and `checkout` restores them. Updating an
attachment alone changes the snapshot and allows unchanged audio to be
reused. Philoop does not execute attachments or pass them to processors.
Declare any file needed for DSP separately on its node so changes enter the
node's cache key. Sandbox previews omit attachments and use only selected
node dependencies. Review private material before sharing a checkout.

## Registered kernels

The [Pulse score](../examples/pulse/project.json) uses `op: "kernel"`. Supply `source` relative to the project, an optional `function`, arbitrary JSON `params`, `files`, named `inputs`, `automation`, and an `events` array of objects containing integer `frame`. The source is archived and hashed as data. A trusted caller supplies its compiled function to [batch::local::run](../core/src/batch/local.rs). Verify the source matches the binary as in [studio](../examples/studio.rs). Set `kernel_identity` to distinguish external settings or dependencies. Use `cache:false` when they cannot be captured.

The callback receives `Block` and returns `Result<Signal>`. Read planar f32 rows by port, use `curve(key,default)` for f64 controls and `uniform(index)` for deterministic seeded noise. Allocate the exact channel count and `stop-start` frames. Events are stably ordered. Whole and range kernels receive all events. For range, history and state promises see [planning](incremental.md) and [checkpoints](checkpoints.md).

## Archived stages

A `processor` node embeds a complete `stage` object as returned by `processor-build`, with ordered control events. Instruments have no input. Effects take `inputs.audio` (mono broadcast or stereo). Output is stereo. Source, controls and executable remain together. Use `inspect` and independently approve the complete reviewed project identity via `--authorize PROJECT_SHA256` on render or preview. Reapprove after edits. A project cannot grant itself permission. See [processors](processors.md).

For several scores, repeat the flag once per distinct approved digest, in any order.
Use `philoop-render batch a.json b.json --authorize DIGEST_A --authorize DIGEST_B`
or pass an array of digests in the caller's `authorize` field to
`batch::jobs::batch`. Philoop resolves and checks all selected scores before
it starts any render. A missing approval leaves no partial runs. After
approval, independent jobs can still fail individually, for example on a missing WAV.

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
* **patch** runs a [Rust signal graph](live.md) from frame zero. Put the graph in `graph` and route upstream nodes to its optional `input` and `backing` ports. Each output entry becomes one channel. Control nodes support static automation. Optional [`edits`](live.md#reopen-a-spontaneous-performance) replay control sets and graph replacements in applied order. The Rust project validator checks the wrapper, names, output references and edit sequence. The graph compiler checks the internal routing, resources and event timeline when executing.
* **plugin** hosts an effect in [Batch mode](design.md#execution-modes) with one graph input named `audio`. Use `philoop-render scan` to locate binary files and `philoop-render probe MODULE --index 0` to inspect a class. Use decimal ID strings without leading zeroes. [CLAP](clap.md) accepts plain values at sample offsets within blocks. Windows x64 VST3 takes normalized values in [0, 1] and splits blocks so each step lands at offset zero. Both support step automation only, in blocks of up to 512 frames. Plugins may smooth or delay the changes internally. Handle latency explicitly. CLAP accepts compatible packed buses or the main port. VST3 requires one matching input and output bus.

Use an absolute module **file** path, including the inner binary for bundles. `index` defaults to zero. The snapshot pins `binary_sha256` and checks an existing pin. Initial `files.state` bytes load before parameter overrides. `batch::local::state(manifest, "wet", None)?` returns the final opaque state if available. To start a subsequent revision there, write those bytes under the project root and declare the file. A plugin may omit live DSP memory or external samples from state.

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

Use forward slashes in `source` and `files` values relative to the project file's parent, or `root` for a dict (default working directory). Empty, dot and parent components, backslashes, colons and root `project.json` are reserved. All declared dependencies, even on unused branches, must be available. The worker freezes these files and processor sources in a content-addressed snapshot. Files may be hard-linked across revisions. Never edit inside the store. Use `philoop-render checkout MANIFEST DIRECTORY` for a writable copy. Keep plugins installed separately.

Recipes include runtime identity, rate, frames, seed, node identity and definition, declared file hashes and upstream keys. Plugins default to uncached. `--fresh` bypasses reuse. Archive undeclared dependencies separately. Read retained buffers with `batch::local::audio(manifest,name,[start,stop])`. See [storage](storage.md).
