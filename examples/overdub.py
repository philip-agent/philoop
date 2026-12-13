"""Rehearse a two-second overdub and reopen the editable project. No device access."""

import json
import uuid
from pathlib import Path

import numpy as np

import airlathe as ep
from airlathe import audio


def main():
    root = Path("artifacts/overdubs") / uuid.uuid4().hex
    base = ep.render(Path(__file__).parent / "pulse" / "project.json")
    path = base.checkout(root)
    project = ep.load(path)
    base.export(root / "backing.wav")

    # A synthetic mono part stands in for the performer. Keep room for placement.
    start = 137
    t = np.arange(project["frames"] - start) / project["rate"]
    part = .14 * np.sin(2*np.pi*165*t + .8*np.sin(2*np.pi*3*t)) * np.sin(np.pi*t/t[-1])**2
    audio.write(root / "input.wav", part, project["rate"])
    take = ep.rehearse(root / "input.wav", root / "take.wav", backing=root / "backing.wav",
                       monitor_file=root / "monitor.wav", monitor_gain=.6, block=128)
    if not take["complete"]:
        raise RuntimeError(f"review capture report {take}")

    project["metadata"] = {"recording": take}
    project["nodes"]["overdub"] = dict(op="sample", files={"audio": "take.wav"},
                                       params={"start": start})
    project["nodes"]["bus"] = dict(op="mix", inputs={"band": project["output"], "part": "overdub"},
                                   automation={"part": {"mode": "linear",
                                                        "points": [[0, .85], [48000, 1.2]]}})
    project["output"] = "bus"
    ep.save(project, path)
    mix = ep.render(path)
    mix.export(root / "mix.wav")
    replay = ep.render(mix.project, fresh=True)
    if not audio.compare(replay.audio(), mix.audio())["equal"]:
        raise RuntimeError("fresh replay changed the mix")
    if not audio.compare(mix.audio("overdub")[:, start:], audio.read(root / "input.wav")[1])["equal"]:
        raise RuntimeError("input moved or changed")
    print(json.dumps(dict(project=str(path), mix=str(root / "mix.wav"), verified=mix.verify(),
                          backend=mix.manifest["environment"]["mix"]["backend"], capture=take)))


if __name__ == "__main__":
    main()
