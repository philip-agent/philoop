"""Recipe identities and backward demand propagation. No processor execution."""
import json
import uuid
from pathlib import Path

from . import _checkpoints
from .project import dependencies, digest, validate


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


def recipes(p, order, hashes, env, fresh=False, *, issue=False):
    """None is a non-reusable recipe, including downstream of a volatile port.

    Only committing renders mint private keys for these objects. Never invent
    a future cache hit for an impure node or its descendants in a dry run.
    """
    keys = {}
    for name in order:
        node = p["nodes"][name]
        links = {port: keys[src] for port, src in node.get("inputs", {}).items()}
        reuse = node.get("cache", node["op"] != "plugin") and not fresh
        if not issue and (not reuse or None in links.values()):
            keys[name] = None
            continue
        nonce = None if reuse else uuid.uuid4().hex
        files = {f: hashes[f] for f in dependencies(node)}
        runtime = node_environment(env, node["op"])
        keys[name] = digest([runtime, p["rate"], p["frames"], p.get("seed", 0),
                             name, node, links, files, nonce])
    return keys


def _reason(name, p, hashes, env, fresh, base, changed):
    node = p["nodes"][name]
    if fresh:
        return ["fresh"]
    if not node.get("cache", node["op"] != "plugin"):
        return ["volatile"]
    reasons = []
    if base:
        old, manifest = base
        if name not in old["nodes"]:
            reasons.append("new_node")
        else:
            previous = old["nodes"][name]
            reasons.extend(k for k in sorted(previous.keys() | node.keys())
                           if k not in node or k not in previous or digest(previous[k]) != digest(node[k]))
            if any(hashes[f] != manifest["files"].get(f) for f in dependencies(node)):
                reasons.append("file_content")
        if old["frames"] != p["frames"] or old["rate"] != p["rate"]:
            reasons.append("timeline")
        if old.get("seed", 0) != p.get("seed", 0):
            reasons.append("seed")
        previous_env = node_environment(manifest["environment"], node["op"])
        if previous_env != node_environment(env, node["op"]):
            reasons.append("environment")
    if changed:
        reasons.append("upstream")
    return reasons or ["cache_miss"]


def _estimate(name, op, frames, base):
    """Linear projection of a comparable measured DSP phase. Never count a hit as a sample."""
    if base:
        old, manifest = base
        info = manifest["nodes"].get(name, {})
        if old["nodes"].get(name, {}).get("op") == op and info.get("cached") is False:
            seconds = info.get("timing", {}).get("process")
            if seconds is not None:
                return seconds * frames / old["frames"]
    return None


def _demand(needed, name, a, b):
    lo, hi = needed.get(name, (a, b))
    needed[name] = min(a, lo), max(b, hi)


def object_meta(folder):
    """A published object is complete even before the worker verifies content hashes."""
    if not (folder / "audio.npy").is_file() or not (folder / "meta.json").is_file():
        raise ValueError(f"incomplete object: {folder}")
    meta = json.loads((folder / "meta.json").read_bytes())
    if "sha256" not in meta or ("state_sha256" in meta) != (folder / "state.bin").is_file():
        raise ValueError(f"incomplete object: {folder}")
    _checkpoints.check_layout(folder, meta)
    return meta


def _meta(store, key):
    if key is None:
        return None
    folder = store / "objects" / key
    return object_meta(folder) if folder.exists() else None


def build(p, order, hashes, env, root, store, targets, *, start=None, stop=None,
          fresh=False, base=None, retain="all", pinned=None):
    """Full jobs visit all dependencies. A preview can stop at a cached frontier."""
    from . import _sample, audio

    partial = start is not None or stop is not None
    total = p["frames"]
    span = window(p, start, stop) if partial else (0, total)
    keys = recipes(p, order, hashes, env, fresh)
    prefixes = {}
    if base:
        old, manifest = base
        prior = recipes(old, validate(old, list(old["nodes"])), manifest["files"], manifest["environment"])
        if partial and not fresh:
            # A patch executable change already invalidates that node's key and
            # its dependents. Keep checkpoint proofs on independent branches.
            same_runtime = node_environment(env) == node_environment(manifest["environment"])
            prefixes = _checkpoints.prefixes(p, order, hashes, same_runtime, keys, base, prior)
    needed = {name: span for name in targets}
    entries = {}
    for name in reversed(order):
        node = p["nodes"][name]
        key = keys[name]
        want = needed.get(name) if partial else span
        row = entries[name] = dict(op=node["op"], key=key, requested=list(want) if want else None,
                                   span=None, action="skip", reasons=["behind_cache"], channels=None)
        if not want:
            continue
        cached = (pinned.get(key) if pinned is not None else _meta(store, key))
        a, b = want
        info = manifest["nodes"].get(name, {}) if prefixes else {}
        safe = prefixes.get(name, 0)
        if prefixes:
            row["unchanged_prefix"] = safe
        if cached is not None:
            _checkpoints.check_contract(cached, node, total, key)
            row.update(action="read", reasons=["cache_hit"], channels=cached["stats"]["channels"])
            if pinned is not None:
                row["object_key"] = cached["key"]
        elif (safe >= b and info.get("retained", True)
              and info.get("recipe", info.get("key")) == prior.get(name)):
            row.update(action="read", reasons=["unchanged_prefix"], channels=info["stats"]["channels"],
                       object_key=info["key"], from_base=True, base_recipe=prior[name])
        else:
            caps = node.get("capabilities", {})
            action = "compute"
            if partial and "block" in caps:
                block = caps["block"]
                if safe and info.get("retained"):
                    _checkpoints.check_contract(info, node, total, prior[name])
                point = _checkpoints.select(info, prior[name], min(safe, a)) if safe else None
                a = point["frame"] if point else 0
                b = min(total, ((b+block-1) // block)*block)
                if point:
                    row["resume"] = dict(frame=a, bytes=point["size"], object_key=info["key"])
                row["input_span"] = [a, min(total, b + caps.get("lookahead", 0))]
            elif partial and node["op"] == "python" and caps.get("range"):
                a, b = max(0, a-caps.get("history", 0)), min(total, b+caps.get("lookahead", 0))
            elif partial and node["op"] in ("python", "plugin", "patch"):
                a, b = 0, total
                action = "full"
                row["fallback"] = "requires_full_timeline"
            row.update(action=action, channels=caps.get("channels"))
            input_stop = row.get("input_span", (a, b))[1]
            for src in node.get("inputs", {}).values():
                _demand(needed, src, a, input_stop)
        row["span"] = [a, b]

    levels = []
    costs = dict(known_audio_bytes=0, known_new_audio_bytes=0, unknown_channels=[],
                 estimated_process_seconds=0.0, unestimated_nodes=[],
                 compute_frames=0, read_frames=0, retained_nodes=[], full_fallbacks=[],
                 checkpoint_bytes=0, resumed_nodes=[])
    for name in order:
        row = entries[name]
        if row["action"] == "skip":
            continue
        a, b = row["span"]
        node = p["nodes"][name]
        parents = sorted(set(node.get("inputs", {}).values()))
        hit = row["action"] == "read"
        deps = [] if partial and hit else parents
        level = 1 + max((entries[src]["level"] for src in deps), default=-1)
        row.update(level=level, dependencies=deps)
        if level == len(levels):
            levels.append([])
        levels[level].append(name)
        if not hit:
            estimate = _estimate(name, node["op"], b-a, base)
            row["estimated_process_seconds"] = estimate
            if estimate is None:
                costs["unestimated_nodes"].append(name)
            else:
                costs["estimated_process_seconds"] += estimate
            row["uncached_inputs"] = [src for src in parents if entries[src]["action"] != "read"]
            # A newly edited input can already be warm in another branch. Conversely,
            # discarded signals of an identical recipe need work without having changed.
            changed = row["uncached_inputs"]
            if base:
                changed = [src for src in parents if keys[src] is None or keys[src] != prior.get(src)]
                row["changed_inputs"] = changed
            row["reasons"] = _reason(name, p, hashes, env, fresh, base, changed)
            if node["op"] == "patch":
                row["channels"] = len(node["graph"]["outputs"])
            elif node["op"] == "sample":
                info = audio.info(Path(root) / node["files"]["audio"])
                row["channels"] = info["channels"]
                row["source_span"] = list(_sample.source_span(node.get("params", {}), p["rate"], a, b, info))
            elif node["op"] == "mix":
                widths = [entries[src]["channels"] for src in parents]
                known = {w for w in widths if w and w != 1}
                if len(known) > 1:
                    raise ValueError(f"{name}: mix expects matched channels or mono")
                if known or None not in widths:
                    row["channels"] = max(known or {1})
        if row["action"] == "full":
            costs["full_fallbacks"].append(name)
        if "resume" in row:
            costs["checkpoint_bytes"] += row["resume"]["bytes"]
            costs["resumed_nodes"].append(name)
        costs["read_frames" if hit else "compute_frames"] += b-a
        keep = not partial and (retain == "all" or (retain == "targets" and name in targets))
        if keep:
            costs["retained_nodes"].append(name)
        row["audio_bytes"] = 4 * (b-a) * row["channels"] if row["channels"] else None
        if row["audio_bytes"] is None:
            costs["unknown_channels"].append(name)
        else:
            costs["known_audio_bytes"] += row["audio_bytes"]
            if keep and not hit:
                costs["known_new_audio_bytes"] += row["audio_bytes"]
    if costs["unestimated_nodes"]:
        costs["estimated_process_seconds"] = None
    return dict(version=1, mode="preview" if partial else "render", span=list(span),
                project_frames=total, rate=p["rate"], targets=targets, fresh=fresh,
                retain=retain, snapshot=digest([p, hashes]), levels=levels, totals=costs,
                nodes={name: entries[name] for name in order})
