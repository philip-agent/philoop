# Committing incremental revisions

Start from a verified baseline. Use `philoop-render checkout MANIFEST NEW_DIRECTORY`, edit the copy and run `philoop-render plan NEW_DIRECTORY/project.json --base MANIFEST`. Repeat with `render`. Compare with `--fresh` using `philoop-render compare`. For Rust kernels pass `base` to `batch::local::run`. Keep each run in its store until the decision is final.

## What is shared

* The store keeps a single NPY file for signals up to one second long. Longer signals use consecutive one-second chunks, including a possible shorter last chunk. A chunk contains all its channels in channel-major little-endian float32 order. The file name is the SHA-256 of the raw bytes. Identical chunks can be shared within and across nodes, branches and jobs in one store. A concurrent publisher verifies the winner's bytes.
* Each retained object's `meta.json` and its run entry contain `chunks.frames` and an ordered `chunks.hashes` list for the segmented format. The whole signal hash covers the same canonical NPY stream as the single-file format. On POSIX filesystems without hard links, publication falls back to the single-file format and records `storage.chunk_fallbacks`. Checkpoint and final plugin state files belong to the individual object. New runs do not require the previous manifest to remain available.
* `batch::local::audio(manifest,name,[a,b])` returns a bounded planar Signal. Chunked reads verify the intersecting chunks.
* `philoop-render verify MANIFEST` checks retained audio, inputs, state and checkpoints. Plan and render verify the complete base before creating a destination or writing a snapshot, even with `--fresh`. Collection checks every run before retiring any. They validate the same retained audio, state, checkpoints, graph, inputs, environment, retention and recipe bindings. Small signals and stores without hardlinks may use a single NPY file. A changed runtime can require recomputation.
* `manifest.storage.audio_bytes` counts newly published audio payloads. `reused_audio_bytes` counts bytes shared during chunk publication, excluding whole-object cache hits. `checkpoint_bytes` counts newly stored processor states. The planner reports logical signal lengths before deduplication. Use [inventory](storage.md) for actual file lengths, including headers and manifests.

## What is recomputed

Supply `--base MANIFEST` or a manifest path to use a proven prefix of a changed, previously retained signal. The same [causality checks](checkpoints.md) apply to previews and commits. Runtime, file, timeline, seed and processor definition changes can invalidate a prefix. Volatile nodes and their dependents cannot supply one. A processor must honor its declared range, event and state contracts.

* A range processor starts early enough to cover its declared history. The old prefix replaces that overlap. A mix can recompute only its suffix when its own settings are unchanged and an upstream edit has a known earliest effect.
* A [block processor](checkpoints.md) resumes from a verified checkpoint before the earliest affected block, accounting for lookahead. Philoop copies earlier authenticated states into a new independent checkpoint file. The remaining blocks generate new states. Missing eligible checkpoints cause a full computation. Corrupted referenced data stops publication.
* Other processors compute from frame zero. This includes native effects, Rust patches and kernels without a range or block contract. Sharing equal chunks still works after full recomputation. Whole-object hits come from the destination store. A separate source store can supply a prefix but does not automatically import every unchanged object.
* `--fresh` bypasses DSP and checkpoint reuse. Even a fresh render can share equal physical chunks. Use another empty store for an independent reference.

Inspect `computed_frames` and optional `resume` on each committed node. The `frame` is the first newly computed frame, and `prefix` is the number of prior output frames retained. For range processors the difference is the overlap. The planner's `span` describes DSP work. Restoring, analyzing, hashing and publishing a complete revision can still touch the entire signal. This implementation optimizes disk growth and processor work, with full-length contiguous buffers still required in parts of the renderer.

Use `philoop-render collect` to review unused files. [Collection and budgets](storage.md) explains which content survives after you explicitly retire a run.
