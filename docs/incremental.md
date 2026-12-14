# Planning, previews and retained signals

Use `plan` to predict work, `preview` to inspect excerpts and `render` to commit a revision. All three accept a JSON path or a project dict plus `root`, a store path and optional named targets. A frame range always means **[start, stop)** in absolute project samples. Each target gets the same requested intervals.

```sh
python -m airlathe describe --section execution --pretty
python -m airlathe plan examples/pulse/project.json --start 39012 --stop 60678 --pretty
python -m airlathe preview examples/pulse/project.json --start 39012 --stop 60678 --wav pulse.wav
python -m airlathe render examples/pulse/project.json --retain targets
```

Each command returns JSON. Repeat `--target` to select taps. Preview WAV export uses the first target. Supply `--base RUN.json` to plan, preview or render to [reuse unchanged prefixes or resume state](checkpoints.md). Use the same `--store` across commands for cache reuse. The store defaults to `.airlathe` in the current directory. See [incremental commits](revisions.md) for logical byte estimates and physical chunk sharing.

## What will this edit cost?

```python
import airlathe as ep

run = ep.render("examples/glass/project.json")
project = ep.load(run.project)
project["nodes"]["print"]["automation"]["out"]["points"][0][1] *= .85
opts = dict(root=run.project.parent, store=run.store, start=480000, stop=576000)
report = ep.plan(project, base=run, **opts)
print(report["totals"], report["levels"])
for name, node in report["nodes"].items():
    print(name, node["action"], node["span"], node["reasons"])
clip = ep.preview(project, base=run, **opts)
print(clip.manifest["stats"]["print"])
```

Omit both endpoints to plan a complete render. The planner validates the graph, hashes declared inputs and reads relevant cache metadata. It does not run project code, load plugin binaries or write the store. A plan describes the store at inspection time. Workers check hashes on actual cache reads. Concurrent publication or damaged objects may change the outcome.

| Node field | Interpretation |
| --- | --- |
| `action` | `read` uses a cached signal. `compute` runs a processor over its span. `full` marks a preview fallback to the entire timeline. `skip` means a cached downstream result satisfies every request through this node. |
| `requested`, `span` | The combined demand from consumers and the actual interval after adding required context. Fan-out uses the smallest interval covering all demands. A sampler also reports a conservative `source_span` in WAV frames. |
| `unchanged_prefix`, `resume`, `input_span` | With a compatible baseline, the exclusive end of proven identical output, selected checkpoint when available and input frames needed by a block processor including lookahead. |
| `dependencies`, `level` | Work that must precede this step. Nodes at the same level are independent. The current worker executes in dependency order. Use `batch` to run separate projects concurrently. |
| `key`, `reasons` | Deterministic full-object recipe or null for private identities. Miss explanations can identify definition fields, file contents, project timing, environment, or upstream changes. `uncached_inputs` lists dependencies requiring work. With a baseline, `changed_inputs` compares upstream recipes even if a different branch already cached them. |
| `channels`, `audio_bytes` | Output width and logical float32 payload size. A preview counts the node's span. A commit counts the full timeline even when DSP resumes from a checkpoint. An undeclared Python output width can remain unknown. |

`totals` counts frames per node. `known_audio_bytes` sums known payload sizes and `known_new_audio_bytes` counts predicted new persistent payloads before chunk deduplication. Headers, intermediate allocations, state, inputs and filesystem overhead are separate. See `unknown_channels` for incomplete estimates.

`estimated_process_seconds` scales the uncached baseline's `timing.process` for the same node and operation by the ratio of planned to previously computed frames. It is null when a needed observation is missing. This timing excludes worker startup, publication, post-publication verification and analysis. A resumed commit includes the time to verify and assemble the old prefix and restore or copy checkpoints in its process timing. Those costs, FFTs and event-dependent processors can make the linear estimate inaccurate.

## Two ways to preview

* **Standalone** `ep.preview(..., start=..., stop=...)` starts a worker with the usual timeout and memory limits. It checks declared input hashes, privately copies dependencies needed by executing Python and plugin nodes, and rechecks directly sampled WAVs after reading. WAV decoding is bounded to needed frames, while integrity checks can still read entire files. Use `fresh=True` to bypass cached objects. A preview never publishes a project, signal, plugin state or run to the store.
* **Repeated edits** use `session = run.audition()` once, then `session.preview(edited_dict, start=..., stop=...)`. The session verifies the run and pins the files in its snapshot. Edits to the original working files are invisible. Use standalone preview for new or changed assets. Rust can read cached nodes and run samples and mixes directly in the caller. The session checks pinned input identity, size and timestamps and rehashes changed files. Rust verifies single-file signals and hashes every chunk that intersects the required span. Keep the store immutable. Use standalone preview for full content checks on cached audio.

A pinned session sends uncached custom code, projects containing plugins, and calls with explicit `timeout` or `memory_mb` through the isolated worker. Local computations run under the caller's limits. The manifest records `execution` and actual `mixer`. Only use trusted projects. Worker isolation contains crashes and does not restrict filesystem access.

Read the executed plan in `clip.manifest["plan"]`, target measurements in `clip.manifest["stats"]`, and read-only float32 arrays with `clip.audio(name)`. Export with `clip.export("excerpt.wav")`. Choose `retain="metrics"` to omit the target arrays. Previews leave no persistent evidence of an edit unless you save the project, export a file or commit the revision.

## Compare distant moments

To examine several echo attacks and hear a longer phrase around one of them, choose the intervals in the caller. Request the dry and processed targets together. Each edit gets one job.

```python
import airlathe as ep

targets = ["voice", "echo"]
run = ep.render("examples/pulse/project.json", targets=targets)
session = run.audition()
edit = ep.load(run.project)
edit["nodes"]["echo"]["params"]["gain"] = 0.07
hits = edit["nodes"]["voice"]["events"]
windows = [(e["frame"] + 9213, e["frame"] + 9453) for e in hits]
windows.append((39012, 60678))
opts = dict(windows=windows, targets=targets)
plan = ep.plan(edit, root=run.project.parent, store=run.store, base=run, **opts)
print(plan["nodes"]["echo"]["spans"], plan["totals"])
clips = session.preview(edit, **opts)
for clip in clips:
    print(clip.manifest["start"], clip.audio("voice").shape, clip.audio("echo").shape)
clips[-1].export("phrase.wav", "echo")
```

Pass a nonempty list or tuple of integer pairs instead of `start` and `stop`. `ep.preview` and `session.preview` return a `PreviewBatch`, even for one window. Index or iterate it to get a `Preview` per request in the original order, including repeats. Each clip has absolute bounds, per-target stats and read-only float32 views into the packed targets. Overlapping clips share storage. Copy a view if it needs to outlive the other audio without keeping that storage. Use `retain="metrics"` to omit all returned audio.

The batch manifest reports the execution mode, wall time, shared plan and a `clips` list. Each entry's `offset` indexes the chronologically packed union of output intervals. For a multi-window plan, `windows` preserves the original requests and each node's `requested` lists merged demands. Its `spans` list shows actual reads or computation after expanding history and lookahead and merging touching or overlapping spans. Sample nodes report corresponding `source_spans`. A node computing a change may also read earlier windows from the baseline under `prefix_reads`. Totals count that work once per planned span. File integrity checks can still read whole files.

A range processor gets a separate context for each remaining span. Gaps never become adjacent samples in its input. A block processor runs continuously from a safe checkpoint or frame zero through the last required block. A full-timeline fallback runs once. Check `clips.manifest["plan"]["totals"]` before assuming a short request implies little work. All windows share the same worker, timeout and memory budget when isolation is required. A failed window fails the job. The next edit starts independently.

The shared Rust CLI accepts repeated `--window START STOP` options on `plan` and `preview`. To export the first target, supply one distinct `--wav` path per window in request order. Native graphs work with the standalone binary. Use the Python launcher for the Pulse processors.

```sh
python -m airlathe preview examples/pulse/project.json --window 9213 9453 --window 39012 60678 --wav hit.wav --wav phrase.wav
```

Run the [eight-echo benchmark](../benchmarks/windows.py) to compare separate, continuous and multi-window previews against a fresh render. See [measurements](validation.md#eight-short-echoes).

## Writing a range processor

Existing Python processors and uncached plugins process the entire project by default. They can still feed a short preview. A Python node may declare an exact range contract like the [Pulse echo](../examples/pulse/project.json).

```json
{"op":"python","source":"sound.py","function":"echo",
 "inputs":{"dry":"voice"},"params":{"gain":0.31},
 "capabilities":{"range":true,"history":13779,"lookahead":0,"channels":2}}
```

The processor promises that cropping its result to the requested frames gives the same audio as a full render. The runtime expands the interval on both sides, clips to project boundaries, recursively requests those inputs and removes the extra context at each consumer. The processor returns **all** `c.frames` samples, including context. `channels` is optional and checked at runtime. The separate `cache` flag governs deterministic reuse. A volatility flag propagates to all consumers.

* `c.start` and `c.stop` are the expanded absolute bounds. `c.frames == c.stop - c.start`. The timeline ends at `c.project_frames`.
* `c.curve(name)` evaluates on this absolute grid. Events retain absolute frames, including events outside the interval. The [Pulse voice](../examples/pulse/sound.py) starts each oscillation at its elapsed phase, including notes already playing at `c.start`.
* The longest Pulse echo tap needs 13,779 previous frames. A request for [39012, 60678) therefore evaluates the source from frame 25233 on a miss. The same rule applies recursively to cascaded effects.
* The seeded RNG restarts at the same seed on each processor call. Use position-based noise or restore the correct sequence yourself. For feedback with explicit state, consider [checkpointed blocks](checkpoints.md). Global normalization and unknown internal state can stay on full fallback.

Check new implementations at edges, one-frame windows, automation boundaries and mid-note offsets. Force both paths to execute the processors.

```python
import airlathe as ep

path = "examples/pulse/project.json"
clip = ep.preview(path, start=39012, stop=60678, fresh=True)
run = ep.render(path, fresh=True)
assert clip.audio().tobytes() == run.audio()[:, 39012:60678].tobytes()
```

## Committing less data

| `render` or `batch` retention | Durable result |
| --- | --- |
| `all` (default) | Snapshot, manifest, all requested nodes and their ancestors, including available plugin state |
| `targets` | Snapshot, manifest and named target signals with their available state |
| `metrics` | Snapshot and manifest with stats, timings and hashes, without new durable signals or final state |

Each run records which nodes it retained. Its `audio` and `state` methods raise `KeyError` for discarded signals even if another run keeps them. `verify()` checks the snapshot and retained objects. Discarded measurements cannot be reverified without recomputing. Retention leaves pre-existing cache entries intact. Private intermediates are eligible for removal after their last consumer. Plugin state required for a later revision must be retained explicitly.

A render's `manifest["storage"]` reports new audio and state payload bytes, cumulative and peak scratch payload, declared input bytes, unique input bytes, newly added and reused asset bytes, and extra copy bytes when hard links are unavailable. Nodes report process, analysis, publication and verification times under `timing`.

The store copies writable original inputs into `assets/<sha256>/data`. Snapshot paths link to those bytes or receive verified copies if linking fails. **Never modify a stored file in place.** Doing so can damage every linked revision. Use `run.checkout(new_directory)` to make independent working copies. Keep old stores intact for old manifests. There is no automatic eviction.

Run [the iteration benchmark](../benchmarks/iteration.py) with `python benchmarks/iteration.py --quick` or omit `--quick` for three minutes of music. See [validation](validation.md) for measured limits.
