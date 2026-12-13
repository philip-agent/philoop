"""Run the bridge with synthetic projects and a local stand-in for a harness."""

import io
import json
import struct
import subprocess
import sys
import tempfile
import unittest
import wave
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

import endpin as ep

import roomful
from roomful.__main__ import main


def cli(*args):
    with redirect_stdout(io.StringIO()) as output:
        main(list(map(str, args)))
    return json.loads(output.getvalue())


class BridgeTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.song = self.root / "my song.json"
        self.out = self.root / "mix.roomful.json"
        backing = dict(version=1, rate=48000, frames=480, output="tone",
                       nodes={"tone": {"op": "sample", "files": {"audio": "guide.wav"}}})
        score = {"regions": {"intro": [0, 120], "answer": [120, 480]}}
        ep.save(ep.arrange(backing, score), self.song)

    def test_discovery_and_visit_order(self):
        help_text = subprocess.check_output([sys.executable, "-m", "roomful", "--help"])
        self.assertIn(b"handoff", help_text)
        self.assertEqual(cli("describe"), ep.describe())
        self.assertEqual(cli("route", self.song, "answer", "intro", "answer"),
                         [[120, 480], [0, 120], [120, 480]])

    def test_preview_uses_project_folder_and_preserves_existing_audio(self):
        guide = self.root / "guide.wav"
        with wave.open(str(guide), "wb") as stream:
            stream.setparams((1, 2, 48000, 480, "NONE", ""))
            stream.writeframes(struct.pack("<480h", *range(480)))
        original = guide.read_bytes()
        actual, expected = self.root / "preview.wav", self.root / "expected.wav"
        with patch.object(ep, "play") as play:
            self.assertEqual(cli("preview", self.song, "answer", "--wav", actual),
                             {"wav": str(actual)})
            play.assert_not_called()
        ep.preview(self.song, start=120, stop=480).export(expected)
        self.assertEqual(actual.read_bytes(), expected.read_bytes())
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            cli("preview", self.song, "answer", "--wav", guide)
        self.assertEqual(guide.read_bytes(), original)
        self.assertFalse(self.out.exists())

    def test_only_explicit_play_opens_output(self):
        with patch.object(ep, "play", return_value={"frames": 480}) as play:
            self.assertEqual(cli("play", "my clip.wav"), {"frames": 480})
            play.assert_called_once_with("my clip.wav")

    def test_ask_sends_same_task_to_selected_command_in_project_directory(self):
        request = 'Revisit "line 1" & keep the original.\nChoose a take.'
        roomful.handoff(self.song, request, out=self.out, region="answer")
        # The substitute harness sees the exact project and literal request.
        code = """
import json, sys
from pathlib import Path
task = json.load(sys.stdin.buffer)
assert sys.argv[1:] == ['--dry-run']
assert Path(task['project']).is_file()
assert task == json.loads(Path('mix.roomful.json').read_text(encoding='utf-8'))
"""
        main(["ask", str(self.song), request, "--region", "answer",
              "--agent", sys.executable, "-I", "-c", code, "--dry-run"])
        with self.assertRaises(SystemExit) as failed:
            main(["ask", str(self.song), request, "--agent",
                  sys.executable, "-I", "-c", "raise SystemExit(7)"])
        self.assertEqual(failed.exception.code, 7)
        with patch("subprocess.run") as launch, redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit):
                main(["ask", str(self.song), request, "--region", "missing", "--agent", "unused"])
            launch.assert_not_called()

    def test_handoff_keeps_text_literal_and_needs_no_audio(self):
        request = 'Try "echo" & $(echo) on the café line.\nKeep the dry take.'
        source = self.song.read_bytes()
        with patch("subprocess.Popen") as launch, patch.object(ep, "play") as play:
            reply = cli("handoff", self.song, request, "--region", "answer", "--out", self.out)
            launch.assert_not_called()
            play.assert_not_called()
        self.assertEqual(reply, {"handoff": str(self.out)})
        self.assertEqual(json.loads(self.out.read_text(encoding="utf-8")), {
            "version": 1, "project": self.song.name,
            "project_sha256": ep.inspect_project(self.song)["project_sha256"],
            "request": request, "region": "answer", "frames": [120, 480],
        })
        self.assertEqual(self.song.read_bytes(), source)
        with self.assertRaises(FileExistsError):
            roomful.handoff(self.song, "another", out=self.out)

    def test_invalid_request_or_region_writes_nothing(self):
        for request, region in (("", None), ("  ", None), ("try it", "missing")):
            with self.assertRaises(ValueError):
                roomful.handoff(self.song, request, region=region, out=self.out)
        with self.assertRaises(ValueError):
            roomful.handoff(self.song, "try it", out=self.root / "nested" / self.out.name)
        self.assertFalse(self.out.exists())
        roomful.handoff(self.song, "try it", out=self.out)
        task = json.loads(self.out.read_text(encoding="utf-8"))
        self.assertNotIn("region", task)
        self.assertNotIn("frames", task)
