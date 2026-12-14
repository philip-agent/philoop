"""Optional Rust arrangement controls. Offline authoring never loads this library."""

import ctypes
import json
import os
import sys
from functools import lru_cache
from pathlib import Path


class UpgradeRequired(ValueError):
    """A valid release would upgrade an unapproved v1 workspace."""


def _library_path():
    name = {"win32": "endpin_session.dll", "darwin": "libendpin_session.dylib"}.get(
        sys.platform, "libendpin_session.so")
    return Path(os.environ.get("ENDPIN_SESSION_LIBRARY",
                               Path(__file__).parents[1] / "core" / "target" / "release" / name))


@lru_cache(maxsize=1)
def _library():
    path = _library_path().resolve(strict=True)
    dll = ctypes.CDLL(str(path))
    dll.endpin_session_v1.argtypes = [ctypes.c_char_p]
    dll.endpin_session_v1.restype = ctypes.c_void_p
    dll.endpin_free_v1.argtypes = [ctypes.c_void_p]
    dll.endpin_free_v1.restype = None
    return dll


def _invoke(method, handle, **options):
    api = _library()
    data = json.dumps(dict(method=method, id=handle, **options), allow_nan=False).encode()
    result = api.endpin_session_v1(data)
    try:
        reply = json.loads(ctypes.string_at(result))
    finally:
        api.endpin_free_v1(result)
    if "error" in reply:
        if reply.get("upgrade_required"):
            raise UpgradeRequired(reply["error"])
        raise ValueError(reply["error"])
    return reply["result"]


class NativeSession:
    """Open a trusted workspace with a stable editor ID. Use as a context manager."""

    def __init__(self, path, *, actor):
        self._handle = _invoke("open", 0, path=os.fspath(path), python=sys.executable, actor=actor)

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def close(self):
        """Stop and release the session. Observe pending writes with poll before closing."""
        _invoke("close", self._handle)
        self._handle = 0

    def prepare(self, *, block=128, output="manual"):
        """Admit supported sources for manual, paced or explicitly requested device playback."""
        _invoke("prepare", self._handle, block=block, output=output)

    def preflight(self):
        """Read the schema, workspace identity and proposed retention manifest."""
        return _invoke("preflight", self._handle)

    def prepare_audition(self, *, block=128, output="manual"):
        """Open a dry reference sink or reuse the current output without song admission."""
        _invoke("prepare_audition", self._handle, block=block, output=output)

    def audition_wav(self, path, *, epoch):
        """Play a trusted standalone WAV at the session rate using the captured Stop epoch."""
        _invoke("audition_wav", self._handle, path=os.fspath(path), epoch=epoch)

    def authorize_upgrade(self, preflight):
        """Permit a schema upgrade on the next real release for this exact preflight."""
        _invoke("authorize_upgrade", self._handle, preflight=preflight)

    def command(self, op, **options):
        """Issue audition, cancel, commit, undo, redo, play, seek or repeat. See docs/native.md."""
        return _invoke("command", self._handle, command=dict(op=op, **options))

    def operation_id(self, gesture):
        """Compute the durable release ID for a gesture before submitting it."""
        return _invoke("operation_id", self._handle, gesture=gesture)

    def poll(self):
        """Consume save receipts, external changes and errors in order."""
        return _invoke("poll", self._handle)

    def timing(self):
        """Inspect paced execution counts and durations in nanoseconds."""
        return _invoke("timing", self._handle)

    def status(self):
        """Inspect pending, saved and applied revisions and the engine position."""
        return _invoke("status", self._handle)

    def snapshot(self):
        """Copy the current resident score including transient edits."""
        return _invoke("snapshot", self._handle)

    def object(self, kind, key):
        """Inspect one current object and its resolved span, or None if removed."""
        return _invoke("object", self._handle, kind=kind, key=key)

    def retime(self, span, frames):
        """Preserve time units while moving or resizing a frame or beat span."""
        return _invoke("retime", self._handle, span=span, frames=frames)

    def stop(self):
        """Latch Stop independently of the control owner. Returns the new epoch."""
        return _invoke("stop", self._handle)

    def pull(self, frames):
        """Advance a manual sink. Return stereo float32 [2, frames] for tests."""
        import numpy as np
        return np.asarray(_invoke("pull", self._handle, frames=frames), dtype="f4").reshape(-1, 2).T

    def capture(self):
        """Drain the paced sink into a stereo float32 [2, frames] array."""
        import numpy as np
        return np.asarray(_invoke("capture", self._handle), dtype="f4").reshape(-1, 2).T
