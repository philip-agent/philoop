"""Reachability and space accounting for an Airlathe store. Never load processor code."""

import json
import os
import re
import stat
from collections import Counter
from contextlib import contextmanager
from pathlib import Path

from . import _checkpoints, _planning
from .project import canonical, digest, sha, snapshot_files, validate

_KEY = re.compile("[a-f0-9]{64}")
_RUN = re.compile("[a-f0-9]{32}[.]json")
_KINDS = ("runs", "objects", "chunks", "projects", "assets")


def _stat(path, directory, *, missing=False):
    try:
        s = path.lstat()
    except FileNotFoundError:
        if missing:
            return None
        raise ValueError(f"missing store entry: {path}") from None
    if (getattr(s, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            or not (stat.S_ISDIR(s.st_mode) if directory else stat.S_ISREG(s.st_mode))):
        raise ValueError(f"expected a plain store {'directory' if directory else 'file'}: {path}")
    return s


def _root(store):
    root = Path(store).absolute()
    normalized = Path(os.path.abspath(root))
    # Check both spellings. A raw prefix can contain a link before "..", or a
    # missing component can hide a link that becomes reachable after normalization.
    for candidate in dict.fromkeys((root, normalized)):
        for path in reversed((candidate, *candidate.parents)):
            if _stat(path, True, missing=True) is None and path.name == "..":
                raise ValueError("cannot resolve store path through a missing directory")
    return normalized


def _lock(stream, exclusive):
    if os.name == "nt":
        import ctypes
        import msvcrt
        from ctypes import wintypes as w

        class Overlapped(ctypes.Structure):
            _fields_ = [("internal", ctypes.c_size_t), ("high", ctypes.c_size_t),
                        ("offset", w.DWORD), ("offset_high", w.DWORD), ("event", w.HANDLE)]

        fn = ctypes.WinDLL("kernel32", use_last_error=True).LockFileEx
        fn.argtypes = [w.HANDLE, w.DWORD, w.DWORD, w.DWORD, w.DWORD, ctypes.POINTER(Overlapped)]
        fn.restype = w.BOOL
        # Lock one byte beyond EOF, shared for jobs and exclusive for scans.
        flags = 1 | (2 if exclusive else 0)
        if not fn(msvcrt.get_osfhandle(stream.fileno()), flags, 0, 1, 0, ctypes.byref(Overlapped())):
            if ctypes.get_last_error() == 33:  # ERROR_LOCK_VIOLATION
                raise RuntimeError("Airlathe store busy, retry when jobs finish")
            raise ctypes.WinError(ctypes.get_last_error())
    else:
        import fcntl
        try:
            fcntl.flock(stream, (fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH) | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("Airlathe store busy, retry when jobs finish") from None


@contextmanager
def _locked(root, *, create, exclusive):
    if create:
        root.mkdir(parents=True, exist_ok=True)
    # Older v1 binaries and the standalone CLI must contend for this same file.
    path = root / ".endpin.lock"
    s = _stat(path, False, missing=True)
    if s is None and not create:
        # No jobs using the new protocol. Keep legacy and absent stores read-only.
        yield
        return
    if s and (s.st_nlink != 1 or s.st_size != 0):
        raise ValueError("invalid Airlathe lock file")
    with path.open("a+b" if create else "rb") as stream:
        if not os.path.samestat(os.fstat(stream.fileno()), _stat(path, False)):
            raise ValueError("store lock changed")
        _lock(stream, exclusive)
        yield  # Closing this handle releases only its own lock.


@contextmanager
def guard(store, *, create=True):
    """Hold a shared job lock. Pass create=False for reads without creating a store."""
    with _locked(_root(store), create=create, exclusive=False):
        yield


def _identifier(key):
    if not isinstance(key, str) or not _KEY.fullmatch(key):
        raise ValueError("invalid store identifier")
    return key


def _json(path):
    def unique(pairs):
        obj = dict(pairs)
        if len(obj) != len(pairs):
            raise ValueError(f"duplicate JSON field in {path}")
        return obj

    obj = json.loads(path.read_bytes(), object_pairs_hook=unique)
    if not isinstance(obj, dict):
        raise ValueError(f"expected a JSON object in {path}")
    return obj


def _retiring(root, retire):
    if isinstance(retire, (str, os.PathLike)):
        retire = [retire]
    names = set()
    for item in retire:
        path = Path(item).absolute()
        if _root(path.parent) != root / "runs" or not _RUN.fullmatch(path.name):
            raise ValueError("retire requires a manifest path directly inside this store's runs")
        names.add(path.name)
    return names


class _Scan:
    def __init__(self, root, retiring, verify):
        self.root, self.retiring, self.verify = root, retiring, verify
        self.entries = {k: {} for k in _KINDS}
        self.files = {}
        self.identities = {}
        self.sizes = {}
        self.hashes = {}
        self.keep = {k: set() for k in _KINDS}

    def _tree(self, path):
        # Enumerate each directory explicitly, never follow a link, and only
        # remove these exact files later. No recursive delete primitive.
        files, dirs = [], []
        pending = [path]
        while pending:
            p = pending.pop()
            if stat.S_ISDIR(p.lstat().st_mode):
                _stat(p, True)
                dirs.append(p)
                pending.extend(p.iterdir())
            else:
                s = self.files[p] = _stat(p, False)
                inode = (s.st_dev, s.st_ino or p)
                self.identities[p] = inode
                self.sizes[inode] = s.st_size
                files.append(p)
        return files, list(reversed(dirs))

    def _discover(self):
        for kind in _KINDS:
            base = self.root / kind
            if not _stat(base, True, missing=True):
                continue
            for p in sorted(base.iterdir()):
                if kind == "runs":
                    if p.name.startswith(".") and p.suffix == ".tmp":
                        continue
                    if not _RUN.fullmatch(p.name):
                        raise ValueError(f"unrecognized entry in runs: {p.name}")
                elif not _KEY.fullmatch(p.name):
                    continue  # Temporary publication directories and unmanaged names.
                _stat(p, kind in ("projects", "objects", "assets"))
                self.entries[kind][p.name] = self._tree(p)
        if self.retiring - self.entries["runs"].keys():
            raise ValueError("unknown run to retire")

    def _check_file(self, path, expected):
        _identifier(expected)
        if self.verify:
            inode = self.identities[path]
            if inode not in self.hashes:
                self.hashes[inode] = sha(path)
            if self.hashes[inode] != expected:
                raise ValueError(f"corrupt store file: {path}")

    def _layout(self, kind, key, names):
        base = self.root / kind / key
        files, folders = self.entries[kind][key]
        dirs = {base}
        for path in files:
            for parent in path.parents:
                if parent == base:
                    break
                dirs.add(parent)
        # Windows preserves the first spelling of a shared parent directory.
        # Compare project-relative paths using the filesystem's case rules.
        actual = {p.relative_to(base).as_posix() for p in files}
        if kind == "projects":
            actual = {Path(p) for p in actual}
            names = {Path(n) for n in names}
        if set(folders) != dirs or len(files) != len(names) or actual != names:
            raise ValueError(f"unexpected or missing file in {base}")
        return base

    def _object(self, key):
        files, _ = self.entries["objects"][key]
        folder = self.root / "objects" / key
        if folder / "meta.json" not in files:
            raise ValueError(f"missing object metadata: {folder}")
        meta = _json(folder / "meta.json")
        names = {"meta.json"}
        if "chunks" not in meta:
            names.add("audio.npy")
        if "state_sha256" in meta:
            names.add("state.bin")
        if "checkpoints" in meta:
            names.add("checkpoints.bin")
        self._layout("objects", key, names)
        _identifier(meta["sha256"])
        for field in ("rate", "channels", "frames"):
            value = meta["stats"][field]
            if type(value) is not int or value < 1:
                raise ValueError(f"invalid signal dimensions: {key}")
        if "recipe" in meta:
            _identifier(meta["recipe"])
        if "chunks" in meta:
            from . import _chunks
            _chunks.check_layout(folder, meta)
            for h in meta["chunks"]["hashes"]:
                if _identifier(h) not in self.entries["chunks"]:
                    raise ValueError("missing audio chunk")
            if self.verify:
                _chunks.verify(folder, meta)
        else:
            self._check_file(folder / "audio.npy", meta["sha256"])
            if self.verify:
                with (folder / "audio.npy").open("rb") as audio:
                    if audio.read(6) != b"\x93NUMPY":
                        raise ValueError("invalid audio file")
        if "state_sha256" in meta:
            self._check_file(folder / "state.bin", meta["state_sha256"])
        _checkpoints.check_layout(folder, meta)
        if self.verify:
            _checkpoints.verify(folder, meta)
        return meta

    def _project(self, key):
        files, _ = self.entries["projects"][key]
        path = self.root / "projects" / key / "project.json"
        if path not in files:
            raise ValueError("missing project file")
        p = _json(path)
        validate(p)
        names = snapshot_files(p)
        self._layout("projects", key, names | {"project.json"})
        if self.verify:
            hashes = {}
            for name in names:
                source = path.parent / name
                inode = self.identities[source]
                if inode not in self.hashes:
                    self.hashes[inode] = sha(source)
                hashes[name] = self.hashes[inode]
            if digest([p, hashes]) != key:
                raise ValueError(f"corrupt project snapshot: {path}")
        return p

    def _run(self, name, projects, objects):
        m = _json(self.root / "runs" / name)
        snap = _identifier(m["snapshot"])
        p = projects[snap]
        files = snapshot_files(p)
        if (not isinstance(m["files"], dict) or not isinstance(m["nodes"], dict)
                or not isinstance(m["environment"], dict)
                or files != set(m["files"]) or digest([p, m["files"]]) != snap
                or any(p[k] != m[k] for k in ("rate", "frames", "output"))
                or not isinstance(m["targets"], list)
                or set(validate(p, m["targets"])) != set(m["nodes"])):
            raise ValueError("run differs from snapshot")
        live = name not in self.retiring
        if live:
            self.keep["runs"].add(name)
            self.keep["projects"].add(snap)
            # Some legacy snapshots use private copies without parent assets.
            self.keep["assets"].update(_identifier(h) for h in m["files"].values())
        policy = _planning.retention(m.get("retain", "all"))
        recipes = _planning.recipes(p, validate(p, m["targets"]), m["files"], m["environment"])
        for node, info in m["nodes"].items():
            key = _identifier(info["key"])
            kept = policy == "all" or (policy == "targets" and node in m["targets"])
            if info.get("retained", True) is not kept:
                raise ValueError("invalid run retention")
            if not kept:
                continue
            meta = objects[key]
            _planning.check_reference(m, node, info, recipes[node])
            if any(canonical(info.get(k)) != canonical(meta.get(k)) for k in
                   ("sha256", "state_sha256", "stats", "checkpoints", "recipe", "chunks")):
                raise ValueError(f"run differs from object {key}")
            _checkpoints.check_contract(meta, p["nodes"][node], m["frames"], recipes[node])
            if live:
                self.keep["objects"].add(key)

    def scan(self):
        self._discover()
        for key in self.entries["assets"]:
            folder = self._layout("assets", key, {"data"})
            self._check_file(folder / "data", key)
        objects = {k: self._object(k) for k in self.entries["objects"]}
        projects = {k: self._project(k) for k in self.entries["projects"]}
        for name in self.entries["runs"]:
            self._run(name, projects, objects)
        for key in self.keep["objects"]:
            self.keep["chunks"].update(objects[key].get("chunks", {}).get("hashes", []))
        self.dead = {kind: sorted(items.keys() - self.keep[kind]) for kind, items in self.entries.items()}
        for key in self.dead["chunks"]:
            self._check_file(self.root / "chunks" / key, key)

    def _doomed(self):
        for kind in _KINDS:
            for key in self.dead[kind]:
                yield self.entries[kind][key]

    def report(self, budget, applied):
        usage = sum(self.sizes.values())
        dead = Counter(self.identities[p] for files, _ in self._doomed() for p in files)
        links = Counter(self.identities.values())
        reclaimable = sum(self.sizes[k] for k, n in dead.items() if n == links[k])
        after = usage - reclaimable
        return dict(bytes=usage, logical_bytes=sum(s.st_size for s in self.files.values()),
                    counts={k: len(v) for k, v in self.entries.items()},
                    candidates=self.dead, retired=self.dead["runs"], applied=applied,
                    reclaimable_bytes=reclaimable, projected_bytes=after, budget_bytes=budget,
                    over_budget_bytes=max(0, usage-budget) if budget is not None else None,
                    projected_over_budget_bytes=max(0, after-budget) if budget is not None else None)

    def remove(self):
        # Revalidate the complete set before any change. Remove manifests first,
        # then unreferenced content, so interruption cannot invalidate a kept run.
        for path, before in self.files.items():
            current = _stat(path, False)
            if (not os.path.samestat(before, current) or before.st_size != current.st_size
                    or before.st_mtime_ns != current.st_mtime_ns):
                raise ValueError(f"store changed while collecting: {path}")
        for files, dirs in self._doomed():
            for path in files:
                for parent in path.parents:
                    _stat(parent, True)
                    if parent == self.root:
                        break
                if not os.path.samestat(self.files[path], _stat(path, False)):
                    raise ValueError(f"file replaced while collecting: {path}")
                path.unlink()
            for path in dirs:
                _stat(path, True)
                path.rmdir()


def _inspect(store, retire, apply, budget_bytes, verify):
    if budget_bytes is not None and (type(budget_bytes) is not int or budget_bytes < 0):
        raise ValueError("budget_bytes must be a nonnegative integer")
    if type(apply) is not bool:
        raise ValueError("apply must be a boolean")
    root = _root(store)
    retiring = _retiring(root, retire)
    marked = _stat(root / ".endpin.lock", False, missing=True) is not None

    def checked_scan():
        scan = _Scan(root, retiring, verify)
        try:
            scan.scan()
        except (KeyError, TypeError, AttributeError, IndexError) as exc:
            raise ValueError(f"invalid store metadata: {exc}") from exc
        if verify and not marked and not scan.entries["runs"] and any(scan.entries.values()):
            raise ValueError("unrecognized store without a lock or run manifest")
        return scan

    if apply and not marked:
        # A lock also identifies a store after its final run is retired. Prove
        # legacy ownership before creating it, then rescan under the new lock.
        legacy = checked_scan()
        if not legacy.entries["runs"]:
            return legacy.report(budget_bytes, apply)  # Empty, nothing to remove.
        del legacy
    with _locked(root, create=apply, exclusive=True):
        scan = checked_scan()
        report = scan.report(budget_bytes, apply)
        if apply:
            scan.remove()
        return report


def inventory(store=".airlathe", *, budget_bytes=None):
    """Count managed content once per physical file. Compare usage to an optional byte budget."""
    return _inspect(store, (), False, budget_bytes, False)


def collect(store=".airlathe", *, retire=(), apply=False, budget_bytes=None):
    """Verify a deletion plan. Only apply=True removes orphaned data and explicitly retired runs."""
    return _inspect(store, retire, apply, budget_bytes, True)
