"""Causal prefix proofs and byte-addressed, immutable processor states."""

import hashlib
import itertools
import json

from .project import canonical, dependencies, digest, load


def baseline(path):
    """Check the snapshot identity without reading unrelated signals or executing code."""
    from . import Render

    run = Render(path)
    old, m = load(run.project), run.manifest
    if digest([old, m["files"]]) != m["snapshot"]:
        raise ValueError("baseline snapshot project changed")
    if set(m["files"]) != {f for n in old["nodes"].values() for f in dependencies(n)}:
        raise ValueError("baseline files differ from snapshot")
    return (old, m), run.store


def _first_event(left, right, end):
    def ordered(node):
        return sorted(node.get("events", []), key=lambda e: e["frame"])

    for a, b in itertools.zip_longest(ordered(left), ordered(right)):
        if canonical(a) != canonical(b):
            return min(e["frame"] for e in (a, b) if e is not None)
    return end


def prefixes(p, order, hashes, same_runtime, keys, base, prior):
    """Conservative exclusive end of unchanged output from frame zero, in dependency order."""
    old, manifest = base
    end = p["frames"]
    if (not same_runtime or old["rate"] != p["rate"] or end != old["frames"]
            or old.get("seed", 0) != p.get("seed", 0)):
        return dict.fromkeys(order, 0)
    same = {}
    for name in order:
        node = p["nodes"][name]
        same[name] = 0
        if keys[name] is None or prior.get(name) is None:
            continue
        if keys[name] == prior[name]:
            same[name] = end
            continue
        caps = node.get("capabilities", {})
        block = caps.get("block")
        if not (block or caps.get("range") or node["op"] == "mix"):
            continue
        previous = old["nodes"][name]
        if any(hashes[f] != manifest["files"].get(f) for f in dependencies(node)):
            continue
        # User code can inspect raw curves, parameters and file contents at any time.
        # Only block-local events or an explicit promise permit a later edit boundary.
        local = end
        if block or caps.get("event_causal"):
            def definition(n):
                return {k: v for k, v in n.items() if k != "events"}
            if canonical(definition(node)) != canonical(definition(previous)):
                continue
            local = _first_event(previous, node, end)
        elif canonical(node) != canonical(previous):
            continue
        upstream = min((same[src] for src in node.get("inputs", {}).values()), default=end)
        if upstream < end:
            upstream = max(0, upstream - caps.get("lookahead", 0))
        at = min(local, upstream)
        if block and at < end:
            at -= at % block
        same[name] = at
    return same


def select(info, recipe, limit):
    """Select the latest stored boundary at or before the safe prefix and requested start."""
    index = info.get("checkpoints")
    if not index or not info.get("retained", True) or recipe is None:
        return None
    if index["recipe"] != recipe:
        raise ValueError("checkpoint recipe differs from the baseline")
    for point in reversed(index["points"]):
        if point["frame"] <= limit:
            return point
    return None


def check_contract(meta, node, frames, recipe):
    """Bind the index to this processor's actual grid, even on an ordinary cache hit."""
    if "recipe" in meta and meta["recipe"] != recipe:
        raise ValueError("object recipe differs from processor contract")
    caps = node.get("capabilities", {})
    interval = caps.get("block", 0) * caps.get("checkpoint_every", 0)
    count = (frames - 1) // interval if interval and recipe is not None else 0
    index = meta.get("checkpoints")
    if not count and index is None:
        return
    if (not count or not index or index["recipe"] != recipe or len(index["points"]) != count
            or any(point["frame"] != i * interval for i, point in enumerate(index["points"], 1))):
        raise ValueError("checkpoint index differs from processor contract")


class Writer:
    """Stream opaque state to one job-local file rather than retaining it all in RAM."""

    def __init__(self, stream, recipe):
        self.stream = stream
        self.index = dict(recipe=recipe, points=[], bytes=0)

    def save(self, frame, state):
        self.index["points"].append(dict(frame=frame, offset=self.stream.tell(), size=len(state),
                                         sha256=hashlib.sha256(state).hexdigest()))
        self.stream.write(state)
        self.index["bytes"] += len(state)


def check_layout(folder, meta):
    path = folder / "checkpoints.bin"
    index = meta.get("checkpoints")
    if index is None:
        if path.exists():
            raise ValueError("unexpected checkpoint file")
        return
    if not path.is_file() or path.stat().st_size != index["bytes"]:
        raise ValueError("incomplete checkpoint file")
    offset = frame = 0
    for point in index["points"]:
        if (type(point["frame"]) is not int or type(point["size"]) is not int or
                type(point["offset"]) is not int or
                not frame < point["frame"] < meta["stats"]["frames"] or
                point["offset"] != offset or point["size"] < 0):
            raise ValueError("invalid checkpoint index")
        offset += point["size"]
        frame = point["frame"]
    if offset != index["bytes"] or not frame:
        raise ValueError("invalid checkpoint length")


def _read(stream, point):
    stream.seek(point["offset"])
    data = stream.read(point["size"])
    if len(data) != point["size"] or hashlib.sha256(data).hexdigest() != point["sha256"]:
        raise ValueError(f"corrupt checkpoint at frame {point['frame']}")
    return data


def verify(folder, meta):
    check_layout(folder, meta)
    if "checkpoints" in meta:
        with (folder / "checkpoints.bin").open("rb") as stream:
            for point in meta["checkpoints"]["points"]:
                _read(stream, point)


def restore(folder, info, frame):
    """Verify exactly the state being resumed against the run, not just the object's metadata."""
    meta = json.loads((folder / "meta.json").read_bytes())
    if info.get("checkpoints") != meta.get("checkpoints"):
        raise ValueError("checkpoint metadata changed")
    check_layout(folder, meta)
    for point in info.get("checkpoints", {}).get("points", []):
        if frame == point["frame"]:
            with (folder / "checkpoints.bin").open("rb") as stream:
                return _read(stream, point)
    raise KeyError(f"no checkpoint at frame {frame}")


def continue_from(folder, info, frame, writer):
    """Authenticate earlier states before including them in a standalone revision."""
    check_layout(folder, info)
    with (folder / "checkpoints.bin").open("rb") as stream:
        for point in info["checkpoints"]["points"]:
            if writer is not None or point["frame"] == frame:
                state = _read(stream, point)
                if writer is not None:
                    writer.save(point["frame"], state)
                if point["frame"] == frame:
                    return state
    raise ValueError(f"missing checkpoint at frame {frame}")
