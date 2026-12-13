"""Continuously supply a trusted workspace's stereo mix to a clocked consumer."""

import threading
import time
from dataclasses import dataclass
from pathlib import Path

from .arrangement import route
from .windows import preview_window
from .workspace import Conflict, Workspace


@dataclass(frozen=True)
class _Window:
    start: int
    stop: int
    samples: object
    fallbacks: tuple

    def contains(self, frame):
        return self.start <= frame < self.stop

    def slice(self, start, count):
        offset = start - self.start
        return self.samples[:, offset:offset + count]


@dataclass(eq=False)
class _Mix:
    token: str
    project: dict
    window: _Window
    ahead: _Window | None = None
    error: dict | None = None

    def select(self, frame):
        if self.window.contains(frame):
            return True
        if self.ahead and self.ahead.contains(frame):
            self.window, self.ahead = self.ahead, None
            return True
        return False


class Playback:
    """Follow a trusted Workspace or database path. Use as a context manager.

    Set position to start inside the fixed region. Set initial_frames to
    prepare a short first window and continue in the background. Use seek()
    on a control thread and read() on one feeder thread. No hardware is opened.
    """

    def __init__(self, workspace, *, region=None, position=None, initial_frames=None,
                 allow_full=True, loop=False, fade=128, quantum=1, poll=0.05,
                 store=".airlathe", base=None, timeout=120, memory_mb=2048):
        started = time.perf_counter()
        if initial_frames is not None and (type(initial_frames) is not int or initial_frames < 1):
            raise ValueError("expected a positive initial frame count")
        if type(allow_full) is not bool:
            raise ValueError("expected a boolean allow_full")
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
        self._position = self.start if position is None else self._frame(position)
        self._initial = initial_frames
        # A tiny startup request shouldn't require a fresh preview for every read.
        self._chunk = max(2 * self.rate, initial_frames) if initial_frames else None
        self._options = dict(root=self._ws.path.parent, store=Path(store).resolve(), base=base,
                             timeout=timeout, memory_mb=memory_mb, allow_full=allow_full)
        self._loop, self._fade, self._quantum = loop, fade, quantum
        self._poll = poll
        self._emitted = 0
        self._events = []
        self._condition = threading.Condition()
        self._wake = threading.Event()
        self._closed = self._ended = False
        self._pending = self._ready = self._error = None
        self._previous = None
        self._faded = self._length = 0
        self._active = self._prepare(view, self._bounds(self._position, self._initial))
        self._first_block_seconds = time.perf_counter() - started
        self._latest = self._active.token
        self._event("start", self._active.token, **self._extent(self._active),
                    first_block_seconds=self._first_block_seconds)
        self._thread = threading.Thread(target=self._follow, name="endpin-playback", daemon=True)
        self._prefetch = None
        if self._chunk:
            self._prefetch = threading.Thread(target=self._fill, name="endpin-ahead", daemon=True)
            self._prefetch.start()
        self._thread.start()

    def _frame(self, frame):
        if type(frame) is not int or not self.start <= frame < self.stop:
            raise ValueError("expected a project frame inside the playback region")
        return frame

    def _bounds(self, position, count):
        if self._loop and (count is None or count >= self.stop - self.start):
            return self.start, self.stop
        return position, min(self.stop, position + count) if count else self.stop

    def _window(self, project, start, stop):
        import numpy as np

        audio, fallbacks = preview_window(project, start, stop, **self._options,
                                          fallback_span=(self.start, self.stop))
        if fallbacks:
            start, stop = self.start, self.stop
        if audio.shape not in ((1, stop - start), (2, stop - start)):
            raise ValueError("continuous playback needs a mono or stereo mix")
        if not np.isfinite(audio).all():
            raise ValueError("nonfinite playback samples")
        return _Window(start, stop, np.broadcast_to(audio, (2, stop - start)), fallbacks)

    def _prepare(self, view, bounds):
        return _Mix(view["token"], view["project"], self._window(view["project"], *bounds))

    @staticmethod
    def _extent(mix):
        return dict(start=mix.window.start, stop=mix.window.stop, full_fallbacks=mix.window.fallbacks)

    def _event(self, action, token, **details):
        self._events.append(dict(action=action, token=token, output_frame=self._emitted,
                                 project_frame=self._position, **details))

    def _next(self, mix):
        if not mix or mix.ahead or mix.error:
            return None
        window = mix.window
        if window.stop < self.stop:
            return window.stop, min(window.stop + self._chunk, self.stop)
        if self._loop and window.start != self.start:
            return self._bounds(self.start, self._chunk)

    def _fill(self):
        # An edit can be slow or broken. Prepare the playing version independently.
        while True:
            with self._condition:
                while True:
                    if self._closed or self._ended:
                        return
                    mix = self._previous if self._next(self._previous) else self._active
                    bounds = self._next(mix)
                    if bounds:
                        break
                    self._condition.wait()
            try:
                self._ws._verify_project(mix.project)
                window = self._window(mix.project, *bounds)
                error = None
            except Exception as exc:
                error = dict(token=mix.token, type=type(exc).__name__, message=str(exc))
            with self._condition:
                if self._closed or self._ended:
                    return
                if mix in (self._active, self._previous):
                    if error:
                        mix.error = error
                        self._event("buffer_error", **error)
                    else:
                        mix.ahead = window
                    self._condition.notify_all()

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
                    start, stop = self._bounds(self._switch_position(), self._chunk)
                    self._event("prepare", token, start=start, stop=stop)
                    self._condition.notify_all()
                view = self._ws.snapshot(expected=token, verify=True)
                prepared = self._prepare(view, (start, stop))
                token = None  # distinguish a failed poll from a failed render
                latest = self._ws.current_token()
                token = prepared.token
                with self._condition:
                    if self._closed or self._ended:
                        return
                    self._pending = None
                    self._latest = latest
                    if token == latest and prepared.window.contains(self._switch_position()):
                        self._ready = prepared
                        self._event("ready", token, **self._extent(prepared))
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

    def _switch_position(self):
        # A bounded replacement must cover the next eligible output boundary.
        # With a long loop that can be on the other side of a wrap.
        if self._chunk is None:
            return self._position
        delay = self._length - self._faded if self._previous else 0
        delay += -(self._emitted + delay) % self._quantum
        target = self._position + delay
        if self._loop:
            return self.start + (target - self.start) % (self.stop - self.start)
        return target if target < self.stop else self._position

    def _discard_missed(self):
        if self._ready and not self._ready.window.contains(self._switch_position()):
            self._event("discard", self._ready.token)
            self._ready = None
            self._wake.set()

    def seek(self, frame):
        """Jump to an absolute project frame. Return the applied position, output frame and delay.

        Call on a control thread. A cold seek verifies and prepares the active
        score outside the delivery lock. Until it succeeds the old cursor can
        keep playing. A jump cuts any unfinished fade to its destination mix.
        """
        self._frame(frame)
        started = time.perf_counter()
        prepared = None
        while True:
            with self._condition:
                if self._closed or self._ended:
                    raise RuntimeError("playback stopped")
                active = self._active
                if prepared and prepared.token == active.token:
                    self._active = prepared
                if self._active.select(frame):
                    previous, self._position = self._position, frame
                    self._previous = None
                    self._discard_missed()
                    self._event("seek", self._active.token, previous=previous, requested=frame,
                                delay_seconds=time.perf_counter() - started, **self._extent(self._active))
                    self._wake.set()
                    self._condition.notify_all()
                    return self._events[-1].copy()
            # A ready edit can take over during the preview. Only install a
            # matching result, otherwise check the new active version again.
            self._ws._verify_project(active.project)
            window = self._window(active.project, *self._bounds(frame, self._initial))
            prepared = _Mix(active.token, active.project, window)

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

    def _available(self, count):
        """Limit one copy to prepared audio on both sides of a transition."""
        n = min(count, self.stop - self._position)
        if self._ready and not self._previous:
            until = -self._emitted % self._quantum
            if until:
                n = min(n, until)
            elif not self._fade or self._active.select(self._position):
                self._switch()
        if self._previous:
            n = min(n, self._length - self._faded)
        for mix in (self._active, self._previous):
            if mix:
                if not mix.select(self._position):
                    return 0, mix.error
                n = min(n, mix.window.stop - self._position)
        return n, None

    def read(self, frames):
        """Emit up to frames stereo float32 samples, channels first. An empty block means EOF.

        Call from one producer outside an audio callback. The caller controls
        the clock. In bounded mode the feeder can wait for the next window.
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
                n, error = self._available(size - written)
                if not n:
                    if error:
                        if written:
                            break
                        raise RuntimeError(error["message"])
                    position = self._position
                    self._condition.notify_all()
                    self._condition.wait()
                    # A jump or shutdown can interrupt a large feeder request.
                    # Return only frames actually counted against the old cursor.
                    if written and (self._closed or position != self._position):
                        break
                    if self._closed:
                        raise RuntimeError("playback closed")
                    continue
                current = self._active.window.slice(self._position, n)
                if self._previous is not None:
                    old = self._previous.window.slice(self._position, n).astype(np.float64)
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
                        break
                self._discard_missed()
                if self._prefetch:
                    self._condition.notify_all()
            return block[:, :written]

    def status(self):
        """Report the active and pending score tokens and the next project and output frames."""
        with self._condition:
            mix = self._active
            error = mix.error or (self._previous and self._previous.error)
            return dict(rate=self.rate, start=self.start, stop=self.stop, loop=self._loop,
                        position=self._position, emitted=self._emitted, active=self._active.token,
                        prepared=[mix.window.start, mix.window.stop],
                        ahead=[mix.ahead.start, mix.ahead.stop] if mix.ahead else None,
                        first_block_seconds=self._first_block_seconds,
                        full_fallbacks=list(mix.window.fallbacks),
                        buffer_error=error.copy() if error else None,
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
            self._active.error = None
            if self._previous:
                self._previous.error = None
            self._condition.notify_all()
            self._wake.set()

    def close(self):
        """Stop following edits and join any in-flight preview. Safe to call more than once."""
        with self._condition:
            if not self._closed and not self._ended:
                self._finish()
            self._closed = True
        self._thread.join()
        if self._prefetch:
            self._prefetch.join()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
