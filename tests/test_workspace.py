"""Two operators editing one score, including process boundaries and interrupted writes."""

import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier
from unittest.mock import patch

import numpy as np
from airlathe import audio

import endpin as ep


class WorkspaceTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.path = self.root / "song #1.sqlite"
        self.base = ep.save_revision(ep.new_song(frames=8000, rate=8000), self.root / "start.json")
        self.a = ep.create_workspace(self.base, self.path)
        self.b = ep.Workspace(self.path)
        self.initial = self.a.snapshot()
        self.state = self.a.edit([dict(path=["tracks", "lead/a"], value={"name": "Lead"})],
                                 actor="human", expected=self.initial["token"])

    def test_shared_publication_is_complete_and_exclusive(self):
        path = self.root / "shared.sqlite"
        before = set(self.root.iterdir())
        link = os.link

        def publish(source, destination):
            self.assertEqual(destination, path)
            self.assertFalse(path.exists())
            self.assertEqual(ep.Workspace(source).snapshot()["project"], self.base.project)
            link(source, destination)

        with patch("endpin.workspace.os.link", side_effect=publish) as publish_link:
            work = ep.create_workspace(self.base, path, shared=True)
        publish_link.assert_called_once()
        state = work.snapshot()
        with self.assertRaises(FileExistsError):
            ep.create_workspace(self.base, path, shared=True)
        self.assertEqual(ep.Workspace(path).snapshot(), state)
        self.assertEqual(set(self.root.iterdir()), before | {path})

    def test_shared_creation_failure_leaves_no_database(self):
        path = self.root / "shared.sqlite"
        before = set(self.root.iterdir())
        with self.assertRaises(TypeError):
            ep.create_workspace(self.base, path, shared="false")
        with patch("endpin.workspace._SCHEMA", "CREATE TABLE probe (x); INVALID"):
            with self.assertRaises(sqlite3.OperationalError):
                ep.create_workspace(self.base, path, shared=True)
        self.assertEqual(set(self.root.iterdir()), before)

    def test_gesture_undo_redo_and_exact_event_replay(self):
        current = self.state
        for level in [.8, .6, .4]:
            current = self.a.edit([dict(path=["tracks", "lead/a", "gain"], value=level)],
                                  expected=current["token"], actor="human", gesture="drag-1")
        self.assertEqual(self.b.snapshot(), current)
        with self.assertRaises(ep.Conflict) as failure:
            self.b.undo(expected=self.state["token"], actor="other")
        self.assertEqual(failure.exception.current, current["token"])
        undone = self.b.undo(expected=current["token"], actor="other")
        self.assertEqual(undone["score"], self.state["score"])
        self.assertNotEqual(undone["token"], self.state["token"])
        self.assertTrue(undone["can_redo"])
        with self.assertRaises(ep.Conflict):
            self.a.edit([], expected=self.state["token"], actor="human")
        restored = ep.Workspace(self.path).redo(expected=undone["token"], actor="human")
        self.assertEqual(restored["project"], current["project"])
        self.assertFalse(restored["can_redo"])
        with self.assertRaises(ValueError):
            self.a.redo(expected=restored["token"], actor="human")

        events = self.a.changes(self.initial["token"], limit=2)
        events += self.b.changes(events[-1]["token"])
        self.assertEqual([e["action"] for e in events], ["edit"] * 4 + ["undo", "redo"])
        self.assertEqual(events[-2]["actor"], "other")
        self.assertEqual(events[3]["gesture"], "drag-1")
        score = self.initial["score"]
        for event in json.loads(json.dumps(events)):
            score = ep.apply_edits(score, event["edits"])
        self.assertEqual(score, restored["score"])
        self.assertEqual(self.a.changes(events[-1]["token"]), [])
        self.assertEqual(self.a.edit(score, actor="human", expected=restored["token"]), restored)

    def test_intervening_edit_breaks_gesture_and_discarded_redo_is_observable(self):
        current = self.state
        for actor, pan in (("first", .2), ("second", .4), ("first", .6)):
            current = self.a.edit([dict(path=["tracks", "lead/a", "pan"], value=pan)],
                                  actor=actor, gesture="shared", expected=current["token"])
        undo = self.b.undo(actor="human", expected=current["token"])
        self.assertEqual(undo["score"]["tracks"]["lead/a"]["pan"], .4)
        new = self.a.edit([dict(path=["tracks", "lead/a"])], actor="first",
                          gesture="shared", expected=undo["token"])
        self.assertFalse(new["can_redo"])
        self.assertEqual(self.b.changes(undo["token"])[0]["edits"], [{"path": ["tracks", "lead/a"]}])
        self.assertEqual(self.b.undo(actor="human", expected=new["token"])["score"], undo["score"])

    def test_event_replay_preserves_independent_paths_in_generated_scores(self):
        template = dict.fromkeys(("a", "b"), {"gain": 1})
        score = self.state["score"]
        score["tracks"] = template
        (self.root / "keys.py").write_text("raise RuntimeError('only editing')")
        score["instruments"]["keys"] = dict(op="python", source="keys.py",
                                             params={"nested": {"": 1}})
        created = self.a.edit(score, actor="program", expected=self.state["token"])
        move = dict(path=["tracks", "a", "gain"], value=.5)
        change = dict(path=["instruments", "keys", "params", "nested", ""], value=2)
        updated = self.b.edit([move, change], actor="listener", expected=created["token"])
        event, = self.a.changes(created["token"])
        self.assertEqual(ep.apply_edits(created["score"], event["edits"]), updated["score"])
        self.assertEqual(updated, self.a.snapshot())
        self.assertEqual(updated["score"]["tracks"]["b"]["gain"], 1)
        replay = ep.apply_edits({}, [dict(path=["tracks"], value=template), move])
        self.assertEqual(replay["tracks"], updated["score"]["tracks"])
        self.assertEqual(ep.apply_edits(score, [move, change]), updated["score"])
        self.assertEqual(template["a"]["gain"], 1)
        with self.assertRaises(ValueError):
            self.a.edit({"tracks": {5: {}}}, actor="program", expected=updated["token"])

    def test_atomic_failure_and_recovery(self):
        token = self.state["token"]
        for edits in ([dict(path=["tracks", "lead/a", "gain"], value=.1),
                       dict(path=["tracks", "lead/a", "pan"], value=2)],
                      [dict(path=["absent", "nested"], value=3)], [dict(path=[])],
                      [dict(path=["missing"])], [dict(path=["tracks"], typo=1)],
                      [dict(path=["takes", "x"], value="missing.wav")]):
            with self.assertRaises(ValueError):
                self.a.edit(edits, expected=token, actor="agent")
        # Simulate failure after changes to history but before committing the event.
        with sqlite3.connect(self.path) as db:
            db.execute("CREATE TRIGGER fail BEFORE INSERT ON changes "
                       "BEGIN SELECT RAISE(ABORT,'interrupted'); END")
        with self.assertRaisesRegex(sqlite3.IntegrityError, "interrupted"):
            self.a.edit(self.initial["score"], expected=token, actor="agent")
        db.close()
        self.assertEqual(ep.Workspace(self.path).snapshot(), self.state)
        self.assertEqual(self.b.changes(token), [])

    def test_concurrent_proposals_from_same_token(self):
        gate = Barrier(2)
        token = self.state["token"]

        def propose(client, name):
            score = client.snapshot()["score"]
            score["tracks"]["lead/a"]["name"] = name
            gate.wait(timeout=10)
            try:
                return client.edit(score, expected=token, actor=name)
            except ep.Conflict:
                return None

        with ThreadPoolExecutor(2) as pool:
            winners = list(filter(None, pool.map(propose, (self.a, self.b), ("one", "two"))))
        self.assertEqual(winners, [self.a.snapshot()])
        change, = self.b.changes(token)
        self.assertEqual(change["actor"], winners[0]["score"]["tracks"]["lead/a"]["name"])
        self.assertEqual(self.a.undo(expected=change["token"], actor="both")["score"],
                         self.state["score"])

    def test_workspace_binds_origin_and_new_evidence(self):
        token = self.state["token"]
        with self.assertRaises(FileExistsError):
            ep.create_workspace(self.base, self.path)
        other = ep.create_workspace(self.base.path, self.root / "other.sqlite")
        with self.assertRaises(ep.Conflict):
            other.edit([], expected=token, actor="other")
        with self.assertRaises(ValueError):
            other.changes(token)
        with self.assertRaises(ValueError):
            self.b.publish(self.root / "unbound.json", expected=None)

        source = self.root / "dry.wav"
        audio.write(source, np.full(8000, .2), 8000)
        score = self.state["score"]
        score["takes"]["pass"] = source.name
        score["clips"]["answer"] = dict(track="lead/a", take="pass", span=[0, 4000])
        state = self.a.edit(score, expected=token, actor="recorder")
        data = source.read_bytes()
        source.write_bytes(b"different")
        out = self.root / "publish.json"
        with self.assertRaisesRegex(ValueError, "input changed"):
            self.b.snapshot(verify=True)
        with self.assertRaisesRegex(ValueError, "input changed"):
            self.a.publish(out, expected=state["token"])
        self.assertFalse(out.exists())
        source.write_bytes(data)
        with self.assertRaises(ep.Conflict):
            self.b.publish(out, expected=token)
        published = self.a.publish(out, expected=state["token"], decision={"why": "test"})
        self.assertEqual(published.parent, self.base.id)
        self.assertEqual(published.project, self.b.snapshot(verify=True)["project"])
        self.assertEqual(self.base.diff(published)["tracks"], ["lead/a"])
        self.assertEqual(self.base.diff(published)["clips"], ["answer"])
        self.assertEqual(self.base.diff(published)["files"], ["dry.wav"])
        ep.export_session([published], self.root / "handoff")
        moved, = ep.open_session(self.root / "handoff")
        self.assertFalse(list((self.root / "handoff").glob("*.sqlite")))
        run = moved.render(fresh=True, store=self.root / "runs")
        np.testing.assert_array_equal(run.audio()[:, :4000], np.full((2, 4000), .2, dtype="f4"))
        self.assertFalse(run.audio()[:, 4000:].any())

    def test_plain_graph_and_original_evidence_survive_edit_and_undo(self):
        path = self.root / "bed.wav"
        audio.write(path, np.zeros(8000), 8000)
        raw = dict(version=1, frames=8000, rate=8000, output="bed",
                   nodes={"bed": dict(op="sample", files={"audio": path.name})})
        original = ep.save_revision(raw, self.root / "plain.json")
        ws = ep.create_workspace(original, self.root / "plain.sqlite")
        state = ws.snapshot()
        self.assertEqual(state["project"], original.project)
        with patch("endpin.workspace._sha", side_effect=AssertionError("rehashed original")):
            edit = ws.edit({"backing_gain": .8}, actor="client", expected=state["token"])
        undo = ws.undo(expected=edit["token"], actor="client")
        self.assertEqual(undo["project"], original.project)
        self.assertFalse(undo["can_undo"])
        path.write_bytes(b"stale")
        with self.assertRaisesRegex(ValueError, "input changed"):
            ws.snapshot(verify=True)

    def test_cli_handoff_between_processes(self):
        def command(action, *args, data=None, code=0):
            result = subprocess.run(
                [sys.executable, "-m", "endpin", "workspace", action, self.root / "cli.sqlite", *args],
                capture_output=True, text=True, input=json.dumps(data), timeout=15,
                                    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            self.assertEqual(result.returncode, code, result.stderr)
            return json.loads(result.stderr if code else result.stdout)

        start = command("create", self.base.path, "--expected", self.base.id, "--shared")
        self.assertEqual(command("show", "--verify"), start)
        first = command("edit", "-", "--actor", "one", "--expected", start["token"],
                        data=self.state["score"])
        self.assertEqual(first["score"], self.state["score"])
        conflict = command("undo", "--actor", "two", "--expected", start["token"], code=1)
        self.assertEqual(conflict["error"], "Conflict")
        self.assertEqual(conflict["current"], first["token"])
        second = command("undo", "--actor", "two", "--expected", first["token"])
        restored = command("redo", "--actor", "one", "--expected", second["token"])
        self.assertEqual(restored["score"], first["score"])
        events = command("changes", "--since", start["token"])
        self.assertEqual([e["actor"] for e in events], ["one", "two", "one"])
        out = self.root / "final.json"
        result = command("publish", "--out", out, "--expected", restored["token"])
        self.assertEqual(ep.open_revision(out, expected=result["id"]).score, first["score"])
