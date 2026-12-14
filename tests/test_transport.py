"""Python rehearsal CLI defaults and Session lifecycle without audio hardware."""
import json
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from tests import _process

import numpy as np
import airlathe as ep
from airlathe import audio, transport


@unittest.skipUnless(transport.BINARY.is_file(), "build airlathe-audio in release mode")
class TransportTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.src = self.root / "input.wav"
        self.take = self.root / "take with space.wav"
        self.monitor = self.root / "monitor.wav"

    def test_cli_defaults_to_monitoring_a_mono_source(self):
        audio.write(self.src, np.linspace(-1, .9, 101), 44100, pcm16=True)
        args = [sys.executable, "-m", "airlathe", "rehearse", self.src, self.take,
                "--monitor-file", self.monitor, "--block", "32"]
        first = _process.run(args, capture_output=True, check=True)
        self.assertEqual(json.loads(first.stdout)["rate"], 44100)
        mono = audio.read(self.src)[1]
        np.testing.assert_array_equal(audio.read(self.monitor)[1], np.repeat(mono, 2, axis=0))

    def test_timeout_and_concurrent_stop_share_the_final_report(self):
        x = np.random.default_rng(42).standard_normal((2, 48000 * 5)).astype("f4")
        audio.write(self.src, x, 48000)
        session = ep.rehearse(self.src, self.take, paced=True, wait=False)
        self.addCleanup(session.stop)
        deadline = time.monotonic() + 4
        while not self.take.exists() and time.monotonic() < deadline:
            time.sleep(.01)
        with self.assertRaises(subprocess.TimeoutExpired):
            session.wait(timeout=.05)
        self.assertTrue(session.running())
        with ThreadPoolExecutor(max_workers=1) as pool:
            waiting = pool.submit(session.wait)
            report = session.stop(timeout=3)
            self.assertEqual(report, waiting.result(timeout=3))
        self.assertFalse(session.running())
        self.assertEqual(report, session.wait())
        self.assertTrue(report["stopped"])
        self.assertFalse(report["complete"])
        self.assertGreater(report["frames"], 0)
        self.assertEqual(report["gaps"], [])
        self.assertEqual(audio.read(self.take)[1].tobytes(), x[:, :report["frames"]].tobytes())
