"""Cross-runtime v1 fixtures, including the CLI with no interpreter on PATH."""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

import airlathe as ep
from airlathe import audio
from airlathe.project import digest


ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / "core/target/release" / ("airlathe.exe" if sys.platform == "win32" else "airlathe")


class NativeBatchTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.project = self.root / "score.json"
        self.store = self.root / ".airlathe"
        self.wav = self.root / "clip.wav"

    def cli(self, *args, ok=True):
        env = dict(os.environ, PATH="", PYTHONPATH="", AIRLATHE_PYTHON="missing-interpreter")
        proc = subprocess.run([CLI, *args], cwd=self.root, env=env, capture_output=True, timeout=20)
        self.assertEqual(proc.returncode, 0 if ok else 1, proc.stderr)
        return json.loads(proc.stdout if ok else proc.stderr)

    def test_native_cli_cross_reads_and_no_interpreter(self):
        project = ep.load(ROOT / "examples/native.json")
        project["metadata"] = {"unicode": "caf\u00e9 \U0001d11e", "wide": 2**80 + 1,
                               "precision": [1e-5, 1e-7, 1e16, 1e21, 1.0, -0.0, 1.23456789e-5]}
        project["attachments"] = {"notes": "notes.md"}
        (self.root / "notes.md").write_text("producer notes")
        ep.save(project, self.project)
        self.assertEqual(self.cli("check", self.project)["order"], ["tone", "out"])
        span = ["--start", "47990", "--stop", "48111"]
        plan = self.cli("plan", self.project, *span)
        self.assertEqual(plan["totals"]["full_fallbacks"], ["tone"])
        self.cli("preview", self.project, *span, "--wav", self.wav)
        self.assertFalse(self.store.exists())
        clip = audio.read(self.wav)[1]
        r = self.cli("render", self.project)
        self.assertEqual(r["snapshot"], digest([project, r["files"]]))
        native = ep.open_run(r["manifest"])
        self.assertTrue(native.verify())
        self.assertEqual(ep.load(native.project), project)
        self.assertEqual(clip.tobytes(), native.audio(start=47990, stop=48111).tobytes())
        self.assertTrue(all(n["cached"] for n in self.cli("render", self.project)["nodes"].values()))
        self.assertEqual(self.cli("plan", self.project, *span)["totals"]["compute_frames"], 0)
        run = ep.render(self.project, store=self.store, fresh=True)
        self.assertTrue(self.cli("verify", run.path)["verified"])
        self.assertEqual(ep.inventory(self.store)["counts"]["runs"], 3)
        for name in ("tone", "out"):
            self.assertEqual(r["nodes"][name]["sha256"], run.manifest["nodes"][name]["sha256"])
        self.cli("export", run.path, "mix.wav")
        self.assertEqual(audio.read(self.root / "mix.wav")[1].tobytes(), run.audio().tobytes())
        self.cli("export", run.path, "mix.wav", ok=False)
        chunk = native.manifest["nodes"]["out"]["chunks"]["hashes"][0]
        (self.store / "chunks" / chunk).write_bytes(b"changed")
        self.assertIn("corrupt", self.cli("verify", native.path, ok=False)["message"])

    def test_node_names_survive_graph_replacement_and_cli_options(self):
        from airlathe import transport

        def control(name, value):
            return dict(nodes={name:dict(op="control", value=value)}, outputs=[name])

        graph = control("$serde_json::private::Number", .5)
        replacement = control("$serde_json::private::RawValue", -.25)
        edits = [dict(op="replace", graph=replacement, frame=2, fade=0)]
        p = dict(version=1, rate=48000, frames=4, output="--pretty",
                 nodes={"--pretty": dict(op="patch", graph=graph, edits=edits)})
        ep.save(p, self.root / "--pretty")
        run = self.cli("render", "--pretty", "--target", "--pretty", "--pretty")
        self.cli("export", run["manifest"], "mix.wav", "--node", "--pretty", "--pretty")
        expected = [[.5, .5, -.25, -.25]]
        np.testing.assert_array_equal(audio.read(self.root / "mix.wav")[1], expected)
        req = dict(graph=graph, edits=edits, rate=48000, frames=4, output=str(self.wav))
        subprocess.run([transport.BINARY, "process"], input=json.dumps(req).encode(),
                       capture_output=True, check=True, timeout=10)
        np.testing.assert_array_equal(audio.read(self.wav)[1], expected)

    def test_worker_envelope_does_not_reduce_project_nesting_limit(self):
        p = ep.load(ROOT / "examples/native.json")
        p["metadata"] = 'literal brackets [[[[[ and quotes "'
        for _ in range(127):
            p["metadata"] = [p["metadata"]]
        ep.save(p, self.project)
        self.assertEqual(self.cli("check", self.project)["order"], ep.validate(p))
        r = self.cli("render", self.project, "--timeout", "10")
        self.assertEqual(ep.load(ep.open_run(r["manifest"]).project), p)
        self.assertTrue(ep.render(p, root=self.root, store=self.store).verify())
        p["metadata"] = [p["metadata"]]
        self.project.write_text(json.dumps(p))
        with self.assertRaisesRegex(ValueError, "nesting"):
            ep.validate(p)
        self.assertIn("nesting", self.cli("check", self.project, ok=False)["message"])

    def test_private_json_keys_are_ordinary_data(self):
        p = ep.load(ROOT / "examples/native.json")
        p["metadata"] = [{"$serde_json::private::Number": "123"},
                         {"$serde_json::private::RawValue": "123"},
                         {"$serde_json::private::RawValue": [True, 2**90, 0.5], "a": 1}]
        self.project.write_text(json.dumps(p).replace("$", r"\u0024"), encoding="utf8")
        native = ep.open_run(self.cli("render", self.project)["manifest"])
        self.assertEqual(ep.load(native.project), p)
        self.assertTrue(native.verify())
        self.assertEqual(native.manifest["snapshot"], digest([p, {}]))
        run = ep.render(p, root=self.root, store=self.store)
        self.assertEqual(ep.load(run.project), p)
        self.assertTrue(self.cli("verify", run.path)["verified"])

    def test_controls_must_fit_f64_while_custom_payloads_can_use_wide_integers(self):
        huge = 10**400
        p = dict(version=1, rate=48000, frames=8, output="x",
                 nodes={"x": dict(op="python", source="custom.py", params={"big": huge},
                                  events=[dict(frame=0, big=huge)])})
        self.assertEqual(ep.validate(p), ["x"])
        p["nodes"]["x"] = dict(op="sample", files={"audio": "x.wav"})
        for key in ("speed", "gain"):
            p["nodes"]["x"]["params"] = {key: huge}
            with self.assertRaises(ValueError):
                ep.validate(p)
        p["nodes"]["x"]["params"] = {}
        p["nodes"]["bus"] = dict(op="mix", inputs={"a":"x"}, params={"a": huge})
        with self.assertRaises(ValueError):
            ep.validate(p)

    def test_selected_native_target_never_executes_python(self):
        (self.root / "custom.py").write_text("raise AssertionError('not requested')")
        p = ep.load(ROOT / "examples/native.json")
        p["nodes"]["external"] = {"op": "python", "source": "custom.py"}
        p["output"] = "external"
        ep.save(p, self.project)
        self.assertIn("Python", self.cli("render", self.project, ok=False)["message"])
        self.assertFalse(self.store.exists())
        run = self.cli("render", self.project, "--target", "out", "--retain", "targets")
        self.assertTrue(ep.open_run(run["manifest"]).verify())
        self.assertNotIn("external", run["nodes"])
        p["nodes"]["external"]["inputs"] = {"loop": "external"}
        self.project.write_text(json.dumps(p))
        self.assertIn("cycle", self.cli("check", self.project, "--target", "tone", ok=False)["message"])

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

    @unittest.skipUnless(shutil.which("gcc"), "gcc required for CLAP fixture")
    def test_native_clap_and_initial_state(self):
        plugin = self.root / "gain.clap"
        subprocess.run(["gcc", "-std=c11", "-shared", "-fPIC", "-O2", "-DTEST_WORKER_OUTPUT",
                        ROOT / "tests/fixture.clap.c", "-o", plugin], check=True, timeout=30)
        audio.write(self.root / "dry.wav", np.ones((2, 1031)), 48000)
        effect = dict(op="plugin", path=str(plugin), inputs={"audio": "dry"},
                      automation={"41": dict(mode="step", points=[[2, .25], [511, 1.5], [513, .75]])})
        p = dict(version=1, rate=48000, frames=1031, output="wet",
                 nodes=dict(dry=dict(op="sample", files={"audio": "dry.wav"}), wet=effect))
        ep.save(p, self.project)
        native = ep.open_run(self.cli("render", self.project)["manifest"])
        self.assertTrue(native.verify())
        np.testing.assert_array_equal(native.audio()[0, [0, 511, 512, 513]], [.25, 1.5, 1.5, .75])
        (self.root / "preset").write_bytes(native.state("wet"))
        del effect["automation"]
        effect["files"] = {"state": "preset"}
        ep.save(p, self.project)
        restored = ep.open_run(self.cli("render", self.project)["manifest"])
        np.testing.assert_array_equal(restored.audio(), .75)
        # A plugin can terminate its host, including before returning a result.
        # No manifest should be visible for the interrupted job.
        plugin = self.root / "crash.clap"
        subprocess.run(["gcc", "-std=c11", "-shared", "-fPIC", "-DTEST_WORKER_DEATH",
                        ROOT / "tests/fixture.clap.c", "-o", plugin], check=True, timeout=30)
        del effect["files"]
        effect["path"] = str(plugin)
        ep.save(p, self.project)
        result = self.cli("render", self.project, ok=False)
        self.assertIn("worker exited", result["message"])
        self.assertEqual(ep.inventory(self.store)["counts"]["runs"], 2)

    def test_standalone_worker_timeout_and_store_lock(self):
        from airlathe.storage import _locked
        ep.save(ep.load(ROOT / "examples/native.json"), self.project)
        with _locked(self.store, create=True, exclusive=True):
            self.assertIn("busy", self.cli("render", self.project, ok=False)["message"])
        result = self.cli("render", self.project, "--timeout", "0.000001", ok=False)
        self.assertIn("exceeded", result["message"])
        self.assertFalse((self.store / "runs").exists())
        result = self.cli("render", self.project, "--timeout", "10")
        self.assertTrue(ep.open_run(result["manifest"]).verify())
        self.assertEqual(ep.inventory(self.store)["counts"]["runs"], 1)
