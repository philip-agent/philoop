"""Explain a render, or evaluate a frame range without committing a run.

Keep NumPy, native libraries and processor imports out of worker bootstrap.
"""
import json
import tempfile
import time
from collections import Counter
from contextlib import ExitStack
from pathlib import Path

from . import _checkpoints, _planning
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


def _base_path(base):
    from . import Render
    return str(base.path if isinstance(base, Render) else Path(base).resolve())


def plan(project, *, root=None, store=".endpin", targets=None, start=None, stop=None,
         base=None, fresh=False, retain=None):
    """Predict work without running processors or writing the store. Supply both endpoints
    for a preview plan and an optional prior Render or manifest path to explain changes.
    """
    from . import _patch, engine

    p, root, order, targets = _prepare(project, root, targets)
    if start is not None or stop is not None:
        _planning.window(p, start, stop)
        retain = _policy("targets" if retain is None else retain)
    else:
        retain = _planning.retention("all" if retain is None else retain)
    if base is not None:
        base, _ = _checkpoints.baseline(_base_path(base))
    hashes = inspect_inputs(p, root)
    env = engine.environment(patch=_patch.prepare(p, order))
    return _planning.build(p, order, hashes, env, root, Path(store).resolve(),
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


def _worker(job, project, root, store, targets, start, stop, fresh, retain, destination, base):
    import numpy as np
    from . import _mix, _patch, engine

    (job / "stage").write_text("snapshot", encoding="utf8")
    order = validate(project, targets)
    root = Path(root)
    hashes = inspect_inputs(project, root)
    mixer = _mix.Mixer()
    patch = _patch.prepare(project, order, job)
    prior, prior_store = _checkpoints.baseline(base) if base is not None else (None, None)
    report = _planning.build(project, order, hashes, engine.environment(mixer, patch), root,
                             Path(store), targets, start=start, stop=stop, fresh=fresh, retain=retain,
                             base=prior)
    source = job / "inputs"
    copied, waves = preview_inputs(project, root, source, report, hashes)
    result = _evaluate(project, report, source, Path(store), mixer, patch=patch, job=job,
                       wave_root=root, prior_store=prior_store,
                       prior_nodes=prior[1]["nodes"] if prior else {})
    for name in waves:
        if sha(root / name) != hashes[name]:
            raise ValueError(f"WAV changed during preview: {name}")
    result.manifest["copied_input_bytes"] = copied
    if retain == "targets":
        for i, name in enumerate(targets):
            np.save(Path(destination) / f"{i}.npy", result.audio(name), allow_pickle=False)
    return result.manifest


def _evaluate(project, report, root, store, mixer, *, patch=None, job=None, stamps=None, pinned=None,
              wave_root=None, prior_store=None, prior_nodes=None):
    """Evaluate each needed span once. Crop halo frames at the consumer boundary."""
    import numpy as np
    from . import _blocks, _chunks, audio, engine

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
            cache = prior_store if row.get("from_base") else store
            folder = cache / "objects" / row.get("object_key", row["key"])
            path = folder / "audio.npy"
            if stamps is None:
                meta = engine._verified(folder, checkpoints=False)
                _checkpoints.check_contract(meta, node, project["frames"], row.get("base_recipe", row["key"]))
                if row.get("from_base") and (meta["sha256"] != prior_nodes[name]["sha256"] or
                        meta.get("recipe") != prior_nodes[name].get("recipe")):
                    raise ValueError(f"{name}: baseline signal changed")
            else:
                meta = pinned[row["key"]]
                if "chunks" not in meta:
                    _check(path, stamps)
            if "chunks" in meta:
                signal = _chunks.read(folder, meta, a, b)
            else:
                data = np.load(path, mmap_mode="r", allow_pickle=False)
                if data.shape != (row["channels"], project["frames"]) or data.dtype != "<f4":
                    raise ValueError(f"invalid cached signal: {name}")
                signal = data[:, a:b]
                del data
        else:
            if job is None and node["op"] not in ("sample", "mix"):
                raise ValueError("custom code requires an isolated preview")
            inputs = {}
            input_stop = row.get("input_span", (a, b))[1]
            for port, src in node.get("inputs", {}).items():
                offset = nodes[src]["span"][0]
                inputs[port] = buffers[src][:, a-offset:input_stop-offset]
            source = wave_root if wave_root is not None and node["op"] == "sample" else root
            if "block" in node.get("capabilities", {}):
                state, width = b"", None
                if "resume" in row:
                    folder = prior_store / "objects" / row["resume"]["object_key"]
                    state = _checkpoints.restore(folder, prior_nodes[name], a)
                    width = prior_nodes[name]["stats"]["channels"]
                signal = _blocks.process(name, node, inputs, source, project, a, b,
                                         state=state, width=width)
            else:
                c = engine.Context(name, node, inputs, source, project["rate"], project["frames"],
                                   project.get("seed", 0), start=a, stop=b)
                signal, _ = engine.process(c, node, source, mixer, patch)
                del c
            del inputs
        row["seconds"] = time.perf_counter() - phase
        if name in report["targets"]:
            clip = signal[:, start-a:stop-a]
            stats[name] = audio.analyze(clip, project["rate"])
            if report["retain"] == "targets":
                clips[name] = clip.copy()
            del clip
        if refs[name]:
            # Give user processors immutable inputs, even when a parent returned a view.
            if name in mapped and not isinstance(signal, np.memmap):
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
        self._base = run.path
        self._files = manifest["files"]
        self._env = engine.environment()
        self._mixer = _mix.Mixer(reference=True)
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
                    key = info["key"]
                    path = self._store / "objects" / key / "audio.npy"
                    if "chunks" not in info:
                        self._stamps[path] = _stamp(path), info["sha256"]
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
        from . import _patch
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
            patch = _patch.prepare(p, order)
            env = self._env if patch is None else dict(self._env, patch_sha256=patch.sha256)
            with np.errstate(divide="warn", over="warn", under="ignore", invalid="warn"):
                report = _planning.build(p, order, hashes, env, root, self._store, targets,
                                         start=start, stop=stop, retain=retain, pinned=self._pinned)
                if all(r["op"] in ("sample", "mix") or r["action"] in ("skip", "read")
                       for r in report["nodes"].values()):
                    result = _evaluate(p, report, root, self._store, self._mixer,
                                       stamps=self._stamps, pinned=self._pinned)
                    result.manifest["wall_seconds"] = time.perf_counter() - begin
                    return result
        return preview(p, root=root, store=self._store, targets=targets, start=start, stop=stop,
                       base=self._base,
                       timeout=120 if timeout is None else timeout,
                       memory_mb=2048 if memory_mb is None else memory_mb, retain=retain)
