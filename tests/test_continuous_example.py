"""The streamed performance survives a move and plays without the editing workspace."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import airlathe as al
from airlathe import audio
import endpin as ep


class ContinuousExampleTests(unittest.TestCase):
    def test_replay_after_the_reply_moves(self):
        checkout = Path(__file__).resolve().parents[1]
        engine = Path(al.__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = dict(os.environ, PYTHONPATH=os.pathsep.join(map(str, (checkout, engine))))
            subprocess.run([sys.executable, "-P", checkout / "examples/continuous.py"],
                           cwd=root, env=env, timeout=90, check=True, stdout=subprocess.PIPE,
                           creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            exported, = (root / "artifacts/continuous").iterdir()
            moved = exported.rename(root / "moved")
            report = json.loads((moved / "report.json").read_text(encoding="utf8"))
            versions = ep.open_session(moved)
            self.assertEqual(report["revisions"], {v.path.stem: v.id for v in versions[:-1]})
            opening, raised, final, played = versions
            self.assertEqual(opening.diff(raised)["notes"], ["peak"])
            self.assertEqual(raised.diff(final)["clips"], ["reply"])
            self.assertEqual(final.diff(played)["clips"], ["first-reply"])
            self.assertEqual(played.score["clips"]["first-reply"], opening.score["clips"]["reply"])
            self.assertEqual(played.score["clips"]["reply"]["span"], "late")
            switches = [e for e in report["events"] if e["action"] == "switch"]
            self.assertEqual([e["token"] for e in switches], [e["token"] for e in report["edits"]])
            self.assertEqual(report["events"][-1]["output_frame"], opening.project["frames"])
            self.assertEqual([event["actor"] for event in report["edits"]], ["producer", "listener"])
            self.assertFalse(list(moved.glob("*.sqlite")))
            self.assertFalse((moved / ".airlathe").exists())
            rate, recorded = audio.read(moved / "Paper Lanterns.wav")
            self.assertEqual(recorded.shape, (2, opening.project["frames"]))
            self.assertTrue(0 < audio.analyze(recorded, rate)["peak"] < 1)

            replay = """
import sys
sys.modules["endpin"] = None
import airlathe as al
al.render("performance.json", fresh=True).export("replay.wav")
"""
            subprocess.run([sys.executable, "-P", "-c", replay], cwd=moved, timeout=45,
                           env=dict(os.environ, PYTHONPATH=str(engine)), check=True,
                           creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            np.testing.assert_array_equal(recorded, audio.read(moved / "replay.wav")[1])
