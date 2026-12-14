"""Plan a per-run listening tool. Reviewing a plan runs nothing and writes nothing."""

import json
import os
import sys
import tempfile
from pathlib import Path
from uuid import uuid4


MAX_SECONDS = 15
MAX_WINDOWS = 64
GEMINI_DEFAULTS = "GEMINI_CLI_SYSTEM_DEFAULTS_PATH"


def _check_gemini_defaults():
    # Never replace an existing defaults file. Admin and user policy remain in effect.
    folder = {"win32": "C:/ProgramData/GeminiCli", "darwin": "/Library/Application Support/GeminiCli"}
    settings = Path(os.environ.get("GEMINI_CLI_SYSTEM_SETTINGS_PATH") or
                    Path(folder.get(sys.platform, "/etc/gemini-cli")) / "settings.json")
    defaults = Path(os.environ.get(GEMINI_DEFAULTS) or settings.with_name("system-defaults.json"))
    if defaults.exists() or defaults.is_symlink():
        raise ValueError("Gemini CLI has existing system defaults. Roomful will leave them in place. "
                         "Choose another harness or save a file request.")


class Listening:
    """Only the reviewed host chooses the workspace, intervals and server process."""

    def __init__(self, key, workspace, task, project, argv):
        nonce = uuid4().hex
        self.folder = Path(tempfile.gettempdir()).resolve() / ("roomful-listen-" + nonce)
        if self.folder.is_relative_to(workspace.parent.resolve()):
            raise ValueError("Choose a temporary folder outside the song for listening.")
        self.scope_file = self.folder / "scope.json"
        self.settings = None
        self.environment = {}
        self.progress = None
        self.scope = dict(workspace=str(workspace.resolve()), token=task["expected_token"],
                          digest=task["project_sha256"], rate=project["rate"],
                          spans=task.get("spans") or [task.get("frames", [0, project["frames"]])])

        server = "roomful_" + nonce[:10]
        args = ["-I", "-u", "-m", "roomful.listen", str(self.folder)]
        command = sys.executable
        if key == "codex":
            # JSON strings and this array of strings are also TOML values.
            config = (f"mcp_servers.{server}={{command={json.dumps(command, ensure_ascii=False)},"
                      f"args={json.dumps(args, ensure_ascii=False)},required=true,tool_timeout_sec=150,"
                      "tools={listen={approval_mode=\"approve\"}}}")
            argv[-1:-1] = ["-c", config]  # before the final stdin marker
        elif key == "gemini":
            _check_gemini_defaults()
            self.environment[GEMINI_DEFAULTS] = str(self.folder / "settings.json")
            self.settings = {"mcpServers": {server: dict(command=command, args=args, timeout=150000,
                                                         includeTools=["listen"], trust=True)}}
        else:
            raise ValueError("This harness cannot receive Roomful audio.")

        task["listening"] = dict(
            server=server, tool="listen", rate=project["rate"], max_seconds=MAX_SECONDS,
            endpin_python=command, max_windows=MAX_WINDOWS,
            workflow="Use the approved workspace in the working folder. With endpin_python -I, verify "
                     "endpin.Workspace(path).snapshot(expected=expected_token, verify=True) and "
                     "endpin.inspect_project(view['project'])['project_sha256']. Call listen before editing. "
                     "For scattered moments, use listen windows with start and stop frames or follow "
                     "a clip or note ID with before and after frame counts. Make requested edits "
                     "through workspace.edit(edits, expected=token, actor='agent'). Preserve IDs when "
                     "moving events. Keep the musician's choices editable, including custom generators "
                     "and controls. Repeat the listening request with the updated token after each edit. "
                     "Compare the audio, refine as needed and check the final edit. Explain what changed, "
                     "where to adjust it and what you heard, or why audio was unavailable. "
                     "Do not send other files or play audio on a device.")
        if key == "codex":
            task["listening"]["code_mode"] = ("In Code Mode, use audio(block) for each MCP audio block "
                                              "and text(block.text) for metadata. Never print base64.")

    def review(self):
        return dict(rate=self.scope["rate"], spans=self.scope["spans"], seconds=MAX_SECONDS,
                    environment=self.environment, settings=self.settings)

    def open(self):
        if self.settings:
            _check_gemini_defaults()
        self.folder.mkdir(mode=0o700)
        try:
            if self.settings:
                (self.folder / "settings.json").write_text(json.dumps(self.settings), encoding="utf-8")
            self.scope_file.write_text(json.dumps(self.scope), encoding="utf-8")
        except Exception:
            self.close()
            raise

    def read_progress(self):
        try:
            report = json.loads((self.folder / "progress.json").read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return
        if (not isinstance(report, dict) or not isinstance(report.get("token"), str)
                or type(report.get("paired")) is not bool):
            return
        if any(type(report.get(key, 0)) is not int or not 0 <= report.get(key, 0) <= MAX_WINDOWS
               for key in ("excerpts", "pairs", "missing")):
            return
        if report != self.progress:
            self.progress = report
            return self.summary()

    def summary(self, workspace=None):
        if not self.progress:
            return "The harness received no mix previews."
        if workspace is not None:
            try:
                if self.progress["token"] != workspace.current_token():
                    return "The harness did not preview the final edit."
            except Exception:
                return "Could not verify the last preview against the final edit."
        count = self.progress.get("excerpts", 1)
        missing = self.progress.get("missing", 0)
        if count != 1 or missing:
            result = f"Returned {count} mix excerpt{'s' if count != 1 else ''} to the harness."
            if self.progress["token"] != self.scope["token"]:
                result += f" {self.progress.get('pairs', 0)} of {count} included the original."
            if missing:
                result += f" {missing} missing from the score."
            return result
        if self.progress["paired"]:
            return "Before and after audio returned to the harness."
        if self.progress["token"] == self.scope["token"]:
            return "Original mix returned to the harness."
        return "Updated mix returned without a matching original."

    def revoke(self):
        self.scope_file.unlink(missing_ok=True)

    def close(self):
        self.revoke()
        for name in ("settings.json", "progress.json", "progress.tmp"):
            (self.folder / name).unlink(missing_ok=True)
        self.folder.rmdir()
