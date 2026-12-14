"""Collection exercises only throwaway stores containing synthetic signals."""

import os
import sys
import tempfile
import unittest
from pathlib import Path

from tests import _process

import airlathe as ep
from airlathe import storage


class StoreTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.store = self.root / "store"
        src = self.root / "src" / "voice.py"
        src.parent.mkdir()
        src.write_text("def process(c): return [0.25] * c.frames\n")
        self.project = dict(version=1, frames=64, rate=48000, output="out", nodes={
            "v": dict(op="python", source="src/voice.py"),
            "out": dict(op="mix", inputs={"x": "v"})
        })

    def render(self, **kwargs):
        return ep.render(self.project, root=self.root, store=self.store, **kwargs)

    def test_inventory_budget_and_missing_store(self):
        self.assertEqual(storage.inventory(self.store)["bytes"], 0)
        self.assertEqual(storage.collect(self.store)["reclaimable_bytes"], 0)
        self.assertFalse(self.store.exists())
        for bad in (True, -1, "ten", 1.5):
            with self.assertRaises(ValueError):
                storage.collect(self.store, budget_bytes=bad)
        with self.assertRaises(ValueError):
            storage.collect(self.store, apply="false")
        self.assertFalse(self.store.exists())
        run = self.render()
        usage = storage.inventory(self.store, budget_bytes=1)
        self.assertEqual(usage["counts"]["runs"], 1)
        self.assertEqual(usage["counts"]["objects"], 2)
        self.assertEqual(usage["counts"]["projects"], 1)
        self.assertEqual(usage["over_budget_bytes"], usage["bytes"] - 1)
        self.assertEqual(usage["projected_over_budget_bytes"], usage["over_budget_bytes"])
        if not run.manifest["storage"]["fallback_bytes"]:
            source_size = (self.root / "src" / "voice.py").stat().st_size
            self.assertEqual(usage["logical_bytes"] - usage["bytes"], source_size)
        self.assertEqual(storage.collect(self.store, apply=True, budget_bytes=0)["reclaimable_bytes"], 0)
        self.assertTrue(run.verify())

    def test_retire_accepts_python_paths_and_preserves_processor_sources(self):
        first, shared = self.render(), self.render()
        plan = storage.collect(self.store, retire=first.path)
        self.assertEqual(plan["reclaimable_bytes"], first.path.stat().st_size)
        self.assertFalse(plan["applied"])
        result = storage.collect(self.store, retire=[str(first.path)], apply=True)
        self.assertEqual(result, dict(plan, applied=True))
        self.assertTrue(shared.verify())
        storage.collect(self.store, retire=shared.path, apply=True)
        self.assertEqual(storage.inventory(self.store)["bytes"], 0)
        self.assertTrue((self.root / "src" / "voice.py").exists())

    def test_guard_releases_only_its_own_handle_on_error(self):
        with storage.guard(self.store, create=False):
            self.assertFalse(self.store.exists())
        with storage.guard(self.store):
            with self.assertRaisesRegex(ValueError, "cancelled"):
                with storage.guard(self.store):
                    raise ValueError("cancelled")
            with self.assertRaisesRegex(RuntimeError, "busy"):
                storage.inventory(self.store)
        self.assertEqual(storage.inventory(self.store)["bytes"], 0)

    def test_directory_link_is_never_traversed(self):
        run = self.render()
        alias = self.root / "alias"
        link = self.store / "projects" / ("a" * 64)
        def make_link(path, target):
            if os.name == "nt":
                # Real junctions expose the reparse bit even without symlink privileges.
                import _winapi
                _winapi.CreateJunction(str(target), str(path))
            else:
                path.symlink_to(target, target_is_directory=True)

        make_link(alias, self.store)
        with self.assertRaises(ValueError):
            storage.collect(alias, apply=True)
        with self.assertRaises(ValueError):
            with storage.guard(alias):
                self.fail("accepted a linked store")
        make_link(link, run.project.parent)
        with self.assertRaises(ValueError):
            storage.collect(self.store, retire=run.path, apply=True)
        self.assertTrue(run.verify())

    def test_shared_jobs_exclude_collection_across_processes(self):
        code = """
from airlathe import storage
import sys
with storage.guard(sys.argv[1]):
    pass
try:
    storage.collect(sys.argv[1], apply=True)
except RuntimeError:
    pass
else:
    raise AssertionError("collected while parent was rendering")
"""
        with storage.guard(self.store):
            with storage.guard(self.store, create=False):
                with self.assertRaisesRegex(RuntimeError, "busy"):
                    storage.collect(self.store, apply=True)
            _process.run([sys.executable, "-c", code, str(self.store)], check=True, timeout=10,
                           env=dict(os.environ, PYTHONPATH=str(Path(__file__).resolve().parents[1])))
        with storage._locked(self.store, create=False, exclusive=True):
            with self.assertRaisesRegex(RuntimeError, "busy"):
                with storage.guard(self.store):
                    self.fail("acquired shared lock during collection")
        self.assertEqual(storage.collect(self.store, apply=True)["bytes"], 0)
