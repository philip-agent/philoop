"""File-only CLI discovery and user-approved, app-local npm installations."""

import os
import subprocess
import sys
import tempfile
import threading
from dataclasses import dataclass
from pathlib import Path
from uuid import uuid4


@dataclass(frozen=True)
class Provider:
    name: str
    package: str
    model: str
    model_name: str
    entries: tuple[str, ...]
    options: tuple[str, ...]
    subcommand: tuple[str, ...] = ()
    install_note: str | None = None

    @property
    def args(self):
        return (*self.subcommand, "--model", self.model, *self.options)


# Each preset needs both native music input and a CLI tool that can pass it
# to that model. Never rely on a CLI's default model or a song-supplied flag.
PROVIDERS = {
    "codex": Provider("Codex", "@openai/codex", "gpt-6.3-astra", "GPT-6.3 Astra",
                      ("bin/codex.js",), ("--sandbox", "workspace-write", "--skip-git-repo-check", "-"),
                      subcommand=("exec",)),
    "gemini": Provider("Gemini CLI", "@google/gemini-cli", "gemini-3.8-flash", "Gemini 3.8 Flash",
                       ("bundle/gemini.js", "dist/index.js"), ("--prompt", "Follow the Roomful JSON request."),
                       install_note="Google is replacing Gemini CLI with Antigravity. "
                                    "Check that your account still has Gemini CLI access before installing."),
}


def location():
    if os.name == "nt":
        base = Path(os.environ.get("LOCALAPPDATA", Path.home() / "AppData/Local"))
    elif sys.platform == "darwin":
        base = Path.home() / "Library/Application Support"
    else:
        base = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share"))
    return base / "Roomful" / "Harnesses"


def search_paths():
    home = Path.home()
    paths = [home / ".local/bin", home / ".bun/bin"]
    if os.name == "nt":
        local = Path(os.environ.get("LOCALAPPDATA", home / "AppData/Local"))
        paths += [local / "Programs/OpenAI/Codex/bin", local / "Microsoft/WinGet/Links",
                  Path(os.environ.get("ProgramFiles", "C:/Program Files")) / "nodejs",
                  local / "Programs/nodejs", Path(os.environ.get("APPDATA", home / "AppData/Roaming")) / "npm"]
    else:
        paths += [Path("/opt/homebrew/bin"), Path("/usr/local/bin"), Path("/usr/bin")]
    paths += [Path(p.strip('"')) for p in os.get_exec_path() if p]
    return list(dict.fromkeys(p for p in paths if p.is_absolute() and not str(p).startswith("\\\\")))


def file(path, *, binary=False):
    try:
        if not path.is_file():
            return None
        path = path.resolve(strict=True)
        if binary and (not os.access(path, os.X_OK) or
                       (os.name == "nt" and path.suffix.lower() != ".exe")):
            return None
        return path
    except (OSError, RuntimeError):
        return None


def signature(path):
    info = path.stat()
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns


class Discovery:
    def __init__(self, root, paths, song_root=None):
        self.root = root
        self.song_root = song_root
        self.cwd = Path.cwd().resolve()
        # Do not pick up a tool dropped into the open song or launch directory.
        self.paths = [p for p in paths if p.is_absolute() and p not in (self.cwd, song_root)]
        self.node = self.native("node")
        self.modules = []
        for directory in self.paths:
            if directory.name == "bin":
                self.modules.append(directory.parent / "lib/node_modules")
            if os.name == "nt" or (directory / "node_modules").is_dir():
                self.modules.append(directory / "node_modules")
        self.npm = self.npm_script() if self.node else None

    def safe_file(self, path, *, binary=False):
        found = file(path, binary=binary)
        if (found and found.parent != self.cwd and
                not (self.song_root and found.is_relative_to(self.song_root))):
            return found
        return None

    def native(self, key):
        name = key + (".exe" if os.name == "nt" else "")
        for directory in self.paths:
            program = self.safe_file(directory / name, binary=True)
            if program:
                return program
        return None

    def npm_script(self):
        node = self.node.parent
        for modules in [node / "node_modules", node.parent / "lib/node_modules", *self.modules]:
            npm = self.safe_file(modules / "npm/bin/npm-cli.js")
            if npm:
                return npm
        for directory in self.paths:
            npm = self.safe_file(directory / "npm")
            if npm and npm.name == "npm-cli.js":
                return npm
        return None

    def package_entry(self, directory, key):
        provider = PROVIDERS[key]
        for rel in provider.entries:
            script = rel.endswith(".js")
            if script and not self.node:
                continue
            entry = self.safe_file(directory / provider.package / rel, binary=not script)
            if entry:
                return entry
        return None

    def entry(self, key):
        managed = self.package_entry(self.root / key / "node_modules", key)
        if managed:
            return managed
        native = self.native(key)
        if native:
            return native
        for directory in self.modules:
            entry = self.package_entry(directory, key)
            if entry:
                return entry
        return None

    def command(self, key, selected, model):
        if not isinstance(key, str) or key not in PROVIDERS or model != PROVIDERS[key].model:
            raise ValueError("Choose a supported harness and audio model in the Agent pane.")
        entry = self.entry(key)
        if not entry or str(entry) != selected:
            raise ValueError("This harness changed. Refresh the list and select it again.")
        args = list(PROVIDERS[key].args)
        if entry.suffix in (".js", ".mjs", ".cjs"):
            if not self.node:
                raise ValueError("Install Node.js to use this harness.")
            return self.node, [str(entry), *args], entry
        return entry, args, None


class Catalog:
    """Keep the installer separate from the song and the agent process."""

    def __init__(self):
        self.approval = None
        self.process = None
        self.lock = threading.Lock()
        self.closing = False

    def discover(self, song_root):
        return Discovery(location(), search_paths(), song_root)

    def scan(self, song_root):
        self.approval = None
        tools = self.discover(song_root)
        rows = []
        for key, provider in PROVIDERS.items():
            entry = tools.entry(key)
            rows.append(dict(id=key, name=provider.name, package=provider.package,
                             model=provider.model, model_name=provider.model_name,
                             install_note=provider.install_note,
                             entry=str(entry) if entry else None,
                             managed=bool(entry and entry.is_relative_to(tools.root)),
                             occupied=(tools.root / key).exists()))
        ticket = uuid4().hex
        if tools.npm:
            missing = {row["id"] for row in rows if not row["entry"] and not row["occupied"]}
            self.approval = (ticket, missing, tools.root, tools.node, signature(tools.node),
                             tools.npm, signature(tools.npm))
        return dict(items=rows, ticket=ticket, root=str(tools.root),
                    node=str(tools.node) if tools.node else None,
                    npm=str(tools.npm) if tools.npm else None)

    def approve(self, key, ticket, song_root):
        plan, self.approval = self.approval, None
        if not plan or ticket != plan[0] or not isinstance(key, str) or key not in plan[1]:
            raise ValueError("Refresh the list and review a missing harness first.")
        _, _, root, node, node_info, npm, npm_info = plan
        tools = self.discover(song_root)
        if (tools.root != root or tools.node != node or tools.npm != npm or
                node_info != signature(node) or npm_info != signature(npm) or tools.entry(key)):
            raise ValueError("The available tools changed. Refresh the list and review again.")
        dest = root / key
        if (not root.is_absolute() or root.is_symlink() or dest.exists() or dest.is_symlink()
                or (song_root and root.resolve().is_relative_to(song_root))):
            raise ValueError("Choose a clean Roomful install location outside the song folder.")
        return tools

    def install(self, tools, key):
        """Run only the fixed npm operation, in a fresh directory outside any song."""
        provider = PROVIDERS[key]
        dest = tools.root / key
        tools.root.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=tools.root, prefix=".setup-") as stage:
            work = Path(stage)
            prefix = work / "package"
            prefix.mkdir()
            argv = [str(tools.node), str(tools.npm), "install", "--prefix", str(prefix),
                    "--no-global", "--no-save", "--no-package-lock", "--no-audit", "--no-fund",
                    "--include=optional", "--registry=https://registry.npmjs.org/",
                    provider.package + "@latest"]
            with self.lock:
                if self.closing:
                    raise ValueError("Roomful is closing.")
                self.process = process = subprocess.Popen(
                    argv, cwd=work, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                    env=dict(os.environ, PATH=str(tools.node.parent) + os.pathsep + os.environ.get("PATH", "")),
                    stderr=subprocess.STDOUT, shell=False,
                    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            try:
                output, _ = process.communicate(timeout=300)
            except subprocess.TimeoutExpired as error:
                process.kill()
                process.wait()
                raise ValueError("Installation timed out. Check your connection and retry.") from error
            finally:
                with self.lock:
                    self.process = None
            if process.returncode:
                detail = output.decode("utf-8", "replace")[-1200:].strip()
                raise ValueError(f"npm exited with code {process.returncode}.\n{detail}")
            entry = tools.package_entry(prefix / "node_modules", key)
            if not entry or not entry.is_relative_to(prefix.resolve()):
                raise ValueError("npm finished but the harness entry point is missing. Check your Node.js version.")
            if dest.exists() or dest.is_symlink():
                raise ValueError("The install folder is already in use. Refresh the list.")
            prefix.rename(dest)
        return provider.name

    def close(self):
        with self.lock:
            self.closing = True
            if self.process and self.process.poll() is None:
                self.process.kill()
