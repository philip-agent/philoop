# Resuming a stateful Rust kernel

For `batch::local::run` declare `"capabilities":{"block":512,"checkpoint_every":8,"lookahead":2}` on a `kernel`. Process on a fixed grid from zero. Return a Signal with `stop-start` frames. The last block can be short. Inputs contain the current block. `future` supplies up to two following frames per input in this example, and is empty at the end. Events are local with stable ties. Read and replace `state` bytes for each block. Initial state is empty. Include all history needed to resume independently of prior calls, and keep a stable output width.

Use the [accumulator](../core/tests/author.rs) for a small numerical reference. It tests a lookahead across a boundary, staggered edits, sparse reads, cache-independent comparison and saved bytes. [More regression cases](../core/src/batch/tests/checkpoints.rs) cover corrupted state and changed dependencies. The [stage API](processors.md) also supports explicit in-memory state capture for compiled DSP.

Both `Block.events` and `Block.node["events"]` contain exactly the events in
`[start,stop)` in frame order. Equal-frame events retain their authored order.
The project and checkout retain the complete original list. Older local
renders let kernels see future events through the node. The `block_events`
environment stamp prevents reuse of those signals and checkpoints. Re-render
them with the corrected producer before making further edits.

## What can be reused?

1. A fully cached signal wins first. For a changed signal the planner compares old and current definitions in dependency order. Source and asset contents, runtime, rate, duration, seed, routing, parameters and raw curves must agree for a nonzero reusable prefix. A volatile dependency disqualifies its consumers.
2. A block processor receives only local events. A range processor can opt into `"event_causal": true` if an event cannot affect its output before the event frame. This is an extra promise. A range processor that anticipates the next note must leave the flag off. Insertions, deletions, moves, reordered ties and changed payloads all count.
3. The earliest differing input bounds the prefix. Lookahead moves that bound earlier. For blocks the planner rounds down to the block start because even the first sample can depend on the final sample in that block. A mix inherits the minimum across all its inputs. An opaque processor with changed inputs conservatively loses its prefix.
4. If a requested span ends within the proven prefix, the baseline can supply its audio directly. Otherwise a block processor starts at the latest saved boundary no later than **both** the prefix end and the requested start. Earlier work is recomputed from zero when no safe state exists. At the other end, the processor finishes the last required block and requests any extra lookahead from its inputs.

Use `plan["nodes"][name]` to inspect `unchanged_prefix`, `span`, `input_span` and optional `resume`. A preview restore verifies the selected state's SHA-256 digest against the baseline. `fresh:true` bypasses processor reuse. A fresh committed render can itself supply a new baseline. An [incremental commit](revisions.md) also verifies and copies earlier checkpoints into the new revision so that it remains independently resumable.

## Storage and verification

Checkpoint files are published atomically with retained deterministic signals. A run records boundaries, byte offsets, sizes, hashes and recipe identity under `manifest["nodes"][name]["checkpoints"]`. Inspect an individual state with `batch::local::state(path,name,Some(frame))?`. Use `philoop-render verify MANIFEST` to hash every retained state and signal. These checks protect against accidental corruption. Only run trusted processors and use trusted stores.

`manifest["storage"]["checkpoint_bytes"]` counts new checkpoint payload. Preview totals count payload selected for restore. Neither includes metadata. To keep states while retaining only selected targets, include the relevant node IDs in `targets`. Discarded signals and volatile chains do not supply checkpoint states.

Test any new processor with early and late edits, awkward boundaries, changed input files, and short final blocks. Compare a preview with a fresh render of the **same algorithm**. A different FFT partition or changed rounding can slightly alter samples relative to a different processor. See [validation](validation.md).
