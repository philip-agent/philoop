"""Output-only transport. No devices or subprocesses are opened on construction."""

import queue
import shutil
import subprocess
import tempfile
import threading
import time
import wave
from contextlib import ExitStack
from dataclasses import dataclass
from pathlib import Path

import endpin as ep

from .project import live_frames

# Limit how much temporary render history we carry into the next stem build.
_RENDER_BUDGET = 512 * 1024 * 1024


class PitchPreview:
    """Reference notes on one short-lived Airlathe Live graph, independent of the song."""

    def __init__(self, emit):
        self.emit = emit
        self.commands = queue.Queue()
        self.closing = threading.Event()
        self.worker = threading.Thread(target=self._listen)
        self.worker.start()

    def close(self):
        self.closing.set()
        self.commands.put(None)
        self.worker.join()

    def _listen(self):
        while True:
            pitch = self.commands.get()
            if pitch is None:
                return
            if pitch == "stop":
                continue
            try:
                with tempfile.TemporaryDirectory() as tmp:
                    if self._play(Path(tmp) / "clock.wav", pitch):
                        return
            except Exception as exc:
                if self.closing.is_set():
                    return
                self.emit(error=str(exc))

    def _play(self, path, pitch):
        # The WAV supplies only a clock. Airlathe synthesizes the tone and
        # smooths pitch and gain changes in its own real-time graph.
        with wave.open(str(path), "wb") as silent:
            silent.setparams((1, 2, 48000, 48000, "NONE", ""))
            silent.writeframes(bytes(96000))
        graph = dict(nodes={
            "hz": dict(op="control", value=440),
            "level": dict(op="control", value=0),
            "tone": dict(op="sine", hz="hz"),
            "out": dict(op="mul", a="tone", b="level"),
        }, outputs=["out", "out"])
        session = ep.play(path, route=[[0, 48000]] * 3600, graph=graph, wait=False)
        try:
            while pitch is not None and pitch != "stop":
                session.set("hz", 440 * 2 ** ((pitch - 69) / 12), ramp=48)
                session.set("level", .08, ramp=160)
                try:
                    pitch = self.commands.get(timeout=.18)
                except queue.Empty:
                    session.set("level", 0, ramp=3600)
                    try:
                        pitch = self.commands.get(timeout=3)
                    except queue.Empty:
                        break
            return pitch is None
        finally:
            session.stop()


def playhead(route, elapsed):
    for start, end in route:
        if elapsed < end - start:
            return start + elapsed
        elapsed -= end - start
    return route[-1][1]


class _Graph:
    """Receive Endpin's validated replacement graph before opening an output.

    LiveMix.sync checks the bank against the compiled project. Using the
    replacement as the initial graph avoids a block of the old mixer settings.
    """

    @staticmethod
    def replace(graph, **_):
        return graph


@dataclass
class _Bank:
    workspace: Path
    token: str
    mix: ep.LiveMix
    folder: tempfile.TemporaryDirectory
    graph: dict

    def covers(self, bounds):
        return self.mix.start <= bounds[0] and bounds[1] <= self.mix.stop

    def can_retain_renders(self, ws):
        if ws.path != self.workspace:
            return False
        remaining = _RENDER_BUDGET
        for path in (Path(self.folder.name) / "renders").rglob("*"):
            if path.is_file():
                remaining -= path.stat().st_size
                if remaining < 0:
                    return False
        return True

    def matches(self, ws, view):
        if ws.path != self.workspace or not self.mix.path.is_file():
            return False
        if view["token"] != self.token:
            try:
                graph = self.mix.sync(_Graph(), view["project"])
            except ValueError:
                return False
            self.graph = graph
            self.token = view["token"]
        return True


def _levels(controls, score):
    tracks = score.get("tracks", {})
    defaults = dict(gain=1, pan=0, mute=False, solo=False)
    for key, row in controls.items():
        row.update({k: tracks.get(key, {}).get(k, v) for k, v in defaults.items()})


def _offset(visits, frame):
    """Map a project frame to its first occurrence in the resolved play order."""
    elapsed = 0
    for start, end in visits:
        if start <= frame < end:
            return elapsed + frame - start
        elapsed += end - start
    return None


def _suffix(route, offset):
    """The unplayed visits when resuming at a route-relative offset."""
    for i, (start, end) in enumerate(route):
        if offset < end - start:
            return [[start + offset, end], *route[i + 1:]]
        offset -= end - start
    return []


@dataclass(frozen=True)
class _Cursor:
    visits: list
    offset: int = 0
    serial: int = 0

    def bounds(self, repeat):
        visits = self.visits if repeat else _suffix(self.visits, self.offset)
        return [min(a for a, _ in visits), max(b for _, b in visits)]

    @property
    def frame(self):
        return playhead(self.visits, self.offset)


class Transport:
    """Own one listener. All blocking audio work runs off the desktop and command threads."""

    def __init__(self, emit):
        self.emit = emit
        self.thread = None
        self.cache = None
        self.resources = ExitStack()
        self.session = self.session_key = None
        self.cancel = threading.Event()
        self.updates = queue.Queue()
        self.visits = None
        self.jumps = queue.SimpleQueue()

    def active(self):
        return self.thread is not None and self.thread.is_alive()

    def start(self, song, cmd):
        if self.active():
            raise ValueError("Stop playback before starting another stream.")
        route = song.order(cmd["regions"])
        offset = 0
        if cmd["regions"] and route[0][0] < cmd["start"] < route[0][1]:
            offset = cmd["start"] - route[0][0]
        elif not cmd["regions"] and cmd["start"]:
            tail = ep.route(song.view["project"], [[cmd["start"], route[0][1]]])
            if cmd["follow"] and not cmd["loop"]:
                offset = tail[0][0] - route[0][0]
            else:
                route = tail
        if cmd["follow"] and len(route) != 1:
            raise ValueError("Choose one region or the full song to follow edits.")
        self.cancel.clear()
        self.updates = queue.Queue()
        self.jumps = queue.SimpleQueue()
        self.visits = route
        self.thread = threading.Thread(target=self._run, args=(song.ws, cmd, _Cursor(route, offset)))
        self.thread.start()

    def seek(self, song, cmd):
        # The desktop never calls a blocking graph or stream operation.
        frame = cmd["frame"]
        if type(frame) is not int or not 0 <= frame < song.display["frames"]:
            raise ValueError("Choose a frame inside the song.")
        if not self.active():
            if self.session and self.session.start <= frame < self.session.end:
                self.session.seek(frame)
            return
        if self.cancel.is_set() or self.visits is None:
            return
        offset = _offset(self.visits, frame)
        if offset is None or cmd.get("clear_range"):
            self.visits = song.order([])
            offset = frame
        self.jumps.put(_Cursor(self.visits, offset, cmd.get("serial", 0)))

    def _latest_jump(self):
        latest = None
        while True:
            try:
                latest = self.jumps.get_nowait()
            except queue.Empty:
                return latest

    def stop(self):
        self.cancel.set()

    def play_file(self, path):
        if self.active():
            raise ValueError("Stop playback before playing another file.")
        self.visits = None
        self.cancel.clear()
        self.thread = threading.Thread(target=self._file, args=(path,))
        self.thread.start()

    def _file(self, path):
        try:
            self.emit(status=f"Playing {path.name}")
            session = ep.play(path, wait=False)
            while session.running() and not self.cancel.wait(.02):
                pass
            if session.running():
                session.stop()
            else:
                session.wait()
        except Exception as exc:
            self.emit(error=str(exc))
        finally:
            self.emit(stopped=True)

    def close(self):
        self.stop()
        if self.thread:
            self.thread.join()
        self.clear()

    def clear(self):
        self.release_follow()
        if self.cache:
            self.cache.folder.cleanup()
            self.cache = None

    def release_follow(self):
        self.session = self.session_key = None
        self.resources.close()

    def _run(self, ws, cmd, cursor):
        try:
            self.emit(status="Checking audio…")
            view = ws.snapshot(expected=cmd["token"], verify=True)
            if cmd["follow"]:
                self._follow(ws, cursor, cmd["loop"], view["token"])
            else:
                self.release_follow()
                self._live(ws, view, cursor, cmd["loop"])
        except Exception as exc:
            if not self.cancel.is_set():
                self.emit(error=str(exc))
        finally:
            self.emit(stopped=True)

    def _prepare(self, ws, view, bounds):
        if bounds[1] - bounds[0] > live_frames(view["score"]):
            raise ValueError("This interval exceeds the Live mixer limit. "
                             "Choose a shorter passage or switch to Follow score.")
        # _run has verified the workspace files even for cache hits. Sync
        # checks the stem graph and routing, but does not reread source files.
        # A packed WAV would freeze volatile instruments across Play requests.
        # Rebuild it and let Airlathe reuse only the cacheable renders.
        reusable = all(node.get("cache", node["op"] != "plugin")
                       for node in view["project"]["nodes"].values())
        if reusable and self.cache and self.cache.covers(bounds) and self.cache.matches(ws, view):
            return self.cache
        self.emit(status="Preparing audio…")
        if self.cache and self.cache.can_retain_renders(ws):
            # Endpin can reuse unchanged audio in its store, even when it
            # must pack a fresh WAV. This worker owns the old idle bank.
            tmp = self.cache.folder
            self.cache.mix.path.unlink(missing_ok=True)
            self.cache = None
        else:
            self.clear()
            tmp = tempfile.TemporaryDirectory()
        try:
            mix = ep.prepare_mix(view["project"], Path(tmp.name) / "stems.wav", region=bounds,
                                 root=ws.path.parent, store=Path(tmp.name) / "renders")
            self.cache = _Bank(ws.path, view["token"], mix, tmp, mix.graph)
        except Exception:
            tmp.cleanup()
            raise
        return self.cache

    def _pending_auditions(self, auditions):
        # Each committed view replaces all earlier temporary controls.
        while True:
            try:
                update = self.updates.get_nowait()
            except queue.Empty:
                return
            if "project" in update:
                auditions.clear()
            else:
                auditions[update["track"], update["field"]] = update["value"]

    def _live(self, ws, view, cursor, repeat):
        bank = None
        auditions = {}
        while cursor is not None and not self.cancel.is_set():
            cursor = self._latest_jump() or cursor
            bounds = cursor.bounds(repeat)
            if bank is None or not bank.covers(bounds):
                if bank is not None:
                    view = ws.snapshot(verify=True)
                bank = self._prepare(ws, view, bounds)
                # The verified snapshot already includes every edit queued
                # before the token check. Only unreleased faders override it.
                while not self.cancel.is_set():
                    self._pending_auditions(auditions)
                    if ws.current_token() == view["token"]:
                        break
                    view = ws.snapshot(verify=True)
                    if not bank.matches(ws, view):
                        bank = None
                        break
                if self.cancel.is_set():
                    return
                if bank is None:
                    continue
                controls = bank.mix.controls
                _levels(controls, view["score"])
                for (track, field), value in auditions.items():
                    if track in controls:
                        controls[track][field] = value
                graph = bank.mix.adjust(_Graph(), controls) if auditions else bank.graph
                auditions.clear()
                if not self.jumps.empty():
                    continue
            else:
                # Reopening a finite output retains temporary fader auditions.
                graph = bank.mix.adjust(_Graph(), controls)
            cursor = self._listen(bank.mix, graph, controls, cursor, repeat, view["project"])

    def _mixer_graph(self, mix, controls, retry):
        """Coalesce fader motion between output callbacks into one replacement."""
        try:
            update = self.updates.get(timeout=.005 if retry is not None else .018)
        except queue.Empty:
            return retry
        project = None
        while True:
            if "project" in update:
                _levels(controls, update["score"])
                project = update["project"]
            elif update["track"] in controls:
                controls[update["track"]][update["field"]] = update["value"]
            try:
                update = self.updates.get_nowait()
            except queue.Empty:
                break
        if project is not None:
            try:
                mix.sync(_Graph(), project)
            except ValueError:
                self.emit(status="Stems changed. Replay for new notes or choose Follow score.")
        return mix.adjust(_Graph(), controls)

    def _listen(self, mix, graph, controls, cursor, repeat, project):
        visits = cursor.visits
        cycle = sum(b - a for a, b in visits)
        repeats = min(65536 // len(visits), 1 + 3600 * project["rate"] // cycle) if repeat else 1
        # The output reads bank-relative frames. The UI and seeks use project frames.
        if repeat:
            route = _suffix(mix.route(project, visits) * repeats, cursor.offset)
        else:
            route = mix.route(project, _suffix(visits, cursor.offset))
        deadline = cycle * repeats - cursor.offset
        shift = 0
        applied_at = 0
        serial = cursor.serial
        pending = None
        replacement = None
        session = ep.play(mix.path, route=route, graph=graph, wait=False)
        try:
            status = "Playing   /   Live mixer"
            if mix.full_fallbacks:
                status += "   /   Some processors needed the full song"
            self.emit(status=status)
            while session.running() and not self.cancel.is_set():
                try:
                    state = session.status()
                except RuntimeError:
                    if session.running():
                        raise
                    break
                # played_frames is an output clock. Only the applied command
                # reports the block in which the backing actually jumped.
                if pending:
                    command, jump = pending
                    if state["applied"] < command:
                        self.cancel.wait(.003)
                        continue
                    applied_at = state["last_applied_frame"]
                    shift = jump.offset - cursor.offset - applied_at
                    serial = jump.serial
                    pending = None
                jump = self._latest_jump()
                if jump is not None:
                    if jump.visits != visits or jump.offset < cursor.offset:
                        return jump
                    # Do not send a fader replacement until this ID has been
                    # observed. The session exposes only the last applied frame.
                    try:
                        reply = session.seek(jump.offset - cursor.offset)
                    except RuntimeError:
                        if session.running():
                            raise
                        # The output ended between its status reply and seek.
                        return jump
                    pending = reply["id"], jump
                    continue
                elapsed = max(applied_at, state["played_frames"]) + shift
                if elapsed >= deadline:
                    return None
                frame = playhead(visits, (cursor.offset + elapsed) % cycle)
                self.emit(frame=frame, serial=serial)
                replacement = self._mixer_graph(mix, controls, replacement)
                if replacement is not None:
                    try:
                        session.replace(replacement)
                        replacement = None
                    except RuntimeError as exc:
                        # Airlathe accepts another graph once the fade completes.
                        # Keep checking seeks, Stop and newer settings meanwhile.
                        if not session.running():
                            break
                        if "previous replacement is still pending or fading" not in str(exc):
                            raise
        finally:
            if session.running():
                session.stop()
            else:
                session.wait()
        if self.cancel.is_set():
            return None
        if pending:
            return pending[1]
        if jump := self._latest_jump():
            return jump
        # A backward seek doesn't extend Airlathe's original output deadline.
        # At natural EOF resume the missing tail from the same packed WAV.
        if shift < 0 and not repeat:
            return _Cursor(visits, cycle + shift, serial)
        return None

    def _follow_session(self, ws, cursor, repeat):
        bounds, = cursor.visits
        key = ws.path, tuple(bounds), repeat
        if self.session_key != key:
            self.release_follow()
            with ExitStack() as resources:
                store = resources.enter_context(tempfile.TemporaryDirectory())
                stream = resources.enter_context(ep.PlaybackSession(
                    ws, region=bounds, position=cursor.frame, loop=repeat, store=store))
                self.resources = resources.pop_all()
            self.session, self.session_key = stream, key
        else:
            self.session.seek(cursor.frame)
            state = self.session.status()
            if state["error"] or state["buffer_error"]:
                self.session.retry()
        return self.session

    def _follow(self, ws, cursor, repeat, token):
        exe = shutil.which("ffplay")
        if not exe:
            raise FileNotFoundError("Follow score requires FFplay on PATH.")
        while cursor is not None and not self.cancel.is_set():
            cursor = self._latest_jump() or cursor
            stream = self._follow_session(ws, cursor, repeat)
            # Don't replay an old active version on a fresh Play. While playback
            # is running, Endpin handles incoming edits and their transitions.
            waiting = False
            while not self.cancel.is_set() and self.jumps.empty():
                try:
                    stream.wait_ready(token=token, timeout=.025)
                    break
                except ep.Conflict as conflict:
                    token = conflict.current
                except TimeoutError:
                    if not waiting:
                        self.emit(status="Preparing audio near the playhead…")
                        waiting = True
            if self.cancel.is_set():
                return
            if not self.jumps.empty():
                continue
            stream.play()
            try:
                cursor = self._feed(stream, exe, cursor)
            finally:
                stream.stop()
                if stream.status()["temporary"]:
                    stream.adjust(None, fade=0)

    def _audition(self, stream):
        while True:
            try:
                update = self.updates.get_nowait()
            except queue.Empty:
                return
            if update is None:
                if stream.status()["temporary"]:
                    stream.adjust(None)
                continue
            controls = stream.controls
            if controls and update["track"] in controls:
                controls[update["track"]][update["field"]] = update["value"]
                try:
                    stream.adjust(controls)
                except ValueError:
                    # A newly activated score may no longer have these stems.
                    # The committed fader move will still arrive via the workspace.
                    continue

    def _feed(self, stream, exe, cursor):
        # FFplay consumes stereo PCM. Keep its input open on in-region seeks.
        args = [exe, "-loglevel", "error", "-nodisp", "-autoexit", "-nofind_stream_info",
                "-f", "f32le", "-sample_rate", str(stream.rate), "-ch_layout", "stereo", "-i", "pipe:0"]
        with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, bufsize=0,
                              creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)) as player:
            deadline = time.monotonic()
            last = 0
            waiting = False
            try:
                while not self.cancel.wait(max(0, deadline - time.monotonic() - .04)):
                    if jump := self._latest_jump():
                        if jump.visits != cursor.visits:
                            return jump
                        stream.seek(jump.frame)
                        # Reading the final block stops Endpin even while it
                        # is still playing out. Resume if the seek landed then.
                        stream.play()
                        cursor = jump
                        last = 0
                    self._audition(stream)
                    chunk = stream.read(512)
                    if chunk is None:
                        # A cold window has no samples yet. Don't advance the
                        # displayed position or mistake a cache miss for EOF.
                        state = stream.status()
                        if state["buffer_error"]:
                            raise RuntimeError(state["buffer_error"]["message"])
                        if not waiting:
                            self.emit(status="Preparing audio near the playhead…")
                            waiting = True
                        self.cancel.wait(.005)
                        continue
                    if not chunk.shape[1]:
                        break
                    player.stdin.write(chunk.T.astype("<f4", copy=False).tobytes())
                    now = time.monotonic()
                    deadline = max(deadline, now) + chunk.shape[1] / stream.rate
                    if waiting or now - last > .03:
                        state = stream.status()
                        status = "Following score"
                        if state.get("full_fallbacks"):
                            status += "   /   Some processors needed the full song"
                        if state["pending"]:
                            status = "Following score   /   Preparing changes…"
                        if state["error"]:
                            status = "Keeping last mix   /   " + state["error"]["message"]
                        self.emit(frame=state["position"], status=status, serial=cursor.serial)
                        last = now
                        waiting = False
                if not self.cancel.is_set():
                    player.stdin.close()
                    limit = time.monotonic() + 5
                    while player.poll() is None and not self.cancel.wait(.01):
                        if jump := self._latest_jump():
                            return jump
                        if time.monotonic() >= limit:
                            raise RuntimeError("FFplay did not finish this output.")
                    if not self.cancel.is_set() and player.wait():
                        raise RuntimeError("FFplay could not play this output.")
            finally:
                if player.poll() is None:
                    player.kill()
