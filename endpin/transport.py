"""Python control surface for the independent Rust audio process."""

import errno
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import suppress
from pathlib import Path

from .project import canonical
from .isolation import worker_environment

BINARY = (Path(__file__).resolve().parents[1] / "core" / "target" / "release"
          / ("endpin-audio.exe" if sys.platform == "win32" else "endpin-audio"))
_COMMAND_TIMEOUT = 15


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


class _GraphIO:
    """Keep both directions moving independently. Neither thread retains the Session."""

    def __init__(self, proc):
        self.outgoing = queue.SimpleQueue()
        self.replies = queue.SimpleQueue()
        self.report = None
        self.error = None
        self.write_error = None
        self.reader = threading.Thread(target=self._read, args=(proc.stdout,),
                                       daemon=True, name="endpin-live-output")
        self.writer = threading.Thread(target=self._write, args=(proc.stdin,),
                                       daemon=True, name="endpin-live-input")
        self.reader.start()
        self.writer.start()

    def _write(self, pipe):
        # At most one command and a following stop can be outstanding. The
        # OS pipe may block on a large replacement until the peer reads it.
        try:
            with pipe:
                for message in iter(self.outgoing.get, None):
                    pipe.write(message)
                    pipe.flush()
                    del message  # Release large graphs while waiting for the next edit.
        except (OSError, ValueError) as exc:
            # An early exit may still have a valid report on stdout.
            self.write_error = str(exc)
            self.replies.put(None)

    def _read(self, pipe):
        try:
            with pipe:
                for line in pipe:
                    if self.error is not None:
                        continue  # Keep draining so the process can finalize.
                    try:
                        message = json.loads(line)
                        if not isinstance(message, dict) or self.report is not None:
                            raise ValueError("unexpected message")
                        if len(message) == 1 and (isinstance(message.get("reply"), dict) or
                                                  isinstance(message.get("error"), str)):
                            self.replies.put(message)
                        elif "mode" in message and "reply" not in message and "error" not in message:
                            self.report = message
                        else:
                            raise ValueError("expected a reply, command error or final report")
                    except ValueError as exc:
                        self.error = f"invalid audio process response: {exc}"
                        self.replies.put(None)
        except OSError as exc:
            self.error = str(exc)
        finally:
            self.outgoing.put(None)  # Retire the writer even if nobody calls wait().
            self.replies.put(None)  # Wake a command racing the end of the session.


class Session:
    """One finite Live session. Only graph sessions accept control and observation commands.

    Set and replace acknowledge queueing. Schedule pending commands in nondecreasing frame order.
    A rejected command raises RuntimeError and leaves the controller usable. A missing reply after
    15 seconds raises TimeoutError and disables further commands. The edit may still take effect.
    Stop and wait remain available.
    """

    def __init__(self, request):
        msg = canonical(request) + b"\n"
        cmd = [_binary(), "run"]
        options = {}
        if request.get("effects") is not None:
            options["env"] = worker_environment()
            cmd.extend(["--monitor", sys.executable, str(Path(__file__).with_name("_monitor.py").resolve())])
        self._report = None
        self._error = None
        self._lock = threading.Lock()
        self._stopping = False
        self._commands = threading.Lock()
        self._disconnected = False
        self._graph = None
        # Reports and diagnostics can exceed OS pipe buffers. Only graph
        # controllers need a pipe to read replies before the process exits.
        self._stdout = tempfile.TemporaryFile() if request.get("graph") is None else None
        self._stderr = tempfile.TemporaryFile()
        try:
            self._proc = subprocess.Popen(
                cmd, stdin=subprocess.PIPE, stdout=self._stdout or subprocess.PIPE, stderr=self._stderr,
                start_new_session=os.name != "nt",
                creationflags=subprocess.CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0, **options)
            self._proc.stdin.write(msg)
            self._proc.stdin.flush()
            if self._stdout is None:
                self._graph = _GraphIO(self._proc)
        except BaseException:
            if hasattr(self, "_proc"):
                self._proc.kill()
                self._proc.wait()
                with suppress(OSError):
                    self._proc.stdin.close()
                if self._proc.stdout is not None:
                    self._proc.stdout.close()
            if self._stdout is not None:
                self._stdout.close()
            self._stderr.close()
            raise

    def running(self):
        """True until the audio process exits, including time spent flushing the take."""
        return self._proc.poll() is None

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
        if self._graph is None:
            raise RuntimeError("session has no Live graph")
        msg = canonical(command) + b"\n"
        # One outstanding command per controller. Release the lifecycle lock
        # while waiting so another thread can still stop or finalize the take.
        with self._commands:
            if not self.running():
                self.wait()  # Propagate startup failures to the first status check.
                raise RuntimeError("Live graph has finished")
            with self._lock:
                if self._stopping or self._disconnected or self._proc.stdin.closed:
                    raise RuntimeError("Live graph controller is closed")
                # If a command is interrupted, its late reply cannot safely
                # be assigned to a subsequent command. Stop still works.
                self._disconnected = True
                self._graph.outgoing.put(msg)
            try:
                reply = self._graph.replies.get(timeout=_COMMAND_TIMEOUT)
            except queue.Empty as exc:
                raise TimeoutError("Live graph command timed out") from exc
            if reply is None:
                if self._graph.error:
                    raise RuntimeError(self._graph.error)
                # Surface a startup failure and preserve any final report.
                with suppress(subprocess.TimeoutExpired):
                    self.wait(timeout=1)
                if self._graph.write_error:
                    raise RuntimeError(f"Live graph controller disconnected: {self._graph.write_error}")
                raise RuntimeError("Live graph ended before replying")
            self._disconnected = False
            if "error" in reply:
                raise RuntimeError(reply["error"])
            return reply["reply"]

    def stop(self, timeout=None):
        """Queue a graceful stop after pending edits, then wait for the final report.

        A timeout leaves the stop request in place. Call wait() later to retrieve the report.
        """
        with self._lock:
            if self.running() and not self._stopping:
                if self._graph is not None:
                    self._graph.outgoing.put(b"stop\n")
                elif not self._proc.stdin.closed:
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
        deadline = None if timeout is None else time.monotonic() + timeout
        # A UI thread can stop the take while another thread waits. Short waits
        # let Python deliver Ctrl+C promptly on Windows.
        if timeout is None:
            while self.running():
                with suppress(subprocess.TimeoutExpired):
                    self._proc.wait(timeout=.1)
        status = self._proc.wait(timeout=timeout)
        if self._graph is not None:
            for thread in (self._graph.reader, self._graph.writer):
                thread.join(None if deadline is None else max(0, deadline - time.monotonic()))
                if thread.is_alive():
                    raise subprocess.TimeoutExpired(self._proc.args, timeout)
        with self._lock:
            return self._finish(status)

    def _finish(self, status):
        if self._error is not None:
            raise RuntimeError(self._error)
        if self._report is not None:
            return self._report
        try:
            self._stderr.seek(0)
            if status:
                self._error = (self._stderr.read().decode("utf8", "replace").strip()
                               or f"audio process exited with status {status}")
                raise RuntimeError(self._error)
            if self._graph is None:
                self._stdout.seek(0)
                self._report = json.load(self._stdout)
            else:
                if self._graph.error or self._graph.report is None:
                    self._error = self._graph.error or "missing final Live report"
                    raise RuntimeError(self._error)
                self._report = self._graph.report
            return self._report
        finally:
            if self._stdout is not None:
                self._stdout.close()
            self._stderr.close()
            with suppress(OSError):
                self._proc.stdin.close()


def _start(mode, wait, *, output_channels, block=None, slots=128, monitor_gain=0.0,
           backing_gain=1.0, graph=None, taps=None, effects=None, root=None, **kwargs):
    if effects is not None:
        from .monitor import pin_effects
        if not isinstance(effects, list) or not effects:
            raise ValueError("effects requires a nonempty list of trusted processors")
        if mode == "rehearse" and kwargs.get("monitor_file") is None:
            raise ValueError("monitor effects require a monitor_file in rehearsal")
        if graph is None and monitor_gain == 0:
            raise ValueError("monitor effects require a nonzero monitor_gain or graph")
        if block is not None and block != 512:
            raise ValueError("monitor effects require block=512")
        block = 512
        kwargs["effects"] = dict(root=str(Path(root or ".").resolve()), chain=pin_effects(effects))
    elif root is not None:
        raise ValueError("root requires monitor effects")
    if block is None:
        block = 256
    if graph is not None or mode == "perform":
        if not isinstance(graph, dict):
            raise ValueError("graph must be a Live graph object")
        if monitor_gain != 0.0 or backing_gain != 1.0:
            raise ValueError("a Live graph replaces monitor and backing gains")
        kwargs["graph"] = graph
    if taps is not None:
        if graph is None:
            raise ValueError("taps require a Live graph")
        if not isinstance(taps, list) or not all(isinstance(n, str) and n for n in taps):
            raise ValueError("taps must be a list of signal names")
        kwargs["taps"] = taps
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


def perform(graph, *, frames, rate=48000, output_channels=2, output_device=None,
            taps=None, wait=True):
    """Play a Live graph directly on an output device without capture or a backing WAV.

    Pass a graph dict with nodes and outputs. With wait=False, use Session.status(), set(),
    replace() and read_tap(). Declare tap signal names in taps before starting the session.
    """
    return _start("perform", wait, graph=graph, frames=frames, rate=rate,
                  output_channels=output_channels, output_device=output_device, taps=taps)


def play(wav, *, output_device=None, output_channels=2, gain=1.0,
         graph=None, taps=None, route=None, wait=True):
    """Play a WAV on a physical output. An optional Live graph receives raw backing channels.

    Without a graph, mono broadcasts and gain sets the level. For interactive graph controls
    and signal taps, use wait=False and pass a list of signal names in taps.
    """
    return _start("play", wait, backing=wav, output_device=output_device,
                  output_channels=output_channels, backing_gain=gain, graph=graph, taps=taps, route=route)


def record(take, *, frames, rate=48000, channels=2, input_device=None, backing=None,
           output_device=None, output_channels=2, monitor_gain=0.0, backing_gain=1.0,
           block=None, slots=128, graph=None, taps=None, route=None, effects=None, root=None, wait=True):
    """Record device input to a new dry float WAV. Monitoring feeds output only.

    An optional Live graph replaces gain monitoring and receives monitor input and backing channels.
    Trusted effects under root process monitor input before the graph or nonzero monitor_gain.
    Use wait=False to control it during capture and read the signals named in taps.
    """
    return _start("record", wait, take=take, frames=frames, rate=rate, channels=channels,
                  input_device=input_device, backing=backing, output_device=output_device,
                  output_channels=output_channels, monitor_gain=monitor_gain,
                  backing_gain=backing_gain, block=block, slots=slots, graph=graph, taps=taps,
                  effects=effects, root=root, route=route)


def rehearse(source, take, *, monitor_file=None, backing=None, output_channels=2,
             monitor_gain=None, backing_gain=1.0, block=None, slots=128, paced=False,
             graph=None, taps=None, route=None, effects=None, root=None, wait=True):
    """Drive the recorder from a WAV without opening devices.

    Live graphs replace gain monitoring and require a monitor_file for graph output. Use
    paced=True and wait=False for interactive edits and reads from the signals named in taps.
    Trusted monitor effects under root process the input in 512-frame blocks.
    """
    if graph is not None and monitor_file is None:
        raise ValueError("rehearsing a Live graph requires monitor_file")
    if monitor_gain is None:
        monitor_gain = 1.0 if monitor_file is not None and graph is None else 0.0
    return _start("rehearse", wait, source=source, take=take, monitor_file=monitor_file,
                  backing=backing, output_channels=output_channels, monitor_gain=monitor_gain,
                  backing_gain=backing_gain, block=block, slots=slots, paced=paced,
                  graph=graph, taps=taps, effects=effects, root=root, route=route)
