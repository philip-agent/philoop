"""Read and verify existing v1 manifests independently of the renderer."""
import json

from . import _checkpoints
from .project import dependencies, digest


def window(project, start, stop):
    if (type(start) is not int or type(stop) is not int or
            not 0 <= start < stop <= project["frames"]):
        raise ValueError("expected 0 <= start < stop <= project frames (integer, stop exclusive)")
    return start, stop


def retention(retain):
    if retain not in ("all", "targets", "metrics"):
        raise ValueError("retain must be all, targets or metrics")
    return retain


def node_environment(env, op=None):
    """An optional patch binary must not change unrelated nodes' recipes."""
    if op == "patch" or "patch_sha256" not in env:
        return env
    return {k: v for k, v in env.items() if k != "patch_sha256"}


def recipes(p, order, hashes, env):
    """None is a non-reusable recipe, including downstream of a volatile port.

    Only committing renders mint private keys for these objects. Never invent
    a future cache hit for an impure node or its descendants in a dry run.
    """
    keys = {}
    for name in order:
        node = p["nodes"][name]
        links = {port: keys[src] for port, src in node.get("inputs", {}).items()}
        reuse = node.get("cache", node["op"] != "plugin")
        if not reuse or None in links.values():
            keys[name] = None
            continue
        files = {f: hashes[f] for f in dependencies(node)}
        runtime = node_environment(env, node["op"])
        keys[name] = digest([runtime, p["rate"], p["frames"], p.get("seed", 0),
                             name, node, links, files, None])
    return keys


def object_meta(folder):
    """A published object is complete even before the worker verifies content hashes."""
    if not (folder / "meta.json").is_file():
        raise ValueError(f"incomplete object: {folder}")
    meta = json.loads((folder / "meta.json").read_bytes())
    if "chunks" in meta:
        from . import _chunks
        if (folder / "audio.npy").exists():
            raise ValueError(f"ambiguous audio layout: {folder}")
        _chunks.check_layout(folder, meta)
    elif not (folder / "audio.npy").is_file():
        raise ValueError(f"incomplete object: {folder}")
    if "sha256" not in meta or ("state_sha256" in meta) != (folder / "state.bin").is_file():
        raise ValueError(f"incomplete object: {folder}")
    _checkpoints.check_layout(folder, meta)
    return meta


def check_reference(manifest, name, info, recipe):
    """Bind a retained signal to its node, including fresh private object keys."""
    # Older fresh runs, before checkpoint support, did not store their
    # deterministic recipe. They remain readable but cannot seed new work.
    if (recipe is not None and ("checkpoint_bytes" in manifest.get("storage", {})
            or "recipe" in info or "chunks" in info or "computed_frames" in info)
            and info.get("recipe", info["key"]) != recipe):
        raise ValueError(f"object recipe differs from node: {name}")
    if any(info["stats"][k] != manifest[k] for k in ("frames", "rate")):
        raise ValueError(f"signal timeline differs from project: {name}")
