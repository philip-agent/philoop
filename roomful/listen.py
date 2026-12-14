"""Private, single-run MCP stdio server. Only a bounded mix can leave this tool."""

import base64
import json
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

import endpin as ep

from .listening import MAX_SECONDS, MAX_WINDOWS


INTERVAL = {
    "visit": {"type": "integer", "minimum": 1, "description": "1-based play order index, default 1."},
    "start": {"type": "integer", "minimum": 0},
    "stop": {"type": "integer", "minimum": 1},
}
WINDOW = {
    "type": "object", "additionalProperties": False,
    "properties": {
        **INTERVAL,
        "clip": {"type": "string", "minLength": 1, "description": "Score clip ID to follow."},
        "note": {"type": "string", "minLength": 1, "description": "Score note ID to follow."},
        "before": {"type": "integer", "minimum": 0, "description": "Frames before onset, default 0."},
        "after": {"type": "integer", "minimum": 1, "description": "Frames from onset."},
    },
}
TOOL = {
    "name": "listen",
    "description": (
        "Hear the current Endpin mix as WAV audio. Call before any edits, then repeat the same "
        "request for original and current audio. Use absolute start and exclusive stop frames "
        f"(default first {MAX_SECONDS}s, next_start continues) OR windows for several excerpts. "
        "Each excerpt has JSON metadata then WAVs in the listed order. Stay inside each approved "
        "visit. Missing IDs return no audio. Never opens a sound device."
    ),
    "inputSchema": {
        "type": "object", "additionalProperties": False,
        "properties": {
            **INTERVAL,
            "windows": {
                "type": "array", "minItems": 1, "maxItems": MAX_WINDOWS, "items": WINDOW,
                "description": ("Each item uses start and stop, or a clip or note ID with after and "
                                "optional before to follow its onset across edits. Set visit per item. "
                                f"Up to {MAX_SECONDS}s total, counting repeats."),
            },
            "expected_token": {"type": "string", "description": "Reject changes since this workspace token."},
        },
    },
    "annotations": {"readOnlyHint": True, "openWorldHint": False},
}


def _text(value):
    return {"type": "text", "text": value}


def _audio(wav):
    return {"type": "audio", "mimeType": "audio/wav", "data": base64.b64encode(wav).decode("ascii")}


@dataclass(frozen=True)
class Window:
    visit: int
    frames: tuple[int, int] | None
    follow: tuple[str, str, int, int] | None = None

    @property
    def key(self):
        # Coincident events can move independently. Keep the original by identity.
        return (self.visit, *self.follow) if self.follow else self.frames


class Listener:
    def __init__(self, folder):
        self.folder = folder
        self.scope_file = folder / "scope.json"
        self.scope = json.loads(self.scope_file.read_text(encoding="utf-8"))
        self.workspace = ep.Workspace(self.scope["workspace"])
        self.originals = {}
        self.count = 0

    def _visit(self, visit):
        spans = self.scope["spans"]
        if type(visit) is not int or not 1 <= visit <= len(spans):
            raise ValueError("Choose a visit from the reviewed play order.")
        return spans[visit - 1]

    def _bounds(self, args):
        left, right = self._visit(args.get("visit", 1))
        rate = self.scope["rate"]
        start = args.get("start", left)
        if type(start) is not int or not left <= start < right:
            raise ValueError(f"Choose a start in the approved interval [{left}, {right}).")
        last = min(start + MAX_SECONDS * rate, right)
        stop = args.get("stop", last)
        minimum = min(right - left, (rate + 39) // 40)
        if type(stop) is not int or not start + minimum <= stop <= last:
            raise ValueError(f"Choose at least {minimum} frames ending no later than frame {last}.")
        return start, stop, right

    def _windows(self, requests, view):
        # Resolve beat and region spans together on this snapshot's Endpin timeline.
        spans, items = [], []
        for item in requests:
            if not isinstance(item, dict) or item.keys() - WINDOW["properties"].keys():
                raise ValueError("Expected a frame interval or a note or clip window.")
            visit = item.get("visit", 1)
            self._visit(visit)
            fields = item.keys() - {"visit"}
            if fields == {"start", "stop"}:
                if type(item["start"]) is not int or type(item["stop"]) is not int:
                    raise ValueError("Supply absolute integer start and stop frames.")
                spans.append([item["start"], item["stop"]])
                items.append((visit, None, False))
                continue
            kind = "note" if "note" in item else "clip"
            if fields - {"before"} != {kind, "after"}:
                raise ValueError("Use start and stop, or one clip or note ID with before and after.")
            key, before, after = item[kind], item.get("before", 0), item["after"]
            if (not isinstance(key, str) or not key or type(before) is not int or before < 0
                    or type(after) is not int or after < 1):
                raise ValueError("Supply an ID and integer frame counts with before >= 0 and after > 0.")
            event = view["score"].get(kind + "s", {}).get(key)
            if event is not None:
                spans.append(event["span"])
            items.append((visit, (kind, key, before, after), event is None))

        resolved = iter(ep.route(view["project"], spans) if spans else [])
        windows = []
        for visit, follow, missing in items:
            if missing:
                windows.append(Window(visit, None, follow))
                continue
            start, stop = next(resolved)
            if follow:
                _, _, before, after = follow
                start, stop = start - before, start + after
            left, right = self._visit(visit)
            if not left <= start < stop <= right:
                raise ValueError(f"Keep each window inside its approved visit [{left}, {right}).")
            windows.append(Window(visit, (start, stop), follow))
        return windows

    def _render(self, project, bounds, batch):
        if sum(stop - start for start, stop in bounds) > MAX_SECONDS * project["rate"]:
            raise ValueError(f"Request at most {MAX_SECONDS} seconds in total, including repeats.")
        with tempfile.TemporaryDirectory() as tmp:
            options = dict(root=self.workspace.path.parent, store=Path(tmp) / "store")
            if batch:
                clips = ep.preview(project, windows=bounds, **options)
            else:
                (start, stop), = bounds
                clips = [ep.preview(project, start=start, stop=stop, **options)]
            audio = []
            for i, (clip, frames) in enumerate(zip(clips, bounds, strict=True)):
                if (clip.manifest["start"], clip.manifest["stop"]) != frames:
                    raise ValueError("Unexpected preview interval.")
                wav = Path(tmp) / f"{i}.wav"
                clip.export(wav, pcm16=True)
                audio.append(wav.read_bytes())
            return audio

    def listen(self, args):
        if not isinstance(args, dict) or args.keys() - TOOL["inputSchema"]["properties"].keys():
            raise ValueError("Use visit, start and stop or windows, with an optional expected_token.")
        batch = "windows" in args
        if batch:
            if (args.keys() & INTERVAL.keys() or not isinstance(args["windows"], list)
                    or not 1 <= len(args["windows"]) <= MAX_WINDOWS):
                raise ValueError(f"Supply 1 to {MAX_WINDOWS} windows with visit, start and stop inside each item.")
        else:
            start, stop, right = self._bounds(args)
        if not self.scope_file.is_file():
            raise ValueError("Listening has ended.")
        original = self.scope["token"]
        expected = args.get("expected_token")
        if "expected_token" in args and not isinstance(expected, str):
            raise ValueError("Supply a workspace token.")
        view = self.workspace.snapshot(expected=expected, verify=True)
        project, token = view["project"], view["token"]
        if not self.count and (token != original or
                               ep.inspect_project(project)["project_sha256"] != self.scope["digest"]):
            raise ValueError("The song changed before the first listen. Review a fresh request.")
        if project["rate"] != self.scope["rate"]:
            raise ValueError("The project rate changed. Review a fresh request.")
        if batch:
            windows = self._windows(args["windows"], view)
        else:
            bounds, = ep.route(project, [[start, stop]])
            windows = [Window(args.get("visit", 1), tuple(bounds))]
        bounds = [w.frames for w in windows if w.frames]
        audio = iter(self._render(project, bounds, batch) if bounds else [])
        # A concurrent edit, source replacement or cancellation invalidates the render.
        self.workspace.snapshot(expected=token, verify=True)
        if not self.scope_file.is_file():
            raise ValueError("Listening ended during rendering.")

        content, pairs = [], 0
        for window in windows:
            info = dict(token=token, rate=project["rate"], frames=window.frames, visit=window.visit)
            if window.follow:
                kind, key, before, after = window.follow
                info.update({kind: key}, before=before, after=after)
            if not batch:
                # Repeat a tiny tail rather than going past the reviewed interval.
                info["next_start"] = min(stop, right - (project["rate"] + 39) // 40) if stop < right else None
            cached = self.originals.get(window.key)
            if cached and token != original:
                info["original_frames"] = cached[0]
            if not window.frames:
                info.update(audio=[], missing=True)
                content.append(_text(json.dumps(info)))
                continue
            current = next(audio)
            if token == original:
                self.originals[window.key] = (window.frames, current)
                info["audio"] = ["original"]
            elif cached:
                info["audio"] = ["original", "current"]
                pairs += 1
            else:
                info["audio"] = ["current"]
            content.append(_text(json.dumps(info)))
            if cached and token != original:
                content.append(_audio(cached[1]))
            content.append(_audio(current))
        if not bounds:
            return {"content": content}, None
        # Cap both PCM bytes and the number of tiny original excerpts retained.
        size = sum(len(wav) for _, wav in self.originals.values())
        while size > 32 * 1024 * 1024 or len(self.originals) > 1024:
            _, wav = self.originals.pop(next(iter(self.originals)))
            size -= len(wav)
        self.count += 1
        return {"content": content}, dict(count=self.count, token=token, paired=bool(pairs),
                                         excerpts=len(bounds), pairs=pairs, missing=len(windows) - len(bounds))


def serve(folder, incoming, outgoing):
    listener = Listener(folder)
    ready = False
    for line in incoming:
        progress = None
        response = {"jsonrpc": "2.0", "id": None}
        try:
            request = json.loads(line)
            if not isinstance(request, dict) or request.get("jsonrpc") != "2.0":
                raise ValueError("Invalid request")
            if "id" not in request:
                continue  # JSON-RPC notifications never receive a response.
            response["id"] = request["id"]
            method, params = request.get("method"), request.get("params", {})
            if not isinstance(params, dict):
                raise ValueError("Invalid parameters")
            if method == "initialize":
                version = params.get("protocolVersion")
                if version not in ("2025-03-26", "2025-06-18", "2025-11-25"):
                    version = "2025-11-25"
                response["result"] = dict(protocolVersion=version, capabilities={"tools": {}},
                                          serverInfo={"name": "roomful", "version": "1.0"})
                ready = True
            elif method == "ping":
                response["result"] = {}
            elif not ready:
                raise ValueError("Initialize first")
            elif method == "tools/list":
                response["result"] = {"tools": [TOOL]}
            elif method == "tools/call" and params.get("name") == "listen":
                try:
                    response["result"], progress = listener.listen(params.get("arguments", {}))
                except Exception as exc:
                    response["result"] = {"isError": True, "content": [_text(str(exc))]}
            else:
                response["error"] = {"code": -32601, "message": "Unknown method or tool"}
        except json.JSONDecodeError:
            response["error"] = {"code": -32700, "message": "Parse error"}
        except ValueError as exc:
            response["error"] = {"code": -32600, "message": str(exc)}
        outgoing.write((json.dumps(response) + "\n").encode("utf-8"))
        outgoing.flush()
        if progress and listener.scope_file.is_file():
            try:
                temp = folder / "progress.tmp"
                temp.write_text(json.dumps(progress), encoding="utf-8")
                temp.replace(folder / "progress.json")
            except FileNotFoundError:
                return  # The parent ended the session during the write.


if __name__ == "__main__":
    serve(Path(sys.argv[1]), sys.stdin.buffer, sys.stdout.buffer)
