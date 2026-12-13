"""Pair an existing stereo stem with its MIDI performance and a local VST3 effect.

Run from the checkout with three arguments: a WAV, the matching MID, and MSED.vst3.
Only the first 12 seconds of each performance are used. Keep the private session local.
"""
import json
import sys
from pathlib import Path

import airlathe as ep
from airlathe import audio, midi


def answer(c):
    """Use MIDI note onsets to cut, reverse and alternate stereo grains from the recording."""
    import numpy as np
    dry = c.inputs["source"]
    out = np.zeros_like(dry)
    n = int(.185*c.rate)
    hits = [e for e in c.events if e["midi"][0] >> 4 == 9 and e["midi"][2]]
    for j, e in enumerate(hits):
        i = e["frame"]
        start = i + int(c.rate*.268)
        m = min(c.frames-start, n)
        if m > 0:
            grain = dry[:, i:i+m][:, ::-1] * np.hanning(m)
            out[j%2, start:start+m] += grain.mean(axis=0)
    return out


def main(wav, mid, plugin):
    import shutil
    work = Path("artifacts/local/revisit")
    work.mkdir(parents=True, exist_ok=True)
    probe = ep.probe(plugin)
    if probe["name"] != "MSED":
        raise ValueError("This example targets Voxengo MSED")
    side = next(k for k, p in probe["params"].items() if p["name"] == "SidMute")
    rate, data = audio.read(wav)
    frames = min(12*rate, data.shape[1])
    events = [e for e in midi.read(mid, rate) if e["frame"] < frames]
    audio.write(work/"excerpt.wav", data[:, :frames], rate)
    shutil.copyfile(__file__, work/"revisit.py")
    nodes = dict(
        stem=dict(op="sample", files={"audio":"excerpt.wav"}),
        reply=dict(op="python", source="revisit.py", function="answer",
                   inputs={"source":"stem"}, events=events),
        combined=dict(op="mix", inputs={"lead":"stem","grains":"reply"}, params={"grains":.81}),
        stereo=dict(op="plugin", path=probe["path"], inputs={"audio":"combined"},
                    binary_sha256=probe["binary_sha256"],
                    automation={side: dict(mode="step", points=[[0,0],[frames//3,1],[2*frames//3,0]])}))
    project = dict(version=1, rate=rate, frames=frames, nodes=nodes, output="stereo",
                   metadata=dict(effect=probe["name"], version=probe["version"], id=probe["id"]))
    path = ep.save(project, work/"project.json")
    run = ep.render(path)
    run.export(work/"revisit.wav")
    measured = dict(midi_events=len(events), seconds=frames/rate,
                    source=audio.compare(data[:, :frames], run.audio("stem")),
                    grains=audio.compare(run.audio("stem"), run.audio("combined")),
                    effect=audio.compare(run.audio("combined"), run.audio()),
                    state_bytes=len(run.state("stereo") or b""),
                    cold_recall=audio.compare(run.audio(), ep.render(run.project, fresh=True).audio()))
    assert measured["source"]["equal"] and not measured["grains"]["equal"]
    assert not measured["effect"]["equal"] and measured["state_bytes"]
    (work / "metrics.json").write_text(json.dumps(measured, indent=2))
    print(json.dumps(measured))


if __name__ == "__main__":
    main(*sys.argv[1:])
