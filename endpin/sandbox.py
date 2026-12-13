"""Explicit Docker isolation for ephemeral signal previews. Never call a host processor."""

import hashlib
import json
import math
import os
import re
import stat
import struct
import subprocess
import tempfile
import threading
import time
import uuid
from pathlib import Path

from .incremental import Preview
from .isolation import WorkerError
from .project import canonical, dependencies, validate


_MIB = 1024 * 1024
_MAX_JSON = 16 * _MIB
_MAX_INPUT = 256 * _MIB
_MAX_AUDIO = 128 * _MIB


def _check(path, *, directory=False):
    info = path.lstat()
    if (getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            or (not stat.S_ISDIR(info.st_mode) if directory else
                not stat.S_ISREG(info.st_mode) or info.st_nlink != 1)):
        raise ValueError("sandbox inputs must be regular, unlinked files in real directories")
    return info


def _check_directory(path):
    # Check from the filesystem root down. Resolving a nested project first
    # could turn a redirected parent into an apparently ordinary directory.
    directory = Path(path).absolute()
    for part in reversed((directory, *directory.parents)):
        _check(part, directory=True)
    return directory


def _input(root, name):
    # project.validate already rejects absolute paths, colons, backslashes and dot parts.
    # Inspect every component before following it, including Windows junctions.
    path = root
    parts = name.split("/")
    if parts[0].lower() == "project.json":
        raise ValueError("reserved sandbox filename")
    for part in parts:
        if (part.endswith((" ", ".")) or "\0" in part or
                re.fullmatch(r"(?i:con|conin\$|conout\$|aux|nul|prn|com[1-9¹²³]|lpt[1-9¹²³])",
                             part.split(".")[0].rstrip())):
            raise ValueError("invalid sandbox filename")
    for i, part in enumerate(parts):
        path /= part
        if i < len(parts)-1:
            _check(path, directory=True)
    before = _check(path)
    if not path.resolve(strict=True).is_relative_to(root):
        raise ValueError("sandbox input outside project root")
    stream = path.open("rb")
    try:
        if not os.path.samestat(os.fstat(stream.fileno()), before):
            raise ValueError("sandbox input changed while opening")
    except BaseException:
        stream.close()
        raise
    return stream


def _load_project(path):
    _check_directory(path.parent)
    before = _check(path)
    if before.st_size > _MAX_JSON:
        raise ValueError("project exceeds 16 MiB")
    with path.open("rb") as stream:
        if not os.path.samestat(before, os.fstat(stream.fileno())):
            raise ValueError("project changed while opening")
        data = stream.read(_MAX_JSON + 1)
    if len(data) > _MAX_JSON:
        raise ValueError("project exceeds 16 MiB")
    return json.loads(data.decode("utf-8-sig"))


def _request(project, root, targets, start, stop):
    if not isinstance(project, dict):
        path = Path(project)
        if root is None:
            root = path.parent
        project = _load_project(path)
    order = validate(project, targets)
    targets = list(targets or [project["output"]])
    if len(set(targets)) != len(targets):
        raise ValueError("duplicate sandbox target")
    if any(n["op"] == "plugin" for n in project["nodes"].values()):
        raise ValueError("sandbox does not load external plugins")
    if start is None and stop is None:
        start, stop = 0, project["frames"]
    if (type(start) is not int or type(stop) is not int or
            not 0 <= start < stop <= project["frames"] or project["rate"] >= 2**32):
        raise ValueError("invalid sandbox rate or preview interval")
    if (stop - start) * len(targets) * 4 > _MAX_AUDIO:
        raise ValueError("sandbox result exceeds 128 MiB, request a shorter interval")
    # Exclude unrelated branches and metadata. Neither may authorize additional host reads.
    subset = {k: v for k, v in project.items() if k not in ("metadata", "nodes")}
    subset["output"] = targets[0]
    subset["nodes"] = {name: project["nodes"][name] for name in order}
    files = sorted({f for node in subset["nodes"].values() for f in dependencies(node)})
    if files and root is None:
        raise ValueError("provide a dedicated project root for sandbox dictionary inputs")
    if len(files) > 4096:
        raise ValueError("too many sandbox inputs")
    return dict(project=subset, targets=targets, start=start, stop=stop, files=files), root


def _packet(stream, request, root):
    header = canonical(request)
    if len(header) > _MAX_JSON:
        raise ValueError("sandbox request exceeds 16 MiB")
    stream.write(struct.pack("<I", len(header)))
    stream.write(header)
    hashes = {}
    if request["files"]:
        root = _check_directory(root).resolve(strict=True)
    remaining = _MAX_INPUT
    for name in request["files"]:
        with _input(root, name) as src:
            size = os.fstat(src.fileno()).st_size
            if size > remaining:
                raise ValueError("sandbox inputs exceed 256 MiB")
            remaining -= size
            stream.write(struct.pack("<I", size))
            digest = hashlib.sha256()
            while size:
                data = src.read(min(_MIB, size))
                if not data:
                    raise ValueError("short sandbox input")
                digest.update(data)
                stream.write(data)
                size -= len(data)
            hashes[name] = digest.hexdigest()
    stream.seek(0)
    return hashes


def _docker():
    # Resolve the trusted CLI from explicit absolute PATH entries only. In
    # particular, avoid implicit Windows executable lookup in the current directory.
    exe = "docker.exe" if os.name == "nt" else "docker"
    for entry in os.get_exec_path():
        if os.path.isabs(entry) and Path(entry).resolve() != Path.cwd().resolve():
            path = Path(entry) / exe
            if path.is_file() and os.access(path, os.X_OK):
                return str(path.resolve())
    raise WorkerError("sandbox requires a local Docker CLI and Linux engine")


def _command(config, image, name, memory_mb, timeout):
    # A fresh CLI config avoids automatic Docker proxy credential injection.
    host = "npipe:////./pipe/docker_engine" if os.name == "nt" else "unix:///var/run/docker.sock"
    docker = [_docker(), "--config", str(config), "--host", host]
    run = [*docker, "run", "--name", name, "--rm", "--pull=never", "--interactive",
           "--network=none", "--read-only", "--cap-drop=ALL", "--user=65534:65534",
           "--security-opt=no-new-privileges=true", "--security-opt=seccomp=builtin",
           "--cgroupns=private", "--ipc=none", "--pids-limit=64", "--cpus=2", "--ulimit=core=0:0",
           "--ulimit=nofile=256:256", "--log-driver=none", "--no-healthcheck",
           f"--memory={memory_mb}m", f"--memory-swap={memory_mb}m",
           "--tmpfs", f"/tmp:rw,nosuid,nodev,noexec,mode=1777,size={memory_mb}m",
           "--workdir=/tmp", "--entrypoint=/usr/bin/timeout", image,
           "--signal=KILL", str(math.ceil(timeout)), "/usr/local/bin/python", "-I", "-B",
           "/opt/endpin/endpin/_sandbox_worker.py", str(memory_mb)]
    return run, [*docker, "rm", "--force", name]


def _run(packet, result, image, memory_mb, timeout, limit):
    with tempfile.TemporaryDirectory() as tmp:
        cmd, cleanup = _command(tmp, image, "endpin-" + uuid.uuid4().hex, memory_mb, timeout)
        env = dict(HOME=tmp, USERPROFILE=tmp, TMP=tmp, TEMP=tmp, TMPDIR=tmp)
        if os.name == "nt":
            env["SystemRoot"] = os.environ["SystemRoot"]
        # Treat stdout as hostile binary data. Never relay stderr, including
        # attacker-controlled terminal escapes, diagnostics or paths.
        try:
            proc = subprocess.Popen(cmd, cwd=tmp, env=env, stdin=packet,
                                    stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        except OSError as err:
            raise WorkerError("cannot start the sandbox Docker CLI") from err
        failures = []

        def drain():
            remaining = limit
            try:
                while data := proc.stdout.read(65536):
                    remaining -= len(data)
                    if remaining < 0:
                        raise ValueError("output limit")
                    result.write(data)
            except (ValueError, OSError) as err:
                failures.append(err)
                proc.kill()

        reader = threading.Thread(target=drain, daemon=True)
        reader.start()
        completed = False
        try:
            try:
                status = proc.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                raise WorkerError("sandbox timed out") from None
            reader.join()
            if failures:
                raise WorkerError("sandbox output exceeded its limit or could not be saved")
            if status:
                raise WorkerError(f"sandbox failed (exit {status}). Check the local Linux Docker "
                                  "engine, pinned image, limits and project")
            completed = True
        finally:
            if not completed:
                if proc.poll() is None:
                    proc.kill()
                proc.wait()
                try:
                    subprocess.run(cleanup, env=env, cwd=tmp, timeout=5, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                except (OSError, subprocess.TimeoutExpired):
                    pass  # Docker --rm and the in-container timer also bound a disconnected job.
            reader.join()
            proc.stdout.close()
        result.seek(0)


def _decode(result, request, image, hashes):
    import numpy as np
    from . import audio

    def exact(n):
        data = result.read(n)
        if len(data) != n:
            raise WorkerError("truncated sandbox result")
        return data

    if exact(4) != b"EPS1":
        raise WorkerError("invalid sandbox response")
    project, targets = request["project"], request["targets"]
    start, stop = request["start"], request["stop"]
    frames = stop - start
    stats, arrays = {}, {}
    remaining = _MAX_AUDIO
    for name in targets:
        channels, = struct.unpack("<H", exact(2))
        size = channels * frames * 4
        if not 1 <= channels <= 256 or size > remaining:
            raise WorkerError("invalid sandbox output dimensions")
        remaining -= size
        data = np.frombuffer(exact(size), dtype="<f4").reshape(channels, frames)
        if not np.isfinite(data).all():
            raise WorkerError("nonfinite sandbox result")
        arrays[name] = data
        stats[name] = audio.analyze(data, project["rate"])
    if result.read(1):
        raise WorkerError("trailing sandbox data")
    manifest = dict(execution="sandboxed", image=image, files=hashes, targets=targets,
                    stats=stats, start=start, stop=stop, rate=project["rate"], frames=frames,
                    project_frames=project["frames"], retain="targets")
    return Preview(manifest, arrays)


def sandbox(project, *, root=None, targets=None, start=None, stop=None, timeout=120,
            memory_mb=2048, image=None):
    """Execute a project in a locked-down Linux container and return an ephemeral Preview.

    Provide a locally built image ID via image or ENDPIN_SANDBOX_IMAGE. The host never
    executes project code or imports results into its persistent store. See docs/sandbox.md.
    """
    image = image if image is not None else os.environ.get("ENDPIN_SANDBOX_IMAGE")
    if not isinstance(image, str) or not re.fullmatch(r"sha256:[0-9a-f]{64}", image):
        raise ValueError("set image or ENDPIN_SANDBOX_IMAGE to a trusted local sha256: image ID")
    if (type(memory_mb) is not int or not 64 <= memory_mb <= 1_048_576 or
            type(timeout) not in (int, float) or not 0 < timeout <= 86_400):
        raise ValueError("invalid sandbox timeout or memory limit")
    begin = time.perf_counter()
    request, root = _request(project, root, targets, start, stop)
    with tempfile.TemporaryFile() as packet, tempfile.TemporaryFile() as result:
        hashes = _packet(packet, request, root)
        count = len(request["targets"])
        maximum = min(_MAX_AUDIO, count * (request["stop"] - request["start"]) * 256 * 4)
        _run(packet, result, image, memory_mb, timeout, 4 + 2 * count + maximum)
        preview = _decode(result, request, image, hashes)
    preview.manifest["wall_seconds"] = time.perf_counter() - begin
    return preview
