"""Temporary, device-free inputs for the Rust desktop regression suite."""

import sqlite3
import sys
import time
from pathlib import Path

import endpin as ep
import numpy as np
import soundfile as sf

from roomful import starter


def edit(path, track, field, value):
    ws = ep.Workspace(path)
    ws.edit([dict(path=["tracks", track, field], value=float(value))],
            expected=ws.current_token(), actor="another musician")


def fixture(path, mode):
    root = path.parent
    if mode == "demo":
        project = starter.create(root / "stock")
    else:
        count = int(mode) if mode.isnumeric() else 0
        frames = 96000 + count * 4800
        base = ep.new_song(frames=frames)
        source = root / "sound.py"
        source.write_bytes(Path(starter.__file__).with_name("voices.py").read_bytes())
        if mode == "offline":
            source.write_text("def process(c):\n"
                              "    import numpy as np\n"
                              "    return np.full((2, c.frames), c.params['depth'])\n")
        # Distinguishable source offsets. The right channel is independent.
        sf.write(root / "left.wav", .25 + np.arange(24000) / 96000, 48000, subtype="FLOAT")
        sf.write(root / "right.wav", ((np.arange(96000) % 256) + 1) / 1024, 48000, subtype="FLOAT")
        score = base["metadata"]["arrangement"]["score"]
        score.update(
            tempo=[[0, 120]],
            tracks={"backing": dict(name="Tape", gain=1, pan=-1),
                    "right": dict(name="Reference", pan=1),
                    "keys": dict(name="Keys", pan=-1, instruments=["p"])},
            takes={"a": "left.wav", "b": "right.wav"},
            clips={"moving": dict(take="a", span=[0, 24000]),
                   "guide": dict(take="b", track="right", span=[0, 96000])},
            instruments={"p": dict(op="python", source=source.name,
                                   params=dict(voice="Pluck", delay=4800, depth=.05))},
            notes={"hit": dict(instrument="p", pitch=60, velocity=95,
                               span=[{"beat": 1}, {"beat": 1.25}])},
            regions={"head": [0, 4096], "turn": [4096, 8192], "all": [0, 96000]},
        )
        for i in range(count):
            onset = 96000 + i * 4800
            score["notes"][f"other{i}"] = dict(instrument="p", pitch=48+i % 24, velocity=85,
                                                span=[onset, onset + 2400])
        project = ep.arrange(base, score)
    revision = ep.save_revision(project, root / "original.json")
    ep.create_workspace(revision, path, shared=True)
    if mode in ("demo", "basic"):
        data = ep.preview(project, start=0, stop=project["frames"], root=root, store=root / "reference").audio()
        np.asarray(data.T, dtype="<f4").tofile(root / "reference.f32")


if __name__ == "__main__":
    workspace = Path(sys.argv[1])
    action = sys.argv[2]
    if action == "peer":
        edit(workspace, *sys.argv[3:])
        print("saved", flush=True)
    elif action == "lock":
        with sqlite3.connect(workspace) as db:
            db.execute("BEGIN IMMEDIATE")
            print("locked", flush=True)
            time.sleep(2)
            db.rollback()
    else:
        fixture(workspace, action)
