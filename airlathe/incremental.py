"""Explain a render, or evaluate a frame range without committing a run.

Keep NumPy, native libraries and processor imports out of worker bootstrap.
"""
import json
import tempfile
import time
from collections.abc import Sequence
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


def _ranges(p, start, stop, windows):
    if windows is None:
        _planning.window(p, start, stop)
        return dict(start=start, stop=stop)
    if start is not None or stop is not None:
        raise ValueError("supply windows or start and stop")
    if not isinstance(windows, (list, tuple)) or not windows:
        raise ValueError("expected a nonempty list of windows")
    result = []
    for pair in windows:
        if not isinstance(pair, (list, tuple)) or len(pair) != 2:
            raise ValueError("each window must be a (start, stop) pair")
        result.append(_planning.window(p, *pair))
    return dict(windows=result)


def plan(project, *, root=None, store=".airlathe", targets=None, start=None, stop=None, windows=None,
         base=None, fresh=False, retain=None):
    """Predict work without running processors or writing the store. Supply start and stop
    or windows=[(start, stop), ...] for a preview plan. Pass a baseline to explain changes.
    """
    p, root, order, targets = _prepare(project, root, targets)
    ranges = {}
    if start is not None or stop is not None or windows is not None:
        ranges = _ranges(p, start, stop, windows)
        retain = _policy("targets" if retain is None else retain)
    else:
        retain = _planning.retention("all" if retain is None else retain)
    return _native.invoke(dict(action="plan", project=p, root=str(root),
                               store=str(Path(store).resolve()), targets=targets, **ranges,
                               base=_base_path(base) if base is not None else None,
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


class PreviewBatch(Sequence):
    """One job's manifest and a sequence of Preview clips in requested order."""

    def __init__(self, manifest, arrays):
        self.manifest = manifest
        for a in arrays.values():
            a.flags.writeable = False
        shared = {k: v for k, v in manifest.items() if k != "clips"}
        self._clips = []
        for entry in manifest["clips"]:
            i = entry["offset"]
            views = {k: a[:, i:i + entry["frames"]] for k, a in arrays.items()}
            self._clips.append(Preview({**shared, **entry}, views))

    def __len__(self):
        return len(self._clips)

    def __getitem__(self, index):
        return self._clips[index]


def _result(manifest, tmp, begin):
    import numpy as np

    arrays = {}
    if manifest["retain"] == "targets":
        for i, name in enumerate(manifest["targets"]):
            arrays[name] = np.load(Path(tmp) / f"{i}.npy", allow_pickle=False)
    manifest["wall_seconds"] = time.perf_counter() - begin
    return PreviewBatch(manifest, arrays) if "clips" in manifest else Preview(manifest, arrays)


def preview(project, *, start=None, stop=None, windows=None, root=None, store=".airlathe",
            targets=None, fresh=False, timeout=120, memory_mb=2048, retain="targets", base=None):
    """Render [start, stop) as a Preview or windows=[(start, stop), ...] as a PreviewBatch.
    One isolated worker handles all windows under one deadline without committing.
    Pass a baseline Render or manifest path for prefix and checkpoint reuse.
    """
    begin = time.perf_counter()
    p, root, _, targets = _prepare(project, root, targets)
    ranges = _ranges(p, start, stop, windows)
    from .storage import guard
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as locks:
        request = dict(action="preview", project=p, root=str(root), store=str(Path(store).resolve()),
                       targets=targets, fresh=fresh, **ranges,
                       base=_base_path(base) if base is not None and not fresh else None,
                       retain=_policy(retain), destination=tmp)
        locks.enter_context(guard(request["store"], create=False))
        if request["base"] is not None:
            locks.enter_context(guard(Path(request["base"]).parent.parent, create=False))
        manifest = call(request, timeout, memory_mb)
        return _result(manifest, tmp, begin)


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

    def preview(self, project, *, start=None, stop=None, windows=None, targets=None, retain="targets",
                timeout=None, memory_mb=None):
        """Preview an edited dict using the baseline files. Supply start and stop or a list
        of windows for a PreviewBatch. Custom DSP and explicit limits force one worker.
        Use standalone preview for new or edited files.
        """
        from .storage import guard
        with guard(self._store, create=False):
            return self._preview(project, start, stop, windows, targets, retain, timeout, memory_mb)

    def _preview(self, project, start, stop, windows, targets, retain, timeout, memory_mb):
        begin = time.perf_counter()
        if not isinstance(project, dict):
            raise ValueError("provide an edited project dict with pinned files")
        p, root, order, targets = _prepare(project, self._root, targets)
        ranges = _ranges(p, start, stop, windows)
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
                    destination=tmp, targets=targets, **ranges, retain=retain,
                    pinned=self._pinned, hashes=hashes, environment=_native.environment(p, order)))
                if not manifest.get("requires_worker"):
                    return _result(manifest, tmp, begin)
        return preview(p, root=root, store=self._store, targets=targets, **ranges,
                       base=self._base,
                       timeout=120 if timeout is None else timeout,
                       memory_mb=2048 if memory_mb is None else memory_mb, retain=retain)
