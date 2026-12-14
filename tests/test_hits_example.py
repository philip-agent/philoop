"""Follow a kick by clip ID and replay the timing edit after moving the evidence."""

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


def changed(row):
    return {name for name, diff in row["difference"].items() if not diff["equal"]}


class HitsExampleTests(unittest.TestCase):
    def test_fixed_and_relative_windows(self):
        checkout = Path(__file__).resolve().parents[1]
        engine = Path(al.__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = dict(os.environ, PYTHONPATH=os.pathsep.join(map(str, (checkout, engine))))
            subprocess.run([sys.executable, "-P", checkout / "examples/hits.py"],
                           cwd=root, env=env, timeout=90, check=True, stdout=subprocess.PIPE,
                           creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            exported, = (root / "artifacts/hits").iterdir()
            moved = exported.rename(root / "moved")
            report = json.loads((moved / "comparison.json").read_text(encoding="utf8"))
            original = ep.open_revision(moved / "original.json", expected=report["revision"])
            self.assertIn("hits.py", original.project["attachments"].values())
            self.assertEqual(report["rate"], 48000)
            self.assertEqual(set(report["targets"]), {"mix", "kick", "bass"})
            first, second = report["hits"]["first"], report["hits"]["second"]
            for mode in ("fixed", "relative"):
                self.assertEqual(first["late"][mode]["frames"], [7200, 21600])
                self.assertEqual(changed(first["late"][mode]), set())
                self.assertEqual(changed(second["skip"][mode]), set())

            # Removing the first hit leaves the second at its own onset.
            self.assertIsNone(first["skip"]["onset"])
            self.assertIsNone(first["skip"]["relative"])
            self.assertIsNone(first["skip"]["fixed"]["kick_peak"])
            self.assertEqual(changed(first["skip"]["fixed"]), {"kick", "mix"})
            self.assertEqual(second["skip"]["onset"], 96000)

            fixed, relative = second["late"]["fixed"], second["late"]["relative"]
            self.assertEqual(second["late"]["onset"], 96960)
            self.assertEqual(fixed["frames"], [91200, 105600])
            self.assertEqual(relative["frames"], [92160, 106560])
            self.assertEqual(second["original"]["fixed"]["kick_peak"], 4800)
            self.assertEqual(fixed["kick_peak"], 5760)
            self.assertEqual(relative["kick_peak"], 4800)
            self.assertEqual(changed(fixed), {"kick", "mix"})
            self.assertEqual(changed(relative), {"bass", "mix"})

            # The rest of each phrase must stay untouched, including the gap between hits.
            baseline = audio.read(moved / "original.wav")[1]
            self.assertEqual(baseline.shape, (2, 120000))
            for version, left, right in [("late", 96000, 99360), ("skip", 12000, 14400)]:
                mix = audio.read(moved / f"{version}.wav")[1]
                np.testing.assert_array_equal(mix[:, :left], baseline[:, :left])
                np.testing.assert_array_equal(mix[:, right:], baseline[:, right:])

            score = ep.apply_edits(original.score, report["edits"]["late"])
            replay = ep.render(ep.arrange(original.project, score), root=moved,
                               store=root / "store", targets=list(report["targets"].values()), fresh=True)
            np.testing.assert_array_equal(audio.read(moved / "late.wav")[1],
                                          replay.audio(report["targets"]["mix"]))
            for row in (fixed, relative):
                start, stop = row["frames"]
                for name, node in report["targets"].items():
                    rate, samples = audio.read(moved / row["files"][name])
                    self.assertEqual(rate, report["rate"])
                    np.testing.assert_array_equal(samples, replay.audio(node, start=start, stop=stop))
