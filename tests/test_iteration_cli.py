"""Exercise planning, excerpts and storage policy from a fresh client process."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

import airlathe as ep
from airlathe import audio


class IterationCLI(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = self.root / "store"
        self.wav = self.root / "clip.wav"
        self.source = np.arange(32, dtype=np.float32)[None, :] / 32
        audio.write(self.root / "dry.wav", self.source, 48000)
        self.project = ep.save(dict(version=1, rate=48000, frames=32, output="print", nodes={
            "dry": dict(op="sample", files=dict(audio="dry.wav")),
            "print": dict(op="mix", inputs=dict(x="dry"), params=dict(x=.25)),
        }), self.root / "score.json")

    def cli(self, op, *args, ok=True):
        inputs = [] if op == "describe" else [self.project, "--store", self.store]
        proc = subprocess.run([sys.executable, "-m", "airlathe", op, *inputs, *args],
                              capture_output=True, timeout=30)
        self.assertEqual(proc.returncode, 0 if ok else 1, proc.stderr)
        return json.loads(proc.stdout if ok else proc.stderr)

    def test_plan_and_preview(self):
        self.assertTrue(self.cli("describe", "--section", "execution", "--pretty"))
        self.assertEqual(self.cli("plan")["retain"], "all")
        args = ["--start", "5", "--stop", "17", "--target", "dry", "--target", "print", "--pretty"]
        plan = self.cli("plan", *args)
        self.assertEqual(plan["span"], [5, 17])
        self.assertEqual(plan["targets"], ["dry", "print"])
        self.assertEqual(plan["retain"], "targets")
        clip = self.cli("preview", *args, "--wav", self.wav)
        self.assertEqual(clip["targets"], plan["targets"])
        rate, signal = audio.read(self.wav)
        self.assertEqual(rate, 48000)
        np.testing.assert_array_equal(signal, self.source[:, 5:17])
        self.cli("preview", *args, "--retain", "metrics")
        self.assertFalse(self.store.exists())

    def test_windows_export_in_request_order(self):
        args = ["--window", "28", "32", "--window", "1", "7", "--target", "dry"]
        second = self.root / "second.wav"
        plan = self.cli("plan", *args)
        self.assertEqual(plan["totals"]["compute_frames"], 10)
        self.cli("preview", *args, "--wav", self.wav, ok=False)
        self.cli("preview", *args, "--wav", self.wav, "--wav", self.wav, ok=False)
        self.assertFalse(self.wav.exists())
        report = self.cli("preview", *args, "--wav", self.wav, "--wav", second)
        self.assertEqual(report["plan"]["windows"], [[28, 32], [1, 7]])
        np.testing.assert_array_equal(audio.read(self.wav)[1], self.source[:, 28:])
        np.testing.assert_array_equal(audio.read(second)[1], self.source[:, 1:7])
        self.assertFalse(self.store.exists())

    def test_retention_and_base(self):
        run = self.cli("render", "--retain", "targets")
        self.assertTrue(run["nodes"]["print"]["retained"])
        self.assertFalse(run["nodes"]["dry"]["retained"])
        p = ep.load(self.project)
        p["nodes"]["print"]["params"]["x"] = .5
        ep.save(p, self.project)
        plan = self.cli("plan", "--base", run["manifest"], "--retain", "metrics")
        self.assertIn("params", plan["nodes"]["print"]["reasons"])
        self.assertEqual(plan["totals"]["retained_nodes"], [])
        batch = self.cli("batch", "--retain", "metrics", "--jobs", "1")
        self.assertFalse(batch[0]["nodes"]["print"]["retained"])

    def test_invalid_requests_have_no_side_effects(self):
        for op, args in [("render", []), ("preview", ["--start", "0", "--stop", "2"])]:
            err = self.cli(op, *args, "--retain", "metrics", "--wav", self.wav, ok=False)
            self.assertIn("--wav", err["message"])
        self.cli("plan", "--start", "1", ok=False)
        self.cli("preview", "--start", "2", "--stop", "1", ok=False)
        self.assertFalse(self.store.exists())
        self.assertFalse(self.wav.exists())
