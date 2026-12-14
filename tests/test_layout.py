"""Regressions for native dry-bus layout and the authoritative Batch graph."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from airlathe import audio
from airlathe.isolation import WorkerError
import numpy as np

import endpin as ep
from endpin.native import _library_path
from .test_native import edit, wait

ERROR = "score/effect/swap: invalid graph input channel"


def patch(outputs, channels=2):
    nodes = {str(c): dict(op="input", channel=c) for c in range(channels)}
    return dict(op="patch", graph=dict(nodes=nodes, outputs=outputs))


class Layout(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        song = ep.new_song(frames=512)
        score = song["metadata"]["arrangement"]["score"]
        score["tracks"] = {"one": {"effects": ["trim", "swap"]}, "two": {}}
        score["effects"] = dict(trim=dict(op="mix"), swap=patch(["1", "0"]))
        audio.write(self.root / "mono.wav", np.full(512, .25), 48000)
        audio.write(self.root / "stereo.wav", np.array([[.5] * 512, [.75] * 512]), 48000)
        for k in ["mono", "stereo"]:
            score["takes"][k] = k + ".wav"
            score["clips"][k] = dict(track="one", take=k, span=[0, 512])
        self.base = ep.save_revision(ep.arrange(song, score), self.root / "base.json")
        self.w = ep.create_workspace(self.base, self.root / "draft.sqlite", schema=2)
        self.initial = self.w.snapshot(verify=True)
        self.remove = dict(path=["clips", "stereo"])
        self.move = dict(path=["clips", "stereo", "track"], value="two")

    def render(self, revision):
        return np.array(revision.render(fresh=True, store=self.root / "store").audio())

    def fresh(self):
        name = self.w.current_token() + ".json"
        child = self.w.publish(self.root / name, expected=self.w.current_token())
        return self.render(ep.open_revision(child.path, expected=child.id))

    def test_standalone_validation_rejects_only_proven_conflicts(self):
        reference = self.render(self.base)
        np.testing.assert_array_equal(reference, np.array([[1.] * 512, [.75] * 512]))
        with self.assertRaisesRegex(ValueError, ERROR):
            self.w.edit([self.remove], expected=self.initial["token"], actor="agent")
        self.assertEqual(self.w.snapshot(), self.initial)
        # The same authored graph, independent of workspace validation.
        score = ep.apply_edits(self.initial["score"], [self.remove])
        invalid = self.base.branch(self.root / "invalid.json", score=score)
        with self.assertRaisesRegex(WorkerError, ERROR):
            self.render(invalid)
        if _library_path().is_file():
            draft = ep.create_workspace(invalid, self.root / "invalid.sqlite")
            with ep.NativeSession(draft.path, actor="A") as s:
                with self.assertRaisesRegex(ValueError, ERROR):
                    s.prepare()
                self.assertEqual(s.snapshot()["score"], score)
        # Replacing the insert and changing the source in one group is valid.
        mono = dict(path=["effects", "swap"], value=patch(["0"], channels=1))
        self.w.edit([self.remove, mono], expected=self.initial["token"], actor="agent")
        expected = self.fresh()
        np.testing.assert_array_equal(expected, np.full((2, 512), .25))
        if _library_path().is_file():
            with ep.NativeSession(self.w.path, actor="A") as s:
                s.prepare()
                s.command("play", epoch=0)
                np.testing.assert_array_equal(s.pull(512), expected)

    @unittest.skipUnless(_library_path().is_file(), "build endpin-session")
    def test_reject_atomic_layout_change_and_cancel_previous_preview(self):
        with ep.NativeSession(self.w.path, actor="A") as s:
            s.prepare()
            s.command("play", epoch=0, repeat=True)
            reference = self.render(self.base)
            np.testing.assert_array_equal(s.pull(512), reference)
            edit(s, "gesture", dict(path=["clips", "mono"]), action="audition")
            np.testing.assert_array_equal(s.pull(128), np.array([[.75] * 128, [.5] * 128]))
            for invalid in (self.remove, self.move,
                            dict(path=["clips", "stereo", "take"], value="mono")):
                with self.assertRaisesRegex(ValueError, ERROR):
                    edit(s, "gesture", invalid)
                self.assertEqual(s.snapshot()["score"], self.initial["score"])
                self.assertFalse(s.status()["pending"])
                self.assertFalse(s.status()["can_undo"])
                np.testing.assert_array_equal(s.pull(512), reference)
            self.assertEqual(self.w.snapshot(verify=True), self.initial)
            self.assertIsNone(self.w.receipt(s.operation_id("gesture")))
            # The intermediate dry bus would be mono. The final group leaves
            # an empty track, which compile_tracks feeds stereo silence.
            key = edit(s, "both", self.move, dict(path=["clips", "mono"]))["operation"]
            wait(s, "saved")
            alternate = self.fresh()
            np.testing.assert_array_equal(s.pull(512), alternate)
            np.testing.assert_array_equal(alternate, np.array([[.5] * 512, [.75] * 512]))
        with ep.NativeSession(self.w.path, actor="A") as s:
            s.prepare()
            s.command("play", epoch=0, repeat=True)
            np.testing.assert_array_equal(s.pull(512), alternate)
            s.command("undo", target=key, version=1)
            wait(s, "saved")
            np.testing.assert_array_equal(s.pull(512), self.fresh())
            self.assertEqual(s.snapshot()["score"], self.initial["score"])
            s.command("redo", target=key, version=s.status()["version"])
            wait(s, "saved")
            np.testing.assert_array_equal(s.pull(512), self.fresh())

    @unittest.skipUnless(_library_path().is_file(), "build endpin-session")
    def test_destination_and_serial_inserts(self):
        # Moving only a mono source onto a silent track also narrows a bus.
        changes = [dict(path=["tracks", "one", "effects"], value=[]),
                   dict(path=["tracks", "two", "effects"], value=["swap"])]
        self.w.edit(changes, expected=self.initial["token"], actor="agent")
        move_mono = dict(path=["clips", "mono", "track"], value="two")
        with ep.NativeSession(self.w.path, actor="A") as s:
            with self.assertRaisesRegex(ValueError, ERROR):
                edit(s, "move", move_mono)
            self.assertEqual(s.snapshot()["score"], self.w.snapshot()["score"])
        # A one-output insert in front of a two-channel swap is invalid even
        # with a stereo source. Duplicating the mono input explicitly works.
        route = dict(path=["tracks", "two", "effects"], value=["first", "swap"])
        with self.assertRaisesRegex(ValueError, ERROR):
            self.w.edit([route, dict(path=["effects", "first"], value=patch(["0"], 1))],
                        actor="agent", expected=self.w.current_token())
        self.w.edit([route, dict(path=["effects", "first"], value=patch(["0", "0"], 1))],
                    actor="agent", expected=self.w.current_token())
        with ep.NativeSession(self.w.path, actor="A") as s:
            s.prepare()
            s.command("play", epoch=0)
            edit(s, "move", move_mono)
            wait(s, "saved")
            np.testing.assert_array_equal(s.pull(512), self.fresh())
