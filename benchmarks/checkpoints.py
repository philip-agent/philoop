"""Compare replay from frame zero with checkpointed previews of late note edits."""

import argparse
import json
import sys
import tempfile
from collections import defaultdict
from pathlib import Path
from statistics import median

if __package__:
    from . import iteration
else:
    import iteration

import airlathe as ep

TAPS = ["print", "tines", "send", "space", "harmony", "duck", "sum"]


def work(clip):
    """Summarize the executed plan, including the actual restore positions."""
    plan = clip.manifest["plan"]
    nodes = {}
    for name, row in plan["nodes"].items():
        span = row["span"]
        nodes[name] = dict(action=row["action"], span=span,
                           frames=span[1] - span[0] if span else 0,
                           resume_frame=(row.get("resume") or {}).get("frame"))
    return dict(nodes=nodes, compute_frames=plan["totals"]["compute_frames"],
                read_frames=plan["totals"]["read_frames"])


def benchmark(store, quick, repeats):
    sys.path.insert(0, str(iteration.GLASS))
    from blocks import adapt

    score, onset = iteration.score(quick)
    project = adapt(score)
    rate = project["rate"]
    excerpt = slice(onset - rate, onset + 4 * rate)
    options = dict(root=iteration.GLASS, memory_mb=iteration.MEMORY_MB)
    window = dict(start=excerpt.start, stop=excerpt.stop, store=store, **options)
    timings, plans = defaultdict(list), {}
    base, original = iteration.measure(timings, "baseline", store, ep.render, project,
                                       store=store, excerpt=excerpt, **options)
    initial_size = iteration.stored_bytes(store)

    for i in range(repeats):
        revision = iteration.edit(project, "note", onset, i / repeats)
        # Both workers can reuse unchanged signals. Alternate the order to spread
        # filesystem warming across the two paths. Neither can hit the edited mix.
        clips = {}
        modes = ["from_zero", "restored"]
        for mode in modes if i % 2 == 0 else reversed(modes):
            extra = {"base": base} if mode == "restored" else {}
            result, clips[mode] = iteration.measure(timings, mode, store, ep.preview,
                                                     revision, **window, **extra)
            summary = work(result)
            for name in ("space", "duck"):
                node = summary["nodes"][name]
                frame = node["resume_frame"] or 0
                valid = 0 < frame <= excerpt.start if mode == "restored" else frame == 0
                if not valid or not node["span"] or node["span"][0] != frame:
                    raise ValueError(f"unexpected {mode} resume frame for {name}: {frame}")
            if timings[mode][-1]["growth_bytes"]:
                raise ValueError(f"{mode} preview changed persistent storage")
            plans.setdefault(mode, summary)

        # Keep reference runs separate from the baseline and drop them between trials.
        # Fetch all seven changed taps once outside the single-target timings.
        with tempfile.TemporaryDirectory() as tmp:
            fresh = ep.render(revision, store=tmp, targets=TAPS if i == 0 else ["print"],
                              fresh=True, retain="targets", **options)
            reference = fresh.audio()[:, excerpt].tobytes()
            if original == reference or any(data != reference for data in clips.values()):
                raise ValueError(f"trial {i} was unchanged or failed the full-render comparison")
            if i == 0:
                for extra in ({}, {"base": base}):
                    taps = ep.preview(revision, targets=TAPS, **window, **extra)
                    for name in TAPS:
                        if taps.audio(name).tobytes() != fresh.audio(name)[:, excerpt].tobytes():
                            raise ValueError(f"full-render mismatch for {name}, restored={bool(extra)}")

    base.verify()
    if iteration.stored_bytes(store) != initial_size:
        raise ValueError("the baseline store grew during verification")
    return dict(rate=rate, frames=project["frames"], edit_frame=onset,
                window=[excerpt.start, excerpt.stop], repeats=repeats,
                mixer=base.manifest["environment"]["mix"]["backend"],
                baseline_bytes=initial_size, checkpoint_bytes=base.manifest["storage"]["checkpoint_bytes"],
                medians={mode: dict(ms=round(median(r["ms"] for r in rows), 3),
                                    growth_bytes=median(r["growth_bytes"] for r in rows))
                         for mode, rows in timings.items()},
                first_edit_work=plans, verified_mix_previews=2 * repeats, verified_taps=TAPS)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--quick", action="store_true", help="21.6 seconds, one repeat by default")
    parser.add_argument("--repeats", type=int, help="distinct note edits (default 3)")
    args = parser.parse_args()
    repeats = args.repeats if args.repeats is not None else (1 if args.quick else 3)
    if repeats < 1:
        parser.error("--repeats must be positive")
    with tempfile.TemporaryDirectory() as tmp:
        report = benchmark(Path(tmp), args.quick, repeats)
    print(json.dumps(report, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
