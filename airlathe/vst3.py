"""Windows x64 VST3 offline effect adapter. Call only from a disposable worker.

Run python native/build_vst3.py --sdk <SDK root> first. See docs/vst3.md.
"""

from __future__ import annotations

import ctypes as C
import platform
from contextlib import contextmanager
from pathlib import Path
from uuid import UUID

import numpy as np

_DLL = Path(__file__).resolve().parents[1] / "native" / "airlathe_vst3.dll"
_MAX_STATE = 64 << 20
_INT_MAX = 2**31 - 1


def available() -> bool:
    """Report local build presence without loading any plugin."""
    return (platform.system() == "Windows" and C.sizeof(C.c_void_p) == 8
            and platform.machine().lower() in ("amd64", "x86_64") and _DLL.is_file())


class _Change(C.Structure):
    _fields_ = [("frame", C.c_int32), ("id", C.c_uint32), ("value", C.c_double)]


class _Parameter(C.Structure):
    _fields_ = [("id", C.c_uint32), ("steps", C.c_int32), ("flags", C.c_int32),
                ("default", C.c_double), ("value", C.c_double),
                ("name", C.c_uint16 * 128), ("unit", C.c_uint16 * 128)]


class _Result(C.Structure):
    _fields_ = [
        ("error", C.c_char * 256), ("name", C.c_char * 64),
        ("vendor", C.c_char * 64), ("version", C.c_char * 64),
        ("cid", C.c_ubyte * 16), ("count", C.c_int32),
        ("inputs", C.c_int32), ("outputs", C.c_int32),
        ("input_buses", C.c_int32), ("output_buses", C.c_int32),
        ("latency", C.c_uint32), ("tail", C.c_uint32),
        ("parameter_count", C.c_int32), ("params", C.POINTER(_Parameter)),
        ("state", C.c_void_p), ("state_size", C.c_int32),
    ]


def _module(path):
    path = Path(path).resolve(strict=True)
    if path.is_dir():
        path = path / "Contents" / "x86_64-win" / path.name
    if not path.is_file() or path.suffix.lower() != ".vst3":
        raise ValueError(f"Expected a Windows x64 .vst3 binary at {path}")
    return str(path)


@contextmanager
def _run(path, index, audio=None, out=None, rate=0, changes=(), state=None):
    if not available():
        raise RuntimeError("VST3 needs Windows x64 and native/build_vst3.py. See docs/vst3.md")
    if type(index) is not int or not 0 <= index <= _INT_MAX:
        raise ValueError("Invalid VST3 audio class index")
    if state is not None and (not isinstance(state, bytes) or len(state) > _MAX_STATE):
        raise ValueError("Expected at most 64 MiB of VST3 state bytes")
    dll = C.CDLL(str(_DLL))
    dll.airlathe_run.argtypes = [C.c_wchar_p, C.c_int, C.c_void_p, C.c_void_p, C.c_int,
                           C.c_int, C.c_int, C.POINTER(_Change), C.c_int, C.c_char_p, C.c_int]
    dll.airlathe_run.restype = C.POINTER(_Result)
    dll.airlathe_free.argtypes = [C.POINTER(_Result)]
    dll.airlathe_free.restype = None
    src, dest, channels, frames = (None, None, 0, 0) if audio is None else (
        audio.ctypes.data, out.ctypes.data, *audio.shape)
    points = (_Change * len(changes))(*changes)
    handle = dll.airlathe_run(_module(path), index, src, dest, channels, frames, rate,
                        points, len(points), state, len(state or b""))
    if not handle:
        raise MemoryError("Cannot allocate VST3 result")
    try:
        result = handle.contents
        if result.error:
            raise RuntimeError(result.error.decode("utf8", errors="replace"))
        yield result
    finally:
        dll.airlathe_free(handle)


def _text(chars):
    return bytes(chars).decode("utf-16-le", errors="replace").split("\0", 1)[0]


def probe(path: str, index: int = 0) -> dict:
    """Inspect one audio class, using normalized VST3 units for all values."""
    with _run(path, index) as r:
        params = {
            str(p.id): dict(name=_text(p.name), unit=_text(p.unit), steps=p.steps,
                            flags=p.flags, min=0.0, max=1.0, default=p.default,
                            value=p.value, readonly=bool(p.flags & 2))
            for p in r.params[:r.parameter_count]
        }
        return dict(name=r.name.decode(errors="replace"), vendor=r.vendor.decode(errors="replace"),
                    version=r.version.decode(errors="replace"), id=UUID(bytes_le=bytes(r.cid)).hex.upper(),
                    index=index, count=r.count, inputs=r.inputs, outputs=r.outputs,
                    input_buses=r.input_buses, output_buses=r.output_buses,
                    latency_samples=r.latency, tail_samples=r.tail, state=r.state_size >= 0,
                    params=params)


def _events(changes, frames):
    steps = {}
    for frame, pid, value in changes:
        if type(frame) is not int or not 0 <= frame < frames:
            raise ValueError(f"Invalid VST3 event frame {frame}")
        if type(pid) is not int or not 0 <= pid < 2**32:
            raise ValueError(f"Invalid VST3 parameter ID {pid}")
        if not 0 <= value <= 1:
            raise ValueError(f"VST3 parameter {pid} must be normalized to [0, 1]")
        steps[frame, pid] = value
    return [_Change(*key, steps[key]) for key in sorted(steps)]


def process(path: str, index: int, audio: np.ndarray, rate: int,
            changes: list[tuple[int, int, float]], state: bytes | None
            ) -> tuple[np.ndarray, bytes | None]:
    """Render a matching-bus effect with step changes and return its final component state."""
    if (audio.ndim != 2 or not audio.size or max(audio.shape) > _INT_MAX
            or type(rate) is not int or not 0 < rate <= _INT_MAX):
        raise ValueError("Expected nonempty (channels, frames) audio and a positive integer rate")
    src = np.array(audio, dtype=np.float32, order="C", copy=True)
    out = np.zeros_like(src)
    with _run(path, index, src, out, rate, _events(changes, src.shape[1]), state) as r:
        saved = C.string_at(r.state, r.state_size) if r.state_size >= 0 else None
    return out, saved
