"""File-only checks for musical time, comping, and replay after checkout."""

import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import numpy as np

import airlathe as al
from airlathe import audio
from endpin import arrange, beat_frame, span


class ArrangementTests(unittest.TestCase):
    def setUp(self):
        self.project = dict(version=1, frames=16, rate=8000, metadata={"title": "Test"},
                            output="bed", nodes={"bed": dict(op="sample", files={"audio": "bed.wav"})})
        self.score = dict(takes={"a": "a.wav", "b": "b.wav", "c": "c.wav"},
                          regions={"phrase": [2, 9]}, backing_gain=.5, clips={
                              "first": dict(take="a", span="phrase", fade_out=3, offset=1),
                              "last": dict(take="b", span=[6, 14], fade_in=3, gain=.5),
                              "hit": dict(take="a", span=[13, 14], offset=7, gain=-1),
                          })

    def test_tempo_changes_round_only_the_final_position(self):
        self.assertEqual(beat_frame(44100, "1/3"), 7350)
        self.assertEqual(beat_frame(1, 1), 1)
        self.assertEqual(beat_frame(48000, "9/4", [[0, 120], [1, 60], [2, 90]]), 80000)
        # Three half-frame segments total 1.5 frames, rounding to two.
        self.assertEqual(beat_frame(1, "7/4", [[0, 120], [1, 60], ["3/2", 30]]), 2)
        score = {"tempo": [[0, 60], [0.001, 120]],
                 "regions": {"line": [{"beat": "1/2000"}, {"beat": "3/1000"}]}}
        self.assertEqual(span(self.project, score, "line"), (4, 16))
        self.assertEqual(span(self.project, score, [1, {"beat": .001}]), (1, 8))

    def test_overlaps_cutoffs_and_reselection_after_checkout(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            store = root / "store"
            audio.write(root / "bed.wav", np.full((2, 16), .25), 8000)
            audio.write(root / "a.wav", np.arange(16) / 16, 8000)
            audio.write(root / "b.wav", np.ones(16), 8000)
            audio.write(root / "c.wav", -np.ones(16), 8000)
            p = arrange(self.project, self.score)
            run = al.render(p, root=root, store=store)
            expected = np.full((2, 16), .125)
            expected[:, 2:9] += np.array([1, 2, 3, 4, 5, 3, 0]) / 16
            expected[:, 6:14] += [.0, .25, .5, .5, .5, .5, .5, .5]
            expected[:, 13] -= 7 / 16
            np.testing.assert_array_equal(run.audio(), expected)
            np.testing.assert_array_equal(al.preview(p, root=root, store=store, start=6, stop=15).audio(),
                                          expected[:, 6:15])
            self.assertNotIn("score/take/c", run.manifest["nodes"])
            saved = run.checkout(root / "branch")
            branch = al.load(saved)
            self.assertEqual(branch["metadata"]["title"], "Test")
            self.assertEqual(arrange(branch, self.score), branch)
            score = deepcopy(branch["metadata"]["arrangement"]["score"])
            score["clips"]["last"]["take"] = "c"
            revised = arrange(branch, score)
            self.assertEqual(branch, p)
            again = al.render(revised, root=saved.parent, store=store, base=run)
            expected[:, 6:14] -= [.0, .5, 1, 1, 1, 1, 1, 1]
            np.testing.assert_array_equal(again.audio(), expected)
            fresh = al.render(again.project, store=store, fresh=True)
            np.testing.assert_array_equal(fresh.audio(), again.audio())

    def test_generated_nodes_are_protected_and_downstream_edits_survive(self):
        p = arrange(self.project, self.score)
        p["nodes"]["master"] = dict(op="mix", inputs={"dry": p["output"]})
        p["output"] = "master"
        self.score["clips"].clear()
        self.assertIn("hit", p["metadata"]["arrangement"]["score"]["clips"])
        revision = arrange(p, self.score)
        self.assertEqual(al.validate(revision), ["bed", "score/mix", "master"])
        self.assertNotIn("score/clip/hit", revision["nodes"])
        p["nodes"]["score/clip/hit"]["params"]["speed"] = -1
        with self.assertRaisesRegex(ValueError, "edited"):
            arrange(p, self.score)
        with self.assertRaises(ValueError):
            arrange(dict(self.project, metadata={"arrangement": None}), self.score)
        with self.assertRaises(ValueError):
            arrange(dict(self.project, metadata="note"), self.score)

    def test_invalid_times_fades_and_inputs(self):
        for tempo in ([], None, [[1, 60]], [[0, -1]], [[0, True]], [[0, 60], [0, 70]],
                      [[0, 90], ["1/0", 60]], [[0, 60], [1, float("inf")]]):
            with self.subTest(tempo=tempo), self.assertRaises(ValueError):
                arrange(self.project, dict(self.score, tempo=tempo))
        for region in ("missing", [-1, 3], [0, 17], [8, 8], [2, False], [1.0, 3],
                       [0, {"beat": "1/100000"}], [0, {"beat": -1}]):
            with self.subTest(region=region), self.assertRaises(ValueError):
                span(self.project, self.score, region)
        for field in (dict(take="none"), dict(offset=-1), dict(fade_in=1), dict(fade_out=True),
                      dict(fade_out=5, fade_in=3), dict(gain="bad"), dict(start=0)):
            with self.subTest(field=field), self.assertRaises(ValueError):
                score = deepcopy(self.score)
                score["clips"]["first"].update(field)
                arrange(self.project, score)
        with self.assertRaises(ValueError):
            arrange(self.project, dict(self.score, takes={"unused": "../hidden.wav"}, clips={}))
