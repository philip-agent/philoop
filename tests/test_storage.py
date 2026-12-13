"""Collection exercises only throwaway stores containing synthetic signals."""

import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import airlathe as ep
from airlathe import storage
from airlathe.project import canonical, sha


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
        with patch.object(storage, "sha", side_effect=AssertionError("inventory hashed a file")):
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

    def test_retire_only_named_runs_preserves_shared_dependencies(self):
        first = self.render()
        shared = self.render()
        self.project["metadata"] = {"version": "edit"}
        self.project["nodes"]["out"]["params"] = {"x": .7}
        changed = self.render()
        before = {p: p.stat().st_size for p in self.store.rglob("*")}
        plan = storage.collect(self.store, retire=[first.path])
        self.assertEqual(plan["reclaimable_bytes"], first.path.stat().st_size)
        self.assertFalse(plan["applied"])
        plan = storage.collect(self.store, retire=[first.path, shared.path], budget_bytes=0)
        self.assertEqual(plan["candidates"]["assets"], [])
        self.assertEqual(plan["candidates"]["projects"], [first.manifest["snapshot"]])
        self.assertEqual(plan["candidates"]["objects"], [first.manifest["nodes"]["out"]["key"]])
        self.assertEqual(before, {p: p.stat().st_size for p in self.store.rglob("*")})
        result = storage.collect(self.store, retire=[first.path, shared.path], apply=True, budget_bytes=0)
        self.assertEqual(result, dict(plan, applied=True))
        self.assertFalse(first.path.exists())
        self.assertFalse(shared.path.exists())
        self.assertTrue(changed.verify())
        self.assertEqual(storage.inventory(self.store)["bytes"], plan["projected_bytes"])
        storage.collect(self.store, retire=changed.path, apply=True)
        self.assertEqual(storage.inventory(self.store)["bytes"], 0)
        self.assertTrue((self.root / "src" / "voice.py").exists())

    def test_nonretained_nodes_keep_no_object_alive(self):
        run = self.render()
        metrics = self.render(retain="metrics")
        targets = self.render(retain="targets")
        report = storage.collect(self.store, retire=run.path, apply=True)
        self.assertEqual(report["candidates"]["objects"], [run.manifest["nodes"]["v"]["key"]])
        self.assertTrue(targets.verify())
        storage.collect(self.store, retire=targets.path, apply=True)
        self.assertTrue(metrics.verify())
        self.assertTrue(metrics.project.exists())
        self.assertEqual(storage.inventory(self.store)["counts"]["objects"], 0)
        self.assertTrue(self.render().verify())

    def test_chunk_reachability_survives_retiring_base(self):
        self.project.update(rate=64, frames=64*3+17)
        # Repeated chunks within a signal and across two signals count once.
        first = self.render()
        self.assertEqual(storage.inventory(self.store)["counts"]["chunks"], 2)
        self.project["nodes"]["out"]["params"] = {"x": .75}
        edited = self.render(base=first)
        plan = storage.collect(self.store, retire=first.path, apply=True)
        self.assertEqual(plan["candidates"]["chunks"], [])
        self.assertEqual(len(plan["candidates"]["objects"]), 1)
        self.assertTrue(edited.verify())
        self.assertEqual(storage.inventory(self.store)["counts"]["chunks"], 4)
        report = storage.collect(self.store, retire=edited.path, apply=True)
        self.assertEqual(len(report["candidates"]["chunks"]), 4)
        self.assertEqual(storage.inventory(self.store)["bytes"], 0)

    def test_unknown_and_foreign_paths_and_tampered_runs_fail_closed(self):
        a, b = self.render(), self.render()
        outside = self.root / a.path.name
        outside.write_bytes(a.path.read_bytes())
        for bad in (outside, self.store / "runs" / ("1"*32 + ".json"), a.project):
            with self.assertRaises(ValueError):
                storage.collect(self.store, retire=bad, apply=True)
        raw = b.path.read_bytes()
        for edit in ({"snapshot": "../outside"}, {"nodes": {}}, {"retain": "metrics"}):
            b.path.write_bytes(canonical(dict(b.manifest, **edit)))
            with self.assertRaises(ValueError):
                storage.collect(self.store, retire=a.path, apply=True)
            self.assertTrue(a.path.is_file())
        b.path.write_bytes(raw)
        b.manifest["nodes"]["out"]["key"] = "../other"
        b.path.write_bytes(canonical(b.manifest))
        with self.assertRaises(ValueError):
            storage.collect(self.store, retire=a.path, apply=True)
        self.assertTrue(a.verify())
        self.assertEqual(outside.read_bytes(), a.path.read_bytes())

    def test_edited_or_foreign_data_prevents_removal(self):
        run = self.render()
        obj = run._object("v")
        for path in (obj / "notes", run.project.parent / "extra.wav"):
            path.write_bytes(b"user data")
            with self.assertRaises(ValueError):
                storage.collect(self.store, retire=run.path, apply=True)
            self.assertEqual(path.read_bytes(), b"user data")
            self.assertTrue(run.path.is_file())
            path.unlink()
        audio = obj / "audio.npy"
        if not audio.exists():
            audio = self.store / "chunks" / run.manifest["nodes"]["v"]["chunks"]["hashes"][0]
        audio.write_bytes(b"edited")
        with self.assertRaises(ValueError):
            storage.collect(self.store, retire=run.path, apply=True)
        self.assertTrue(run.path.is_file())
        self.assertEqual(audio.read_bytes(), b"edited")

    def test_orphan_cleanup_ignores_unmanaged_files_and_temporary_directories(self):
        run = self.render()
        pending = self.store / "objects" / "tmp-scratch"
        pending.mkdir()
        paths = [self.store / "README", self.store / "assets" / "notes", pending / "work"]
        for path in paths:
            path.write_bytes(b"foreign")
        run.path.unlink()  # Simulate a completed writer that never published its run.
        self.assertGreater(storage.collect(self.store)["reclaimable_bytes"], 0)
        storage.collect(self.store, apply=True)
        self.assertEqual(storage.inventory(self.store)["bytes"], 0)
        for path in paths:
            self.assertEqual(path.read_bytes(), b"foreign")

    def test_unowned_directory_is_never_claimed_by_collection(self):
        chunks = self.store / "chunks"
        chunks.mkdir(parents=True)
        path = chunks / "unrelated"
        path.write_bytes(b"belongs to another program")
        path = path.rename(chunks / sha(path))
        runs = self.store / "runs"
        runs.mkdir()
        invalid = runs / ("0"*32 + ".json")
        invalid.write_text("{}")
        with self.assertRaises(ValueError):
            storage.collect(self.store, apply=True)
        self.assertFalse((self.store / ".endpin.lock").exists())
        self.assertEqual(invalid.read_text(), "{}")
        invalid.unlink()
        with self.assertRaisesRegex(ValueError, "unrecognized store"):
            storage.collect(self.store, apply=True)
        self.assertTrue(path.is_file())
        self.assertFalse((self.store / ".endpin.lock").exists())

    def test_legacy_store_without_lock_can_be_previewed_without_writes(self):
        run = self.render()
        lock = self.store / ".endpin.lock"
        lock.unlink()
        self.assertGreater(storage.collect(self.store, retire=run.path)["reclaimable_bytes"], 0)
        self.assertFalse(lock.exists())
        original_scan = storage._Scan.scan
        marked = []

        def observe(scan):
            marked.append(lock.exists())
            original_scan(scan)

        with patch.object(storage._Scan, "scan", observe):
            result = storage.collect(self.store, retire=run.path, apply=True)
        self.assertEqual(marked, [False, True])
        self.assertEqual(result["projected_bytes"], 0)
        self.assertTrue(lock.exists())

    @unittest.skipUnless(os.name == "posix", "POSIX resolution of a missing directory before ..")
    def test_missing_parent_cannot_hide_a_link_above_the_store(self):
        actual = self.root / "actual"
        store = actual / "store"
        chunks = store / "chunks"
        chunks.mkdir(parents=True)
        (store / ".endpin.lock").touch()
        item = chunks / "pending"
        item.write_bytes(b"unreferenced audio")
        item = item.rename(chunks / sha(item))
        (self.root / "alias").symlink_to(actual, target_is_directory=True)
        path = self.root / "missing" / ".." / "alias" / "store"
        with self.assertRaises(ValueError):
            storage.collect(path, apply=True)
        self.assertEqual(item.read_bytes(), b"unreferenced audio")

    def test_directory_link_is_never_traversed(self):
        run = self.render()
        alias = self.root / "alias"
        link = self.store / "projects" / ("a" * 64)
        try:
            alias.symlink_to(self.store, target_is_directory=True)
        except OSError:
            # Some Windows accounts cannot create real symlinks. Model a
            # junction, which can appear as a directory in st_mode.
            original = Path.lstat

            def junction(path):
                info = original(path)
                if path == run.project.parent:
                    return Mock(st_mode=info.st_mode,
                                st_file_attributes=stat.FILE_ATTRIBUTE_REPARSE_POINT)
                return info

            with patch.object(Path, "lstat", junction), self.assertRaises(ValueError):
                storage.collect(self.store, retire=run.path, apply=True)
            self.assertTrue(run.verify())
            return
        with self.assertRaises(ValueError):
            storage.collect(alias, apply=True)
        link.symlink_to(run.project.parent, target_is_directory=True)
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
            subprocess.run([sys.executable, "-c", code, str(self.store)], check=True, timeout=10,
                           env=dict(os.environ, PYTHONPATH=str(Path(__file__).resolve().parents[1])))
        with storage._locked(self.store, create=False, exclusive=True):
            with self.assertRaisesRegex(RuntimeError, "busy"):
                with storage.guard(self.store):
                    self.fail("acquired shared lock during collection")
        self.assertEqual(storage.collect(self.store, apply=True)["bytes"], 0)
