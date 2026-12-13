"""Content store, publication races and editable snapshot boundaries."""
import os
import shutil
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import endpin as ep
from endpin import project


class AssetTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = self.root / "store"
        self.audio = self.root / "asset.dat"
        self.audio.write_bytes(bytes(range(256)) * 4096)
        self.src = self.root / "code.py"
        self.src.write_text("def process(c): return [0.25] * c.frames\n")
        self.project = dict(version=1, rate=48000, frames=11, output="voice", nodes={
            "voice": dict(op="python", source=self.src.name, files={"audio": self.audio.name})
        })
        self.size = self.audio.stat().st_size + self.src.stat().st_size

    def freeze(self, label):
        p = dict(self.project, metadata={"label": label})
        metrics = {}
        key, hashes = project.snapshot(p, self.root, self.store, metrics=metrics)
        self.assertEqual(project.digest([p, hashes]), key)
        return self.store / "projects" / key, metrics

    def test_attachment_revision_keeps_signals_and_restores_producer(self):
        path = self.root / "notes" / "choose.py"
        self.project["attachments"] = {"producer": "notes/choose.py", "evidence": self.audio.name}
        # Inspection sees every declaration, including an absent attachment.
        report = ep.inspect_project(self.project)
        self.assertEqual(report["attachments"], self.project["attachments"])
        self.assertEqual(report["files"], ["asset.dat", "code.py", "notes/choose.py"])
        self.assertEqual([n["path"] for n in report["executable"]], ["code.py"])
        with self.assertRaises(FileNotFoundError):
            ep.plan(self.project, root=self.root, store=self.store)
        path.parent.mkdir()
        path.write_text("raise AssertionError('archived only')\n")
        a = ep.render(self.project, root=self.root, store=self.store)
        path.write_text("# revised strategy\n")
        b = ep.render(self.project, root=self.root, store=self.store, base=a)
        self.assertNotEqual(a.manifest["snapshot"], b.manifest["snapshot"])
        self.assertEqual(a.manifest["nodes"]["voice"]["key"], b.manifest["nodes"]["voice"]["key"])
        self.assertTrue(b.manifest["nodes"]["voice"]["cached"])
        self.assertTrue(b.verify())
        original = a.checkout(self.root / "original")
        self.assertIn("archived only", (original.parent / "notes/choose.py").read_text())
        self.assertEqual(ep.inventory(self.store)["counts"]["assets"], 4)
        self.assertEqual(ep.collect(self.store, retire=[a.path])["candidates"]["assets"],
                         [a.manifest["files"]["notes/choose.py"]])
        audition = b.audition()
        self.assertEqual(audition.preview(self.project, start=1, stop=4).audio().shape, (1, 3))
        self.project["attachments"]["producer"] = "new.py"
        with self.assertRaisesRegex(ValueError, "not pinned"):
            audition.preview(self.project, start=1, stop=4)

    def test_invalid_attachments(self):
        for value in (None, [], {"": "notes.txt"}, {"script": "../file"}, {"alias": "project.json"},
                      {"script": "/absolute"}, {"script": 7}):
            with self.subTest(value=value), self.assertRaises(ValueError):
                ep.validate(dict(self.project, attachments=value))
        folder = self.root / "folder"
        folder.mkdir()
        with self.assertRaisesRegex(ValueError, "regular file"):
            ep.plan(dict(self.project, attachments={"bad": "folder"}), root=self.root, store=self.store)

    def test_100_revisions_share_physical_storage(self):
        first, info = self.freeze("first")
        self.assertEqual(info["added_bytes"], self.size)
        self.assertEqual(info["reused_bytes"], 0)
        self.assertFalse(self.audio.samefile(first / self.audio.name))
        if info["fallback_bytes"]:
            self.skipTest("filesystem cannot create hard links")
        with patch.object(shutil, "copyfile", side_effect=AssertionError("unexpected copy")):
            for label in range(100):
                revision, info = self.freeze(label)
                self.assertTrue((first / self.audio.name).samefile(revision / self.audio.name))
                self.assertEqual(info["added_bytes"], 0)
                self.assertEqual(info["fallback_bytes"], 0)
                self.assertEqual(info["reused_bytes"], self.size)
        self.assertEqual(len(list((self.store / "projects").iterdir())), 101)
        data = list((self.store / "assets").glob("*/data"))
        self.assertEqual(sum(f.stat().st_size for f in data), self.size)

    def test_repeated_content_alias_and_independent_checkout(self):
        alias = self.root / "alias.dat"
        shutil.copyfile(self.audio, alias)
        self.project["nodes"]["voice"]["files"]["alias"] = alias.name
        first, info = self.freeze("aliases")
        self.assertEqual(info["asset_bytes"], self.size + alias.stat().st_size)
        self.assertEqual(info["unique_bytes"], self.size)
        self.assertEqual(info["added_bytes"], self.size)
        run = ep.render(first / "project.json", store=self.store)
        edit = run.checkout(self.root / "edit")
        a, b = edit.parent / self.audio.name, edit.parent / alias.name
        self.assertFalse(a.samefile(b))
        self.assertFalse(a.samefile(first / self.audio.name))
        a.write_bytes(b"changed")
        self.audio.write_bytes(b"original also changed")
        self.assertEqual(project.sha(b), run.manifest["files"][alias.name])
        self.assertTrue(run.verify())
        again = ep.render(run.project, store=self.root / "other", fresh=True)
        self.assertTrue(again.verify())
        self.assertEqual(again.manifest["snapshot"], run.manifest["snapshot"])

    def test_no_link_support_copies_and_counts_only_committed_fallbacks(self):
        with patch.object(os, "link", side_effect=OSError("hard links unavailable")):
            a, first = self.freeze(1)
            b, second = self.freeze(2)
            _, same = self.freeze(2)
        self.assertEqual(first["fallback_bytes"], self.size)
        self.assertEqual(second["fallback_bytes"], self.size)
        self.assertEqual(second["added_bytes"], 0)
        self.assertEqual(same["fallback_bytes"], 0)
        self.assertFalse((a / self.src.name).samefile(b / self.src.name))
        self.assertEqual(project.sha(b / self.audio.name), project.sha(self.audio))

    def test_concurrent_publication_and_corruption(self):
        with ThreadPoolExecutor(4) as pool:
            results = list(pool.map(self.freeze, [0, 0, 1, 2, 1, 0]))
        self.assertEqual(sum(m["added_bytes"] for _, m in results), self.size)
        self.assertEqual(len({p for p, _ in results}), 3)
        self.assertEqual(len(list((self.store / "assets").iterdir())), 2)
        blob = self.store / "assets" / project.sha(self.audio) / "data"
        blob.write_bytes(b"corrupted")
        with self.assertRaisesRegex(ValueError, "corrupt asset"):
            self.freeze(3)
        self.assertEqual(blob.read_bytes(), b"corrupted")
        self.assertEqual(len(list((self.store / "projects").iterdir())), 3)

    def test_source_changed_during_freeze(self):
        real_copy = shutil.copyfile

        def replace_before_copy(src, dest):
            if src == self.audio:
                self.audio.write_bytes(b"changed mid-copy")
            return real_copy(src, dest)

        with patch.object(shutil, "copyfile", side_effect=replace_before_copy):
            with self.assertRaisesRegex(ValueError, "changed during snapshot"):
                self.freeze(1)
        self.assertFalse(list((self.store / "projects").iterdir()))
        self.assertFalse(list((self.store / "assets").iterdir()))

    def test_inspection_does_not_publish_and_pins_plugins(self):
        plugin = self.root / "test.clap"
        plugin.write_bytes(b"file hash only")
        p = deepcopy(self.project)
        p["nodes"]["fx"] = dict(op="plugin", path=str(plugin), inputs={"audio": "voice"})
        before = set(self.root.iterdir())
        hashes = project.inspect_inputs(p, self.root)
        self.assertEqual(set(self.root.iterdir()), before)
        self.assertEqual(hashes, {f.name: project.sha(f) for f in (self.audio, self.src)})
        self.assertEqual(p["nodes"]["fx"]["binary_sha256"], project.sha(plugin))
        plugin.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "plugin binary changed"):
            project.inspect_inputs(p, self.root)
        p["nodes"]["voice"]["source"] = "../escape.py"
        with self.assertRaisesRegex(ValueError, "project-relative"):
            project.inspect_inputs(p, self.root)

    def test_legacy_snapshot_still_checked(self):
        p = dict(self.project, metadata={"label": "old"})
        key = project.digest([p, project.inspect_inputs(p, self.root)])
        old = self.store / "projects" / key
        old.mkdir(parents=True)
        for f in (self.audio, self.src):
            shutil.copyfile(f, old / f.name)
        project.save(p, old / "project.json")
        actual, info = self.freeze("old")
        self.assertEqual(actual, old)
        self.assertEqual(info["added_bytes"], 0)
        (old / self.src.name).write_text("changed")
        with self.assertRaisesRegex(ValueError, "modified snapshot"):
            self.freeze("old")

    def test_project_integrity_uses_canonical_json(self):
        old, _ = self.freeze(1)
        p = project.load(old / "project.json")
        # Python considers True and 1 equal. They serialize to distinct project IDs.
        p["metadata"]["label"] = True
        project.save(p, old / "project.json")
        with self.assertRaisesRegex(ValueError, "modified snapshot"):
            self.freeze(1)
