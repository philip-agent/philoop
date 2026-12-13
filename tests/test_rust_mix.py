"""The optional native mix must null against the original float64 bus."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np

import airlathe as ep
from airlathe import _mix, audio
from airlathe.engine import Context
from airlathe.project import sha


NATIVE = _mix.LIBRARY.is_file()
MODES = ("numpy", "rust") if NATIVE else ("numpy",)


def context(inputs, **node):
    frames = next(iter(inputs.values())).shape[1]
    return Context("bus", node, inputs, Path("."), 48000, frames, 42)


def mixer(mode):
    with patch.dict(os.environ, AIRLATHE_MIX=mode):
        return _mix.Mixer()


class MixTests(unittest.TestCase):
    def test_discovery_is_safe_with_or_without_a_build(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(_mix.C, "CDLL") as load:
            for present in (False, True):
                path = Path(__file__) if present else Path(tmp) / "absent"
                for mode, expected in (("auto", "rust" if present else "numpy"),
                                       ("numpy", "numpy"), ("rust", "rust" if present else None)):
                    with self.subTest(mode=mode, present=present), patch.object(_mix, "LIBRARY", path), \
                            patch.dict(os.environ, AIRLATHE_MIX=mode):
                        transport = ep.describe()["transport"]
                        self.assertEqual(transport["mixer"], expected)
                        self.assertEqual(transport["mixer_requested"], mode)
                        self.assertIs(transport["mixer_library_present"], present)
            load.assert_not_called()

    def test_invalid_selection_preserves_discovery_and_cli_schema(self):
        mode = "private-unrecognized-value"
        with patch.dict(os.environ, AIRLATHE_MIX=mode):
            info = ep.describe()
            self.assertIsNone(info["transport"]["mixer"])
            self.assertEqual(info["transport"]["mixer_requested"], "invalid")
            self.assertNotIn(mode, json.dumps(info))
            schema = subprocess.check_output(
                [sys.executable, "-B", "-m", "airlathe", "describe", "--section", "schema"],
                cwd=Path(__file__).resolve().parents[1])
            self.assertEqual(json.loads(schema), info["schema"])

    def test_selection_with_and_without_a_build(self):
        with patch.dict(os.environ, AIRLATHE_MIX="auto"):
            self.assertEqual(_mix.backend(), "rust" if NATIVE else "numpy")
            with tempfile.TemporaryDirectory() as tmp, patch.object(_mix, "LIBRARY", Path(tmp) / "absent"):
                self.assertEqual(_mix.Mixer().identity, {"backend": "numpy"})
                with self.assertRaises(FileNotFoundError):
                    mixer("rust")
            with self.assertRaises(ValueError):
                mixer("other")

    def test_float64_null_with_automation_and_mono_broadcast(self):
        rng = np.random.default_rng(608)
        for width in (1, 2, 9):
            inputs = {k: rng.normal(size=(n, 517)).astype(np.float32)
                      for k, n in (("mono", 1), ("ramp", width), ("dry", width), ("step", 1))}
            c = context(inputs, params={"mono": -.123456789, "step": 42}, automation={
                "ramp": {"mode": "linear", "points": [[3, .125], [200, -.8], [510, .5]]},
                "step": {"mode": "step", "points": [[0, 0], [7, .3333333333], [411, -1]]},
            })
            reference = np.zeros((width, c.frames), dtype=np.float64)
            for port, src in sorted(inputs.items()):
                reference += src * c.curve(port, 1)
            for mode in MODES:
                with self.subTest(mode=mode, width=width):
                    result = mixer(mode)(c)
                    self.assertEqual(result.dtype, np.float64)
                    self.assertEqual(result.tobytes(), reference.tobytes())

    def test_constant_gains_skip_curves_and_accumulate_in_port_order(self):
        # Insertion order would lose the small term to rounding.
        x = np.ones((1, 31), dtype=np.float32)
        c = context({"b": x, "c": x, "a": x}, params={"a": 2**60, "b": -(2**60)})
        with patch.object(c, "curve", side_effect=AssertionError("constant allocated a curve")):
            for mode in MODES:
                np.testing.assert_array_equal(mixer(mode)(c), x)

    def test_invalid_shapes(self):
        for mode in MODES:
            for shape in ((3, 31), (2, 30)):
                c = context({"a": np.zeros((2, 31)), "b": np.zeros(shape)})
                with self.assertRaises(ValueError):
                    mixer(mode)(c)

    @unittest.skipUnless(NATIVE, "build airlathe-core in release mode to exercise Rust")
    def test_abi_rejects_null_overflow_and_aliasing(self):
        add = mixer("rust").add
        src = np.ones((1, 8), np.float32)
        out = np.zeros((2, 8), np.float64)
        x, y = src.ctypes.data, out.ctypes.data
        for args in ((None, 1, 8, 1, None, y, 2), (x, 1, 8, 1, None, None, 2),
                     (x, 1, 2**63, 1, None, y, 2), (x, 1, 8, 1, y, y, 2),
                     (y, 1, 8, 1, None, y, 2), (x, 1, 8, 1, None, y + 1, 2)):
            self.assertNotEqual(add(*args), 0)
        np.testing.assert_array_equal(out, 0)

    @unittest.skipUnless(NATIVE, "build airlathe-core in release mode to exercise Rust")
    def test_worker_cache_and_replay(self):
        project = dict(version=1, frames=119, rate=48000, output="bus", nodes={
            "input": dict(op="sample", files={"audio": "in.wav"}),
            "bus": dict(op="mix", inputs={"a": "input", "b": "input"}, params={"a": .2},
                        automation={"b": {"mode": "step", "points": [[0, 1], [16, -.333]]}}),
        })
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            audio.write(root / "in.wav", np.linspace(-1, 1, 357).reshape(3, 119), 48000)

            def render(mode):
                with patch.dict(os.environ, AIRLATHE_MIX=mode):
                    return ep.render(project, root=root, store=root / "store")

            baseline, native, again = render("numpy"), render("rust"), render("auto")
            self.assertEqual(baseline.audio().tobytes(), native.audio().tobytes())
            self.assertEqual(baseline.manifest["environment"]["mix"], {"backend": "numpy"})
            self.assertEqual(native.manifest["environment"]["mix"],
                             {"backend": "rust", "sha256": sha(_mix.LIBRARY)})
            self.assertFalse(native.manifest["nodes"]["bus"]["cached"])
            self.assertTrue(again.manifest["nodes"]["bus"]["cached"])
            self.assertTrue(again.verify())
