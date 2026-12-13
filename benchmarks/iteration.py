"""Time edits through the first usable five-second clip. Run with --quick for a smoke test."""

import argparse
import json
import sys
import tempfile
from collections import defaultdict
from copy import deepcopy
from pathlib import Path
from statistics import median
from time import perf_counter

import numpy as np

CHECKOUT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(CHECKOUT))
import airlathe as ep
from airlathe import audio

GLASS = CHECKOUT / "examples" / "glass"
MEMORY_MB = 4096


def score(quick):
    project = ep.load(GLASS / "project.json")
    nodes, rate = project["nodes"], project["rate"]
    if not quick:
        original = project["frames"]
        project["frames"] = 180 * rate
        # Repeat eight bars at 100 BPM nine times, leaving the remaining time for tails.
        period = 32 * rate * 60 // 100
        for node in nodes.values():
            if "events" in node:
                node["events"] = [dict(hit, frame=hit["frame"] + i * period)
                                  for i in range(9) for hit in node["events"]]
            for curve in node.get("automation", {}).values():
                for point in curve["points"]:
                    point[0] = round(point[0] * (project["frames"] - 1) / (original - 1))
        points = nodes["print"]["automation"]["out"]["points"]
        points[1][0], points[-1][0] = 173 * rate, project["frames"] - 1
    limit = (15 if quick else 165) * rate
    onset = max(e["frame"] for e in nodes["tines"]["events"] if e["frame"] <= limit)
    return project, onset


def edit(project, mode, onset, amount):
    revision = deepcopy(project)
    nodes, rate = revision["nodes"], revision["rate"]
    if mode == "gain":
        points = nodes["print"]["automation"]["out"]["points"]
        gain = points[0][1]
        points[1:1] = [[onset, gain], [onset + rate // 2, gain * (.9 - .24 * amount)],
                       [onset + rate, gain]]
    else:
        hit = next(e for e in nodes["tines"]["events"] if e["frame"] == onset)
        hit["velocity"] *= .86 - .21 * amount
    return revision


def stored_bytes(store):
    """Sum file lengths once per physical file, including hard-linked snapshots."""
    sizes = {}
    for path in store.rglob("*"):
        if path.is_file():
            info = path.stat()
            sizes[info.st_dev, info.st_ino or path] = info.st_size
    return sum(sizes.values())


def measure(rows, name, directory, method, project, *, excerpt=None, **kwargs):
    before = stored_bytes(directory)
    start = perf_counter()
    result = method(project, **kwargs)
    clip = result.audio() if excerpt is None else result.audio()[:, excerpt]
    clip = clip.copy()
    elapsed = perf_counter() - start
    row = dict(ms=1000 * elapsed, growth_bytes=stored_bytes(directory) - before)
    if excerpt is not None:
        nodes = result.manifest["nodes"].values()
        row["cache_hits"] = sum(n["cached"] for n in nodes)
        row["snapshot_ms"] = 1000 * result.manifest["snapshot_seconds"]
        for phase in ("process", "analyze", "publish", "verify"):
            row[phase + "_ms"] = 1000 * sum(n["timing"][phase] for n in nodes)
        row["other_ms"] = row["ms"] - sum(v for k, v in row.items() if k.endswith("_ms"))
    rows[name].append(row)
    if clip.shape != (2, 5 * project["rate"]) or clip.dtype != np.float32 or not np.isfinite(clip).all():
        raise ValueError(f"{name} returned an invalid clip")
    return result, clip.tobytes()


def song(store, rows, project, onset, repeats):
    rate = project["rate"]
    excerpt = slice(onset - rate, onset + 4 * rate)
    window = dict(start=excerpt.start, stop=excerpt.stop)
    options = dict(root=GLASS, store=store, memory_mb=MEMORY_MB)

    def render(name, p):
        return measure(rows, name, store, ep.render, p, excerpt=excerpt, **options)

    base, reference = render("cold", project)
    start = perf_counter()
    session = base.audition()
    pin_ms = (perf_counter() - start) * 1000
    plans = {}
    for i in range(repeats):
        unchanged, clip = render("unchanged", project)
        if clip != reference or unchanged.manifest["snapshot"] != base.manifest["snapshot"]:
            raise ValueError("unchanged render differs from baseline")
        for mode in ("gain", "note"):
            p = edit(project, mode, onset, i / repeats)
            # Neither preview gets to read an already committed version of this edit.
            if mode == "gain":
                _, pinned = measure(rows, "gain_pinned", store, session.preview, p, **window)
            _, isolated = measure(rows, mode + "_isolated", store, ep.preview, p,
                                  **window, **options)
            if i == 0:
                plan = ep.plan(p, root=GLASS, store=store, base=base, **window)
                plans[mode] = {k: dict(action=n["action"], span=n["span"])
                               for k, n in plan["nodes"].items()}
            _, full = render(mode + "_full", p)
            if full == reference or full != isolated or (mode == "gain" and full != pinned):
                raise ValueError(f"{mode} trial {i} matched the baseline or failed the byte comparison")
    base.verify()
    return dict(rate=rate, frames=project["frames"], window=[excerpt.start, excerpt.stop],
                events=sum(len(n.get("events", [])) for n in project["nodes"].values()),
                mixer=base.manifest["environment"]["mix"]["backend"], pin_ms=round(pin_ms, 3),
                plans=plans, verified_previews=3 * repeats, store_bytes=stored_bytes(store))


def assets(root, rows, rate, frames, repeats):
    store = root / "sample"
    source = root / "dry.wav"
    rng = np.random.default_rng(47)
    audio.write(source, rng.standard_normal((2, frames), dtype=np.float32) * .1, rate)
    p = dict(version=1, frames=frames, rate=rate, output="final", nodes=dict(
        dry=dict(op="sample", files=dict(audio=source.name)),
        final=dict(op="mix", inputs=dict(x="dry"), params=dict(x=.75))))
    options = dict(root=root, store=store, memory_mb=MEMORY_MB)
    excerpt = slice(frames - 6 * rate, frames - rate)

    def render(name):
        return measure(rows, name, store, ep.render, p, excerpt=excerpt, **options)

    base, reference = render("asset_cold")
    before = stored_bytes(store / "projects")
    fallback = 0
    for i in range(repeats):
        p["metadata"] = {"variant": i}
        run, clip = render("asset_metadata")
        run.verify()
        meta = run.manifest["storage"]
        if (clip != reference or ep.load(run.project) != p or meta["added_bytes"] != 0 or
                meta["reused_bytes"] != source.stat().st_size or
                any(not n["cached"] or n["sha256"] != base.manifest["nodes"][k]["sha256"]
                    for k, n in run.manifest["nodes"].items())):
            raise ValueError("metadata revision failed snapshot or reuse checks")
        fallback += meta["fallback_bytes"]
    base.verify()
    return dict(source_bytes=source.stat().st_size, metadata_copy_bytes=fallback,
                metadata_snapshot_growth_bytes=stored_bytes(store / "projects") - before,
                store_bytes=stored_bytes(store))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--quick", action="store_true", help="21.6 seconds, one repeat by default")
    parser.add_argument("--repeats", type=int, help="number of distinct edits of each kind (default 3)")
    args = parser.parse_args()
    repeats = args.repeats if args.repeats is not None else (1 if args.quick else 3)
    if repeats < 1:
        parser.error("--repeats must be positive")
    rows = defaultdict(list)
    project, onset = score(args.quick)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        report = song(root / "song", rows, project, onset, repeats)
        report["assets"] = assets(root, rows, project["rate"], project["frames"], repeats)
    report["repeats"] = repeats
    report["medians"] = {name: {key: round(median(row[key] for row in trials), 3)
                                for key in trials[0]} for name, trials in rows.items()}
    print(json.dumps(report, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
