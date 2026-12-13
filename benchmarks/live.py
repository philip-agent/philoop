"""Measure callback work, compare block partitions and null-test against Batch."""
import argparse
import json
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / "examples"))
import live_patch
import airlathe as ep
from airlathe import audio


def measure(root, seconds):
    rate = live_patch.RATE
    frames = seconds * rate
    graph = live_patch.score(frames)
    live_patch.source(root/"source.wav", frames)
    project = live_patch.project(graph, frames, "source.wav")
    t = time.perf_counter()
    run = ep.render(project, root=root, store=root/"store")
    batch_s = time.perf_counter() - t
    reference = run.audio().tobytes()
    rows = []
    for block, taps in [(128, []), (128, ["voice", "envelope"]), (511, ["voice", "envelope"])]:
        tag = f"{block}-{len(taps)}"
        monitor = root / f"{tag}-monitor.wav"
        t = time.perf_counter()
        report = ep.rehearse(root/"source.wav", root/f"{tag}.wav", monitor_file=monitor,
                             graph=graph, block=block, taps=taps)
        elapsed = time.perf_counter() - t
        stats = report["graph"]
        if (not report["complete"] or report["played_frames"] != frames or stats["nonfinite_frames"]
                or report["monitor_underflow_frames"] or report["monitor_overflow_frames"]
                or reference != audio.read(monitor)[1].tobytes()):
            raise AssertionError(report)
        rows.append(dict(block=block, taps=len(taps), blocks=stats["blocks"], wall_seconds=elapsed,
                         mean_us=stats["total_ns"]/stats["blocks"]/1000,
                         max_us=stats["max_ns"]/1000, full_budget_us=1e6*block/rate,
                         over_budget=stats["over_budget"], identical=True))
    return dict(seconds=seconds, rate=rate, nodes=len(graph["nodes"]),
                events=sum(len(n.get("events", [])) for n in graph["nodes"].values()),
                batch_wall_seconds=batch_s, rehearsals=rows)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=60)
    args = parser.parse_args()
    if args.seconds < 1:
        parser.error("--seconds must be positive")
    with tempfile.TemporaryDirectory() as tmp:
        print(json.dumps(measure(Path(tmp), args.seconds), indent=2))
