"""Entrypoint baked into the sandbox image. Never import user projects on the host."""

import contextlib
import json
import os
import struct
import sys
import tempfile
from pathlib import Path


def _limits(cgroup, memory_mb):
    # The launcher requires --cgroupns=private on both versions. The roots
    # exposed to this process are the container's own controller directories.
    if (cgroup / "cgroup.controllers").is_file():
        memory, pids = cgroup / "memory.max", cgroup / "pids.max"
        quota, period = map(int, (cgroup / "cpu.max").read_text().split())
        swap_ok = int((cgroup / "memory.swap.max").read_text()) == 0
    else:
        memory = cgroup / "memory" / "memory.limit_in_bytes"
        pids = cgroup / "pids" / "pids.max"
        quota = int((cgroup / "cpu" / "cpu.cfs_quota_us").read_text())
        period = int((cgroup / "cpu" / "cpu.cfs_period_us").read_text())
        combined = int((cgroup / "memory" / "memory.memsw.limit_in_bytes").read_text())
        swap_ok = 0 < combined <= memory_mb * 1024**2
    # Reject missing and unlimited ("max" or a very large number) controllers.
    if not (swap_ok and 0 < quota <= 2 * period and
            0 < int(memory.read_text()) <= memory_mb * 1024**2 and
            0 < int(pids.read_text()) <= 64):
        raise RuntimeError("sandbox cgroup limits not enforced")


def _preflight(memory_mb):
    """Require Linux process restrictions and cgroup limits before running any code."""
    status = dict(line.split(":", 1) for line in Path("/proc/self/status").read_text().splitlines())
    _limits(Path("/sys/fs/cgroup"), memory_mb)
    if (os.getuid() != 65534 or os.getgid() != 65534 or int(status["CapEff"], 16)
            or int(status["NoNewPrivs"]) != 1 or int(status["Seccomp"]) != 2
            or not os.statvfs("/").f_flag & os.ST_RDONLY
            or os.listdir("/sys/class/net") != ["lo"]):
        raise RuntimeError("sandbox isolation requirements not met")


def _process(packet, output, tmp):
    from airlathe._native import execute
    from airlathe.project import relative

    def size():
        return struct.unpack("<I", packet.read(4))[0]

    request = json.loads(packet.read(size()))
    source = tmp / "source"
    source.mkdir()
    for name in request["files"]:
        path = source / relative(name)
        path.parent.mkdir(exist_ok=True, parents=True)
        remaining = size()
        with path.open("xb") as dst:
            while remaining:
                chunk = packet.read(min(1024**2, remaining))
                if not chunk:
                    raise ValueError("truncated input")
                dst.write(chunk)
                remaining -= len(chunk)
    targets = request["targets"]
    with contextlib.redirect_stdout(sys.stderr):
        execute(tmp, action="preview", project=request["project"], root=str(source), store=str(tmp/"store"),
                targets=targets, start=request["start"], stop=request["stop"], fresh=True,
                retain="targets", destination=str(tmp), base=None)
    # This process, including its IPC writes, is untrusted. The parent checks the
    # frame count, widths, total length and numeric values and recomputes all stats.
    import numpy as np
    output.write(b"EPS1")
    for i in range(len(targets)):
        array = np.load(tmp / f"{i}.npy", allow_pickle=False, mmap_mode="r")
        if not 1 <= len(array) <= 256:
            raise ValueError("invalid output width")
        output.write(struct.pack("<H", len(array)))
        output.write(array.astype("<f4", copy=False).tobytes())


if __name__ == "__main__":
    _preflight(int(sys.argv[1]))
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from airlathe.worker import _legacy_imports
    _legacy_imports()
    with tempfile.TemporaryDirectory(dir="/tmp") as job:
        _process(sys.stdin.buffer, sys.stdout.buffer, Path(job))
