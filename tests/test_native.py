"""Real workspaces, real native sink, no audio device."""
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
import sqlite3
import time
import unittest

import numpy as np
from airlathe import audio

import endpin as ep
from endpin.native import _library_path


def wait(session, kind, count=1):
    deadline = time.monotonic() + 10
    events = []
    while time.monotonic() < deadline:
        events.extend(session.poll())
        if sum(e["kind"] == kind for e in events) >= count:
            return events
        time.sleep(.01)
    raise AssertionError((session.status(), events))


def edit(session, gesture, *edits, action="commit"):
    return session.command(action, version=session.status()["version"], gesture=gesture, edits=edits)


def gain(level, track="one"):
    return dict(path=["tracks", track, "gain"], value=level)


class Authoring(unittest.TestCase):
    def test_agent_whole_song_without_a_session(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            code = root / "whole.py"
            code.write_text("import numpy as np\n"
                            "def process(c):\n"
                            "    x = np.arange(c.frames, dtype=float)\n"
                            "    return np.stack([x[::-1], x]) * c.params['scale']\n")
            project = ep.new_song(frames=128)
            score = project["metadata"]["arrangement"]["score"]
            score["tracks"]["one"] = dict(instruments=["mirror"])
            score["instruments"]["mirror"] = dict(op="python", source=code.name,
                                                   params=dict(scale=.001))
            first = ep.save_revision(ep.arrange(project, score), root / "first.json",
                                     decision={"technique": "reverse a full phrase"})
            work = ep.create_workspace(first, root / "edit.sqlite")
            state = work.edit([dict(path=["instruments", "mirror", "params", "scale"], value=.002)],
                              actor="agent", expected=work.current_token())
            child = work.publish(root / "second.json", expected=state["token"])
            reopened = ep.open_revision(child.path, expected=child.id)
            self.assertEqual(reopened.parent, first.id)
            expected = np.stack([np.arange(128)[::-1], np.arange(128)]) * .002
            np.testing.assert_array_equal(reopened.render(fresh=True, store=root / "store").audio(),
                                          expected.astype("f4"))
            if _library_path().is_file():
                before = work.snapshot(verify=True)
                with ep.NativeSession(work.path, actor="listener") as n:
                    with self.assertRaisesRegex(ValueError, "mirror.*whole.py"):
                        n.prepare()
                    self.assertEqual(n.snapshot()["score"], reopened.score)
                self.assertEqual(work.snapshot(verify=True), before)
                self.assertTrue(reopened.verify())


@unittest.skipUnless(_library_path().is_file(), "build Rust endpin-session to exercise native controls")
class Native(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        project = ep.new_song(frames=96000)
        score = project["metadata"]["arrangement"]["score"]
        score["tracks"] = dict(one={"gain": 1}, two={"gain": 1})
        score["takes"]["dry"] = "dry.wav"
        audio.write(self.root / "dry.wav", np.full(32000, .25), 48000)
        score["clips"]["lead/a"] = dict(track="one", take="dry", span=[0, 32000])
        score["tempo"] = [[0, 120], ["1/3", 95]]
        score["regions"]["A"] = [{"beat": "1/7"}, {"beat": "2/3"}]
        base = ep.save_revision(ep.arrange(project, score), self.root / "start.json")
        self.work = ep.create_workspace(base, self.root / "song #1.sqlite")
        self.initial = self.work.snapshot()

    def session(self, actor="editor"):
        return ep.NativeSession(self.work.path, actor=actor)

    def test_direct_graph_dependency_and_atomic_validation(self):
        project = self.initial["project"]
        project["nodes"]["monitor"] = dict(op="mix", inputs={"audio": "score/clip/lead/a"})
        project["output"] = "monitor"
        ws = ep.create_workspace(ep.save_revision(project, self.root / "monitor.json"),
                                 self.root / "monitor.sqlite")
        with ep.NativeSession(ws.path, actor="editor") as s:
            with self.assertRaisesRegex(ValueError, "downstream output"):
                s.prepare()
            with self.assertRaisesRegex(ValueError, "routed directly"):
                edit(s, "remove", gain(.1), dict(path=["clips", "lead/a"]))
            self.assertEqual(s.snapshot()["score"], self.initial["score"])
            with self.assertRaisesRegex(ValueError, "fades"):
                edit(s, "invalid", gain(.2), dict(path=["clips", "lead/a", "fade_out"], value=1))
            self.assertEqual(s.status()["pending"], 0)
            self.assertEqual(s.snapshot()["score"], self.initial["score"])
            self.assertEqual(s.timing()["active_blocks"], 0)

    def test_history_branch_and_input_recovery(self):
        with self.session() as s:
            edit(s, "first", gain(.75))
            wait(s, "saved")
            first = s.status()["token"]
        undo = self.work.undo(expected=first, actor="agent")
        self.work.edit([gain(.3)], expected=undo["token"], actor="agent")
        self.assertEqual(self.work.historical(first, verify=True)["score"]["tracks"]["one"]["gain"],
                         .75)
        original = self.root / "dry.wav"
        data = original.read_bytes()
        original.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "input changed"):
            self.work.snapshot(verify=True)
        with self.assertRaises(FileExistsError):
            ep.recover_input(self.work.path, original.name, original)
        copy = ep.recover_input(self.work.path, original.name, self.root / "copy.wav")
        self.assertEqual(copy.read_bytes(), data)

    def test_patch_source_and_serial_insert_order(self):
        score = self.initial["score"]
        score["instruments"]["bias"] = dict(
            op="patch", graph=dict(nodes={"x": dict(op="control", value=.125)}, outputs=["x", "x"]))
        score["effects"]["pad"] = dict(op="mix", params={"audio": .5})
        score["effects"]["add"] = dict(
            op="patch", graph=dict(nodes={"x": dict(op="input", channel=0),
                                         "one": dict(op="control", value=.125),
                                         "sum": dict(op="add", a="x", b="one")},
                                   outputs=["sum", "x"]))
        score["tracks"]["two"].update(instruments=["bias"], effects=["pad", "add"])
        view = self.work.edit(score, expected=self.initial["token"], actor="agent")
        child = self.work.publish(self.root / "inserts.json", expected=view["token"])
        reference = child.render(fresh=True, store=self.root / "store").audio(stop=128)
        with self.session() as s:
            s.prepare()
            s.command("play", epoch=0)
            np.testing.assert_array_equal(s.pull(128), reference)

    def test_visits_cancel_resize_and_fresh_render(self):
        with self.session() as s:
            s.prepare()
            self.assertEqual(s.object("regions", "A")["span"],
                             list(ep.span(self.initial["project"], self.initial["score"], "A")))
            moved = s.retime("A", [123, 14567])
            self.assertIn("beat", moved[0])
            s.command("play", visits=[[0, 128], "A", [0, 128]], repeat=True, visit=2, frame=124,
                      epoch=0)
            self.assertTrue(s.status()["starting"])
            np.testing.assert_array_equal(s.pull(8), np.full((2, 8), .25))
            self.assertEqual((s.status()["visit"], s.status()["iteration"], s.status()["frame"]),
                             (0, 1, 4))
            cut = dict(path=["clips", "lead/a", "span"], value=moved)
            edit(s, "cut", cut, action="audition")
            self.assertFalse(s.pull(8).any())
            s.command("cancel", version=s.status()["version"])
            self.assertTrue(s.pull(8).all())
            self.assertEqual(s.snapshot()["score"], self.initial["score"])
            edit(s, "move", cut, dict(path=["clips", "lead/a", "offset"], value=31300))
            wait(s, "saved")
            s.command("play", epoch=0)
            actual = s.pull(2048)
            child = self.work.publish(self.root / "new.json", expected=s.status()["token"])
            np.testing.assert_array_equal(actual, child.render(fresh=True, store=self.root / "store")
                                          .audio(stop=2048))
            self.assertEqual(s.snapshot()["score"], child.score)
            self.assertEqual(s.status()["applied"], s.status()["version"])

    def test_stalled_writer_pending_undo_and_stop(self):
        with self.session() as s, closing(sqlite3.connect(self.work.path)) as db:
            s.prepare()
            s.command("play", epoch=0)
            self.assertTrue(s.pull(128).all())
            db.execute("BEGIN IMMEDIATE")
            start = time.monotonic()
            first = edit(s, "a", gain(.5))
            second = edit(s, "b", gain(.25))
            self.assertEqual(s.pull(128)[0, -1], .0625)
            undo = s.command("undo", version=second["version"])
            self.assertEqual(s.pull(128)[0, -1], .125)
            self.assertEqual(s.status()["pending"], 3)
            self.assertEqual(s.status()["token"], self.initial["token"])
            s.stop()
            self.assertFalse(s.pull(128).any())
            with self.assertRaisesRegex(ValueError, "stale transport"):
                s.command("play", epoch=0)
            elapsed = time.monotonic() - start
            self.assertLess(elapsed, .5)
            time.sleep(2 - elapsed)
            db.commit()
            self.assertEqual(len(wait(s, "saved", 3)), 3)
            self.assertEqual(self.work.receipt(undo["operation"])["target"], second["operation"])
            self.assertEqual(self.work.receipt(first["operation"])["token"].split(".")[-1], "1")
            self.assertFalse(s.pull(128).any())
        with self.session() as s:
            self.assertEqual(s.object("tracks", "one")["value"]["gain"], .5)
            s.command("redo", version=s.status()["version"])
            wait(s, "saved")
            self.assertEqual(self.work.snapshot()["score"]["tracks"]["one"]["gain"], .25)

    def test_independent_channels_survive_clip_and_mixer_changes(self):
        self.work.edit([dict(path=["tracks", "one", "pan"], value=-1),
                        dict(path=["tracks", "two", "pan"], value=1),
                        dict(path=["clips", "other"],
                             value=dict(track="two", take="dry", span=[0, 32000]))],
                       actor="agent", expected=self.initial["token"])
        with self.session() as s:
            s.prepare()
            s.command("play", epoch=0)
            np.testing.assert_array_equal(s.pull(128), np.full((2, 128), .25))
            move = dict(path=["clips", "lead/a", "span"], value=[1000, 2000])
            edit(s, "move", move, action="audition")
            np.testing.assert_array_equal(s.pull(128), np.array([[0.] * 128, [.25] * 128]))
            edit(s, "move", move)
            edit(s, "solo", dict(path=["tracks", "one", "solo"], value=True))
            self.assertFalse(s.pull(128)[:, 64:].any())
            s.command("undo", version=s.status()["version"])
            np.testing.assert_array_equal(s.pull(128)[1, 64:], np.full(64, .25))
            edit(s, "erase", dict(path=["clips", "lead/a"]))
            self.assertIsNone(s.object("clips", "lead/a"))
            wait(s, "saved", 4)
            self.assertEqual(self.work.snapshot()["score"], s.snapshot()["score"])

    def test_two_editors_disjoint_agent_overlap_missing_reply(self):
        with self.session("a") as a, self.session("b") as b:
            key = a.operation_id("group")
            edit(a, "group", gain(.4), dict(path=["tracks", "one", "pan"], value=.2))
            # Do not receive A's reply.
            wait(b, "external")
            edit(b, "other", gain(.6, "two"))
            wait(b, "saved")
        self.assertIsNotNone(self.work.receipt(key))
        with self.session("a") as a:
            with self.assertRaisesRegex(ValueError, "already submitted"):
                edit(a, "group", gain(.3))
            with self.assertRaisesRegex(ValueError, "target changed"):
                a.command("undo", version=a.status()["version"], target="not-the-group")
            a.command("undo", version=a.status()["version"], target=key, gesture="reverse")
            wait(a, "saved")
            with self.assertRaisesRegex(ValueError, "already submitted"):
                a.command("redo", version=a.status()["version"], gesture="reverse")
            tracks = self.work.snapshot()["score"]["tracks"]
            self.assertEqual(tracks, dict(one={"gain": 1}, two={"gain": .6}))
            self.work.edit([gain(.7, "two")], expected=a.status()["token"], actor="agent")
            wait(a, "external")
            a.command("redo", version=a.status()["version"])
            wait(a, "saved")
            self.work.edit([gain(.9)], expected=a.status()["token"], actor="agent")
            wait(a, "external")
            with self.assertRaisesRegex(ValueError, "conflict"):
                a.command("undo", version=a.status()["version"])
        with self.session("a") as a:
            with self.assertRaisesRegex(ValueError, "conflict"):
                a.command("undo", version=a.status()["version"])
        self.assertEqual(self.work.snapshot()["score"]["tracks"]["one"]["gain"], .9)

    def test_overlapping_redo_stays_blocked_after_peer_reversal(self):
        with self.session() as s:
            first = edit(s, "mine", gain(.4))
            self.assertTrue(s.status()["can_undo"])
            s.command("undo", version=first["version"], target=first["operation"])
            self.assertTrue(s.status()["can_redo"])
            wait(s, "saved", 2)
            head = self.work.edit([gain(.3)], actor="agent", expected=s.status()["token"])
            self.work.undo(actor="agent", expected=head["token"])
            wait(s, "external")
            self.assertFalse(s.status()["can_redo"])
        with self.session() as s:
            self.assertFalse(s.status()["can_redo"])
            with self.assertRaisesRegex(ValueError, "conflict"):
                s.command("redo", version=s.status()["version"])

    def test_external_edits_while_adjusting_and_structural_reset(self):
        with self.session() as s:
            s.prepare()
            s.command("play", epoch=0)
            self.work.edit([gain(.8)], expected=s.status()["token"], actor="agent")
            deadline = time.monotonic() + 3
            while time.monotonic() < deadline:
                edit(s, "held", gain(.3, "two"), action="audition")
                s.pull(128)
                if s.poll():
                    break
            self.assertEqual(s.object("tracks", "one")["value"]["gain"], .8)
            self.assertEqual(s.object("tracks", "two")["value"]["gain"], 1)
            self.work.edit([dict(path=["tempo"], value=[[0, 80]])],
                           expected=s.status()["token"], actor="agent")
            wait(s, "reset")
            self.assertFalse(s.status()["playing"])
            self.assertEqual(s.snapshot()["score"], self.work.snapshot()["score"])
            self.assertEqual(s.object("regions", "A")["span"],
                             list(ep.span(self.initial["project"], s.snapshot()["score"], "A")))

    def test_transaction_failure_rolls_back_dependents(self):
        with self.session() as s, closing(sqlite3.connect(self.work.path)) as db:
            db.execute("CREATE TRIGGER fail BEFORE INSERT ON changes "
                       "BEGIN SELECT RAISE(ABORT,'interrupted'); END")
            first = edit(s, "bad", gain(.1))
            s.command("undo", version=first["version"])
            events = wait(s, "reset")
            self.assertIn("interrupted", events[0]["error"])
            self.assertIsNone(self.work.receipt(first["operation"]))
            self.assertEqual(self.work.snapshot(), self.initial)
            self.assertEqual(s.snapshot()["score"], self.initial["score"])
            db.execute("DROP TRIGGER fail")
            edit(s, "new", gain(.2))
            wait(s, "saved")

    def test_intervening_writer_beats_pending_release(self):
        with self.session() as s:
            self.work.edit([gain(.8)], expected=s.status()["token"], actor="agent")
            first = edit(s, "bad", gain(.1))
            s.command("undo", version=first["version"])
            events = wait(s, "error")
            self.assertEqual(len(events[0]["drafts"]), 2)
            self.assertIsNone(self.work.receipt(first["operation"]))
            self.assertEqual(self.work.snapshot()["score"]["tracks"]["one"]["gain"], .8)
