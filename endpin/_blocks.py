"""Execute one worker-local Python processor on a fixed absolute grid."""

import sys
from bisect import bisect_left
from contextlib import contextmanager

import numpy as np


@contextmanager
def processor(name, node, root, project, *, start=0, state=b"", width=None):
    """Prepare one processor and keep its state across successive blocks."""
    from .engine import Context, convert

    # Load code once. Never rely on persistent module globals, memoized values or
    # prior RNG draws for continuation. Only explicit state crosses a restart.
    spec = dict(node)
    events = sorted(spec.pop("events", []), key=lambda e: e["frame"])
    times = [e["frame"] for e in events]
    pos = bisect_left(times, start)
    memo = {}
    config = root, project["rate"], project["frames"], project.get("seed", 0)
    loader = Context(name, spec, {}, *config)

    def run(a, b, current, future):
        nonlocal state, pos, width
        c = Context(name, spec, current, *config, start=a, stop=b)
        # Monitor chains interleave several processors in the same worker.
        c._modules, c._curves = loader._modules, loader._curves
        sys.modules.update(c._modules)
        c.future, c.state, c.memo = future, state, memo
        end = bisect_left(times, b, pos)
        c.events, pos = events[pos:end], end
        result = fn(c)
        if not isinstance(result, tuple) or len(result) != 2 or type(result[1]) is not bytes:
            raise ValueError(f"{name}: block processor must return (audio, state_bytes)")
        signal, state = result
        data = convert(signal, name, b-a, node["capabilities"].get("channels"))
        if width is None:
            width = len(data)
        if len(data) != width:
            raise ValueError(f"{name}: block output width changed at {a}")
        return data, state

    try:
        module = loader._load(root / node["source"], "__endpin__")
        fn = getattr(module, node.get("function", "process"))
        yield run
    finally:
        loader._unload()


def process(name, node, inputs, root, project, start, stop, *, state=b"", writer=None, width=None):
    """Return float32 output for aligned [start, stop), consuming additional future inputs."""
    caps = node["capabilities"]
    block = caps["block"]
    step = block * caps.get("checkpoint_every", 0)
    lookahead = caps.get("lookahead", 0)
    total = project["frames"]
    if start % block or (stop < total and stop % block):
        raise ValueError(f"{name}: unaligned processor interval")
    if any(x.shape[1] != min(total, stop + lookahead) - start for x in inputs.values()):
        raise ValueError(f"{name}: block input interval lacks required context")
    output = None
    with processor(name, node, root, project, start=start, state=state, width=width) as run:
        for a in range(start, stop, block):
            b = min(stop, a + block)
            current = {k: v[:, a-start:b-start] for k, v in inputs.items()}
            future = {k: v[:, b-start:b-start+lookahead] for k, v in inputs.items()}
            data, state = run(a, b, current, future)
            if output is None:
                output = np.empty((len(data), stop-start), dtype="<f4")
            output[:, a-start:b-start] = data
            if writer is not None and step and b < total and b % step == 0:
                writer.save(b, state)
    return output
