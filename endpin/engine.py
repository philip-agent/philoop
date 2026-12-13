"""Full-buffer execution backend. Only imported inside a disposable worker."""

import importlib
import platform
import sys
import tempfile
import time
import types
import uuid
from pathlib import Path

import numpy as np

from . import audio
from .project import canonical, dependencies, digest, publish, sha, snapshot, validate


def backend(path):
    ext = Path(path).suffix.lower()
    if ext not in (".clap", ".vst3"):
        raise ValueError("expected a .clap or .vst3 module")
    return importlib.import_module("endpin." + ext[1:])


class Context:
    """Public contract for a version-1 Python processor."""

    def __init__(self, name, node, inputs, root, rate, frames, seed):
        self.name, self.rate, self.frames = name, rate, frames
        self.inputs = inputs
        self.files = {k: root / v for k, v in node.get("files", {}).items()}
        self.params = node.get("params", {})
        self.events = sorted(node.get("events", []), key=lambda e: e["frame"])
        self.automation = node.get("automation", {})
        self.rng = np.random.default_rng(int(digest([seed, name])[:32], 16))
        self._modules = {}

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

    def curve(self, name, default=0.0):
        """Float64 values. Clamp to endpoint values before the first and after the last."""
        curve = self.automation.get(name)
        if curve is None:
            return np.full(self.frames, self.params.get(name, default), dtype=np.float64)
        frames, values = zip(*curve["points"])
        t = np.arange(self.frames)
        if curve["mode"] == "linear":
            return np.interp(t, frames, values)
        return np.asarray(values, dtype=float)[np.maximum(0, np.searchsorted(frames, t, "right")-1)]


def _sample(c):
    rate, a = audio.read(c.files["audio"])
    out = np.zeros((len(a), c.frames), dtype=float)
    start = c.params.get("start", 0)
    if start < c.frames:
        # Multiply before dividing so integer source positions at a rate boundary
        # stay exact. A rounding error beyond the final index produces a dropout.
        offset = c.params.get("offset", 0)
        stride = c.params.get("speed", 1)
        indices = offset + np.arange(c.frames-start, dtype=float)*rate*stride/c.rate
        eps = 4*np.spacing(float(max(a.shape[1], offset)))
        indices[np.abs(indices) <= eps] = 0
        indices[np.abs(indices-(a.shape[1]-1)) <= eps] = a.shape[1]-1
        pos = np.arange(a.shape[1])
        for channel, source in enumerate(a):
            out[channel, start:] = np.interp(indices, pos, source, left=0, right=0)
    return out * c.curve("gain", 1)


def _process(c, node, root):
    op = node["op"]
    if op == "python":
        code = root / node["source"]
        try:
            module = c._load(code, "__endpin__")
            fn = getattr(module, node.get("function", "process"))
            return fn(c), None
        finally:
            for name in c._modules:
                sys.modules.pop(name, None)
    if op == "sample":
        return _sample(c), None
    if op == "mix":
        widths = {len(x) for x in c.inputs.values()} - {1}
        if len(widths) > 1:
            raise ValueError("mix expects matched channels or mono, map channels in code")
        out = np.zeros((max(widths or {1}), c.frames), dtype=float)
        for port, signal in sorted(c.inputs.items()):
            out += signal * c.curve(port, 1)
        return out, None
    if op == "plugin":
        changes = [(0, int(k), v) for k, v in c.params.items() if k not in c.automation]
        for key, curve in c.automation.items():
            points = curve["points"]
            if points[0][0]:
                changes.append((0, int(key), points[0][1]))
            changes.extend((frame, int(key), value) for frame, value in points)
        state = c.files["state"].read_bytes() if "state" in c.files else None
        return backend(node["path"]).process(node["path"], node.get("index", 0),
                                             c.inputs["audio"], c.rate, sorted(changes), state)
    raise ValueError(op)


def environment():
    pkg = Path(__file__).parent
    files = list(pkg.glob("*.py"))
    dll = pkg.parent / "native" / "endpin_vst3.dll"
    if dll.is_file():
        files.append(dll)
    return dict(python=sys.version, numpy=np.__version__, system=platform.platform(),
                machine=platform.machine(), runtime=digest({f.name: sha(f) for f in files}))


def _verified(folder):
    import json
    meta = json.loads((folder / "meta.json").read_bytes())
    for filename, key in [("audio.npy", "sha256"), ("state.bin", "state_sha256")]:
        if key in meta and sha(folder / filename) != meta[key]:
            raise ValueError(f"corrupt object: {folder}. Move it aside before retrying")
    return meta


def execute(job, project, root, store, targets, fresh):
    order = validate(project, targets)
    store = Path(store)
    (job / "stage").write_text("snapshot", encoding="utf8")
    key, hashes = snapshot(project, Path(root), store)
    source = store / "projects" / key
    env = environment()
    rate, frames, seed = project["rate"], project["frames"], project.get("seed", 0)
    objects = store / "objects"
    objects.mkdir(exist_ok=True)
    results = {}
    for name in order:
        start = time.perf_counter()
        (job / "stage").write_text(f"node {name}", encoding="utf8")
        node = project["nodes"][name]
        links = {p: results[k]["key"] for p, k in node.get("inputs", {}).items()}
        files = {f: hashes[f] for f in dependencies(node)}
        reusable = node.get("cache", node["op"] != "plugin") and not fresh
        token = None if reusable else uuid.uuid4().hex
        identity = digest([env, rate, frames, seed, name, node, links, files, token])
        folder = objects / identity
        hit = folder.is_dir()
        if not hit:
            inputs = {port: np.load(objects / src / "audio.npy", mmap_mode="r", allow_pickle=False)
                      for port, src in links.items()}
            c = Context(name, node, inputs, source, rate, frames, seed)
            signal, state = _process(c, node, source)
            a = audio.planar(signal)
            if a.shape[1] != frames:
                raise ValueError(f"expected {frames} frames, got {a.shape[1]}")
            a = audio.planar(np.ascontiguousarray(a, dtype="<f4"))
            with tempfile.TemporaryDirectory(dir=objects) as directory:
                tmp = Path(directory)
                np.save(tmp / "audio.npy", a, allow_pickle=False)
                meta = dict(sha256=sha(tmp / "audio.npy"), stats=audio.analyze(a, rate))
                if state is not None:
                    (tmp / "state.bin").write_bytes(state)
                    meta["state_sha256"] = sha(tmp / "state.bin")
                (tmp / "meta.json").write_bytes(canonical(meta))
                publish(tmp, folder)
            del inputs, c, signal, a
        recorded = _verified(folder)
        if not hit and recorded != meta:
            raise ValueError(f"non-deterministic concurrent writers at {name}, set cache=false")
        results[name] = dict(**recorded, key=identity, cached=hit,
                             seconds=time.perf_counter()-start)
    return dict(snapshot=key, files=hashes, environment=env, rate=rate, frames=frames,
                output=project["output"], targets=targets or [project["output"]], nodes=results)
