"""Python context and isolated processor callbacks for the Rust runtime."""

import importlib
import platform
import struct
import sys
import types
from contextlib import nullcontext
from pathlib import Path

import numpy as np

from . import _blocks, _mix, audio
from .project import canonical, digest, sha


def backend(path):
    ext = Path(path).suffix.lower()
    if ext not in (".clap", ".vst3"):
        raise ValueError("expected a .clap or .vst3 module")
    return importlib.import_module("airlathe." + ext[1:])


class Context:
    """Public contract for a version-1 Python processor."""

    def __init__(self, name, node, inputs, root, rate, frames, seed, *, start=0, stop=None):
        self.name, self.rate, self.project_frames = name, rate, frames
        self.start, self.stop = start, frames if stop is None else stop
        self.frames = self.stop - self.start
        self.inputs = inputs
        self.files = {k: root / v for k, v in node.get("files", {}).items()}
        self.params = node.get("params", {})
        self.events = sorted(node.get("events", []), key=lambda e: e["frame"])
        self.automation = node.get("automation", {})
        self.rng = np.random.default_rng(int(digest([seed, name])[:32], 16))
        self._modules = {}
        self._curves = {}

    def _load(self, path, name):
        if name not in self._modules:
            module = types.ModuleType(name)
            module.__file__ = str(path)
            self._modules[name] = sys.modules[name] = module
            exec(compile(path.read_bytes(), str(path), "exec"), vars(module))
        return self._modules[name]

    def module(self, alias):
        """Load a Python helper declared under files, once per processor, from the snapshot."""
        return self._load(self.files[alias], "__endpin_" + digest(alias))

    def _unload(self):
        for name in self._modules:
            sys.modules.pop(name, None)

    def curve(self, name, default=0.0):
        """Float64 values. Clamp to endpoint values before the first and after the last."""
        curve = self.automation.get(name)
        if curve is None:
            return np.full(self.frames, self.params.get(name, default), dtype=np.float64)
        if name not in self._curves:
            frames, values = zip(*curve["points"])
            knots = np.asarray(frames, dtype=float if curve["mode"] == "linear" else None)
            self._curves[name] = knots, np.asarray(values, dtype=float)
        frames, values = self._curves[name]
        t = np.arange(self.start, self.stop)
        if curve["mode"] == "linear":
            return np.interp(t, frames, values)
        return values[np.maximum(0, np.searchsorted(frames, t, "right")-1)]


def plugin_changes(c):
    """Flatten constants and held step curves onto the absolute sample clock."""
    changes = [(0, int(k), v) for k, v in c.params.items() if k not in c.automation]
    for key, curve in c.automation.items():
        points = curve["points"]
        if points[0][0]:
            changes.append((0, int(key), points[0][1]))
        changes.extend((frame, int(key), value) for frame, value in points)
    return sorted(changes)


def environment():
    """Report worker identity, or compute the expected identity before a run."""
    pkg = Path(__file__).parent
    files = list(pkg.glob("*.py"))
    dll = pkg.parent / "native" / "airlathe_vst3.dll"
    if dll.is_file():
        files.append(dll)
    from ._native import library
    mix = _mix.identity()
    _, core = library()
    env = dict(python=sys.version, numpy=np.__version__, system=platform.platform(), mix=mix, core_sha256=core,
               machine=platform.machine(), runtime=digest({f.name: sha(f) for f in files}))
    if dll.is_file():
        env["vst3_sha256"] = sha(dll)
    return env


def convert(signal, name, frames, channels):
    a = audio.planar(signal)
    if a.shape[1] != frames:
        raise ValueError(f"expected {frames} frames, got {a.shape[1]}")
    if channels is not None and a.shape[0] != channels:
        raise ValueError(f"{name}: output width differs from declared channels")
    return audio.planar(np.ascontiguousarray(a, dtype="<f4"))


class _States:
    """Hand checkpoint bytes to Rust in grid order. Rust owns frame numbers and hashes."""

    def __init__(self, stream):
        self.stream = stream

    def save(self, frame, state):
        self.stream.write(struct.pack("<Q", len(state)))
        self.stream.write(state)


def _range(task, root, inputs, a, b):
    name, node = task["name"], task["node"]
    c = Context(name, node, inputs, root, task["rate"], task["frames"], task["seed"],
                start=a, stop=b)
    if node["op"] == "python":
        try:
            module = c._load(root / node["source"], "__endpin__")
            signal = getattr(module, node.get("function", "process"))(c)
        finally:
            c._unload()
    elif node["op"] == "mix":
        signal = _mix.Mixer(reference=True)(c)
    else:
        raise ValueError("unexpected worker operation")
    return convert(signal, name, b-a, node.get("capabilities", {}).get("channels"))


def processor(task):
    """One custom node. Read-only memory maps stay valid for the entire call."""
    name, node = task["name"], task["node"]
    root, tmp = Path(task["root"]), Path(task["directory"])
    a, b = task["start"], task["stop"]
    signals = {k: np.load(path, mmap_mode="r", allow_pickle=False)
               for k, path in task["inputs"].items()}
    caps = node.get("capabilities", {})
    lookahead = caps.get("lookahead", 0) if "block" in caps else 0
    spans = task.get("spans")
    expected = sum(hi-lo for lo, hi in spans) if spans else min(task["frames"], b + lookahead) - a
    if any(x.ndim != 2 or x.dtype != "<f4" or x.shape[1] != expected for x in signals.values()):
        raise ValueError("invalid processor input layout")
    inputs = {port: signals[src] for port, src in node.get("inputs", {}).items()}
    if "block" in caps:
        carry = (tmp / "carry").read_bytes() if a else b""
        with ((tmp / "states").open("wb") if task["save"] else nullcontext()) as stream:
            data = _blocks.process(name, node, inputs, root, task, a, b, state=carry,
                                   writer=_States(stream) if stream else None, width=task["width"])
    elif spans:
        # Files pack disjoint spans consecutively. Each invocation gets a
        # fresh context, namespace and absolute clock, never a spliced input.
        at = 0
        for lo, hi in spans:
            end = at + hi - lo
            section = {port: x[:, at:end] for port, x in inputs.items()}
            part = _range(task, root, section, lo, hi)
            if at == 0:
                data = np.empty((len(part), expected), dtype="<f4")
            elif len(part) != len(data):
                raise ValueError(f"{name}: changed layout across preview windows")
            data[:, at:end] = part
            at = end
    else:
        data = _range(task, root, inputs, a, b)
    np.save(tmp / "output.npy", data, allow_pickle=False)
    (tmp / "output.json").write_bytes(canonical(dict(channels=len(data))))
