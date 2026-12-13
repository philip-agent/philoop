"""Explain a render, or evaluate a frame range without committing a run.

Keep NumPy, native libraries and processor imports out of worker bootstrap.
"""
import json
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

from . import _native, _planning
from .isolation import call
from .project import canonical, load, sha, snapshot_files, validate


def _prepare(project, root, targets):
    if not isinstance(project, dict):
        if root is None:
            root = Path(project).resolve().parent
        project = load(project)
    order = validate(project, targets)
    # Match the worker's JSON normalization. Plugin pins never mutate the caller.
    return (json.loads(canonical(project)), Path(root or ".").resolve(), order,
            list(targets or [project["output"]]))


def _policy(retain):
    if retain not in ("targets", "metrics"):
        raise ValueError("previews retain targets or metrics only")
    return retain


def _base_path(base):
    from . import Render
    return str(base.path if isinstance(base, Render) else Path(base).resolve())


def plan(project, *, root=None, store=".airlathe", targets=None, start=None, stop=None,
         base=None, fresh=False, retain=None):
    """Predict work without running processors or writing the store. Supply both endpoints
    for a preview plan and an optional prior Render or manifest path to explain changes.
    """
    p, root, order, targets = _prepare(project, root, targets)
    if start is not None or stop is not None:
        _planning.window(p, start, stop)
        retain = _policy("targets" if retain is None else retain)
    else:
        retain = _planning.retention("all" if retain is None else retain)
    return _native.invoke(dict(action="plan", project=p, root=str(root),
                               store=str(Path(store).resolve()), targets=targets, start=start,
                               stop=stop, base=_base_path(base) if base is not None else None,
                               environment=_native.environment(p, order), fresh=fresh, retain=retain))


class Preview:
    """Ephemeral target clips with a JSON manifest including the executed plan and stats."""

    def __init__(self, manifest, arrays):
        self.manifest = manifest
        self._arrays = arrays
        for a in arrays.values():
            a.flags.writeable = False

    def audio(self, node=None):
        """Read-only float32 [channels, stop-start] for a requested target."""
        if self.manifest["retain"] == "metrics":
            raise KeyError("preview retained only metrics")
        return self._arrays[node if node is not None else self.manifest["targets"][0]]

    def export(self, path, node=None, *, pcm16=False):
        """Write only the preview interval for the selected target."""
        from .audio import write
        return write(path, self.audio(node), self.manifest["rate"], pcm16=pcm16)


def preview(project, *, start, stop, root=None, store=".airlathe", targets=None, fresh=False,
            timeout=120, memory_mb=2048, retain="targets", base=None):
    """Render [start, stop) in a worker without committing. Pass a baseline Render or
    manifest path to reuse unchanged prefixes and resume checkpointed processors.
    """
    import numpy as np

    begin = time.perf_counter()
    p, root, _, targets = _prepare(project, root, targets)
    _planning.window(p, start, stop)
    from .storage import guard
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as locks:
        request = dict(action="preview", project=p, root=str(root), store=str(Path(store).resolve()),
                       targets=targets, fresh=fresh, start=start, stop=stop,
                       base=_base_path(base) if base is not None and not fresh else None,
                       retain=_policy(retain), destination=tmp)
        locks.enter_context(guard(request["store"], create=False))
        if request["base"] is not None:
            locks.enter_context(guard(Path(request["base"]).parent.parent, create=False))
        manifest = call(request, timeout, memory_mb)
        arrays = {}
        if retain == "targets":
            for i, name in enumerate(targets):
                arrays[name] = np.load(Path(tmp) / f"{i}.npy", allow_pickle=False)
    manifest["wall_seconds"] = time.perf_counter() - begin
    return Preview(manifest, arrays)


def _stamp(path):
    info = path.stat()
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns


def _check(path, stamps):
    before, expected = stamps[path]
    current = _stamp(path)
    if before != current:
        # Linking the same asset into another branch changes inode ctime on POSIX.
        if sha(path) != expected or current != _stamp(path):
            raise ValueError(f"pinned file changed: {path.name}")
        stamps[path] = current, expected


class Audition:
    """A verified, immutable baseline for local edits. Only built-in DSP runs in the caller."""

    def __init__(self, run):
        from . import engine

        run.verify()
        manifest = json.loads(canonical(run.manifest))
        self._root, self._store = run.project.parent, run.store
        self._base = run.path
        self._files = manifest["files"]
        self._env = engine.environment()
        self._stamps = {self._root / f: (_stamp(self._root / f), h) for f, h in self._files.items()}
        self._pinned = {}
        if self._env == _planning.node_environment(manifest["environment"]):
            # Fresh runs have private storage keys. Match by the deterministic recipe,
            # while excluding all volatile nodes and their downstream consumers.
            p = load(run.project)
            order = validate(p, manifest["targets"])
            recipes = _planning.recipes(p, order, self._files, manifest["environment"])
            for name, info in manifest["nodes"].items():
                if (recipes[name] is not None and info.get("retained", True)
                        and recipes[name] == info.get("recipe", info["key"])):
                    self._pinned[recipes[name]] = info

    def preview(self, project, *, start, stop, targets=None, retain="targets",
                timeout=None, memory_mb=None):
        """Preview an edited dict using the baseline files. Changed Python, patch or plugin work
        and explicit limits force a worker. Use standalone preview for new or edited files.
        """
        from .storage import guard
        with guard(self._store, create=False):
            return self._preview(project, start, stop, targets, retain, timeout, memory_mb)

    def _preview(self, project, start, stop, targets, retain, timeout, memory_mb):
        import numpy as np
        begin = time.perf_counter()
        if not isinstance(project, dict):
            raise ValueError("provide an edited project dict with pinned files")
        p, root, order, targets = _prepare(project, self._root, targets)
        _planning.window(p, start, stop)
        _policy(retain)
        hashes = {}
        for f in snapshot_files(p):
            if f not in self._files:
                raise ValueError(f"{f} is not pinned, use standalone preview")
            _check(root / f, self._stamps)
            hashes[f] = self._files[f]
        # Native plugin binaries live outside the snapshot and must be rehashed.
        plugins = any(n["op"] == "plugin" for n in p["nodes"].values())
        if not plugins and timeout is None and memory_mb is None:
            with tempfile.TemporaryDirectory() as tmp:
                manifest = _native.invoke(dict(
                    action="pinned", job=tmp, project=p, root=str(root), store=str(self._store),
                    destination=tmp, targets=targets, start=start, stop=stop, retain=retain,
                    pinned=self._pinned, hashes=hashes, environment=_native.environment(p, order)))
                if not manifest.get("requires_worker"):
                    arrays = {}
                    if retain == "targets":
                        for i, name in enumerate(targets):
                            arrays[name] = np.load(Path(tmp) / f"{i}.npy", allow_pickle=False)
                    manifest["wall_seconds"] = time.perf_counter() - begin
                    return Preview(manifest, arrays)
        return preview(p, root=root, store=self._store, targets=targets, start=start, stop=stop,
                       base=self._base,
                       timeout=120 if timeout is None else timeout,
                       memory_mb=2048 if memory_mb is None else memory_mb, retain=retain)
