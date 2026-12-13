"""Compare bounded score mixing with the unmodified compiled graph."""

import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import airlathe as al
import numpy as np
from airlathe import audio

import endpin as ep
from endpin.windows import prepare_audio, preview_window


class WindowTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = self.root = Path(tmp.name)
        self.opts = dict(root=root, store=root / "store")
        self.song = ep.new_song(frames=512)
        self.score = dict(takes={"m": "mono.wav", "s": "stereo.wav"},
                          clips={"m": dict(take="m", span=[10, 307], fade_in=97)})
        rng = np.random.default_rng(45)
        for name, channels in [("mono", 1), ("stereo", 2)]:
            audio.write(root / f"{name}.wav", rng.normal(0, .08, (channels, 512)), 48000)

    def check_window(self, project):
        before = deepcopy(project)
        bounded, full = preview_window(project, 36, 411, allow_full=False, **self.opts)
        self.assertEqual(project, before)
        self.assertEqual(full, ())
        fresh = al.render(project, fresh=True, **self.opts)
        np.testing.assert_array_equal(bounded, fresh.audio(start=36, stop=411))

    def test_pairwise_stereo_sum_and_pre_fader_effects(self):
        tracks = {"backing": dict(gain=.83, effects=["trim"]), "empty": {}}
        for i in range(5):
            name = f"voice{i}"
            tracks[name] = dict(pan=(i - 2) / 3, gain=.67, mute=i == 2)
            self.score["clips"][name] = dict(take="s" if i % 2 else "m", track=name,
                                              span=[i * 9, 512], offset=i, speed=.94)
        score = dict(self.score, tracks=tracks, effects={"trim": dict(op="mix", params={"audio": .71})})
        self.check_window(ep.arrange(self.song, score))

    def test_silent_and_legacy_scores_and_unrelated_output_name(self):
        self.check_window(self.song)
        self.check_window(ep.arrange(self.song, self.score))
        raw = dict(version=1, frames=512, rate=48000, output="score/mix",
                   nodes={"score/mix": dict(op="sample", files={"audio": "mono.wav"})})
        self.check_window(raw)

    def test_wide_sources_cannot_be_truncated_at_the_stereo_stem(self):
        audio.write(self.root / "mono.wav", np.zeros((3, 512), dtype="f4"), 48000)
        project = ep.arrange(self.song, dict(self.score, tracks={}))
        with self.assertRaisesRegex(ValueError, "mono or stereo"):
            preview_window(project, 10, 307, **self.opts)

    def test_pinned_audition_and_temporary_or_committed_faders_need_no_worker(self):
        score = dict(self.score, tracks={"backing": {}, "keys": dict(mute=True)})
        score["clips"]["keys"] = dict(take="s", track="keys", span=[0, 512])
        project = ep.arrange(self.song, score)
        run = ep.render(project, **self.opts)
        audition = run.audition()
        with patch("airlathe.preview", side_effect=AssertionError("spawned a worker")):
            audio = prepare_audio(project, 48, 200, audition=audition, **self.opts)
        np.testing.assert_array_equal(audio.samples, run.audio(start=48, stop=200))
        controls = deepcopy(audio.controls)
        controls["keys"].update(mute=False, gain=.71, solo=True, pan=.3)
        edit = ep.arrange(self.song, dict(score, tracks=controls))
        with patch("airlathe.preview", side_effect=AssertionError("rendered a fader change")), \
                patch("airlathe.validate", side_effect=AssertionError("recompiled a fader change")):
            temporary = audio.mix(controls, 61, 121)
            saved = prepare_audio(edit, 48, 200, reuse=audio, **self.opts)
        fresh = ep.render(edit, fresh=True, **self.opts)
        np.testing.assert_array_equal(temporary, fresh.audio(start=61, stop=121))
        np.testing.assert_array_equal(saved.mix(None, 61, 121), temporary)
        self.assertTrue(audio.controls["keys"]["mute"])
        self.assertFalse(saved.controls["keys"]["mute"])
        with self.assertRaises(ValueError):
            saved.mix({"backing": controls["backing"]}, 61, 121)

    def test_only_stems_affected_in_this_interval_need_preparation(self):
        score = dict(self.score, tracks={"keys": {}})
        score["clips"]["keys"] = dict(take="s", track="keys", span=[307, 481])
        original = ep.arrange(self.song, score)
        opening = prepare_audio(original, 37, 125, **self.opts)
        ending = prepare_audio(original, 330, 450, **self.opts)
        score["clips"]["keys"]["span"] = [177, 307]
        edited = ep.arrange(self.song, score)
        with patch("airlathe.preview", wraps=al.preview) as preview:
            unchanged = prepare_audio(edited, 37, 125, reuse=opening, **self.opts)
            preview.assert_not_called()
            changed = prepare_audio(edited, 330, 450, reuse=ending, **self.opts)
            preview.assert_called_once()
            self.assertEqual(preview.call_args.kwargs["targets"], ["score/source/keys"])
        fresh = ep.render(edited, fresh=True, **self.opts)
        np.testing.assert_array_equal(unchanged.samples, fresh.audio(start=37, stop=125))
        np.testing.assert_array_equal(changed.samples, fresh.audio(start=330, stop=450))
        self.assertFalse(np.array_equal(changed.samples, ending.samples))

    def test_volatile_sources_are_recomputed_even_for_fader_edits(self):
        score = dict(self.score, tracks={"voice": dict(instruments=["sampler"])},
                     instruments={"sampler": dict(op="sample", files={"audio": "mono.wav"},
                                                  cache=False)})
        first = prepare_audio(ep.arrange(self.song, score), 41, 237, **self.opts)
        score["tracks"]["voice"]["gain"] = .25
        project = ep.arrange(self.song, score)
        with patch("airlathe.preview", wraps=al.preview) as preview:
            lowered = prepare_audio(project, 41, 237, reuse=first, **self.opts)
            preview.assert_called_once()
            self.assertEqual(preview.call_args.kwargs["targets"], ["score/source/voice"])
        np.testing.assert_array_equal(lowered.samples, first.mix(lowered.controls, 41, 237))

    def test_new_full_processor_expands_all_stems_and_never_uses_pinned_dsp(self):
        score = dict(self.score, tracks={"keys": {}}, instruments={"s": dict(
            op="sample", files={"audio": "stereo.wav"})})
        score["tracks"]["keys"]["instruments"] = ["s"]
        original = ep.arrange(self.song, score)
        opts = dict(self.opts, fallback_span=(10, 490))
        first = prepare_audio(original, 120, 192, **opts)
        graph = dict(nodes={"right": dict(op="input", channel=1)}, outputs=["right"])
        score["tracks"]["keys"]["effects"] = ["extract"]
        score["effects"] = {"extract": dict(op="patch", graph=graph)}
        edited = ep.arrange(self.song, score)
        audition = ep.render(original, **self.opts).audition()
        with patch("airlathe.preview", wraps=al.preview) as preview:
            changed = prepare_audio(edited, 120, 192, audition=audition, reuse=first, **opts)
            preview.assert_called_once()
            self.assertEqual(preview.call_args.kwargs["targets"], ["score/effect/extract"])
        self.assertEqual((changed.start, changed.stop), (10, 490))
        self.assertIn("score/effect/extract", changed.fallbacks)
        fresh = ep.render(edited, fresh=True, **self.opts)
        np.testing.assert_array_equal(changed.samples, fresh.audio(start=10, stop=490))
        score["tracks"]["keys"]["gain"] = .5
        lowered = ep.arrange(self.song, score)
        with patch("airlathe.preview", side_effect=AssertionError("ran the full processor twice")):
            saved = prepare_audio(lowered, 120, 192, reuse=changed, **opts)
        np.testing.assert_array_equal(saved.samples, changed.mix(saved.controls, 10, 490))
        score["clips"]["m"]["gain"] = .4
        quieter = ep.arrange(self.song, score)
        with patch("airlathe.preview", wraps=al.preview) as preview:
            other = prepare_audio(quieter, 120, 192, reuse=saved, **opts)
            preview.assert_called_once()
            self.assertEqual(preview.call_args.kwargs["targets"], ["score/source/backing"])
        self.assertEqual(other.fallbacks, saved.fallbacks)
        fresh = ep.render(quieter, fresh=True, **self.opts)
        np.testing.assert_array_equal(other.samples, fresh.audio(start=10, stop=490))

    def test_width_sensitive_insert_uses_one_explicit_fallback(self):
        graph = dict(nodes={"right": dict(op="input", channel=1)}, outputs=["right"])
        score = dict(self.score, tracks={"backing": dict(effects=["extract"])},
                     effects={"extract": dict(op="patch", graph=graph)})
        project = ep.arrange(self.song, score)
        with patch("airlathe.preview", wraps=al.preview) as preview:
            with self.assertRaisesRegex(ValueError, "score/effect/extract"):
                preview_window(project, 45, 72, allow_full=False, **self.opts)
            preview.assert_not_called()
            actual, full = preview_window(project, 45, 72, fallback_span=(10, 307), **self.opts)
            preview.assert_called_once()
        self.assertIn("score/effect/extract", full)
        self.assertTrue(actual.any())
        expected = al.render(project, fresh=True, retain="targets", **self.opts)
        np.testing.assert_array_equal(actual, expected.audio(start=10, stop=307))
        cached, full = preview_window(project, 45, 72, base=expected, allow_full=False, **self.opts)
        self.assertFalse(full)
        np.testing.assert_array_equal(cached, expected.audio(start=45, stop=72))
        pinned = prepare_audio(project, 45, 72, base=expected, allow_full=False, **self.opts)
        self.assertIsNone(pinned.controls)
        np.testing.assert_array_equal(pinned.samples, cached)

    def test_custom_master_and_replaced_silence_are_audible(self):
        project = ep.arrange(self.song, dict(self.score, tracks={}))
        nodes = project["nodes"]
        nodes["silence"]["graph"]["nodes"]["zero"]["value"] = .125
        nodes["master"] = dict(op="mix", inputs={"mix": "score/mix"}, params={"mix": .4})
        for output in ("score/mix", "master"):
            project["output"] = output
            actual, full = preview_window(project, 64, 401, **self.opts)
            self.assertIn("silence", full)
            expected = al.render(project, fresh=True, **self.opts)
            np.testing.assert_array_equal(actual, expected.audio(start=64, stop=401))
        custom = prepare_audio(project, 64, 401, **self.opts)
        self.assertIsNone(custom.controls)
        project["metadata"]["title"] = "Renamed"
        with patch("airlathe.preview", side_effect=AssertionError("rendered a title change")):
            saved = prepare_audio(project, 64, 401, reuse=custom, **self.opts)
        np.testing.assert_array_equal(saved.samples, actual)
