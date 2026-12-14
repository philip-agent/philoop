"""Real workspaces, real native sink, no audio device."""
from contextlib import closing
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import sqlite3
import struct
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
class Varispeed(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def reference(self, project, name):
        base = ep.save_revision(ep.arrange(project, project["metadata"]["arrangement"]["score"]),
                                self.root / (name + ".json"))
        expected = np.array(base.render(fresh=True, store=self.root / "store").audio())
        return base, expected

    def test_bass_breakdown_legacy_play_seek_and_loop(self):
        audio.write(self.root / "x.wav", np.arange(1, 9) / 16, 48000)
        project = ep.new_song(frames=16)
        score = project["metadata"]["arrangement"]["score"]
        score["takes"]["x"] = "x.wav"
        score["clips"]["Bass Breakdown"] = dict(take="x", span=[2, 14], offset=2,
                                                 speed=.5, fade_in=3, fade_out=3)
        base, expected = self.reference(project, "base")
        self.assertEqual(expected[0, 11], .46875)
        work = ep.create_workspace(base, self.root / "legacy.sqlite", schema=1)
        before = work.path.read_bytes()
        with ep.NativeSession(work.path, actor="listener") as s:
            s.prepare(block=7)
            s.command("play", epoch=0, repeat=True)
            np.testing.assert_array_equal(s.pull(16), expected)
            s.command("seek", epoch=0, frame=7)
            np.testing.assert_array_equal(s.pull(19), np.tile(expected, 2)[:, 7:26])
        self.assertEqual(work.path.read_bytes(), before)
        self.assertEqual(work.snapshot(verify=True)["score"], score)

    def test_signed_speed_boundaries_and_reverse_entry(self):
        # A reverse clip may start in silence beyond the file and enter it
        # later. Even a speed that overflows on the next frame starts at offset.
        speeds = [-1, 0, -1e-307, .75, 2.5, 1e308, -1e308]
        project = ep.new_song(frames=16 * len(speeds))
        score = project["metadata"]["arrangement"]["score"]
        audio.write(self.root / "x.wav", np.arange(1, 9) / 16, 96000)
        score["takes"]["x"] = "x.wav"
        for i, speed in enumerate(speeds):
            score["clips"][str(i)] = dict(take="x", span=[16 * i, 16 * (i + 1)],
                                          speed=speed, offset=9 if i == 0 else 2)
        base, expected = self.reference(project, "base")
        np.testing.assert_array_equal(expected[0, :6], [0, .5, .375, .25, .125, 0])
        work = ep.create_workspace(base, self.root / "song.sqlite")
        with ep.NativeSession(work.path, actor="listener") as s:
            s.prepare()
            s.command("play", epoch=0)
            np.testing.assert_array_equal(s.pull(project["frames"]), expected)

    def test_streamed_rate_edit_cancel_history_and_unaffected_track(self):
        project = ep.new_song(frames=8201)
        score = project["metadata"]["arrangement"]["score"]
        # Exceed the resident threshold and cross several source page boundaries.
        audio.write(self.root / "long.wav", (np.arange(300000) % 127) / 128, 44100)
        audio.write(self.root / "taps.wav", (np.arange(8201) % 13 == 0) * .25, 48000)
        score["takes"].update(long="long.wav", taps="taps.wav")
        score["tracks"].update(left=dict(pan=-1), right=dict(pan=1))
        score["clips"]["taps"] = dict(track="right", take="taps", span=[0, 8201])
        clip = dict(track="left", take="long", span=[5, 8200], offset=16385, gain=.5,
                    speed=1.00000001, fade_in=3, fade_out=5)
        score["clips"]["sample"] = clip
        base, forward = self.reference(project, "base")
        work = ep.create_workspace(base, self.root / "song.sqlite", schema=2)
        clip["speed"] = -1.5
        _, reverse = self.reference(project, "reverse")
        np.testing.assert_array_equal(forward[1], reverse[1])
        change = dict(path=["clips", "sample", "speed"], value=-1.5)
        with ep.NativeSession(work.path, actor="editor") as s:
            s.prepare()
            s.command("play", epoch=0, repeat=True)
            np.testing.assert_array_equal(s.pull(321), forward[:, :321])
            edit(s, "test", change, action="audition")
            np.testing.assert_array_equal(s.pull(4000), reverse[:, 321:4321])
            s.command("cancel", version=s.status()["version"])
            np.testing.assert_array_equal(s.pull(3880), forward[:, 4321:])
            edit(s, "hold", dict(change, value=0), action="audition")
            np.testing.assert_array_equal(s.pull(50)[0, 7:], (16385 % 127) / 256)
            s.command("cancel", version=s.status()["version"])
            edit(s, "reverse", change)
            wait(s, "saved")
            s.command("seek", epoch=0, frame=8190)
            np.testing.assert_array_equal(s.pull(25), np.tile(reverse, 2)[:, 8190:8215])
        with ep.NativeSession(work.path, actor="editor") as s:
            s.prepare()
            s.command("play", epoch=0, repeat=True)
            np.testing.assert_array_equal(s.pull(8201), reverse)
            for op, expected in [("undo", forward), ("redo", reverse)]:
                s.command(op, version=s.status()["version"])
                wait(s, "saved")
                np.testing.assert_array_equal(s.pull(8201), expected)

    def test_backing_instrument_and_unit_speed_clip_share_mixed_rate_media(self):
        audio.write(self.root / "x.wav", np.arange(1, 9) / 16, 24000)
        project = ep.new_song(frames=23)
        sample = dict(op="sample", files=dict(audio="x.wav"))
        project["nodes"]["silence"] = dict(sample, params=dict(start=2, offset=7, speed=-2))
        score = project["metadata"]["arrangement"]["score"]
        score["instruments"]["half"] = dict(sample, params=dict(start=3, offset=1, speed=.5))
        score["tracks"]["lead"] = dict(instruments=["half"])
        score["takes"]["x"] = "x.wav"
        score["clips"]["normal"] = dict(take="x", span=[5, 23])
        base, expected = self.reference(project, "base")
        work = ep.create_workspace(base, self.root / "song.sqlite")
        with ep.NativeSession(work.path, actor="listener") as s:
            s.prepare()
            s.command("play", epoch=0)
            np.testing.assert_array_equal(s.pull(23), expected)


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
        s = ep.NativeSession(self.work.path, actor=actor)
        if s.status()["upgrade_required"]:
            s.authorize_upgrade(s.preflight())
        return s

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

    def test_implicit_backing_first_adjustment_and_reopen(self):
        score = self.initial["score"]
        del score["clips"]["lead/a"]["track"]
        initial = self.work.edit(score, expected=self.initial["token"], actor="agent")
        self.assertNotIn("backing", initial["score"]["tracks"])
        level = gain(.5, "backing")
        with self.session() as s:
            s.prepare()
            s.command("play", epoch=0)
            self.assertEqual(s.pull(128)[0, -1], .25)
            edit(s, "move", level, action="audition")
            self.assertEqual(s.pull(128)[0, -1], .125)
            s.command("cancel", version=s.status()["version"])
            self.assertIsNone(s.object("tracks", "backing"))
            key = edit(s, "first", level)["operation"]
            wait(s, "saved")
            expected = ep.apply_edits(score, [level])
            self.assertEqual(self.work.snapshot()["score"], expected)
            self.assertEqual(self.work.historical(s.status()["token"])["score"], expected)
            self.assertEqual(ep.apply_edits(score, self.work.receipt(key)["edits"]), expected)
        with self.session() as s:
            s.command("undo", version=1, target=key)
            wait(s, "saved")
            self.assertIsNone(s.object("tracks", "backing"))
            self.assertEqual(self.work.snapshot()["score"], score)
            s.command("redo", version=s.status()["version"], target=key)
            wait(s, "saved")
            self.assertEqual(self.work.snapshot()["score"], expected)
        state = self.work.undo(actor="author", expected=self.work.current_token())
        self.assertEqual(self.work.edit([level], expected=state["token"], actor="author")["score"],
                         expected)

    def test_mixed_rate_standalone_reference(self):
        extra = self.root / "other-rate.wav"
        audio.write(extra, np.full(128, .5), 24000)
        with self.session() as s:
            s.prepare_audition()
            s.audition_wav(extra, epoch=0)
            # The last source frame lands at project frame 254. Position
            # 127.5 is beyond the last sample and must not extend it.
            np.testing.assert_array_equal(s.pull(255), np.full((2, 255), .5))
            self.assertFalse(s.pull(1).any())
            s.audition_wav(self.root / "dry.wav", epoch=0)
            np.testing.assert_array_equal(s.pull(128), np.full((2, 128), .25))

    def test_unreachable_media_and_failed_edit(self):
        # Removing the last hit keeps the library entry and archived bytes.
        extra = self.root / "unsupported.wav"
        extra.write_bytes(b"not a WAV")
        score = self.initial["score"]
        score["takes"]["alt"] = extra.name
        score["clips"]["alt"] = dict(take="alt", span=[0, 256])
        self.work.edit(score, expected=self.initial["token"], actor="agent")
        with self.session() as s:
            with self.assertRaisesRegex(ValueError, "unsupported.wav") as error:
                s.prepare()
            self.assertEqual(str(error.exception).count("clips alt"), 1)
            s.prepare_audition()
            with self.assertRaises(ValueError):
                s.audition_wav(extra, epoch=0)
            edit(s, "remove", dict(path=["clips", "alt"]))
            wait(s, "saved")
            s.prepare()
            s.command("play", epoch=0)
            with self.assertRaisesRegex(ValueError, "unsupported.wav") as error:
                edit(s, "try", dict(path=["clips", "alt"], value=score["clips"]["alt"]))
            self.assertEqual(str(error.exception).count("clips alt"), 1)
            np.testing.assert_array_equal(s.pull(128), np.full((2, 128), .25))
        with self.session() as s:
            s.prepare()
            self.assertEqual(s.snapshot()["score"]["takes"]["alt"], extra.name)
        self.assertEqual(ep.recover_input(self.work.path, extra.name, self.root / "alt.wav").read_bytes(),
                         extra.read_bytes())

    def test_double_wav_live_render_and_erase_preserves_library(self):
        wav = self.root / "double.wav"
        samples = struct.pack("<d", .125) * 12000
        wav.write_bytes(struct.pack("<4sI8sIHHIIHH4sI", b"RIFF", 36 + len(samples), b"WAVEfmt ",
                                    16, 3, 1, 48000, 48000 * 8, 8, 64, b"data", len(samples)) + samples)
        state = self.work.edit([dict(path=["takes", "double"], value=wav.name),
                                dict(path=["clips", "double"], value=dict(take="double", span=[0, 12000]))],
                               expected=self.initial["token"], actor="agent")
        child = self.work.publish(self.root / "double.json", expected=state["token"])
        fresh = child.render(fresh=True, store=self.root / "store")
        reference = np.array(fresh.audio(stop=12288))
        np.testing.assert_array_equal(reference[:, :12000], np.full((2, 12000), .375))
        with self.session() as s:
            s.prepare()
            s.command("play", epoch=0)
            np.testing.assert_array_equal(s.pull(12288), reference)
            edit(s, "erase", dict(path=["clips", "double"]))
            wait(s, "saved")
        with self.session() as s:
            s.prepare()
            s.command("play", epoch=0)
            np.testing.assert_array_equal(s.pull(128), np.full((2, 128), .25))
            s.audition_wav(wav, epoch=0)
            np.testing.assert_array_equal(s.pull(128), np.full((2, 128), .125))
        self.assertEqual(self.work.historical(state["token"], verify=True)["score"], state["score"])
        self.assertEqual(self.work.snapshot(verify=True)["score"]["takes"]["double"], wav.name)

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

    def test_first_backing_field_and_peer_solo_are_disjoint_in_both_orders(self):
        solo = dict(path=["tracks", "one", "solo"], value=True)
        for field, value in (("name", "Guide"), ("gain", .6)):
            backing = dict(path=["tracks", "backing", field], value=value)
            for solo_first in (False, True):
                with self.subTest(field=field, solo_first=solo_first):
                    path = self.root / f"disjoint-{field}-{solo_first}.sqlite"
                    w = ep.create_workspace(self.root / "start.json", path, schema=2)
                    first, second = (solo, backing) if solo_first else (backing, solo)
                    with ep.NativeSession(path, actor="A") as a, ep.NativeSession(path, actor="B") as b:
                        target = edit(a, "mine", first)["operation"]
                        wait(a, "saved")
                        wait(b, "external")
                        edit(b, "other", second)
                        wait(b, "saved")
                        wait(a, "external")
                        self.assertTrue(a.status()["can_undo"])
                    with ep.NativeSession(path, actor="A") as a:
                        self.assertTrue(a.status()["can_undo"])
                        a.command("undo", target=target, version=1)
                        wait(a, "saved")
                        self.assertEqual(w.snapshot()["score"], ep.apply_edits(self.initial["score"], [second]))
                    with ep.NativeSession(path, actor="A") as a:
                        self.assertTrue(a.status()["can_redo"])
                        a.command("redo", target=target, version=1)
                        wait(a, "saved")
                        child = w.publish(path.with_suffix(".json"), expected=w.current_token())
                        reference = child.render(fresh=True, store=self.root / "store").audio(stop=128)
                        a.prepare()
                        a.command("play", epoch=0)
                        np.testing.assert_array_equal(a.pull(128), reference)

    def test_solo_dependencies_use_effective_changes_of_each_group(self):
        solo = dict(path=["tracks", "one", "solo"], value=True)
        flag = dict(path=["tracks", "backing", "solo"], value=True)
        with self.session("A") as a:
            target = edit(a, "solo", solo)["operation"]
            wait(a, "saved")
            with self.session("B") as b:
                # Creating the parent, enabling solo and disabling it in the
                # same group has no net effect on other solo decisions.
                edit(b, "neutral", gain(.8, "backing"), flag, dict(flag, value=False))
                wait(b, "saved")
                wait(a, "external")
                self.assertTrue(a.status()["can_undo"])
                # Two separate transactions still conflict if delivered in one poll.
                edit(b, "on", flag)
                edit(b, "off", dict(path=["tracks", "backing"], value={"name": "Guide"}))
                wait(b, "saved", 2)
                wait(a, "external")
                self.assertFalse(a.status()["can_undo"])
        with self.session("A") as a:
            with self.assertRaisesRegex(ValueError, "conflict"):
                a.command("undo", target=target, version=1)

    def test_whole_backing_removal_of_initial_solo_still_conflicts(self):
        score = self.initial["score"]
        score["tracks"]["backing"] = {"solo": True}
        revision = ep.open_revision(self.root / "start.json").branch(self.root / "solo.json", score=score)
        self.work = ep.create_workspace(revision, self.root / "solo.sqlite", schema=2)
        with self.session("A") as a:
            edit(a, "solo", dict(path=["tracks", "one", "solo"], value=True))
            wait(a, "saved")
            self.work.edit([dict(path=["tracks", "backing"])], expected=self.work.current_token(),
                           actor="agent")
            wait(a, "external")
            self.assertFalse(a.status()["can_undo"])
        with self.session("A") as a:
            self.assertFalse(a.status()["can_undo"])

    def test_real_backing_solo_fences_redo_in_both_orders(self):
        one = dict(path=["tracks", "one", "solo"], value=True)
        backing = dict(path=["tracks", "backing", "solo"], value=True)
        for first, second in ((one, backing), (backing, one)):
            with self.subTest(first=first):
                path = self.root / (first["path"][1] + "-redo.sqlite")
                w = ep.create_workspace(self.root / "start.json", path, schema=2)
                with ep.NativeSession(path, actor="A") as a:
                    target = edit(a, "solo", first)["operation"]
                    a.command("undo", target=target, version=a.status()["version"])
                    wait(a, "saved", 2)
                    self.assertTrue(a.status()["can_redo"])
                    w.edit([second], expected=w.current_token(), actor="agent")
                    wait(a, "external")
                    self.assertFalse(a.status()["can_redo"])
                with ep.NativeSession(path, actor="A") as a:
                    with self.assertRaisesRegex(ValueError, "conflict"):
                        a.command("redo", target=target, version=1)
                self.assertEqual(w.snapshot()["score"], ep.apply_edits(self.initial["score"], [second]))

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
            self.assertTrue(s.status()["upgrade_required"])
            s.authorize_upgrade(s.preflight())
            edit(s, "new", gain(.2))
            wait(s, "saved")

    def test_failed_incremental_replay_refreshes_the_verified_score_and_history(self):
        with self.session() as s:
            target = edit(s, "mine", gain(.6, "two"))["operation"]
            wait(s, "saved")
            before = self.work.snapshot(verify=True)
            s.prepare()
            edit(s, "held", gain(.9), action="audition")
            # Use the public leaf form of an implicit backing edit instead of
            # the usual parent row in the change log. Python can replay both,
            # but the native delta requires an existing parent. The earlier
            # field in this group must not leak out under the previous token.
            edits = [gain(.3), gain(.8, "backing")]
            with closing(sqlite3.connect(self.work.path)) as db:
                db.execute(f"""CREATE TRIGGER alternate AFTER INSERT ON changes
                    WHEN NEW.actor='agent' BEGIN
                    UPDATE changes SET edits='{json.dumps(edits)}' WHERE sequence=NEW.sequence;
                    END""")
            current = self.work.edit(edits, expected=before["token"], actor="agent")
            history = self.work.historical(current["token"], verify=True)
            self.assertEqual(current["score"], history["score"])
            events = wait(s, "reset")
            self.assertEqual([e["kind"] for e in events], ["error", "reset"])
            self.assertEqual(events[0]["token"], before["token"])
            self.assertIn("missing parent", events[0]["error"])
            self.assertEqual(events[1]["token"], current["token"])
            self.assertEqual(s.snapshot()["score"], history["score"])
            self.assertFalse(s.status()["blocked"])
            self.assertEqual(s.status()["undo_target"], target)
            s.command("undo", version=s.status()["version"], target=target)
            wait(s, "saved")
            self.assertEqual(s.snapshot()["score"], ep.apply_edits(self.initial["score"], edits))
            self.assertEqual(s.snapshot()["score"], self.work.snapshot(verify=True)["score"])

    def test_intervening_writer_beats_pending_release(self):
        with self.session() as s:
            self.work.edit([gain(.8)], expected=s.status()["token"], actor="agent")
            first = edit(s, "bad", gain(.1))
            s.command("undo", version=first["version"])
            events = wait(s, "error")
            self.assertEqual(len(events[0]["drafts"]), 2)
            self.assertIsNone(self.work.receipt(first["operation"]))
            self.assertEqual(self.work.snapshot()["score"]["tracks"]["one"]["gain"], .8)
