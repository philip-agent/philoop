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

    def test_preview_slices_and_validate_bounds(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            x = np.arange(200, dtype="f4") / 200
            audio.write(root / "a.wav", x, 48000)
            params = dict(slices=[[2, 6, 100], [6, 11, 0], [14, 17, 50]])
            project = dict(version=1, frames=17, rate=48000, output="a", metadata=None,
                           nodes={"a": dict(op="sample", files={"audio": "a.wav"}, params=params)})
            preview = ep.preview(project, root=root, store=root / "store", start=4, stop=16)
            np.testing.assert_array_equal(preview.audio()[0], np.r_[x[102:104], x[:5], np.zeros(3), x[50:52]])
            for invalid in (dict(slices=[[0, 1, 0]], start=1), dict(slices=[[0, 19, 0]]),
                            dict(slices=[[0, 3, 0], [2, 4, 10]]), dict(slices=[[False, 1, 0]])):
                project["nodes"]["a"]["params"] = invalid
                with self.assertRaises(ValueError):
                    ep.validate(project)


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

    def test_control_round_trip_near_float32_midpoint(self):
        value = 5.450526030514879e-09
        graph = dict(nodes={"k": dict(op="control", value=value)}, outputs=["k"])
        report = ep.rehearse(self.src, self.take, monitor_file=self.wet, graph=graph, output_channels=1)
        self.assertEqual(report["graph"]["patch"]["graph"], graph)
        replay = ep.performance_project(report, source=self.take.name)
        run = ep.render(replay, root=self.root, store=self.root / "store")
        np.testing.assert_array_equal(run.audio(), audio.read(self.wet)[1])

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

    def test_route_without_graph_and_reject_invalid_visits(self):
        for order in ([], [[42, 41]], [[0, 20001]]):
            with self.assertRaises(RuntimeError):
                ep.rehearse(self.src, self.take, monitor_file=self.wet, backing=self.band, route=order)
            self.assertFalse(self.take.exists())
        report = ep.rehearse(self.src, self.take, monitor_file=self.wet, monitor_gain=0,
                             backing=self.band, route=[[100, 200], [101, 201]])
        self.assertEqual(list(ep.backing_slices(report)), [[0, 100, 100], [100, 200, 101]])
        np.testing.assert_array_equal(audio.read(self.wet)[1][0, :201], np.r_[self.y[100:200], self.y[101:201], 0])

    def test_replay_pauses_input_during_monitor_underflow(self):
        report = ep.rehearse(self.src, self.take, monitor_file=self.wet, graph=self.graph, backing=self.band)
        report.update(monitor_gaps=[[0, 20], [37, 39]], monitor_underflow_frames=22)
        p = ep.performance_project(report, source=self.take.name, backing=self.band.name)
        self.assertEqual(p, ep.performance_project(report, source=Path("dry.wav"), backing=Path("band.wav")))
        run = ep.render(p, root=self.root, store=self.root / "store")
        expected = np.r_[np.zeros(20), self.x[:17], np.zeros(2), self.x[17:-22]].astype("f4")
        expected[:len(self.y)] += self.y
        np.testing.assert_array_equal(run.audio()[0], expected)
        for field in (dict(monitor_gaps=None), dict(gaps=[[42, 43]]), dict(monitor_overflow_frames=1)):
            with self.assertRaises(ValueError):
                ep.performance_project({**report, **field}, source=self.take.name, backing=self.band.name)
