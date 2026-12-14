"""Transport and replay integration, with synthetic inputs only."""
import json
from pathlib import Path
import tempfile
import unittest

import numpy as np

import airlathe as ep
from airlathe import audio, transport


class BackingTests(unittest.TestCase):
    def test_distinct_clocks_and_discontinuous_visits(self):
        report = dict(mode="record", frames=800, played_frames=600, backing_frames=500,
                      route=[[40, 160], [40, 160]], gaps=[],
                      graph={"seeks": [{"frame": 100, "position": 70},
                                       {"frame": 100, "position": 118},
                                       {"frame": 301, "position": 0}]})
        self.assertEqual(list(ep.backing_slices(report)), [
            [0, 100, 40], [100, 102, 158], [102, 222, 40],
            [301, 421, 40], [421, 541, 40]])


@unittest.skipUnless(transport.BINARY.is_file(), "build airlathe-audio in release mode")
class SessionTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.src, self.take, self.wet, self.band = (self.root / p for p in
                                                   ("source.wav", "dry.wav", "mix.wav", "band.wav"))
        self.x = np.linspace(-.2, .2, 48017, dtype="f4")
        self.y = np.random.default_rng(2).uniform(-.1, .1, 20000).astype("f4")
        audio.write(self.src, self.x, 48000)
        audio.write(self.band, self.y, 48000)
        self.graph = dict(nodes=dict(voice=dict(op="input", channel=0), band=dict(op="backing", channel=0),
                                     mix=dict(op="add", a="voice", b="band")), outputs=["mix"])
        self.fx = [dict(op="python", source="effect.py", capabilities=dict(block=512))]

    def test_running_seek_loop_inserts_and_replay(self):
        self.fx[0]["files"] = {"preset": "preset.txt"}
        self.fx[0]["params"] = {"seed": 2**80 + 1, "gain": 0.15789473684210525}
        (self.root / "preset.txt").write_text("café", encoding="utf8")
        (self.root / "effect.py").write_text(
            "import sys\n"
            "def process(c):\n"
            "    assert sys.flags.utf8_mode and not sys.flags.hash_randomization\n"
            "    assert c.params == {'seed': 2**80 + 1, 'gain': 0.15789473684210525}\n"
            "    if not c.start: assert c.files['preset'].read_text() == 'caf\\xe9'\n"
            "    return c.inputs['audio'] * .5, b''\n")
        order = [[10, 16010]] * 3
        s = ep.rehearse(self.src, self.take, backing=self.band, route=order, monitor_file=self.wet,
                         graph=self.graph, effects=self.fx, root=self.root, paced=True, wait=False)
        self.addCleanup(s.stop)
        with self.assertRaises(RuntimeError):
            s.seek(48000)
        s.seek(31998, frame=25003)
        report = s.wait(timeout=10)
        self.assertEqual(report, json.loads((self.root / "dry.wav.json").read_bytes()))
        self.assertTrue(report["complete"])
        self.assertIsNone(report["effects"]["error"])
        self.assertEqual(report["effects"]["chain"], self.fx)
        self.assertEqual(report["effects"]["processed_frames"], len(self.x))
        np.testing.assert_array_equal(audio.read(self.take)[1][0], self.x)
        expected = np.tile(self.y[10:16010], 3)
        backing = np.zeros_like(self.x)
        backing[:25003] = expected[:25003]
        backing[25003:41005] = expected[31998:]
        heard = audio.read(self.wet)[1]
        np.testing.assert_array_equal(heard[0], self.x * .5 + backing)
        project = ep.performance_project(report, source=self.take.name, backing=self.band.name)
        self.assertEqual(project, ep.performance_project(report, source=Path("dry.wav"), backing=Path("band.wav")))
        run = ep.render(project, root=self.root, store=self.root / "store", fresh=True)
        np.testing.assert_array_equal(run.audio(), heard)
        self.assertTrue(run.verify())

    def test_failed_insert_preserves_dry_take(self):
        (self.root / "effect.py").write_text(
            "def process(c):\n    if c.start: raise RuntimeError('test failure')\n"
            "    return c.inputs['audio'], b''\n")
        report = ep.rehearse(self.src, self.take, monitor_file=self.wet, effects=self.fx, root=self.root)
        self.assertTrue(report["complete"])
        self.assertTrue(report["effects"]["error"])
        self.assertEqual(report["effects"]["processed_frames"], 512)
        self.assertEqual(report["monitor_underflow_frames"], len(self.x) - 512)
        np.testing.assert_array_equal(audio.read(self.take)[1][0], self.x)

    def test_backing_slices_from_unpatched_session(self):
        report = ep.rehearse(self.src, self.take, monitor_file=self.wet, monitor_gain=0,
                             backing=self.band, route=[[100, 200], [101, 201]])
        self.assertEqual(list(ep.backing_slices(report)), [[0, 100, 100], [100, 200, 101]])

    def test_performance_project_preserves_only_reconstructable_monitor_gaps(self):
        report = ep.rehearse(self.src, self.take, monitor_file=self.wet, graph=self.graph, backing=self.band)
        report.update(monitor_gaps=[[0, 20], [37, 39]], monitor_underflow_frames=22)
        p = ep.performance_project(report, source=self.take.name, backing=self.band.name)
        self.assertEqual(p, ep.performance_project(report, source=Path("dry.wav"), backing=Path("band.wav")))
        self.assertEqual(p["nodes"][p["output"]]["input_gaps"], report["monitor_gaps"])
        for field in (dict(monitor_gaps=None), dict(gaps=[[42, 43]]), dict(monitor_overflow_frames=1)):
            with self.assertRaises(ValueError):
                ep.performance_project({**report, **field}, source=self.take.name, backing=self.band.name)
