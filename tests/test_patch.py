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

    def test_boundary_validation_without_a_build(self):
        self.assertEqual(ep.validate(self.p), ["dry", "wet", "out"])
        node = self.p["nodes"]["wet"]
        edits = [{f: {}} for f in ("params", "files", "automation", "capabilities", "events")]
        edits.extend([dict(inputs={"x": "dry"}), dict(graph={}), dict(graph=dict(self.graph, left=1))])
        edits.extend(dict(graph=dict(self.graph, outputs=out)) for out in (["bad"], [], ["echo"] * 257))
        for edit in edits:
            with self.subTest(edit=edit), patch.dict(node, edit), self.assertRaises(ValueError):
                ep.validate(self.p)
        with patch.object(transport, "BINARY", self.root / "missing"):
            ep.plan(self.p, targets=["dry"], **self.opts)
            with self.assertRaises(FileNotFoundError):
                ep.plan(self.p, **self.opts)

    def test_patch_edit_order_replacement_layout_and_active_control_names(self):
        node = self.p["nodes"]["wet"]
        graph = dict(nodes=dict(v=dict(op="control", value=.25)), outputs=["v"])
        swap = dict(op="replace", frame=4, graph=graph, fade=8)
        change = dict(op="set", frame=4, node="v", value=.5, ramp=1)
        node["edits"] = [swap, change, change, dict(swap, frame=12)]
        ep.validate(self.p)
        for edits in (None, {}, [change], [dict(change, node="echo")], [dict(swap, fade=-1)],
                      [swap, dict(swap, frame=11)], [swap, dict(change, frame=3)],
                      [swap, dict(change, frame=73)], [dict(swap, graph=dict(graph, outputs=["v"]*3))],
                      [swap, dict(change, ramp=False)], [dict(swap, op="seek")], [dict(swap, bad=0)]):
            with self.subTest(edits=edits), patch.dict(node, edits=edits), self.assertRaises(ValueError):
                ep.validate(self.p)

    @native
    def test_cold_preview_pinned_reads_and_patch_edits(self):
        plan = ep.plan(self.p, **self.opts, **self.window)
        self.assertFalse(self.store.exists())
        self.assertEqual(plan["totals"]["full_fallbacks"], ["wet"])
        self.assertEqual(plan["nodes"]["wet"]["channels"], 2)
        for name in ("dry", "wet"):
            self.assertEqual(plan["nodes"][name]["span"], [0, 73])
        self.assertEqual(plan["nodes"]["out"]["span"], [38, 54])
        cold = ep.preview(self.p, **self.opts, **self.window)
        run = ep.render(self.p, **self.opts)
        self.assertEqual(cold.audio().tobytes(), run.audio()[:, 38:54].tobytes())
        self.assertEqual(cold.audio()[0, 42-38], .75 * .5**5)
        for name, info in run.manifest["nodes"].items():
            self.assertEqual(info["key"], plan["nodes"][name]["key"])
        warm = ep.render(self.p, **self.opts)
        self.assertTrue(all(n["cached"] for n in warm.manifest["nodes"].values()))
        session = run.audition()
        self.p["nodes"]["out"]["params"] = {"bus": .5}
        gain = session.preview(self.p, **self.window)
        self.assertEqual(gain.manifest["execution"], "pinned")
        np.testing.assert_array_equal(gain.audio(), cold.audio() * .5)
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
