"""Program an audio graph as data. See airlathe.describe() for the public interface."""

import inspect
import json
import os
import subprocess
from pathlib import Path

from . import _native
from .playback import Playback
from .monitor import monitor_project
from .performance import backing_slices, performance_project
from .incremental import Audition, Preview, PreviewBatch, _base_path, _project, plan, preview
from .isolation import WorkerError, host
from .project import canonical, digest, load, save, sha, snapshot_files, validate
from .transport import Session, devices, perform, play, record, rehearse
from .storage import collect, guard, inventory
from .sandbox import _load_project, sandbox

__all__ = ["render", "batch", "plan", "preview", "Preview", "PreviewBatch", "Audition",
           "backing_slices", "Playback",
           "performance_project", "monitor_project",
           "collect", "inventory", "inspect_project", "sandbox", "run",
           "open_run", "probe", "scan", "validate", "save", "load",
           "describe", "Render", "WorkerError", "Session", "devices", "perform", "play", "record", "rehearse"]


class Render:
    """A committed render. manifest contains stats, hashes, provenance and timings."""

    def __init__(self, path):
        self.path = Path(path).resolve()
        opened = _native.invoke(dict(action="open_run", path=str(self.path)))
        self.manifest = opened["manifest"]
        self.project = Path(opened["project"])
        self.store = self.path.parent.parent

    def _object(self, node):
        name = node if node is not None else self.manifest["targets"][0]
        info = self.manifest["nodes"][name]
        if not info.get("retained", True):
            raise KeyError(f"signal was not retained: {name}")
        return self.store / "objects" / info["key"]

    def audition(self):
        """Verify a baseline once for repeated previews against its immutable inputs."""
        return Audition(self)

    def audio(self, node=None, *, start=0, stop=None):
        """Read-only float32 [channels, frames]. Read only the chunks covering [start, stop)."""
        import numpy as np
        name = node if node is not None else self.manifest["targets"][0]
        self._object(name)
        info = self.manifest["nodes"][name]
        if stop is None:
            stop = self.manifest["frames"]
        raw = _native.invoke(dict(action="read_signal", store=str(self.store), name=name,
                                  info=info, start=start, stop=stop))
        if isinstance(raw, bytes):
            return np.frombuffer(raw, dtype="<f4").reshape(info["stats"]["channels"], stop - start)
        return np.load(raw, mmap_mode="r", allow_pickle=False)[:, start:stop]

    def state(self, node):
        """Opaque plugin state captured after processing, or None when unavailable."""
        self._object(node)
        state = _native.invoke(dict(action="read_state", store=str(self.store),
                                    info=self.manifest["nodes"][node]))
        return None if state is False else state

    def checkpoint(self, node, frame):
        """Read verified Python processor state immediately before a saved block boundary."""
        if type(frame) is not int:
            raise ValueError("checkpoint frame must be an integer")
        self._object(node)
        return _native.invoke(dict(action="checkpoint", store=str(self.store),
                                   info=self.manifest["nodes"][node], frame=frame))

    def verify(self):
        """Hash all snapshot inputs and all retained buffers and states against the manifest."""
        return _native.invoke(dict(action="verify", store=str(self.store), manifest=self.manifest))

    def checkout(self, directory):
        """Copy editable declared inputs and project into a new directory. Returns JSON path."""
        directory = Path(directory)
        if directory.exists():
            raise FileExistsError(directory)
        return Path(_native.invoke(dict(action="checkout", store=str(self.store),
                                        manifest=self.manifest, directory=str(directory))))

    def export(self, path, node=None, *, pcm16=False):
        """Write the named signal or first target to an atomic WAV file."""
        from .audio import write
        return write(path, self.audio(node), self.manifest["rate"], pcm16=pcm16)


def open_run(path):
    """Reopen a run from the manifest path without executing code."""
    return Render(path)


def render(project, *, root=None, store=".airlathe", targets=None, fresh=False, retain="all",
           timeout=120, memory_mb=2048, base=None):
    """Commit a trusted project. Pass base=run for incremental DSP. fresh=True bypasses reuse."""
    request = dict(action="host_render", **_project(project, root), store=str(Path(store).resolve()),
                   targets=targets, fresh=fresh, retain=retain, base=_base_path(base),
                   **host(timeout, memory_mb))
    return Render(_native.invoke(request))


def inspect_project(project, *, targets=None):
    """Inspect declared paths and executable nodes without following any project references."""
    if not isinstance(project, dict):
        project = _load_project(Path(project))
    validate(project, targets)
    return _native.invoke(dict(action="declarations", project=project, targets=targets))


def run(project, *, policy="inspect", **options):
    """Choose inspect (default), sandboxed (ephemeral Preview), or trusted (committed Render)."""
    if policy == "inspect":
        return inspect_project(project, **options)
    if policy == "sandboxed":
        return sandbox(project, **options)
    if policy == "trusted":
        return render(project, **options)
    raise ValueError("policy must be inspect, sandboxed or trusted")


def batch(projects, *, jobs=2, root=None, store=".airlathe", targets=None, fresh=False,
          retain="all", timeout=120, memory_mb=2048, base=None):
    """Render independently in parallel, returning runs in input order. Limits are per job."""
    # Encode each graph independently so the batch envelope doesn't reduce the
    # supported JSON depth of a v1 project.
    inputs = [canonical(_project(p, root)).decode() for p in projects]
    paths = _native.invoke(dict(action="host_batch", projects=inputs, jobs=jobs,
                                store=str(Path(store).resolve()), targets=targets, fresh=fresh,
                                retain=retain, base=_base_path(base), **host(timeout, memory_mb)))
    return [Render(p) for p in paths]


def probe(path, index=0, *, timeout=15, memory_mb=1024):
    """Load one native module in a separate worker and return parameter metadata."""
    return _native.invoke(dict(action="host_probe", path=str(Path(path).resolve(strict=True)),
                               index=index, **host(timeout, memory_mb)))


def scan(*directories):
    """List candidate module files without loading them. Defaults to common desktop paths."""
    files = _native.invoke(dict(action="scan", directories=[os.fsdecode(d) for d in directories]))
    return sorted({str(Path(p).resolve()) for p in files})


def describe():
    """Return machine-readable project schema, callable signatures and capabilities."""
    from . import _mix, audio, midi, network, transport, vst3
    from .engine import Context
    api = [run, inspect_project, sandbox, render, batch, plan, preview, open_run, probe, scan,
           validate, save, load, inventory, collect,
           Render.audition, Audition.preview, Preview.audio, Preview.export,
           Render.audio, Render.export, Render.state, Render.checkpoint, Render.checkout, Render.verify, Context.curve,
           Context.module, network.Node, network.run,
           audio.info, audio.read, audio.write, audio.compare, audio.analyze, midi.read, midi.write,
           devices, perform, play, record, rehearse, Session.running, Session.stop, Session.wait,
           Session.status, Session.set, Session.replace, Session.read_tap, Session.seek,
           backing_slices, performance_project, monitor_project,
           Playback, Playback.submit, Playback.wav, Playback.media_duration, Playback.pcm,
           Playback.epoch, Playback.stop,
           Playback.status, Playback.play, Playback.set_repeat, Playback.audition, Playback.pull,
           Playback.capture, Playback.timing, Playback.close]

    def api_name(f):
        # The public sandbox function occupies the implementation module's name.
        if f is sandbox:
            return f"{__name__}.sandbox"
        return f"{f.__module__}.{f.__qualname__}"

    package = Path(__file__).parent
    info = json.loads((package / "capabilities.json").read_bytes())
    info["schema"] = json.loads((package / "project.schema.json").read_bytes())
    info["api"] = {api_name(f): dict(signature=str(inspect.signature(f)), help=inspect.getdoc(f))
                   for f in api}
    info["execution"]["core"]["present"] = _mix.LIBRARY.is_file()
    info["transport"].update(_mix.describe(), binary_present=transport.BINARY.is_file())
    info["plugins"]["vst3_build_present"] = vst3.available()
    # Keep discovery usable before the first native build. The worker reads
    # operator configuration only and never compiles or launches a tool here.
    info["processors"] = {"archive_playback": False}
    if _native.WORKER.is_file():
        raw = subprocess.check_output(
            [_native.WORKER, "describe", "--section", "processors"],
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        info["processors"] = json.loads(raw)
    return info
