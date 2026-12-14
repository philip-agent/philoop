"""Insert worker protocol, persistent processor state and Batch equivalence."""

import json
import sys
import tempfile
import unittest
from pathlib import Path

from tests import _process

import numpy as np

import airlathe as ep
from airlathe import audio
from airlathe.monitor import monitor_project, pin_effects
from tests.clap_fixture import build_plugin


WORKER = Path(ep.__file__).resolve().with_name("_monitor.py")

PROCESSOR = """
import os
print("loaded processor")
os.write(1, b"native diagnostic")

def process(c):
    x = c.inputs["audio"]
    assert not x.flags.writeable and c.future["audio"].shape[1] == 0
    assert int.from_bytes(c.state, "little") == c.start
    assert c.memo.setdefault("next", c.start) == c.start
    c.memo["next"] = c.stop
    y = x * c.curve("gain")
    for e in c.events:
        assert c.start <= e["frame"] < c.stop
        y[:, e["frame"] - c.start] = e["value"]
    return y, c.stop.to_bytes(8, "little")
"""


class MonitorTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "gain.py").write_text(PROCESSOR, encoding="utf8")
        self.effect = dict(op="python", source="gain.py", capabilities={"block": 512},
                           automation={"gain": dict(mode="linear", points=[[0, .5], [1024, .25]])},
                           events=[{"frame": 511, "value": 1}, {"frame": 512, "value": .5}])
        self.x = np.random.default_rng(11).uniform(-.1, .1, size=(2, 1031)).astype("<f4")
        self.config = dict(rate=48000, channels=2, frames=1031, chain=[self.effect],
                           root=str(self.root))

    def worker(self, raw=None):
        if raw is None:
            raw = self.x.T.tobytes()
        return _process.run([sys.executable, "-P", str(WORKER)], cwd=self.root,
                              input=json.dumps(self.config).encode() + b"\n" + raw,
                              capture_output=True, timeout=15)

    def check_batch(self):
        result = self.worker()
        self.assertEqual(result.returncode, 0, result.stderr)
        audio.write(self.root / "dry.wav", self.x, 48000)
        p = monitor_project(self.config)
        out = ep.render(p, root=self.root, store=self.root / "store", fresh=True).audio()
        self.assertEqual(result.stdout, b"ready\n" + out.T.tobytes())
        return out

    def test_stateful_chain_last_partial_and_stdout_isolation(self):
        self.config["chain"].append(dict(self.effect, automation={}, events=[], params={"gain": .25}))
        out = self.check_batch()
        self.assertEqual(out[0, 511], .25)
        self.assertEqual(out[0, 512], .125)
        self.assertEqual(out[0, -1], self.x[0, -1] / 16)
        self.assertNotIn("inputs", self.effect)
        self.assertNotIn("channels", self.effect["capabilities"])

    def test_v1_monitor_imports_match_batch(self):
        (self.root / "gain.py").write_text(
            "from endpin import audio, midi\n"
            "import airlathe\n"
            "assert audio is airlathe.audio and midi is airlathe.midi\n" + PROCESSOR)
        self.check_batch()

    def test_double_digit_inserts_stay_in_chain_order(self):
        unity = dict(self.effect, automation={}, events=[], params={"gain": 1})
        self.config["chain"] = [unity] * 10
        self.config["chain"][1] = dict(unity, events=[{"frame": 0, "value": 1}])
        self.config["chain"][9] = dict(unity, params={"gain": .25})
        self.assertEqual(self.check_batch()[0, 0], .25)

    def test_next_insert_does_not_freeze_upstream_scratch(self):
        (self.root / "scratch.py").write_text(
            "import numpy as np\n"
            "def process(c):\n"
            "    buf = c.memo.setdefault('scratch', np.empty((2, 512), dtype='f4'))\n"
            "    buf[:, :c.frames] = c.inputs['audio']\n"
            "    return buf[:, :c.frames], b''\n")
        self.config["chain"].insert(0, dict(op="python", source="scratch.py", capabilities={"block": 512}))
        self.check_batch()

    def test_saved_python_inputs_survive_later_native_blocks(self):
        (self.root / "gain.py").write_text(
            "def process(c):\n"
            "    first = c.memo.setdefault('first', c.inputs['audio'])\n"
            "    assert not first.flags.writeable\n"
            "    return first[:, :c.frames], b''\n")
        result = self.check_batch()
        np.testing.assert_array_equal(result[:, 512:1024], self.x[:, :512])
        np.testing.assert_array_equal(result[:, 1024:], self.x[:, :7])

    def test_native_state_and_automation_span_callbacks(self):
        plugin = self.root / "gain.clap"
        build_plugin(plugin)
        (self.root / "preset").write_bytes(np.array([.5], dtype="f8").tobytes())
        effect = dict(op="plugin", path=str(plugin), files={"state": "preset"})
        self.config["chain"] = pin_effects([self.effect, effect])
        self.assertNotIn("binary_sha256", effect)
        self.assertEqual(self.check_batch()[0, 511], .5)
        wet = self.config["chain"][-1]
        wet["automation"] = {"41": dict(mode="step", points=[[511, .25], [512, 2], [1030, 0]])}
        out = self.check_batch()
        np.testing.assert_array_equal(out[0, [511, 512, 1030]], [.25, 1, 0])
        wet["binary_sha256"] = "0" * 64
        result = self.worker()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"plugin binary changed", result.stderr)

    def test_invalid_specs_cannot_be_silently_reinterpreted(self):
        for change in (dict(inputs={"audio": "wrong"}), dict(op="sample"),
                       dict(capabilities={}), dict(capabilities={"block": 256}),
                       dict(capabilities={"block": 512, "lookahead": 1}),
                       dict(capabilities={"block": 512, "channels": 1})):
            with self.subTest(change=change), self.assertRaises(ValueError):
                monitor_project(dict(self.config, chain=[dict(self.effect, **change)]))
        self.config["chain"][0]["source"] = "missing.py"
        result = self.worker()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b"")

    def test_clean_stop_bad_block_and_nonfinite_output(self):
        self.assertEqual(self.worker(b"").returncode, 0)
        self.assertNotEqual(self.worker(b"short").returncode, 0)
        for output in ("x * float('nan')", "x[:1]"):
            with self.subTest(output=output):
                (self.root / "gain.py").write_text(
                    f"def process(c):\n    x = c.inputs['audio']\n    return {output}, b''\n")
                result = self.worker()
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, b"ready\n")
