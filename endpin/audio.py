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


class _Wave:
    """Parse a seekable WAV once, then decode only the requested frames."""

    def __init__(self, stream):
        self.stream = stream
        header = stream.read(12)
        if len(header) != 12 or header[:4] != b"RIFF" or header[8:] != b"WAVE":
            raise ValueError("expected RIFF WAV, decode other formats with ffmpeg")
        end = 8 + struct.unpack_from("<I", header, 4)[0]
        if end > stream.seek(0, 2):
            raise ValueError("truncated WAV")
        fmt = data = None
        pos = 12
        while pos + 8 <= end:
            stream.seek(pos)
            chunk = stream.read(8)
            if len(chunk) != 8:
                raise ValueError("truncated WAV chunk")
            name, size = struct.unpack("<4sI", chunk)
            pos += 8
            if pos + size > end:
                raise ValueError("truncated WAV chunk")
            if name == b"fmt ":
                fmt = stream.read(min(40, size))
            elif name == b"data":
                data = (pos, size)
            if fmt is not None and data is not None:
                break
            pos += size + (size & 1)
        if fmt is None or len(fmt) < 16 or data is None or not data[1]:
            raise ValueError("missing or incomplete WAV fmt or data")
        tag, channels, rate, _, align, bits = struct.unpack_from("<HHIIHH", fmt)
        if tag == 65534:
            if len(fmt) < 40 or struct.unpack_from("<H", fmt, 16)[0] < 22:
                raise ValueError("incomplete extensible WAV format")
            if fmt[28:40] != bytes.fromhex("00001000800000aa00389b71"):
                raise ValueError("unsupported extensible WAV format")
            tag = struct.unpack_from("<I", fmt, 24)[0]
        if (not rate or not channels or not align or align * 8 != channels * bits
                or data[1] % align):
            raise ValueError("invalid WAV layout")
        if bits not in {1: (8, 16, 24, 32), 3: (32, 64)}.get(tag, ()):
            raise ValueError(f"unsupported WAV tag {tag}, {bits} bits")
        self.offset, self.tag, self.bits = data[0], tag, bits
        self.info = dict(rate=rate, channels=channels, frames=data[1] // align,
                         bytes_per_frame=align)

    def read(self, start=0, stop=None):
        frames = self.info["frames"]
        if stop is None:
            stop = frames
        if type(start) is not int or type(stop) is not int or not 0 <= start < stop <= frames:
            raise ValueError("expected an integer WAV range 0 <= start < stop <= frames")
        width = self.info["bytes_per_frame"]
        size = (stop - start) * width
        self.stream.seek(self.offset + start * width)
        data = self.stream.read(size)
        if len(data) != size:
            raise ValueError("truncated WAV data")
        return _decode(data, self.tag, self.bits, self.info["channels"])


def info(path):
    """Inspect WAV rate, channels, frames and bytes_per_frame without decoding samples."""
    with Path(path).open("rb") as stream:
        return _Wave(stream).info


def read(path, *, start=0, stop=None):
    """Read PCM or float WAV frames [start, stop) as (rate, float32 [channels, frames])."""
    with Path(path).open("rb") as stream:
        wav = _Wave(stream)
        return wav.info["rate"], wav.read(start, stop)


def _decode(data, tag, bits, channels):
    if tag == 3:
        a = np.frombuffer(data, dtype=f"<f{bits//8}").astype(np.float32)
    else:
        if bits == 24:
            u = np.frombuffer(data, dtype=np.uint8).reshape(-1, 3).astype(np.int32)
            a = ((u[:, 2] << 24) | (u[:, 1] << 16) | (u[:, 0] << 8)) >> 8
        elif bits == 8:
            a = np.frombuffer(data, dtype=np.uint8).astype(np.int16) - 128
        else:
            a = np.frombuffer(data, dtype=f"<i{bits//8}")
        a = a.astype(np.float32) / float(1 << (bits - 1))
    return planar(a.reshape(-1, channels).T)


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
