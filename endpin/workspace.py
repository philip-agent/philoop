"""Concurrent editing of one musical score, with durable, observable undo and redo."""

import hashlib
import json
import os
import sqlite3
import tempfile
import uuid
from contextlib import closing, contextmanager
from pathlib import Path

import airlathe as al

from .arrangement import arrange
from ._layout import validate_layout
from .revisions import Revision, _input, _plugins, _sha, open_revision


class Conflict(ValueError):
    """A different edit won. Read changes since expected before making another proposal."""

    def __init__(self, expected, current):
        self.expected, self.current = expected, current
        super().__init__(f"stale workspace token {expected!r}, current token is {current!r}")


def new_song(*, frames, rate=48000):
    """Create an editable stereo score over a silent backing with no external dependencies."""
    silence = dict(nodes={"zero": dict(op="control", value=0)}, outputs=["zero", "zero"])
    project = dict(version=1, frames=frames, rate=rate, output="silence",
                   nodes={"silence": dict(op="patch", graph=silence)})
    return arrange(project, dict(tracks={}, takes={}, clips={}, regions={},
                                 instruments={}, effects={}, notes={}))


def _encode(value):
    return json.dumps(value, allow_nan=False, separators=(",", ":"), sort_keys=True)


def _copy_tree(value):
    # Each path in a JSON document owns its value. Python producers can
    # reuse a template object for many tracks, even within one patch.
    if isinstance(value, dict):
        if not all(isinstance(key, str) for key in value):
            raise ValueError("expected string keys in a JSON object")
        return {key: _copy_tree(child) for key, child in value.items()}
    if isinstance(value, (list, tuple)):
        return [_copy_tree(child) for child in value]
    if value is None or isinstance(value, (str, bool, int, float)):
        return value
    raise ValueError("expected a JSON value")


def _edits(before, after, path=()):
    # Lists (for example the order of effects) are indivisible. Identifiers
    # are literal object keys, so no path escaping or numeric indexing is needed.
    for key in sorted(before.keys() | after.keys()):
        here = [*path, key]
        if key not in after:
            yield {"path": here}
        elif key not in before:
            yield {"path": here, "value": after[key]}
        elif isinstance(before[key], dict) and isinstance(after[key], dict):
            yield from _edits(before[key], after[key], here)
        elif _encode(before[key]) != _encode(after[key]):
            yield {"path": here, "value": after[key]}


def apply_edits(score, edits):
    """Apply a list of {path: [keys...], value: ...} to a copy. Omit value to remove the key."""
    if not isinstance(score, dict) or not isinstance(edits, list):
        raise ValueError("expected a score and a list of edits")
    result = _copy_tree(score)
    for edit in edits:
        if not isinstance(edit, dict) or edit.keys() not in ({"path"}, {"path", "value"}):
            raise ValueError("expected path and optional value")
        path = edit["path"]
        if not isinstance(path, list) or not path or not all(isinstance(k, str) for k in path):
            raise ValueError("expected a nonempty list of object keys")
        parent = result
        if (len(path) == 3 and path[:2] == ["tracks", "backing"] and "value" in edit
                and path[2] in ("gain", "pan", "mute", "solo", "name")
                and isinstance(parent.get("tracks"), dict)):
            parent["tracks"].setdefault("backing", {})
        for key in path[:-1]:
            parent = parent.get(key)
            if not isinstance(parent, dict):
                raise ValueError(f"missing object in edit path {path!r}")
        if "value" in edit:
            parent[path[-1]] = _copy_tree(edit["value"])
        elif path[-1] in parent:
            del parent[path[-1]]
        else:
            raise ValueError(f"cannot remove missing key at {path!r}")
    return result


_SCHEMA = """
CREATE TABLE workspace (identity TEXT, origin TEXT, revision TEXT, cursor INTEGER);
CREATE TABLE history (position INTEGER PRIMARY KEY, score TEXT NOT NULL);
CREATE TABLE files (name TEXT PRIMARY KEY, digest TEXT NOT NULL);
CREATE TABLE changes (sequence INTEGER PRIMARY KEY, action TEXT, actor TEXT,
                      gesture TEXT, edits TEXT);
PRAGMA user_version = 1;
"""

_CURRENT = """
CREATE TABLE operations (
    id TEXT PRIMARY KEY, sequence INTEGER UNIQUE NOT NULL, actor TEXT NOT NULL,
    action TEXT NOT NULL, target TEXT NOT NULL, edits TEXT NOT NULL, inverse TEXT NOT NULL);
PRAGMA user_version = 2;
"""
_GUARD = """CREATE TRIGGER writer_version BEFORE UPDATE OF cursor ON workspace
WHEN NEW.writer_serial != OLD.writer_serial+1
BEGIN SELECT RAISE(ABORT,'workspace upgraded, reopen with current Endpin'); END"""


def _guard(db):
    db.execute("ALTER TABLE workspace ADD COLUMN writer_serial INTEGER NOT NULL DEFAULT 0")
    db.execute(_GUARD)


def _archive(db, root, files):
    """Retain first-use bytes, including code, in the same transaction as the reference."""
    db.execute("CREATE TABLE IF NOT EXISTS evidence (digest TEXT, part INTEGER, data BLOB, "
               "PRIMARY KEY(digest,part))")
    for name, digest in files.items():
        if db.execute("SELECT 1 FROM evidence WHERE digest=?", (digest,)).fetchone():
            continue
        check = hashlib.sha256()
        with _input(root, name).open("rb") as source:
            part = 0
            while True:
                data = source.read(1024 * 1024)
                check.update(data)
                db.execute("INSERT INTO evidence VALUES (?,?,?)", (digest, part, data))
                part += 1
                if not data:
                    break
        if check.hexdigest() != digest:
            raise ValueError(f"workspace input changed: {name}")


def recover_input(workspace, name, destination):
    """Extract one archived input to a new path, even when the original is missing."""
    uri = Path(workspace).resolve(strict=True).as_uri() + "?mode=ro"
    dest = Path(destination)
    with closing(sqlite3.connect(uri, uri=True)) as db, db:
        db.execute("PRAGMA trusted_schema = OFF")
        db.execute("BEGIN")
        row = db.execute("SELECT digest FROM files WHERE name=?", (name,)).fetchone()
        if not row or not db.execute(
                "SELECT 1 FROM sqlite_master WHERE name='evidence'").fetchone():
            raise ValueError(f"no archive for {name}")
        check = hashlib.sha256()
        with tempfile.TemporaryDirectory(dir=dest.parent) as folder:
            tmp = Path(folder) / "input"
            found = False
            with tmp.open("xb") as out:
                for data, in db.execute("SELECT data FROM evidence WHERE digest=? ORDER BY part", row):
                    found = True
                    check.update(data)
                    out.write(data)
            if not found or check.hexdigest() != row[0]:
                raise ValueError(f"missing or corrupt archive for {name}")
            os.link(tmp, dest)
    return dest


@contextmanager
def _staged_database(parent, shared):
    if not shared:
        with tempfile.TemporaryDirectory(dir=parent) as scratch:
            yield Path(scratch) / "workspace"
        return

    # A hard link keeps the file's permissions. Create the file directly in
    # the project folder so it inherits the same rules as an ordinary sibling.
    path = parent / f".{uuid.uuid4().hex}.sqlite"
    path.touch(exist_ok=False)
    try:
        yield path
    finally:
        path.unlink(missing_ok=True)


def create_workspace(revision, path, *, shared=False, schema=1, retain_inputs=True):
    """Start a local editing database beside a verified revision. Never replaces a file.

    Set shared=True to use the project folder's normal file permissions for
    the database and its history. The default keeps private staging.
    Schema 1 can omit the initial input archive. Schema 2 retains all inputs.
    """
    if not isinstance(shared, bool):
        raise TypeError("shared must be a boolean")
    if type(schema) is not int or schema not in (1, 2):
        raise ValueError("expected schema 1 or 2")
    if not isinstance(retain_inputs, bool) or schema == 2 and not retain_inputs:
        raise ValueError("schema 2 requires input retention")
    if isinstance(revision, Revision):
        revision = open_revision(revision.path, expected=revision.id)
    else:
        revision = open_revision(revision)
    path = Path(path)
    if path.parent.resolve() != revision.path.parent:
        raise ValueError("create the workspace beside its revision")
    if os.path.lexists(path):
        raise FileExistsError(path)
    with _staged_database(revision.path.parent, shared) as db_path:
        with closing(sqlite3.connect(db_path)) as db, db:
            db.executescript(_SCHEMA)
            db.execute("INSERT INTO workspace VALUES (?,?,?,0)",
                       (uuid.uuid4().hex, revision.path.name, revision.id))
            db.execute("INSERT INTO history VALUES (0,?)", (_encode(revision.score),))
            files = revision._graph["metadata"]["endpin"]["files"]
            db.executemany("INSERT INTO files VALUES (?,?)", files.items())
            if retain_inputs:
                _archive(db, revision.path.parent, files)
            if schema == 2:
                db.executescript(_CURRENT)
                _guard(db)
        os.link(db_path, path)
    return Workspace(path)


class Workspace:
    """Open a trusted local score database. Each call sees a consistent transaction."""

    def __init__(self, path):
        self.path = Path(path).resolve(strict=True)
        self._validated_layout = None
        self._uri = self.path.as_uri() + "?mode=rw"
        with self._transaction() as db:
            self._identity, name, revision = db.execute(
                "SELECT identity,origin,revision FROM workspace").fetchone()
        origin = _input(self.path.parent, name)
        if origin.parent != self.path.parent or origin.name != name:
            raise ValueError("expected a sibling revision")
        self._base = open_revision(origin, expected=revision)

    @contextmanager
    def _transaction(self, *, write=False):
        with closing(sqlite3.connect(self._uri, uri=True)) as db, db:
            db.execute("PRAGMA trusted_schema = OFF")
            db.execute("BEGIN IMMEDIATE" if write else "BEGIN")
            version = db.execute("PRAGMA user_version").fetchone()[0]
            if version not in (1, 2):
                raise ValueError(f"unsupported workspace schema {version}")
            if write and bool(db.execute(
                    "SELECT 1 FROM sqlite_master WHERE name='operations'").fetchone()) != (version == 2):
                raise ValueError("inconsistent workspace schema")
            yield db

    def _token(self, sequence):
        return f"{self._identity}.{sequence}"

    def _head(self, db, expected):
        identity, cursor = db.execute("SELECT identity,cursor FROM workspace").fetchone()
        if identity != self._identity:
            raise ValueError("workspace was replaced")
        last = db.execute("SELECT sequence,action,actor,gesture FROM changes "
                          "ORDER BY sequence DESC LIMIT 1").fetchone()
        token = self._token(last[0] if last else 0)
        if expected is not None and token != expected:
            raise Conflict(expected, token)
        return cursor, token, last

    def _project(self, score):
        project = self._base.project
        if not score and "arrangement" not in project["metadata"]:
            return project
        return arrange(project, score)

    def _view(self, token, project, cursor, last):
        score = project["metadata"].get("arrangement", {}).get("score", {})
        return dict(token=token, origin=self._base.id, score=_copy_tree(score), project=project,
                    can_undo=cursor > 0, can_redo=cursor < last)

    def current_token(self):
        """Read just the latest edit token without compiling a score or opening its inputs."""
        with self._transaction() as db:
            return self._head(db, None)[1]

    def unretained_inputs(self):
        """Return name to hash pins for which there is no recoverable copy in SQLite."""
        with self._transaction() as db:
            self._head(db, None)
            if not db.execute("SELECT 1 FROM sqlite_master WHERE name='evidence'").fetchone():
                return dict(db.execute("SELECT name,digest FROM files"))
            return dict(db.execute("SELECT name,digest FROM files WHERE NOT EXISTS "
                                   "(SELECT 1 FROM evidence WHERE evidence.digest=files.digest)"))

    def export_v1(self, path, *, expected, before_upgrade=False):
        """Fork the current workspace or its pre-upgrade state for legacy tools, including redo."""
        path = Path(path)
        if not isinstance(expected, str) or path.parent.resolve() != self.path.parent:
            raise ValueError("provide the expected token and a sibling destination")
        with self._transaction() as db, _staged_database(self.path.parent, False) as stage:
            self._head(db, expected)
            if before_upgrade:
                if not db.execute("SELECT 1 FROM sqlite_master WHERE name='legacy_cut'").fetchone():
                    raise ValueError("no pre-upgrade checkpoint")
                limit, = db.execute("SELECT sequence FROM legacy_cut").fetchone()
                head = db.execute("SELECT origin,revision,cursor FROM legacy_head").fetchone()
                pins = db.execute("SELECT name,digest FROM legacy_files")
                rows = db.execute("SELECT position,score FROM legacy_history ORDER BY position")
            else:
                limit = int(expected.rsplit(".", 1)[1])
                head = db.execute("SELECT origin,revision,cursor FROM workspace").fetchone()
                pins = db.execute("SELECT name,digest FROM files")
                rows = db.execute("SELECT position,score FROM history ORDER BY position")
            with closing(sqlite3.connect(stage)) as out, out:
                out.executescript(_SCHEMA)
                # Independent writers must never be able to reuse a token on the fork.
                out.execute("INSERT INTO workspace VALUES (?,?,?,?)", (uuid.uuid4().hex, *head))
                out.executemany("INSERT INTO files VALUES (?,?)", pins)
                out.executemany("INSERT INTO changes VALUES (?,?,?,?,?)", db.execute(
                    "SELECT * FROM changes WHERE sequence<=? ORDER BY sequence", (limit,)))
                score = None
                for pos, encoded in rows:
                    value = json.loads(encoded)
                    score = apply_edits(score, value) if isinstance(value, list) else value
                    out.execute("INSERT INTO history VALUES (?,?)", (pos, _encode(score)))
                if db.execute("SELECT 1 FROM sqlite_master WHERE name='evidence'").fetchone():
                    _archive(out, self.path.parent, {})
                    table = "legacy_retained" if before_upgrade else "files"
                    out.executemany("INSERT INTO evidence VALUES (?,?,?)", db.execute(
                        f"SELECT * FROM evidence WHERE digest IN (SELECT digest FROM {table})"))
            os.link(stage, path)
        return Workspace(path)

    def snapshot(self, *, expected=None, verify=False):
        """Read the current token, score, compiled draft and history flags. Verify files on request."""
        with self._transaction() as db:
            cursor, token, _ = self._head(db, expected)
            score = self._score(db, cursor)
            last = db.execute("SELECT MAX(position) FROM history").fetchone()[0]
            if verify:
                files = dict(db.execute("SELECT name,digest FROM files"))
        project = self._project(score)
        if verify:
            self._verify_project(project, files)
        return self._view(token, project, cursor, last)

    def _verify_project(self, project, files=None):
        # A playing score can outlive its history row (gesture, undo, branch).
        # File identities are pinned on first use across the whole workspace.
        if files is None:
            with self._transaction() as db:
                self._head(db, None)
                files = dict(db.execute("SELECT name,digest FROM files"))
        self._base.verify()
        names = al.inspect_project(project)["files"]
        for name in names:
            if name not in files or _sha(_input(self.path.parent, name)) != files[name]:
                raise ValueError(f"workspace input changed: {name}")
        _plugins(project)
        return {name: files[name] for name in names}

    @staticmethod
    def _score(db, position):
        # v1 rows and full authoring writes are checkpoints. Native v2 writes
        # store one atomic path list relative to the preceding position.
        deltas = []
        for index, encoded in db.execute("SELECT position,score FROM history WHERE position<=? "
                                         "ORDER BY position DESC", (position,)):
            if index != position - len(deltas):
                break
            value = json.loads(encoded)
            if isinstance(value, dict):
                if not deltas:
                    return value
                return apply_edits(value, [e for group in reversed(deltas) for e in group])
            deltas.append(value)
        raise ValueError("nothing to undo or redo")

    def historical(self, token, *, verify=False):
        """Reconstruct a score from the immutable change log, including discarded redo branches."""
        with self._transaction() as db:
            _, _, last = self._head(db, None)
            seq = int(token.rsplit(".", 1)[-1])
            if token != self._token(seq) or not 0 <= seq <= (last[0] if last else 0):
                raise ValueError("unknown workspace token")
            initial = self._score(db, 0)
            edits = []
            events = db.execute("SELECT sequence,edits FROM changes WHERE sequence<=? "
                                "ORDER BY sequence", (seq,))
            count = 0
            for count, (index, data) in enumerate(events, 1):
                if index != count:
                    raise ValueError("gap in workspace history")
                edits.extend(json.loads(data))
            if count != seq:
                raise ValueError("incomplete workspace history")
        score = apply_edits(initial, edits)
        project = self._project(score)
        if verify:
            self._verify_project(project)
        return dict(token=token, origin=self._base.id, score=score, project=project)

    def receipt(self, operation):
        """Look up a native release/undo/redo even if its reply was lost or history branched."""
        with self._transaction() as db:
            self._head(db, None)
            if db.execute("PRAGMA user_version").fetchone()[0] == 1:
                return None
            row = db.execute("SELECT sequence,actor,action,target,edits,inverse FROM operations "
                             "WHERE id=?", (operation,)).fetchone()
            if row:
                sequence, actor, action, target, edits, inverse = row
                return dict(operation=operation, token=self._token(sequence), actor=actor,
                            action=action, target=target, edits=json.loads(edits),
                            inverse=json.loads(inverse))

    def changes(self, since, *, limit=100):
        """Read ordered changes after a snapshot or event token. Resume at the last returned token."""
        if type(limit) is not int or limit < 1 or not isinstance(since, str):
            raise ValueError("expected a token and a positive integer limit")
        sequence = int(since.rsplit(".", 1)[-1])
        with self._transaction() as db:
            _, _, last = self._head(db, None)
            if (since != self._token(sequence) or sequence < 0
                    or sequence > (last[0] if last else 0)):
                raise ValueError("unknown workspace token")
            rows = db.execute("SELECT sequence,action,actor,gesture,edits FROM changes "
                              "WHERE sequence > ? ORDER BY sequence LIMIT ?", (sequence, limit))
            return [dict(token=self._token(seq), action=action, actor=actor,
                         gesture=gesture, edits=json.loads(edits))
                    for seq, action, actor, gesture, edits in rows]

    def edit(self, edits, *, expected, actor, gesture=None):
        """Atomically apply a list of path edits or replace the score with a complete dict."""
        if not isinstance(edits, (list, dict)):
            raise ValueError("expected a list of edits or a complete score")
        return self._change("edit", expected, actor, gesture, edits)

    def undo(self, *, expected, actor):
        """Undo one global edit or continuous gesture. Returns a new token even after undo."""
        return self._change("undo", expected, actor)

    def redo(self, *, expected, actor):
        """Reapply the last undone edit. Editing after undo clears the redo stack."""
        return self._change("redo", expected, actor)

    def _change(self, action, expected, actor, gesture=None, edits=None):
        if (not isinstance(expected, str) or not isinstance(actor, str) or not actor.strip()
                or gesture is not None and (not isinstance(gesture, str) or not gesture.strip())):
            raise ValueError("provide a token, actor and optional nonempty gesture")
        with self._transaction() as db:
            cursor, token, last = self._head(db, expected)
            before = self._score(db, cursor)
            end = db.execute("SELECT MAX(position) FROM history").fetchone()[0]
            files = dict(db.execute("SELECT name,digest FROM files"))
            if action != "edit":
                cursor += -1 if action == "undo" else 1
                after = self._score(db, cursor)
        if action == "edit":
            after = _copy_tree(edits) if isinstance(edits, dict) else apply_edits(before, edits)

        # Compilation and first-use file reads stay outside the writer lock.
        project = self._project(after)
        changes = list(_edits(before, after))
        if action == "edit" and not changes:
            return self.snapshot(expected=token)
        paths = [e["path"] for e in changes]
        # Older clients can have saved a known invalid layout. Check the
        # first proposal against each new head, then reuse that check while
        # this writer makes changes that leave all routing intact.
        if self._validated_layout != token or any(
                path[0] in ("takes", "instruments", "effects")
                or path[0] == "clips" and (len(path) < 3 or path[2] in ("track", "take"))
                or path[0] == "tracks" and (len(path) < 3 or path[2] in ("instruments", "effects"))
                for path in paths):
            validate_layout(project, self.path.parent)
        new_files = {}
        # A previously discarded input can re-enter the score with the same
        # name. Verify that pin again, without reading audio on fader edits.
        prior = files
        if any(p[0] in ("takes", "instruments", "effects") for p in paths):
            prior = set(al.inspect_project(self._project(before))["files"])
        for name in al.inspect_project(project)["files"]:
            if name in prior and name in files:
                continue
            actual = _sha(_input(self.path.parent, name))
            if name in files and actual != files[name]:
                raise ValueError(f"workspace input changed: {name}")
            new_files[name] = actual
        with self._transaction(write=True) as db:
            self._head(db, token)
            if action == "edit":
                db.execute("DELETE FROM history WHERE position>?", (cursor,))
                if not (gesture and last and last[1:] == ("edit", actor, gesture)):
                    cursor += 1
                end = cursor
                db.execute("INSERT OR REPLACE INTO history VALUES (?,?)", (cursor, _encode(after)))
            db.executemany("INSERT INTO files VALUES (?,?)",
                           ((k, v) for k, v in new_files.items() if k not in files))
            if db.execute("PRAGMA user_version").fetchone()[0] == 2:
                _archive(db, self.path.parent, new_files)
                # Also fence clients on schema 2 from the first native release.
                if not db.execute("SELECT 1 FROM pragma_table_info('workspace') "
                                  "WHERE name='writer_serial'").fetchone():
                    _guard(db)
                db.execute("UPDATE workspace SET cursor=?,writer_serial=writer_serial+1", (cursor,))
            else:
                db.execute("UPDATE workspace SET cursor=?", (cursor,))
            seq = db.execute("INSERT INTO changes(action,actor,gesture,edits) VALUES (?,?,?,?)",
                             (action, actor, gesture, _encode(changes))).lastrowid
        self._validated_layout = self._token(seq)
        return self._view(self._token(seq), project, cursor, end)

    def publish(self, path, *, expected, decision=None):
        """Freeze exactly the selected state as a child of the original revision, leaving edits open."""
        if not isinstance(expected, str):
            raise ValueError("expected a workspace token")
        state = self.snapshot(expected=expected, verify=True)
        return self._base.branch(path, project=state["project"], decision=decision)
