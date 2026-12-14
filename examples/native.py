"""Time two audible steps and Stop on a paced stereo sink. No audio device."""

import tempfile
import time
from pathlib import Path

import numpy as np
from airlathe import audio
import endpin as ep


def measure(root, repeats=100):
    song = ep.new_song(frames=48000)
    score = song["metadata"]["arrangement"]["score"]
    score["tracks"]["test"] = dict(gain=1)
    score["takes"]["steady"] = "steady.wav"
    score["clips"]["steady"] = dict(take="steady", track="test", span=[0, 48000])
    audio.write(root / "steady.wav", np.full(48000, .25), 48000)
    base = ep.save_revision(ep.arrange(song, score), root / "first.json")
    workspace = ep.create_workspace(base, root / "draft.sqlite")

    with ep.NativeSession(workspace.path, actor="measurement") as session:
        session.prepare(output="paced")

        def heard(start, target):
            # Require an actual captured sample, not just command acceptance.
            while time.perf_counter() - start < 2:
                block = session.capture()
                if block.size and np.all(block[:, -1] == target):
                    return (time.perf_counter() - start) * 1000
                time.sleep(.00025)
            raise AssertionError((target, session.status()))

        results = dict(first=[], next=[], stop=[])
        for i in range(repeats):
            start = time.perf_counter()
            session.command("play", epoch=session.status()["epoch"], repeat=True)
            heard(start, .25)
            for label, value in (("first", .5), ("next", .25)):
                start = time.perf_counter()
                session.command("audition", version=session.status()["version"], gesture=str(i),
                                edits=[dict(path=["tracks", "test", "gain"], value=value)])
                results[label].append(heard(start, value * .25))
            start = time.perf_counter()
            session.stop()
            results["stop"].append(heard(start, 0))
            session.command("cancel", version=session.status()["version"])
        for label, values in results.items():
            print(label, "milliseconds p50 p95 p99 max", np.percentile(values, [50, 95, 99, 100]))
        print(session.status())
        print(session.timing())


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        measure(Path(tmp))
