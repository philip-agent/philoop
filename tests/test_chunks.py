"""One-second channel-major audio chunks, integrity and concurrent installation."""
import hashlib
import io
import json
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
from pathlib import Path
from threading import Barrier

import numpy as np

from airlathe import _chunks, _native, audio


def npy(a):
    buf = io.BytesIO()
    np.save(buf, np.ascontiguousarray(a), allow_pickle=False)
    return buf.getvalue()


class ChunkTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Path(tmp.name)
        self.obj = self.store / "objects" / ("0" * 64)
        self.obj.mkdir(parents=True)
        self.root = self.store / "chunks"
        self.data = np.arange(3 * 19, dtype="<f4").reshape(3, 19)
        self.data[1, 2] = -0.

    def make(self, a, rate=7, stats=None):
        # Drive the Rust publisher directly. Compare its bytes to the v1 NumPy
        # encoding and independently reopen every object with the Python reader.
        with tempfile.TemporaryDirectory() as tmp:
            audio.write(Path(tmp) / "input.wav", a, rate)
            p = dict(version=1, rate=rate, frames=a.shape[1], output="x",
                     nodes={"x":dict(op="sample", files={"audio":"input.wav"})})
            run = _native.invoke(dict(action="render", root=tmp, store=str(self.store), job=tmp,
                                      fresh=True, project=p, environment={}))
        info = run["nodes"]["x"]
        self.assertEqual(info["sha256"], hashlib.sha256(npy(a)).hexdigest())
        if stats is not None:
            for field in ("audio_bytes", "reused_audio_bytes"):
                stats[field] = stats.get(field, 0) + run["storage"][field]
        return info

    def test_round_trip_and_canonical_npy(self):
        for a in (self.data, self.data[:, ::-1], self.data[:1, :14], self.data[:, :1],
                  self.data[:1, :1], np.zeros((64, 17), "<f4")):
            with self.subTest(shape=a.shape):
                meta = json.loads(json.dumps(self.make(a)))
                if a.shape[1] <= 7:
                    self.assertNotIn("chunks", meta)
                    path = self.obj.parent / meta["key"] / "audio.npy"
                    self.assertEqual(path.read_bytes(), npy(a))
                    continue
                _chunks.check_layout(self.obj, meta)
                _chunks.verify(self.obj, meta)
                self.assertEqual(_chunks.read(self.obj, meta).tobytes(), a.tobytes())
                self.assertEqual(npy(_chunks.read(self.obj, meta)), npy(a))

    def test_ranges_validate_only_their_chunks(self):
        meta = self.make(self.data)
        for start, stop in [(0, 1), (1, 7), (7, 14), (5, 18), (18, 19), (1, 19)]:
            a = _chunks.read(self.obj, meta, start, stop)
            self.assertTrue(a.flags.c_contiguous)
            self.assertFalse(a.flags.writeable)
            self.assertEqual(a.tobytes(), self.data[:, start:stop].tobytes())
        for start, stop in [(1, 1), (1, 21), (3, 2), (-1, 3), (True, 4), (1., 6)]:
            with self.assertRaises(ValueError):
                _chunks.read(self.obj, meta, start, stop)
        second = self.root / meta["chunks"]["hashes"][1]
        second.unlink()
        np.testing.assert_array_equal(_chunks.read(self.obj, meta, 1, 7), self.data[:, 1:7])
        with self.assertRaisesRegex(ValueError, "corrupt object"):
            _chunks.read(self.obj, meta, 6, 8)
        with self.assertRaisesRegex(ValueError, "corrupt object"):
            _chunks.verify(self.obj, meta)

    def test_modified_chunk_is_rejected_without_replacing_it(self):
        meta = self.make(self.data)
        path = self.root / meta["chunks"]["hashes"][-1]
        original = path.read_bytes()
        for damaged in [original[:-1], original + b"extra", bytes(len(original))]:
            path.write_bytes(damaged)
            with self.assertRaisesRegex(ValueError, "corrupt object"):
                _chunks.read(self.obj, meta, 15, 19)
            with self.assertRaisesRegex(ValueError, "corrupt object"):
                self.make(self.data)
            self.assertEqual(path.read_bytes(), damaged)

    def test_invalid_index_order_and_whole_signal_digest(self):
        meta = self.make(self.data)
        keys = meta["chunks"]["hashes"]
        for hashes in (keys[:-1], ["../missing"] + keys[1:], [9] + keys[1:], None):
            changed = deepcopy(meta)
            changed["chunks"]["hashes"] = hashes
            with self.assertRaisesRegex(ValueError, "chunk layout"):
                _chunks.check_layout(self.obj, changed)
        for field, bad in [("frames", True), ("channels", 0), ("rate", 8)]:
            changed = deepcopy(meta)
            changed["stats"][field] = bad
            with self.assertRaisesRegex(ValueError, "chunk layout"):
                _chunks.check_layout(self.obj, changed)
        keys[1], keys[0] = keys[0], keys[1]  # still individually valid
        for method in (_chunks.verify, _chunks.read):
            with self.assertRaisesRegex(ValueError, "aggregate audio hash"):
                method(self.obj, meta)

    def test_reuse_across_edits_and_repeated_blocks(self):
        stats = {}
        meta = self.make(self.data, stats=stats)
        before = self.data.nbytes
        self.assertEqual(stats["audio_bytes"], before)
        self.assertEqual(stats["reused_audio_bytes"], 0)
        revision = self.data.copy()
        revision[-1, -1] += 1
        new = self.make(revision, stats=stats)
        self.assertEqual(stats["audio_bytes"], before + revision[:, 14:].nbytes)
        self.assertEqual(stats["reused_audio_bytes"], revision[:, :14].nbytes)
        self.assertEqual(meta["chunks"]["hashes"][:2], new["chunks"]["hashes"][:2])
        self.assertNotEqual(meta["chunks"]["hashes"][2], new["chunks"]["hashes"][2])
        _chunks.verify(self.obj, meta)
        _chunks.verify(self.obj, new)
        loop = np.tile(self.data[:, :7], (1, 10))
        self.make(loop, stats=stats)
        self.assertEqual(stats["reused_audio_bytes"], revision[:, :14].nbytes + loop.nbytes)
        self.assertEqual(stats["audio_bytes"], sum(p.stat().st_size for p in self.root.iterdir()))

    def test_concurrent_publish_writes_once(self):
        gate = Barrier(6)

        def commit(_):
            counters = {}
            gate.wait(timeout=10)
            meta = self.make(self.data, stats=counters)
            _chunks.verify(self.obj, meta)
            return counters

        with ThreadPoolExecutor(6) as pool:
            totals = list(pool.map(commit, range(6)))
        self.assertEqual(sum(c["audio_bytes"] for c in totals), self.data.nbytes)
        self.assertEqual(sum(c["reused_audio_bytes"] for c in totals), 5*self.data.nbytes)
        self.assertEqual(len(list(self.root.iterdir())), 3)
