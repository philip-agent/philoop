"""An editable choice must survive without either front end."""

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

from airlathe import audio
import endpin as ep


class BoundaryTests(unittest.TestCase):
    def test_airlathe_alone_can_replay_a_compiled_song(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rate = 8000
            audio.write(root / "bed.wav", np.zeros(32, dtype="f4"), rate)
            audio.write(root / "take.wav", np.arange(32, dtype="f4") / 32, rate)
            bed = dict(version=1, rate=rate, frames=32, output="bed",
                       nodes={"bed": dict(op="sample", files={"audio": "bed.wav"})})
            score = dict(regions={"answer": [4, 24]}, takes={"first": "take.wav"},
                         clips={"line": {"take": "first", "span": "answer", "offset": 3}})
            song = ep.save(ep.arrange(bed, score), root / "song.json")
            audition = ep.preview(song, start=4, stop=24, store=root / "store")
            # Run in a second interpreter. Even editable installs of the producer
            # and the human interface must be unnecessary for this render.
            script = """
import sys
sys.modules["roomful"] = sys.modules["endpin"] = None
import airlathe as al
run = al.render(sys.argv[1], fresh=True, store=sys.argv[2])
run.verify()
run.export(sys.argv[3])
"""
            out = root / "replay.wav"
            subprocess.run([sys.executable, "-c", script, song, root / "replay", out],
                           check=True, timeout=45,
                           creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            hz, replay = audio.read(out)
            self.assertEqual(hz, rate)
            np.testing.assert_array_equal(replay[:, 4:24], audition.audio())
            np.testing.assert_array_equal(replay[0, 4:24], np.arange(3, 23) / 32)
