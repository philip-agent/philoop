"""Control a running session while a worker is busy. No devices or timing thresholds."""

import tempfile
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest.mock import patch

import numpy as np
from airlathe import audio

import endpin as ep
from endpin.session import prepare_audio


class SessionRaceTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        signal = np.arange(1, 257, dtype="f4") / 512
        self.stereo = np.stack([signal, signal])
        audio.write(self.root / "source.wav", signal, 8000)
        graph = dict(version=1, rate=8000, frames=256, output="bed",
                     nodes={"bed": dict(op="sample", files={"audio": "source.wav"})})
        song = ep.arrange(graph, dict(tracks={"backing": dict(gain=1)}))
        self.ws = ep.create_workspace(ep.save_revision(song, self.root / "song.json"),
                                      self.root / "work.db")
        self.busy, self.release = threading.Event(), threading.Event()

    def session(self, blocked, *, fail=False):
        def prepare(project, start, stop, **options):
            gain = project["metadata"]["arrangement"]["score"]["tracks"]["backing"]["gain"]
            if (gain, start) == blocked:
                self.busy.set()
                if not self.release.wait(10):
                    raise TimeoutError("transport waited for the renderer")
                if fail:
                    raise RuntimeError("obsolete window failed")
            if gain == .125:
                raise RuntimeError("failed edit")
            return prepare_audio(project, start, stop, **options)

        self.enterContext(patch("endpin.session.prepare_audio", side_effect=prepare))
        session = self.enterContext(ep.PlaybackSession(self.ws, store=self.root / "cache",
                                                      window_frames=32, fade=0, poll=.01))
        self.addCleanup(self.release.set)
        return session

    def change(self, gain):
        return self.ws.edit([dict(path=["tracks", "backing", "gain"], value=gain)],
                            actor="producer", expected=self.ws.current_token())["token"]

    def test_cold_play_and_rapid_seeks_do_not_wait_for_opening_window(self):
        session = self.session((1, 0))
        self.assertTrue(self.busy.wait(5))
        session.play()
        self.assertIsNone(session.read(10))
        session.stop()
        session.seek(85)
        session.play()
        session.seek(160)
        self.assertIsNone(session.read(10))
        self.assertEqual(session.status()["emitted"], 0)
        self.release.set()
        session.wait_ready(timeout=5)
        np.testing.assert_array_equal(session.read(10), self.stereo[:, 160:170])
        self.assertEqual(session.status()["position"], 170)

    def test_failure_at_abandoned_cursor_does_not_block_current_cursor(self):
        session = self.session((1, 0), fail=True)
        self.assertTrue(self.busy.wait(5))
        session.seek(160)
        self.release.set()
        session.wait_ready(timeout=5)
        session.play()
        np.testing.assert_array_equal(session.read(8), self.stereo[:, 160:168])

    def test_play_through_superseded_and_failed_edits(self):
        session = self.session((.5, 0))
        session.wait_ready(timeout=5)
        session.play()
        stale = self.change(.5)
        self.assertTrue(self.busy.wait(5))
        latest = self.change(.25)
        np.testing.assert_array_equal(session.read(8), self.stereo[:, :8])
        self.release.set()
        session.wait_ready(token=latest, timeout=5)
        with self.assertRaises(ep.Conflict):
            session.wait_ready(token=stale, timeout=5)
        np.testing.assert_array_equal(session.read(8), self.stereo[:, 8:16] / 4)
        with self.assertRaisesRegex(RuntimeError, "failed edit"):
            session.wait_ready(token=self.change(.125), timeout=5)
        np.testing.assert_array_equal(session.read(8), self.stereo[:, 16:24] / 4)
        self.assertEqual(session.status()["active"], latest)

    def test_close_wakes_waiters_before_joining_a_busy_worker(self):
        session = self.session((1, 0))
        self.assertTrue(self.busy.wait(5))
        with ThreadPoolExecutor(max_workers=1) as executor:
            closing = executor.submit(session.close)
            try:
                with self.assertRaisesRegex(RuntimeError, "closed"):
                    session.wait_ready(timeout=5)
                self.assertFalse(closing.done())
            finally:
                self.release.set()
            closing.result(timeout=5)
        self.assertFalse(session.status()["ready"])
