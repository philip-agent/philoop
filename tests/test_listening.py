"""Sample-aligned comparisons of bounded mixes and stems."""

import json
import tempfile
import unittest
from pathlib import Path

import numpy as np

import airlathe as al
from airlathe import audio
import endpin as ep
from endpin.listening import compare_phrases


def preview(samples, *, start=2, rate=8000, retain="targets"):
    signal = np.atleast_2d(np.asarray(samples, dtype="f4"))
    manifest = dict(targets=["mix"], retain=retain, rate=rate, start=start,
                    stop=start + signal.shape[1])
    return al.Preview(manifest, {"mix": signal} if retain == "targets" else {})


class ListeningTests(unittest.TestCase):
    def test_compare_just_the_phrase_and_a_requested_stem(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            audio.write(root / "voice.wav", np.arange(16) / 16, 8000)
            audio.write(root / "bed.wav", np.full(16, .125), 8000)
            p = dict(version=1, rate=8000, frames=16, output="bed",
                     nodes={"bed": dict(op="sample", files={"audio": "bed.wav"})})
            stem = "score/clip/line"
            clips = {}
            for name, gain in [("first", 1), ("quieter", .5)]:
                score = dict(takes={"v": "voice.wav"}, clips={
                    "line": dict(take="v", span=[4, 12], gain=gain)})
                song = ep.arrange(p, score)
                clips[name] = ep.preview(song, root=root, store=root / "store", start=6,
                                         stop=10, targets=[song["output"], stem])
            mixes = compare_phrases(clips)
            report = mixes["report"]
            self.assertEqual((report["start"], report["stop"], report["rate"]), (6, 10, 8000))
            self.assertEqual(report["reference"], "first")
            self.assertEqual(report["versions"]["first"]["target"], "score/mix")
            self.assertEqual(report["versions"]["first"]["wall_seconds"],
                             clips["first"].manifest["wall_seconds"])
            fresh = ep.render(song, root=root, store=root / "store", fresh=True)
            np.testing.assert_array_equal(mixes["audio"]["quieter"], fresh.audio(start=6, stop=10))

            stems = compare_phrases(clips, target=stem, match=True)
            rows = stems["report"]["versions"]
            self.assertEqual(rows["first"]["gain"], .5)
            self.assertEqual(rows["quieter"]["gain"], 1.)
            self.assertFalse(rows["quieter"]["difference"]["equal"])
            self.assertEqual(rows["quieter"]["difference"]["peak_error"], 5 / 32)
            for signal in stems["audio"].values():
                np.testing.assert_array_equal(signal, [np.arange(2, 6) / 32])
            np.testing.assert_array_equal(clips["first"].audio(stem), [np.arange(2, 6) / 16])

    def test_peak_limit_channel_balance_and_silence(self):
        clips = dict(hit=preview([[2, 0], [1, 0]]), held=preview([[1, 1], [-1, -1]]),
                     rest=preview(np.zeros((2, 2))))
        result = compare_phrases(clips)
        for name, clip in clips.items():
            np.testing.assert_array_equal(result["audio"][name], clip.audio() * .5)
        matched = compare_phrases(clips, match=True)
        json.dumps(matched["report"], allow_nan=False)
        self.assertEqual(matched["report"]["versions"]["hit"]["levels"]["over"], 1)
        np.testing.assert_array_equal(matched["audio"]["hit"], [[1, 0], [.5, 0]])
        for name in ("hit", "held"):
            signal = matched["audio"][name]
            self.assertEqual(signal.dtype, np.float32)
            self.assertFalse(np.shares_memory(signal, clips[name].audio()))
            self.assertAlmostEqual(audio.analyze(signal, 8000)["rms"], np.sqrt(1.25 / 4))
        np.testing.assert_array_equal(matched["audio"]["rest"], clips["rest"].audio())
        silent = compare_phrases(dict(a=clips["rest"], b=clips["rest"]), match=True)
        self.assertTrue(silent["report"]["versions"]["b"]["difference"]["equal"])
        np.testing.assert_array_equal(silent["audio"]["a"], clips["rest"].audio())

    def test_reject_missing_audio_and_incompatible_previews(self):
        clip = preview([0, .25])
        for other in (None, preview([0, .25], start=3), preview([0, .25], rate=48000),
                      preview([0]), preview([[0, .25], [0, .25]]), preview([0, np.nan]),
                      preview([0, .25], retain="metrics")):
            with self.subTest(other=other), self.assertRaises(ValueError):
                compare_phrases(dict(a=clip, b=other))
        for clips in ({}, {"one": clip}, {"": clip, "two": clip}, [clip, clip]):
            with self.subTest(clips=clips), self.assertRaises(ValueError):
                compare_phrases(clips)
        for options in (dict(target="missing"), dict(target=""), dict(match="false")):
            with self.subTest(options=options), self.assertRaises(ValueError):
                compare_phrases(dict(a=clip, b=clip), **options)
