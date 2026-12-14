"""Batch integration of Live graphs. No hardware or plugin access."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np

import airlathe as ep
from airlathe import audio, transport
from airlathe.project import sha


native = unittest.skipUnless(transport.BINARY.is_file(), "build airlathe-audio in release mode")


class PatchTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = self.root / "store"
        self.opts = dict(root=self.root, store=self.store)
        self.window = dict(start=38, stop=54)
        x = np.zeros(73, dtype="f4")
        x[0] = .75
        audio.write(self.root / "unit.wav", x, 48000)
        self.graph = {"nodes": {
            "in": {"op": "input", "channel": 0},
            "ref": {"op": "backing", "channel": 0},
            "echo": {"op": "delay", "input": "in", "frames": 7, "feedback": .5},
        }, "outputs": ["echo", "ref"]}
        self.p = dict(version=1, rate=48000, frames=len(x), output="out", nodes={
            "dry": dict(op="sample", files={"audio": "unit.wav"}),
            "wet": dict(op="patch", graph=self.graph, inputs={"input": "dry", "backing": "dry"}),
            "out": dict(op="mix", inputs={"bus": "wet"}),
        })

    def test_planning_requires_the_executable_only_for_selected_patches(self):
        with patch.object(transport, "BINARY", self.root / "missing"):
            ep.plan(self.p, targets=["dry"], **self.opts)
            with self.assertRaises(FileNotFoundError):
                ep.plan(self.p, **self.opts)

    @native
    def test_audition_keeps_gain_edits_local_and_delegates_patch_changes(self):
        run = ep.render(self.p, **self.opts)
        session = run.audition()
        self.p["nodes"]["out"]["params"] = {"bus": .5}
        gain = session.preview(self.p, **self.window)
        self.assertEqual(gain.manifest["execution"], "pinned")
        np.testing.assert_array_equal(gain.audio(), run.audio(**self.window) * .5)
        self.graph["nodes"]["echo"]["feedback"] = -.5
        edit = session.preview(self.p, **self.window)
        self.assertEqual(edit.manifest["execution"], "isolated")
        self.assertEqual(edit.manifest["plan"]["totals"]["full_fallbacks"], ["wet"])
        fresh = ep.render(self.p, fresh=True, **self.opts)
        self.assertEqual(edit.audio().tobytes(), fresh.audio()[:, 38:54].tobytes())
        self.assertFalse(np.array_equal(gain.audio(), edit.audio()))

    @native
    def test_executable_identity_and_target_subsets(self):
        run = ep.render(self.p, **self.opts)
        self.assertEqual(run.manifest["environment"]["patch_sha256"], sha(transport.BINARY))
        subset = ep.render(self.p, targets=["dry"], **self.opts)
        self.assertNotIn("patch_sha256", subset.manifest["environment"])
        self.assertTrue(subset.manifest["nodes"]["dry"]["cached"])
        # Planning reads the binary's bytes without executing it.
        with patch.object(transport, "BINARY", Path(__file__)):
            rows = ep.plan(self.p, base=run, **self.opts, **self.window)["nodes"]
            self.assertEqual(rows["dry"]["action"], "read")
            self.assertEqual(rows["wet"]["reasons"], ["environment"])
            self.assertEqual(rows["out"]["reasons"], ["upstream"])
            self.assertEqual(rows["wet"]["action"], "full")
        (self.root / "block.py").write_text("def process(c): return c.inputs['bus'], b'state'\n")
        self.p["nodes"]["out"] = dict(op="python", source="block.py", inputs={"bus": "wet"},
                                      capabilities={"block": 8, "checkpoint_every": 2})
        fresh = ep.render(self.p, fresh=True, **self.opts)
        with patch.object(transport, "BINARY", self.root / "missing"):
            self.assertTrue(fresh.verify())
            self.assertEqual(fresh.checkpoint("out", 16), b"state")
            dry = fresh.audition().preview(self.p, targets=["dry"], **self.window)
            self.assertEqual(dry.manifest["execution"], "pinned")

    @native
    def test_unrelated_checkpoint_survives_patch_selection_and_binary_change(self):
        (self.root/"block.py").write_text("def process(c): return c.inputs['bus'], b'state'\n")
        nodes = self.p["nodes"]
        for name, src in [("solo", "dry"), ("linked", "wet")]:
            nodes[name] = dict(op="python", source="block.py", inputs={"bus": src},
                               capabilities={"block": 8, "checkpoint_every": 2})
        base = ep.render(self.p, targets=["solo", "linked"], **self.opts)
        nodes["solo"]["events"] = [{"frame": 42}]
        for targets in (["solo"], ["solo", "linked"]):
            with patch.object(transport, "BINARY", Path(__file__)):
                plan = ep.plan(self.p, targets=targets, base=base, **self.window, **self.opts)
            rows = plan["nodes"]
            self.assertEqual(rows["solo"]["resume"]["frame"], 32)
            if "linked" in targets:
                self.assertEqual(rows["linked"]["unchanged_prefix"], 0)
                self.assertNotIn("resume", rows["linked"])

    @native
    def test_invalid_graph_does_not_publish_a_run(self):
        self.graph["nodes"]["echo"]["feedback"] = 1
        with self.assertRaisesRegex(ep.WorkerError, "feedback"):
            ep.render(self.p, **self.opts)
        self.assertFalse((self.store / "runs").exists())
        self.graph["nodes"]["echo"]["feedback"] = 0
        self.assertTrue(ep.render(self.p, **self.opts).verify())
