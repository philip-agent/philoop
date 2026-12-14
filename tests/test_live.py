"""Python Live CLI and Session interoperability with the native transport."""
import json
import sys
import tempfile
import time
import unittest
from pathlib import Path

from tests import _process

import numpy as np

import airlathe as ep
from airlathe import audio, transport


@unittest.skipUnless(transport.BINARY.is_file(), "build airlathe-audio in release mode")
class LiveTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.src = self.root / "source.wav"
        self.take = self.root / "dry.wav"
        self.wet = self.root / "wet.wav"

    def test_session_patch_opens_in_python_audition(self):
        # Exercise the public controller and audition APIs across the process boundary.
        def level(value):
            return {"nodes": {"v": dict(op="control", value=value)}, "outputs": ["v"]}

        audio.write(self.src, np.zeros(48000 * 5), 48000)
        session = ep.rehearse(self.src, self.take, monitor_file=self.wet, graph=level(.125),
                               taps=["v"], wait=False, paced=True)
        self.addCleanup(session.stop)
        session.set("v", .625, ramp=4)
        with self.assertRaisesRegex(RuntimeError, "unknown control"):
            session.set("missing", 1)
        session.replace(level(-.375), fade=4)
        deadline = time.monotonic() + 3
        while session.status()["applied"] != 2:
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.005)
        self.assertEqual(session.read_tap("v")["node"], "v")
        report = session.stop(timeout=3)
        patch = report["graph"]["patch"]
        project = dict(version=1, rate=48000, frames=report["played_frames"],
                       nodes=dict(wet=patch), output="wet")
        run = ep.render(project, root=self.root, store=self.root/"store")
        np.testing.assert_array_equal(run.audio(), audio.read(self.wet)[1])
        edit = patch["edits"][1]
        edit["fade"] = 0
        start = edit["frame"]
        clip = run.audition().preview(project, start=start, stop=start+1)
        self.assertEqual(clip.audio()[0, 0], -.375)

    def test_cli_synth_without_devices(self):
        audio.write(self.src, np.zeros(101), 48000)
        graph = self.root / "graph.json"
        graph.write_text(json.dumps(ep.describe()["live"]["example"]))
        result = _process.run([sys.executable, "-m", "airlathe", "rehearse", self.src, self.take,
                                 "--monitor-file", self.wet, "--graph", graph, "--tap", "wave"],
                                capture_output=True, check=True, timeout=15)
        self.assertEqual(json.loads(result.stdout)["graph"]["taps"], ["wave"])
        self.assertGreater(np.max(audio.read(self.wet)[1]), .04)
