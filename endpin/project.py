"""Plain JSON projects, graph validation, and portable render inputs."""

import hashlib
import json
import math
import os
import re
import shutil
import tempfile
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


def _mapping(value, where):
    if not isinstance(value, dict) or not all(isinstance(k, str) and k for k in value):
        raise ValueError(f"{where}: expected an object with nonempty string keys")
    return value


def _number(x):
    return type(x) in (int, float) and math.isfinite(x)


COMMON = {"op", "inputs", "params", "automation", "files", "cache"}
FIELDS = {"python": {"source", "function", "events"}, "sample": set(), "mix": set(),
          "plugin": {"path", "index", "binary_sha256"}}


def validate(project, targets=None):
    """Return the requested dependency order. Check all nodes, including unused branches."""
    _mapping(project, "project")
    extra = project.keys() - {"version", "rate", "frames", "output", "seed", "nodes", "metadata"}
    if extra or project.get("version") != 1 or type(project["version"]) is not int:
        raise ValueError(f"expected version 1, unexpected fields {sorted(extra)}")
    for name in ("frames", "rate", "seed"):
        x = project.get(name, 0)
        if type(x) is not int or x < (0 if name == "seed" else 1):
            raise ValueError(f"invalid {name}")
    nodes = _mapping(project.get("nodes"), "nodes")
    if not isinstance(project.get("output"), str) or project["output"] not in nodes:
        raise ValueError("output must name a node")
    n = project["frames"]
    for name, node in nodes.items():
        _mapping(node, name)
        op = node.get("op")
        if not isinstance(op, str) or op not in FIELDS:
            raise ValueError(f"{name}: unknown op {op!r}")
        extra = node.keys() - COMMON - FIELDS[op]
        if extra:
            raise ValueError(f"{name}: unknown fields {sorted(extra)}")
        if type(node.get("cache", True)) is not bool:
            raise ValueError(f"{name}: cache must be boolean")
        ports, params, curves, files = [_mapping(node.get(f, {}), name+"."+f)
                                        for f in ("inputs", "params", "automation", "files")]
        for path in files.values():
            relative(path)
        for src in ports.values():
            if not isinstance(src, str) or src not in nodes:
                raise ValueError(f"{name}: missing input node {src}")
        for param, curve in curves.items():
            _mapping(curve, param)
            if (curve.keys() != {"mode", "points"} or curve["mode"] not in ("step", "linear")
                    or not isinstance(curve["points"], list) or not curve["points"]):
                raise ValueError(f"{name}.{param}: expected step/linear curve with points")
            prev = -1
            for point in curve["points"]:
                if (not isinstance(point, list) or len(point) != 2 or type(point[0]) is not int
                        or not prev < point[0] < n or not _number(point[1])):
                    raise ValueError(f"{name}.{param}: expected increasing [frame, value] in range")
                prev = point[0]
        controls = params.keys() | curves.keys()
        if op == "python":
            relative(node.get("source"))
            if not isinstance(node.get("function", "process"), str):
                raise ValueError(f"{name}: expected function name")
            if not isinstance(node.get("events", []), list):
                raise ValueError(f"{name}: expected events list")
            for event in node.get("events", []):
                frame = _mapping(event, name).get("frame")
                if type(frame) is not int or not 0 <= frame < n:
                    raise ValueError(f"{name}: event frame outside [0, {n})")
        elif op == "sample":
            if ports or set(files) != {"audio"} or controls - {"start", "offset", "speed", "gain"}:
                raise ValueError(f"{name}: sample expects files.audio and start/offset/speed/gain")
            if curves.keys() - {"gain"} or not all(_number(x) for x in params.values()):
                raise ValueError(f"{name}: only gain is automatable")
            for key in ("start", "offset"):
                if type(params.get(key, 0)) is not int or params.get(key, 0) < 0:
                    raise ValueError(f"{name}: {key} is a nonnegative frame number")
        elif op == "mix":
            if not ports or files or controls - ports.keys() or not all(_number(x) for x in params.values()):
                raise ValueError(f"{name}: expected input ports and matching gain controls")
        elif op == "plugin":
            if (set(ports) != {"audio"} or files.keys() - {"state"} or
                    not isinstance(node.get("path"), str) or
                    not Path(node.get("path", "")).is_absolute() or
                    Path(node["path"]).suffix.lower() not in (".clap", ".vst3") or
                    type(node.get("index", 0)) is not int or node.get("index", 0) < 0):
                raise ValueError(f"{name}: expected inputs.audio, absolute plugin path and valid index")
            if "binary_sha256" in node and (not isinstance(node["binary_sha256"], str)
                    or not re.fullmatch("[a-f0-9]{64}", node["binary_sha256"])):
                raise ValueError(f"{name}: invalid plugin digest")
            if (any(not k.isascii() or not k.isdigit() or str(int(k)) != k for k in controls)
                    or any(c["mode"] != "step" for c in curves.values())
                    or not all(_number(x) for x in params.values())):
                raise ValueError(f"{name}: plugin needs numeric IDs, numeric values and step automation")
    canonical(project)
    seen, pending, order = set(), set(), []

    def visit(key):
        # Iterative postorder keeps deep generated graphs independent of recursion limits.
        stack = [(key, False)]
        while stack:
            name, exiting = stack.pop()
            if name in seen:
                continue
            if exiting:
                pending.remove(name)
                seen.add(name)
                order.append(name)
                continue
            if name not in nodes:
                raise ValueError(f"unknown target: {name}")
            if name in pending:
                raise ValueError(f"routing cycle at {name}, put feedback inside a processor")
            pending.add(name)
            stack.append((name, True))
            sources = nodes[name].get("inputs", {}).values()
            stack.extend((src, False) for src in sorted(sources, reverse=True))

    if targets is None:
        targets = [project["output"]]
    if (not isinstance(targets, (tuple, list)) or not targets
            or not all(isinstance(x, str) and x for x in targets)):
        raise ValueError("targets must be a nonempty list")
    for key in targets:
        visit(key)
    requested = order.copy()
    for key in nodes:
        visit(key)
    return requested


def dependencies(node):
    files = list(node.get("files", {}).values())
    if node["op"] == "python":
        files.append(node["source"])
    return files


def publish(tmp, dest):
    """Atomic directory publish. Another process may have won the same race."""
    try:
        tmp.rename(dest)
    except OSError:
        if not dest.is_dir():
            raise


def snapshot(project, root, store):
    """Freeze declared inputs, pin external native modules, and return identity and file hashes."""
    parent = store / "projects"
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=parent) as directory:
        tmp = Path(directory)
        hashes = {}
        for node in project["nodes"].values():
            for file in dependencies(node):
                if file in hashes:
                    continue
                src = (root / file).resolve(strict=True)
                if not src.is_relative_to(root):
                    raise ValueError(f"input escapes project: {file}")
                dst = tmp / file
                dst.parent.mkdir(exist_ok=True, parents=True)
                if dst.exists():
                    raise ValueError(f"conflicting project filenames: {file}")
                shutil.copyfile(src, dst)
                hashes[file] = sha(dst)
            if node["op"] == "plugin":
                actual = sha(node["path"])
                if node.setdefault("binary_sha256", actual) != actual:
                    raise ValueError(f"plugin binary changed: {node['path']}")
        save(project, tmp / "project.json")
        key = digest([project, hashes])
        dest = parent / key
        publish(tmp, dest)
        if load(dest / "project.json") != project or any(sha(dest / f) != h for f, h in hashes.items()):
            raise ValueError(f"modified snapshot {dest}. Copy edits out and move it aside")
        return key, hashes
