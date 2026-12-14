"""Block processing with explicit sample delays inside a Python processor."""

from collections.abc import Callable, Mapping
from dataclasses import dataclass

import numpy as np

from . import _native
from .audio import planar


@dataclass(frozen=True)
class Node:
    """A processor with a fixed output width and named, optionally delayed inputs."""

    channels: int
    inputs: Mapping[str, str | tuple[str, int]]
    process: Callable[[slice, dict[str, np.ndarray]], np.ndarray]


def _port(source, start, stop):
    """Expose only the requested history, detached from the writable render."""
    if start < 0:
        out = np.zeros((len(source), stop - start), dtype=np.float64)
        if stop > 0:
            out[:, -start:] = source[:, :stop]
    else:
        out = source[:, start:stop]
    return np.frombuffer(out.tobytes(), dtype=np.float64).reshape(out.shape)


def run(frames, nodes, *, block=512):
    """Return float64 [channels, frames] per node. Call process(slice, ports)
    in zero-delay dependency order with read-only, zero-padded input blocks.
    Every cycle needs at least one positive integer delay, in sample frames.
    """
    if type(frames) is not int or type(block) is not int:
        raise ValueError("frames and block must be positive integers")
    if not isinstance(nodes, Mapping):
        raise ValueError("expected a nonempty mapping of nodes")
    # Snapshot the Python callbacks and preserve insertion order across JSON.
    nodes = dict(nodes)
    links = {}
    for name, node in nodes.items():
        if (not isinstance(name, str) or not isinstance(node, Node) or type(node.channels) is not int
                or not isinstance(node.inputs, Mapping) or not callable(node.process)):
            raise ValueError(f"invalid network node {name!r}")
        links[name] = []
        for port, edge in node.inputs.items():
            if isinstance(edge, str):
                edge = (edge, 0)
            if (not isinstance(port, str) or not isinstance(edge, tuple) or len(edge) != 2
                    or not isinstance(edge[0], str) or type(edge[1]) is not int):
                raise ValueError(f"{name}: invalid input {port!r} from {edge!r}")
            links[name].append((port, *edge))
    layout = [(name, node.channels, links[name]) for name, node in nodes.items()]
    plan = _native.invoke(dict(action="network_plan", frames=frames, nodes=layout, block=block))
    block = plan["block"]

    signals = {name: np.empty((node.channels, frames), dtype=np.float64)
               for name, node in nodes.items()}
    for start in range(0, frames, block):
        stop = min(start + block, frames)
        span = slice(start, stop)
        for name in plan["order"]:
            ports = {p: _port(signals[src], start - d, stop - d)
                     for p, src, d in links[name]}
            data = planar(nodes[name].process(span, ports))
            dest = signals[name][:, span]
            if data.shape != dest.shape:
                raise ValueError(f"{name}: expected {dest.shape}, got {data.shape}")
            with np.errstate(over="raise"):
                dest[:] = data
    return signals
