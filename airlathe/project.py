"""Plain JSON projects, graph validation, and portable render inputs."""

import hashlib
import json
from pathlib import Path


def canonical(x):
    return json.dumps(x, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def digest(x):
    return hashlib.sha256(canonical(x)).hexdigest()


def sha(path):
    with Path(path).open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def save(project, path):
    """Validate and atomically write an editable, sorted UTF-8 JSON project. Returns its path."""
    from . import _native
    _string_keys(project)
    _native.invoke(dict(action="save_project", project=project, path=str(Path(path))))
    return Path(path)


def load(path):
    """Read a UTF-8 project file and validate the whole graph without executing processors."""
    from . import _native
    return _native.invoke(dict(action="load_project", path=str(Path(path))))


def relative(name):
    from . import _native
    return _native.invoke(dict(action="project_relative", name=name))


def validate(project, targets=None):
    """Return the dependency order after checking the full version 1 project in Rust."""
    from . import _native
    if targets is not None and (not isinstance(targets, (tuple, list)) or not targets
                                or not all(isinstance(x, str) and x for x in targets)):
        raise ValueError("targets must be a nonempty list")
    if not isinstance(project, dict):
        raise ValueError("expected a project object")
    _string_keys(project)
    return _native.invoke(dict(action="validate", project=project, targets=targets))


def _string_keys(project):
    # The JSON encoder silently converts integer keys to strings. Reject
    # these before the native validator sees a different set of ports or IDs.
    pending = [project]
    seen = set()
    while pending:
        item = pending.pop()
        if not isinstance(item, (dict, list, tuple)) or id(item) in seen:
            continue
        seen.add(id(item))
        if isinstance(item, dict):
            if any(not isinstance(k, str) for k in item):
                raise ValueError("expected string keys in project JSON")
            pending.extend(item.values())
        else:
            pending.extend(item)


def dependencies(node):
    from . import _native
    return _native.invoke(dict(action="project_dependencies", node=node))


def snapshot_files(project):
    """Files retained with a project. Only node dependencies affect DSP recipes."""
    from . import _native
    return set(_native.invoke(dict(action="project_files", project=project)))


def _inputs(project, root, store=None):
    from . import _native
    validate(project)
    result = _native.invoke(dict(action="snapshot" if store is not None else "inspect",
                                 root=str(Path(root).resolve()), project=project,
                                 store=str(Path(store).resolve()) if store is not None else None))
    for name, node in project["nodes"].items():
        if node["op"] == "plugin":
            node["binary_sha256"] = result["project"]["nodes"][name]["binary_sha256"]
    return result


def inspect_inputs(project, root):
    """Hash declared inputs and pin plugins on a private copy without publishing."""
    return _inputs(project, root)["files"]


def snapshot(project, root, store, *, metrics=None):
    """Publish a self-contained project directory and return its v1 identity."""
    result = _inputs(project, root, store)
    if metrics is not None:
        metrics.update(result["metrics"])
    return result["snapshot"], result["files"]
