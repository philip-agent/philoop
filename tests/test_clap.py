"""Run all CLAP module calls in disposable processes, even during tests."""
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
COMPILER = shutil.which("gcc") or shutil.which("clang")


@unittest.skipUnless(COMPILER, "Requires gcc or clang for the native CLAP fixture")
class ClapTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.plugin = Path(tmp.name) / "gain.clap"
        subprocess.run(
            [COMPILER, "-std=c11", "-shared", "-fPIC", "-O2", "-o", str(cls.plugin),
             str(Path(__file__).with_name("fixture.clap.c"))],
            timeout=30, check=True,
        )

    def worker(self, script):
        preamble = """
from airlathe.clap import probe, process
import json, sys, unittest, numpy as np
plugin = sys.argv[1]
test = unittest.TestCase()
a = np.array([np.linspace(0, 1, 1031), np.linspace(1, -1, 1031)], dtype=np.float32)
"""
        result = subprocess.run(
            [sys.executable, "-c", preamble + script, str(self.plugin)], cwd=ROOT,
            capture_output=True, text=True, timeout=15,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_probe(self):
        self.worker("""
info = json.loads(json.dumps(probe(plugin), allow_nan=False))
test.assertEqual((info['inputs'], info['outputs']), (2, 2))
test.assertEqual(info['id'], 'org.endpin.gain')
test.assertEqual(info['name'], 'Test gain')
test.assertTrue(info['state'])
gain = info['params']['41']
test.assertEqual([gain[k] for k in ('name','min','max','default','value')], ['Gain',0,2,1,1])
test.assertNotIn('cookie', gain)
""")

    def test_automation_and_state(self):
        self.worker("""
changes = [(512,41,0.5), (511,41,2), (1,41,0), (512,41,1.5), (1030,41,0.25)]
out, saved = process(plugin, 0, a, 48000, changes, None)
expected = a.copy()
expected[:,1:511] = 0
expected[:,511] *= 2
expected[:,512:1030] *= 1.5
expected[:,1030] *= 0.25
np.testing.assert_array_equal(out, expected)
test.assertEqual(len(saved), 8)
recalled, again = process(plugin, 0, a[:,::-1], 48000, [], saved)
np.testing.assert_array_equal(recalled, a[:,::-1]*0.25)
test.assertEqual(saved, again)
""")

    def test_invalid_input(self):
        self.worker("""
with test.assertRaises(ValueError):
    probe(plugin, 1)
for change in [(0,42,0), (-1,41,0), (1031,41,1), (0,41,3), (1,41,float('nan'))]:
    with test.assertRaises(ValueError):
        process(plugin, 0, a, 48000, [change], None)
with test.assertRaises(ValueError):
    process(plugin, 0, a, 48000, [], b'bad')
with test.assertRaises(ValueError):
    process(plugin, 0, a[:1], 48000, [], None)
""")

    def test_preview_falls_back_to_isolated_plugin_and_preserves_state_policy(self):
        import airlathe as ep
        import numpy as np
        from airlathe import audio

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            audio.write(root / "signal.wav", np.ones((2, 1031)), 48000)
            p = dict(version=1, frames=1031, rate=48000, output="wet", nodes={
                "dry": dict(op="sample", files={"audio": "signal.wav"}),
                "wet": dict(op="plugin", path=str(self.plugin), inputs={"audio": "dry"},
                            automation={"41": dict(mode="step", points=[[0, 1], [512, .25]])}),
            })
            options = dict(root=root, store=root / "store")
            plan = ep.plan(p, start=510, stop=514, **options)
            self.assertNotIn("binary_sha256", p["nodes"]["wet"])
            self.assertIsNone(plan["nodes"]["wet"]["key"])
            self.assertEqual(plan["totals"]["full_fallbacks"], ["wet"])
            self.assertEqual(plan["nodes"]["dry"]["span"], [0, 1031])
            base = ep.render(p, retain="targets", **options)
            self.assertTrue(base.verify())
            self.assertEqual(len(base.state("wet")), 8)
            clip = base.audition().preview(p, start=510, stop=514)
            self.assertEqual(clip.manifest["execution"], "isolated")
            np.testing.assert_array_equal(clip.audio(), base.audio()[:, 510:514])
            np.testing.assert_array_equal(clip.audio()[0], [1, 1, .25, .25])
            stats = ep.render(p, retain="metrics", **options)
            self.assertTrue(stats.verify())
            with self.assertRaises(KeyError):
                stats.state("wet")
