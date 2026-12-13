"""Explain a render, or evaluate a frame range without committing a run.

Keep NumPy, native libraries and processor imports out of worker bootstrap.
"""
import json
import tempfile
import time
from collections import Counter
from pathlib import Path

from . import _planning
from .isolation import call
from .project import canonical, dependencies, inspect_inputs, load, preview_inputs, sha, validate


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


def plan(project, *, root=None, store=".endpin", targets=None, start=None, stop=None,
         base=None, fresh=False, retain=None):
    """Predict work without running processors or writing the store. Supply both endpoints
    for a preview plan and an optional prior Render or manifest path to explain changes.
    """
    from . import Render, engine

    p, root, order, targets = _prepare(project, root, targets)
    if start is not None or stop is not None:
        _planning.window(p, start, stop)
        retain = _policy("targets" if retain is None else retain)
    else:
        retain = _planning.retention("all" if retain is None else retain)
    if base is not None:
        prior = base if isinstance(base, Render) else Render(base)
        base = (load(prior.project), prior.manifest)
    hashes = inspect_inputs(p, root)
    return _planning.build(p, order, hashes, engine.environment(), root, Path(store).resolve(),
                           targets, start=start, stop=stop, fresh=fresh, base=base, retain=retain)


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


def preview(project, *, start, stop, root=None, store=".endpin", targets=None, fresh=False,
            timeout=120, memory_mb=2048, retain="targets"):
    """Render [start, stop) in an isolated worker. Never publish a snapshot, run or buffer."""
    import numpy as np

    begin = time.perf_counter()
    p, root, _, targets = _prepare(project, root, targets)
    _planning.window(p, start, stop)
    with tempfile.TemporaryDirectory() as tmp:
        request = dict(action="preview", project=p, root=str(root), store=str(Path(store).resolve()),
                       targets=targets, fresh=fresh, start=start, stop=stop,
                       retain=_policy(retain), destination=tmp)
        manifest = call(request, timeout, memory_mb)
        arrays = {}
        if retain == "targets":
            for i, name in enumerate(targets):
                arrays[name] = np.load(Path(tmp) / f"{i}.npy", allow_pickle=False)
    manifest["wall_seconds"] = time.perf_counter() - begin
    return Preview(manifest, arrays)


def _worker(job, project, root, store, targets, start, stop, fresh, retain, destination):
    import numpy as np
    from . import _mix, engine

    (job / "stage").write_text("snapshot", encoding="utf8")
    order = validate(project, targets)
    root = Path(root)
    hashes = inspect_inputs(project, root)
    mixer = _mix.Mixer()
    report = _planning.build(project, order, hashes, engine.environment(mixer), root,
                             Path(store), targets, start=start, stop=stop, fresh=fresh, retain=retain)
    source = job / "inputs"
    copied, waves = preview_inputs(project, root, source, report, hashes)
    result = _evaluate(project, report, source, Path(store), mixer, job=job, wave_root=root)
    for name in waves:
        if sha(root / name) != hashes[name]:
            raise ValueError(f"WAV changed during preview: {name}")
    result.manifest["copied_input_bytes"] = copied
    if retain == "targets":
        for i, name in enumerate(targets):
            np.save(Path(destination) / f"{i}.npy", result.audio(name), allow_pickle=False)
    return result.manifest


def _evaluate(project, report, root, store, mixer, *, job=None, stamps=None, wave_root=None):
    """Evaluate each needed span once. Crop halo frames at the consumer boundary."""
    import numpy as np
    from . import audio, engine

    start, stop = report["span"]
    nodes = report["nodes"]
    refs = Counter(src for row in nodes.values() for src in row.get("dependencies", []))
    # Opaque Python processors retain the full renderer's read-only memmap contract.
    mapped = {src for row in nodes.values() if row["action"] == "full" and row["op"] == "python"
              for src in row["dependencies"]}
    buffers, clips, stats = {}, {}, {}
    for index, (name, row) in enumerate(nodes.items()):
        if row["action"] == "skip":
            continue
        phase = time.perf_counter()
        if job is not None:
            (job / "stage").write_text(f"preview {name}", encoding="utf8")
        node = project["nodes"][name]
        a, b = row["span"]
        if row["action"] == "read":
            folder = store / "objects" / row.get("object_key", row["key"])
            path = folder / "audio.npy"
            if stamps is None:
                engine._verified(folder)
            else:
                _check(path, stamps)
            data = np.load(path, mmap_mode="r", allow_pickle=False)
            if data.shape != (row["channels"], project["frames"]) or data.dtype != "<f4":
                raise ValueError(f"invalid cached signal: {name}")
            signal = data[:, a:b]
            del data
        else:
            if job is None and node["op"] not in ("sample", "mix"):
                raise ValueError("custom code requires an isolated preview")
            inputs = {}
            for port, src in node.get("inputs", {}).items():
                offset = nodes[src]["span"][0]
                inputs[port] = buffers[src][:, a-offset:b-offset]
            source = wave_root if wave_root is not None and node["op"] == "sample" else root
            c = engine.Context(name, node, inputs, source, project["rate"], project["frames"],
                               project.get("seed", 0), start=a, stop=b)
            signal, _ = engine.process(c, node, source, mixer)
            del inputs, c
        row["seconds"] = time.perf_counter() - phase
        if name in report["targets"]:
            clip = signal[:, start-a:stop-a]
            stats[name] = audio.analyze(clip, project["rate"])
            if report["retain"] == "targets":
                clips[name] = clip.copy()
            del clip
        if refs[name]:
            # Give user processors immutable inputs, even when a parent returned a view.
            if name in mapped and row["action"] != "read":
                path = job / f"signal-{index}.npy"
                np.save(path, signal, allow_pickle=False)
                signal = np.load(path, mmap_mode="r", allow_pickle=False)
            elif row["action"] != "read" and job is not None:
                signal = np.frombuffer(signal.tobytes(), dtype=signal.dtype).reshape(signal.shape)
            signal.flags.writeable = False
            buffers[name] = signal
        del signal
        for src in row["dependencies"]:
            refs[src] -= 1
            if not refs[src]:
                del buffers[src]
    manifest = dict(plan=report, targets=report["targets"], retain=report["retain"], stats=stats,
                    execution="isolated" if job is not None else "pinned",
                    mixer=mixer.identity["backend"], rate=project["rate"], start=start, stop=stop,
                    frames=stop-start, project_frames=project["frames"])
    return Preview(manifest, clips)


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
        from . import _mix, engine

        run.verify()
        manifest = json.loads(canonical(run.manifest))
        self._root, self._store = run.project.parent, run.store
        self._files = manifest["files"]
        self._env = engine.environment()
        self._mixer = _mix.Mixer(reference=True)
        self._stamps = {self._root / f: (_stamp(self._root / f), h) for f, h in self._files.items()}
        self._pinned = {}
        if self._env == manifest["environment"]:
            # Fresh runs have private storage keys. Match by the deterministic recipe,
            # while excluding all volatile nodes and their downstream consumers.
            p = load(run.project)
            order = validate(p, manifest["targets"])
            recipes = _planning.recipes(p, order, self._files, self._env)
            for name, info in manifest["nodes"].items():
                if recipes[name] is not None and info.get("retained", True):
                    key = info["key"]
                    path = self._store / "objects" / key / "audio.npy"
                    self._stamps[path] = _stamp(path), info["sha256"]
                    self._pinned[recipes[name]] = info

    def preview(self, project, *, start, stop, targets=None, retain="targets",
                timeout=None, memory_mb=None):
        """Preview an edited dict using the baseline files. Changed Python/plugin work
        and explicit limits force a worker. Use standalone preview for new or edited files.
        """
        import numpy as np
        begin = time.perf_counter()
        if not isinstance(project, dict):
            raise ValueError("provide an edited project dict with pinned files")
        p, root, order, targets = _prepare(project, self._root, targets)
        _planning.window(p, start, stop)
        _policy(retain)
        hashes = {}
        for node in p["nodes"].values():
            for f in dependencies(node):
                if f not in self._files:
                    raise ValueError(f"{f} is not pinned, use standalone preview")
                if f not in hashes:
                    _check(root / f, self._stamps)
                    hashes[f] = self._files[f]
        # Native plugin binaries live outside the snapshot and must be rehashed.
        plugins = any(n["op"] == "plugin" for n in p["nodes"].values())
        if not plugins and timeout is None and memory_mb is None:
            with np.errstate(divide="warn", over="warn", under="ignore", invalid="warn"):
                report = _planning.build(p, order, hashes, self._env, root, self._store, targets,
                                         start=start, stop=stop, retain=retain, pinned=self._pinned)
                if all(r["op"] != "python" or r["action"] in ("skip", "read")
                       for r in report["nodes"].values()):
                    result = _evaluate(p, report, root, self._store, self._mixer, stamps=self._stamps)
                    result.manifest["wall_seconds"] = time.perf_counter() - begin
                    return result
        return preview(p, root=root, store=self._store, targets=targets, start=start, stop=stop,
                       timeout=120 if timeout is None else timeout,
                       memory_mb=2048 if memory_mb is None else memory_mb, retain=retain)
