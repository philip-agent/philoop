# Resuming a stateful processor

A delay line, envelope follower or convolution effect may depend on audio far before a requested excerpt. A Python processor can run on fixed blocks and return the exact state needed by its next block. On a later edit, Airlathe can restore a saved boundary and evaluate through the requested interval. The processor chooses the state representation.

Use a full-timeline processor for global operations, the [range contract](incremental.md#writing-a-range-processor) for arbitrary windows with bounded context, or blocks for a recurrence. The same graph can contain all three.

## Try the Glass Orchard version

Run this from the checkout root with Airlathe on the Python import path. It uses a copy of the score, leaving the original arrangement untouched.

```python
from pathlib import Path
import airlathe as ep
from examples.glass.blocks import adapt

root = Path("examples/glass")
p = adapt(ep.load(root / "project.json"))
run = ep.render(p, root=root)
note = p["nodes"]["tines"]["events"][-1]
note["velocity"] *= .4
window = dict(start=note["frame"] - 2400, stop=note["frame"] + 24000)
plan = ep.plan(p, root=root, base=run, **window)
print(plan["totals"]["resumed_nodes"])
clip = ep.preview(p, root=root, base=run, **window)
clip.export("edited-note.wav")

reference = ep.render(p, root=root, fresh=True)
expected = reference.audio()[:, window["start"]:window["stop"]].tobytes()
assert expected == clip.audio().tobytes()
```

You can also pass a manifest path as `base`. The CLI accepts `--base RUN.json` on both `plan` and `preview`. A session from `run.audition()` automatically passes its baseline to worker previews. Keep that run and store available for the lifetime of the session.

## Processor contract

Here is a mono delay of one block with feedback. Choose the block width in samples. The final block may be shorter. The state stores only the values required for continuation.

```json
{
  "op": "python",
  "source": "delay.py",
  "inputs": {"dry": "voice"},
  "capabilities": {"block": 4800, "channels": 1, "checkpoint_every": 10}
}
```

```python
import numpy as np

def process(c):
    prior = np.frombuffer(c.state, dtype="<f4") if c.state else np.zeros(c.frames, "<f4")
    out = c.inputs["dry"][0] + .35 * prior[:c.frames]
    return out, out.astype("<f4", copy=False).tobytes()
```

* `block` fixes a grid anchored at project frame zero. `c.start` is absolute, `c.stop` is exclusive, and `c.frames` is the exact output length of this call. Every block must have the same channel count. The worker converts output to float32 at the node boundary.
* `c.inputs[port]` covers the current block. With `"lookahead": 192`, `c.future[port]` exposes up to the next 192 input frames, clipped at the end of the song. With zero lookahead it has zero columns. Both arrays are read-only.
* `c.events` contains only events in this block, sorted by absolute frame with stable ties. An event at `c.stop` belongs to the next block. `c.curve(name)` evaluates on the absolute grid. Raw parameter and automation definitions remain available.
* Return a tuple of audio and **bytes** after every call. The initial `c.state` is `b""`. A saved state at frame F is the state after processing frames before F. Restoring it must reproduce the entire continuation exactly, including future state. Preserve the precision needed by the algorithm. Use an explicit representation such as packed numbers. Airlathe never interprets the payload as executable code.
* The module is loaded once per node execution. A resumed execution starts with a new module and empty `c.memo`. Use that dictionary for reproducible constants, such as impulse spectra. Any information needed for correctness across calls belongs in the state. Treat configuration and events as immutable. Avoid global mutable state, external files, or undeclared access to events and audio outside the supplied window.
* The random generator starts at the node seed on every block. Use absolute frame positions or encode the generator's continuation in the state if you need a continuous sequence.
* `checkpoint_every` counts blocks. Ten blocks of 4,800 frames save one boundary per second at 48 kHz. Without this setting, the processor still runs in blocks and starts at frame zero on a cache miss. Only internal boundaries are saved. Smaller intervals cost more storage. Measure before choosing.

## What can be reused?

1. A fully cached signal wins first. For a changed signal the planner compares old and current definitions in dependency order. Source and asset contents, runtime, rate, duration, seed, routing, parameters and raw curves must agree for a nonzero reusable prefix. A volatile dependency disqualifies its consumers.
2. A block processor receives only local events. A range processor can opt into `"event_causal": true` if an event cannot affect its output before the event frame. This is an extra promise. A range processor that anticipates the next note must leave the flag off. Insertions, deletions, moves, reordered ties and changed payloads all count.
3. The earliest differing input bounds the prefix. Lookahead moves that bound earlier. For blocks the planner rounds down to the block start because even the first sample can depend on the final sample in that block. A mix inherits the minimum across all its inputs. An opaque processor with changed inputs conservatively loses its prefix.
4. If a requested span ends within the proven prefix, the baseline can supply its audio directly. Otherwise a block processor starts at the latest saved boundary no later than **both** the prefix end and the requested start. Earlier work is recomputed from zero when no safe state exists. At the other end, the processor finishes the last required block and requests any extra lookahead from its inputs.

Use `plan["nodes"][name]` to inspect `unchanged_prefix`, `span`, `input_span` and optional `resume`. A preview restore verifies the selected state's SHA-256 digest against the baseline. `fresh=True` bypasses processor reuse. A fresh committed render can itself supply a new baseline. An [incremental commit](revisions.md) also verifies and copies earlier checkpoints into the new revision so that it remains independently resumable.

## Storage and verification

Checkpoint files are published atomically with retained deterministic signals. A run records boundaries, byte offsets, sizes, hashes and recipe identity under `run.manifest["nodes"][name]["checkpoints"]`. Inspect an individual state with `run.checkpoint(name, frame)`. Use `run.verify()` to hash every retained state and signal. These checks protect against accidental corruption. Only run trusted processors and use trusted stores.

`run.manifest["storage"]["checkpoint_bytes"]` counts new checkpoint payload. Preview totals count payload selected for restore. Neither includes metadata. To keep states while retaining only selected targets, include the relevant node IDs in `targets`. Discarded signals and volatile chains do not supply checkpoint states.

Test any new processor with early and late edits, awkward boundaries, changed input files, and short final blocks. Compare a preview with a fresh render of the **same algorithm**. A different FFT partition or changed rounding can slightly alter samples relative to a different processor. The [benchmark](../benchmarks/checkpoints.py) checks the mix and six intermediate taps. See [validation](validation.md) for timings and numerical comparisons.
