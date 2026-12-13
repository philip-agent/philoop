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

    def test_first_window_is_usable_while_the_worker_prepares_more(self):
        busy, release = threading.Event(), threading.Event()
        original = al.preview

        def slow(graph, **options):
            if options["start"] == 57:
                busy.set()
                if not release.wait(10):
                    raise TimeoutError("first read blocked")
            return original(graph, **options)

        with patch("airlathe.preview", side_effect=slow), self.stream(
                region=[10, 230], position=40, initial_frames=17, allow_full=False) as stream:
            try:
                self.assertTrue(busy.wait(5))
                state = stream.status()
                self.assertEqual(state["prepared"], [40, 57])
                self.assertGreater(state["first_block_seconds"], 0)
                self.assertEqual(state["full_fallbacks"], [])
                np.testing.assert_array_equal(stream.read(17), self.stereo[:, 40:57])
                jump = stream.seek(48)
                self.assertEqual((jump["previous"], jump["project_frame"], jump["output_frame"]),
                                 (57, 48, 17))
                self.assertGreaterEqual(jump["delay_seconds"], 0)
                jump.clear()
                self.assertEqual(stream.events()[-1]["requested"], 48)
            finally:
                release.set()
            np.testing.assert_array_equal(stream.read(300), self.stereo[:, 48:230])
            self.assertEqual(stream.status()["emitted"], 199)
            self.assertTrue(stream.status()["ended"])
            with self.assertRaises(RuntimeError):
                stream.seek(10)

    def test_backward_seek_retargets_ready_and_in_flight_replacements(self):
        busy, release = threading.Event(), threading.Event()
        original = al.preview

        def slow(graph, **options):
            gain = graph["metadata"]["arrangement"]["score"].get("backing_gain")
            if gain == .5 and options["start"] == 80:
                busy.set()
                if not release.wait(10):
                    raise TimeoutError("seek blocked by edit")
            return original(graph, **options)

        with patch("airlathe.preview", side_effect=slow), self.stream(fade=0) as stream:
            stream.read(80)
            edit = self.change(backing_gain=.5)
            try:
                self.assertTrue(busy.wait(5))
                stream.seek(20)
                np.testing.assert_array_equal(stream.read(8), self.stereo[:, 20:28])
            finally:
                release.set()
            stream.wait(edit, timeout=10)
            self.assertEqual(stream.status()["ready"], edit)
            stream.seek(10)  # The ready suffix no longer covers this cursor either.
            stream.wait(edit, timeout=10)
            np.testing.assert_array_equal(stream.read(17), self.stereo[:, 10:27] / 2)
            self.assertEqual([e["start"] for e in stream.events() if e["action"] == "prepare"],
                             [80, 28, 10])
            # Even a failed later revision must not prevent revisiting the active one.
            (self.root / "bad.py").write_text("def process(c): raise RuntimeError('broken')")
            broken = self.change(tracks={"backing": dict(effects=["fx"])},
                                 effects={"fx": dict(op="python", source="bad.py")})
            with self.assertRaises(RuntimeError):
                stream.wait(broken, timeout=10)
            self.assertEqual(stream.seek(6)["token"], edit)
            np.testing.assert_array_equal(stream.read(15), self.stereo[:, 6:21] / 2)
            self.assertEqual(stream.status()["emitted"], 120)

    def test_loop_seek_cuts_a_fade_and_preserves_the_output_clock(self):
        with self.stream(region="line", position=18, initial_frames=1,
                         loop=True, quantum=4, fade=5) as stream:
            expected = self.stereo[:, [18, 19, 10, 11, 12]]
            np.testing.assert_array_equal(stream.read(5), expected)
            edit = self.change(backing_gain=.25, regions={"line": [150, 160]})
            stream.wait(edit, timeout=10)
            stream.seek(17)
            transition = stream.read(4)
            expected = self.stereo[:, [17, 18, 19, 10]] * [1, 1, 1, .85]
            np.testing.assert_array_equal(transition, expected.astype("f4"))
            self.assertEqual(stream.status()["fade_remaining"], 4)
            self.assertEqual(stream.seek(14)["output_frame"], 9)
            self.assertEqual(stream.status()["fade_remaining"], 0)
            np.testing.assert_array_equal(stream.read(20),
                                          np.tile(self.stereo[:, 10:20], (1, 3))[:, 4:24] / 4)
            self.assertEqual(stream.status()["position"], 14)
            self.assertEqual(stream.status()["emitted"], 29)

    def test_quantized_edit_beyond_lookahead_targets_the_next_loop(self):
        # The entire loop cannot fit in either of the two-second rolling buffers.
        length = 41000
        source = np.tile(self.dry, 161)[:length]
        audio.write(self.root / "loop.wav", source, 8000)
        song = ep.new_song(frames=length, rate=8000)
        score = dict(tracks={"backing": {}}, takes={"x": "loop.wav"},
                     clips={"loop": dict(take="x", span=[0, length])})
        revision = ep.save_revision(ep.arrange(song, score), self.root / "loop.json")
        ws = ep.create_workspace(revision, self.root / "loop.db")
        with ep.Playback(ws, store=self.store, initial_frames=100, loop=True, quantum=length,
                         fade=0, allow_full=False) as stream:
            np.testing.assert_array_equal(stream.read(300)[0], source[:300])
            edit = ws.edit([dict(path=["tracks", "backing", "gain"], value=.5)],
                           actor="human", expected=ws.current_token())
            stream.wait(edit["token"], timeout=10)
            np.testing.assert_array_equal(stream.read(length - 300)[0], source[300:])
            np.testing.assert_array_equal(stream.read(500)[0], source[:500] / 2)
            self.assertEqual(stream.status()["active"], edit["token"])
            self.assertEqual(stream.status()["prepared"], [0, 16000])

    def test_buffer_failure_preserves_prepared_audio_and_can_retry(self):
        original = al.preview
        broken = threading.Event()
        broken.set()

        def fail(graph, **options):
            if options["start"] == 8 and broken.is_set():
                raise RuntimeError("failed continuation")
            return original(graph, **options)

        with patch("airlathe.preview", side_effect=fail), self.stream(initial_frames=8) as stream:
            np.testing.assert_array_equal(stream.read(30), self.stereo[:, :8])
            with self.assertRaisesRegex(RuntimeError, "failed continuation"):
                stream.read(1)
            self.assertEqual(stream.status()["buffer_error"]["token"], self.writer.current_token())
            self.assertEqual(stream.status()["emitted"], 8)
            broken.clear()
            stream.retry()
            np.testing.assert_array_equal(stream.read(30), self.stereo[:, 8:38])

    def test_cold_seek_reverifies_inputs_and_does_not_move_on_failure(self):
        with self.stream(position=120, initial_frames=24) as stream:
            source = self.root / "source.wav"
            data = source.read_bytes()
            source.write_bytes(b"not the verified recording")
            with self.assertRaisesRegex(ValueError, "input changed"):
                stream.seek(12)
            np.testing.assert_array_equal(stream.read(10), self.stereo[:, 120:130])
            source.write_bytes(data)
            jump = stream.seek(12)
            self.assertEqual(jump["previous"], 130)
            np.testing.assert_array_equal(stream.read(10), self.stereo[:, 12:22])

    def test_full_fallback_runs_once_and_covers_seeks(self):
        graph = dict(nodes={"left": dict(op="input", channel=0)}, outputs=["left"])
        self.change(tracks={"backing": dict(effects=["patch"])},
                    effects={"patch": dict(op="patch", graph=graph)})
        with patch("airlathe.preview", wraps=al.preview) as preview:
            with self.assertRaisesRegex(ValueError, "score/effect/patch"):
                self.stream(initial_frames=4, allow_full=False)
            preview.assert_not_called()
            with self.stream(region="line", position=15, initial_frames=2) as stream:
                self.assertEqual(stream.status()["prepared"], [10, 20])
                self.assertIn("score/effect/patch", stream.status()["full_fallbacks"])
                stream.seek(11)
                np.testing.assert_array_equal(stream.read(20), self.stereo[:, 11:20])
            preview.assert_called_once()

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
                        dict(quantum=False), dict(region="missing"), dict(allow_full=0),
                        dict(position=True), dict(position=20, region="line"),
                        dict(initial_frames=0), dict(initial_frames=True)]:
            with self.assertRaises(ValueError):
                self.stream(**options)
        with ep.Playback(self.writer.path, store=self.store, loop=True) as stream:
            for n in [True, 0, -2, 1.5]:
                with self.assertRaises(ValueError):
                    stream.read(n)
            for target in [True, -1, 256, 1.5, None]:
                with self.assertRaises(ValueError):
                    stream.seek(target)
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
        with self.assertRaisesRegex(RuntimeError, "stopped"):
            stream.seek(1)
