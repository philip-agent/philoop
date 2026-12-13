"""File-only replay of the track mixer with stable processor and stem identities."""

import hashlib
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import numpy as np

import airlathe as al
from airlathe import audio
import endpin as ep
from endpin.mixer import levels


class MixerTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.store = self.root / "store"
        self.base = dict(version=1, frames=128, rate=8000, output="bed",
                         nodes={"bed": dict(op="sample", files={"audio": "bed.wav"})})
        self.score = dict(backing_gain=.5, takes={"a": "voice.wav"},
                          clips={"v": dict(take="a", span=[8, 88], gain=.75, fade_in=3)})
        audio.write(self.root / "bed.wav", np.full(128, .25), 8000)
        audio.write(self.root / "voice.wav", np.full(128, .5), 8000)

    def test_existing_v1_score_keeps_digest_width_and_replay(self):
        draft = ep.arrange(self.base, self.score)
        self.assertEqual(draft["metadata"]["arrangement"]["digest"],
                         "f91a11db043089496bcff3e417d3cabe0ae58018256dfdf3cf5df157bef4d575")
        old = al.render(draft, root=self.root, store=self.store)
        self.assertEqual(old.audio().shape, (1, 128))
        score = dict(self.score, tracks={})
        new = ep.arrange(draft, score)
        self.assertEqual(ep.arrange(new, self.score), draft)
        replay = al.render(new, root=self.root, store=self.store)
        np.testing.assert_array_equal(replay.audio(), np.repeat(old.audio(), 2, axis=0))
        # The backing gain applies only to the original bed.
        self.assertEqual(replay.audio()[0, 16], .5)

    def test_mono_stereo_gain_balance_and_independent_stems(self):
        synth = np.stack([np.full(128, .5), np.full(128, -.25)])
        audio.write(self.root / "keys.wav", synth, 8000)
        self.score["clips"]["v"]["track"] = "lead"
        score = dict(self.score, tracks={"keys": dict(instruments=["piano"], pan=.5),
                                         "lead": dict(gain=.5, pan=-1), "empty": {}},
                     instruments={"piano": dict(op="sample", files={"audio": "keys.wav"})})
        before = deepcopy(score)
        first = ep.save_revision(ep.arrange(self.base, score), self.root / "first.json")
        self.assertEqual(before, score)
        self.assertEqual(list(levels(score)), ["backing", "empty", "keys", "lead"])
        run = al.render(first.path, store=self.store, fresh=True)
        self.assertEqual(run.audio().shape, (2, 128))
        np.testing.assert_array_equal(run.audio("score/stem/keys"), synth)
        np.testing.assert_array_equal(run.audio("score/stem/lead")[:, 16], [.375, .375])
        np.testing.assert_array_equal(run.audio("score/track/lead")[:, 16], [.1875, 0])
        np.testing.assert_array_equal(run.audio("score/track/empty"), np.zeros((2, 128)))
        np.testing.assert_array_equal(run.audio()[:, 16], [.5625, -.125])
        for name in ("score/mix", "score/stem/lead", "score/track/keys"):
            clip = first.preview([5, 41], store=self.store, targets=[name], fresh=True)
            np.testing.assert_array_equal(clip.audio(name), run.audio(name, start=5, stop=41))
        score["tracks"]["lead"].update(name="Vox", solo=True)
        score["tracks"]["keys"].update(solo=True, mute=True)
        child = first.branch(self.root / "solo.json", score=score)
        self.assertEqual(first.diff(child)["nodes"],
                         ["score/track/backing", "score/track/empty", "score/track/keys"])
        self.assertEqual(first.diff(child)["clips"], [])
        alt = child.render(store=self.store, base=run)
        np.testing.assert_array_equal(alt.audio(), run.audio("score/track/lead"))
        np.testing.assert_array_equal(alt.audio("score/stem/keys"), synth)

    def test_serial_inserts_and_unassigned_processors_survive_handoff(self):
        (self.root / "add.py").write_text("def process(c): return c.inputs['audio'] + .25\n")
        (self.root / "idle.py").write_text("raise AssertionError('unassigned instrument')\n")
        (self.root / "idlefx.py").write_text("raise AssertionError('unassigned effect')\n")
        graph = dict(nodes={"x": dict(op="input", channel=0),
                            "double": dict(op="add", a="x", b="x")}, outputs=["double"])
        score = dict(tracks={"backing": dict(effects=["add", "trim", "boost"])},
                     instruments={"idle": dict(op="python", source="idle.py")},
                     effects={"add": dict(op="python", source="add.py"),
                              "trim": dict(op="mix", params={"audio": .5}),
                              "boost": dict(op="patch", graph=graph),
                              "extra": dict(op="python", source="idlefx.py")})
        first = ep.save_revision(ep.arrange(self.base, score), self.root / "one.json")
        edit = first.score
        edit["tracks"]["backing"]["effects"] = ["trim", "add", "boost"]
        second = first.branch(self.root / "two.json", score=edit)
        dest = self.root / "away"
        ep.export_session([first, second], dest)
        for name in ("idle.py", "idlefx.py"):
            self.assertEqual((self.root / name).read_bytes(), (dest / name).read_bytes())
        for rev, value in zip(ep.open_session(dest), (.5, .75)):
            run = al.render(rev.path, store=self.store, fresh=True)
            np.testing.assert_array_equal(run.audio(), np.full((2, 128), value))
            self.assertNotIn("score/effect/extra", run.manifest["nodes"])
            self.assertNotIn("score/instrument/idle", run.manifest["nodes"])
            self.assertEqual(ep.arrange(rev.project, rev.score), rev.project)

    def test_plugin_effect_requires_explicit_binary_pin(self):
        path = self.root / "test.clap"
        path.write_bytes(b"synthetic binary, never loaded")
        plugin = dict(op="plugin", path=str(path))
        score = dict(tracks={"backing": dict(effects=["fx"])}, effects={"fx": plugin})
        with self.assertRaisesRegex(ValueError, "binary_sha256"):
            ep.arrange(self.base, score)
        plugin["binary_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
        rev = ep.save_revision(ep.arrange(self.base, score), self.root / "fx.json")
        self.assertTrue(rev.verify())
        path.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "plugin"):
            ep.open_revision(rev.path)

    def test_reject_ambiguous_routes_and_invalid_controls(self):
        source = dict(op="sample", files={"audio": "voice.wav"})
        for score in [
            dict(tracks=[]), dict(tracks={"v": None}), dict(instruments={"i": source}),
            dict(tracks={}, instruments={"i": dict(op="plugin")}),
            dict(tracks={}, effects={"e": dict(op="mix", inputs={"audio": "bed"})}),
            dict(self.score, tracks={}, clips={"x": dict(take="a", span=[0, 8], track="missing")}),
            dict(self.score, clips={"x": dict(take="a", span=[0, 8], track="backing")}),
            dict(tracks={"a": dict(instruments=["i"]), "b": dict(instruments=["i"])},
                 instruments={"i": source}),
            dict(tracks={"a": dict(effects=["e", "e"])}, effects={"e": dict(op="mix")}),
        ]:
            with self.subTest(score=score), self.assertRaises(ValueError):
                ep.arrange(self.base, score)
        for settings in [dict(pan=True), dict(pan=1.1), dict(gain=-1), dict(gain=float("nan")),
                         dict(gain=1e100), dict(pan=10**500),
                         dict(solo=1), dict(mute="false"), dict(name=3), dict(unknown="ignored"),
                         dict(instruments="source"), dict(instruments=["missing"]),
                         dict(effects=["missing"])]:
            with self.subTest(settings=settings), self.assertRaises(ValueError):
                ep.arrange(self.base, {"tracks": {"v": settings}})
