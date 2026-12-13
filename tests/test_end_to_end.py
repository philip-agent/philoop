"""I/O, CLI and end-to-end native isolation checks."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
import wave
from pathlib import Path

import numpy as np
import airlathe as ep
from airlathe import audio


class RuntimeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = self.root / "store"

    def test_floating_point_and_pcm(self):
        path = self.root / "roundtrip.wav"
        t = np.arange(48000)/48000
        a = np.asarray([1.25*np.sin(2*np.pi*f*t) for f in (137, 139, 173, 179)], np.float32)
        audio.write(path, a, 48000)
        rate, x = audio.read(path)
        self.assertEqual(rate, 48000)
        self.assertEqual(audio.compare(a, x), dict(equal=True, peak_error=0., rms_error=0.))
        self.assertGreater(audio.analyze(x, rate)["over"], 0)
        audio.write(path, a, rate, pcm16=True)
        _, pcm = audio.read(path)
        expected = np.clip(a, -1, 32767/32768)
        self.assertLessEqual(audio.compare(expected, pcm)["peak_error"], 1/65536)
        with self.assertRaises(ValueError):
            audio.compare(pcm, pcm[0])
        with self.assertRaises(ValueError):
            audio.write(path, [np.nan], rate)

    def test_pcm24_and_sampling(self):
        path = self.root / "sample.wav"
        with wave.open(str(path), "wb") as wav:
            wav.setparams((1, 3, 24000, 0, "NONE", ""))
            wav.writeframes(b"".join(n.to_bytes(3, "little", signed=True)
                                     for n in [-8388608, 0, 4194304, 8388607]))
        _, a = audio.read(path)
        np.testing.assert_array_equal(a, [[-1, 0, .5, 1-2**-23]])
        node = dict(op="sample", files={"audio":path.name}, params=dict(offset=2, start=1, speed=-1))
        p = dict(version=1, rate=48000, frames=8, nodes={"a":node}, output="a")
        r = ep.render(p, root=self.root, store=self.store)
        np.testing.assert_array_equal(r.audio(), [[0,.5,.25,0,-.5,-1,0,0]])
        for targets in ("a", {"a":1}, [], [False]):
            with self.assertRaises(ValueError):
                ep.validate(p, targets)

    def test_rate_endpoints_and_int_analysis(self):
        a = np.linspace(.5, 1., 48001, dtype=np.float32)
        audio.write(self.root / "exact.wav", a, 48000)
        forward = dict(op="sample", files=dict(audio="exact.wav"))
        reverse = dict(forward, params=dict(offset=48000, speed=-1))
        p = dict(version=1, rate=44100, frames=44101, output="f", nodes=dict(f=forward, r=reverse))
        r = ep.render(p, root=self.root, store=self.store, targets=["f", "r"])
        self.assertEqual(r.audio("f")[0,-1], 1.)
        self.assertEqual(r.audio("r")[0,-1], .5)
        stats = audio.analyze(np.array([-32768], np.int16), 48000)
        self.assertEqual((stats["peak"], stats["over"]), (32768, 1))

    def test_deep_graph(self):
        nodes = {"0": dict(op="python", source="source.py")}
        for i in range(1, 2000):
            nodes[str(i)] = dict(op="mix", inputs={"prev":str(i-1)})
        p = dict(version=1, rate=48000, frames=100, output="1999", nodes=nodes)
        self.assertEqual(ep.validate(p), list(nodes))
        nodes["0"] = dict(op="mix", inputs={"cycle":"1999"})
        with self.assertRaisesRegex(ValueError, "cycle"):
            ep.validate(p)

    def test_helper_source_and_logs(self):
        (self.root/"voice.py").write_text(
            "from __future__ import annotations\nfrom dataclasses import dataclass\n"
            "@dataclass\nclass Voice:\n    frequency: int\n"
            "def process(c):\n    print('synthesis')\n"
            "    return [c.module('lib').amp(Voice(440))] * c.frames")
        helper = self.root / "dsp.py"
        helper.write_text("def amp(voice): return voice.frequency/880")
        node = dict(op="python", source="voice.py", files={"lib":"dsp.py"})
        p = dict(version=1, rate=48000, frames=8, output="a", nodes={"a":node})
        a = ep.render(p, root=self.root, store=self.store)
        self.assertIn("synthesis", a.manifest["log_tail"])
        helper.write_text("def amp(voice): return voice.frequency/440")
        b = ep.render(p, root=self.root, store=self.store)
        np.testing.assert_array_equal(a.audio()*2, b.audio())
        saved = ep.render(a.project, fresh=True, store=self.store)
        np.testing.assert_array_equal(saved.audio(), a.audio())
        saved.manifest["rate"] = 8000
        with self.assertRaises(ValueError):
            saved.verify()

    def test_cli_checkout_and_integrity(self):
        def cli(*args, ok=True):
            proc = subprocess.run([sys.executable, "-m", "airlathe", *args],
                                  capture_output=True, timeout=15)
            self.assertEqual(proc.returncode, 0 if ok else 1, proc.stderr)
            return json.loads(proc.stdout if ok else proc.stderr)
        self.assertIn("schema", cli("describe"))
        project = Path(__file__).resolve().parents[1] / "examples/pulse/project.json"
        run = cli("render", project, "--store", self.store, "--wav", self.root / "a.wav")
        path = run["manifest"]
        self.assertTrue(cli("verify", path)["verified"])
        copy = Path(cli("checkout", path, self.root / "recovered")["project"])
        self.assertEqual(ep.load(copy), ep.load(project))
        self.assertTrue((copy.parent / "sound.py").is_file())
        cli("export", path, self.root / "b.wav")
        self.assertTrue(cli("compare", self.root / "a.wav", self.root / "b.wav")["equal"])
        (Path(run["project"]).parent / "sound.py").write_text("modified")
        self.assertIn("input changed", cli("verify", path, ok=False)["message"])

    @unittest.skipUnless(shutil.which("gcc"), "gcc required for fixture")
    def test_plugin_death_pin_and_recovery(self):
        src = Path(__file__).with_name("fixture.clap.c")
        module = self.root / "gain.clap"
        bad = self.root / "exit.clap"
        for dll, options in [(module, []), (bad, ["-DTEST_WORKER_DEATH"])]:
            subprocess.run(["gcc", "-std=c11", "-shared", "-fPIC", *options, src,
                            "-o", dll], check=True, timeout=30)
        self.assertEqual(len(ep.scan(self.root)), 2)
        info = ep.probe(module)
        original = np.ones((2, 1027), dtype=np.float32)*.25
        audio.write(self.root / "dry.wav", original, 48000)
        effect = dict(op="plugin", path=str(module), binary_sha256=info["binary_sha256"],
                      inputs={"audio":"dry"}, automation={"41":dict(mode="step",
                      points=[[0,.5],[511,0],[512,2],[1026,1]])})
        p = dict(version=1, rate=48000, frames=1027, output="wet",
                 nodes=dict(dry=dict(op="sample", files={"audio":"dry.wav"}), wet=effect))

        def run():
            return ep.render(p, root=self.root, store=self.store)

        good = run()
        expected = original.copy()
        expected[:, :511] *= .5
        expected[:, 511] = 0
        expected[:, 512:1026] *= 2
        np.testing.assert_array_equal(good.audio(), expected)
        effect["path"] = str(bad)
        with self.assertRaisesRegex(ep.WorkerError, "binary changed"):
            run()
        del effect["binary_sha256"]
        with self.assertRaisesRegex(ep.WorkerError, "node wet: worker exit 86"):
            run()
        self.assertEqual(list((self.store / "runs").glob("*.json")), [good.path])
        self.assertTrue(good.verify())
        effect["path"] = str(module)
        again = run()
        self.assertTrue(again.manifest["nodes"]["dry"]["cached"])
        self.assertFalse(again.manifest["nodes"]["wet"]["cached"])
        np.testing.assert_array_equal(again.audio(), expected)
        self.assertEqual(good.state("wet"), again.state("wet"))

    @unittest.skipUnless(os.name == "nt" or sys.platform.startswith("linux"), "no memory limit")
    def test_memory_ceiling(self):
        code = "def process(c):\n import numpy as np\n return np.empty(2**29, dtype='f4')"
        (self.root / "large.py").write_text(code)
        p = dict(version=1, rate=44100, frames=2**29, output="large",
                 nodes=dict(large=dict(op="python", source="large.py")))
        with self.assertRaises(ep.WorkerError):
            ep.render(p, root=self.root, store=self.store, memory_mb=512)
        self.assertFalse((self.store / "runs").exists())
