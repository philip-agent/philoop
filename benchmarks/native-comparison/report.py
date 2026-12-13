"""Summarize a comparison JSON file without importing the audio runtime."""
import json
import sys
from collections import defaultdict
from pathlib import Path
from statistics import median


def report(data):
    graph = data["graph"]
    if "worker" in graph:
        worker = graph["worker"]
        print("Worker runtime", worker["runtime"], "mixer", worker["mix"] or "unreported")
    rows = graph["fresh"]
    print("Fresh Airlathe, ms         median   min    max  tines   pad")
    for name in dict.fromkeys(r["backend"] for r in rows):
        subset = [r for r in rows if r["backend"] == name]
        wall = [r["wall_ms"] for r in subset]
        tines, pad = [median(r["nodes_ms"][k] for r in subset) for k in ("tines", "pad")]
        print(f'{name:22} {median(wall):8.1f} {min(wall):5.0f} {max(wall):6.0f} {tines:6.1f} {pad:5.1f}')
    print("Max absolute error", max((e for r in rows for e in r["peak_errors"].values()), default=0))
    print("Cached / edited median ms", [round(median(r[k] for r in graph["cached"]), 2)
                                        for k in ("hit_ms", "edit_ms")])
    print("\nUnpaced           workload   block   wall ms   p50 us   p99 us")
    for r in data["speed"]:
        t = r["service_us"]
        print(f'{r["backend"]:18}{r["workload"]:9}{r["block"]:7} {median(r["elapsed_ms"]):9.3f}'
              f' {t["p50"]:8.2f} {t["p99"]:8.2f}')

    groups = defaultdict(list)
    for r in data["capture"]:
        groups[r["busy"], r["block"], r["stall_ms"], r["backend"]].append(r)
    print("\nPaced           load    block stall   p50 us   p99 us   max us   late  blocks  missing frames")
    for (load, block, stall, name), runs in groups.items():
        p50, p99 = [median(r["service_us"][k] for r in runs) for k in ("p50", "p99")]
        worst = max(r["service_us"]["worst"] for r in runs)
        late, count, lost = [sum(r[k] for r in runs) for k in ("late_finish", "blocks", "missing_frames")]
        print(f'{name:16}{load:8}{block:5}{stall:6} {p50:8.2f} {p99:8.2f} {worst:8.2f}'
              f' {late:6} {count:7} {lost:8}')
    print("Take replay", data["take"])


if __name__ == "__main__":
    path = Path(sys.argv[1] if len(sys.argv) > 1 else ".airlathe/comparison.json")
    report(json.loads(path.read_text(encoding="utf8")))
