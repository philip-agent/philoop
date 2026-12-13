"""Plain JSON projects, graph validation, and portable render inputs."""

import hashlib
import json
import os
import uuid
from pathlib import Path


def canonical(x):
    return json.dumps(x, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def digest(x):
    return hashlib.sha256(canonical(x)).hexdigest()


def sha(path):
    with Path(path).open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def atomic_write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f".{uuid.uuid4().hex}.tmp")
    try:
        tmp.write_bytes(data)
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


def save(project, path):
    """Validate and atomically write an editable, sorted UTF-8 JSON project. Returns its path."""
    validate(project)
    atomic_write(Path(path), (json.dumps(project, indent=2, sort_keys=True,
                                        allow_nan=False) + "\n").encode())
    return Path(path)


def load(path):
    """Read a UTF-8 project file and validate the whole graph without executing processors."""
    value = json.loads(Path(path).read_text(encoding="utf-8-sig"))
    validate(value)
    return value


def relative(name):
    if (not isinstance(name, str) or not name or "\\" in name or ":" in name
            or any(x in ("", ".", "..") for x in name.split("/"))
            or name.lower() == "project.json"):
        raise ValueError(f"use a project-relative file path with forward slashes: {name!r}")
    return name


def validate(project, targets=None):
    """Return the dependency order after checking the full version 1 project in Rust."""
    from . import _native
    if targets is not None and (not isinstance(targets, (tuple, list)) or not targets
                                or not all(isinstance(x, str) and x for x in targets)):
        raise ValueError("targets must be a nonempty list")
    if not isinstance(project, dict):
        raise ValueError("expected a project object")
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
    return _native.invoke(dict(action="validate", project=project, targets=targets))


def dependencies(node):
    files = list(node.get("files", {}).values())
    if node["op"] == "python":
        files.append(node["source"])
    return files


def snapshot_files(project):
    """Files retained with a project. Only node dependencies affect DSP recipes."""
    files = set(project.get("attachments", {}).values())
    for node in project["nodes"].values():
        files.update(dependencies(node))
    return files


def _input(root, name):
    path = (root / name).resolve(strict=True)
    if not path.is_relative_to(root):
        raise ValueError(f"input escapes project: {name}")
    if not path.is_file():
        raise ValueError(f"input must be a regular file: {name}")
    return path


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
