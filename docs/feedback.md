# Delayed feedback networks

Use `airlathe.network` inside a [Python processor](format.md) when signals must feed back into one another. The surrounding project still treats the network as one cacheable computation. Inside it, every node can inspect the current slice of its upstream signals or a delayed slice of any signal, including its own.

This processor feeds a stereo signal through a saturating return whose left and right channels swap on every echo. Route a stereo input to the port named `send`.

```python
import numpy as np
from airlathe.network import Node, run

def process(c):
    source = c.inputs["send"]
    delay = max(1, round(0.23 * c.rate))
    feedback = c.curve("feedback", 0.53)

    def excite(span, ports):
        return source[:, span] + feedback[span] * ports["return"]

    def reflect(span, ports):
        return np.tanh(ports["in"][::-1])

    signals = run(c.frames, {
        "drive": Node(2, {"return": ("bounce", delay)}, excite),
        "bounce": Node(2, {"in": "drive"}, reflect),
    })
    return signals["bounce"]
```

## Calling convention

`run(frames, nodes, *, block=512)` returns a dictionary of all signals as float64 arrays shaped `(channels, frames)`. Use positive integers for frames, block and channel counts. A node is `Node(channels, inputs, process)`.

The [Rust scheduler](../core/src/batch/network.rs) validates the routes and chooses the block length and callback order. It preserves v1 ordering, including immediate sources mentioned before their declarations. Python invokes the callbacks and supplies detached NumPy arrays. Direct calls to `run` require the same Rust library as the rest of the Python API.

* In `inputs`, each local port maps to a node name for immediate routing or `(name, delay_frames)` for a nonnegative integer delay. At destination frame `t`, that port reads source frame `t - delay_frames`. Negative source positions yield silence.
* Every directed cycle needs at least one positive delay. The scheduler rejects instantaneous cycles before any callback runs. The shortest positive delay caps the block size so that delayed reads always refer to completed blocks. Within a block, immediate sources run before their consumers.
* `process(span, ports)` receives an absolute Python slice with exclusive stop and a dictionary of detached, read-only arrays. Each input has its source's channel count and `span.stop - span.start` frames. Index local ports directly. Use `span` to slice any full-length source or automation captured by the callback. Return finite real samples of that length and the declared output width. A mono vector is valid. The last block can be short.

All signals remain available in memory until the caller releases them. To expose internal taps to the project, stack the desired signals with `np.vstack` and separate the channels downstream. A one-frame delay calls each node once per frame. For fast short recurrences, fuse the loop into one custom DSP function. The scheduler enforces timing and shape, while stability, gain and tail length remain processor decisions.
