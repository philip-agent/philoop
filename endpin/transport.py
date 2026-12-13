"""Python control surface for the independent Rust audio process."""

import errno
import json
import os
import subprocess
import sys
import tempfile
import threading
from contextlib import suppress
from pathlib import Path

from .project import canonical

BINARY = (Path(__file__).resolve().parents[1] / "core" / "target" / "release"
          / ("endpin-audio.exe" if sys.platform == "win32" else "endpin-audio"))


def _binary():
    if not BINARY.is_file():
        raise FileNotFoundError("build the audio process from a checkout with "
                                "cargo build --manifest-path core/Cargo.toml --release --locked")
    return str(BINARY)


def devices():
    """List local CPAL input and output IDs, names and default formats without starting streams."""
    result = subprocess.run([_binary(), "devices"], capture_output=True, timeout=15)
    if result.returncode:
        raise RuntimeError(result.stderr.decode("utf8", "replace").strip())
    return json.loads(result.stdout)


class Session:
    """One finite take or playback. Retain this handle to stop early or await its report."""

    def __init__(self, request):
        msg = canonical(request) + b"\n"
        cmd = [_binary(), "run"]
        self._report = None
        self._error = None
        self._lock = threading.Lock()
        self._stopping = False
        # A temporary output handle lets the child finish even while Python is
        # doing other work, including when the gap report exceeds a pipe buffer.
        self._stdout = tempfile.TemporaryFile()
        self._stderr = tempfile.TemporaryFile()
        try:
            self._proc = subprocess.Popen(
                cmd, stdin=subprocess.PIPE, stdout=self._stdout, stderr=self._stderr,
                start_new_session=os.name != "nt",
                creationflags=subprocess.CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0)
            self._proc.stdin.write(msg)
            self._proc.stdin.flush()
        except BaseException:
            if hasattr(self, "_proc"):
                self._proc.kill()
                self._proc.wait()
                with suppress(OSError):
                    self._proc.stdin.close()
            self._stdout.close()
            self._stderr.close()
            raise

    def running(self):
        """True until the audio process exits, including time spent flushing the take."""
        return self._proc.poll() is None

    def stop(self, timeout=None):
        """Ask the transport to stop at the next control poll, drain and return its report."""
        with self._lock:
            if self.running() and not self._stopping:
                try:
                    self._proc.stdin.write(b"stop\n")
                    self._proc.stdin.flush()
                except OSError as exc:
                    # A bounded session may finish between the poll and write.
                    if exc.errno not in (errno.EPIPE, errno.EINVAL):
                        raise
                self._stopping = True
        return self.wait(timeout)

    def wait(self, timeout=None):
        """Return the final JSON-compatible report. A timeout leaves the session running."""
        # A UI thread can stop the take while another thread waits. Short waits
        # let Python deliver Ctrl+C promptly on Windows.
        if timeout is None:
            while self.running():
                with suppress(subprocess.TimeoutExpired):
                    self._proc.wait(timeout=.1)
        status = self._proc.wait(timeout=timeout)
        with self._lock:
            return self._finish(status)

    def _finish(self, status):
        if self._error is not None:
            raise RuntimeError(self._error)
        if self._report is not None:
            return self._report
        try:
            self._stderr.seek(0)
            self._stdout.seek(0)
            if status:
                self._error = (self._stderr.read().decode("utf8", "replace").strip()
                               or f"audio process exited with status {status}")
                raise RuntimeError(self._error)
            self._report = json.load(self._stdout)
            return self._report
        finally:
            self._stdout.close()
            self._stderr.close()
            with suppress(OSError):
                self._proc.stdin.close()


def _start(mode, wait, *, output_channels, block=256, slots=128, monitor_gain=0.0,
           backing_gain=1.0, **kwargs):
    for k in ("source", "take", "monitor_file", "backing"):
        if kwargs.get(k) is not None:
            kwargs[k] = os.fspath(kwargs[k])
    session = Session(dict(mode=mode, output_channels=output_channels, block=block,
                           slots=slots, monitor_gain=monitor_gain, backing_gain=backing_gain,
                           **kwargs))
    if not wait:
        return session
    try:
        return session.wait()
    except KeyboardInterrupt:
        return session.stop()


def play(wav, *, output_device=None, output_channels=2, gain=1.0, wait=True):
    """Play a WAV through a physical output. Mono broadcasts. Use wait=False for a Session."""
    return _start("play", wait, backing=wav, output_device=output_device,
                  output_channels=output_channels, backing_gain=gain)


def record(take, *, frames, rate=48000, channels=2, input_device=None, backing=None,
           output_device=None, output_channels=2, monitor_gain=0.0, backing_gain=1.0,
           block=256, slots=128, wait=True):
    """Record device input to a new dry float WAV. Optional backing and monitoring feed output only."""
    return _start("record", wait, take=take, frames=frames, rate=rate, channels=channels,
                  input_device=input_device, backing=backing, output_device=output_device,
                  output_channels=output_channels, monitor_gain=monitor_gain,
                  backing_gain=backing_gain, block=block, slots=slots)


def rehearse(source, take, *, monitor_file=None, backing=None, output_channels=2,
             monitor_gain=None, backing_gain=1.0, block=256, slots=128, paced=False, wait=True):
    """Drive the recorder from a WAV, optionally saving the monitor mix. Never opens devices."""
    if monitor_gain is None:
        monitor_gain = 1.0 if monitor_file is not None else 0.0
    return _start("rehearse", wait, source=source, take=take, monitor_file=monitor_file,
                  backing=backing, output_channels=output_channels, monitor_gain=monitor_gain,
                  backing_gain=backing_gain, block=block, slots=slots, paced=paced)
