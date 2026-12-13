"""Hear fader decisions on a running graph, then check them against fresh renders."""

import tempfile
import time
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import Mock, patch

import numpy as np
from airlathe import audio

import endpin as ep
from endpin.live import prepare_mix


class LiveMixTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.opts = dict(root=self.root, store=self.root / "runs")
        self.wav = self.root / "bank.wav"
        self.rate = 24000
        self.frames = 30000
        rng = np.random.default_rng(24)
        for name, width in [("bed", 1), ("keys", 2), ("vocal", 1)]:
            audio.write(self.root / f"{name}.wav",
                        rng.normal(0, .08, (width, self.frames)), self.rate)
        self.base = dict(version=1, rate=self.rate, frames=self.frames, output="bed",
                         nodes={"bed": dict(op="sample", files={"audio": "bed.wav"})})
        self.score = dict(tracks={"keys": {"gain": .6}, "vocal": {"pan": -.25}},
                          takes={"v": "vocal.wav", "k": "keys.wav"},
                          clips={"a": dict(take="v", track="vocal", span=[0, self.frames]),
                                 "b": dict(take="k", track="keys", span=[0, self.frames])})
        self.song = ep.arrange(self.base, self.score)

    def test_pack_only_the_phrase_and_rehearse_repeated_project_visits(self):
        start, stop = 4375, 23125  # Cross a packing block away from the project origin.
        score = dict(self.score, regions={"phrase": [start, stop], "line": [8125, stop]})
        song = ep.arrange(self.base, score)
        with patch("airlathe.render", side_effect=AssertionError("whole song render")):
            bank = prepare_mix(song, self.wav, region="phrase", allow_full=False, **self.opts)
        self.assertEqual((bank.start, bank.stop), (start, stop))
        self.assertEqual(bank.full_fallbacks, ())
        self.assertGreater(bank.prepare_seconds, 0)
        self.assertEqual(self.wav.stat().st_size, 56 + (stop - start) * 3 * 8)
        self.assertEqual(bank.route(song, ["phrase"]), [[0, stop - start]])
        visits = bank.route(song, ["line", [8125, stop]])
        self.assertEqual(visits, [[3750, 18750]] * 2)
        for visit in [[start - 1, stop], [start, stop + 1]]:
            with self.assertRaisesRegex(ValueError, "outside"):
                bank.route(song, [visit])

        heard = self.root / "heard.wav"
        ep.rehearse(self.root / "bed.wav", self.root / "dry.wav", backing=bank.path,
                    monitor_file=heard, graph=bank.graph, route=visits)
        fresh = ep.render(song, fresh=True, **self.opts).audio()
        np.testing.assert_array_equal(audio.read(heard)[1], np.tile(fresh[:, 8125:stop], (1, 2)))
        edited = deepcopy(score)
        edited["tracks"]["keys"]["gain"] = .4
        transport = Mock()
        bank.sync(transport, ep.arrange(song, edited))
        transport.replace.assert_called_once()

    def test_block_or_report_a_full_processor_on_a_short_excerpt(self):
        bed = dict(op="patch", graph=dict(nodes={"x": dict(op="control", value=.4)}, outputs=["x"]))
        song = ep.arrange(dict(self.base, nodes={"bed": bed}), self.score)
        with self.assertRaisesRegex(ValueError, "bed"):
            prepare_mix(song, self.wav, region=[100, 200], allow_full=False, **self.opts)
        self.assertFalse(self.wav.exists())
        bank = prepare_mix(song, self.wav, region=[100, 200], allow_full=True, **self.opts)
        self.assertIn("bed", bank.full_fallbacks)
        np.testing.assert_array_equal(audio.read(bank.path)[1][:2], np.full((2, 100), .4, dtype="f4"))

    def test_restore_a_conflicted_drag_without_stopping_or_rendering(self):
        revision = ep.save_revision(self.song, self.root / "first.json")
        workspace = ep.create_workspace(revision, self.root / "session.db")
        performer, agent = workspace, ep.Workspace(workspace.path)
        view = performer.snapshot(verify=True)
        bank = prepare_mix(view["project"], self.wav, **self.opts)
        self.assertEqual(bank.path, self.wav)
        self.assertEqual((bank.start, bank.stop), (0, self.frames))
        self.assertEqual(bank.route(self.song, [[5, 11]]), [[5, 11]])
        self.assertEqual(audio.read(bank.path)[1].shape, (6, self.frames))
        graph = bank.graph
        graph["nodes"].clear()
        self.assertTrue(bank.graph["nodes"])
        edit = deepcopy(self.score)
        edit["tracks"]["keys"].update(solo=True, pan=.63, gain=.7)
        edit["tracks"]["vocal"].update(mute=True, solo=True)
        changed = ep.arrange(self.song, edit)
        pending = deepcopy(self.score)
        pending["tracks"]["keys"]["gain"] = .3
        controls = bank.controls
        controls["keys"]["gain"] = .3
        initial = ep.render(self.song, fresh=True, **self.opts).audio()
        tentative = ep.render(ep.arrange(self.song, pending), fresh=True, **self.opts).audio()
        final = ep.render(changed, fresh=True, **self.opts).audio()
        self.assertFalse(np.array_equal(initial, final))

        heard = self.root / "heard.wav"
        live = ep.rehearse(self.root / "bed.wav", self.root / "dry.wav",
                           backing=bank.path, monitor_file=heard, graph=bank.graph,
                           output_channels=2, paced=True, wait=False)
        try:
            with patch("airlathe.render", side_effect=AssertionError("render during playback")):
                queued = bank.adjust(live, controls, frame=6000, fade=128)
                self.assertTrue(queued["queued"])
                agent.edit(edit, expected=view["token"], actor="agent")
                with self.assertRaises(ep.Conflict):
                    performer.edit(pending, expected=view["token"], actor="performer")
                accepted = performer.snapshot(verify=True)
                # A single replacement can be pending. Wait for its actual
                # application and the end of the fade before restoring.
                deadline = time.monotonic() + 8
                while live.running() and time.monotonic() < deadline:
                    status = live.status()
                    applied = status["last_applied_frame"]
                    if applied is not None and status["played_frames"] >= applied + 128:
                        break
                    time.sleep(.01)
                else:
                    self.fail("transport stopped advancing before the tentative edit applied")
                restore = bank.sync(live, accepted["project"], frame=16000, fade=128)
                self.assertTrue(restore["queued"])
            report = live.wait(timeout=10)
        finally:
            if live.running():
                live.stop(timeout=8)
        drag, restored = report["graph"]["patch"]["edits"]
        for replacement in (drag, restored):
            self.assertEqual(replacement["op"], "replace")
            self.assertEqual(replacement["fade"], 128)
        a, b = drag["frame"], restored["frame"]
        self.assertGreater(a, 0)
        self.assertGreater(b, a + 128)
        self.assertLess(b + 128, self.frames)
        actual = audio.read(heard)[1]
        np.testing.assert_array_equal(actual[:, :a], initial[:, :a])
        np.testing.assert_array_equal(actual[:, a+128:b], tentative[:, a+128:b])
        np.testing.assert_array_equal(actual[:, b+128:], final[:, b+128:])

    def test_audition_tentative_controls_without_recompiling(self):
        bank = prepare_mix(self.song, self.wav, **self.opts)
        controls = bank.controls
        self.assertEqual(controls["backing"], dict(gain=1, pan=0, mute=False, solo=False))
        self.assertEqual(controls["keys"]["gain"], .6)
        self.assertEqual(controls["vocal"]["pan"], -.25)
        controls["keys"].update(gain=.5, pan=-1, solo=True)
        controls["backing"]["mute"] = True
        self.assertFalse(bank.controls["backing"]["mute"])
        self.assertEqual(bank.controls["keys"]["gain"], .6)
        before = bank.graph
        expected = Mock()
        score = dict(self.score, tracks=controls)
        bank.sync(expected, ep.arrange(self.song, score), frame=500, fade=0)
        live = Mock()
        with patch("airlathe.validate", side_effect=AssertionError("compilation during drag")), \
                patch("airlathe.render", side_effect=AssertionError("render during drag")):
            ack = bank.adjust(live, controls, frame=500, fade=0)
        self.assertIs(ack, live.replace.return_value)
        self.assertEqual(live.replace.call_args, expected.replace.call_args)
        self.assertEqual(bank.graph, before)
        live.reset_mock()
        for invalid in [
            {}, dict(controls, extra={}), dict(controls, keys={}),
            dict(controls, keys=dict(controls["keys"], solo=1)),
            dict(controls, keys=dict(controls["keys"], pan=1.01)),
            dict(controls, keys=dict(controls["keys"], effects=[])),
        ]:
            with self.assertRaises(ValueError):
                bank.adjust(live, invalid)
        live.replace.assert_not_called()

    def test_reject_structural_changes_before_queueing(self):
        bank = prepare_mix(self.song, self.wav, **self.opts)
        transport = Mock()
        renamed = deepcopy(self.song)
        renamed["metadata"]["title"] = "new title"
        self.assertIs(bank.sync(transport, renamed), transport.replace.return_value)
        transport.replace.assert_called_once_with(bank.graph, frame=None, fade=128)
        transport.reset_mock()
        moved = deepcopy(self.score)
        moved["clips"]["a"]["span"][0] = 10
        changed = deepcopy(self.song)
        changed["nodes"]["bed"]["files"]["audio"] = "vocal.wav"
        for project in [ep.arrange(self.song, moved), changed,
                        ep.arrange(self.song, dict(self.score, backing_gain=.2)),
                        ep.arrange(self.song, dict(self.score, tracks=dict(self.score["tracks"], extra={})))]:
            with self.assertRaisesRegex(ValueError, "prepare"):
                bank.sync(transport, project)
        routed = deepcopy(self.song)
        routed["nodes"]["master"] = dict(op="mix", inputs=dict(song="score/mix"))
        routed["output"] = "master"
        with self.assertRaisesRegex(ValueError, "score/mix"):
            bank.sync(transport, routed)
        crossfeed = deepcopy(self.song)
        crossfeed["nodes"]["bed"] = dict(op="mix", inputs=dict(vocal="score/track/vocal"))
        with self.assertRaisesRegex(ValueError, "pre-fader"):
            bank.sync(transport, crossfeed)
        stale = deepcopy(self.song)
        stale["metadata"]["arrangement"]["score"]["tracks"]["keys"]["gain"] = 0
        with self.assertRaisesRegex(ValueError, "recompile"):
            bank.sync(transport, stale)
        transport.replace.assert_not_called()

    def test_protect_files_and_reject_incompatible_projects(self):
        for invalid in [dict(region="missing"), dict(region=[0, 0]), dict(allow_full=1)]:
            with self.assertRaises(ValueError):
                prepare_mix(self.song, self.wav, **invalid, **self.opts)
        with self.assertRaisesRegex(ValueError, "tracks"):
            prepare_mix(ep.arrange(self.base, {}), self.wav, **self.opts)
        with self.assertRaisesRegex(ValueError, "score/mix"):
            prepare_mix(dict(self.song, output="bed"), self.wav, **self.opts)
        revision = ep.save_revision(self.song, self.root / "first.json")
        with self.assertRaisesRegex(ValueError, "revision.project"):
            prepare_mix(ep.load(revision.path), self.wav, **self.opts)
        self.assertFalse(self.wav.exists())
        self.wav.write_bytes(b"preserve")
        with self.assertRaises(FileExistsError):
            prepare_mix(self.song, self.wav, **self.opts)
        self.assertEqual(self.wav.read_bytes(), b"preserve")
