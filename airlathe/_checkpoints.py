"""Independent checks for saved processor state in v1 run manifests."""

import hashlib
import json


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
