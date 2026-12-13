# Committing incremental revisions

A committed render is a complete snapshot. Airlathe can share identical audio across snapshots without requiring any changes to project JSON. When a processor declares enough information to resume, passing an earlier run to `render` can also reduce computation.

## Edit a trusted project

Run from a checkout with NumPy installed. This example uses only synthetic inputs. It leaves both revisions in a temporary store until the example exits.

~~~python
from pathlib import Path
import tempfile
import airlathe as ep

with tempfile.TemporaryDirectory() as tmp:
    store = Path(tmp)/"store"
    path = Path("examples/glass/project.json")
    base = ep.render(path, store=store)
    edited = ep.load(path)
    edited["nodes"]["tines"]["events"][-1]["velocity"] *= .8
    options = dict(root=path.parent, store=store, base=base)
    print(ep.plan(edited, **options)["totals"])
    revision = ep.render(edited, **options)
    print(revision.manifest["storage"])
    print(revision.audio(start=47000, stop=49000).shape)
    print(revision.verify(), ep.inventory(store)["bytes"])
~~~

The original Glass Orchard includes whole-song transforms. Run `python benchmarks/revisions.py --quick` for its resumable version, or omit `--quick` for a three-minute comparison against an independent cold render. Add `--original` to measure the full-buffer version. See the [measurements](validation.md#incremental-commits).

The CLI accepts the same baseline for planning and committing. Use the path returned under `manifest` by a previous trusted render.

~~~sh
python -m airlathe plan edited.json --base .airlathe/runs/RUN_ID.json --pretty
python -m airlathe render edited.json --base .airlathe/runs/RUN_ID.json
~~~

## What is shared

* The store keeps a single NumPy file for signals up to one second long. Longer signals use consecutive one-second chunks, including a possible shorter last chunk. A chunk contains all its channels in channel-major little-endian float32 order. The file name is the SHA-256 of the raw bytes. Identical chunks can be shared within and across nodes, branches and jobs in one store. A concurrent publisher verifies the winner's bytes.
* Each retained object's `meta.json` and its run entry contain `chunks.frames` and an ordered `chunks.hashes` list for the segmented format. The whole signal hash covers the same canonical NPY stream as the single-file format. On POSIX filesystems without hard links, publication falls back to the single-file format and records `storage.chunk_fallbacks`. Checkpoint and final plugin state files belong to the individual object. New runs do not require the previous manifest to remain available.
* `run.audio(name, start=a, stop=b)` returns a read-only array covering [a, b). For chunked audio it reads and verifies the intersecting chunks and assembles the requested interval in RAM. Omitting bounds materializes the full signal. Legacy signals use read-only memory maps. Opaque Python processors receive their usual read-only mapping, reassembled temporarily in the worker if needed. A verified audition session reads only the chunks needed for pinned excerpts. Standalone previews can verify the entire cached object before taking a range.
* `run.verify()` checks all retained audio, inputs, state and checkpoint data. Old single-file objects remain readable. Updating the runtime changes recipe keys, so a new render can miss a legacy cache. No migration or destructive rewrite runs on open.
* `manifest.storage.audio_bytes` counts newly published audio payloads. `reused_audio_bytes` counts bytes shared during chunk publication, excluding whole-object cache hits. `checkpoint_bytes` counts newly stored processor states. The planner reports logical signal lengths before deduplication. Use [inventory](storage.md) for actual file lengths, including headers and manifests.

## What is recomputed

Supply `base=run` or a manifest path to use a proven prefix of a changed, previously retained signal. The same [causality checks](checkpoints.md) apply to previews and commits. Runtime, file, timeline, seed and processor definition changes can invalidate a prefix. Volatile nodes and their dependents cannot supply one. A processor must honor its declared range, event and state contracts.

* A range processor starts early enough to cover its declared history. The old prefix replaces that overlap. A mix can recompute only its suffix when its own settings are unchanged and an upstream edit has a known earliest effect.
* A [block processor](checkpoints.md) resumes from a verified checkpoint before the earliest affected block, accounting for lookahead. Airlathe copies earlier authenticated states into a new independent checkpoint file. The remaining blocks generate new states. Missing eligible checkpoints cause a full computation. Corrupted referenced data stops publication.
* Other processors compute from frame zero. This includes native effects, Rust patches and arbitrary Python without a range or block contract. Sharing equal chunks still works after full recomputation. Whole-object hits come from the destination store. A separate source store can supply a prefix but does not automatically import every unchanged object.
* `fresh=True` bypasses DSP and checkpoint reuse. Even a fresh render can share equal physical chunks. Use another empty store for an independent reference.

Inspect `computed_frames` and optional `resume` on each committed node. The `frame` is the first newly computed frame, and `prefix` is the number of prior output frames retained. For range processors the difference is the overlap. The planner's `span` describes DSP work. Restoring, analyzing, hashing and publishing a complete revision can still touch the entire signal. This implementation optimizes disk growth and processor work, with full-length contiguous buffers still required in parts of the renderer.

Use `python -m airlathe collect` to review unused files. [Collection and budgets](storage.md) explains which content survives after you explicitly retire a run.
