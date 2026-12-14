"""State continuation is only safe across a demonstrably identical input history."""

import json
import struct
import sys
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

from tests import _process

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
        state = struct.unpack("<d", base.checkpoint("fx", 48))[0]
        self.assertEqual(np.float32(state), base.audio("fx")[0, 47])
        with self.assertRaises(KeyError):
            base.checkpoint("fx", 49)
        self.assertTrue(ep.open_run(base.path).verify())
        p = self.edit()
        targets = ["out", "voice", "fx"]
        # A separate store cannot supply a coincidental edited-object hit.
        fresh = ep.render(p, root=self.root, store=self.root / "fresh", fresh=True)
        session = base.audition()
        for lo, hi in [(51, 66), (53, 54), (82, 83), (48, 80), (0, 3), (15, 51)]:
            clip = session.preview(p, targets=targets, start=lo, stop=hi)
            for name in targets:
                self.assertEqual(clip.audio(name).tobytes(), fresh.audio(name)[:, lo:hi].tobytes())
        windows = [(65, 66), (1, 3), (55, 57)]
        clips = session.preview(p, targets=targets, windows=windows)
        for clip, (lo, hi) in zip(clips, windows, strict=True):
            for name in targets:
                self.assertEqual(clip.audio(name).tobytes(), fresh.audio(name)[:, lo:hi].tobytes())
        self.assertFalse(np.array_equal(base.audio(), fresh.audio()))
        self.assertEqual(len(list((self.store / "runs").iterdir())), 1)

    def test_optional_checkpoint_output_keeps_processor_audio_unchanged(self):
        base = ep.render(self.p, **self.opts, targets=["fx"], retain="targets", fresh=True)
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
            ep.render(self.p, **self.opts)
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
        result = _process.run([sys.executable, "-m", "airlathe", "preview", path, "--base", run.path,
                                 "--start", "55", "--stop", "59", "--store", self.store],
                                check=True, timeout=30, capture_output=True)
        m = json.loads(result.stdout)
        self.assertEqual(m["plan"]["nodes"]["fx"]["resume"]["frame"], 48)
