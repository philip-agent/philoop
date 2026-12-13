"""Planar floating point audio I/O and comparison primitives."""

import struct
from pathlib import Path

import numpy as np


def planar(samples):
    a = np.asarray(samples)
    if a.ndim == 1:
        a = a[None, :]
    if a.ndim != 2 or min(a.shape) < 1 or a.dtype.kind not in "fiu":
        raise ValueError("expected real nonempty (channels, frames) audio")
    if not np.isfinite(a).all():
        raise ValueError("audio contains nonfinite samples")
    return a


def read(path):
    """Return (integer rate, float32 [channels, frames]) from a PCM or float WAV."""
    fmt = data = None
    with Path(path).open("rb") as f:
        if f.read(4) != b"RIFF" or len(f.read(4)) != 4 or f.read(4) != b"WAVE":
            raise ValueError("expected RIFF WAV, decode other formats with ffmpeg")
        while header := f.read(8):
            name, size = struct.unpack("<4sI", header)
            if name in (b"fmt ", b"data"):
                buf = f.read(size)
                if len(buf) != size:
                    raise ValueError("truncated WAV")
                if name == b"fmt ":
                    fmt = buf
                else:
                    data = buf
                if fmt and data is not None:
                    break
                f.seek(size & 1, 1)
            else:
                f.seek(size + (size & 1), 1)
    if not fmt or not data:
        raise ValueError("missing WAV fmt or data")
    tag, channels, rate, _, align, bits = struct.unpack_from("<HHIIHH", fmt)
    if tag == 65534:
        tag = struct.unpack_from("<H", fmt, 24)[0]
    if not rate or not channels or align * 8 != channels * bits or len(data) % align:
        raise ValueError("invalid WAV layout")
    if tag == 3 and bits in (32, 64):
        a = np.frombuffer(data, dtype=f"<f{bits//8}").astype(np.float32)
    elif tag == 1 and bits in (8, 16, 24, 32):
        if bits == 24:
            u = np.frombuffer(data, dtype=np.uint8).reshape(-1, 3).astype(np.int32)
            a = ((u[:, 2] << 24) | (u[:, 1] << 16) | (u[:, 0] << 8)) >> 8
        elif bits == 8:
            a = np.frombuffer(data, dtype=np.uint8).astype(np.int16) - 128
        else:
            a = np.frombuffer(data, dtype=f"<i{bits//8}")
        a = a.astype(np.float32) / float(1 << (bits - 1))
    else:
        raise ValueError(f"unsupported WAV tag {tag}, {bits} bits")
    return rate, planar(a.reshape(-1, channels).T)


def write(path, samples, rate, *, pcm16=False):
    """Atomic 32-bit IEEE float WAV, or explicit saturating, undithered PCM16."""
    from .project import atomic_write
    a = planar(samples)
    channels, frames = a.shape
    if pcm16:
        data = np.clip(np.rint(a.T * 32768.0), -32768, 32767).astype("<i2")
        tag, width = 1, 2
    else:
        data = planar(a.T.astype("<f4", copy=False))
        tag, width = 3, 4
    align = channels * width
    fact = b"" if pcm16 else struct.pack("<4sII", b"fact", 4, frames)
    header = struct.pack("<4sI8sIHHIIHH", b"RIFF", 36 + len(fact) + data.nbytes,
                         b"WAVEfmt ", 16, tag, channels, rate, rate * align, align, 8 * width)
    atomic_write(Path(path), header + fact + struct.pack("<4sI", b"data", data.nbytes)
                 + data.tobytes())
    return Path(path)


def analyze(samples, rate):
    """Linear full-scale levels. Count samples above full scale before quantization."""
    a = planar(samples)
    square = np.mean(np.square(a, dtype=np.float64), axis=1)
    absolute = np.abs(a.astype(np.float64) if a.dtype.kind == "i" else a)
    result = dict(rate=rate, channels=len(a), frames=a.shape[1], seconds=a.shape[1]/rate,
                  peak=float(absolute.max()), rms=float(np.sqrt(square.mean())),
                  over=int(np.count_nonzero(absolute > 1)),
                  dc=a.mean(axis=1, dtype=np.float64).tolist(),
                  rms_channels=np.sqrt(square).tolist())
    if len(a) == 2 and square.min() > 0:
        result["lr_cosine"] = float(np.mean(a[0].astype(float)*a[1]) / np.sqrt(square.prod()))
    return result


def compare(a, b):
    """Sample-aligned null test, with no implicit gain, length or channel adjustment."""
    a, b = planar(a), planar(b)
    if a.shape != b.shape:
        raise ValueError(f"layout or duration differs: {a.shape} vs {b.shape}")
    diff = a.astype(np.float64) - b
    return dict(equal=bool(np.array_equal(a, b)), peak_error=float(np.abs(diff).max()),
                rms_error=float(np.sqrt(np.mean(diff**2))))
