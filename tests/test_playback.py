"""Listen through edits using an independently advancing, device-free consumer."""

import json
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np
import airlathe as al
from airlathe import audio
import endpin as ep


class PlaybackTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = self.root / "store"
        self.dry = np.arange(1, 257, dtype="f4") / 512
        self.stereo = np.stack([self.dry, self.dry])
        audio.write(self.root / "source.wav", self.dry, 8000)
        graph = dict(version=1, rate=8000, frames=256, output="bed",
                     nodes={"bed": dict(op="sample", files={"audio": "source.wav"})})
        self.score = dict(regions={"line": [10, 20]})
        self.initial = ep.save_revision(ep.arrange(graph, self.score), self.root / "start.json")
        self.writer = ep.create_workspace(self.initial, self.root / "local.sqlite")
        self.reader = ep.Workspace(self.writer.path)

    def stream(self, **options):
        options.setdefault("poll", .01)
        return ep.Playback(self.reader, store=self.store, **options)

    def change(self, **values):
        result = self.writer.edit(dict(self.score, **values), actor="producer",
                                  expected=self.writer.current_token())
        return result["token"]

    def test_slow_worker_never_stalls_consumer_or_publishes_an_obsolete_result(self):
        busy, release = threading.Event(), threading.Event()
        original = al.preview

        def slow(graph, **options):
            if graph["metadata"]["arrangement"]["score"].get("backing_gain") == .5:
                busy.set()
                if not release.wait(10):
                    raise TimeoutError("reader blocked")
            return original(graph, **options)

        with patch("airlathe.preview", side_effect=slow), self.stream(fade=0) as stream:
            try:
                first = stream.status()["active"]
                obsolete = self.change(backing_gain=.5)
                self.assertTrue(busy.wait(5))
                self.assertEqual(stream.status()["pending"], obsolete)
                with self.assertRaises(TimeoutError):
                    stream.wait(obsolete, timeout=.01)
                latest = self.change(backing_gain=.25)
                # Consume real frames with the worker still blocked. No
                # waiting, no placeholder silence and no rewind afterwards.
                np.testing.assert_array_equal(stream.read(47), self.stereo[:, :47])
                self.assertEqual(stream.status()["active"], first)
            finally:
                release.set()
            ready = stream.wait(latest, timeout=10)
            self.assertEqual(ready["ready"], latest)
            with self.assertRaises(ep.Conflict):
                stream.wait(obsolete, timeout=1)
            np.testing.assert_array_equal(stream.read(300), self.stereo[:, 47:] / 4)
            self.assertEqual(stream.read(1).shape, (2, 0))
            events = stream.events()
            self.assertIn(obsolete, [e["token"] for e in events if e["action"] == "discard"])
            applied, = [e for e in events if e["action"] == "switch"]
            self.assertEqual((applied["token"], applied["output_frame"]), (latest, 47))
            self.assertEqual([e["start"] for e in events if e["action"] == "prepare"], [0, 47])
            self.assertEqual(stream.status()["emitted"], 256)

    def test_loop_clock_quantized_switch_fade_and_undo(self):
        original = self.stereo[:, 10:20]
        with self.stream(region="line", loop=True, quantum=4, fade=5) as stream:
            first = stream.read(7)
            low = self.change(backing_gain=0, regions={"line": [120, 140]})
            stream.wait(low, timeout=5)
            head = stream.read(3)
            self.assertEqual(stream.status()["fade_remaining"], 3)
            self.assertEqual(stream.status()["position"], 10)
            undo = self.writer.undo(actor="human", expected=low)
            stream.wait(undo["token"], timeout=5)
            rest = stream.read(22)
            delivered = np.concatenate([first, head, rest], axis=1)
            expected = np.tile(original, (1, 4))[:, :32].copy()
            expected[:, 8:13] *= [.8, .6, .4, .2, 0]
            expected[:, 13:16] = 0
            expected[:, 16:21] *= [.2, .4, .6, .8, 1]
            np.testing.assert_array_equal(delivered, expected)
            self.assertEqual(stream.status()["position"], 12)
            events = json.loads(json.dumps(stream.events()))
            self.assertEqual([(e["output_frame"], e["project_frame"]) for e in events
                              if e["action"] == "switch"], [(8, 18), (16, 16)])
            self.assertEqual(stream.status()["active"], undo["token"])

    def test_stale_files_keep_last_verified_audio_until_retry(self):
        with self.stream(region=[0, 32], fade=0) as stream:
            source = self.root / "source.wav"
            data = source.read_bytes()
            source.write_bytes(b"changed")
            bad = self.change(backing_gain=.25)
            with self.assertRaisesRegex(RuntimeError, "input changed"):
                stream.wait(bad, timeout=5)
            self.assertEqual(stream.status()["error"]["token"], bad)
            np.testing.assert_array_equal(stream.read(17), self.stereo[:, :17])
            source.write_bytes(data)
            stream.retry()
            stream.wait(bad, timeout=5)
            np.testing.assert_array_equal(stream.read(32), self.stereo[:, 17:32] / 4)
            self.assertIsNone(stream.status()["error"])

    def test_bad_processor_recovers_on_next_commit_and_late_fade_finishes(self):
        (self.root / "broken.py").write_text("def process(c): raise RuntimeError('fixture failure')")
        with self.stream(fade=128) as stream:
            bad = self.change(tracks={"backing": {"effects": ["fx"]}},
                              effects={"fx": {"op": "python", "source": "broken.py"}})
            with self.assertRaisesRegex(RuntimeError, "fixture failure"):
                stream.wait(bad, timeout=10)
            np.testing.assert_array_equal(stream.read(254), self.stereo[:, :254])
            final = self.change(backing_gain=0)
            stream.wait(final, timeout=5)
            tail = stream.read(10)
            np.testing.assert_array_equal(tail, self.stereo[:, 254:] * [.5, 0])
            self.assertTrue(stream.status()["ended"])
            self.assertEqual(stream.status()["fade_remaining"], 0)
            self.assertEqual(stream.events()[-2]["fade"], 2)

    def test_score_tempo_and_effect_change_on_one_running_stream(self):
        # Move a beat-anchored cut and process the added clip in a new insert.
        score = dict(tracks={"claps": {}}, backing_gain=0, tempo=[[0, 120]],
                     takes={"x": "source.wav"}, clips={"hit": dict(
                         take="x", track="claps", span=[{"beat": "1/64"}, {"beat": "1/32"}])})
        self.change(**score)
        base = ep.render(self.writer.snapshot()["project"], root=self.root, store=self.store)
        with self.stream(fade=0, loop=True, base=base) as stream:
            before = stream.read(256)
            np.testing.assert_array_equal(before, base.audio())
            score["tempo"] = [[0, 60]]
            score["effects"] = {"trim": dict(op="mix", params={"audio": .5})}
            score["tracks"]["claps"]["effects"] = ["trim"]
            token = self.change(**score)
            stream.wait(token, timeout=5)
            after = stream.read(256)
            run = ep.render(self.writer.snapshot()["project"], root=self.root,
                            store=self.store, fresh=True)
            np.testing.assert_array_equal(after, run.audio())
            self.assertFalse(np.array_equal(before, after))
            self.assertFalse(after[:, :125].any())
            self.assertTrue(after[:, 125:250].all())

    def test_invalid_controls_close_and_private_buffers(self):
        for options in [dict(loop=1), dict(fade=-1), dict(poll=0), dict(poll=float("nan")),
                        dict(quantum=False), dict(region="missing")]:
            with self.assertRaises(ValueError):
                self.stream(**options)
        with ep.Playback(self.writer.path, store=self.store, loop=True) as stream:
            for n in [True, 0, -2, 1.5]:
                with self.assertRaises(ValueError):
                    stream.read(n)
            for token in ["", None, "unrelated.1", "bad"]:
                with self.assertRaises(ValueError):
                    stream.wait(token, timeout=.1)
            stream.read(256)[:] = 0
            np.testing.assert_array_equal(stream.read(256), self.stereo)
            stream.events()[0].clear()
            self.assertEqual(stream.events()[0]["action"], "start")
        stream.close()
        self.assertTrue(stream.status()["closed"])
        with self.assertRaisesRegex(RuntimeError, "closed"):
            stream.read(1)
