"""Crash and resource containment for trusted programs. No security sandbox."""

import ctypes
import json
import math
import os
import signal
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

from .project import canonical


class WorkerError(RuntimeError):
    """A job failed without publishing a successful run."""


def _job(proc, memory):
    """Assign the waiting child to a kill-on-close, memory-limited Windows job."""
    from ctypes import wintypes as w
    c = ctypes
    size = c.c_size_t

    class Basic(c.Structure):
        _fields_ = [("cpu", c.c_int64 * 2), ("flags", w.DWORD), ("min", size),
                    ("max", size), ("active", w.DWORD), ("affinity", size),
                    ("priority", w.DWORD), ("scheduling", w.DWORD)]

    class Limits(c.Structure):
        _fields_ = [("basic", Basic), ("io", c.c_uint64 * 6), ("process", size),
                    ("memory", size), ("peak_process", size), ("peak", size)]

    kernel = c.WinDLL("kernel32", use_last_error=True)
    create = kernel.CreateJobObjectW
    create.restype = w.HANDLE
    handle = create(None, None)
    if not handle:
        raise c.WinError(c.get_last_error())
    handle = w.HANDLE(handle)
    info = Limits()
    info.basic.flags = 0x2000 | 0x200  # KILL_ON_JOB_CLOSE | JOB_MEMORY
    info.memory = memory
    if not (kernel.SetInformationJobObject(handle, 9, c.byref(info), c.sizeof(info))
            and kernel.AssignProcessToJobObject(handle, w.HANDLE(int(proc._handle)))):
        err = c.get_last_error()
        kernel.CloseHandle(handle)
        raise c.WinError(err)
    return lambda: kernel.CloseHandle(handle)


def child_limits(memory):
    if os.name == "nt":
        ctypes.windll.kernel32.SetErrorMode(0x0001 | 0x0002 | 0x8000)
    else:
        import resource
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
        if sys.platform.startswith("linux"):
            resource.setrlimit(resource.RLIMIT_AS, (memory, memory))


def worker_environment():
    """Use the same Python defaults for monitor inserts and Batch replay."""
    env = dict(os.environ, PYTHONHASHSEED="0", OPENBLAS_NUM_THREADS="1",
               OMP_NUM_THREADS="1", MKL_NUM_THREADS="1", PYTHONUTF8="1")
    # The worker always uses -P for bootstrap. Preserve the caller's own
    # safe-path policy separately, including a command-line -P.
    if sys.flags.safe_path:
        env["PYTHONSAFEPATH"] = "1"
    return env


def call(request, timeout, memory_mb):
    if not math.isfinite(timeout) or timeout <= 0 or type(memory_mb) is not int or memory_mb < 1:
        raise ValueError("timeout and memory_mb must be positive")
    env = worker_environment()
    # Pass this installation's worker as one path, even if its directory
    # contains a legal PYTHONPATH separator. The worker sets import order.
    worker = Path(__file__).resolve().with_name("worker.py")
    with tempfile.TemporaryDirectory() as tmp:
        job = Path(tmp)
        (job / "request.json").write_bytes(canonical(request))
        proc = subprocess.Popen([sys.executable, "-P", str(worker), str(job),
                                 str(memory_mb << 20)], env=env, stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                start_new_session=os.name != "nt")
        tail = bytearray()

        def drain():
            while chunk := proc.stdout.read(8192):
                tail.extend(chunk)
                del tail[:-8192]

        reader = threading.Thread(target=drain, daemon=True)
        reader.start()
        close = None
        expired = False
        try:
            if os.name == "nt":
                close = _job(proc, memory_mb << 20)
            # The child cannot run any project or plugin code until assignment succeeds.
            proc.stdin.close()
            proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            expired = True
        finally:
            if close:
                close()
            elif os.name != "nt":
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            if proc.poll() is None:
                proc.kill()
            proc.wait()
            proc.stdin.close()
            reader.join()
            proc.stdout.close()
        result = job / "result.json"
        if expired or proc.returncode or not result.is_file():
            reason = f"timeout after {timeout}s" if expired else f"exit {proc.returncode}"
            stage = job / "stage"
            where = stage.read_text("utf8") if stage.exists() else "startup"
            raise WorkerError(f"{where}: worker {reason}\n{tail.decode('utf8', 'replace')}")
        payload = json.loads(result.read_bytes())
        if tail:
            payload["log_tail"] = tail.decode("utf-8", "replace")
        return payload
