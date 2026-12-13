"""Observable planning, frame-accurate excerpts and committed retention contracts."""
import os
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import numpy as np

import airlathe as ep
from airlathe import audio


DSP = """
import os
import numpy as np

def voice(c):
    assert c.frames == c.stop - c.start and c.project_frames == 128
    assert os.getpid() != c.params["parent"]
    t = np.arange(c.start, c.stop)
    notes = sum((t >= e["frame"]) * e["value"] for e in c.events)
    return (notes + t / 128) * c.curve("level")

def fir(c):
    x = c.inputs["in"]
    assert not x.flags.writeable and x.shape == (1, c.frames)
    y = x.copy()
    y[:, 3:] += .25*x[:, :-3]
    y[:, :-2] -= .125*x[:, 2:]
    return y

def legacy(c):
    assert c.start == 0 and c.stop == c.frames == c.project_frames
    assert isinstance(c.inputs["in"], np.memmap) and c.inputs["in"].mode == "r"
    return np.cumsum(c.inputs["in"], axis=1)
"""


class IterationTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = self.root / "objects-root"
        self.opts = dict(root=self.root, store=self.store)
        self.source = self.root / "instrument.py"
        self.source.write_text(DSP, encoding="utf8")
        self.p = {
            "version": 1, "rate": 48000, "frames": 128, "output": "out",
            "nodes": {
                "voice": dict(op="python", source=self.source.name, function="voice",
                              params={"parent": os.getpid()}, capabilities=dict(range=True, channels=1),
                              events=[dict(frame=3, value=.2), dict(frame=64, value=.1)],
                              automation=dict(level=dict(mode="linear", points=[[1, .5], [106, .75]]))),
                "fir": dict(op="python", source=self.source.name, function="fir",
                            inputs={"in": "voice"}, capabilities=dict(range=True, history=3, lookahead=2,
                                                                      channels=1)),
                "twice": dict(op="python", source=self.source.name, function="fir",
                              inputs={"in": "fir"}, capabilities=dict(range=True, history=3, lookahead=2,
                                                                      channels=1)),
                "out": dict(op="mix", inputs={"wet": "twice", "dry": "voice", "aux": "fir"},
                            automation=dict(wet=dict(mode="step", points=[[0, 0], [63, .5]]))),
            },
        }

    def test_cold_preview_context_fanout_and_nested_halos(self):
        targets = ["out", "voice", "twice", "fir"]
        original = deepcopy(self.p)
        report = ep.plan(self.p, start=61, stop=70, targets=targets, **self.opts)
        self.assertEqual(report["nodes"]["voice"]["span"], [55, 74])
        self.assertEqual(report["nodes"]["twice"]["span"], [58, 72])
        self.assertEqual(report["totals"]["compute_frames"], 61)
        self.assertEqual(report["totals"]["known_new_audio_bytes"], 0)
        self.assertEqual(self.p, original)
        clips = []
        for lo, hi in ((61, 70), (0, 1), (127, 128), (64, 65)):
            result = ep.preview(self.p, start=lo, stop=hi, targets=targets, **self.opts)
            self.assertFalse(result.audio().flags.writeable)
            self.assertEqual(result.manifest["stats"]["voice"]["frames"], hi-lo)
            clips.append((lo, hi, result))
        self.assertFalse(self.store.exists())
        full = ep.render(self.p, **self.opts)
        self.assertFalse(any(n["cached"] for n in full.manifest["nodes"].values()))
        for lo, hi, result in clips:
            for name in targets:
                self.assertEqual(result.audio(name).tobytes(), full.audio(name)[:, lo:hi].tobytes())

    def test_plan_prunes_at_hits_matches_keys_and_reports_costs(self):
        plan = ep.plan(self.p, **self.opts)
        self.assertEqual(plan["totals"]["known_new_audio_bytes"], 4 * 128 * 4)
        self.assertIsNone(plan["totals"]["estimated_process_seconds"])
        self.assertEqual(plan["levels"], [["voice"], ["fir"], ["twice"], ["out"]])
        run = ep.render(self.p, **self.opts)
        self.assertEqual(plan["snapshot"], run.manifest["snapshot"])
        for name, entry in plan["nodes"].items():
            self.assertEqual(entry["key"], run.manifest["nodes"][name]["key"])
        plan = ep.plan(self.p, start=61, stop=70, **self.opts)
        self.assertEqual(plan["nodes"]["out"]["action"], "read")
        self.assertEqual(plan["nodes"]["fir"]["action"], "skip")
        self.assertEqual(plan["totals"]["compute_frames"], 0)
        self.p["nodes"]["out"]["params"] = {"dry": -.25}
        change = ep.plan(self.p, start=61, stop=70, base=run, **self.opts)
        self.assertEqual(change["nodes"]["out"]["reasons"], ["params"])
        self.assertEqual(change["levels"], [["voice", "fir", "twice"], ["out"]])
        measured = run.manifest["nodes"]["out"]["timing"]["process"]
        self.assertAlmostEqual(change["totals"]["estimated_process_seconds"], measured*9/128)
        self.assertEqual(change["totals"]["read_frames"], 27)

    def test_explain_inputs_vs_volatile_vs_fresh(self):
        run = ep.render(self.p, **self.opts)
        self.source.write_text("raise AssertionError('no execution in a plan')", encoding="utf8")
        p = ep.plan(self.p, base=run.path, **self.opts)
        self.assertEqual(p["nodes"]["voice"]["reasons"], ["file_content"])
        self.assertEqual(p["nodes"]["out"]["reasons"], ["upstream"])
        self.source.write_text(DSP, encoding="utf8")
        self.p["nodes"]["fir"]["cache"] = False
        p = ep.plan(self.p, **self.opts)
        self.assertEqual(p["nodes"]["voice"]["action"], "read")
        self.assertEqual(p["nodes"]["fir"]["reasons"], ["volatile"])
        self.assertIsNone(p["nodes"]["out"]["key"])
        p = ep.plan(self.p, fresh=True, **self.opts)
        self.assertTrue(all(n["key"] is None for n in p["nodes"].values()))

    def test_changed_inputs_are_independent_of_work_needed(self):
        baseline = ep.render(self.p, retain="metrics", **self.opts)
        unchanged = ep.plan(self.p, base=baseline, **self.opts)["nodes"]["fir"]
        self.assertEqual(unchanged["uncached_inputs"], ["voice"])
        self.assertEqual(unchanged["changed_inputs"], [])
        self.assertEqual(unchanged["reasons"], ["cache_miss"])
        self.p["nodes"]["voice"]["events"][1]["value"] *= 2
        ep.render(self.p, targets=["voice"], **self.opts)
        edited = ep.plan(self.p, base=baseline, **self.opts)["nodes"]["fir"]
        self.assertEqual(edited["uncached_inputs"], [])
        self.assertEqual(edited["changed_inputs"], ["voice"])
        self.assertEqual(edited["reasons"], ["upstream"])

    def test_context_mutation_cannot_publish_a_bad_shape(self):
        self.source.write_text("def voice(c):\n    c.frames = 2\n    return [0., 0.]\n", encoding="utf8")
        with self.assertRaisesRegex(ep.WorkerError, "expected 128 frames"):
            ep.render(self.p, **self.opts)
        with self.assertRaisesRegex(ep.WorkerError, "expected 10 frames"):
            ep.preview(self.p, targets=["voice"], start=2, stop=12, **self.opts)
        self.assertEqual(list((self.store / "objects").iterdir()), [])

    def test_verified_session_pins_inputs_delegates_user_code(self):
        run = ep.render(self.p, **self.opts)
        session = run.audition()
        ep.render(dict(self.p, metadata={"label": "other branch"}), **self.opts)
        self.source.write_text("raise Exception()", encoding="utf8")
        self.p["nodes"]["out"]["params"] = {"dry": .75}
        args = dict(start=61, stop=70)
        with patch("airlathe.incremental.call", side_effect=AssertionError("should stay local")):
            clip = session.preview(self.p, **args)
            metrics = session.preview(self.p, retain="metrics", **args)
        self.assertEqual(clip.manifest["execution"], "pinned")
        self.assertEqual(metrics.manifest["stats"], clip.manifest["stats"])
        with self.assertRaises(KeyError):
            metrics.audio()
        self.source.write_text(DSP, encoding="utf8")
        ref = ep.render(self.p, **self.opts)
        np.testing.assert_array_equal(clip.audio(), ref.audio()[:, 61:70])
        self.p["nodes"]["voice"]["events"][0]["value"] = .125
        worker = session.preview(self.p, **args)
        self.assertEqual(worker.manifest["execution"], "isolated")
        full = ep.render(self.p, **self.opts)
        np.testing.assert_array_equal(worker.audio(), full.audio()[:, 61:70])
        self.p["nodes"]["voice"]["source"] = "other.py"
        with self.assertRaisesRegex(ValueError, "not pinned"):
            session.preview(self.p, **args)

    def test_cached_fanout_and_opaque_fallback(self):
        self.p["nodes"]["fir"].update(function="legacy", capabilities={})
        cold = ep.preview(self.p, start=70, stop=80, targets=["fir", "out"], **self.opts)
        base = ep.render(self.p, targets=["voice"], **self.opts)
        clip = ep.preview(self.p, start=70, stop=80, targets=["fir", "out"], **self.opts)
        plan = clip.manifest["plan"]
        self.assertEqual(plan["totals"]["full_fallbacks"], ["fir"])
        self.assertEqual(plan["nodes"]["voice"]["span"], [0, 128])
        self.assertEqual(plan["nodes"]["voice"]["action"], "read")
        self.assertEqual(plan["nodes"]["out"]["span"], [70, 80])
        self.assertTrue(base.verify())
        full = ep.render(self.p, **self.opts)
        for name in ("fir", "out"):
            np.testing.assert_array_equal(cold.audio(name), clip.audio(name))
            np.testing.assert_array_equal(clip.audio(name), full.audio(name)[:, 70:80])

    def test_reduced_retention_verify_checkout_and_later_cache_hits(self):
        expected = None
        for mode, count in (("metrics", 0), ("targets", 2), ("all", 4)):
            run = ep.render(self.p, targets=["out", "voice"], retain=mode, **self.opts)
            self.assertEqual(len(list((self.store / "objects").iterdir())), count)
            self.assertEqual(sum(n["retained"] for n in run.manifest["nodes"].values()), count)
            self.assertTrue(ep.open_run(run.path).verify())
            hashes = {k: v["sha256"] for k, v in run.manifest["nodes"].items()}
            if expected is None:
                expected = hashes
            self.assertEqual(hashes, expected)
            if mode != "all":
                self.assertEqual(run.manifest["storage"]["scratch_bytes"], (3 if not count else 2)*128*4)
                with self.assertRaises(KeyError):
                    run.audio("fir")
            if mode == "metrics":
                self.assertEqual(run.manifest["storage"]["audio_bytes"], 0)
                self.assertEqual(ep.load(run.checkout(self.root / "recover")), self.p)
                with self.assertRaises(KeyError):
                    run.state("out")
            else:
                self.assertEqual(run.audio().shape, (1, 128))
        old = ep.render(self.p, retain="metrics", **self.opts)
        self.assertTrue(all(n["cached"] for n in old.manifest["nodes"].values()))
        self.assertTrue(old.verify())
        with self.assertRaises(KeyError):
            old.audio()
        self.assertEqual(len(list((self.store / "objects").iterdir())), 4)
        old.manifest["nodes"]["voice"]["retained"] = True
        with self.assertRaisesRegex(ValueError, "retention"):
            old.verify()

    def test_scratch_release_after_last_consumer(self):
        nodes = self.p["nodes"] = {"voice": self.p["nodes"]["voice"]}
        prev = "voice"
        for n in range(18):
            name = str(n)
            nodes[name] = dict(op="mix", inputs={"a": prev, "b": prev}, params={"a": .5, "b": .5})
            prev = name
        self.p["output"] = prev
        run = ep.render(self.p, retain="metrics", **self.opts)
        counters = run.manifest["storage"]
        self.assertEqual(counters["scratch_bytes"], 18*128*4)
        self.assertEqual(counters["peak_scratch_bytes"], 2*128*4)
        self.assertEqual(run.manifest["nodes"][prev]["sha256"], run.manifest["nodes"]["voice"]["sha256"])

    def test_isolation_limits_numeric_settings_and_unused_assets(self):
        audio.write(self.root / "quiet.wav", np.full(128, 1e-38, dtype=np.float32), 48000)
        self.p["nodes"] = {
            "s": dict(op="sample", files={"audio": "quiet.wav"}),
            "out": dict(op="mix", inputs={"s": "s"}),
            "ignored": dict(op="python", source=self.source.name, files={"wav": "quiet.wav"}),
        }
        run = ep.render(self.p, **self.opts)
        session = run.audition()
        args = dict(start=1, stop=7)
        cached = ep.preview(self.p, **args, **self.opts)
        self.assertEqual(cached.manifest["copied_input_bytes"], 0)
        self.p["nodes"]["out"]["params"] = {"s": .1}
        with np.errstate(all="raise"):
            clip = session.preview(self.p, **args)
            self.assertEqual(np.geterr()["under"], "raise")
        self.assertEqual(clip.manifest["execution"], "pinned")
        self.assertTrue((clip.audio() > 0).all())
        for bounds in ({"timeout": 30}, {"memory_mb": 2048}):
            limited = session.preview(self.p, **bounds, **args)
            self.assertEqual(limited.manifest["execution"], "isolated")
            np.testing.assert_array_equal(clip.audio(), limited.audio())
        with self.assertRaises(ValueError):
            session.preview(self.p, timeout=-1, **args)

    def test_corruption_rejected_by_worker_and_pinned_session(self):
        run = ep.render(self.p, **self.opts)
        session = run.audition()
        path = run._object("out") / "audio.npy"
        path.write_bytes(path.read_bytes() + b"changed")
        with self.assertRaisesRegex(ValueError, "pinned file changed"):
            session.preview(self.p, start=100, stop=101)
        with self.assertRaisesRegex(ep.WorkerError, "corrupt object"):
            ep.preview(self.p, start=100, stop=101, **self.opts)
        path.unlink()
        with self.assertRaisesRegex(ValueError, "incomplete object"):
            ep.plan(self.p, **self.opts)
        with self.assertRaisesRegex(ep.WorkerError, "incomplete object"):
            ep.preview(self.p, start=100, stop=101, **self.opts)

    def test_verified_fresh_baseline_excludes_volatile_descendants(self):
        fresh = ep.render(self.p, fresh=True, **self.opts)
        clip = fresh.audition().preview(self.p, start=5, stop=17)
        self.assertEqual(clip.manifest["execution"], "pinned")
        self.assertEqual(clip.manifest["plan"]["nodes"]["out"]["object_key"],
                         fresh.manifest["nodes"]["out"]["key"])
        np.testing.assert_array_equal(clip.audio(), fresh.audio()[:, 5:17])
        self.p["nodes"]["voice"]["cache"] = False
        volatile = ep.render(self.p, **self.opts)
        result = volatile.audition().preview(self.p, start=5, stop=17)
        self.assertEqual(result.manifest["execution"], "isolated")
        self.assertIsNone(result.manifest["plan"]["nodes"]["out"]["key"])

    def test_pulse_active_notes_and_delay_history(self):
        project = Path(__file__).resolve().parents[1] / "examples/pulse/project.json"
        clip = ep.preview(project, start=39012, stop=60678, store=self.store)
        self.assertEqual(clip.manifest["plan"]["nodes"]["voice"]["span"], [25233, 60678])
        full = ep.render(project, store=self.store)
        self.assertEqual(clip.audio().tobytes(), full.audio()[:, 39012:60678].tobytes())

    def test_sample_revision_uses_snapshot_and_absolute_curve_frames(self):
        frames = np.linspace(-.5, .5, 100)
        audio.write(self.root / "t.wav", np.stack([frames, -frames]), 32000)
        self.p["nodes"] = {"out": dict(op="sample", files={"audio": "t.wav"},
                                         params={"offset": 92, "speed": -1.3, "start": 17},
                                         automation={"gain": dict(mode="linear", points=[[15, .1], [86, .95]])})}
        session = ep.render(self.p, **self.opts).audition()
        self.p["nodes"]["out"]["params"]["speed"] = -.55
        args = dict(start=60, stop=85)
        clip = session.preview(self.p, **args)
        self.assertEqual(clip.manifest["execution"], "pinned")
        other = ep.preview(self.p, **args, **self.opts)
        self.assertEqual(other.manifest["copied_input_bytes"], 0)
        self.assertEqual(clip.audio().tobytes(), other.audio().tobytes())
        report = other.manifest["plan"]["nodes"]["out"]
        self.assertEqual(report["source_span"], [67, 78])
        full = ep.render(self.p, **self.opts)
        np.testing.assert_array_equal(clip.audio(), full.audio()[:, 60:85])
        (session._root / "t.wav").write_bytes(b"bad")
        with self.assertRaisesRegex(ValueError, "pinned file changed"):
            session.preview(self.p, **args)

    def test_validation_and_processor_contract(self):
        for start, stop in ((-1, 2), (0, 129), (1, 1), (1.0, 5), (False, 2), (0, None)):
            with self.assertRaises(ValueError):
                ep.preview(self.p, start=start, stop=stop, **self.opts)
        for caps in ({"range": 1}, {"history": 1}, {"lookahead": -1, "range": True},
                     {"channels": False}, {"channels": 0}, {"unknown": 7}):
            self.p["nodes"]["voice"]["capabilities"] = caps
            with self.assertRaises(ValueError):
                ep.validate(self.p)
        self.p["nodes"]["voice"]["capabilities"] = dict(range=True, channels=2)
        with self.assertRaisesRegex(ep.WorkerError, "declared channels"):
            ep.preview(self.p, start=30, stop=44, **self.opts)
        self.assertFalse(self.store.exists())
        with self.assertRaisesRegex(ep.WorkerError, "declared channels"):
            ep.render(self.p, **self.opts)
