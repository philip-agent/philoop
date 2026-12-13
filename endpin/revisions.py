"""Verified musical revisions. Every revision is also an ordinary Airlathe v1 graph."""

import hashlib
import json
import os
import shutil
import tempfile
from copy import deepcopy
from dataclasses import dataclass, field
from functools import wraps
from pathlib import Path

import airlathe as al

from .arrangement import _digest, _is_digest, _is_revision, arrange, route


def _sha(path):
    if not path.is_file():
        raise ValueError(f"missing or non-regular input: {path}")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def _input(root, name):
    # Airlathe validates all declared names before we follow any of them.
    path = (root / name).resolve()
    if not path.is_relative_to(root):
        raise ValueError(f"input escapes project: {name}")
    return path


def _publish(path, document):
    # Publish only complete files. Two operators proposing the same destination
    # must never replace one another's work.
    data = (json.dumps(document, sort_keys=True, indent=2, allow_nan=False) + "\n").encode()
    tmp = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
    try:
        with tmp:
            tmp.write(data)
        os.link(tmp.name, path)
    finally:
        Path(tmp.name).unlink(missing_ok=True)
    return data


def _plugins(graph, *, pin=False):
    for node in graph["nodes"].values():
        if node["op"] != "plugin":
            continue
        sha = _sha(Path(node["path"]))
        if pin:
            node.setdefault("binary_sha256", sha)
        if node.get("binary_sha256") != sha:
            raise ValueError(f"plugin missing pin or changed: {node['path']}")


def _fingerprint(root, name, hashes):
    source = _input(root, name)
    if source not in hashes:
        hashes[source] = _sha(source)
    return hashes[source]


def _verify(graph, root, hashes):
    for name, expected in graph["metadata"]["endpin"]["files"].items():
        if _fingerprint(root, name, hashes) != expected:
            raise ValueError(f"revision input changed: {name}")
    _plugins(graph)


def _check_arrangement(graph):
    # A valid ID alone cannot show that a producer compiled its latest score.
    metadata = graph["metadata"]
    if "arrangement" in metadata:
        arrangement = metadata["arrangement"]
        if not isinstance(arrangement, dict) or "score" not in arrangement:
            raise ValueError("invalid arrangement metadata")
        if _digest(arrange(graph, arrangement["score"])) != _digest(graph):
            raise ValueError("score differs from compiled nodes; recompile with arrange")


def _read_record(graph, expected=None):
    """Validate in memory. Reading a declaration must never open its inputs."""
    info = al.inspect_project(graph)
    metadata = graph.get("metadata")
    record = metadata.get("endpin") if isinstance(metadata, dict) else None
    if (not isinstance(record, dict) or type(record.get("version")) is not int
            or record["version"] != 1):
        raise ValueError("expected an Endpin v1 revision")
    if (set(record) != {"version", "id", "parent", "files", "decision"}
            or not isinstance(record["decision"], dict)
            or record["parent"] is not None and not _is_digest(record["parent"])
            or not isinstance(record["files"], dict)
            or sorted(record["files"]) != info["files"]
            or not all(_is_digest(sha) for sha in record["files"].values())):
        raise ValueError("invalid revision or incomplete input list")
    unsigned = deepcopy(graph)
    identity = unsigned["metadata"]["endpin"].pop("id")
    if identity != _digest(unsigned):
        raise ValueError("revision contents changed")
    if expected is not None and expected != identity:
        raise ValueError("unexpected revision id")
    del unsigned["metadata"]["endpin"]
    _check_arrangement(unsigned)
    return record


def _load(path, expected, hashes=None):
    graph = al.load(path)
    _read_record(graph, expected)
    _verify(graph, path.parent, {} if hashes is None else hashes)
    return graph


def inspect_revision(path):
    """Read the decision, lineage, file hashes and executable declarations without opening inputs."""
    graph = al.load(path)
    record = _read_record(graph)
    return dict(record, project=al.inspect_project(graph))


def open_revision(path, *, expected=None):
    """Verify a local revision, including all declared files and native binaries, without executing it."""
    path = Path(path).resolve()
    graph = _load(path, expected)
    return Revision(path, graph["metadata"]["endpin"]["id"], graph)


def save_revision(project, path, *, decision=None):
    """Freeze a graph and a JSON decision in a new file beside its trusted declared inputs."""
    return _save(project, path, decision, parent=None, hashes={})


def _save(project, path, decision, parent, hashes):
    dest = Path(path)
    root = dest.parent.resolve(strict=True)
    if isinstance(project, dict):
        graph = deepcopy(project)
    else:
        source = Path(project).resolve()
        if source.parent != root:
            raise ValueError("save the revision beside the original project to preserve asset paths")
        graph = al.load(source)
    info = al.inspect_project(graph)
    metadata = graph.setdefault("metadata", {})
    if not isinstance(metadata, dict) or "endpin" in metadata:
        raise ValueError("expected object metadata without a revision; use Revision.branch to edit")
    _check_arrangement(graph)
    if decision is None:
        decision = {}
    if not isinstance(decision, dict):
        raise ValueError("decision must be a JSON object")
    _plugins(graph, pin=True)
    files = {name: _fingerprint(root, name, hashes) for name in info["files"]}
    record = dict(version=1, parent=parent, decision=deepcopy(decision), files=files)
    metadata["endpin"] = record
    al.validate(graph)
    record["id"] = _digest(graph)
    al.validate(graph)
    path = root / dest.name
    data = _publish(path, graph)
    return Revision(path, record["id"], json.loads(data))


def _changes(left, right):
    return sorted(key for key in left.keys() | right.keys()
                  if key not in left or key not in right or _digest(left[key]) != _digest(right[key]))


@dataclass(frozen=True)
class Revision:
    """A verified version with copy-on-edit data. Use open_revision or save_revision to create one."""

    path: Path
    id: str
    _graph: dict = field(repr=False, compare=False)

    @property
    def parent(self):
        return self._graph["metadata"]["endpin"]["parent"]

    @property
    def decision(self):
        return deepcopy(self._graph["metadata"]["endpin"]["decision"])

    @property
    def project(self):
        """An editable graph without the previous revision seal."""
        graph = deepcopy(self._graph)
        del graph["metadata"]["endpin"]
        return graph

    @property
    def score(self):
        """An editable copy of the score, or an empty score for an unarranged graph."""
        return deepcopy(self._graph["metadata"].get("arrangement", {}).get("score", {}))

    def verify(self):
        """Check the on-disk revision against the identity originally opened."""
        _load(self.path, self.id)
        return True

    def diff(self, other):
        """Name changed fields, clips, nodes and input bytes between two opened versions."""
        before, after = self._graph, other._graph
        a, b = before["metadata"], after["metadata"]
        left, right = self.score, other.score
        return dict(before=self.id, after=other.id,
                    files=_changes(a["endpin"]["files"], b["endpin"]["files"]),
                    decision=_changes(a["endpin"]["decision"], b["endpin"]["decision"]),
                    score=_changes(left, right),
                    clips=_changes(left.get("clips", {}), right.get("clips", {})),
                    tracks=_changes(left.get("tracks", {}), right.get("tracks", {})),
                    instruments=_changes(left.get("instruments", {}), right.get("instruments", {})),
                    effects=_changes(left.get("effects", {}), right.get("effects", {})),
                    notes=_changes(left.get("notes", {}), right.get("notes", {})),
                    regions=_changes(left.get("regions", {}), right.get("regions", {})),
                    nodes=_changes(before["nodes"], after["nodes"]),
                    metadata=[key for key in _changes(a, b) if key != "endpin"],
                    graph=[key for key in _changes(before, after) if key not in ("metadata", "nodes")])

    def branch(self, path, *, score=None, project=None, decision=None):
        """Publish a child beside this revision. Supply a score or an arbitrary new graph."""
        if Path(path).parent.resolve() != self.path.parent:
            raise ValueError("branch beside the parent to preserve asset paths")
        if score is not None and project is not None:
            raise ValueError("supply either a score or a project")
        hashes = {}
        _load(self.path, self.id, hashes)
        if project is None:
            project = self.project
            if score is not None:
                project = arrange(project, score)
        return _save(project, path, decision, parent=self.id, hashes=hashes)

    def preview(self, region, **options):
        """Verify then audition a named region or frame pair of a trusted revision."""
        graph = _load(self.path, self.id)
        start, stop = route(graph, [region])[0]
        return al.preview(graph, root=self.path.parent, start=start, stop=stop, **options)

    def render(self, **options):
        """Verify then render a trusted revision into an Airlathe store."""
        graph = _load(self.path, self.id)
        return al.render(graph, root=self.path.parent, **options)


def _checked_call(fn):
    @wraps(fn)
    def run(project, **options):
        if isinstance(project, dict):
            graph = project
        else:
            path = Path(project).resolve()
            graph = al.load(path)
            if options.get("root") is None:
                options["root"] = path.parent
        if _is_revision(graph):
            _read_record(graph)
            _verify(graph, Path(options.get("root") or ".").resolve(), {})
        return fn(graph, **options)
    return run


# Keep the ordinary project API while also guarding callers that pass a
# revision directly, including bridges that use load() followed by preview().
preview = _checked_call(al.preview)
render = _checked_call(al.render)


def _filename(name):
    if (not isinstance(name, str) or not name or name in (".", "..")
            or name.casefold() == "session.json" or any(c in name for c in "/\\:\x00")):
        raise ValueError("expected a revision filename beside session.json")
    return name


def export_session(revisions, directory):
    """Copy selected revisions and their declared files once into a new portable directory."""
    entries, graphs, sources, hashes = [], {}, {}, {}
    for item in revisions:
        path = item.path if isinstance(item, Revision) else Path(item).resolve()
        expected = item.id if isinstance(item, Revision) else None
        name = _filename(path.name)
        if name in graphs:
            raise ValueError(f"duplicate revision filename: {name}")
        graph = _load(path, expected, hashes)
        graphs[name] = graph
        entries.append(dict(project=name, id=graph["metadata"]["endpin"]["id"]))
        for relative, sha in graph["metadata"]["endpin"]["files"].items():
            if relative in sources and sources[relative][1] != sha:
                raise ValueError(f"conflicting versions of input: {relative}")
            sources[relative] = (_input(path.parent, relative), sha)
    if not entries:
        raise ValueError("select at least one revision")
    # Publish the index last. A failure cannot leave a partial export that
    # looks like a usable session. Never merge with existing user files.
    dest = Path(directory).resolve()
    if dest.exists():
        raise FileExistsError(dest)
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as temporary:
        stage = Path(temporary) / "session"
        stage.mkdir()
        for name, (source, sha) in sources.items():
            target = stage / name
            target.parent.mkdir(parents=True, exist_ok=True)
            with source.open("rb") as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst)
            if _sha(target) != sha:
                raise ValueError(f"input changed during export: {name}")
        for name, graph in graphs.items():
            _publish(stage / name, graph)
        _publish(stage / "session.json", dict(version=1, revisions=entries))
        stage.rename(dest)
    return dest / "session.json"


def open_session(directory):
    """Open all revisions named by an exported session in order, checking ids and inputs."""
    root = Path(directory).resolve()
    index = json.loads(_input(root, "session.json").read_text(encoding="utf-8"))
    if (not isinstance(index, dict) or set(index) != {"version", "revisions"}
            or type(index["version"]) is not int or index["version"] != 1
            or not isinstance(index["revisions"], list) or not index["revisions"]):
        raise ValueError("expected an Endpin v1 session index")
    revisions, hashes = {}, {}
    for entry in index["revisions"]:
        if (not isinstance(entry, dict) or set(entry) != {"project", "id"}
                or not _is_digest(entry["id"])):
            raise ValueError("invalid revision entry")
        name = _filename(entry["project"])
        path = _input(root, name)
        if path in revisions or path.parent != root:
            raise ValueError(f"invalid or duplicate revision path: {name}")
        graph = _load(path, entry["id"], hashes)
        revisions[path] = Revision(path, entry["id"], graph)
    return list(revisions.values())
