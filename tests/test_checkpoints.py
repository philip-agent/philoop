"""State continuation is only safe across a demonstrably identical input history."""

import json
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import numpy as np

import airlathe as ep


DSP = """
import numpy as np
import struct

def ramp(c):
    t = np.arange(c.start, c.stop)
    return t / 512 + sum((t >= e["frame"]) * e["level"] for e in c.events)

def delay(c):
    x = c.inputs["dry"]
    future = c.future["dry"]
    assert not x.flags.writeable and not future.flags.writeable
    assert x.shape == (1, c.frames)
    assert future.shape == (1, min(2, c.project_frames - c.stop))
    assert all(c.start <= e["frame"] < c.stop for e in c.events)
    assert c.start % 8 == 0 and c.frames == min(8, c.project_frames-c.start)
    signal = np.concatenate((x[0], future[0], [0, 0]))
    value = struct.unpack("<d", c.state)[0] if c.start else 0.
    bias = c.rng.random()
    assert c.memo.setdefault("bias", bias) == bias
    result = np.empty(c.frames)
    gain = c.curve("gain", 1.)
    for i in range(c.frames):
        for e in c.events:
            if e["frame"] == c.start + i:
                value = e["reset"]
        value = .91*value + gain[i]*signal[i] + .25*signal[i+2] + .001*bias
        result[i] = value
    return result, struct.pack("<d", value)

def invalid(c):
    return c.inputs["dry"], np.zeros(2)

def changes_width(c):
    return np.zeros((1 + int(c.start > 0), c.frames)), b""

def empty_state(c):
    return c.inputs["dry"], b""
"""


class CheckpointTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = self.root / "store"
        self.opts = dict(root=self.root, store=self.store)
        self.code = self.root / "dsp.py"
        self.code.write_text(DSP, encoding="utf8")
        self.p = dict(version=1, frames=83, rate=48000, seed=4, output="out", nodes={
            "voice": dict(op="python", source="dsp.py", function="ramp",
                          capabilities={"range": True, "channels": 1, "event_causal": True},
                          events=[{"frame": 3, "level": .03}, {"frame": 53, "level": .2}]),
            "send": dict(op="mix", inputs={"bus": "voice"}, params={"bus": .75}),
            "fx": dict(op="python", source="dsp.py", function="delay", inputs={"dry": "send"},
                       capabilities={"block": 8, "lookahead": 2, "checkpoint_every": 2},
                       events=[{"frame": 8, "reset": -.25}, {"frame": 8, "reset": .125}],
                       automation={"gain": {"mode": "linear", "points": [[1, .5], [70, .125]]}}),
            "out": dict(op="mix", inputs={"wet": "fx", "parallel": "voice"}),
        })

    def edit(self, at=53):
        p = deepcopy(self.p)
        p["nodes"]["voice"]["events"][-1] = dict(frame=at, level=-.25)
        return p

    def test_resume_equal_on_mixed_targets_and_truncated_last_block(self):
        base = ep.render(self.p, **self.opts)
        self.assertEqual(base.manifest["storage"]["checkpoint_bytes"], 40)
        points = base.manifest["nodes"]["fx"]["checkpoints"]["points"]
        self.assertEqual([p["frame"] for p in points], [16, 32, 48, 64, 80])
        state = struct.unpack("<d", base.checkpoint("fx", 48))[0]
        self.assertEqual(np.float32(state), base.audio("fx")[0, 47])
        with self.assertRaises(KeyError):
            base.checkpoint("fx", 49)
        self.assertTrue(ep.open_run(base.path).verify())
        p = self.edit()
        targets = ["out", "voice", "fx"]
        plan = ep.plan(p, **self.opts, base=base.path, start=51, stop=66, targets=targets)
        self.assertEqual(plan["nodes"]["fx"]["resume"]["frame"], 48)
        self.assertEqual(plan["nodes"]["fx"]["input_span"], [48, 74])
        self.assertEqual(plan["nodes"]["fx"]["span"], [48, 72])
        self.assertEqual(plan["nodes"]["send"]["span"], [48, 74])
        self.assertEqual(plan["totals"]["checkpoint_bytes"], 8)
        self.assertEqual(plan["totals"]["resumed_nodes"], ["fx"])
        # A separate store cannot supply a coincidental edited-object hit.
        fresh = ep.render(p, root=self.root, store=self.root / "fresh", fresh=True)
        session = base.audition()
        for lo, hi in [(51, 66), (53, 54), (82, 83), (48, 80), (0, 3), (15, 51)]:
            clip = session.preview(p, targets=targets, start=lo, stop=hi)
            for name in targets:
                self.assertEqual(clip.audio(name).tobytes(), fresh.audio(name)[:, lo:hi].tobytes())
        self.assertFalse(np.array_equal(base.audio(), fresh.audio()))
        self.assertEqual(len(list((self.store / "runs").iterdir())), 1)

    def test_windows_read_early_prefix_and_resume_once_with_lookahead(self):
        base = ep.render(self.p, **self.opts)
        p = self.edit()
        windows = [(65, 66), (1, 3), (55, 57)]
        targets = ["fx", "voice"]
        clips = base.audition().preview(p, windows=windows, targets=targets)
        plan = clips.manifest["plan"]
        fx = plan["nodes"]["fx"]
        self.assertEqual(fx["prefix_reads"], [[1, 3]])
        self.assertEqual(fx["resume"]["frame"], 48)
        self.assertEqual(fx["spans"], [[48, 72]])
        self.assertEqual(plan["nodes"]["send"]["spans"], [[48, 74]])
        self.assertEqual(plan["totals"]["checkpoint_bytes"], 8)
        self.assertEqual(plan["totals"]["read_frames"], 4)
        self.assertEqual(plan["totals"]["compute_frames"], 24 + 26 + 26)
        fresh = ep.render(p, fresh=True, targets=targets, **self.opts)
        for clip, (a, b) in zip(clips, windows, strict=True):
            for name in targets:
                self.assertEqual(clip.audio(name).tobytes(), fresh.audio(name)[:, a:b].tobytes())

    def test_lookahead_and_exact_event_edges(self):
        run = ep.render(self.p, **self.opts)
        for at, expected in ((0, 0), (15, 0), (17, 0), (18, 16), (48, 32), (49, 32), (50, 48)):
            p = self.edit(at)
            result = ep.preview(p, **self.opts, start=51, stop=82, base=run)
            self.assertEqual(result.manifest["plan"]["nodes"]["fx"]["span"][0], expected)
            cold = ep.preview(p, **self.opts, fresh=True, start=51, stop=82, base=run)
            self.assertEqual(cold.manifest["plan"]["totals"]["resumed_nodes"], [])
            self.assertEqual(result.audio().tobytes(), cold.audio().tobytes())

    def test_prior_prefix_can_satisfy_the_request_without_executing(self):
        run = ep.render(self.p, **self.opts)
        p = self.edit(49)
        early = ep.preview(p, base=run.path, root=self.root, store=self.root / "elsewhere", start=18, stop=40)
        row = early.manifest["plan"]["nodes"]["out"]
        self.assertEqual(row["reasons"], ["unchanged_prefix"])
        self.assertEqual(early.manifest["plan"]["totals"]["compute_frames"], 0)
        np.testing.assert_array_equal(early.audio(), run.audio()[:, 18:40])
        self.assertEqual(early.manifest["copied_input_bytes"], 0)
        self.assertFalse((self.root / "elsewhere").exists())

    def test_unsafe_changes_force_a_cold_start(self):
        run = ep.render(self.p, **self.opts)

        def check(p):
            report = ep.plan(p, **self.opts, start=60, stop=69, base=run)
            self.assertEqual(report["nodes"]["fx"]["span"][0], 0)
            self.assertEqual(report["totals"]["resumed_nodes"], [])

        for key in ("seed", "rate", "frames"):
            p = self.edit()
            p[key] += 1
            check(p)
        for node, patch in [("send", {"params": {"bus": .5}}), ("voice", {"cache": False}),
                            ("fx", {"automation": {}}), ("fx", {"params": {"x": 1}})]:
            p = self.edit()
            p["nodes"][node].update(patch)
            check(p)
        p = self.edit()
        p["nodes"]["fx"]["events"].reverse()
        check(p)
        self.code.write_text(DSP + "\n# revision", encoding="utf8")
        check(self.edit())

    def test_undeclared_event_causality_and_volatile_inputs(self):
        del self.p["nodes"]["voice"]["capabilities"]["event_causal"]
        base = ep.render(self.p, **self.opts)
        p = self.edit()
        report = ep.plan(p, **self.opts, base=base, start=70, stop=80)
        self.assertEqual(report["nodes"]["fx"]["span"][0], 0)
        self.p["nodes"]["voice"]["cache"] = False
        run = ep.render(self.p, **self.opts)
        self.assertNotIn("checkpoints", run.manifest["nodes"]["fx"])
        self.assertEqual(run.manifest["storage"]["checkpoint_bytes"], 0)

    def test_retention_fresh_baseline_and_missing_checkpoint_policy(self):
        run = ep.render(self.p, **self.opts, retain="targets")
        self.assertEqual(run.manifest["storage"]["checkpoint_bytes"], 0)
        self.assertFalse(list(self.store.rglob("checkpoints.bin")))
        report = ep.plan(self.edit(), **self.opts, start=66, stop=80, base=run)
        self.assertEqual(report["nodes"]["fx"]["span"][0], 0)
        base = ep.render(self.p, **self.opts, targets=["fx"], retain="targets", fresh=True)
        clip = ep.preview(self.edit(), **self.opts, start=66, stop=80, base=base)
        self.assertEqual(clip.manifest["plan"]["nodes"]["fx"]["resume"]["frame"], 48)
        del self.p["nodes"]["fx"]["capabilities"]["checkpoint_every"]
        plain = ep.render(self.p, **self.opts)
        self.assertNotIn("checkpoints", plain.manifest["nodes"]["fx"])
        np.testing.assert_array_equal(base.audio(), plain.audio("fx"))

    def test_corrupt_state_rejected_before_use(self):
        run = ep.render(self.p, **self.opts)
        path = run._object("fx") / "checkpoints.bin"
        data = path.read_bytes()
        path.write_bytes(data[:16] + bytes([data[16] ^ 1]) + data[17:])
        with self.assertRaisesRegex(ValueError, "corrupt checkpoint"):
            run.verify()
        with self.assertRaisesRegex(ValueError, "corrupt checkpoint"):
            run.checkpoint("fx", 48)
        with self.assertRaisesRegex(ep.WorkerError, "corrupt checkpoint"):
            ep.preview(self.edit(), **self.opts, base=run, start=53, stop=68)
        with self.assertRaisesRegex(ep.WorkerError, "corrupt checkpoint"):
            ep.render(self.p, **self.opts)
        self.assertEqual(len(list((self.store / "runs").iterdir())), 1)

    def test_relabelled_checkpoint_cannot_be_adopted_by_a_new_render(self):
        run = ep.render(self.p, **self.opts)
        meta_path = run._object("fx") / "meta.json"
        meta = json.loads(meta_path.read_bytes())
        meta["checkpoints"]["points"][0]["frame"] = 8
        meta_path.write_text(json.dumps(meta), encoding="utf8")
        with self.assertRaisesRegex(ep.WorkerError, "checkpoint index"):
            ep.render(self.p, **self.opts)
        with self.assertRaisesRegex(ep.WorkerError, "checkpoint metadata changed"):
            ep.preview(self.edit(), **self.opts, base=run, start=53, stop=68)
        self.assertEqual(len(list((self.store / "runs").iterdir())), 1)

    def test_fresh_private_key_can_supply_verified_audio_to_workers(self):
        self.p["nodes"]["voice"].pop("capabilities")
        run = ep.render(self.p, **self.opts, fresh=True)
        self.assertTrue(run.verify())
        args = dict(start=45, stop=53)
        clip = ep.preview(self.p, **self.opts, targets=["voice"], base=run, **args)
        row = clip.manifest["plan"]["nodes"]["voice"]
        self.assertEqual(row["action"], "read")
        self.assertEqual(row["object_key"], run.manifest["nodes"]["voice"]["key"])
        self.assertNotEqual(row["key"], row["object_key"])
        np.testing.assert_array_equal(clip.audio(), run.audio("voice")[:, 45:53])
        self.assertEqual(ep.plan(self.p, **self.opts, **args)["nodes"]["voice"]["action"], "full")

    def test_swapped_checkpointed_object_cannot_supply_a_cached_preview(self):
        base = ep.render(self.p, **self.opts)
        other = ep.render(self.edit(), **self.opts)
        for file in other._object("fx").iterdir():
            shutil.copyfile(file, base._object("fx") / file.name)
        with self.assertRaisesRegex(ep.WorkerError, "checkpoint index"):
            ep.preview(self.p, **self.opts, start=52, stop=72, targets=["fx"])

    def test_empty_state_and_malformed_processors(self):
        fx = self.p["nodes"]["fx"]
        fx["function"] = "empty_state"
        run = ep.render(self.p, **self.opts)
        self.assertEqual(run.checkpoint("fx", 16), b"")
        self.assertTrue(run.verify())
        for fn, error in [("invalid", "state_bytes"), ("changes_width", "width changed")]:
            fx["function"] = fn
            with self.assertRaisesRegex(ep.WorkerError, error):
                ep.render(self.p, **self.opts)
        self.assertEqual(len(list((self.store / "runs").iterdir())), 1)

    def test_cli_preview_accepts_a_manifest_path(self):
        run = ep.render(self.p, **self.opts)
        path = ep.save(self.edit(), self.root / "edited.json")
        result = subprocess.run([sys.executable, "-m", "airlathe", "preview", path, "--base", run.path,
                                 "--start", "55", "--stop", "59", "--store", self.store],
                                check=True, timeout=30, capture_output=True)
        m = json.loads(result.stdout)
        self.assertEqual(m["plan"]["nodes"]["fx"]["resume"]["frame"], 48)
