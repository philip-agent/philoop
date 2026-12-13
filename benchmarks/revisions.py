"""Measure physical growth and DSP reuse for a one-note commit. Only temporary stores."""
import argparse
import json
import sys
import tempfile
from pathlib import Path
from time import perf_counter

if __package__:
    from . import iteration
else:
    import iteration

import airlathe as ep


def measure(folder, quick=False, original=False):
    sys.path.insert(0, str(iteration.GLASS))
    from blocks import adapt

    p, onset = iteration.score(quick)
    if not original:
        p = adapt(p)
    opts = dict(root=iteration.GLASS, memory_mb=iteration.MEMORY_MB)
    store = folder / "runs-store"
    begin = perf_counter()
    base = ep.render(p, store=store, **opts)
    cold = perf_counter() - begin
    before = iteration.stored_bytes(store)
    edited = iteration.edit(p, "note", onset, 0)
    plan = ep.plan(edited, base=base, store=store, root=iteration.GLASS)
    begin = perf_counter()
    revision = ep.render(edited, base=base, store=store, **opts)
    elapsed = perf_counter() - begin
    growth = iteration.stored_bytes(store) - before
    if ep.inventory(store)["bytes"] != before + growth:
        raise AssertionError("inventory disagrees with file lengths")
    # A full fresh render in a separate store bypasses all input and output reuse.
    fresh = ep.render(edited, fresh=True, store=folder/"reference", **opts)
    for run in (base, revision, fresh):
        run.verify()
    rows = revision.manifest["nodes"]
    states = 0
    for name, row in rows.items():
        other = fresh.manifest["nodes"][name]
        if row["sha256"] != other["sha256"] or row.get("checkpoints") != other.get("checkpoints"):
            raise AssertionError(f"fresh replay differs at {name}")
        if row.get("resume") != plan["nodes"][name].get("resume"):
            raise AssertionError(f"unexpected continuation at {name}")
        states += len(row.get("checkpoints", {}).get("points", []))
    if rows["print"]["sha256"] == base.manifest["nodes"]["print"]["sha256"]:
        raise AssertionError("the note edit must change the master")
    if not original and not all("resume" in rows[n] for n in ("space", "duck")):
        raise AssertionError("both effects should resume")
    stats = revision.manifest["storage"]
    computed = sum(n["computed_frames"] for n in rows.values())
    if computed != plan["totals"]["compute_frames"]:
        raise AssertionError("unexpected DSP work")
    return dict(seconds=p["frames"]/p["rate"], note_seconds=onset/p["rate"],
                implementation="original" if original else "checkpointed",
                cold_seconds=cold, edit_seconds=elapsed, cold_bytes=before, added_bytes=growth,
                audio_added=stats["audio_bytes"], audio_shared=stats["reused_audio_bytes"],
                checkpoint_bytes=stats["checkpoint_bytes"], matched_nodes=len(rows),
                matched_checkpoints=states, computed_frames=computed,
                full_miss_frames=p["frames"]*sum(not row["cached"] for row in rows.values()),
                resumed={k: n["resume"]["frame"] for k, n in rows.items() if "resume" in n})


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--quick", action="store_true", help="21.6-second smoke test")
    args.add_argument("--original", action="store_true", help="use original whole-song processors")
    flags = args.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        print(json.dumps(measure(Path(tmp), flags.quick, flags.original), indent=2))
