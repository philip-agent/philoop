"""Planar floating point audio I/O and comparison primitives."""

import ctypes as C
import json
import operator
from functools import lru_cache
from pathlib import Path

import numpy as np

from . import _native
from .project import canonical


def planar(samples):
    a = np.asarray(samples)
    if a.ndim == 1:
        a = a[None, :]
    if a.ndim != 2 or min(a.shape) < 1 or a.dtype.kind not in "fiu":
        raise ValueError("expected real nonempty (channels, frames) audio")
    if not np.isfinite(a).all():
        raise ValueError("audio contains nonfinite samples")
    return a


@lru_cache(maxsize=1)
def _bridge(dll):
    fn = dll.airlathe_media_v1
    fn.argtypes = [C.c_char_p, C.c_size_t, C.c_void_p, C.c_size_t,
                   C.c_void_p, C.c_size_t, _native._CALLBACK]
    fn.restype = C.c_int
    return fn


def _media(request, data=None, other=None):
    # Rust owns the open stream. Copy callback blocks directly into one NumPy
    # allocation, so long windows need no temporary file or second full array.
    error = samples = result = None
    offset = 0

    @_native._CALLBACK
    def receive(event, address, length):
        nonlocal error, samples, result, offset
        if error is not None:
            return 1
        try:
            if event == 0:
                result = json.loads(C.string_at(address, length))
                if request["op"] == "read":
                    samples = np.empty((result["frames"], result["channels"]), dtype=np.float32)
            elif event == 4:
                if samples is None or offset + length > samples.nbytes:
                    raise RuntimeError("unexpected WAV data")
                C.memmove(samples.ctypes.data + offset, address, length)
                offset += length
            else:
                message = C.string_at(address, length).decode()
                raise (FileNotFoundError if event == 3 else ValueError)(message)
        except BaseException as exc:
            error = exc
            return 1
        return 0

    def buffer(a):
        return (None, 0) if a is None else (a.ctypes.data, a.nbytes)

    raw = canonical(request)
    fn = _bridge(_native.library()[0]._dll)
    status = fn(raw, len(raw), *buffer(data), *buffer(other), receive)
    if error is not None:
        raise error
    if status or (request["op"] != "write" and result is None):
        raise RuntimeError("native media call failed")
    if samples is not None:
        if offset != samples.nbytes:
            raise RuntimeError("incomplete WAV response")
        return result["rate"], samples.T
    return result


def info(path):
    """Inspect a WAV header. pcm24_in_32 is present for that extensible layout.

    The header cannot distinguish a legacy Hound file with right-justified data.
    """
    return _native.invoke(dict(action="media", op="wav_info", path=str(Path(path))))


def convert_hound_24_in_32(source, destination):
    """Copy known Hound 3.5.1 right-justified PCM to a new packed PCM24 WAV.

    The source stays unchanged. Use only with known provenance. The output
    preserves samples, rate and channel order, omitting ancillary metadata.
    """
    _native.invoke(dict(action="media", op="convert_hound_24_in_32",
                        path=str(Path(source)), destination=str(Path(destination))))


def read(path, *, start=0, stop=None):
    """Read PCM or float WAV frames [start, stop) as (rate, float32 [channels, frames])."""
    if type(start) is not int or (stop is not None and type(stop) is not int):
        raise ValueError("expected an integer WAV range 0 <= start < stop <= frames")
    return _media(dict(op="read", path=str(Path(path)), start=start, stop=stop))


def write(path, samples, rate, *, pcm16=False):
    """Atomic 32-bit IEEE float WAV, or explicit saturating, undithered PCM16."""
    a = planar(samples)
    channels, frames = a.shape
    data = np.ascontiguousarray(a.T, dtype="<f8" if pcm16 else "<f4")
    path = Path(path)
    _media(dict(op="write", path=str(path), channels=channels, frames=frames,
               rate=operator.index(rate), pcm16=bool(pcm16)), data)
    return path


def analyze(samples, rate):
    """Linear full-scale levels. Count samples above full scale before quantization."""
    a = planar(samples)
    dtype = np.float32 if a.dtype == np.float32 else np.float64
    data = np.require(a, dtype=dtype, requirements=["C", "A"])
    result = _media(dict(op="analyze", channels=len(a), bits=data.itemsize * 8), data)
    # In-memory analysis accepts Python numeric rates, including fractions.
    result.update(rate=rate, seconds=a.shape[1] / rate)
    return result


def compare(a, b):
    """Sample-aligned null test, with no implicit gain, length or channel adjustment."""
    a, b = planar(a), planar(b)
    if a.shape != b.shape:
        raise ValueError(f"layout or duration differs: {a.shape} vs {b.shape}")
    dtype = np.float32 if a.dtype == b.dtype == np.float32 else np.float64
    left, right = (np.require(x, dtype=dtype, requirements=["C", "A"]) for x in (a, b))
    result = _media(dict(op="compare", channels=len(a), bits=left.itemsize * 8), left, right)
    # Integer arrays may distinguish values that collapse to the same float64.
    if any(x.dtype.kind in "iu" or x.itemsize > 8 for x in (a, b)):
        result["equal"] = bool(np.array_equal(a, b))
    return result
