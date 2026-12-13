"""Batch processors and the committed full-buffer renderer."""

import hashlib
import importlib
import platform
import sys
import tempfile
import time
import types
from collections import Counter
from contextlib import nullcontext
from pathlib import Path

import numpy as np

from . import _blocks, _checkpoints, _mix, _patch, _planning, _sample, audio
from .project import canonical, digest, publish, sha, snapshot, validate


def backend(path):
    ext = Path(path).suffix.lower()
    if ext not in (".clap", ".vst3"):
        raise ValueError("expected a .clap or .vst3 module")
    return importlib.import_module("endpin." + ext[1:])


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


def _process(c, node, root, mixer, patch):
    op = node["op"]
    if op == "python":
        code = root / node["source"]
        try:
            module = c._load(code, "__endpin__")
            fn = getattr(module, node.get("function", "process"))
            return fn(c), None
        finally:
            c._unload()
    if op == "sample":
        return _sample.process(c), None
    if op == "mix":
        return mixer(c), None
    if op == "patch":
        return patch(c, node["graph"]), None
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


def environment(mixer=None, patch=None):
    """Report worker identity, or compute the expected identity before a run."""
    pkg = Path(__file__).parent
    files = list(pkg.glob("*.py"))
    dll = pkg.parent / "native" / "endpin_vst3.dll"
    if dll.is_file():
        files.append(dll)
    mix = _mix.identity() if mixer is None else mixer.identity
    env = dict(python=sys.version, numpy=np.__version__, system=platform.platform(), mix=mix,
               machine=platform.machine(), runtime=digest({f.name: sha(f) for f in files}))
    if patch is not None:
        env["patch_sha256"] = patch.sha256
    return env


def _verified(folder, *, checkpoints=True):
    meta = _planning.object_meta(folder)
    for filename, key in [("audio.npy", "sha256"), ("state.bin", "state_sha256")]:
        if key in meta and sha(folder / filename) != meta[key]:
            raise ValueError(f"corrupt object: {folder}. Move it aside before retrying")
    if checkpoints:
        _checkpoints.verify(folder, meta)
    return meta


def process(c, node, root, mixer, patch=None):
    """Apply the same conversion and contract checks to full jobs and previews."""
    name, frames = c.name, c.frames
    channels = node.get("capabilities", {}).get("channels")
    signal, state = _process(c, node, root, mixer, patch)
    return convert(signal, name, frames, channels), state


def convert(signal, name, frames, channels):
    a = audio.planar(signal)
    if a.shape[1] != frames:
        raise ValueError(f"expected {frames} frames, got {a.shape[1]}")
    if channels is not None and a.shape[0] != channels:
        raise ValueError(f"{name}: output width differs from declared channels")
    return audio.planar(np.ascontiguousarray(a, dtype="<f4"))


def _array_hash(a):
    """Hash the identical .npy stream without writing an unneeded terminal signal."""
    digest = hashlib.sha256()

    class Sink:
        def write(self, data):
            digest.update(data)
            return len(data)

    np.lib.format.write_array(Sink(), a, allow_pickle=False)
    return digest.hexdigest()


def _publish(tmp, folder, a, stats, state, storage, checkpoints, recipe):
    np.save(tmp / "audio.npy", a, allow_pickle=False)
    meta = dict(sha256=sha(tmp / "audio.npy"), stats=stats)
    if recipe is not None and recipe != folder.name:
        meta["recipe"] = recipe
    if state is not None:
        (tmp / "state.bin").write_bytes(state)
        meta["state_sha256"] = sha(tmp / "state.bin")
    if checkpoints is not None:
        meta["checkpoints"] = checkpoints.index
    (tmp / "meta.json").write_bytes(canonical(meta))
    publish(tmp, folder)
    if not tmp.exists():
        storage["audio_bytes"] += a.nbytes
        storage["state_bytes"] += len(state or b"")
        storage["checkpoint_bytes"] += meta.get("checkpoints", {}).get("bytes", 0)
    return meta


def _compute(name, node, inputs, source, project, mixer, patch, tmp, recipe):
    frames = project["frames"]
    caps = node.get("capabilities", {})
    if "block" not in caps:
        c = Context(name, node, inputs, source, project["rate"], frames, project.get("seed", 0))
        signal, state = process(c, node, source, mixer, patch)
        return signal, state, None
    interval = caps["block"] * caps.get("checkpoint_every", 0)
    save = tmp is not None and recipe is not None and 0 < interval < frames
    with ((tmp / "checkpoints.bin").open("wb") if save else nullcontext()) as stream:
        writer = _checkpoints.Writer(stream, recipe) if save else None
        signal = _blocks.process(name, node, inputs, source, project, 0, frames, writer=writer)
        return signal, None, writer


def execute(job, project, root, store, targets, fresh, retain="all"):
    order = validate(project, targets)
    _planning.retention(retain)
    targets = targets or [project["output"]]
    store = Path(store)
    (job / "stage").write_text("snapshot", encoding="utf8")
    storage = dict(audio_bytes=0, state_bytes=0, scratch_bytes=0, peak_scratch_bytes=0,
                   checkpoint_bytes=0)
    start = time.perf_counter()
    key, hashes = snapshot(project, Path(root), store, metrics=storage)
    snapshot_seconds = time.perf_counter() - start
    source = store / "projects" / key
    mixer = _mix.Mixer()
    patch = _patch.prepare(project, order, job)
    env = environment(mixer, patch)
    rate, frames = project["rate"], project["frames"]
    objects = store / "objects"
    objects.mkdir(exist_ok=True)
    scratch = job / "scratch"
    scratch.mkdir()
    users = Counter(src for name in order for src in set(project["nodes"][name].get("inputs", {}).values()))
    disposable = {}
    live = 0
    keys = _planning.recipes(project, order, hashes, env, fresh, issue=True)
    need_recipes = fresh or any("checkpoint_every" in project["nodes"][n].get("capabilities", {})
                                for n in order)
    stable = _planning.recipes(project, order, hashes, env) if need_recipes else keys
    locations = {}
    results = {}
    for name in order:
        start = time.perf_counter()
        (job / "stage").write_text(f"node {name}", encoding="utf8")
        node = project["nodes"][name]
        identity = keys[name]
        folder = objects / identity
        hit = folder.is_dir()
        keep = retain == "all" or (retain == "targets" and name in targets)
        dsp = analysis = publication = 0.0
        if not hit:
            inputs = {port: np.load(locations[src], mmap_mode="r", allow_pickle=False)
                      for port, src in node.get("inputs", {}).items()}
            with (tempfile.TemporaryDirectory(dir=objects) if keep else nullcontext()) as directory:
                tmp = Path(directory) if keep else None
                phase = time.perf_counter()
                a, state, writer = _compute(name, node, inputs, source, project, mixer, patch,
                                            tmp, stable[name])
                dsp = time.perf_counter() - phase
                phase = time.perf_counter()
                stats = audio.analyze(a, rate)
                analysis = time.perf_counter() - phase
                phase = time.perf_counter()
                if keep:
                    meta = _publish(tmp, folder, a, stats, state, storage, writer, stable[name])
            if not keep:
                if users[name]:
                    path = scratch / (identity + ".npy")
                    np.save(path, a, allow_pickle=False)
                    locations[name] = path
                    disposable[name] = a.nbytes
                    live += a.nbytes
                    storage["scratch_bytes"] += a.nbytes
                    storage["peak_scratch_bytes"] = max(live, storage["peak_scratch_bytes"])
                    checksum = sha(path)
                else:
                    checksum = _array_hash(a)
                meta = dict(sha256=checksum, stats=stats)
                if state is not None:
                    meta["state_sha256"] = hashlib.sha256(state).hexdigest()
            del inputs, a, state
            publication = time.perf_counter() - phase
        phase = time.perf_counter()
        if hit or keep:
            recorded = _verified(folder)
            _checkpoints.check_contract(recorded, node, frames, stable[name])
            locations[name] = folder / "audio.npy"
        else:
            recorded = meta
        if not hit and recorded != meta:
            raise ValueError(f"non-deterministic concurrent writers at {name}, set cache=false")
        for src in set(node.get("inputs", {}).values()):
            users[src] -= 1
            if not users[src] and src in disposable:
                try:
                    locations[src].unlink()
                except PermissionError:
                    # A processor can keep a mapped view alive on Windows. Job
                    # cleanup retries after the worker and its handles are gone.
                    continue
                live -= disposable.pop(src)
        results[name] = dict(**recorded, key=identity, cached=hit, retained=keep,
                             timing=dict(process=dsp, analyze=analysis, publish=publication,
                                         verify=time.perf_counter()-phase),
                             seconds=time.perf_counter()-start)
    return dict(snapshot=key, files=hashes, environment=env, rate=rate, frames=frames,
                snapshot_seconds=snapshot_seconds, storage=storage, retain=retain,
                output=project["output"], targets=targets, nodes=results)
