"""Bindings for ephemeral, container-isolated Rust previews."""
import os

from . import _native
from .incremental import _preview
from .project import _string_keys


def _load_project(path):
    return _native.invoke(dict(action="read_project", path=os.fsdecode(path)))


def sandbox(project, *, root=None, targets=None, start=None, stop=None, timeout=120,
            memory_mb=2048, image=None):
    """Execute a project in a locked-down Linux container and return an ephemeral Preview.

    Provide a locally built image ID via image or AIRLATHE_SANDBOX_IMAGE. The host never
    executes project code or imports results into its persistent store. See docs/sandbox.md.
    """
    if isinstance(project, dict):
        _string_keys(project)
    else:
        project = os.fsdecode(project)
    return _preview(dict(action="host_sandbox", project=project,
                         root=os.fsdecode(root) if root is not None else None, targets=targets,
                         start=start, stop=stop, timeout=timeout, memory_mb=memory_mb, image=image))
