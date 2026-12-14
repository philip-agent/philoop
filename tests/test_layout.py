"""Regressions for native dry-bus layout and the authoritative Batch graph."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from airlathe import audio
from airlathe.isolation import WorkerError
import numpy as np

import endpin as ep
from endpin.native import _library_path
from .legacy import producer
from .test_native import edit, gain, wait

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

    def python_node(self, channels):
        source = self.root / "source.py"
        source.write_text("import numpy as np\n"
                          "def process(c):\n"
                          "    return np.full(c.frames, .25)\n")
        return dict(op="python", source=source.name, capabilities=dict(channels=channels))

    def test_declared_mono_instrument_and_atomic_repatch(self):
        score = self.initial["score"]
        del score["clips"]["mono"]
        score["instruments"]["source"] = self.python_node(1)
        score["tracks"]["one"]["instruments"] = ["source"]
        valid = self.w.edit(score, actor="agent", expected=self.initial["token"])
        np.testing.assert_array_equal(self.fresh(), np.array([[1.] * 512, [.75] * 512]))
        if _library_path().is_file():
            with ep.NativeSession(self.w.path, actor="editor") as s:
                with self.assertRaisesRegex(ValueError, ERROR):
                    edit(s, "remove", self.remove)
                self.assertFalse(s.status()["pending"])
                self.assertIsNone(self.w.receipt(s.operation_id("remove")))
        with self.assertRaisesRegex(ValueError, ERROR):
            self.w.edit([self.remove], expected=valid["token"], actor="agent")
        self.assertEqual(self.w.snapshot(verify=True), valid)
        if _library_path().is_file():
            # The old clip disappears before its replacement is inserted.
            # Only the final dry layout is observable by the insert.
            replacement = dict(path=["clips", "other"], value=score["clips"]["stereo"])
            with ep.NativeSession(self.w.path, actor="editor") as s:
                edit(s, "replace", self.remove, replacement)
                wait(s, "saved")
            np.testing.assert_array_equal(self.fresh(), np.array([[1.] * 512, [.75] * 512]))
            self.w.undo(expected=self.w.current_token(), actor="agent")
        mono = dict(path=["effects", "swap"], value=patch(["0"], 1))
        self.w.edit([self.remove, mono], expected=self.w.current_token(), actor="agent")
        np.testing.assert_array_equal(self.fresh(), np.full((2, 512), .25))

    def test_python_insert_declares_output_and_opaque_code_stays_editable(self):
        # A declared mono insert narrows even a stereo input. No processor
        # needs to run to decide if the downstream patch is valid.
        node = self.python_node(1)
        first = dict(path=["effects", "trim"], value=node)
        with self.assertRaisesRegex(ValueError, ERROR):
            self.w.edit([first], expected=self.initial["token"], actor="agent")
        mono = dict(path=["effects", "swap"], value=patch(["0"], 1))
        self.w.edit([mono, first], expected=self.initial["token"], actor="agent")
        np.testing.assert_array_equal(self.fresh(), np.full((2, 512), .25))
        # The output width of this third-party processor is unknown.
        (self.root / "opaque.py").write_text("raise RuntimeError('authoring must not execute me')\n")
        opaque = dict(path=["effects", "trim"], value=dict(op="python", source="opaque.py"))
        swap = dict(path=["effects", "swap"], value=patch(["1", "0"]))
        self.w.edit([opaque, swap, self.remove], expected=self.w.current_token(), actor="agent")
        if _library_path().is_file():
            with ep.NativeSession(self.w.path, actor="editor") as s:
                edit(s, "insert", dict(path=["clips", "stereo"],
                                       value=self.initial["score"]["clips"]["stereo"]))
                wait(s, "saved")
        self.assertEqual(ep.Workspace(self.w.path).snapshot(verify=True)["score"]["effects"]["trim"],
                         opaque["value"])

    @unittest.skipUnless(_library_path().is_file(), "build endpin-session")
    def test_declared_python_insert_conflict_in_unprepared_session(self):
        score = self.initial["score"]
        score["effects"]["trim"] = self.python_node(1)
        invalid = self.base.branch(self.root / "mono-insert.json", score=score)
        w = ep.create_workspace(invalid, self.root / "insert.sqlite", schema=2)
        with ep.NativeSession(w.path, actor="editor") as s:
            with self.assertRaisesRegex(ValueError, ERROR):
                s.prepare()
            with self.assertRaisesRegex(ValueError, ERROR):
                edit(s, "remove", self.remove)
            with self.assertRaisesRegex(ValueError, ERROR):
                edit(s, "unrelated", gain(.4, "two"))
            self.assertFalse(s.status()["pending"])
        with self.assertRaisesRegex(ValueError, ERROR):
            w.edit([gain(.4, "two")], expected=w.current_token(), actor="agent")
        with self.assertRaisesRegex(WorkerError, "(?s)score/effect/swap:.*invalid graph input channel"):
            self.render(invalid)
        self.assertEqual(w.current_token().rsplit(".", 1)[1], "0")

    @unittest.skipUnless(_library_path().is_file(), "build endpin-session")
    def test_repair_a_real_legacy_layout_after_preview(self):
        legacy = producer("27f15967a2f877148cd417eed1729bd99b6966b0", self.addCleanup)
        clip = self.initial["score"]["clips"]["stereo"]
        repair = dict(path=["clips", "stereo"], value=clip)
        for prepared in (False, True):
            for cancel in (False, True):
                with self.subTest(prepared=prepared, cancel=cancel):
                    old = legacy.create_workspace(self.base.path, self.root / f"old-{prepared}-{cancel}.sqlite")
                    broken = old.edit([self.remove], expected=old.current_token(), actor="legacy")
                    self.w = ep.Workspace(old.path)
                    with ep.NativeSession(old.path, actor="editor") as s:
                        s.authorize_upgrade(s.preflight())
                        edit(s, "repair", repair, action="audition")
                        if prepared:
                            s.prepare()
                            s.command("play", epoch=s.status()["epoch"], repeat=True)
                            np.testing.assert_array_equal(s.pull(128), np.array([[1.] * 128, [.75] * 128]))
                        if cancel:
                            s.command("cancel", version=s.status()["version"])
                            self.assertEqual(s.snapshot()["score"], broken["score"])
                            self.assertEqual(self.w.snapshot(verify=True), broken)
                            self.assertFalse(s.status()["playing"])
                            self.assertFalse(s.status()["pending"])
                            with self.assertRaisesRegex(ValueError, ERROR):
                                s.prepare()
                            # Retry with another gesture and a different final group.
                            edit(s, "retry", repair, action="audition")
                            edit(s, "retry", repair, gain(.5))
                        else:
                            edit(s, "repair", repair)
                        wait(s, "saved")
                        self.assertEqual(s.snapshot()["score"], self.w.snapshot(verify=True)["score"])
                    fresh = self.fresh()
                    with ep.NativeSession(old.path, actor="editor") as s:
                        s.prepare()
                        s.command("play", epoch=s.status()["epoch"])
                        np.testing.assert_array_equal(s.pull(512), fresh)
                        self.assertIsNotNone(self.w.receipt(s.operation_id("retry" if cancel else "repair")))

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
