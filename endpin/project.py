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


COMMON = {"op", "inputs", "cache"}
CONTROLS = {"params", "automation", "files"}
FIELDS = {"python": CONTROLS | {"source", "function", "events", "capabilities"},
          "sample": CONTROLS, "mix": CONTROLS, "patch": {"graph"},
          "plugin": CONTROLS | {"path", "index", "binary_sha256"}}


def _patch(name, node, ports):
    """Check the Batch boundary and declared width. Rust compiles the internal graph."""
    if ports.keys() - {"input", "backing"}:
        raise ValueError(f"{name}: patch accepts only input and backing ports")
    graph = _mapping(node.get("graph"), name + ".graph")
    if graph.keys() != {"nodes", "outputs"}:
        raise ValueError(f"{name}: patch graph requires nodes and outputs")
    nodes = _mapping(graph["nodes"], name + ".graph.nodes")
    if not 1 <= len(nodes) <= 1024:
        raise ValueError(f"{name}: expected 1 to 1024 patch nodes")
    for key, spec in nodes.items():
        if len(key.encode("utf8")) > 128:
            raise ValueError(f"{name}: patch IDs may use at most 128 UTF-8 bytes")
        op = _mapping(spec, f"{name}.graph.nodes.{key}").get("op")
        if op not in ("input", "backing", "control", "sine", "add", "mul", "sub",
                      "tanh", "abs", "sin", "lowpass", "delay"):
            raise ValueError(f"{name}.{key}: unknown patch op {op!r}")
    outputs = graph["outputs"]
    if (not isinstance(outputs, list) or not 1 <= len(outputs) <= 256 or
            any(not isinstance(k, str) or k not in nodes for k in outputs)):
        raise ValueError(f"{name}: expected 1 to 256 patch outputs naming graph nodes")


def _capabilities(name, value):
    caps = _mapping(value, name + ".capabilities")
    minimum = {"history": 0, "lookahead": 0, "channels": 1, "block": 1, "checkpoint_every": 1}
    flags = {"range", "event_causal"}
    if caps.keys() - minimum.keys() - flags:
        raise ValueError(f"{name}: unknown processor capability")
    for field in flags:
        if field in caps and type(caps[field]) is not bool:
            raise ValueError(f"{name}: {field} must be boolean")
    for field, lower in minimum.items():
        if field in caps and (type(caps[field]) is not int or caps[field] < lower):
            raise ValueError(f"{name}: invalid {field}")
    if "checkpoint_every" in caps and "block" not in caps:
        raise ValueError(f"{name}: checkpoint_every requires block")
    if caps.get("range"):
        if "block" in caps:
            raise ValueError(f"{name}: block and range=true are mutually exclusive")
    else:
        if {"history", "event_causal"} & caps.keys():
            raise ValueError(f"{name}: history and event_causal require range=true")
        if "lookahead" in caps and "block" not in caps:
            raise ValueError(f"{name}: lookahead requires range=true or block")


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
            _capabilities(name, node.get("capabilities", {}))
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
        elif op == "patch":
            _patch(name, node, ports)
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


def _input(root, name):
    path = (root / name).resolve(strict=True)
    if not path.is_relative_to(root):
        raise ValueError(f"input escapes project: {name}")
    if not path.is_file():
        raise ValueError(f"input must be a regular file: {name}")
    return path


def inspect_inputs(project, root):
    """Hash declared inputs without publishing anything. Pin plugins on the private project copy."""
    validate(project)
    root = Path(root).resolve()
    hashes = {}
    paths = set()
    for node in project["nodes"].values():
        for name in dependencies(node):
            if name in hashes:
                continue
            if Path(name) in paths:
                raise ValueError(f"conflicting project filenames: {name}")
            paths.add(Path(name))
            hashes[name] = sha(_input(root, name))
        if node["op"] == "plugin":
            actual = sha(node["path"])
            if node.setdefault("binary_sha256", actual) != actual:
                raise ValueError(f"plugin binary changed: {node['path']}")
    return hashes


def preview_inputs(project, root, directory, report, hashes):
    """Freeze only files read by custom code. Built-in WAVs are read in place and rechecked."""
    files, waves = set(), set()
    for name, row in report["nodes"].items():
        if row["action"] in ("compute", "full"):
            node = project["nodes"][name]
            if node["op"] == "sample":
                waves.add(node["files"]["audio"])
            else:
                files.update(dependencies(node))
    directory.mkdir()
    copied = 0
    for name in sorted(files):
        dest = directory / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        with _input(root, name).open("rb") as src, dest.open("xb") as dst:
            shutil.copyfileobj(src, dst)
        if sha(dest) != hashes[name]:
            raise ValueError(f"input changed during preview: {name}")
        copied += dest.stat().st_size
    save(project, directory / "project.json")
    return copied, waves


def _asset(folder, source, expected):
    """Return bytes newly published by this writer. Never link a mutable source into the store."""
    if not folder.exists():
        with tempfile.TemporaryDirectory(dir=folder.parent) as directory:
            tmp = Path(directory)
            shutil.copyfile(source, tmp / "data")
            if sha(tmp / "data") != expected:
                raise ValueError(f"input changed during snapshot: {source.name}")
            publish(tmp, folder)
            if not tmp.exists():
                return (folder / "data").stat().st_size
    # An earlier render or concurrent publisher won. Verify its bytes before linking.
    data = folder / "data"
    if folder.is_symlink() or data.is_symlink() or not data.is_file() or sha(data) != expected:
        raise ValueError(f"corrupt asset: {expected}")
    return 0


def _attach(blob, dest, expected):
    """Materialize a snapshot path and return bytes required by copy fallback."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.link(blob, dest)
    except FileExistsError:
        raise ValueError(f"conflicting project filenames: {dest.name}") from None
    except OSError:
        # Hard links may be unsupported or the per-file link count exhausted.
        with blob.open("rb") as src, dest.open("xb") as dst:
            shutil.copyfileobj(src, dst)
        if sha(dest) != expected:
            raise ValueError(f"corrupt asset copy: {expected}")
        return dest.stat().st_size
    return 0


def _verify_snapshot(dest, hashes):
    # Existing snapshots also include legacy stores with fully independent files.
    if (digest([load(dest / "project.json"), hashes]) != dest.name
            or any(sha(_input(dest, name)) != h for name, h in hashes.items())):
        raise ValueError(f"modified snapshot {dest}. Copy edits out and move it aside")


def snapshot(project, root, store, *, metrics=None):
    """Freeze inputs in the content store and publish a self-contained project directory."""
    root, store = Path(root).resolve(), Path(store).resolve()
    hashes = inspect_inputs(project, root)
    key = digest([project, hashes])
    dest = store / "projects" / key
    added = fallback = 0
    if dest.exists():
        _verify_snapshot(dest, hashes)
    else:
        assets = store / "assets"
        assets.mkdir(parents=True, exist_ok=True)
        dest.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=dest.parent) as directory:
            tmp = Path(directory)
            ready = set()
            for name, h in hashes.items():
                if h not in ready:
                    added += _asset(assets / h, _input(root, name), h)
                    ready.add(h)
                fallback += _attach(assets / h / "data", tmp / name, h)
            save(project, tmp / "project.json")
            publish(tmp, dest)
            if tmp.exists():
                fallback = 0
                _verify_snapshot(dest, hashes)
    if metrics is not None:
        sizes = {h: (dest / name).stat().st_size for name, h in hashes.items()}
        unique = sum(sizes.values())
        metrics.update(asset_bytes=sum(sizes[h] for h in hashes.values()), unique_bytes=unique,
                       added_bytes=added, reused_bytes=unique - added, fallback_bytes=fallback)
    return key, hashes
