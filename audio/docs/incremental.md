# Planning, previews and retained audio

~~~sh
philoop-render plan examples/native.json --start 0 --stop 12000
philoop-render preview examples/native.json --window 0 400 --window 480 1000 --wav a.wav --wav b.wav
~~~

Omit both endpoints to plan a complete render. The planner validates the graph, hashes declared inputs and reads relevant cache metadata. If you supply `--base`, it also [verifies the entire base](revisions.md#what-is-shared), including retained audio, state and checkpoints, even with `--fresh`. It does not run project code, load plugin binaries or write the store. A plan describes the store at inspection time. Workers check hashes on actual cache reads. Concurrent publication or damaged objects may change the outcome.

| Node field | Interpretation |
| --- | --- |
| `action` | `read` uses a cached signal. `compute` runs a processor over its span. `full` marks a preview fallback to the entire timeline. `skip` means a cached downstream result satisfies every request through this node. |
| `requested`, `span` | The combined demand from consumers and the actual interval after adding required context. Fan-out uses the smallest interval covering all demands. A sampler also reports a conservative `source_span` in WAV frames. |
| `unchanged_prefix`, `resume`, `input_span` | With a compatible baseline, the exclusive end of proven identical output, selected checkpoint when available and input frames needed by a block processor including lookahead. |
| `dependencies`, `level` | Work that must precede this step. Nodes at the same level are independent. The current worker executes in dependency order. Use `batch` to run separate projects concurrently. |
| `key`, `reasons` | Deterministic full-object recipe or null for private identities. Miss explanations can identify definition fields, file contents, project timing, environment, or upstream changes. `uncached_inputs` lists dependencies requiring work. With a baseline, `changed_inputs` compares upstream recipes even if a different branch already cached them. |
| `channels`, `audio_bytes` | Output width and logical float32 payload size. A preview counts the node's span. A commit counts the full timeline even when DSP resumes from a checkpoint. An undeclared kernel output width can remain unknown. |

`totals` counts frames per node. `known_audio_bytes` sums known payload sizes and `known_new_audio_bytes` counts predicted new persistent payloads before chunk deduplication. Headers, intermediate allocations, state, inputs and filesystem overhead are separate. See `unknown_channels` for incomplete estimates.

`estimated_process_seconds` scales the uncached baseline's `timing.process` for the same node and operation by the ratio of planned to previously computed frames. It is null when a needed observation is missing. This timing excludes worker startup, publication, post-publication verification and analysis. A resumed commit includes the time to verify and assemble the old prefix and restore or copy checkpoints in its process timing. Those costs, FFTs and event-dependent processors can make the linear estimate inaccurate.

## Compare distant moments

Specify an ordered array of `windows` or repeat `--window`. Overlapping demands share work. Each result clip records its offset in the packed target. Use `batch::local::run` for in-process previews or `batch::iteration::dispatch` with `action: "host_preview"` for disposable jobs. Its callback can read an ephemeral NPY via `batch::read_npy` or export via `batch::export_clips` before returning. Use `host_audition` for repeated edits against verified inputs. See [iteration tests](../src/batch/tests/iteration.rs) for the baseline request and stamp updates.

For several WAVs, give each window its own destination outside the store. `batch::export_clips` checks all paths and finishes encoding every window before publishing the first file. Replacement is atomic per file. If another process locks a later destination, an earlier WAV may already have been replaced. Use fresh paths to preserve the originals.

A `kernel` with `capabilities.range=true` promises equivalence to a crop from a fresh full render. Use `history` and `lookahead` to widen its work interval. Index notes in absolute frames, including notes already sounding at the window start. Use index-addressed random data, and declare `event_causal` only if later events cannot affect earlier output. See [Pulse](../examples/pulse/sound.rs). Stateful code can instead use [fixed blocks](checkpoints.md).

Retention `all` preserves all computed signals, `targets` only named outputs, `metrics` no new retained audio. Preview supports targets and metrics. Compare logical payload estimates against [physical storage](storage.md).
