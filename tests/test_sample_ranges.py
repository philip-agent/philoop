"""Python WAV I/O and independent NumPy references for the windowed sampler."""
import struct
import tempfile
import unittest
from fractions import Fraction
from pathlib import Path

import numpy as np

from airlathe import _native, audio


def reference(params, rate, source_rate, a, gain):
    start = params.get("start", 0)
    out = np.zeros((len(a), len(gain)))
    if start < len(gain):
        offset = params.get("offset", 0)
        x = offset + np.arange(len(gain) - start, dtype=float) * source_rate * params.get("speed", 1) / rate
        eps = 4 * np.spacing(float(max(a.shape[1], offset)))
        x[np.abs(x) <= eps] = 0
        x[np.abs(x - (a.shape[1] - 1)) <= eps] = a.shape[1] - 1
        for i, src in enumerate(a):
            out[i, start:] = np.interp(x, np.arange(a.shape[1]), src, left=0, right=0)
    return out * gain


def sample(path, params, rate, start, stop, gain):
    # Exercise the same Rust planner and WAV reader used by audition sessions.
    node = dict(op="sample", files={"audio": path.name}, params=params)
    node["automation"] = dict(gain=dict(mode="linear",
                                        points=[[0, gain[0]], [len(gain)-1, gain[-1]]]))
    p = dict(version=1, nodes={"x": node}, output="x", frames=len(gain), rate=rate)
    with tempfile.TemporaryDirectory() as tmp:
        _native.invoke(dict(action="pinned", hashes={}, pinned={}, job=tmp, project=p,
                            root=str(path.parent), destination=tmp, start=start,
                            stop=stop, environment={}))
        return np.load(Path(tmp) / "0.npy", allow_pickle=False)


class SampleRangeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "signal.wav"

    def test_multiblock_strided_arrays(self):
        data = np.random.default_rng(34).normal(size=(3, 190000)).astype("f4")[:, ::-2]
        audio.write(self.path, data, 44100)
        self.assertEqual(audio.info(self.path),
                         dict(rate=44100, frames=95000, channels=3, bytes_per_frame=12))
        rate, window = audio.read(self.path, start=13, stop=94998)
        self.assertEqual(rate, 44100)
        self.assertEqual(window.dtype, np.float32)
        np.testing.assert_array_equal(window, data[:, 13:94998])

    def test_pcm16_saturates_float16_without_rounding_the_clamp(self):
        # The positive i16 limit rounds up to 32768 in float16.
        data = np.array([-1.5, -1, 1, 1.5], dtype="f2")
        audio.write(self.path, data, 44100, pcm16=True)
        expected = np.array([[-32768, -32768, 32767, 32767]], dtype="f4") / 32768
        np.testing.assert_array_equal(audio.read(self.path)[1], expected)

    def test_invalid_ranges_and_nonfinite_data(self):
        audio.write(self.path, np.ones(32), 8000)
        for start, stop in ((-1, 5), (True, 5), (1, 1), (3, 2), (0, 33), (0, 1.5)):
            with self.assertRaises(ValueError):
                audio.read(self.path, start=start, stop=stop)
        with self.path.open("r+b") as f:
            f.seek(-4, 2)
            f.write(struct.pack("<f", float("nan")))
        self.assertEqual(audio.info(self.path)["frames"], 32)
        np.testing.assert_array_equal(audio.read(self.path, stop=31)[1], np.ones((1, 31)))
        with self.assertRaisesRegex(ValueError, "nonfinite"):
            audio.read(self.path, start=31)

    def test_ranges_are_bit_exact_across_tiles_and_rate_endpoints(self):
        a = np.random.default_rng(81).normal(size=(3, 96001)).astype("f4")
        audio.write(self.path, a, 48000)
        rate, frames = 44100, 100031
        gain = np.linspace(-.79, .65, frames)
        for speed, offset in ((1, 0), (-1, 96000), (0, 3), (.71, 9), (-1.93, 101000),
                              (3.125, 600), (.03, 0), (0, 96001)):
            with self.subTest(speed=speed, offset=offset):
                params = dict(start=71, offset=offset, speed=speed)
                expected = reference(params, rate, 48000, a, gain)
                for start, stop in ((0, frames), (0, 33), (50, 73), (93, 536),
                                    (64000, 88300), (88300, frames), (88271, 88272)):
                    out = sample(self.path, params, rate, start, stop, gain)
                    self.assertTrue(out.tobytes() == expected[:, start:stop].astype("<f4").tobytes(), (start, stop))

    def test_measurements_preserve_numpy_precision(self):
        for dtype in ("f4", "f8", ">f8", "i2"):
            a = np.random.default_rng(27).normal(size=(4001, 2)).astype(dtype).T
            b = a.astype("f8") + 2**-44
            stats = audio.analyze(a, 44100)
            square = np.square(a, dtype="f8").mean(axis=1)
            self.assertEqual(stats["peak"], np.abs(a).max())
            self.assertEqual(stats["over"], (np.abs(a) > 1).sum())
            np.testing.assert_allclose(stats["rms_channels"], square**.5)
            np.testing.assert_allclose(stats["dc"], a.mean(axis=1, dtype="f8"))
            expected = np.mean(a[0].astype("f8") * a[1]) / np.sqrt(square.prod())
            self.assertAlmostEqual(stats["lr_cosine"], expected)
            diff = audio.compare(a, b)
            self.assertFalse(diff["equal"])
            self.assertEqual(diff["peak_error"], np.abs(a-b).max())
            self.assertAlmostEqual(diff["rms_error"], np.mean((a-b)**2)**.5, places=24)
        self.assertFalse(audio.compare([2**53], [2**53+1])["equal"])
        rate = Fraction(48000000, 1001)
        stats = audio.analyze([0, 1], rate)
        self.assertEqual((stats["rate"], stats["seconds"]), (rate, 2 / rate))

    def test_fast_reverse_across_source_tiles(self):
        a = np.random.default_rng(46).normal(size=(2, 480001)).astype("f4")
        audio.write(self.path, a, 48000)
        gain = np.ones(541)
        params = dict(speed=-991.35, offset=480000)
        expected = reference(params, 48000, 48000, a, gain)
        out = sample(self.path, params, 48000, 0, 541, gain)
        self.assertEqual(out.tobytes(), expected.astype("<f4").tobytes())
