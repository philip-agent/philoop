"""One reviewed local process per request. The song never chooses what to run."""

import json
import os
import subprocess
import threading
from uuid import uuid4

import endpin as ep

from .listening import Listening
from .providers import PROVIDERS, signature


def focus(song, cmd):
    """Resolve a literal passage and validate selected object IDs against the workspace."""
    result = {}
    if "regions" in cmd:
        names = cmd["regions"]
        if not isinstance(names, list) or not names or not all(isinstance(n, str) for n in names):
            raise ValueError("Select one or more named sections.")
        spans = song.order(names)
        if len(names) == 1:
            result.update(region=names[0], frames=spans[0])
        else:
            # A play order can repeat sections or jump across unselected time.
            result.update(regions=names, spans=spans)
    elif "frames" in cmd:
        result["frames"], = song.order([cmd["frames"]])
    if "track" in cmd:
        track = next((t for t in song.display["tracks"] if t["id"] == cmd["track"]), None)
        if not track:
            raise ValueError("The selected track changed.")
        result["track"] = track["id"]
        for kind in ("notes", "clips"):
            ids = cmd.get(kind, [])
            if ids:
                if not set(ids).issubset(item["id"] for item in track[kind]):
                    raise ValueError("The selection changed.")
                result[kind] = ids
    return result


class Harness:
    def __init__(self, emit):
        self.emit = emit
        self.pending = None
        self.process = None
        self.worker = None
        self.listening = None

    def active(self):
        return self.process is not None

    def review(self, song, cmd, catalog):
        self.pending = None
        key = cmd.get("provider")
        program, args, script = catalog.discover(song.root).command(key, cmd.get("entry"), cmd.get("model"))
        provider = PROVIDERS[key]
        if not cmd["text"].strip():
            raise ValueError("Enter a request first.")
        view = song.ws.snapshot(verify=True, expected=cmd["token"])
        task = dict(version=1, workspace=song.ws.path.name, expected_token=view["token"],
                    project_sha256=ep.inspect_project(view["project"])["project_sha256"],
                    request=cmd["text"], **focus(song, cmd))
        review = dict(id=uuid4().hex, argv=[str(program), *args], cwd=str(song.root),
                      harness=provider.name, model=provider.model_name)
        listening = None
        if cmd.get("listen") is True:
            listening = Listening(key, song.ws.path, task, view["project"], review["argv"])
            review["listening"] = listening.review()
        review["stdin"] = json.dumps(task, ensure_ascii=False, indent=2) + "\n"
        files = {path: signature(path) for path in (program, script) if path}
        self.pending = (song.ws.path, view["token"], files, review, listening)
        self.emit(review=review)

    def run(self, song, review_id, *, listen=False):
        pending, self.pending = self.pending, None
        if not pending or self.active():
            raise ValueError("Review a new request before running.")
        workspace, token, files, review, listening = pending
        if type(listen) is not bool or listen != (listening is not None):
            raise ValueError("Review and confirm the listening choice again.")
        if (review_id != review["id"] or song.ws.path != workspace or
                any(signature(path) != info for path, info in files.items()) or token != song.view["token"]):
            raise ValueError("The request, executable or workspace changed. Review again.")
        song.ws.snapshot(verify=True, expected=token)
        # Only previously displayed arguments and bytes reach this process.
        env = None
        if listening:
            listening.open()
            if listening.environment:
                env = {**os.environ, **listening.environment}
        try:
            self.process = subprocess.Popen(
                review["argv"], cwd=review["cwd"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT, shell=False, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        except Exception:
            if listening:
                listening.close()
            raise
        self.listening = listening
        self.worker = threading.Thread(target=self._receive, args=(self.process, review["stdin"], song.ws),
                                       daemon=True)
        self.worker.start()

    def poll(self):
        listening = self.listening
        if listening and (message := listening.read_progress()) and self.listening is listening:
            self.emit(listening=message)

    def _receive(self, process, data, workspace):
        try:
            output, _ = process.communicate(data.encode("utf-8"))
            reply = output[-32000:].decode("utf-8", "replace")
            status = f"Harness exited with code {process.returncode}"
        except Exception as exc:
            status, reply = "Harness failed", str(exc)
        listening, self.listening = self.listening, None
        summary = None
        if listening:
            try:
                listening.read_progress()
                summary = listening.summary(workspace)
            finally:
                try:
                    listening.close()
                except OSError:
                    status += ". Could not remove temporary listening files."
        self.process = None
        self.emit(status=status, reply=reply or status, finished=True, listening=summary)

    def stop(self):
        process = self.process
        listening = self.listening
        try:
            if listening:
                listening.revoke()
        finally:
            if process is not None and process.poll() is None:
                process.kill()

    def close(self):
        self.stop()
        if self.worker:
            # A helper started by the program may still hold its output pipe.
            self.worker.join(timeout=2)
