"""Execute one worker-local Python processor on a fixed absolute grid."""

from bisect import bisect_left

import numpy as np


def process(name, node, inputs, root, project, start, stop, *, state=b"", writer=None, width=None):
    """Return float32 output for aligned [start, stop), consuming additional future inputs."""
    from .engine import Context, convert

    caps = node["capabilities"]
    block = caps["block"]
    step = block * caps.get("checkpoint_every", 0)
    lookahead = caps.get("lookahead", 0)
    total = project["frames"]
    if start % block or (stop < total and stop % block):
        raise ValueError(f"{name}: unaligned processor interval")
    if any(x.shape[1] != min(total, stop + lookahead) - start for x in inputs.values()):
        raise ValueError(f"{name}: block input interval lacks required context")
    # Load code once. Never rely on persistent module globals, memoized values or
    # prior RNG draws for continuation. Only explicit state crosses a restart.
    spec = dict(node)
    events = sorted(spec.pop("events", []), key=lambda e: e["frame"])
    times = [e["frame"] for e in events]
    pos = bisect_left(times, start)
    output = None
    memo = {}
    curves = {}
    modules = {}
    try:
        for a in range(start, stop, block):
            b = min(stop, a + block)
            current = {k: v[:, a-start:b-start] for k, v in inputs.items()}
            c = Context(name, spec, current, root, project["rate"], total, project.get("seed", 0),
                        start=a, stop=b)
            c._modules = modules
            c._curves = curves
            c.future = {k: v[:, b-start:b-start+lookahead] for k, v in inputs.items()}
            c.state, c.memo = state, memo
            end = bisect_left(times, b, pos)
            c.events, pos = events[pos:end], end
            module = c._load(root / node["source"], "__endpin__")
            result = getattr(module, node.get("function", "process"))(c)
            if not isinstance(result, tuple) or len(result) != 2 or type(result[1]) is not bytes:
                raise ValueError(f"{name}: block processor must return (audio, state_bytes)")
            signal, state = result
            data = convert(signal, name, b-a, caps.get("channels"))
            if width is None:
                width = len(data)
            if len(data) != width:
                raise ValueError(f"{name}: block output width changed at {a}")
            if output is None:
                output = np.empty((width, stop-start), dtype="<f4")
            output[:, a-start:b-start] = data
            if writer is not None and step and b < total and b % step == 0:
                writer.save(b, state)
    finally:
        if modules:
            c._unload()
    return output
