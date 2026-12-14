"""Python bindings for plans, ephemeral target arrays and verified auditions."""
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


def plan(project, *, root=None, store=".airlathe", targets=None, start=None, stop=None,
         base=None, fresh=False, retain=None):
    """Predict work without running processors or writing the store. Supply both endpoints
    for a preview plan and an optional prior Render or manifest path to explain changes.
    """
    return _native.invoke(dict(action="host_plan", **_project(project, root), **isolation.host(),
                               store=str(Path(store).resolve()), targets=targets, start=start,
                               stop=stop, base=_base_path(base), fresh=fresh, retain=retain))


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


def _preview(request, baseline=None):
    import numpy as np

    arrays = {}

    def receive(clip):
        # Load before Rust drops the job directory. Arrays outlive the call.
        arrays[clip["name"]] = np.load(clip["path"], allow_pickle=False)

    result = _native.invoke(request, receive)
    if baseline is not None:
        baseline["stamps"].update(result["updates"])
    return Preview(result["manifest"], arrays)


def preview(project, *, start, stop, root=None, store=".airlathe", targets=None, fresh=False,
            timeout=120, memory_mb=2048, retain="targets", base=None):
    """Render [start, stop) in a worker without committing. Pass a baseline Render or
    manifest path to reuse unchanged prefixes and resume checkpointed processors.
    """
    return _preview(dict(action="host_preview", **_project(project, root),
                         **isolation.host(timeout, memory_mb), store=str(Path(store).resolve()),
                         targets=targets, fresh=fresh, start=start, stop=stop,
                         base=_base_path(base), retain=retain))


class Audition:
    """A verified, immutable baseline for local edits. Only built-in DSP runs in the caller."""

    def __init__(self, run):
        from . import engine

        self._baseline = _native.invoke(dict(action="host_audition", manifest=run.manifest,
                                             store=str(run.store), base=str(run.path),
                                             environment=engine.environment()))

    def preview(self, project, *, start, stop, targets=None, retain="targets",
                timeout=None, memory_mb=None):
        """Preview an edited dict using the baseline files. Changed Python, patch or plugin work
        and explicit limits force a worker. Use standalone preview for new or edited files.
        """
        if not isinstance(project, dict):
            raise ValueError("provide an edited project dict with pinned files")
        _string_keys(project)
        return _preview(dict(action="host_audition", project=project, targets=targets,
                             start=start, stop=stop, retain=retain, **self._baseline,
                             **isolation.host(timeout, memory_mb)), self._baseline)
