"""Discovery is available without a built audio engine."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import endpin as ep


def cli(*args):
    return subprocess.run([sys.executable, "-m", "endpin", *args],
                          capture_output=True, timeout=15)


class DiscoveryTests(unittest.TestCase):
    def test_describe_and_argument_handling(self):
        result = cli("describe")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), ep.describe())
        self.assertEqual(json.loads(cli("describe", "--pretty", "--section", "api").stdout),
                         ep.describe()["api"])
        help_text = cli("--help")
        self.assertEqual(help_text.returncode, 0)
        self.assertIn(b"usage:", help_text.stdout)
        self.assertIn(b"describe", help_text.stdout)
        for args in ((), ("typo",), ("describe", "extra")):
            result = cli(*args)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout)

    def test_compile_and_route_named_visits_without_opening_recordings(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            project, score, out = (root / name for name in ["base.json", "score.json", "song.json"])
            ep.save(dict(version=1, rate=8000, frames=12000, output="bed",
                         nodes={"bed": dict(op="sample", files={"audio": "unavailable.wav"})}), project)
            score.write_text(json.dumps({"regions": {"line": [{"beat": 1}, {"beat": 2}]}}))
            result = cli("arrange", project, score, "--out", out)
            self.assertEqual(result.returncode, 0, result.stderr)
            compiled = ep.load(out)
            self.assertEqual(json.loads(cli("arrange", project, score).stdout), compiled)
            self.assertEqual(json.loads(cli("route", out, "line", "line").stdout),
                             [[4000, 8000], [4000, 8000]])
            (root / "other").mkdir()
            for path in (out, root / "other" / "moved.json"):
                failed = cli("arrange", project, score, "--out", path)
                self.assertEqual(failed.returncode, 1)
                self.assertIn("error", json.loads(failed.stderr))
            self.assertEqual(ep.load(out), compiled)
            self.assertFalse((root / "other" / "moved.json").exists())

    def test_file_link_preserves_the_resolved_project_asset_root(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            assets = root / "song"
            assets.mkdir()
            project = ep.save(dict(version=1, rate=8000, frames=100, output="bed",
                                   nodes={"bed": dict(op="sample", files={"audio": "bed.wav"})}),
                              assets / "backing.json")
            current = root / "current.json"
            try:
                current.symlink_to(project)
            except (NotImplementedError, OSError) as error:
                self.skipTest(f"file symlinks unavailable: {error}")
            score = root / "score.json"
            score.write_text("{}")
            wrong = root / "edit.json"
            self.assertEqual(cli("arrange", current, score, "--out", wrong).returncode, 1)
            self.assertFalse(wrong.exists())
            result = cli("arrange", current, score, "--out", assets / "edit.json")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(ep.load(assets / "edit.json"), ep.arrange(ep.load(project), {}))
