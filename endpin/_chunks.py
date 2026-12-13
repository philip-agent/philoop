"""Content-addressed, planar float32 audio. The public hash still covers the canonical NPY."""
import errno
import hashlib
import io
import os
import re
import stat
import tempfile
from pathlib import Path


_HASH = re.compile("[a-f0-9]{64}")


class UnsupportedLinks(OSError):
    """The store filesystem cannot atomically publish individual chunks."""


def _install(source, path):
    if os.name == "nt":
        # Windows rename fails on an existing destination. POSIX rename replaces it.
        os.rename(source, path)
        return
    try:
        os.link(source, path)
    except OSError as exc:
        if exc.errno in (errno.EPERM, errno.ENOSYS, errno.ENOTSUP, errno.EOPNOTSUPP):
            raise UnsupportedLinks("store does not support hard links") from exc
        raise


def _directory(store):
    path = store / "chunks"
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        raise ValueError("invalid chunk directory")
    return path


def _layout(folder, meta):
    try:
        stats, index = meta["stats"], meta["chunks"]
        channels, total, rate = stats["channels"], stats["frames"], stats["rate"]
        step, keys = index["frames"], index["hashes"]
        if (not all(type(x) is int and x > 0 for x in (channels, total, rate, step))
                or step != rate or not isinstance(keys, list)
                or len(keys) != (total + step - 1) // step or not _HASH.fullmatch(meta["sha256"])
                or any(not _HASH.fullmatch(k) for k in keys)):
            raise ValueError("invalid chunk index")
        return _directory(folder.parent.parent), channels, total, step, keys
    except (TypeError, KeyError, OSError, ValueError) as exc:
        raise ValueError(f"corrupt object: invalid chunk layout in {folder}") from exc


def check_layout(folder, meta):
    """Validate the index without opening the audio files or importing NumPy."""
    _layout(folder, meta)


def _payload(path, size, *, offset=0, length=None):
    """Check a complete chunk by digest. Subsequent channel passes can read a subspan."""
    try:
        info = path.lstat()
        if (not stat.S_ISREG(info.st_mode) or info.st_size != size
                or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT):
            raise ValueError("expected a regular chunk of the declared length")
        with path.open("rb") as stream:
            stream.seek(offset)
            data = stream.read(size + 1 if length is None else length)
        if length is None:
            if len(data) != size or hashlib.sha256(data).hexdigest() != path.name:
                raise ValueError("chunk hash mismatch")
        elif len(data) != length:
            raise ValueError("short channel")
        return data
    except (OSError, ValueError) as exc:
        raise ValueError(f"corrupt object: missing or damaged audio chunk {path.name}") from exc


def _publish(path, data):
    """Install only closed, complete files. Concurrent writers verify the winning bytes."""
    if not path.exists():
        tmp = tempfile.NamedTemporaryFile(dir=path.parent, delete=False)
        try:
            with tmp:
                tmp.write(data)
            try:
                _install(tmp.name, path)
                return True
            except OSError:
                if not path.exists():
                    raise
        finally:
            Path(tmp.name).unlink(missing_ok=True)
    _payload(path, len(data))
    return False


def write(store, a, rate, storage):
    """Publish one-second chunks. Repeated hashes count as reused bytes, even within a node."""
    if (type(rate) is not int or rate < 1 or a.ndim != 2 or min(a.shape) <= 0
            or a.dtype != "<f4"):
        raise ValueError("expected planar little-endian float32 and a positive integer rate")
    (store / "chunks").mkdir(exist_ok=True)
    root = _directory(store)
    keys = []
    added = 0
    for start in range(0, a.shape[1], rate):
        data = a[:, start:start+rate].tobytes(order="C")
        key = hashlib.sha256(data).hexdigest()
        if _publish(root / key, data):
            added += len(data)
        keys.append(key)
    storage["audio_bytes"] = storage.get("audio_bytes", 0) + added
    storage["reused_audio_bytes"] = storage.get("reused_audio_bytes", 0) + a.nbytes - added
    return dict(frames=rate, hashes=keys)


def _blocks(layout, start, stop):
    import numpy as np

    root, channels, total, step, keys = layout
    for index in range(start // step, (stop - 1) // step + 1):
        at = index * step
        frames = min(total - at, step)
        raw = _payload(root / keys[index], channels * frames * 4)
        block = np.frombuffer(raw, dtype="<f4").reshape(channels, frames)
        lo, hi = max(start, at), min(stop, at + frames)
        yield slice(lo - start, hi - start), block[:, lo - at:hi - at]


def _header(channels, frames):
    import numpy as np

    stream = io.BytesIO()
    np.lib.format.write_array_header_1_0(stream, dict(descr="<f4", fortran_order=False,
                                                     shape=(channels, frames)))
    return stream.getvalue()


def _check_hash(meta, digest):
    if digest.hexdigest() != meta["sha256"]:
        raise ValueError("corrupt object: chunk order or aggregate audio hash changed")


def read(folder, meta, start=0, stop=None):
    """Load and authenticate just the chunks covering [start, stop)."""
    import numpy as np

    layout = _layout(folder, meta)
    _, channels, total, _, _ = layout
    if stop is None:
        stop = total
    if type(start) is not int or type(stop) is not int or not 0 <= start < stop <= total:
        raise ValueError("expected an integer audio range 0 <= start < stop <= frames")
    result = np.empty((channels, stop - start), dtype="<f4")
    for dst, block in _blocks(layout, start, stop):
        result[:, dst] = block
    if start == 0 and stop == total:
        digest = hashlib.sha256(_header(channels, total))
        digest.update(result)
        _check_hash(meta, digest)
    result.flags.writeable = False
    return result


def verify(folder, meta):
    """Stream the original NPY hash in channel-major order with one chunk of scratch."""
    root, channels, total, step, keys = _layout(folder, meta)
    digest = hashlib.sha256(_header(channels, total))
    # Verify each chunk during the first channel, then stream the remaining rows.
    for channel in range(channels):
        for index, key in enumerate(keys):
            width = min(total - index * step, step) * 4
            if channel == 0:
                data = _payload(root / key, width * channels)
                digest.update(memoryview(data)[:width])
            else:
                digest.update(_payload(root / key, width * channels,
                                       offset=channel * width, length=width))
    _check_hash(meta, digest)


def materialize(folder, meta, path):
    """Reassemble a new private NPY file for processors requiring a read-only mapping."""
    import numpy as np

    layout = _layout(folder, meta)
    _, channels, total, _, _ = layout
    header = _header(channels, total)
    stream = path.open("x+b")
    try:
        with stream:
            stream.write(header)
            stream.flush()
            data = np.memmap(stream, mode="r+", offset=len(header), dtype="<f4",
                             shape=(channels, total))
            try:
                for dst, block in _blocks(layout, 0, total):
                    data[:, dst] = block
                digest = hashlib.sha256(header)
                digest.update(data)
                _check_hash(meta, digest)
            finally:
                del data
    except BaseException:
        path.unlink(missing_ok=True)
        raise
