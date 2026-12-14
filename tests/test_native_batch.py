"""Cross-language manifest, store lock and NumPy reference checks."""
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

from tests import _process

import numpy as np

import airlathe as ep
from airlathe import audio
from airlathe.project import digest
from tests.clap_fixture import build_plugin


ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / "core/target/release" / ("airlathe.exe" if sys.platform == "win32" else "airlathe")


class BatchInteropTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.project = self.root / "score.json"
        self.store = self.root / ".airlathe"

    def cli(self, *args, ok=True):
        env = os.environ.copy()
        env.pop("AIRLATHE_VST3_ADAPTER", None)
        proc = _process.run([CLI, *args], cwd=self.root, env=env, capture_output=True, timeout=20)
        self.assertEqual(proc.returncode, 0 if ok else 1, proc.stderr)
        return json.loads(proc.stdout if ok else proc.stderr)

    def test_processor_discovery_matches_cli(self):
        result = _process.check_output(
            [sys.executable, "-m", "airlathe", "describe", "--section", "processors"],
            cwd=ROOT, timeout=20)
        full = _process.check_output([sys.executable, "-m", "airlathe", "describe"], cwd=ROOT, timeout=20)
        info = self.cli("describe", "--section", "processors")
        self.assertIn("python", info["languages"])
        self.assertTrue(info["archive_playback"])
        self.assertEqual(json.loads(result), info)
        self.assertEqual(json.loads(full)["processors"], info)
        self.assertEqual(ep.describe()["processors"], info)
        self.assertEqual(self.cli("describe")["processors"], info)

    def test_python_and_standalone_can_read_each_others_runs(self):
        p = ep.load(ROOT / "examples/native.json")
        p["metadata"] = {
            "unicode": "caf\u00e9 \U0001d11e", "wide": 2**80 + 1,
            "precision": [1e-5, 1e-7, 1e16, 1e21, 1.0, -0.0, 1.23456789e-5],
            "keys": [{"$serde_json::private::Number": "123"},
                     {"$serde_json::private::RawValue": "123"},
                     {"$serde_json::private::RawValue": [True, 2**90, 0.5], "a": 1}],
        }
        p["attachments"] = {"notes": "notes.md"}
        (self.root / "notes.md").write_text("producer notes")
        self.project.write_text(json.dumps(p).replace("$", r"\u0024"), encoding="utf8")

        native = ep.open_run(self.cli("render", self.project)["manifest"])
        self.assertTrue(native.verify())
        self.assertEqual(ep.load(native.project), p)
        self.assertEqual(native.manifest["snapshot"], digest([p, native.manifest["files"]]))

        run = ep.render(p, root=self.root, store=self.store, fresh=True)
        self.assertEqual(ep.load(run.project), p)
        self.assertTrue(self.cli("verify", run.path)["verified"])
        self.assertEqual(ep.inventory(self.store)["counts"]["runs"], 2)
        for name in ("tone", "out"):
            self.assertEqual(native.manifest["nodes"][name]["sha256"], run.manifest["nodes"][name]["sha256"])
        self.cli("export", run.path, "mix.wav")
        self.assertEqual(audio.read(self.root / "mix.wav")[1].tobytes(), run.audio().tobytes())

    def test_selected_native_branch_never_starts_the_python_host(self):
        from unittest.mock import patch
        from airlathe import _native

        p = ep.load(ROOT / "examples/native.json")
        (self.root / "unused.py").write_text("raise RuntimeError('unselected')")
        p["nodes"]["unused"] = dict(op="python", source="unused.py")
        options = dict(root=self.root, store=self.store, targets=["out"])
        with patch.dict(os.environ, AIRLATHE_MIX="rust"), patch.object(sys, "executable", "missing.exe"):
            run = ep.render(p, **options)
            clip = ep.preview(p, start=17, stop=42, **options)
            self.assertEqual(run.manifest["environment"]["worker_sha256"], ep.sha(_native.WORKER))
            np.testing.assert_array_equal(clip.audio(), run.audio(start=17, stop=42))

    def test_python_collection_lock_blocks_standalone_render(self):
        from airlathe.storage import _locked

        ep.save(ep.load(ROOT / "examples/native.json"), self.project)
        with _locked(self.store, create=True, exclusive=True):
            self.assertIn("busy", self.cli("render", self.project, ok=False)["message"])
        native = ep.open_run(self.cli("render", self.project)["manifest"])
        self.assertTrue(native.verify())

    def test_python_can_recall_state_from_a_standalone_plugin_run(self):
        plugin = self.root / "gain.clap"
        build_plugin(plugin)
        audio.write(self.root / "dry.wav", np.ones((2, 513)), 48000)
        effect = dict(op="plugin", path=str(plugin), inputs={"audio": "dry"}, params={"41": .75})
        p = dict(version=1, rate=48000, frames=513, output="wet",
                 nodes=dict(dry=dict(op="sample", files={"audio": "dry.wav"}), wet=effect))
        ep.save(p, self.project)
        native = ep.open_run(self.cli("render", self.project)["manifest"])
        self.assertTrue(native.verify())
        (self.root / "preset").write_bytes(native.state("wet"))
        del effect["params"]
        effect["files"] = {"state": "preset"}
        recalled = ep.render(p, root=self.root, store=self.store)
        np.testing.assert_array_equal(recalled.audio(), .75)
        np.testing.assert_array_equal(recalled.audio(), native.audio())

    def test_python_worker_preserves_project_nesting_limit(self):
        p = ep.load(ROOT / "examples/native.json")
        p["metadata"] = 'literal brackets [[[[[ and quotes "'
        for _ in range(127):
            p["metadata"] = [p["metadata"]]
        self.assertTrue(ep.render(p, root=self.root, store=self.store).verify())
        p["metadata"] = [p["metadata"]]
        with self.assertRaisesRegex(ValueError, "nesting"):
            ep.validate(p)

    def test_rust_sampler_matches_numpy_and_bounded_preview(self):
        data = np.random.default_rng(819).normal(size=(3, 48001)).astype("<f4")
        audio.write(self.root / "dry.wav", data, 48000)
        frames = 50003
        x = np.arange(frames)
        gain = np.interp(x, [5, 135, 49999], [-.71, .35, .13])
        nodes = {}
        for i, (speed, offset) in enumerate([(1, 0), (-1.93, 50000), (0, 103), (.07, 0), (73.23, 8)]):
            nodes[str(i)] = dict(op="sample", files={"audio": "dry.wav"},
                                 params=dict(speed=speed, offset=offset, start=5),
                                 automation={"gain": dict(mode="linear",
                                                          points=[[5, -.71], [135, .35], [49999, .13]])})
        p = dict(version=1, nodes=nodes, output="0", frames=frames, rate=44100)
        ep.save(p, self.project)
        args = [part for name in nodes for part in ("--target", name)]
        run = ep.open_run(self.cli("render", self.project, *args)["manifest"])
        self.assertTrue(run.verify())
        clip = ep.preview(self.project, start=1097, stop=3870, store=self.store,
                          targets=list(nodes), fresh=True)
        for name, n in nodes.items():
            params = n["params"]
            pos = params["offset"] + (x[5:] - 5).astype(float) * 48000 * params["speed"] / 44100
            expected = np.zeros((3, frames))
            for dest, row in zip(expected, data):
                dest[5:] = np.interp(pos, np.arange(len(row)), row, left=0, right=0)
            expected = (expected * gain).astype("<f4")
            np.testing.assert_array_equal(run.audio(name), expected)
            np.testing.assert_array_equal(clip.audio(name), expected[:, 1097:3870])
