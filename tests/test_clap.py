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
from endpin.clap import probe, process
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
