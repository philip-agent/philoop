"""Python bindings for plans, ephemeral target arrays and verified auditions."""
from collections.abc import Sequence
from pathlib import Path

from . import _native, isolation
from .project import _string_keys


def _project(project, root):
    root = str(Path(root).resolve()) if root is not None else None
    if isinstance(project, dict):
        _string_keys(project)
        return dict(project=project, root=root)
    return dict(path=str(Path(project).resolve()), root=root)


def _base_path(base):
    from . import Render
    if base is None:
        return None
    return str(base.path if isinstance(base, Render) else Path(base).resolve())


def plan(project, *, root=None, store=".airlathe", targets=None, start=None, stop=None, windows=None,
         base=None, fresh=False, retain=None):
    """Predict work without running processors or writing the store. Supply start and stop
    or windows=[(start, stop), ...] for a preview plan. Pass a baseline to explain changes.
    """
    return _native.invoke(dict(action="host_plan", **_project(project, root), **isolation.host(),
                               store=str(Path(store).resolve()), targets=targets, start=start,
                               stop=stop, windows=windows, base=_base_path(base), fresh=fresh, retain=retain))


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


def _preview(request, baseline=None):
    import numpy as np

    arrays = {}

    def receive(clip):
        # Load before Rust drops the job directory. Arrays outlive the call.
        arrays[clip["name"]] = np.load(clip["path"], allow_pickle=False)

    result = _native.invoke(request, receive)
    if baseline is not None:
        baseline["stamps"].update(result["updates"])
    manifest = result["manifest"]
    return PreviewBatch(manifest, arrays) if "clips" in manifest else Preview(manifest, arrays)


def preview(project, *, start=None, stop=None, windows=None, root=None, store=".airlathe",
            targets=None, fresh=False, timeout=120, memory_mb=2048, retain="targets", base=None):
    """Render [start, stop) as a Preview or windows=[(start, stop), ...] as a PreviewBatch.
    One isolated worker handles all windows under one deadline without committing.
    Pass a baseline Render or manifest path for prefix and checkpoint reuse.
    """
    return _preview(dict(action="host_preview", **_project(project, root),
                         **isolation.host(timeout, memory_mb), store=str(Path(store).resolve()),
                         targets=targets, fresh=fresh, start=start, stop=stop, windows=windows,
                         base=_base_path(base), retain=retain))


class Audition:
    """A verified, immutable baseline for local edits. Only built-in DSP runs in the caller."""

    def __init__(self, run):
        from . import engine

        self._baseline = _native.invoke(dict(action="host_audition", manifest=run.manifest,
                                             store=str(run.store), base=str(run.path),
                                             environment=engine.environment()))

    def preview(self, project, *, start=None, stop=None, windows=None, targets=None, retain="targets",
                timeout=None, memory_mb=None):
        """Preview an edited dict using the baseline files. Supply start and stop or a list
        of windows for a PreviewBatch. Custom DSP and explicit limits force one worker.
        Use standalone preview for new or edited files.
        """
        if not isinstance(project, dict):
            raise ValueError("provide an edited project dict with pinned files")
        _string_keys(project)
        return _preview(dict(action="host_audition", project=project, targets=targets,
                             start=start, stop=stop, windows=windows, retain=retain, **self._baseline,
                             **isolation.host(timeout, memory_mb)), self._baseline)
