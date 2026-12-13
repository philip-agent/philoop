"""Generate, branch, evaluate and replay Glass Orchard from a clean object store."""

import json
import tempfile
import time
from copy import deepcopy
from pathlib import Path

import numpy as np
import airlathe as ep
from airlathe import audio
from score import RATE, FRAMES, score

HERE = Path(__file__).resolve().parent
OUT = HERE.parents[1] / "artifacts"


def timed(run):
    manifest = run.manifest
    wall = manifest["wall_seconds"]
    return dict(seconds=wall, times_realtime=FRAMES/RATE/wall,
                reused=sum(n["cached"] for n in manifest["nodes"].values()),
                stats=manifest["nodes"]["print"]["stats"])


def revise(project, initial):
    """Retain the opening dynamics and trim the low end before choosing output gain."""
    p = deepcopy(project)
    p["metadata"]["variation"] = "orchard"
    bus = p["nodes"]["harmony"]["params"]
    spectrum = np.abs(np.fft.rfft(initial.audio("print").astype(float)))**2
    bass_fraction = float(spectrum[:, :round(100*FRAMES/RATE)].sum()/spectrum.sum())
    if bass_fraction > .45:
        bus["bass"] *= .79
        p["nodes"]["sum"]["params"]["h"] *= 1.18
    p["nodes"]["print"]["automation"]["out"]["points"][0][1] = 1.
    p["nodes"]["print"]["automation"]["out"]["points"][1][1] = 1.
    return p, bass_fraction


def run(store):
    opts = dict(store=store, root=HERE)
    original = score("answer")
    cold = ep.render(original, **opts)
    warm = ep.render(original, **opts)
    start = time.perf_counter()
    sparse, woven = ep.batch([score("sparse"), score("woven")], jobs=2, **opts)
    elapsed = time.perf_counter()-start
    final, fraction = revise(original, cold)
    pre = ep.render(final, targets=["sum"], **opts)
    gain = round(.86/pre.manifest["nodes"]["sum"]["stats"]["peak"], 6)
    for point in final["nodes"]["print"]["automation"]["out"]["points"][:2]:
        point[1] = gain
    chosen = ep.render(final, **opts)
    replay = ep.render(chosen.project, store=store, fresh=True)
    residuals = {node: audio.compare(chosen.audio(node), replay.audio(node))
                 for node in final["nodes"]}
    signals = chosen.manifest["nodes"]
    assert all(m["equal"] for m in residuals.values())
    assert all(x["cached"] for x in warm.manifest["nodes"].values())
    assert signals["print"]["stats"]["over"] == 0
    assert .859 < signals["print"]["stats"]["peak"] < .861
    assert not audio.compare(sparse.audio(), woven.audio())["equal"]
    assert audio.compare(sparse.audio("kick"), woven.audio("kick"))["equal"]

    ep.save(final, HERE / "project.json")
    OUT.mkdir(exist_ok=True)
    chosen.export(OUT / "glass-orchard.wav")
    for title, result in [("sparse", sparse), ("woven", woven)]:
        # Persist even the preview trim as an editable decision.
        preview = ep.load(result.project)
        preview["nodes"]["preview"] = dict(op="mix", inputs={"mix":"print"}, params={"mix":.65})
        preview["output"] = "preview"
        path = ep.save(preview, HERE / f"{title}.json")
        render = ep.render(path, store=store)
        assert render.manifest["nodes"]["preview"]["stats"]["over"] == 0
        render.export(OUT / f"{title}.wav")
    rate, reloaded = audio.read(OUT / "glass-orchard.wav")
    assert rate == RATE and audio.compare(reloaded, chosen.audio())["equal"]
    report = dict(
        environment=cold.manifest["environment"], seconds_of_music=FRAMES/RATE,
        workload=dict(nodes=len(signals), channels=sum(m["stats"]["channels"] for m in signals.values()),
                      events=sum(len(n.get("events", [])) for n in final["nodes"].values()),
                      taps_bytes=sum(chosen.audio(node).nbytes for node in signals)),
        cold=timed(cold), warm=timed(warm),
        parallel=dict(wall_seconds=elapsed, aggregate_times_realtime=2*FRAMES/RATE/elapsed,
                      sparse=timed(sparse), woven=timed(woven),
                      difference=audio.compare(sparse.audio(), woven.audio())),
        initial_fraction_below_100_hz=fraction, gain=gain, rebalance_seconds=pre.manifest["wall_seconds"],
        last_gain_edit=timed(chosen), replay=timed(replay), null_tests=residuals,
        snapshot=chosen.manifest["snapshot"], output_npy_sha256=signals["print"]["sha256"])
    (OUT / "measurements.json").write_text(json.dumps(report, indent=2)+"\n", encoding="utf8")
    print(json.dumps(report))


if __name__ == "__main__":
    # Keep benchmark repeats independent. Preserve an ordinary inspectable run separately.
    with tempfile.TemporaryDirectory() as store:
        run(store)
    saved = ep.render(HERE / "project.json")
    print("Persistent run", saved.path)
