"""Hand off a performance, then replay both decisions without either producer."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

import airlathe as al
import endpin as ep
from airlathe import audio


class ProductionTests(unittest.TestCase):
    def test_reconsider_and_replay_from_declared_inputs(self):
        checkout = Path(__file__).resolve().parents[1]
        engine = Path(al.__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as folder:
            archive = Path(folder) / "moved"
            with tempfile.TemporaryDirectory() as work:
                # The example removes the recording directory and starts the
                # second producer in a new interpreter on just the first export.
                env = dict(os.environ, PYTHONPATH=os.pathsep.join(map(str, (checkout, engine))))
                result = subprocess.run([sys.executable, "-P", checkout / "examples/production.py"],
                                        cwd=work, env=env, check=True, timeout=90, stdout=subprocess.PIPE,
                                        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
                self.assertTrue(result.stdout.strip())
                root, = (Path(work) / "artifacts/production").iterdir()
                first, second = ep.open_session(root)
                self.assertEqual(second.parent, first.id)
                session = first.project["metadata"]["session"]
                self.assertEqual(session, second.project["metadata"]["session"])
                self.assertEqual(ep.route(first.project, session["visits"]), session["route"])
                report = json.loads((root / "dry.wav.json").read_text(encoding="utf8"))
                region = session["route"][0]
                rows = ep.passes(report, "voice", region, alignment=session["alignment"])
                self.assertEqual(rows, session["passes"])
                self.assertEqual(len(rows), 3)
                self.assertEqual(first.decision["pass_id"], rows[1]["id"])
                self.assertEqual(second.decision["pass_id"], rows[2]["id"])
                candidates = {row["id"] for row in rows}
                self.assertEqual(set(first.decision["rms"]), candidates)
                self.assertEqual(set(second.decision["peak_frames"]), candidates)
                self.assertEqual(first.score["clips"]["answer"], rows[1]["clip"])
                changed = first.score
                changed["clips"]["answer"] = rows[2]["clip"]
                self.assertEqual(changed, second.score)

                # Listening copies are level matched. Keep the unscaled renders
                # for the independent sample comparisons after the move.
                comparison = json.loads((root / "comparison.json").read_text(encoding="utf8"))
                self.assertEqual(comparison["revisions"], dict(first=first.id, second=second.id))
                levels = []
                for name in ("first", "second"):
                    rate, phrase = audio.read(root / f"{name}-answer.wav")
                    self.assertEqual(phrase.shape, (1, region[1] - region[0]))
                    levels.append(audio.analyze(phrase, rate)["rms"])
                self.assertAlmostEqual(*levels, places=8)
                original = audio.read(root / "first-audition.wav")[1]
                alternate = audio.read(root / "second.wav")[1]
                ep.export_session([first, second], archive)

            self.assertFalse((archive / ".airlathe").exists())
            saved = ep.open_session(archive)
            self.assertEqual([rev.id for rev in saved], [first.id, second.id])
            for rev, name in zip(saved, ["production.py", "reconsider.py"]):
                self.assertEqual(rev.decision["program"], name)
                source = checkout / "examples" / name
                self.assertEqual((archive / name).read_bytes(), source.read_bytes())
            replay = """
import sys
sys.modules["roomful"] = sys.modules["endpin"] = None
import airlathe as al
for name in ("first", "second", "performance"):
    render = al.render(name + ".json", fresh=True)
    render.verify()
    render.export(name + "-replay.wav")
"""
            subprocess.run([sys.executable, "-P", "-c", replay], cwd=archive, check=True,
                           env=dict(os.environ, PYTHONPATH=str(engine)), timeout=60,
                           creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            restored = audio.read(archive / "first-replay.wav")[1]
            start, stop = region
            np.testing.assert_array_equal(restored[:, start:stop], original)
            np.testing.assert_array_equal(restored[:, :start], alternate[:, :start])
            self.assertFalse(np.array_equal(restored[:, start:stop], alternate[:, start:stop]))
            np.testing.assert_array_equal(audio.read(archive / "second-replay.wav")[1], alternate)
            np.testing.assert_array_equal(audio.read(archive / "performance-replay.wav")[1],
                                          audio.read(archive / "heard.wav")[1])
