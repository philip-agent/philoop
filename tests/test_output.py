"""Output-only listening without opening a device."""

import io
import json
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import numpy as np
from airlathe import audio

import endpin as ep
from endpin.output import _play, _pump


class OutputTests(unittest.TestCase):
    def test_raw_cli_preserves_frames_and_channel_order(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            dry = np.arange(1, 62, dtype=np.float32) / 128
            stereo = np.stack((dry, -dry))
            audio.write(root / "take.wav", stereo, 8000)
            project = dict(version=1, rate=8000, frames=61, output="track",
                           nodes={"track": dict(op="sample", files={"audio": "take.wav"})})
            song = ep.arrange(project, dict(regions={"answer": [7, 53]}))
            first = ep.save_revision(song, root / "first.json")
            work = ep.create_workspace(first, root / "local song.sqlite")
            base = [sys.executable, "-m", "endpin", "listen", work.path, "--stdout",
                    "--block", "13", "--store", root / "store"]
            for region in (["--region", "answer"], ["--start", "7", "--stop", "53"]):
                played = subprocess.run([*base, *region], capture_output=True, timeout=30,
                                        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
                self.assertEqual(played.returncode, 0, played.stderr)
                self.assertEqual(played.stdout, stereo[:, 7:53].T.astype("<f4").tobytes())
            played = subprocess.run([*base, "--region", "answer", "--position", "19",
                                     "--initial-frames", "5", "--no-full"], capture_output=True, timeout=30,
                                    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            self.assertEqual(played.returncode, 0, played.stderr)
            self.assertEqual(played.stdout, stereo[:, 19:53].T.astype("<f4").tobytes())
            bad = subprocess.run([*base, "--start", "7"], capture_output=True, timeout=10,
                                 creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            self.assertEqual(bad.returncode, 1)
            self.assertFalse(bad.stdout)
            self.assertIn("--stop", json.loads(bad.stderr)["message"])

            with subprocess.Popen([*base, "--loop", "--quantum", "61", "--fade", "0"], stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE,
                                  creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)) as child:
                try:
                    expected = stereo.T.astype("<f4").tobytes()
                    self.assertEqual(child.stdout.read(len(expected) * 2), expected * 2)
                    # Change the source's timing after the listener starts.
                    # The old and new loops must each stay sample-aligned.
                    work.edit(dict(backing_gain=0, takes={"part": "take.wav"},
                                   clips={"move": dict(take="part", span=[5, 61])}),
                              actor="another process", expected=work.current_token())
                    changed = np.zeros_like(stereo)
                    changed[:, 5:] = stereo[:, :-5]
                    moved = changed.T.astype("<f4").tobytes()
                    deadline = time.monotonic() + 10
                    while time.monotonic() < deadline:
                        loop = child.stdout.read(len(expected))
                        if loop == moved:
                            break
                        self.assertEqual(loop, expected)
                        time.sleep(.001)
                    else:
                        self.fail("playing listener missed a committed clip move")
                    self.assertEqual(child.stdout.read(len(expected)), moved)
                    child.stdout.close()
                    self.assertEqual(child.wait(timeout=10), 0)
                    self.assertEqual(child.stderr.read(), b"")
                finally:
                    if child.poll() is None:
                        child.kill()

    def test_short_writes_and_one_warning_per_failed_revision(self):
        stream = Mock(rate=8000)
        pair = np.array([[.75, .125], [-.75, -.125]], dtype=np.float32)
        stream.read.side_effect = [pair, pair, pair[:, :0]]
        error = dict(token="abc.8", type="ValueError", message="input changed")
        stream.status.return_value = {"error": error}
        out = io.BytesIO()
        sink = Mock()
        sink.write.side_effect = lambda data: out.write(data[:3])
        with patch("sys.stderr", new_callable=io.StringIO) as log:
            _pump(stream, sink, 2, paced=False)
        self.assertEqual(out.getvalue(), pair.T.astype("<f4").tobytes() * 2)
        self.assertEqual(json.loads(log.getvalue()), {"playback_error": error})

    def test_one_player_with_bounded_lead_and_an_eof_drain(self):
        stream = Mock(rate=48000)
        chunk = np.zeros((2, 2400), dtype=np.float32)
        stream.read.side_effect = [chunk] * 6 + [chunk[:, :0]]
        stream.status.return_value = {"error": None}
        player = Mock(stdin=io.BytesIO())
        player.wait.return_value = 0
        with patch("endpin.output.subprocess.Popen", return_value=player) as spawn, \
                patch("endpin.output.time.monotonic", return_value=0), \
                patch("endpin.output.time.sleep") as throttle:
            _play(stream, 2400, "ffplay")
        spawn.assert_called_once()
        self.assertIn("48000", spawn.call_args.args[0])
        self.assertIn("-autoexit", spawn.call_args.args[0])
        throttle.assert_called()
        self.assertTrue(player.stdin.closed)
        player.wait.assert_called_once()
        player.kill.assert_not_called()

    def test_shutdown_on_player_error_or_interrupt(self):
        stream = Mock(rate=8000)
        player = Mock(stdin=io.BytesIO())
        player.wait.return_value = 3
        stream.read.side_effect = BrokenPipeError()
        with patch("endpin.output.subprocess.Popen", return_value=player), \
                self.assertRaisesRegex(RuntimeError, "status 3"):
            _play(stream, 512, "ffplay")
        self.assertTrue(player.stdin.closed)

        player = Mock(stdin=io.BytesIO())
        player.poll.return_value = None
        stream.read.side_effect = KeyboardInterrupt()
        with patch("endpin.output.subprocess.Popen", return_value=player), \
                self.assertRaises(KeyboardInterrupt):
            _play(stream, 512, "ffplay")
        player.kill.assert_called_once()
        player.wait.assert_called_once()
        self.assertTrue(player.stdin.closed)
