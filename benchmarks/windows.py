"""Compare separate, continuous and sparse previews of eight Pulse echoes (issue #2)."""

import json
import sys
import tempfile
from pathlib import Path
from time import perf_counter

CHECKOUT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(CHECKOUT))
import airlathe as ep

PULSE = CHECKOUT / "examples" / "pulse"
TARGETS = ["voice", "echo"]


def measure(session, project, reference, windows, *, sparse=False):
    start = perf_counter()
    if sparse:
        clips = session.preview(project, windows=windows, targets=TARGETS)
    else:
        clips = [session.preview(project, start=a, stop=b, targets=TARGETS) for a, b in windows]
    elapsed = perf_counter() - start

    returned = 0
    for clip, (a, b) in zip(clips, windows, strict=True):
        for name in TARGETS:
            samples = clip.audio(name)
            expected = reference[name][:, a:b]
            if samples.shape != expected.shape or samples.tobytes() != expected.tobytes():
                raise ValueError(f"{name} differs from fresh render over [{a}, {b})")
            returned += samples.nbytes

    jobs = [clips.manifest] if sparse else [clip.manifest for clip in clips]
    if any(job["execution"] != "isolated" for job in jobs):
        raise ValueError("expected isolated echo processing")
    totals = [job["plan"]["totals"] for job in jobs]
    return dict(seconds=round(elapsed, 4), isolated_jobs=len(jobs), returned_bytes=returned,
                compute_frames=sum(t["compute_frames"] for t in totals),
                read_frames=sum(t["read_frames"] for t in totals),
                full_fallbacks=sorted({node for t in totals for node in t["full_fallbacks"]}))


def benchmark(root):
    project = ep.load(PULSE / "project.json")
    rate = project["rate"]
    project["frames"] = 24 * rate
    hits = [second * rate for second in range(1, 24, 3)]
    project["nodes"]["voice"]["events"] = [dict(frame=f, hz=330) for f in hits]
    windows = [(f + 9213, f + 9453) for f in hits]
    passage = [(windows[0][0], windows[-1][1])]

    base = ep.render(project, root=PULSE, store=root / "baseline", targets=TARGETS)
    session = base.audition()
    project["nodes"]["echo"]["params"]["gain"] = .07
    fresh = ep.render(project, root=PULSE, store=root / "reference", targets=TARGETS, fresh=True)
    reference = {name: fresh.audio(name) for name in TARGETS}
    trials = []
    for _ in range(2):
        trials.append(dict(separate=measure(session, project, reference, windows),
                           continuous=measure(session, project, reference, passage),
                           sparse=measure(session, project, reference, windows, sparse=True)))
    base.verify()
    return dict(rate=rate, windows=windows, verified_targets=TARGETS, trials=trials)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        print(json.dumps(benchmark(Path(tmp)), indent=2, allow_nan=False))
