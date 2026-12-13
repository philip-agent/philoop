"""Exercise the real Rust process without opening any hardware."""
import json
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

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
        self.backing = self.root / "playback.wav"
        self.sidecar = Path(str(self.take) + ".json")

    def test_dry_and_monitor_are_independent(self):
        x = np.random.default_rng(21).uniform(-2, 2, (16, 48037)).astype("f4")
        b = np.zeros((2, 48037), "f4")
        b[0, :137], b[1, :137] = .25, -.25
        audio.write(self.src, x, 48000)
        audio.write(self.backing, b[:, :137], 48000)
        report = ep.rehearse(self.src, self.take, monitor_file=self.monitor,
                             monitor_gain=.25, backing=self.backing, backing_gain=.5,
                             block=127, slots=8)
        self.assertEqual(json.loads(self.sidecar.read_bytes()), report)
        self.assertTrue(report["complete"])
        self.assertEqual((report["frames"], report["played_frames"]), (48037, 48037))
        self.assertEqual((report["monitor_overflow_frames"], report["monitor_underflow_frames"]), (0, 0))
        self.assertEqual(report["gaps"], [])
        self.assertEqual(audio.read(self.take)[1].tobytes(), x.tobytes())
        self.assertEqual(audio.read(self.monitor)[1].tobytes(), (b*.5 + x[:2]*.25).tobytes())
        project = dict(version=1, rate=48000, frames=48211, output="dry", nodes={
            "dry": dict(op="sample", files={"audio": self.take.name}, params={"start": 137})
        }, metadata={"take": report})
        run = ep.render(project, root=self.root, store=self.root / "store")
        replay = ep.render(run.project, store=self.root / "store", fresh=True)
        self.assertTrue(replay.verify())
        self.assertEqual(replay.audio().tobytes(), np.pad(x, ((0, 0), (137, 37))).tobytes())

    def test_cli_pcm_mono_and_no_clobber(self):
        audio.write(self.src, np.linspace(-1, .9, 101), 44100, pcm16=True)
        args = [sys.executable, "-m", "airlathe", "rehearse", self.src, self.take,
                "--monitor-file", self.monitor, "--block", "32"]
        first = subprocess.run(args, capture_output=True, check=True)
        self.assertEqual(json.loads(first.stdout)["rate"], 44100)
        mono = audio.read(self.src)[1]
        np.testing.assert_array_equal(audio.read(self.monitor)[1], np.repeat(mono, 2, axis=0))
        for path in (self.take, self.monitor, self.sidecar):
            self.assertTrue(path.is_file())
        before = self.take.read_bytes()
        with self.assertRaisesRegex(RuntimeError, "already exists"):
            ep.rehearse(self.src, self.take)
        self.assertEqual(self.take.read_bytes(), before)
        with self.assertRaisesRegex(RuntimeError, "destination"):
            ep.rehearse(self.src, self.root / "new.wav", monitor_file=self.monitor)
        self.assertFalse((self.root / "new.wav").exists())

    def test_invalid_format_and_routing_rejected_before_capture(self):
        audio.write(self.src, np.zeros(8), 44100)
        audio.write(self.backing, np.zeros(8), 48000)
        for opts in (dict(block=0), dict(slots=1), dict(monitor_gain=.1),
                     dict(backing=self.backing, monitor_file=self.monitor),
                     dict(monitor_file=self.take), dict(monitor_file=self.sidecar)):
            with self.subTest(opts=opts), self.assertRaises(RuntimeError):
                ep.rehearse(self.src, self.take, **opts)
            self.assertFalse(self.take.exists())
        self.sidecar.write_text("precious")
        with self.assertRaisesRegex(RuntimeError, "report destination"):
            ep.rehearse(self.src, self.take)
        self.assertEqual(self.sidecar.read_text(), "precious")

    def test_partial_stop_preserves_prefix(self):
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

    def test_stdin_disconnect_does_not_cancel_a_bounded_take(self):
        x = np.zeros(8197, dtype="f4")
        audio.write(self.src, x, 48000)
        request = dict(mode="rehearse", source=str(self.src), take=str(self.take),
                       monitor_gain=0, backing_gain=1, output_channels=2, block=128, slots=128,
                       paced=True)
        p = subprocess.run([transport.BINARY, "run"], input=json.dumps(request).encode()+b"\n",
                           capture_output=True, check=True, timeout=10)
        self.assertTrue(json.loads(p.stdout)["complete"])
        self.assertEqual(audio.read(self.take)[1].tobytes(), x.tobytes())
