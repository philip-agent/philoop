"""Continuously supply a trusted workspace's stereo mix to a clocked consumer."""

import threading
import time
from dataclasses import dataclass
from pathlib import Path

import airlathe as al

from .arrangement import route
from .workspace import Conflict, Workspace


@dataclass(frozen=True)
class _Mix:
    token: str
    start: int
    samples: object

    def slice(self, start, count):
        offset = start - self.start
        return self.samples[:, offset:offset + count]


class Playback:
    """Follow a trusted Workspace or database path. Use as a context manager.

    The first verified mix is prepared synchronously. One worker coalesces
    later changes. A consumer calls read() from a feeder thread at its own
    pace. No hardware is opened. Region boundaries stay fixed in project
    frames. With loop=False, new previews omit the already emitted prefix.
    """

    def __init__(self, workspace, *, region=None, loop=False, fade=128, quantum=1,
                 poll=0.05, store=".airlathe", base=None, timeout=120, memory_mb=2048):
        if type(loop) is not bool or type(fade) is not int or fade < 0:
            raise ValueError("expected a boolean loop and a nonnegative fade in frames")
        if type(quantum) is not int or quantum < 1:
            raise ValueError("expected a positive switch quantum in frames")
        if type(poll) not in (int, float) or not 0 < poll <= threading.TIMEOUT_MAX:
            raise ValueError("expected a positive finite polling interval in seconds")
        self._ws = workspace if isinstance(workspace, Workspace) else Workspace(workspace)
        view = self._ws.snapshot(verify=True)
        graph = view["project"]
        self.rate, self.frames = graph["rate"], graph["frames"]
        self.start, self.stop = route(graph, [[0, self.frames] if region is None else region])[0]
        self._options = dict(root=self._ws.path.parent, store=Path(store).resolve(), base=base,
                             timeout=timeout, memory_mb=memory_mb)
        self._loop, self._fade, self._quantum = loop, fade, quantum
        self._poll = poll
        self._position, self._emitted = self.start, 0
        self._events = []
        self._condition = threading.Condition()
        self._wake = threading.Event()
        self._closed = self._ended = False
        self._pending = self._ready = self._error = None
        self._previous = None
        self._faded = self._length = 0
        self._active = self._prepare(view, self.start)
        self._latest = self._active.token
        self._event("start", self._active.token)
        self._thread = threading.Thread(target=self._follow, name="endpin-playback", daemon=True)
        self._thread.start()

    def _prepare(self, view, start):
        import numpy as np

        preview = al.preview(view["project"], start=start, stop=self.stop, **self._options)
        audio = preview.audio()
        if audio.shape not in ((1, self.stop - start), (2, self.stop - start)):
            raise ValueError("continuous playback needs a mono or stereo mix")
        if not np.isfinite(audio).all():
            raise ValueError("nonfinite playback samples")
        return _Mix(view["token"], start, np.broadcast_to(audio, (2, self.stop - start)))

    def _event(self, action, token, **details):
        self._events.append(dict(action=action, token=token, output_frame=self._emitted,
                                 project_frame=self._position, **details))

    def _follow(self):
        # Never hold the consumer lock across workspace reads, hashing or DSP.
        while True:
            self._wake.wait(self._poll)
            self._wake.clear()
            with self._condition:
                if self._closed or self._ended:
                    return
            token = None
            try:
                token = self._ws.current_token()
                with self._condition:
                    if self._closed or self._ended:
                        return
                    self._latest = token
                    if self._error and self._error["token"] == token:
                        continue  # a failed score needs a new edit or an explicit retry
                    self._error = None
                    if token == self._active.token or (self._ready and token == self._ready.token):
                        continue
                    if self._ready is not None:
                        self._event("discard", self._ready.token)
                        self._ready = None
                    self._pending = token
                    start = self.start if self._loop else self._position
                    self._event("prepare", token, start=start, stop=self.stop)
                    self._condition.notify_all()
                view = self._ws.snapshot(expected=token, verify=True)
                prepared = self._prepare(view, start)
                token = None  # distinguish a failed poll from a failed render
                latest = self._ws.current_token()
                token = prepared.token
                with self._condition:
                    if self._closed or self._ended:
                        return
                    self._pending = None
                    self._latest = latest
                    if token == latest:
                        self._ready = prepared
                        self._event("ready", token)
                    else:
                        self._event("discard", token)
                        self._wake.set()
                    self._condition.notify_all()
                del prepared
            except Conflict as exc:
                with self._condition:
                    if self._closed or self._ended:
                        return
                    self._pending = None
                    self._latest = exc.current
                    self._event("discard", token)
                    self._wake.set()
                    self._condition.notify_all()
            except Exception as exc:
                with self._condition:
                    if self._closed or self._ended:
                        return
                    self._pending = self._ready = None
                    error = dict(token=token, type=type(exc).__name__, message=str(exc))
                    if error != self._error:
                        self._event("error", **error)
                    self._error = error
                    self._condition.notify_all()

    def _switch(self):
        old = self._active
        self._active, self._ready = self._ready, None
        self._length = self._fade if self._loop else min(self._fade, self.stop - self._position)
        self._previous = old if self._length else None
        self._faded = 0
        self._event("switch", self._active.token, previous=old.token, fade=self._length)
        self._condition.notify_all()

    def _finish(self):
        if self._pending or self._ready:
            self._event("discard", self._pending or self._ready.token)
        self._pending = self._ready = self._previous = None
        self._event("end" if self._ended else "close", self._active.token)
        self._wake.set()
        self._condition.notify_all()

    def read(self, frames):
        """Emit up to frames stereo float32 samples, channels first. An empty block means EOF.

        Call from one producer outside an audio callback. The caller controls
        the clock. A rendering delay keeps the last good mix playing.
        """
        import numpy as np

        if type(frames) is not int or frames < 1:
            raise ValueError("expected a positive integer frame count")
        with self._condition:
            if self._closed:
                raise RuntimeError("playback closed")
            size = frames if self._loop else min(frames, self.stop - self._position)
            block = np.empty((2, size), dtype=np.float32)
            written = 0
            while written < size:
                n = min(size - written, self.stop - self._position)
                if self._ready is not None and self._previous is None:
                    until = -self._emitted % self._quantum
                    if until:
                        n = min(n, until)
                    else:
                        self._switch()
                if self._previous is not None:
                    n = min(n, self._length - self._faded)
                current = self._active.slice(self._position, n)
                if self._previous is not None:
                    old = self._previous.slice(self._position, n).astype(np.float64)
                    weight = (np.arange(n) + self._faded + 1) / self._length
                    mixed = old + (current - old) * weight
                    self._faded += n
                    if self._faded == self._length:
                        mixed[:, -1] = current[:, -1]
                        self._previous = None
                    current = mixed
                block[:, written:written+n] = current
                self._position += n
                written += n
                self._emitted += n
                if self._position == self.stop:
                    if self._loop:
                        self._position = self.start
                    else:
                        self._ended = True
                        self._finish()
            return block

    def status(self):
        """Report the active and pending score tokens and the next project and output frames."""
        with self._condition:
            return dict(rate=self.rate, start=self.start, stop=self.stop, loop=self._loop,
                        position=self._position, emitted=self._emitted, active=self._active.token,
                        pending=self._pending, ready=self._ready.token if self._ready else None,
                        error=self._error.copy() if self._error else None, closed=self._closed,
                        ended=self._ended, fade_remaining=self._length-self._faded if self._previous else 0)

    def events(self):
        """Return a copy of preparation and delivery events. Delivery is measured before the sink."""
        with self._condition:
            return [row.copy() for row in self._events]

    def wait(self, token, *, timeout=None):
        """Wait for an active or ready workspace token without consuming audio. For control threads."""
        if timeout is not None and (type(timeout) not in (float, int) or not 0 <= timeout <= threading.TIMEOUT_MAX):
            raise ValueError("invalid wait timeout")
        deadline = None if timeout is None else time.monotonic() + timeout
        identity, _, number = token.rpartition(".") if isinstance(token, str) else ("", "", "")
        if not number.isdecimal() or token != f"{identity}.{int(number)}":
            raise ValueError("expected a token from this workspace")
        with self._condition:
            self._wake.set()
            while True:
                if self._closed or self._ended:
                    raise RuntimeError("playback stopped")
                if token == self._active.token or (self._ready and token == self._ready.token):
                    return self.status()
                if self._error and self._error["token"] in (None, token):
                    raise RuntimeError(self._error["message"])
                workspace, sequence = self._latest.rsplit(".", 1)
                if identity != workspace:
                    raise ValueError("expected a token from this workspace")
                if int(number) < int(sequence):
                    raise Conflict(token, self._latest)
                remaining = None if deadline is None else deadline - time.monotonic()
                if remaining is not None and remaining <= 0:
                    raise TimeoutError("still waiting for workspace audio")
                self._condition.wait(remaining)

    def retry(self):
        """Retry the current workspace after a failed preparation, for example after restoring a file."""
        with self._condition:
            if self._closed or self._ended:
                raise RuntimeError("playback stopped")
            self._error = None
            self._wake.set()

    def close(self):
        """Stop following edits and join any in-flight preview. Safe to call more than once."""
        with self._condition:
            if not self._closed and not self._ended:
                self._finish()
            self._closed = True
        self._thread.join()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
