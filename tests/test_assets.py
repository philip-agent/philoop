"""Python snapshot, checkout, inspection and collection interoperability."""
import shutil
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path

import airlathe as ep
from airlathe import project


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

    def test_repeated_content_alias_and_independent_checkout(self):
        alias = self.root / "alias.dat"
        shutil.copyfile(self.audio, alias)
        self.project["nodes"]["voice"]["files"]["alias"] = alias.name
        info = {}
        key, hashes = project.snapshot(self.project, self.root, self.store, metrics=info)
        self.assertEqual(project.digest([self.project, hashes]), key)
        first = self.store / "projects" / key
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
        p["nodes"]["voice"]["source"] = "../escape.py"
        with self.assertRaisesRegex(ValueError, "project-relative"):
            project.inspect_inputs(p, self.root)
