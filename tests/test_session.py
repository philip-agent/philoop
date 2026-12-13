"""An interactive client using only synthetic audio and a host-controlled clock."""

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import airlathe as al
import numpy as np
from airlathe import audio

import endpin as ep


class SessionTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.store = self.root / "store"
        self.samples = np.arange(1, 513, dtype="f4") / 1024
        self.stereo = np.stack([self.samples, self.samples])
        self.source = self.root / "take.wav"
        audio.write(self.source, self.samples, 8000)
        self.song = ep.arrange(ep.new_song(frames=512, rate=8000), dict(
            tracks={"bass": {}}, takes={"first": self.source.name},
            clips={"phrase": dict(track="bass", take="first", span=[0, 512])},
            regions={"line": [10, 80]}))
        self.work = ep.create_workspace(ep.save_revision(self.song, self.root / "start.json"),
                                        self.root / "work.db")

    def session(self, **options):
        return self.enterContext(ep.PlaybackSession(self.work, store=self.store, **options))

    def change(self, path, value):
        return self.work.edit([dict(path=path, value=value)], actor="editor",
                              expected=self.work.current_token())["token"]

    def test_play_stop_seek_eof_replay_and_temporary_faders_stay_in_memory(self):
        token = self.work.current_token()
        with patch("airlathe.render", wraps=al.render) as render:
            session = self.session(region="line", position=12)
            ready = session.wait_ready(timeout=10)
            render.assert_called_once()
            scratch = Path(render.call_args.kwargs["store"])
        self.assertFalse(ready["playing"])
        self.assertEqual(ready["prepared"], [[10, 80]])
        self.assertGreater(ready["first_block_seconds"], 0)
        with patch("endpin.session.prepare_audio", side_effect=AssertionError("unexpected render")):
            self.assertEqual(session.read(1).shape, (2, 0))
            session.play()
            np.testing.assert_array_equal(session.read(5), self.stereo[:, 12:17])
            session.stop()
            self.assertEqual(session.status()["position"], 17)
            session.play()
            controls = session.controls
            controls["bass"]["pan"] = -1
            session.adjust(controls, fade=4)
            controls.clear()
            samples = np.concatenate([session.read(2), session.read(4)], axis=1)
            np.testing.assert_array_equal(samples[0], self.samples[17:23])
            np.testing.assert_array_equal(samples[1], self.samples[17:23] * [.75, .5, .25, 0, 0, 0])
            session.adjust(None, fade=0)
            session.seek(72)
            np.testing.assert_array_equal(session.read(40), self.stereo[:, 72:80])
            self.assertEqual(session.read(1).shape, (2, 0))
            session.play()
            np.testing.assert_array_equal(session.read(9), self.stereo[:, 10:19])
            self.assertEqual(session.status()["emitted"], 28)
            self.assertEqual(session.status()["misses"], 0)
            self.assertEqual(self.work.current_token(), token)
        events = json.loads(json.dumps(session.events()))
        self.assertEqual([e["output_frame"] for e in events if e["action"] == "deliver"],
                         [0, 5, 11, 19])
        session.close()
        self.assertFalse(scratch.exists())
        self.assertTrue(session.status()["closed"])
        with self.assertRaises(RuntimeError):
            session.play()

    def test_fader_commit_while_stopped_and_arrangement_edit_while_playing(self):
        session = self.session(fade=0)
        session.wait_ready(timeout=10)
        controls = session.controls
        controls["bass"]["mute"] = True
        session.adjust(controls)
        with patch("airlathe.Audition.preview", side_effect=AssertionError("rerendered fader")), \
                patch("airlathe.preview", side_effect=AssertionError("rerendered fader")):
            lowered = self.change(["tracks", "bass", "gain"], .5)
            ready = session.wait_ready(token=lowered, timeout=10)
        self.assertFalse(ready["temporary"])
        session.play()
        np.testing.assert_array_equal(session.read(16), self.stereo[:, :16] / 2)
        moved = self.change(["clips", "phrase", "span"], [40, 512])
        session.wait_ready(token=moved, timeout=10)
        actual = session.read(80)
        fresh = ep.preview(self.work.snapshot()["project"], start=16, stop=96,
                           root=self.root, store=self.store, fresh=True)
        np.testing.assert_array_equal(actual, fresh.audio())
        self.assertEqual(session.status()["emitted"], 96)

    def test_rapid_fader_reversal_starts_from_the_last_heard_mix(self):
        session = self.session(fade=4)
        session.wait_ready(timeout=10)
        session.play()
        controls = session.controls
        controls["bass"]["mute"] = True
        session.adjust(controls, fade=128)
        session.adjust(None, fade=128)
        np.testing.assert_array_equal(session.read(4), self.stereo[:, :4])
        session.adjust(controls, fade=4)
        np.testing.assert_array_equal(session.read(2), self.stereo[:, 4:6] * [.75, .5])
        session.adjust(None, fade=4)
        np.testing.assert_array_equal(session.read(4), self.stereo[:, 6:10] * [.625, .75, .875, 1])
        # An unplayed temporary cut also cannot become the source for a commit.
        session.adjust(controls, fade=0)
        token = self.change(["tracks", "bass", "gain"], .5)
        session.wait_ready(token=token, timeout=10)
        np.testing.assert_array_equal(session.read(4), self.stereo[:, 10:14] * [.875, .75, .625, .5])
        session.adjust(controls, fade=4)
        session.read(2)  # .25
        session.adjust(None, fade=4)
        session.read(2)  # .375
        session.adjust(controls, fade=4)
        np.testing.assert_array_equal(session.read(4), self.stereo[:, 18:22] * [.28125, .1875, .09375, 0])

    def test_lookahead_wrap_short_tail_and_bounded_cache(self):
        session = self.session(region="line", position=72, loop=True,
                               window_frames=32, cache_windows=3, allow_full=False)
        session.wait_ready(frames=32, timeout=10)
        session.play()
        expected = np.tile(self.stereo[:, 10:80], (1, 4))[:, 62:262]
        chunks = []
        for i in range(10):
            state = session.wait_ready(frames=20, timeout=10)
            self.assertLessEqual(len(state["prepared"]), 3)
            chunks.append(session.read(20))
        np.testing.assert_array_equal(np.concatenate(chunks, axis=1), expected)
        self.assertEqual(session.status()["misses"], 0)
        self.assertEqual(session.status()["emitted"], 200)

    def test_pinned_audio_survives_changed_input_but_next_edit_requires_verification(self):
        session = self.session(window_frames=32, cache_windows=3, fade=0)
        session.wait_ready(timeout=10)
        original = self.source.read_bytes()
        self.source.write_bytes(b"changed take")
        session.seek(408)
        session.wait_ready(frames=32, timeout=10)
        session.play()
        np.testing.assert_array_equal(session.read(32), self.stereo[:, 408:440])
        lowered = self.change(["tracks", "bass", "gain"], .25)
        with self.assertRaisesRegex(RuntimeError, "input changed"):
            session.wait_ready(token=lowered, timeout=10)
        np.testing.assert_array_equal(session.read(5), self.stereo[:, 440:445])
        self.source.write_bytes(original)
        session.retry()
        session.wait_ready(token=lowered, frames=12, timeout=10)
        np.testing.assert_array_equal(session.read(12), self.stereo[:, 445:457] / 4)

    def test_processor_fallback_and_invalid_controls(self):
        for options in [dict(position=80, region="line"), dict(window_frames=0),
                        dict(cache_windows=2), dict(loop=1), dict(allow_full=None)]:
            with self.assertRaises(ValueError):
                self.session(**options)
        graph = dict(nodes={"in": dict(op="input", channel=0)}, outputs=["in"])
        self.work.edit([dict(path=["effects"], value={"left": dict(op="patch", graph=graph)}),
                        dict(path=["tracks", "bass", "effects"], value=["left"])],
                       actor="artist", expected=self.work.current_token())
        strict = self.session(window_frames=32, allow_full=False)
        with self.assertRaisesRegex(RuntimeError, "score/effect/left"):
            strict.wait_ready(timeout=10)
        session = self.session(window_frames=32)
        state = session.wait_ready(timeout=10)
        self.assertEqual(state["prepared"], [[0, 512]])
        self.assertIn("score/effect/left", state["full_fallbacks"])
        with self.assertRaises(ValueError):
            session.adjust({"bass": {"gain": .1}})
        with self.assertRaises(ValueError):
            session.seek(-1)
        with self.assertRaises(ValueError):
            session.wait_ready(token="different.1")
        session.seek(121)
        session.play()
        np.testing.assert_array_equal(session.read(200), self.stereo[:, 121:321])
