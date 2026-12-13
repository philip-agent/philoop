"""Windowed WAV sampling in absolute project frames."""
import math
from pathlib import Path

import numpy as np

from . import audio


def _positions(params, rate, elapsed, info):
    # Match the original full-buffer arithmetic, including its endpoint snap.
    # Multiplying before dividing avoids a dropout at integer rate boundaries.
    offset = params.get("offset", 0)
    x = offset + elapsed * info["rate"] * params.get("speed", 1) / rate
    last = info["frames"] - 1
    eps = 4 * np.spacing(float(max(info["frames"], offset)))
    x[np.abs(x) <= eps] = 0
    x[np.abs(x - last) <= eps] = last
    return x


def _bounds(x, frames):
    # Linear playback positions are monotone, including reverse and freeze.
    low, high = sorted((x[0], x[-1]))
    if high < 0 or low > frames - 1:
        return 0, 0
    return math.floor(max(0, low)), math.ceil(min(frames - 1, high)) + 1


def _slices(params, rate, start, stop, info):
    if info["rate"] != rate:
        raise ValueError("sample slices require project-rate WAVs")
    for a, b, offset in params["slices"]:
        if offset + b - a > info["frames"]:
            raise ValueError("sample slice outside WAV")
        lo, hi = max(start, a), min(stop, b)
        if lo < hi:
            yield lo - start, offset + lo - a, offset + hi - a


def source_span(params, rate, start, stop, info):
    """Conservative source frames [first, end), including interpolation neighbors."""
    if "slices" in params:
        lo, hi = info["frames"], 0
        for _, first, end in _slices(params, rate, start, stop, info):
            lo, hi = min(first, lo), max(end, hi)
        return (lo, hi) if hi else (0, 0)
    origin = params.get("start", 0)
    start = max(start, origin)
    if start >= stop:
        return 0, 0
    elapsed = np.array([start - origin, stop - 1 - origin], dtype=np.float64)
    return _bounds(_positions(params, rate, elapsed, info), info["frames"])


def _interpolate(wav, x, out, limit):
    first, end = _bounds(x, wav.info["frames"])
    # Very fast playback can cross most of a file in one short block.
    # Bound decoded tiles and seek past large gaps (>16 KiB per output).
    extra_bytes = (end - first - len(x)) * wav.info["bytes_per_frame"]
    if end - first > limit or (len(x) > 1 and extra_bytes > (len(x) - 1) * 16384):
        mid = len(x) // 2
        _interpolate(wav, x[:mid], out[:, :mid], limit)
        _interpolate(wav, x[mid:], out[:, mid:], limit)
        return
    positions = np.arange(first, end)
    samples = wav.read(first, end)
    if np.array_equal(x, positions):
        out[:] = samples
    elif np.array_equal(x, positions[::-1]):
        out[:] = samples[:, ::-1]
    else:
        for row, src in zip(out, samples):
            row[:] = np.interp(x, positions, src, left=0, right=0)


def process(c):
    """Read only the source needed for this output window. Apply gain to silence too."""
    with Path(c.files["audio"]).open("rb") as stream:
        wav = audio._Wave(stream)
        channels = wav.info["channels"]
        out = np.zeros((channels, c.frames), dtype=np.float64)
        origin = c.params.get("start", 0)
        limit = min(65536, max(2, 262144 // channels))
        if "slices" in c.params:
            for dst, a, b in _slices(c.params, c.rate, c.start, c.stop, wav.info):
                for first in range(a, b, limit):
                    end = min(first + limit, b)
                    out[:, dst:dst + end - first] = wav.read(first, end)
                    dst += end - first
            out *= c.curve("gain", 1)
            return out
        for first in range(max(c.start, origin), c.stop, limit):
            end = min(first + limit, c.stop)
            # Generate integer ticks before converting. Starting a float64
            # arange after 2**53 can round its step to zero (or two).
            elapsed = np.arange(first - origin, end - origin).astype(np.float64)
            x = _positions(c.params, c.rate, elapsed, wav.info)
            valid = np.flatnonzero((x >= 0) & (x <= wav.info["frames"] - 1))
            if valid.size:
                lo, hi = valid[0], valid[-1] + 1
                dst = first - c.start
                _interpolate(wav, x[lo:hi], out[:, dst + lo:dst + hi], limit)
    out *= c.curve("gain", 1)
    return out
