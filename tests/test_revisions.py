"""Portable decisions, content identity and guarded execution across independent operators."""

import hashlib
import json
import shutil
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

import numpy as np
from airlathe import audio
import endpin as ep
from endpin import revisions


class RevisionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.root = self.base / "source"
        self.root.mkdir()
        (self.root / "takes").mkdir()
        for name, level in [("bed", 0), ("take", .25), ("unused", .5)]:
            audio.write(self.root / f"takes/{name}.wav", np.full(100, level), 8000)
        # Supporting evidence and processors can both be dangerous. None may
        # execute while proposing, inspecting or verifying a revision.
        (self.root / "choose.py").write_text("raise RuntimeError('never execute')")
        (self.root / "synth.py").write_text("raise RuntimeError('unused node')")
        (self.root / "notes.txt").write_text("keep me private")
        backing = dict(version=1, rate=8000, frames=100, output="bed",
                       nodes={"bed": dict(op="sample", files={"audio": "takes/bed.wav"}),
                              "synth": dict(op="python", source="synth.py")},
                       attachments={"producer": "choose.py"})
        self.score = dict(regions={"reply": [40, 80]},
                          takes={"v": "takes/take.wav", "other": "takes/unused.wav"},
                          clips={"lead": dict(take="v", span="reply")})
        self.song = ep.arrange(backing, self.score)
        self.path = self.root / "first.json"
        self.intent = {"why": "keep the dry take", "program": "choose.py"}
        self.first = ep.save_revision(self.song, self.path, decision=self.intent)

    def test_version_identity_binds_the_graph_decision_ancestry_and_inputs(self):
        first = self.first
        self.assertIsNone(first.parent)
        self.assertEqual(first.id, ep.open_revision(self.path, expected=first.id).id)
        self.assertNotIn("endpin", self.song["metadata"])
        self.assertEqual(first.project, self.song)
        same = ep.save_revision(self.song, self.root / "same.json", decision=self.intent)
        self.assertEqual(first.id, same.id)
        child = first.branch(self.root / "branch.json", decision=self.intent)
        self.assertEqual(first.id, child.parent)
        self.assertNotEqual(first.id, child.id)
        different = ep.save_revision(self.song, self.root / "other.json", decision={"why": "new"})
        self.assertNotEqual(different.id, first.id)
        self.assertEqual(first.diff(different)["nodes"], [])
        self.assertEqual(first.diff(different)["decision"], ["program", "why"])
        window = first.branch(self.root / "window.json", decision={"frames": (40, 80)})
        self.assertEqual(window.decision, ep.open_revision(window.path).decision)
        first.score.clear()
        first.decision.clear()
        first.project.clear()
        self.assertEqual(first.score, self.score)
        self.assertEqual(first.decision, self.intent)
        with self.assertRaisesRegex(ValueError, "unexpected revision"):
            ep.open_revision(self.path, expected=child.id)
        self.path.write_bytes(child.path.read_bytes())
        with self.assertRaisesRegex(ValueError, "unexpected revision"):
            first.verify()

    def test_branch_replay_export_restore_and_compare(self):
        edit = self.first.score
        edit["clips"]["lead"]["take"] = "other"
        second = self.first.branch(self.root / "alt.json", score=edit, decision={"why": "test"})
        diff = self.first.diff(second)
        self.assertEqual(diff["clips"], ["lead"])
        self.assertEqual(diff["score"], ["clips"])
        self.assertEqual(diff["nodes"], ["score/clip/lead"])
        self.assertEqual(diff["files"], [])
        folder = self.base / "away"
        index = ep.export_session([self.first, second.path], folder)
        self.assertEqual(index, folder / "session.json")
        self.assertFalse((folder / "notes.txt").exists())
        self.assertEqual(len(list(folder.rglob("*.wav"))), 3)
        self.assertFalse((folder / "choose.py").samefile(self.root / "choose.py"))
        shutil.rmtree(self.root)
        moved = folder.rename(self.base / "moved")
        first, other = ep.open_session(moved)
        self.assertEqual((first.id, other.parent), (self.first.id, self.first.id))
        self.assertEqual(other.id, second.id)
        store = self.base / "runs"
        for rev, level in [(first, .25), (other, .5)]:
            section = rev.preview("reply", store=store)
            np.testing.assert_array_equal(section.audio(), np.full((1, 40), level))
            run = rev.render(store=store, fresh=True)
            np.testing.assert_array_equal(section.audio(), run.audio(start=40, stop=80))
            self.assertEqual(ep.open_revision(run.checkout(self.base / rev.id)).id, rev.id)

    def test_draft_path_and_one_read_per_shared_file_per_operation(self):
        draft = ep.save(self.song, self.root / "draft.json")
        first = ep.save_revision(draft, self.root / "copy.json", decision=self.intent)
        self.assertEqual(first.id, self.first.id)
        with self.assertRaisesRegex(ValueError, "beside"):
            ep.save_revision(draft, self.base / "wrong.json")
        count = len(ep.inspect_revision(first.path)["files"])
        with patch.object(revisions, "_sha", wraps=revisions._sha) as reads:
            other = first.branch(self.root / "another.json")
            self.assertEqual(reads.call_count, count)
        bundle = self.base / "bundle"
        ep.export_session([first, other], bundle)
        with patch.object(revisions, "_sha", wraps=revisions._sha) as reads:
            ep.open_session(bundle)
            self.assertEqual(reads.call_count, count)

    def test_plain_v1_draft_with_producer_metadata(self):
        draft = self.first.project
        legacy = {"id": "song", "version": "demo", "parent": "scratch"}
        draft["metadata"]["endpin"] = legacy
        draft = ep.arrange(draft, self.score)
        self.assertEqual(draft["metadata"]["endpin"], legacy)
        clip = ep.preview(draft, root=self.root, start=40, stop=80, store=self.base / "store")
        np.testing.assert_array_equal(clip.audio(), np.full((1, 40), .25))
        run = ep.render(draft, root=self.root, store=self.base / "store")
        np.testing.assert_array_equal(clip.audio(), run.audio(start=40, stop=80))

    def test_damaged_record_cannot_be_mistaken_for_a_draft(self):
        for key in ("id", "parent", "version", "decision", "files"):
            graph = ep.load(self.path)
            del graph["metadata"]["endpin"][key]
            with self.subTest(field=key):
                with self.assertRaisesRegex(ValueError, "revision"):
                    ep.arrange(graph, self.score)
                with self.assertRaisesRegex(ValueError, "revision"):
                    ep.preview(graph, root=self.root, start=40, stop=80, store=self.base / "store")
                with self.assertRaisesRegex(ValueError, "revision"):
                    ep.render(graph, root=self.root, store=self.base / "store")

    def test_in_place_mutation_is_detected_before_any_processor_runs(self):
        original = ep.inspect_revision(self.path)
        for name in ("takes/bed.wav", "takes/unused.wav", "choose.py", "synth.py"):
            with self.subTest(name=name):
                source = self.root / name
                previous = source.read_bytes()
                try:
                    source.write_bytes(b"X" * len(previous))
                    self.assertEqual(ep.inspect_revision(self.path), original)
                    calls = [self.first.verify, lambda: self.first.preview("reply"),
                             lambda: self.first.render(), lambda: ep.render(self.path),
                             lambda: ep.preview(ep.load(self.path), root=self.root, start=0, stop=1),
                             lambda: self.first.branch(self.root / "rejected.json"),
                             lambda: ep.export_session([self.first], self.base / "rejected")]
                    with patch("subprocess.Popen", side_effect=AssertionError("worker started")):
                        for call in calls:
                            with self.assertRaisesRegex(ValueError, "input changed"):
                                call()
                    replacement = ep.save_revision(self.song, self.root / (source.name + ".json"),
                                                   decision=self.intent)
                    self.assertNotEqual(replacement.id, self.first.id)
                    self.assertEqual(self.first.diff(replacement)["files"], [name])
                finally:
                    source.write_bytes(previous)
        self.assertTrue(self.first.verify())
        self.assertFalse((self.root / "rejected.json").exists())
        self.assertFalse((self.base / "rejected").exists())

    def test_inspection_is_declarative_and_rejects_corrupt_records(self):
        (self.root / "choose.py").unlink()
        info = ep.inspect_revision(self.path)
        self.assertEqual(info["id"], self.first.id)
        self.assertIn("choose.py", info["files"])
        self.assertFalse(info["project"]["executed"])
        with self.assertRaisesRegex(ValueError, "choose.py"):
            ep.open_revision(self.path)
        saved = ep.load(self.path)
        for key, value in [("version", True), ("version", 2), ("files", {}), ("parent", 1),
                           ("id", "0" * 64), ("decision", {"why": "rewritten"})]:
            modified = deepcopy(saved)
            modified["metadata"]["endpin"][key] = value
            self.path.write_text(json.dumps(modified))
            with self.assertRaises(ValueError):
                ep.inspect_revision(self.path)
        saved["nodes"]["bed"]["files"]["audio"] = "takes/take.wav"
        self.path.write_text(json.dumps(saved))
        with self.assertRaises(ValueError):
            ep.inspect_revision(self.path)

    def test_external_writer_must_compile_the_score_even_with_a_valid_id(self):
        graph = ep.load(self.path)
        record = graph["metadata"]["endpin"]
        del record["id"]
        graph["metadata"]["arrangement"]["score"]["clips"]["lead"]["gain"] = 0
        canonical = json.dumps(graph, sort_keys=True, separators=(",", ":")).encode()
        record["id"] = hashlib.sha256(canonical).hexdigest()
        self.path.write_text(json.dumps(graph))
        for operation in (ep.inspect_revision, ep.open_revision, ep.render):
            with self.assertRaisesRegex(ValueError, "score differs"):
                operation(self.path)

    def test_immutable_publication_and_recompilation_checks(self):
        original = self.path.read_bytes()
        with self.assertRaises(FileExistsError):
            self.first.branch(self.path)
        self.assertEqual(self.path.read_bytes(), original)
        with self.assertRaises(ValueError):
            ep.arrange(ep.load(self.path), self.score)
        bad = self.first.project
        bad["metadata"]["arrangement"]["score"]["clips"]["lead"]["gain"] = .04
        with self.assertRaisesRegex(ValueError, "recompile"):
            self.first.branch(self.root / "stale.json", project=bad)
        with self.assertRaises(ValueError):
            self.first.branch(self.base / "outside.json")
        with self.assertRaises(ValueError):
            self.first.branch(self.root / "bad.json", project=self.song, score=self.score)
        self.assertFalse((self.root / "stale.json").exists())
        def propose(i):
            try:
                return self.first.branch(self.root / "winner.json", decision={"i": i}).id
            except FileExistsError:
                return None
        with ThreadPoolExecutor(2) as pool:
            winners = list(filter(None, pool.map(propose, (1, 2))))
        self.assertEqual(winners, [ep.open_revision(self.root / "winner.json").id])

    def test_export_never_overwrites_or_silently_combines_different_takes(self):
        alt = self.base / "alt"
        shutil.copytree(self.root, alt)
        (alt / "takes/take.wav").write_bytes(b"other recording")
        branch = ep.save_revision(self.song, alt / "new.json")
        with self.assertRaisesRegex(ValueError, "conflicting"):
            ep.export_session([self.first, branch], self.base / "conflict")
        with self.assertRaises(FileExistsError):
            ep.export_session([self.first], self.root)
        with self.assertRaises(ValueError):
            ep.export_session([self.first, self.first], self.base / "duplicate")
        failed = self.base / "failed"
        with patch.object(revisions.shutil, "copyfileobj", side_effect=OSError("interrupted")):
            with self.assertRaisesRegex(OSError, "interrupted"):
                ep.export_session([self.first], failed)
        self.assertFalse(failed.exists())

    def test_index_requires_matching_ids_and_safe_relative_names(self):
        dest = self.base / "portable"
        index = ep.export_session([self.first], dest)
        saved = json.loads(index.read_text())
        for patch_data in ({"id": "a" * 64}, {"project": "../source/first.json"},
                           {"project": str(self.path)}, {"project": "session.json"}):
            changed = deepcopy(saved)
            changed["revisions"][0].update(patch_data)
            index.write_text(json.dumps(changed))
            with self.assertRaises(ValueError):
                ep.open_session(dest)

    def test_plugin_is_pinned_without_loading_or_redistributing_it(self):
        plugin = self.base / "external.clap"
        plugin.write_bytes(b"synthetic binary")
        graph = self.first.project
        graph["nodes"]["fx"] = dict(op="plugin", path=str(plugin), index=0,
                                     inputs={"audio": graph["output"]})
        graph["output"] = "fx"
        child = self.first.branch(self.root / "fx.json", project=graph)
        self.assertIn("binary_sha256", child.project["nodes"]["fx"])
        bundle = self.base / "portable"
        ep.export_session([child], bundle)
        self.assertFalse(list(bundle.rglob("*.clap")))
        plugin.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "plugin"):
            ep.open_session(bundle)
