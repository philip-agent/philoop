"""A clocked FM instrument, sidechain and stereo returns. Files only, no devices."""
import json
import uuid
from pathlib import Path

import numpy as np

import airlathe as ep
from airlathe import audio

RATE = 48000


def score(frames):
    """Write a phrase directly into control lanes, in absolute output frames."""
    pitch, amplitude, color = [], [], []
    notes = (57, 64, 71, 76, 73, 69, 64, 59, 54, 61, 69, 73, 71, 64, 61, 56)
    for i, at in enumerate(range(137, frames - RATE//2, RATE//4)):
        at += 901 if i % 2 else 0
        note = notes[i % len(notes)] + (5 if i // 16 % 2 else 0)
        pitch.append(dict(frame=at, value=440*2**((note-69)/12)))
        amplitude.extend([dict(frame=at, value=.24 if i%4 == 0 else .16, ramp=91),
                          dict(frame=at+93, value=.048, ramp=3187),
                          dict(frame=at+3281, value=0, ramp=7423)])
        color.extend([dict(frame=at, value=.9 if i%3 else 1.7),
                      dict(frame=at+1, value=.03, ramp=5373)])
    return dict(nodes={
        "pitch": dict(op="control", value=220, events=pitch),
        "amp": dict(op="control", value=0, events=amplitude),
        "color": dict(op="control", value=0, events=color),
        "ratio": dict(op="control", value=2.003),
        "mod_hz": dict(op="mul", a="pitch", b="ratio"),
        "modulator": dict(op="sine", hz="mod_hz"),
        "depth": dict(op="mul", a="pitch", b="color"),
        "deviation": dict(op="mul", a="modulator", b="depth"),
        "hz": dict(op="add", a="pitch", b="deviation"),
        "carrier": dict(op="sine", hz="hz"),
        "voice": dict(op="mul", a="carrier", b="amp"),
        "mic": dict(op="input", channel=0),
        "level": dict(op="abs", input="mic"),
        "follow_hz": dict(op="control", value=14),
        "envelope": dict(op="lowpass", input="level", hz="follow_hz"),
        "sensitivity": dict(op="control", value=6),
        "pressure": dict(op="mul", a="sensitivity", b="envelope"),
        "duck": dict(op="tanh", input="pressure"),
        "unity": dict(op="control", value=1),
        "gain": dict(op="sub", a="unity", b="duck"),
        "direct": dict(op="add", a="mic", b="voice"),
        "send": dict(op="mul", a="voice", b="gain"),
        "wet": dict(op="control", value=.43),
        "return": dict(op="mul", a="send", b="wet"),
        "early": dict(op="delay", input="return", frames=18000, feedback=.45),
        "late": dict(op="delay", input="return", frames=27001, feedback=-.38),
        "left": dict(op="add", a="direct", b="early"),
        "right": dict(op="add", a="direct", b="late"),
    }, outputs=["left", "right"])


def source(path, frames):
    """Short resonant drum strikes stand in for a mono performer."""
    x = np.zeros(frames, dtype="f4")
    t = np.arange(RATE//3)/RATE
    beat = .31 * np.sin(2*np.pi*(55*t + 2.1*(1-np.exp(-53*t)))) * np.exp(-17*t)
    for i, at in enumerate(range(0, frames-RATE//2, RATE//2)):
        x[at:at+len(beat)] = beat * (1 if i%2 == 0 else .62)
    audio.write(path, x, RATE)


def project(graph, frames, take="dry.wav"):
    return dict(version=1, rate=RATE, frames=frames, output="music", nodes={
        "mic": dict(op="sample", files={"audio":take}),
        "music": dict(op="patch", inputs={"input":"mic"}, graph=graph),
    })


def main():
    root = Path("artifacts/live") / uuid.uuid4().hex
    root.mkdir(parents=True)
    frames = 12 * RATE
    graph = score(frames)
    source(root/"source.wav", frames)
    (root/"graph.json").write_text(json.dumps(graph, indent=2), encoding="utf8")
    report = ep.rehearse(root/"source.wav", root/"dry.wav", monitor_file=root/"monitor.wav",
                         graph=graph, taps=["voice", "envelope"], block=128)
    if not report["complete"] or report["graph"]["nonfinite_frames"]:
        raise RuntimeError(report)
    ep.save(project(graph, frames), root/"project.json")
    run = ep.render(root/"project.json", store=root/".airlathe")
    run.export(root/"batch.wav")
    monitor = audio.read(root/"monitor.wav")[1]
    if run.audio().tobytes() != monitor.tobytes():
        raise RuntimeError("Live and Batch differ")
    print(json.dumps(dict(directory=str(root), verified=run.verify(), identical=True,
                          stats=audio.analyze(monitor, RATE), graph=report["graph"])))


if __name__ == "__main__":
    main()
