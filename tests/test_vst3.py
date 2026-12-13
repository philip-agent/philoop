"""The native VST3 tests use an explicitly supplied, trusted Voxengo MSED installation."""

import ctypes
import os
from pathlib import Path
import tempfile
import unittest

import numpy as np

import airlathe as ep
from airlathe import audio, vst3


class AdapterTests(unittest.TestCase):
    def test_abi_sizes(self):
        if ctypes.sizeof(ctypes.c_void_p) == 8:
            self.assertEqual(ctypes.sizeof(vst3._Result), 520)
            self.assertEqual(ctypes.sizeof(vst3._Parameter), 544)
            self.assertEqual(ctypes.sizeof(vst3._Change), 16)

    def test_steps(self):
        events = vst3._events([(512, 9, 0.25), (1, 7, 1), (0, 0, 0),
                               (511, 9, 0.5), (512, 9, 0.75), (512, 8, 0.25)], 513)
        self.assertEqual([(e.frame, e.id, e.value) for e in events],
                         [(0, 0, 0), (1, 7, 1), (511, 9, 0.5),
                          (512, 8, 0.25), (512, 9, 0.75)])
        for bad in [(-1, 0, 0), (513, 0, 0), (1, -1, 0), (1, 2**32, 0),
                    (1, 0, -0.1), (1, 0, 1.01), (1, 0, float("nan"))]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                vst3._events([bad], 513)

    @unittest.skipUnless(vst3.available(), "Build the optional VST3 host first")
    def test_invalid_module(self):
        with tempfile.TemporaryDirectory() as directory:
            module = Path(directory) / "empty.vst3"
            module.write_bytes(b"")
            with self.assertRaisesRegex(ep.WorkerError, "Unable to load x64 VST3"):
                ep.probe(module)


@unittest.skipUnless(os.environ.get("AIRLATHE_MSED_VST3"), "Set AIRLATHE_MSED_VST3 for the MSED test")
class MsedTests(unittest.TestCase):
    def test_round_trip(self):
        info = ep.probe(os.environ["AIRLATHE_MSED_VST3"])
        self.assertEqual((info["name"], info["inputs"], info["outputs"]), ("MSED", 2, 2))
        self.assertTrue(info["state"])
        mid = next(k for k, p in info["params"].items() if p["name"] == "MidMute")
        self.assertEqual((info["params"][mid]["min"], info["params"][mid]["max"]), (0, 1))
        with self.assertRaisesRegex(ep.WorkerError, "class index"):
            ep.probe(info["path"], info["count"])

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            signal = np.full((2, 96035), 0.25, dtype=np.float32)
            audio.write(root / "mid.wav", signal, 48000)
            effect = dict(op="plugin", path=info["path"], binary_sha256=info["binary_sha256"],
                          inputs={"audio": "dry"}, automation={
                              mid: dict(mode="step", points=[[0, 0], [48007, 1]])})
            project = dict(version=1, rate=48000, frames=signal.shape[1], output="effect",
                           nodes=dict(dry=dict(op="sample", files=dict(audio="mid.wav")), effect=effect))
            run = ep.render(project, root=root, store=root / "store")
            output = run.audio().copy()
            # MSED smooths this switch. The first audible difference can lag the event.
            np.testing.assert_allclose(output[:, :48007], signal[:, :48007], atol=1e-6)
            np.testing.assert_allclose(output[:, 50000:], 0, atol=1e-6)
            saved = run.state("effect")
            self.assertTrue(saved)
            (root / "mid.state").write_bytes(saved)
            del effect["automation"]
            effect["files"] = {"state": "mid.state"}
            restored = ep.render(project, root=root, store=root / "store", fresh=True)
            np.testing.assert_allclose(restored.audio().copy(), 0, atol=1e-6)
            effect["params"] = {"4294967295": 1}
            with self.assertRaisesRegex(ep.WorkerError, "Unknown or read-only"):
                ep.render(project, root=root, store=root / "store")
