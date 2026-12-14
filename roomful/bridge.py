"""Private newline-delimited messages on the desktop child's standard pipes."""

import json
import os
import queue
import sys
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import endpin as ep

from . import _write_request
from .harness import Harness, focus
from .project import Song, checkout, export_wav, fork, new_workspace
from .providers import Catalog
from .transport import PitchPreview, Transport


def demo():
    home = Path(os.environ.get("LOCALAPPDATA", Path.home() / ".local" / "share"))
    folder = Path(os.environ.get("ROOMFUL_HOME", home / "Roomful")) / "Night Bloom"
    folder.mkdir(exist_ok=True, parents=True)
    path = folder / "Night Bloom.sqlite"
    return ep.Workspace(path) if path.exists() else new_workspace(path, demo=True)


class Bridge:
    def __init__(self, emit):
        self.emit = emit
        self.audio = Transport(emit)
        self.tones = PitchPreview(emit)
        self.song = None
        self.poll_failed = False
        self.jobs = ThreadPoolExecutor(max_workers=1)
        self.follow = False
        self.harness = Harness(emit)
        self.catalog = Catalog()
        self.install_job = None

    def close(self):
        self.catalog.close()
        self.harness.close()
        self.tones.close()
        self.audio.close()
        self.jobs.shutdown()

    def load(self, ws, *, take=False):
        self.harness.pending = None
        self.catalog.approval = None
        self.tones.commands.put("stop")
        song = Song(ws)
        self.audio.clear()
        self.song = song
        self.poll_failed = False
        self.emit(song=song.display, opened=True, take=take, status="Song saved")

    def update(self, view, status, *, created=()):
        self.song.read(view)
        if self.audio.active() and self.audio.visits is not None:
            # End a temporary fader gesture even when release kept the old token.
            # Follow score reads committed changes from Endpin itself.
            self.audio.updates.put(None if self.follow else view)
        self.emit(song=self.song.display, status=status, created=created)

    def poll(self):
        try:
            self.check_install()
            self.harness.poll()
            if self.song and self.song.ws.current_token() != self.song.view["token"]:
                self.update(self.song.ws.snapshot(), "Shared edit received")
        except BrokenPipeError:
            raise
        except Exception as exc:
            # Keep polling for recovery without reopening a modal over Open/New.
            if not self.poll_failed:
                self.emit(error=str(exc))
            self.poll_failed = True
        else:
            self.poll_failed = False

    def check_install(self):
        if self.install_job is None or not self.install_job.done():
            return
        job, self.install_job = self.install_job, None
        try:
            name = job.result()
            message = f"{name} installed. Select it to use it."
            failed = False
        except Exception as exc:
            message, failed = str(exc), True
        self.emit(setup_finished=True, setup_message=message, setup_failed=failed,
                  status="Harness installation failed" if failed else message)
        self.emit(catalog=self.catalog.scan(self.song.root))

    def handle(self, cmd):
        self.check_install()
        op = cmd["op"]
        path = Path(cmd["path"]) if "path" in cmd else None
        if op == "cancel_harness":
            self.harness.stop()
            return
        if self.harness.active() and op in ("new", "open", "demo", "fork", "play", "play_file",
                                            "export", "review", "run_harness"):
            raise ValueError("Wait for the harness to finish or stop it first.")
        if op == "inspect":
            self.emit(report=ep.inspect_project(path), path=str(path))
            return
        if op in ("new", "open", "demo"):
            if self.audio.active():
                raise ValueError("Stop playback before changing workspaces.")
            if op == "demo":
                self.load(demo())
            elif op == "new":
                self.load(new_workspace(path, bpm=cmd["bpm"], bars=cmd.get("bars", 16),
                                        seconds=cmd.get("seconds")))
            elif path.suffix.lower() == ".sqlite":
                self.load(ep.Workspace(path), take=cmd.get("take", False))
            else:
                self.load(checkout(path, cmd["digest"]))
            return
        if op == "stop":
            self.audio.stop()
            return
        if op == "pitch":
            if not self.audio.active():
                self.tones.commands.put(cmd.get("pitch", "stop"))
            return
        song = self.song
        if not song:
            raise ValueError("Open a workspace first.")
        if op == "discover_harnesses":
            self.emit(catalog=self.catalog.scan(song.root))
            return
        if op == "install_harness":
            if self.install_job is not None:
                raise ValueError("A harness is already being installed.")
            key = cmd["provider"]
            tools = self.catalog.approve(key, cmd["ticket"], song.root)
            self.install_job = self.jobs.submit(self.catalog.install, tools, key)
            return
        if op == "seek":
            self.audio.seek(song, cmd)
            return
        if op == "release_follow":
            if self.audio.active():
                raise ValueError("Stop playback before switching modes.")
            self.audio.release_follow()
            return
        if op == "audition":
            if self.audio.active() and self.audio.visits is not None:
                self.audio.updates.put(cmd)
            return
        if cmd["token"] != song.view["token"]:
            raise ValueError("The workspace changed. Review the latest edit and try again.")
        if op == "fork":
            if self.audio.active():
                raise ValueError("Stop playback before switching takes.")
            self.load(fork(song, path, cmd["token"]), take=True)
        elif op in ("review", "run_harness"):
            if self.audio.active():
                raise ValueError("Stop playback first.")
            if op == "review":
                self.harness.review(song, cmd, self.catalog)
            else:
                # A stopped listener must not run an agent's new processors.
                self.audio.release_follow()
                self.harness.run(song, cmd["id"], listen=cmd.get("listen", False))
        elif op == "play":
            self.tones.commands.put("stop")
            self.follow = cmd["follow"]
            self.audio.start(song, cmd)
        elif op == "play_file":
            self.tones.commands.put("stop")
            self.follow = True
            self.audio.play_file(path)
        elif op == "publish":
            version = song.ws.publish(path, expected=cmd["token"])
            self.emit(status=f"Saved {version.path.name}", saved=str(version.path))
        elif op == "handoff":
            if not cmd["text"].strip():
                raise ValueError("Enter an edit request.")
            if path.parent.resolve() != song.root or path.exists() or path.is_symlink():
                raise ValueError("Choose a new request file beside the workspace.")
            selection = focus(song, cmd)
            version = song.ws.publish(path.with_suffix(".song.json"), expected=cmd["token"])
            _write_request(version.path, cmd["text"], path, cmd.get("region"), selection)
            self.emit(status=f"Saved local request and version in {song.root}", saved=str(path))
        elif op == "export":
            bounds, = song.order(cmd["regions"])
            future = self.jobs.submit(self._export, song, cmd["token"], bounds, path)
            future.add_done_callback(self._done)
        else:
            before = song.view["score"].get("notes", {})
            view = song.edit(cmd)
            created = []
            if op in ("note", "notes"):
                created = [key for key in view["score"].get("notes", {}) if key not in before]
            self.update(view, "Song saved", created=created)

    @staticmethod
    def _export(song, token, bounds, path):
        view = song.ws.snapshot(expected=token, verify=True)
        return export_wav(view["project"], song.root, bounds, path)

    def _done(self, job):
        try:
            saved = job.result()
            self.emit(status=f"Exported {saved.name}", saved=str(saved), exported=True)
        except Exception as exc:
            self.emit(error=str(exc), exported=True)


def run():
    messages = queue.Queue()
    lock = threading.Lock()

    def emit(**message):
        with lock:
            sys.stdout.buffer.write((json.dumps(message, allow_nan=False) + "\n").encode())
            sys.stdout.buffer.flush()

    def read():
        for line in sys.stdin.buffer:
            messages.put(line)
        messages.put(None)

    bridge = Bridge(emit)
    threading.Thread(target=read, daemon=True).start()
    try:
        while True:
            try:
                try:
                    line = messages.get(timeout=.22)
                except queue.Empty:
                    bridge.poll()
                    continue
                if line is None:
                    break
                cmd = json.loads(line)
                try:
                    bridge.handle(cmd)
                except Exception as exc:
                    if cmd["op"] in ("discover_harnesses", "install_harness"):
                        emit(setup_message=str(exc), setup_failed=True,
                             setup_finished=bridge.install_job is None)
                        continue
                    emit(error=str(exc), stopped=cmd["op"] in ("play", "play_file"),
                         finished=cmd["op"] == "run_harness",
                         exported=cmd["op"] == "export")
                    bridge.poll()
            except (BrokenPipeError, EOFError):
                break
            except Exception as exc:
                emit(error=str(exc))
    finally:
        bridge.close()


if __name__ == "__main__":
    run()
