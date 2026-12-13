"""Two processors for the fixed Glass Orchard fixture, loaded by Airlathe's worker."""
import ctypes as C

import numpy as np


def strike(c):
    fn = C.CDLL(str(c.files["kernel"])).strike
    fn.argtypes = [C.c_uint32] * 3 + [C.c_void_p] * 2
    fn.restype = None
    hardness = c.curve("hardness")
    hits = np.array([[h["frame"], h["note"], h["velocity"], hardness[h["frame"]]]
                     for h in c.events], dtype=np.float64)
    out = np.zeros((2, c.frames), dtype=np.float64)
    fn(c.rate, c.frames, len(hits), hits.ctypes.data, out.ctypes.data)
    return out


def orbit(c):
    fn = C.CDLL(str(c.files["kernel"])).orbit
    fn.argtypes = [C.c_uint32] + [C.c_void_p] * 3
    fn.restype = None
    quad = np.ascontiguousarray(c.inputs["quad"], dtype=np.float32)
    if quad.shape != (4, c.frames):
        raise ValueError("expected quad audio")
    move = np.ascontiguousarray(c.curve("move"), dtype=np.float64)
    out = np.empty((2, c.frames), dtype=np.float64)
    fn(c.frames, quad.ctypes.data, move.ctypes.data, out.ctypes.data)
    return out
