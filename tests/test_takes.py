"""Translate musical choices into visits and clips without device access."""

import unittest

import airlathe as al
import endpin as ep


class TakeTests(unittest.TestCase):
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
