"""Control a persistent stereo engine. No audio work runs in Python."""
import ctypes as C
import json
import os
from functools import lru_cache
from pathlib import Path

from . import _native
from .project import canonical


@lru_cache(maxsize=1)
def _functions():
    dll = _native.library()[0]._dll
    call, epoch, close = dll.airlathe_session_v1, dll.airlathe_epoch_v1, dll.airlathe_close_v1
    call.argtypes = [C.c_void_p, C.c_char_p, C.c_size_t, _native._CALLBACK]
    call.restype = C.c_void_p
    epoch.argtypes = [C.c_void_p, C.c_bool]
    epoch.restype = C.c_uint64
    close.argtypes = [C.c_void_p]
    close.restype = None
    return call, epoch, close


class _Owner:
    # Each call retains this object across the GIL-free interval, including
    # concurrent stop and close. The last reference releases the handle.
    handle = None

    def __init__(self, options):
        self.call, self.epoch, self.release = _functions()
        self.invoke(options)

    def __del__(self):
        if self.handle:
            self.release(self.handle)

    def invoke(self, request):
        raw = canonical(request)
        received = []

        @_native._CALLBACK
        def receive(event, address, length):
            received.append((event, C.string_at(address, length)))
            return 0

        result = self.call(self.handle, raw, len(raw), receive)
        if not result:
            raise ValueError(received[-1][1].decode() if received else "session call failed")
        if self.handle is None:
            self.handle = result
            return
        event, data = received[0]
        if event == 4:
            import numpy as np
            return np.frombuffer(data, dtype=np.float32).reshape(-1, 2).T
        return json.loads(data)


class Playback:
    """Persistent stereo session. Select manual, paced or device output explicitly."""

    def __init__(self, rate=48000, block=128, output="manual"):
        from .transport import BINARY
        self._handle = _Owner(dict(rate=rate, block=block, output=output,
                                   binary=str(os.environ.get("AIRLATHE_AUDIO", BINARY))))

    @property
    def _owner(self):
        if self._handle is None:
            raise RuntimeError("closed playback session")
        return self._handle

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        """Latch Stop and release once any in-flight calls have returned."""
        handle, self._handle = self._handle, None
        if handle is not None:
            handle.epoch(handle.handle, True)

    def epoch(self):
        """Capture a start token before preparing or queuing Play."""
        owner = self._owner
        return owner.epoch(owner.handle, False)

    def stop(self):
        """Latch silence independently of submit and return the new epoch."""
        owner = self._owner
        return owner.epoch(owner.handle, True)

    def status(self):
        """Read output clock, applied revision, transport position and diagnostics."""
        return self._owner.invoke("status")

    def timing(self):
        """Read cumulative paced-sink diagnostics. Durations are in nanoseconds."""
        return self._owner.invoke("timing")

    def wav(self, id, path):
        """Admit a mono or stereo WAV and return its length in source frames."""
        return self._owner.invoke(dict(wav=dict(id=id, path=str(Path(path).resolve()))))

    def media_duration(self, id):
        """Return unit-speed duration in session frames, rounded up."""
        return self._owner.invoke(dict(media_duration=id))

    def pcm(self, id, samples):
        """Admit a finite float array with shape (2, frames)."""
        import numpy as np
        x = np.asarray(samples, dtype=np.float32)
        if x.ndim != 2 or x.shape[0] != 2:
            raise ValueError("expected stereo PCM")
        self._owner.invoke(dict(pcm=dict(id=id, data=x.T.tolist())))

    def submit(self, base, revision, edits):
        """Queue one atomic revision. See docs/session.md for edit payloads."""
        self._owner.invoke(dict(submit=dict(base=base, revision=revision, edits=edits)))

    def play(self, epoch, visits, *, repeat=False, visit=0, frame=None):
        """Start or seek to an absolute frame within the indexed visit."""
        self._owner.invoke(dict(play=dict(epoch=epoch, visits=visits, repeat=repeat,
                                          visit=visit, frame=frame)))

    def set_repeat(self, epoch, repeat):
        """Change repeat without seeking."""
        self._owner.invoke(dict(repeat=dict(epoch=epoch, repeat=repeat)))

    def audition(self, epoch, hit):
        """Play one dry media hit instead of the current route."""
        self._owner.invoke(dict(audition=dict(epoch=epoch, hit=hit)))

    def pull(self, frames):
        """Advance manual output and return stereo PCM, shape (2, frames)."""
        return self._owner.invoke(dict(pull=frames))

    def capture(self):
        """Drain the bounded paced sink, shape (2, frames)."""
        return self._owner.invoke("capture")
