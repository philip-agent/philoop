"""An open workspace with a resident playhead and reusable, verified audio."""

import threading
import time
from collections import OrderedDict
from copy import deepcopy
from dataclasses import dataclass
from pathlib import Path
from tempfile import TemporaryDirectory

import airlathe as al

from .arrangement import route
from .mixer import levels
from .windows import can_pin, prepare_audio
from .workspace import Conflict, Workspace


@dataclass(eq=False)
class _Version:
    token: str
    project: dict
    audition: object


@dataclass
class _Fade:
    """The mix heard just before a change, evaluated at matching project frames."""

    window: object
    controls: dict | None
    begin: int
    length: int
    frozen: object = None
    gains: dict | None = None

    def source(self, start, stop):
        if self.frozen is not None:
            return self.frozen[:, start-self.begin:stop-self.begin]
        if self.gains is not None:
            return self.window.mix_levels(self.gains, start, stop).astype("float64")
        return self.window.mix(self.controls, start, stop).astype("float64")

    def interrupt(self, previous, controls, start, length):
        # Keep the level reached on the last emitted frame. Freeze only the
        # overlap, so repeated moves cannot build a chain of earlier mixes.
        weight = (start - self.begin) / self.length
        if self.window is previous and previous.controls:
            # Same stems. Collapse any number of moves to one pair of
            # channel levels per track, including pan, solo and mute.
            left = self.gains or levels({"tracks": self.controls or previous.controls})
            right = levels({"tracks": controls or previous.controls})
            gains = {key: tuple(a + (b - a) * weight for a, b in zip(left[key], right[key]))
                     for key in left}
            return _Fade(previous, None, start, length, gains=gains)
        end = self.window.stop if self.frozen is None else self.begin + self.length
        stop = min(start + length, end)
        old = self.source(start, stop)
        blend = old + (previous.mix(controls, start, stop) - old) * weight
        return _Fade(None, None, start, stop - start, blend)


class PlaybackSession:
    """Keep a trusted workspace ready for interactive playback until close().

    Open once per project. Preparation starts while stopped. Play, stop, seek,
    adjust and read never wait for a render. Use read on a host feeder thread,
    outside device callbacks. Always close the session to release private files.
    """

    def __init__(self, workspace, *, region=None, position=None, loop=False, fade=128,
                 window_frames=None, cache_windows=8, allow_full=True, poll=.05,
                 store=".airlathe", base=None):
        self._opened = time.perf_counter()
        if type(loop) is not bool or type(allow_full) is not bool:
            raise ValueError("expected boolean loop and allow_full")
        if type(fade) is not int or fade < 0:
            raise ValueError("expected a nonnegative fade in frames")
        if window_frames is not None and (type(window_frames) is not int or window_frames < 1):
            raise ValueError("expected a positive window size in frames")
        if type(cache_windows) is not int or cache_windows < 3:
            raise ValueError("expected at least three cache windows")
        if type(poll) not in (int, float) or not 0 < poll <= threading.TIMEOUT_MAX:
            raise ValueError("expected a positive finite polling interval in seconds")
        self._ws = workspace if isinstance(workspace, Workspace) else Workspace(workspace)
        view = self._ws.snapshot()
        project = view["project"]
        self.rate, self.frames = project["rate"], project["frames"]
        self.start, self.end = route(project, [[0, self.frames] if region is None else region])[0]
        self._position = self.start if position is None else self._frame(position)
        self._width = window_frames or self.rate * 2
        self._capacity = cache_windows
        self._poll, self._loop, self._fade = poll, loop, fade
        self._options = dict(root=self._ws.path.parent, store=Path(store).resolve(), base=base,
                             allow_full=allow_full, fallback_span=(self.start, self.end))
        self._condition = threading.Condition()
        self._wake = threading.Event()
        self._latest = view["token"]
        self._cache = OrderedDict()
        self._events = []
        self._active = self._pending = None
        self._error = self._buffer_error = None
        self._controls = self._transition = self._change = None
        self._closed = self._playing = False
        self._emitted = self._misses = 0
        self._first_block = self._request = None
        self._scratch = TemporaryDirectory(prefix="endpin-")
        self._pinned = self._audition = None
        self._threads = [threading.Thread(target=target, name=name, daemon=True)
                         for name, target in [("endpin-score", self._follow),
                                              ("endpin-cache", self._fill)]]
        self._wake.set()
        for thread in self._threads:
            thread.start()

    def _frame(self, frame):
        if type(frame) is not int or not self.start <= frame < self.end:
            raise ValueError("expected a project frame inside the playback region")
        return frame

    def _check(self):
        if self._closed:
            raise RuntimeError("session closed")

    def _event(self, action, **details):
        self._events.append(dict(action=action, project_frame=self._position,
                                 output_frame=self._emitted, **details))

    def _pin(self, project, files):
        # Airlathe pins files through a verified Render. A private one-frame
        # project avoids processing the score or leaving an archival copy.
        if not files or self._options["base"] is not None or not can_pin(project):
            return None
        if files != self._pinned:
            silence = dict(nodes={"z": dict(op="control", value=0)}, outputs=["z"])
            pin = dict(version=1, rate=self.rate, frames=1, output="silent",
                       attachments={str(i): name for i, name in enumerate(files)},
                       nodes={"silent": dict(op="patch", graph=silence)})
            run = al.render(pin, root=self._options["root"], store=self._scratch.name)
            if run.manifest["files"] != files:
                raise ValueError("workspace inputs changed while pinning")
            self._audition = run.audition()
            self._pinned = files
        return self._audition

    def _bounds(self, position):
        start = self.start + (position - self.start) // self._width * self._width
        return start, min(start + self._width, self.end)

    def _cursor(self):
        # At EOF keep the next start ready for replay.
        return self.start if self._position == self.end else self._position

    def _ahead(self, frame):
        """Cover the cursor and next window, including a short tail before a wrap."""
        start, stop = self._bounds(frame)
        spans = [(start, stop)]
        if stop < self.end:
            spans.append(self._bounds(stop))
        if self._loop and start > self.start and spans[-1][1] == self.end:
            spans.append(self._bounds(self.start))
        return spans

    def _find(self, version, frame):
        if version is None:
            return None
        for key in reversed(self._cache):
            window = self._cache[key]
            if key[0] == version.token and window.start <= frame < window.stop:
                self._cache.move_to_end(key)
                return window

    def _save(self, version, window):
        # The user may have jumped to the least recently used page while
        # this result was in flight. Keep the new cursor resident.
        self._find(version, self._cursor())
        self._cache[version.token, window.start] = window
        if len(self._cache) > self._capacity:
            self._cache.popitem(last=False)
        self._condition.notify_all()

    def _render(self, version, bounds):
        # Reuse only within this workspace. Every file identity was verified
        # against its first use, even when the new graph names different takes.
        with self._condition:
            reuse = next((w for w in reversed(self._cache.values())
                          if w.start <= bounds[0] and w.stop >= bounds[1]), None)
        return prepare_audio(version.project, *bounds, reuse=reuse,
                             audition=version.audition, **self._options)

    def _follow(self):
        """Prepare the latest edit independently of playback and read-ahead."""
        while True:
            self._wake.wait(self._poll)
            self._wake.clear()
            token = bounds = None
            try:
                token = self._ws.current_token()
                with self._condition:
                    if self._closed:
                        return
                    self._latest = token
                    if self._error and self._error["token"] == token:
                        continue
                    self._error = None
                    if self._active and self._active.token == token:
                        continue
                    self._pending = token
                    spans = self._ahead(self._cursor())
                    bounds = spans[0]
                    # Keep the previous mix playing until an edit can carry
                    # the listener through the next window boundary.
                    if not self._playing or not self._active:
                        spans = spans[:1]
                    self._condition.notify_all()
                project = self._ws.snapshot(expected=token)["project"]
                files = self._ws._verify_project(project)
                version = _Version(token, project, self._pin(project, files))
                windows = []
                for span in spans:
                    windows.append(self._render(version, span))
                    if windows[-1].fallbacks:
                        break
                latest = self._ws.current_token()
                with self._condition:
                    if self._closed:
                        return
                    self._latest, self._pending = latest, None
                    if token != latest or not any(w.start <= self._cursor() < w.stop for w in windows):
                        self._event("discard", token=token)
                        self._wake.set()
                    else:
                        self._activate(version, windows)
                    self._condition.notify_all()
                del windows
            except Exception as exc:
                with self._condition:
                    if self._closed:
                        return
                    self._pending = None
                    if isinstance(exc, Conflict):
                        self._latest = exc.current
                        self._wake.set()
                    elif bounds and bounds != self._bounds(self._cursor()):
                        self._event("discard", token=token)
                        self._wake.set()
                    else:
                        error = dict(token=token, type=type(exc).__name__, message=str(exc))
                        if self._error != error:
                            self._event("error", **error)
                        self._error = error
                    self._condition.notify_all()

    def _needed(self):
        if not self._active:
            return None
        spans = self._ahead(self._cursor())
        start = spans[0][0]
        if not self._playing and start > self.start and len(spans) < self._capacity:
            spans.append(self._bounds(start - 1))
        for bounds in spans:
            if self._find(self._active, bounds[0]) is None:
                if self._buffer_error and self._buffer_error["start"] == bounds[0]:
                    return None
                return bounds

    def _fill(self):
        while True:
            with self._condition:
                while not self._closed:
                    bounds = self._needed()
                    if bounds:
                        break
                    self._condition.wait()
                if self._closed:
                    return
                version = self._active
            try:
                if version.audition is None:
                    self._ws._verify_project(version.project)
                window = self._render(version, bounds)
                error = None
            except Exception as exc:
                error = dict(token=version.token, start=bounds[0],
                             type=type(exc).__name__, message=str(exc))
            with self._condition:
                if self._closed:
                    return
                if self._active is version:
                    if error:
                        self._buffer_error = error
                        self._event("buffer_error", **error)
                    else:
                        self._save(version, window)
                    self._condition.notify_all()

    def _fade_from(self, previous, fade):
        # Coalesce requests until the feeder actually consumes audio. A
        # superseded destination must never become the source of a new fade.
        if self._playing and previous:
            if self._change is None:
                self._change = previous, self._controls, fade
            else:
                self._change = self._change[0], self._change[1], fade

    def _activate(self, version, windows):
        self._fade_from(self._find(self._active, self._position), self._fade)
        self._active = version
        self._controls = self._buffer_error = None
        for window in windows:
            self._save(version, window)
        audio = self._find(version, self._cursor())
        if self._first_block is None:
            self._first_block = time.perf_counter() - self._opened
        self._event("activate", token=version.token, start=audio.start, stop=audio.stop,
                    full_fallbacks=audio.fallbacks)

    def play(self):
        """Start or resume at the cursor. After EOF restart at the region start."""
        with self._condition:
            self._check()
            if not self._playing:
                self._position = self._cursor()
                self._playing = True
                self._request = time.perf_counter()
                self._event("play")
                self._condition.notify_all()

    def stop(self):
        """Hold the cursor and keep preparing audio and following edits."""
        with self._condition:
            self._check()
            self._playing = False
            self._transition = self._change = self._request = None
            self._event("stop")
            self._condition.notify_all()

    def seek(self, frame):
        """Move the cursor immediately. A cold target is prepared in the background."""
        with self._condition:
            self._check()
            previous, self._position = self._position, self._frame(frame)
            self._transition = self._change = None
            if self._playing:
                self._request = time.perf_counter()
            if self._error and self._bounds(frame) != self._bounds(previous):
                self._error = None
                self._wake.set()
            self._event("seek", previous=previous)
            self._condition.notify_all()

    @property
    def controls(self):
        """Copy the current track faders, or return None without editable stems."""
        with self._condition:
            window = self._find(self._active, self._cursor())
            return deepcopy(self._controls or (window and window.controls))

    def adjust(self, controls, *, fade=128):
        """Audition complete faders on the next read. None restores the saved controls."""
        if type(fade) is not int or fade < 0:
            raise ValueError("expected a nonnegative fade in frames")
        with self._condition:
            self._check()
            window = self._find(self._active, self._cursor())
            if controls is not None:
                if not window or window.controls is None:
                    raise ValueError("no prepared track faders at this position")
                if (not isinstance(controls, dict) or controls.keys() != window.controls.keys()
                        or any(not isinstance(row, dict) or row.keys() != window.controls[key].keys()
                               for key, row in controls.items())):
                    raise ValueError("expected gain, pan, mute and solo for every prepared track ID")
                levels({"tracks": controls})
            self._fade_from(window, fade)
            self._controls = deepcopy(controls)
            self._event("adjust", temporary=controls is not None, fade=fade)

    def _block(self, window, start, stop):
        if self._controls is not None and window.controls is None:
            raise RuntimeError("no prepared stems for the temporary controls")
        current = window.mix(self._controls, start, stop)
        if self._change:
            previous, controls, fade = self._change
            length = min(fade, previous.stop - start)
            if length <= 0 or (self._transition is None and previous is window
                               and controls == self._controls):
                self._transition = None
            elif self._transition:
                self._transition = self._transition.interrupt(previous, controls, start, length)
            else:
                self._transition = _Fade(previous, controls, start, length)
            self._change = None
        if self._transition:
            import numpy as np

            begin, length = self._transition.begin, self._transition.length
            until = min(begin + length, stop)
            old = self._transition.source(start, until)
            weight = (np.arange(start - begin, until - begin) + 1) / length
            current = current.copy()
            blend = current[:, :until-start]
            mixed = old + (blend - old) * weight
            if until == begin + length:
                self._transition = None
                mixed[:, -1] = blend[:, -1]
            blend[:] = mixed
        return current

    def read(self, frames):
        """Return up to frames stereo samples, None on a miss or an empty array while stopped.

        A short block can end at a buffer boundary. Missing audio never advances
        the cursor. Use one feeder outside the device callback.
        """
        import numpy as np

        if type(frames) is not int or frames < 1:
            raise ValueError("expected a positive frame count")
        with self._condition:
            self._check()
            if not self._playing:
                return np.empty((2, 0), dtype=np.float32)
            size = frames if self._loop else min(frames, self.end - self._position)
            output = np.empty((2, size), dtype=np.float32)
            written = 0
            while written < size:
                start = self._position
                window = self._find(self._active, start)
                if window is None:
                    self._misses += 1
                    break
                stop = min(window.stop, start + size - written)
                output[:, written:written + stop - start] = self._block(window, start, stop)
                if self._request is not None:
                    self._event("deliver", token=self._active.token,
                                delay_seconds=time.perf_counter() - self._request)
                    self._request = None
                written += stop - start
                self._emitted += stop - start
                self._position = stop
                if stop == self.end:
                    if self._loop:
                        self._position = self.start
                    else:
                        self._playing = False
                        self._event("end")
            self._condition.notify_all()
            return output[:, :written] if written else None

    def status(self):
        """Describe the transport, prepared project ranges, versions and failures."""
        with self._condition:
            current = self._find(self._active, self._cursor())
            token = self._active.token if self._active else None
            return dict(rate=self.rate, playing=self._playing, closed=self._closed, position=self._position,
                        emitted=self._emitted, start=self.start, stop=self.end, loop=self._loop,
                        ready=current is not None, active=token, pending=self._pending,
                        prepared=sorted([w.start, w.stop] for (t, _), w in self._cache.items() if t == token),
                        full_fallbacks=list(current.fallbacks) if current else [],
                        first_block_seconds=self._first_block, misses=self._misses,
                        temporary=self._controls is not None,
                        error=self._error.copy() if self._error else None,
                        buffer_error=self._buffer_error.copy() if self._buffer_error else None)

    def events(self):
        """Copy control requests and deliveries measured before the host's output buffer."""
        with self._condition:
            return [event.copy() for event in self._events]

    def _missing(self, frames):
        cursor = self._cursor()
        for start, stop in self._ahead(cursor):
            if self._find(self._active, start) is None:
                return start
            frames -= stop - cursor
            if frames <= 0:
                break
            cursor = stop if stop < self.end else self.start
        return None

    def wait_ready(self, *, token=None, frames=1, timeout=None):
        """Wait on a control thread for up to one window from the cursor, optionally for an edit."""
        if type(frames) is not int or not 1 <= frames <= self._width:
            raise ValueError("expected a positive frame count up to one window")
        if timeout is not None and (type(timeout) not in (int, float)
                                    or not 0 <= timeout <= threading.TIMEOUT_MAX):
            raise ValueError("invalid wait timeout")
        deadline = None if timeout is None else time.monotonic() + timeout
        with self._condition:
            if token is not None:
                identity, _, number = token.rpartition(".") if isinstance(token, str) else ("", "", "")
                if (identity != self._latest.rsplit(".", 1)[0] or not number.isdecimal()
                        or str(int(number)) != number):
                    raise ValueError("expected a token from this workspace")
            self._wake.set()
            while True:
                self._check()
                state = self.status()
                missing = self._missing(frames)
                if missing is None and token in (None, state["active"]):
                    return state
                if token is not None and int(number) < int(self._latest.rsplit(".", 1)[1]):
                    raise Conflict(token, self._latest)
                if self._error and (token is None or self._error["token"] in (token, None)):
                    raise RuntimeError(self._error["message"])
                if (self._buffer_error and token in (None, state["active"])
                        and self._buffer_error["start"] == missing):
                    raise RuntimeError(self._buffer_error["message"])
                remaining = None if deadline is None else deadline - time.monotonic()
                if remaining is not None and remaining <= 0:
                    raise TimeoutError("still preparing playback")
                self._condition.wait(remaining)

    def retry(self):
        """Retry failed preparation after fixing the cause."""
        with self._condition:
            self._check()
            self._error = self._buffer_error = None
            self._wake.set()
            self._condition.notify_all()

    def close(self):
        """Join background workers and release cached audio and the private snapshot."""
        with self._condition:
            self._closed = True
            self._playing = False
            self._wake.set()
            self._condition.notify_all()
        for thread in self._threads:
            thread.join()
        with self._condition:
            self._cache.clear()
            self._active = self._pending = self._transition = None
            self._audition = self._controls = self._change = None
            self._scratch.cleanup()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
