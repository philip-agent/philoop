"""Python bindings for the Rust session controller."""

import os
import subprocess
import sys
import uuid
import weakref
from pathlib import Path

from . import _native
from ._mix import artifact
from .isolation import _settings
from .project import _string_keys


BINARY = artifact("airlathe-audio.exe" if sys.platform == "win32" else "airlathe-audio")


def _binary():
    if not BINARY.is_file():
        raise FileNotFoundError("build the audio process from a checkout with "
                                "cargo build --manifest-path core/Cargo.toml --release --locked")
    return str(BINARY)


def devices():
    """List local CPAL input and output IDs, names and default formats without starting streams."""
    try:
        return _native.invoke(dict(action="session", mode="devices", binary=_binary()))
    except ValueError as exc:
        raise RuntimeError(str(exc)) from exc


def _control(token, control, **options):
    try:
        return _native.invoke(dict(action="session", token=token, control=control, **options))
    except ValueError as exc:
        raise RuntimeError(str(exc)) from exc


class Session:
    """One finite Live session. Only graph sessions accept control and observation commands.

    Set and replace acknowledge queueing. Schedule pending commands in nondecreasing frame order.
    A rejected command raises RuntimeError and leaves the controller usable. A missing reply after
    15 seconds raises TimeoutError and disables further commands. The edit may still take effect.
    Stop and wait remain available.
    """

    def __init__(self, request):
        request = dict(request)
        for key in ("wav", "source", "take", "monitor_file", "backing", "root"):
            if request.get(key) is not None:
                request[key] = os.fspath(request[key])
        if request.get("taps") is not None and not isinstance(request["taps"], list):
            raise ValueError("taps must be a list of signal names")
        _string_keys(request)
        self._token = uuid.uuid4().hex
        # Closing a binding lets a bounded take finish. Rust drains the pipes
        # and reaps the process even if this Python object has gone away.
        release = weakref.finalize(self, _control, self._token, "release")
        release.atexit = False
        try:
            _native.invoke(dict(request, action="session", token=self._token, wait=False,
                                binary=_binary(), python=sys.executable, env=_settings(),
                                script=str(Path(__file__).resolve().with_name("_monitor.py"))))
        except BaseException:
            release()
            raise

    def running(self):
        """True until the audio process exits, including time spent flushing the take."""
        return _control(self._token, "running")

    def status(self):
        """Read played_frames and transport counters from a running Live graph."""
        return self._command(op="status")

    def read_tap(self, node, frames=1024):
        """Read a requested Live tap's newest 1 to 65536 frames, possibly fewer at startup.

        Returns start, stop, rate, node and samples for the captured interval [start, stop).
        """
        return self._command(op="read", node=node, frames=frames)

    def set(self, node, value, *, frame=None, ramp=0):
        """Queue a control change at an absolute output frame or as soon as possible.

        Ramp duration is in frames. Pending edits must be in nondecreasing frame order.
        """
        return self._command(op="set", node=node, value=value, frame=frame, ramp=ramp)

    def replace(self, graph, *, frame=None, fade=128):
        """Queue a new Live graph at an absolute output frame or as soon as possible.

        Crossfade duration is in frames. Pending edits must be in nondecreasing frame order.
        """
        return self._command(op="replace", graph=graph, frame=frame, fade=fade)

    def seek(self, position, *, frame=None):
        """Jump within the backing route. Output time, capture, DSP and automation continue."""
        return self._command(op="seek", position=position, frame=frame)

    def _command(self, **command):
        reply = _control(self._token, "command", message=command)
        if reply is False:
            raise TimeoutError("Live graph command timed out")
        return reply

    def stop(self, timeout=None):
        """Queue a graceful stop after pending edits, then wait for the final report.

        A timeout leaves the stop request in place. Call wait() later to retrieve the report.
        """
        return self._finish("stop", timeout)

    def wait(self, timeout=None):
        """Return the final JSON-compatible report. A timeout leaves the session running."""
        return self._finish("wait", timeout)

    def _finish(self, control, timeout):
        # Short waits let Python deliver Ctrl+C on Windows. The controller
        # owns the stop request, process lifetime and all wait deadlines.
        while True:
            report = _control(self._token, control, timeout=.1 if timeout is None else timeout)
            if report is not False:
                return report
            if timeout is not None:
                raise subprocess.TimeoutExpired([str(BINARY), "run"], timeout)
            control = "wait"


def _start(mode, options):
    wait = options.pop("wait")
    if options.get("effects") is not None and not isinstance(options["effects"], list):
        raise ValueError("effects requires a nonempty list of trusted processors")
    session = Session(dict(mode=mode, **options))
    if not wait:
        return session
    try:
        return session.wait()
    except KeyboardInterrupt:
        return session.stop()


def perform(graph, *, frames, rate=48000, output_channels=2, output_device=None,
            taps=None, wait=True):
    """Play a Live graph directly on an output device without capture or a backing WAV.

    Pass a graph dict with nodes and outputs. With wait=False, use Session.status(), set(),
    replace() and read_tap(). Declare tap signal names in taps before starting the session.
    """
    return _start("perform", locals())


def play(wav, *, output_device=None, output_channels=2, gain=1.0,
         graph=None, taps=None, route=None, wait=True):
    """Play a WAV on a physical output. An optional Live graph receives raw backing channels.

    Without a graph, mono broadcasts and gain sets the level. For interactive graph controls
    and signal taps, use wait=False and pass a list of signal names in taps.
    """
    return _start("play", locals())


def record(take, *, frames, rate=48000, channels=2, input_device=None, backing=None,
           output_device=None, output_channels=2, monitor_gain=0.0, backing_gain=1.0,
           block=None, slots=128, graph=None, taps=None, route=None, effects=None, root=None, wait=True):
    """Record device input to a new dry float WAV. Monitoring feeds output only.

    An optional Live graph replaces gain monitoring and receives monitor input and backing channels.
    Trusted effects under root process monitor input before the graph or nonzero monitor_gain.
    Use wait=False to control it during capture and read the signals named in taps.
    """
    return _start("record", locals())


def rehearse(source, take, *, monitor_file=None, backing=None, output_channels=2,
             monitor_gain=None, backing_gain=1.0, block=None, slots=128, paced=False,
             graph=None, taps=None, route=None, effects=None, root=None, wait=True):
    """Drive the recorder from a WAV without opening devices.

    Live graphs replace gain monitoring and require a monitor_file for graph output. Use
    paced=True and wait=False for interactive edits and reads from the signals named in taps.
    Trusted monitor effects under root process the input in 512-frame blocks.
    """
    return _start("rehearse", locals())
