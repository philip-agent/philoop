"""Pass NumPy buffers and opaque state to the trusted Rust plugin worker."""
import ctypes as C
from functools import lru_cache

import numpy as np

from . import _native
from .project import canonical


@lru_cache(maxsize=1)
def _binding():
    fn = _native.library()[0]._dll.airlathe_plugin_v1
    fn.argtypes = [C.c_char_p, C.c_size_t, C.c_void_p, C.c_size_t,
                   C.c_char_p, C.c_size_t, _native._CALLBACK]
    fn.restype = C.c_int
    return fn


def changes(events):
    """Convert NumPy control values for JSON, leaving frame and ID types intact."""
    return [(frame, pid, float(value) if isinstance(value, (np.floating, np.integer)) else value)
            for frame, pid, value in events]


def call(request, audio, state):
    if state is not None and not isinstance(state, bytes):
        raise ValueError("expected plugin state bytes")
    out = saved = error = None
    data = np.require(audio, dtype=np.float32, requirements=["C", "A"])
    if data.ndim != 2 or not data.size:
        raise ValueError("expected nonempty (channels, frames) audio")
    request = dict(request, channels=data.shape[0], frames=data.shape[1])

    @_native._CALLBACK
    def receive(event, address, size):
        nonlocal out, saved, error
        if error is not None:
            return 1
        try:
            if event == 4 and data.nbytes == size:
                out = np.empty_like(data)
                C.memmove(out.ctypes.data, address, size)
            elif event == 6:
                saved = C.string_at(address, size)
            elif event == 1:
                raise ValueError(C.string_at(address, size).decode())
            else:
                raise RuntimeError("invalid plugin response")
        except BaseException as exc:
            error = exc
            return 1
        return 0

    raw = canonical(request)
    status = _binding()(raw, len(raw), data.ctypes.data, data.size, state, len(state or b""), receive)
    if error is not None:
        raise error
    if status or out is None:
        raise RuntimeError("plugin worker call failed")
    return out, saved


def probe(options):
    result = _native.invoke(dict(options, action="plugin_probe"))
    del result["path"], result["binary_sha256"]
    return result
