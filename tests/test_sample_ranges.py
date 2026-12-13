"""Windowed sampler checks against the original full-duration calculation."""
import io
import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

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


def sample(path, params, rate, start, stop, gain, *, span=False):
    # Exercise the same Rust planner and WAV reader used by audition sessions.
    frames = max(stop, len(gain))
    node = dict(op="sample", files={"audio": path.name}, params=params)
    if len(gain) > 1:
        node["automation"] = dict(gain=dict(mode="linear",
                                            points=[[0, gain[0]], [len(gain)-1, gain[-1]]]))
    p = dict(version=1, nodes={"x": node}, output="x", frames=frames, rate=rate)
    with tempfile.TemporaryDirectory() as tmp:
        result = _native.invoke(dict(action="pinned", hashes={}, pinned={}, job=tmp, project=p,
                                     root=str(path.parent), destination=tmp, start=start,
                                     stop=stop, environment={}))
        if span:
            return tuple(result["plan"]["nodes"]["x"]["source_span"])
        return np.load(Path(tmp) / "0.npy", allow_pickle=False)


def riff(*chunks):
    content = bytearray(b"WAVE")
    for name, buf in chunks:
        content.extend(struct.pack("<4sI", name, len(buf)))
        content.extend(buf)
        if len(buf) % 2:
            content.append(0)
    return struct.pack("<4sI", b"RIFF", len(content)) + content


class SampleRangeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "signal.wav"

    def test_half_open_ranges_for_all_supported_formats(self):
        for tag, bits in ((1, 8), (1, 16), (1, 24), (1, 32), (3, 32), (3, 64)):
            with self.subTest(tag=tag, bits=bits):
                width = bits // 8
                data = np.array([-.5, .25, -.25, 0, .5, -.75], dtype=float)
                if tag == 3:
                    packed = data.astype(f"<f{width}").tobytes()
                elif bits == 8:
                    packed = (128 + data * 128).astype("u1").tobytes()
                else:
                    packed = b"".join(int(v * 2**(bits-1)).to_bytes(width, "little", signed=True)
                                      for v in data)
                fmt = struct.pack("<HHIIHH", tag, 2, 8000, 16000*width, 2*width, bits)
                self.path.write_bytes(riff((b"JUNK", b"abc"), (b"data", packed), (b"fmt ", fmt)))
                self.assertEqual(audio.info(self.path),
                                 dict(rate=8000, frames=3, channels=2, bytes_per_frame=2*width))
                rate, a = audio.read(self.path, start=1, stop=3)
                self.assertEqual(rate, 8000)
                self.assertEqual(a.dtype, np.float32)
                np.testing.assert_array_equal(a, data.reshape(-1, 2).T[:, 1:3])
                np.testing.assert_array_equal(sample(self.path, {}, rate, 1, 3, []), a)

    def test_extensible_wav_and_malformed_headers(self):
        ext = struct.pack("<HHIIHHHHII", 65534, 1, 8000, 32000, 4, 32, 22, 32, 0, 3)
        ext += bytes.fromhex("00001000800000aa00389b71")
        data = (b"data", struct.pack("<f", -.375))
        valid = riff((b"fmt ", ext), data)
        self.path.write_bytes(valid)
        np.testing.assert_array_equal(audio.read(self.path)[1], [[-.375]])
        for broken in (valid[:-1], valid[:16], riff((b"fmt ", ext[:16]), data),
                       riff((b"fmt ", ext[:-1] + b"X"), data), riff((b"fmt ", b"abc"), data),
                       riff((b"fmt ", ext), (b"data", b"\x00")),
                       valid[:16] + struct.pack("<I", 0xffffffff) + valid[20:]):
            self.path.write_bytes(broken)
            with self.assertRaises(ValueError):
                audio.info(self.path)
            with self.assertRaises(ValueError):
                sample(self.path, {}, 8000, 0, 1, [])

    def test_invalid_ranges_and_nonfinite_data(self):
        audio.write(self.path, np.ones(32), 8000)
        for start, stop in ((-1, 5), (True, 5), (1, 1), (3, 2), (0, 33), (0, 1.5)):
            with self.assertRaises(ValueError):
                audio.read(self.path, start=start, stop=stop)
        with self.path.open("r+b") as f:
            f.seek(-4, 2)
            f.write(struct.pack("<f", float("nan")))
        with self.assertRaisesRegex(ValueError, "nonfinite"):
            audio.read(self.path, start=31)

    def test_strides_across_wav_boundaries_skip_invalid_samples(self):
        audio.write(self.path, np.array([1., 2.]), 8000)
        self.path.write_bytes(self.path.read_bytes()[:-4] + struct.pack("<f", float("nan")))
        for params, expected in [({"speed": 2}, [1, 0]),
                                 ({"offset": 2, "speed": -2}, [0, 1]),
                                 ({"offset": 2, "speed": -3}, [0, 0])]:
            np.testing.assert_array_equal(sample(self.path, params, 8000, 0, 2, []), [expected])
        with self.assertRaisesRegex(ValueError, "nonfinite"):
            sample(self.path, {"speed": .5}, 8000, 0, 2, [])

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

    def test_interpolation_neighbors_and_silent_spans(self):
        audio.write(self.path, np.ones(51), 24000)
        for start, stop, params, bounds in (
                (0, 22, {"start": 22}, (0, 0)),
                (22, 23, {"start": 22}, (0, 1)),
                (3, 5, {}, (1, 3)),
                (3, 5, {"speed": -1, "offset": 40}, (38, 40)),
                (3, 45, {"speed": 0, "offset": 3}, (3, 4)),
                (99, 102, {}, (49, 51)),
                (101, 103, {}, (0, 0))):
            self.assertEqual(sample(self.path, params, 48000, start, stop, [], span=True), bounds)

    def test_large_absolute_frame_rounding_matches_source_span(self):
        audio.write(self.path, np.arange(128, dtype="f4"), 8192)
        first = 2**53
        params = dict(offset=first+50, speed=-1)
        # Each absolute frame rounds individually to float64 for interpolation.
        self.assertEqual(sample(self.path, params, 8192, first, first+4, [], span=True),
                         (46, 51))
        np.testing.assert_array_equal(sample(self.path, params, 8192, first, first+4, []), [[50, 50, 48, 46]])

    def test_native_rate_forward_and_reverse_preserve_sample_bits(self):
        a = np.array([[-0., 0., -1., 0.3], [0.4, -0., -0., -0.65]], dtype="f4")
        audio.write(self.path, a, 48000)
        for params in ({}, {"offset": 3, "speed": -1}):
            expected = reference(params, 48000, 48000, a, np.ones(5))
            out = sample(self.path, params, 48000, 0, 5, np.ones(5))
            self.assertEqual(out.tobytes(), expected.astype("<f4").tobytes())

    def test_header_skips_samples_and_interpolation_reads_only_neighbors(self):
        audio.write(self.path, np.arange(100000, dtype="f4"), 24000)
        content = self.path.read_bytes()
        reads = []

        class Trace(io.BytesIO):
            def read(self, n=-1):
                reads.append((self.tell(), n))
                return super().read(n)

        payload = len(content) - 400000
        with patch.object(Path, "open", side_effect=lambda *args: Trace(content)):
            self.assertEqual(audio.info(self.path)["frames"], 100000)
            self.assertTrue(all(n >= 0 and i+n <= payload for i, n in reads))
        # Poison every sample outside the interpolation neighbours. Decoding
        # any extra frame would fail the native finite-sample check.
        raw = np.frombuffer(content, dtype="<f4", offset=payload)
        data = np.full_like(raw, np.nan)
        data[30000:30002] = raw[30000:30002]
        self.path.write_bytes(content[:payload] + data.tobytes())
        result = sample(self.path, {}, 48000, 60001, 60003, [])
        np.testing.assert_array_equal(result, [[30000.5, 30001.]])
        data[:] = np.nan
        keep = [0, 45000, 45001, 90001]
        data[keep] = raw[keep]
        self.path.write_bytes(content[:payload] + data.tobytes())
        sparse = sample(self.path, {"speed": 45000.5}, 24000, 0, 3, [])
        np.testing.assert_array_equal(sparse, [[0, 45000.5, 90001]])

    def test_fast_reverse_across_source_tiles(self):
        a = np.random.default_rng(46).normal(size=(2, 480001)).astype("f4")
        audio.write(self.path, a, 48000)
        gain = np.ones(541)
        params = dict(speed=-991.35, offset=480000)
        expected = reference(params, 48000, 48000, a, gain)
        out = sample(self.path, params, 48000, 0, 541, gain)
        self.assertEqual(out.tobytes(), expected.astype("<f4").tobytes())
