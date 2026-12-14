"""Exercise the actual v1 producer, live old clients, migration and crash recovery."""
from contextlib import closing
import importlib.util
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from airlathe import audio
import numpy as np

import endpin as ep
from endpin.native import _library_path
from .test_native import edit, gain, wait

V1 = "770ea2f4d5ff30e6260ba1c50ce9715f6233cf33"
HIDDEN = getattr(subprocess, "CREATE_NO_WINDOW", 0)


@unittest.skipUnless(_library_path().is_file(), "build endpin-session to exercise native upgrades")
class Upgrade(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        # Run both APIs side by side without installing or changing either checkout.
        if not shutil.which("git"):
            raise unittest.SkipTest("git required for historical producer")
        temp = TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        root = Path(temp.name)
        archive = root / "producer.zip"
        result = subprocess.run(["git", "archive", "--format=zip", "-o", archive, V1, "endpin"],
                                cwd=Path(__file__).resolve().parents[1], capture_output=True,
                                creationflags=HIDDEN)
        if result.returncode:
            raise unittest.SkipTest(f"v1 history required for compatibility checks: {result.stderr!r}")
        with ZipFile(archive) as files:
            files.extractall(root)
        spec = importlib.util.spec_from_file_location("_endpin_v1", root / "endpin" / "__init__.py")
        cls.old = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = cls.old
        spec.loader.exec_module(cls.old)
        for name in list(sys.modules):
            if name == spec.name or name.startswith(spec.name + "."):
                cls.addClassCleanup(sys.modules.pop, name, None)

    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.wav = self.root / "dry.wav"
        audio.write(self.wav, np.full(48000, .25), 48000)
        song = self.old.new_song(frames=48000)
        score = song["metadata"]["arrangement"]["score"]
        score["tracks"] = {"one": {"gain": 1}, "two": {"gain": 1}}
        score["takes"]["dry"] = self.wav.name
        score["clips"]["A"] = dict(track="one", take="dry", span=[0, 48000])
        self.base = self.old.save_revision(self.old.arrange(song, score), self.root / "original.json")
        self.path = self.root / "draft #1.sqlite"
        self.legacy = self.old.create_workspace(self.base, self.path)
        self.w = ep.Workspace(self.path)
        self.initial = self.w.snapshot(verify=True)
        self.assertEqual(self.legacy.snapshot(verify=True), self.initial)
        self.assertEqual(list(self.w.unretained_inputs()), ["dry.wav"])

    def session(self, actor="A"):
        return ep.NativeSession(self.path, actor=actor)

    def branch(self, *edits):
        prior = self.legacy.edit(list(edits), expected=self.w.current_token(), actor="v1")
        self.legacy.undo(expected=prior["token"], actor="v1")
        return prior

    def assert_unchanged(self, original):
        with closing(sqlite3.connect(self.path)) as db:
            self.assertEqual(db.execute("PRAGMA integrity_check").fetchone(), ("ok",))
            self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (1,))
            self.assertIsNone(db.execute("SELECT 1 FROM sqlite_master WHERE name IN "
                                         "('evidence','legacy_cut','operations')").fetchone())
        self.assertEqual(self.path.read_bytes(), original)
        self.assertEqual(self.old.Workspace(self.path).snapshot(verify=True),
                         self.w.snapshot(verify=True))

    def test_inspect_play_defer_and_cancel_without_writes(self):
        original = self.path.read_bytes()
        with self.session() as s:
            p = s.preflight()
            self.assertTrue(s.status()["upgrade_required"])
            self.assertEqual(p["schema"], 1)
            self.assertEqual(p["current_inputs"], [self.wav.name])
            self.assertFalse(p["retained_in_database"])
            s.prepare()
            s.command("play", epoch=0)
            self.assertTrue(s.pull(128).all())
            with self.assertRaisesRegex(ValueError, "invalid gain"):
                edit(s, "invalid", gain(-1))
            edit(s, "gesture", gain(.5), action="audition")
            with self.assertRaises(ep.UpgradeRequired):
                edit(s, "gesture", gain(.5))
            self.assertEqual(s.pull(128)[0, -1], .125)
            s.command("cancel", version=s.status()["version"])
            self.assertEqual(s.pull(128)[0, -1], .25)
            s.authorize_upgrade(p)
            self.assertTrue(s.status()["upgrade_authorized"])
            s.stop()
        self.assert_unchanged(original)
        with self.assertRaisesRegex(ValueError, "no archive"):
            ep.recover_input(self.path, self.wav.name, self.root / "leak.wav")

    def test_net_zero_compound_release_preserves_redo_and_preview(self):
        prior = self.branch(gain(.8))
        original = self.path.read_bytes()
        clip = self.initial["score"]["clips"]["A"]
        replace = dict(path=["clips", "A"], value=clip)
        with self.session() as s:
            version = s.status()["version"]
            for edits in ([gain(.5), gain(1)],
                          [dict(path=["clips", "A", "gain"], value=.1), replace],
                          [dict(path=["clips", "A"]), replace],
                          [dict(path=["clips", "new"], value=clip), dict(path=["clips", "new"])]):
                self.assertIsNone(edit(s, "empty", *edits)["operation"])
                self.assertEqual(s.status()["version"], version)
            s.authorize_upgrade(s.preflight())
            edit(s, "empty", gain(.6), action="audition")
            self.assertIsNone(edit(s, "empty", gain(.9), gain(1))["operation"])
            self.assertEqual(s.snapshot()["score"], self.initial["score"])
            self.assertFalse(s.status()["can_undo"])
            self.assertFalse(s.status()["pending"])
        self.assert_unchanged(original)
        self.assertEqual(self.legacy.redo(expected=self.w.current_token(), actor="old")["score"],
                         prior["score"])

    def test_first_release_forks_legacy_state_and_fences_live_writer(self):
        wav = self.root / "alt.wav"
        audio.write(wav, np.full(128, .5), 48000)
        prior = self.branch(dict(path=["takes", "alt"], value=wav.name))
        original = self.w.snapshot()
        with self.session() as s:
            p = s.preflight()
            self.assertEqual(p["historical_inputs"], [wav.name])
            s.authorize_upgrade(p)
            key = edit(s, "start", gain(.4))["operation"]
            # Discard the notification. Closing still drains released writes.
        receipt = self.w.receipt(key)
        self.assertEqual(self.w.current_token(), receipt["token"])
        self.assertEqual(self.w.historical(prior["token"], verify=True)["score"], prior["score"])
        self.assertFalse(self.w.unretained_inputs())
        for name in [wav, self.wav]:
            copy = ep.recover_input(self.path, name.name, self.root / ("copy-" + name.name))
            self.assertEqual(copy.read_bytes(), name.read_bytes())
        rollback = self.w.export_v1(self.root / "rollback.sqlite", expected=receipt["token"],
                                    before_upgrade=True)
        old = self.old.Workspace(rollback.path)
        self.assertEqual(set(rollback.unretained_inputs()), {wav.name, self.wav.name})
        self.assertEqual(old.snapshot(verify=True)["score"], original["score"])
        self.assertNotEqual(old.current_token(), original["token"])
        self.assertTrue(old.snapshot()["can_redo"])
        self.assertEqual(old.redo(expected=old.current_token(), actor="old")["score"], prior["score"])
        current = self.w.export_v1(self.root / "copy.sqlite", expected=receipt["token"])
        self.assertEqual(self.old.Workspace(current.path).snapshot(verify=True)["score"],
                         self.w.snapshot()["score"])
        with self.assertRaisesRegex(ValueError, "v1"):
            self.old.Workspace(self.path)
        peer = self.w.edit([gain(.3, "two")], expected=receipt["token"], actor="new")
        with self.assertRaisesRegex(sqlite3.IntegrityError, "upgraded"):
            self.legacy.edit([gain(.9)], expected=peer["token"], actor="old")
        self.assertEqual(self.w.snapshot(), peer)
        with self.session() as s:
            self.assertEqual(s.status()["schema"], 2)
            s.command("undo", target=key, version=s.status()["version"])
            wait(s, "saved")
        self.assertEqual(self.w.snapshot(verify=True)["score"]["tracks"],
                         {"one": {"gain": 1}, "two": {"gain": .3}})

    def test_neutral_part_of_release_does_not_fence_disjoint_undo(self):
        with self.session() as s:
            s.authorize_upgrade(s.preflight())
            key = edit(s, "mixed", gain(.6), gain(.4, "two"), gain(1))["operation"]
            wait(s, "saved")
            self.assertEqual(self.w.receipt(key)["edits"], [gain(.4, "two")])
            self.w.edit([gain(.2)], actor="peer", expected=s.status()["token"])
            wait(s, "external")
            s.command("undo", version=s.status()["version"], target=key)
            wait(s, "saved")
        self.assertEqual(self.w.snapshot(verify=True)["score"]["tracks"],
                         {"one": {"gain": .2}, "two": {"gain": 1}})

    def test_unavailable_discarded_input_does_not_block_current_or_expand_permission(self):
        gone = self.root / "gone.wav"
        audio.write(gone, np.full(64, .1), 48000)
        saved = gone.read_bytes()
        prior = self.branch(dict(path=["takes", "gone"], value=gone.name))
        gone.unlink()
        self.w.snapshot(verify=True)
        with self.session() as s:
            p = s.preflight()
            self.assertEqual(p["unavailable_historical_inputs"], [gone.name])
            s.prepare()
            s.authorize_upgrade(p)
            gone.write_bytes(saved)  # discovered after approval
            edit(s, "a", gain(.6))
            wait(s, "saved")
        self.assertEqual(list(self.w.unretained_inputs()), [gone.name])
        gone.write_bytes(b"new material at an old name")
        with self.assertRaisesRegex(ValueError, "input changed.*gone.wav"):
            self.w.historical(prior["token"], verify=True)
        gone.unlink()
        with self.session() as s:
            self.assertEqual(s.preflight()["unavailable_historical_inputs"], [gone.name])
        self.assertEqual(self.w.historical(prior["token"])["score"], prior["score"])
        with self.assertRaisesRegex(ValueError, "gone.wav"):
            self.w.historical(prior["token"], verify=True)
        fork = self.w.export_v1(self.root / "old.sqlite", expected=self.w.current_token(),
                                before_upgrade=True)
        with self.assertRaisesRegex(ValueError, "gone.wav"):
            fork.redo(expected=fork.current_token(), actor="agent")
        self.wav.write_bytes(b"unverified current source")
        with self.assertRaisesRegex(ValueError, "dry.wav"):
            self.session()

    def test_stale_approval_and_structural_v1_edit(self):
        with self.session() as s:
            stale = s.preflight()
            with self.session() as other:
                with self.assertRaisesRegex(ValueError, "stale"):
                    other.authorize_upgrade(stale)
            with self.assertRaisesRegex(ValueError, "stale"):
                s.authorize_upgrade(dict(stale, unretained_inputs=[]))
            s.authorize_upgrade(stale)
            self.legacy.edit([gain(.7)], expected=self.w.current_token(), actor="old")
            wait(s, "external")
            self.assertTrue(s.status()["upgrade_required"])
            with self.assertRaisesRegex(ValueError, "stale"):
                s.authorize_upgrade(stale)
            with self.assertRaises(ep.UpgradeRequired):
                edit(s, "stale", gain(.2))
            s.authorize_upgrade(s.preflight())
            wav = self.root / "import.wav"
            audio.write(wav, np.full(64, .1), 48000)
            self.w.edit([dict(path=["takes", "extra"], value=wav.name)],
                        expected=self.w.current_token(), actor="new")
            wait(s, "reset")
            self.assertTrue(s.status()["upgrade_required"])
            self.assertEqual(set(s.preflight()["unretained_inputs"]), {self.wav.name, wav.name})
        self.assert_unchanged(self.path.read_bytes())

    def test_unannounced_pin_change_rejected_inside_writer(self):
        with self.session() as s, closing(sqlite3.connect(self.path)) as db:
            p = s.preflight()
            s.authorize_upgrade(p)
            db.execute("INSERT INTO files VALUES ('private.wav',?)", ("a" * 64,))
            db.commit()
            before = self.path.read_bytes()
            edit(s, "stale", gain(.1))
            self.assertIn("manifest changed", wait(s, "reset")[0]["error"])
        self.assert_unchanged(before)

    def test_transaction_failure_rolls_back_archive_and_approval(self):
        self.branch(gain(.8))
        with closing(sqlite3.connect(self.path)) as db:
            db.execute("CREATE TRIGGER fail BEFORE INSERT ON changes "
                       "BEGIN SELECT RAISE(ABORT,'full'); END")
        original = self.path.read_bytes()
        with self.session() as s:
            p = s.preflight()
            s.authorize_upgrade(p)
            key = edit(s, "bad", gain(.2))["operation"]
            self.assertIn("full", wait(s, "reset")[0]["error"])
            self.assertTrue(s.status()["upgrade_required"])
            with self.assertRaisesRegex(ValueError, "stale"):
                s.authorize_upgrade(p)
            self.assertIsNone(self.w.receipt(key))
        self.assert_unchanged(original)

    def test_input_replaced_after_approval_aborts_first_save(self):
        original = self.path.read_bytes()
        dry = self.wav.read_bytes()
        with self.session() as s:
            s.authorize_upgrade(s.preflight())
            self.wav.write_bytes(b"unapproved bytes")
            edit(s, "stale", gain(.4))
            self.assertIn("dry.wav", wait(s, "error")[0]["error"])
        self.wav.write_bytes(dry)
        self.assert_unchanged(original)

    def test_interruption_at_first_write(self):
        self.branch(gain(.8))
        original = self.path.read_bytes()
        # Hold a shared lock across the first commit. Exit the disposable process
        # as soon as SQLite has written a rollback journal, bypassing destructors.
        result = subprocess.run([sys.executable, "-c", """
import os, sqlite3, sys, time
from pathlib import Path
import endpin as ep
path = Path(sys.argv[1])
s = ep.NativeSession(path, actor="crash")
s.authorize_upgrade(s.preflight())
db = sqlite3.connect(path)
db.execute("BEGIN")
db.execute("SELECT * FROM workspace").fetchall()
s.command("commit", version=1, gesture="first", edits=[dict(path=["tracks","one","gain"], value=.3)])
journal = Path(str(path)+"-journal")
until = time.monotonic() + 4
while time.monotonic() < until:
    if journal.exists() and journal.stat().st_size > 512 and s.status()["pending"]:
        os._exit(27)
    time.sleep(.002)
raise RuntimeError(s.poll())
""", self.path], creationflags=HIDDEN, timeout=25, capture_output=True)
        self.assertEqual(result.returncode, 27, result.stderr)
        self.assert_unchanged(original)
        with self.session() as s:
            self.assertTrue(s.status()["upgrade_required"])

    def test_unknown_schema_cannot_be_overwritten(self):
        with self.session() as s, closing(sqlite3.connect(self.path)) as db:
            s.authorize_upgrade(s.preflight())
            db.execute("BEGIN IMMEDIATE")
            db.execute("PRAGMA user_version=3")
            edit(s, "queued", gain(.7))
            db.commit()
            self.assertIn("schema 3", wait(s, "error")[0]["error"])
            with self.assertRaisesRegex(ValueError, "schema 3"):
                self.w.edit([gain(.5)], expected=self.initial["token"], actor="agent")
            self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (3,))
            self.assertEqual(db.execute("SELECT count(*) FROM changes").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM history").fetchone(), (1,))
            self.assertIsNone(db.execute("SELECT 1 FROM sqlite_master WHERE name='operations'").fetchone())

    def test_schema_changes_while_authoring_compiles(self):
        class RacingEditor(ep.Workspace):
            def _project(self, score):
                project = super()._project(score)
                with closing(sqlite3.connect(self.path)) as peer:
                    peer.execute("PRAGMA user_version=7")
                return project

        editor = RacingEditor(self.path)
        with self.assertRaisesRegex(ValueError, "schema 7"):
            editor.edit([gain(.1)], expected=self.initial["token"], actor="agent")
        with closing(sqlite3.connect(self.path)) as db:
            self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (7,))
            self.assertEqual(db.execute("SELECT count(*) FROM changes").fetchone(), (0,))

    def test_new_destination_only(self):
        before = self.path.read_bytes()
        with self.assertRaises(FileExistsError):
            ep.create_workspace(self.base.path, self.path, schema=2)
        self.assert_unchanged(before)
        plain = ep.create_workspace(self.base.path, self.root / "plain.sqlite", retain_inputs=False)
        self.assertEqual(self.old.Workspace(plain.path).snapshot()["score"], self.initial["score"])
        self.assertEqual(plain.unretained_inputs(), self.w.unretained_inputs())
        w = ep.create_workspace(self.base.path, self.root / "new.sqlite", schema=2)
        with ep.NativeSession(w.path, actor="A") as s:
            self.assertEqual(s.status()["schema"], 2)
            self.assertFalse(s.status()["upgrade_required"])
            self.assertFalse(s.preflight()["unretained_inputs"])
            edit(s, "first", gain(.7))
            wait(s, "saved")
        self.assertEqual(w.snapshot(verify=True)["score"]["tracks"]["one"]["gain"], .7)
        with self.assertRaisesRegex(ValueError, "no pre-upgrade"):
            w.export_v1(self.root / "old.sqlite", expected=w.current_token(), before_upgrade=True)
