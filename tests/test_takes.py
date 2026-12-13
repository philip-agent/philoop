"""Translate musical choices into visits and clips without device access."""

import json
import tempfile
import time
import unittest
from pathlib import Path

import numpy as np

import airlathe as al
from airlathe import audio
import endpin as ep


class TakeTests(unittest.TestCase):
    def test_recover_a_phrase_after_seek_monitor_swap_and_early_stop(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            rate = 48000
            signal = np.sin(np.arange(4 * rate) * .03).astype("f4") * .1
            audio.write(root / "source.wav", signal, rate)
            audio.write(root / "bed.wav", signal[:rate], rate)
            nodes = dict(v=dict(op="input", channel=0), b=dict(op="backing", channel=0))
            phrase = [0, 9600]
            visits = [phrase] * 18
            live = ep.rehearse(root / "source.wav", root / "dry.wav", backing=root / "bed.wav",
                                monitor_file=root / "heard.wav", graph=dict(nodes=nodes, outputs=["v"]),
                                output_channels=1, route=visits, paced=True, wait=False)
            try:
                seek = live.seek(0, frame=14400)
                swap = live.replace(dict(nodes=nodes, outputs=["b"]), frame=21000, fade=128)
                while live.status()["played_frames"] < 27000:
                    time.sleep(.01)
            finally:
                report = live.stop(timeout=8)

            self.assertTrue(report["stopped"])
            self.assertFalse(report["complete"])
            self.assertEqual(report["graph"]["replacements"], 1)
            rows = ep.passes(report, "dry", phrase)
            self.assertEqual(rows[1]["reasons"], ["partial"])
            self.assertIsNone(rows[1]["clip"])
            chosen = rows[2]
            self.assertEqual(chosen["clip"]["offset"], report["graph"]["seeks"][0]["frame"])
            np.testing.assert_array_equal(audio.read(root / "dry.wav")[1][0], signal[:report["frames"]])

            replay = al.performance_project(report, source="dry.wav", backing="bed.wav")
            replay["attachments"] = {"report": "dry.wav.json", "heard": "heard.wav"}
            replay["metadata"] = {"visits": visits, "requested": [seek, swap], "observed": rows}
            rev = ep.save_revision(replay, root / "performance.json",
                                   decision={"keep": chosen["id"]})
            destination = root / "export"
            ep.export_session([rev], destination)
            recovered, = ep.open_session(destination)
            wet = recovered.render(store=root / "store", fresh=True)
            np.testing.assert_array_equal(wet.audio(), audio.read(destination / "heard.wav")[1])

    def test_distinct_clocks_and_discontinuous_visits(self):
        report = dict(mode="record", frames=800, played_frames=600, backing_frames=500,
                      route=[[40, 160], [40, 160]], gaps=[],
                      graph={"seeks": [{"frame": 100, "position": 70},
                                       {"frame": 100, "position": 118},
                                       {"frame": 301, "position": 0}]})
        self.assertEqual(list(al.backing_slices(report)), [
            [0, 100, 40], [100, 102, 158], [102, 222, 40],
            [301, 421, 40], [421, 541, 40]])
        clip = ep.punch(report, "v", [41, 160], visit=1, alignment={"offset": 22, "speed": 1.002})
        self.assertEqual(clip, dict(take="v", span=[41, 160], offset=325, speed=1.002))
        for kwargs in (dict(visit=3), dict(visit=-1), dict(alignment={"offset": -500}),
                       dict(alignment={"speed": 0})):
            with self.assertRaises(ValueError):
                ep.punch(report, "v", [41, 160], **kwargs)
        report["gaps"] = [[444, 455]]
        with self.assertRaisesRegex(ValueError, "missing"):
            ep.punch(report, "v", [41, 160], visit=1, alignment={"offset": 22, "speed": 1.002})

    def test_rehearsal_keeps_a_partial_pass_and_does_not_invent_unplayed_visits(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = np.arange(192, dtype="f4") / 192
            audio.write(root / "input.wav", source, 8000)
            audio.write(root / "backing.wav", np.zeros(100, dtype="f4"), 8000)
            report = ep.rehearse(root / "input.wav", root / "dry.wav", backing=root / "backing.wav",
                                 monitor_file=root / "heard.wav", route=[[10, 90]] * 4)
            rows = ep.passes(report, "v", [14, 88])
            np.testing.assert_array_equal(audio.read(root / "dry.wav")[1][0], source)

        self.assertEqual(json.loads(json.dumps(rows)), rows)
        self.assertEqual([r["slice"] for r in rows], list(al.backing_slices(report)))
        self.assertEqual([r["capture"] for r in rows], [[4, 78], [84, 158], [164, 192]])
        self.assertEqual(len({r["id"] for r in rows}), 3)
        self.assertEqual(rows[0]["id"], "044ec3358595c251fa93c705591e7cedc0544d3654ccdbabf745db727f04c26e")
        for i in (0, 1):
            self.assertEqual(rows[i]["clip"], ep.punch(report, "v", [14, 88], visit=i))
        tail = rows[2]
        self.assertEqual(tail["take"], "v")
        self.assertEqual(tail["requested"], [14, 88])
        self.assertEqual(tail["backing"], [14, 42])
        self.assertEqual(tail["reasons"], ["partial"])
        self.assertIsNone(tail["clip"])
        shorter = ep.passes(report, "v", tail["backing"])[2]
        self.assertEqual(shorter["id"], tail["id"])
        self.assertEqual(shorter["clip"]["offset"], 164)
        self.assertFalse(ep.passes(report, "v", [90, 100]))

    def test_seek_gaps_and_clock_corrections_preserve_observed_slices(self):
        report = dict(mode="record", frames=40, played_frames=25, backing_frames=100,
                      route=[[10, 20]] * 3, graph={"seeks": [dict(frame=5, position=0)]},
                      gaps=[[21, 22]], monitor_gaps=[[4, 7]], stopped=True, complete=False)
        # Starting the query later skips the interrupted pass. The remaining
        # IDs survive the new list positions, alignment and gap decisions.
        initial = ep.passes(report, "v", [10, 20])
        fit = dict(offset=5.5, speed=1.001)
        rows = ep.passes(report, "v", [15, 20], alignment=fit)
        self.assertEqual([r["id"] for r in rows], [r["id"] for r in initial[1:]])
        self.assertNotEqual(rows[0]["id"], ep.passes(report, "other", [15, 20])[0]["id"])
        self.assertEqual(initial[1]["monitor_gaps"], [[5, 7]])
        self.assertEqual(initial[1]["clip"]["offset"], 5)
        self.assertEqual(rows[0]["output"], [10, 15])
        self.assertEqual(rows[0]["capture"], [16, 22])
        self.assertEqual(rows[0]["gaps"], [[21, 22]])  # last interpolation neighbour
        self.assertEqual(rows[0]["reasons"], ["capture_gap"])
        self.assertIsNone(rows[0]["clip"])
        with self.assertRaisesRegex(ValueError, "missing"):
            ep.punch(report, "v", [15, 20], alignment=fit)
        self.assertEqual(rows[1]["clip"], ep.punch(report, "v", [15, 20], visit=1, alignment=fit))
        self.assertEqual(rows[1]["reasons"], [])

    def test_gap_can_touch_multiple_visits_but_not_their_exclusive_stop(self):
        report = dict(mode="record", frames=30, played_frames=30, backing_frames=10,
                      route=[[0, 10]] * 3, gaps=[[9, 20]], monitor_gaps=[[10, 11]])
        rows = ep.passes(report, "v", [0, 10])
        self.assertEqual([r["gaps"] for r in rows], [[[9, 10]], [[10, 20]], []])
        self.assertEqual([r["monitor_gaps"] for r in rows], [[], [[10, 11]], []])
        self.assertEqual(report["gaps"], [[9, 20]])

    def test_unavailable_recording_and_capture_edges(self):
        report = dict(mode="record", frames=10, played_frames=10, backing_frames=10, gaps=[])
        for offset, reason in [(-1, "before_capture"), (1, "truncated")]:
            row, = ep.passes(report, "v", [0, 10], alignment={"offset": offset})
            self.assertIsNone(row["clip"])
            self.assertEqual(row["reasons"], [reason])
        report.update(frames=None, gaps=None)
        row, = ep.passes(report, "v", [0, 10])
        self.assertIsNone(row["clip"])
        self.assertEqual(row["reasons"], ["unknown_length", "unknown_gaps"])
        self.assertIsNone(row["gaps"])
        self.assertIsNone(row["monitor_gaps"])
        with self.assertRaises(ValueError):
            ep.passes(report, "v", [0, 10], alignment={"speed": float("nan")})

    def test_resolve_named_and_inline_visits(self):
        p = dict(version=1, frames=24000, rate=48000, output="a", metadata=None,
                 nodes={"a": dict(op="sample", files={"audio": "a.wav"})})
        self.assertEqual(ep.route(p, [[0, 10]]), [[0, 10]])
        p.pop("metadata")
        score = {"regions": {"phrase": [100, {"beat": 1}]}}
        arranged = ep.arrange(p, score)
        self.assertEqual(ep.route(arranged, ["phrase", [0, 5], "phrase"]),
                         [[100, 24000], [0, 5], [100, 24000]])
        self.assertEqual(ep.route(p, ["phrase"], score=score), [[100, 24000]])
        for visits in ([], ["missing"], [[0, 24001]], ["phrase"] * 65537):
            with self.assertRaises(ValueError):
                ep.route(arranged, visits)
