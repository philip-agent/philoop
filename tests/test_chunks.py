"""Read Rust-published objects with NumPy and the Python Render API."""
import hashlib
import io
import tempfile
import unittest
from pathlib import Path

import numpy as np

import airlathe as ep
from airlathe import audio


def npy(a):
    buf = io.BytesIO()
    np.save(buf, np.ascontiguousarray(a), allow_pickle=False)
    return buf.getvalue()


class ChunkTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.store = Path(tmp.name)
        self.root = self.store / "chunks"
        self.data = np.arange(3 * 19, dtype="<f4").reshape(3, 19)
        self.data[1, 2] = -0.

    def make(self, a, rate=7):
        audio.write(self.store / "input.wav", a, rate)
        project = dict(version=1, rate=rate, frames=a.shape[1], output="x",
                       nodes={"x": dict(op="sample", files={"audio": "input.wav"})})
        run = ep.render(project, root=self.store, store=self.store, fresh=True)
        self.assertEqual(run.manifest["nodes"]["x"]["sha256"], hashlib.sha256(npy(a)).hexdigest())
        return run

    def test_round_trip_and_canonical_npy(self):
        for a in (self.data, self.data[:, ::-1], self.data[:1, :14], self.data[:, :1],
                  self.data[:1, :1], np.zeros((64, 17), "<f4")):
            with self.subTest(shape=a.shape):
                run = self.make(a)
                self.assertTrue(run.verify())
                if a.shape[1] <= 7:
                    self.assertNotIn("chunks", run.manifest["nodes"]["x"])
                    self.assertEqual((run._object("x") / "audio.npy").read_bytes(), npy(a))
                self.assertEqual(run.audio().tobytes(), a.tobytes())
                self.assertEqual(npy(run.audio()), npy(a))

    def test_ranges_validate_only_their_chunks(self):
        run = self.make(self.data)
        meta = run.manifest["nodes"]["x"]
        for start, stop in [(0, 1), (1, 7), (7, 14), (5, 18), (18, 19), (1, 19)]:
            a = run.audio(start=start, stop=stop)
            self.assertTrue(a.flags.c_contiguous)
            self.assertFalse(a.flags.writeable)
            self.assertEqual(a.tobytes(), self.data[:, start:stop].tobytes())
        for start, stop in [(1, 1), (1, 21), (3, 2), (-1, 3), (True, 4), (1., 6)]:
            with self.assertRaises(ValueError):
                run.audio(start=start, stop=stop)
        second = self.root / meta["chunks"]["hashes"][1]
        second.unlink()
        np.testing.assert_array_equal(run.audio(start=1, stop=7), self.data[:, 1:7])
        with self.assertRaisesRegex(ValueError, "corrupt object"):
            run.audio(start=6, stop=8)
        with self.assertRaisesRegex(ValueError, "corrupt object"):
            run.verify()

    def test_reader_rejects_modified_chunks(self):
        run = self.make(self.data)
        meta = run.manifest["nodes"]["x"]
        path = self.root / meta["chunks"]["hashes"][-1]
        original = path.read_bytes()
        for damaged in [original[:-1], original + b"extra", bytes(len(original))]:
            path.write_bytes(damaged)
            with self.assertRaisesRegex(ValueError, "corrupt object"):
                run.audio(start=15, stop=19)
