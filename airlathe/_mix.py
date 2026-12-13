"""Direct access to the Rust mix kernel and the NumPy reference implementation."""

import ctypes as C
import os
import sys
from pathlib import Path

from .project import sha


_NAME = {"win32": "airlathe_core.dll", "darwin": "libairlathe_core.dylib"}


def artifact(name):
    packaged = Path(__file__).resolve().with_name(name)
    if packaged.is_file():
        return packaged
    return packaged.parents[1] / "core" / "target" / "release" / name


LIBRARY = artifact(_NAME.get(sys.platform, "libairlathe_core.so"))


def describe():
    """Inspect the mixer configuration without loading code or validating a render."""
    mode = os.environ.get("AIRLATHE_MIX", "auto")
    present = LIBRARY.is_file()
    choices = {"auto": "rust" if present else "numpy", "numpy": "numpy",
               "rust": "rust" if present else None}
    return dict(mixer=choices.get(mode), mixer_requested=mode if mode in choices else "invalid",
                mixer_library_present=present)


def backend():
    """Resolve the selected backend strictly before rendering."""
    info = describe()
    if info["mixer_requested"] == "invalid":
        raise ValueError("AIRLATHE_MIX must be auto, numpy or rust")
    if info["mixer"] is None:
        raise FileNotFoundError("AIRLATHE_MIX=rust requires a release build of airlathe-core")
    return info["mixer"]


def identity():
    """Fingerprint the requested implementation without loading the library."""
    name = backend()
    return {"backend": name, "sha256": sha(LIBRARY)} if name == "rust" else {"backend": name}


class Mixer:
    """Pin the implementation and its cache identity for the entire render."""

    def __init__(self, *, reference=False):
        self.identity = {"backend": "numpy"} if reference else identity()
        self.add = None
        if self.identity["backend"] == "rust":
            self.add = C.CDLL(str(LIBRARY)).airlathe_mix_add_v1
            if self.identity["sha256"] != sha(LIBRARY):
                raise RuntimeError("airlathe-core changed while loading, retry the render")
            self.add.argtypes = [C.c_void_p, C.c_size_t, C.c_size_t, C.c_double,
                                 C.c_void_p, C.c_void_p, C.c_size_t]
            self.add.restype = C.c_int

    def __call__(self, c):
        import numpy as np

        widths = {len(x) for x in c.inputs.values()} - {1}
        if len(widths) > 1:
            raise ValueError("mix expects matched channels or mono, map channels in code")
        width = max(widths or {1})
        out = np.zeros((width, c.frames), dtype=np.float64)
        if self.add is None:
            scratch = np.empty(c.frames, dtype=np.float64)
        for port, signal in sorted(c.inputs.items()):
            # Worker inputs are read-only float32 maps. Check the actual extents
            # before passing addresses. np.require normally returns a view.
            src = np.require(signal, dtype=np.float32, requirements=["C", "A"])
            if src.shape not in ((1, c.frames), (width, c.frames)):
                raise ValueError("mix input must be planar with the project frame count")
            gain = c.params.get(port, 1.0)
            curve = None
            if port in c.automation:
                curve = np.require(c.curve(port), dtype=np.float64, requirements=["C", "A"])
                if curve.shape != (c.frames,):
                    raise ValueError("mix automation must have one value per frame")
            if self.add is None:
                for channel, row in enumerate(src):
                    np.multiply(row, gain if curve is None else curve, out=scratch, dtype=np.float64)
                    dst = out if len(src) == 1 else out[channel]
                    dst += scratch
            else:
                status = self.add(src.ctypes.data, len(src), c.frames, gain,
                                  None if curve is None else curve.ctypes.data,
                                  out.ctypes.data, width)
                if status:
                    raise ValueError("invalid buffers for airlathe-core mix")
        return out
