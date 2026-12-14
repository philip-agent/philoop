"""No installed CLI, npm process, external account or device is used here."""

import json
import os
import subprocess
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import MagicMock, patch

from roomful.bridge import Bridge
from roomful.providers import Catalog, PROVIDERS


CODEX_MODEL = "gpt-6.3-astra"
CODEX_ARGS = ["exec", "--model", CODEX_MODEL, "--sandbox", "workspace-write", "--skip-git-repo-check", "-"]


def write(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"test file only")
    path.chmod(0o700)
    return path


def program(directory, name):
    return write(directory / (name + (".exe" if os.name == "nt" else "")))


class ProviderTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.bin = self.base / "Tools with spaces" / "bin"
        self.root = self.base / "Roomful" / "Harnesses"
        self.song = self.base / "song"
        self.song.mkdir()
        self.node = program(self.bin, "node")
        self.npm = write(self.bin / "node_modules/npm/bin/npm-cli.js")
        self.paths = [self.bin, self.song]
        self.enterContext(patch("roomful.providers.location", return_value=self.root))
        self.enterContext(patch("roomful.providers.search_paths", return_value=self.paths))
        self.launch = self.enterContext(patch("subprocess.Popen"))
        self.catalog = Catalog()

    def rows(self):
        return {p["id"]: p for p in self.catalog.scan(self.song)["items"]}

    def bridge(self):
        messages = []
        bridge = Bridge(lambda **event: messages.append(event))
        self.addCleanup(bridge.close)
        bridge.handle(dict(op="new", path=self.song / "track.sqlite", bpm=117, seconds=3))
        bridge.handle(dict(op="discover_harnesses"))
        return bridge, messages

    def test_discovery_reads_known_files_without_executing_them(self):
        program(self.song, "codex")
        program(self.song / "subdir", "gemini")
        self.paths.append(self.song / "subdir")
        write(self.bin / "codex.cmd")
        write(self.bin / "gemini.ps1")
        self.assertFalse(any(p["entry"] for p in self.rows().values()))
        self.assertFalse(self.root.exists())
        paths = {
            "codex": program(self.bin, "codex"),
            "gemini": write(self.bin / "node_modules/@google/gemini-cli/bundle/gemini.js"),
        }
        found = self.rows()
        for key, path in paths.items():
            self.assertEqual(found[key]["entry"], str(path))
        self.assertFalse(self.root.exists())
        self.launch.assert_not_called()

    def test_native_codex_available_without_npm(self):
        self.npm.unlink()
        entry = program(self.bin, "codex")
        scan = self.catalog.scan(self.song)
        self.assertIsNone(scan["npm"])
        self.assertEqual(self.catalog.discover(self.song).command("codex", str(entry), CODEX_MODEL),
                         (entry, CODEX_ARGS, None))
        with self.assertRaises(ValueError):
            self.catalog.approve("gemini", scan["ticket"], self.song)
        self.launch.assert_not_called()

    def test_discovery_install_and_review_only_admit_supported_audio_pairs(self):
        bridge, messages = self.bridge()
        token = bridge.song.ws.current_token()
        unsupported = {key: program(self.bin, key) for key in ("claude", "opencode", "copilot")}
        unsupported["custom"] = program(self.bin, "custom")
        entry = program(self.bin, "codex")
        bridge.handle(dict(op="discover_harnesses"))
        catalog = messages[-1]["catalog"]
        self.assertEqual({row["id"]: row["model"] for row in catalog["items"]},
                         {"codex": CODEX_MODEL, "gemini": "gemini-3.8-flash"})
        for key, path in unsupported.items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                bridge.handle(dict(op="review", token=token, text="test", entry=str(path),
                                   provider=key, model=CODEX_MODEL))
            with self.assertRaises(ValueError):
                self.catalog.approve(key, self.catalog.scan(self.song)["ticket"], self.song)
        for bad in [dict(program=str(unsupported["custom"]), args=[]),
                    dict(provider="codex", entry=str(entry)),
                    dict(provider="codex", entry=str(entry), model="gpt-6.2-astra"),
                    dict(provider="codex", entry=str(entry), model="gemini-3.8-flash")]:
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "audio model"):
                bridge.handle(dict(op="review", token=token, text="test", **bad))
        self.assertIsNone(bridge.harness.pending)
        self.launch.assert_not_called()

    def test_codex_reviews_and_launches_with_write_access_in_the_song_folder(self):
        bridge, messages = self.bridge()
        token = bridge.song.ws.current_token()
        self.launch.return_value.communicate.return_value = (b"done", None)
        self.launch.return_value.returncode = 0
        for managed in (False, True):
            with self.subTest(managed=managed):
                if managed:
                    entry = write(self.root / "codex/node_modules/@openai/codex/bin/codex.js")
                    prefix = [str(self.node), str(entry)]
                else:
                    entry = program(self.bin, "codex")
                    prefix = [str(entry)]
                self.launch.reset_mock()
                bridge.handle(dict(op="review", provider="codex", model=CODEX_MODEL, entry=str(entry), token=token,
                                   text="Change this passage", frames=[1200, 2400]))
                review = messages[-1]["review"]
                self.launch.assert_not_called()
                self.assertEqual(review["argv"], [*prefix, *CODEX_ARGS])
                self.assertEqual(review["cwd"], str(self.song))
                self.assertEqual(json.loads(review["stdin"])["frames"], [1200, 2400])

                bridge.handle(dict(op="run_harness", id=review["id"], token=token))
                bridge.harness.worker.join(2)
                self.launch.assert_called_once()
                self.assertEqual(self.launch.call_args.args, (review["argv"],))
                self.assertEqual(self.launch.call_args.kwargs["cwd"], review["cwd"])
                self.assertFalse(self.launch.call_args.kwargs["shell"])
                self.launch.return_value.communicate.assert_called_once_with(review["stdin"].encode())

    def test_install_requires_a_fresh_known_choice_and_unchanged_installer(self):
        program(self.bin, "gemini")
        for key in ("other", "gemini", "claude", "../../app", "codex --global"):
            ticket = self.catalog.scan(self.song)["ticket"]
            with self.assertRaises(ValueError):
                self.catalog.approve(key, ticket, self.song)
        stale = self.catalog.scan(self.song)["ticket"]
        self.catalog.scan(self.song)
        with self.assertRaises(ValueError):
            self.catalog.approve("codex", stale, self.song)
        ticket = self.catalog.scan(self.song)["ticket"]
        self.npm.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.catalog.approve("codex", ticket, self.song)
        ticket = self.catalog.scan(self.song)["ticket"]
        self.catalog.approve("codex", ticket, self.song)
        with self.assertRaises(ValueError):
            self.catalog.approve("codex", ticket, self.song)
        self.launch.assert_not_called()

    def test_installer_exits_without_launching_harness_and_rescans(self):
        bridge, messages = self.bridge()
        token = bridge.song.ws.current_token()
        request = dict(op="install_harness", provider="gemini", ticket=messages[-1]["catalog"]["ticket"],
                       package="untrusted-package", path=self.song, args=["--global"], text="private request")
        started, finish = threading.Event(), threading.Event()

        def install(args, **kwargs):
            self.assertEqual(args[:3], [str(self.node), str(self.npm), "install"])
            self.assertEqual(args[-1], "@google/gemini-cli@latest")
            self.assertNotIn("--global", args)
            self.assertNotIn("untrusted-package", args)
            self.assertNotIn("private request", args)
            self.assertNotIn(str(self.song), str(args))
            self.assertFalse(kwargs["shell"])
            self.assertEqual(kwargs["stdin"], subprocess.DEVNULL)
            self.assertTrue(kwargs["cwd"].is_relative_to(self.root))
            prefix = Path(args[args.index("--prefix") + 1])
            write(prefix / "node_modules/@google/gemini-cli/bundle/gemini.js")
            started.set()
            finish.wait(3)
            proc = MagicMock(returncode=0)
            proc.communicate.return_value = (b"OK", None)
            return proc

        self.launch.side_effect = install
        bridge.handle(request)
        self.assertTrue(started.wait(2))
        try:
            with self.assertRaises(ValueError):
                bridge.handle(request)
            self.assertFalse((self.root / "gemini").exists())
        finally:
            finish.set()
        bridge.install_job.result(timeout=4)
        bridge.poll()
        self.assertTrue(messages[-2]["setup_finished"])
        self.assertFalse(messages[-2]["setup_failed"])
        row = next(r for r in messages[-1]["catalog"]["items"] if r["id"] == "gemini")
        self.assertTrue(row["managed"])
        self.assertTrue(Path(row["entry"]).is_file())
        self.assertEqual(bridge.song.ws.current_token(), token)
        self.launch.assert_called_once()
        self.assertFalse(bridge.harness.active())

    def test_failure_does_not_publish_partial_install_or_overwrite_existing_files(self):
        bridge, messages = self.bridge()
        proc = self.launch.return_value
        proc.communicate.return_value = (b"offline", None)
        proc.returncode = 1
        bridge.handle(dict(op="install_harness", provider="codex", ticket=messages[-1]["catalog"]["ticket"]))
        with self.assertRaisesRegex(ValueError, "offline"):
            bridge.install_job.result(timeout=2)
        bridge.poll()
        self.assertTrue(messages[-2]["setup_failed"])
        self.assertFalse((self.root / "codex").exists())
        saved = write(self.root / "codex/preserved.txt")
        with self.assertRaises(ValueError):
            bridge.handle(dict(op="install_harness", provider="codex", ticket=messages[-1]["catalog"]["ticket"]))
        self.assertEqual(saved.read_bytes(), b"test file only")
        self.launch.assert_called_once()

    def test_each_preset_reviews_stdin_and_ignores_arbitrary_custom_arguments(self):
        bridge, messages = self.bridge()
        for key, spec in PROVIDERS.items():
            entry = write(self.root / key / "node_modules" / spec.package / spec.entries[0])
            request = dict(op="review", provider=key, entry=str(entry), token=bridge.song.ws.current_token(),
                           model=spec.model, text="change this", program="ignored", args=["--model", "other"])
            bridge.handle(request)
            review = messages[-1]["review"]
            expected = [str(self.node), str(entry)] if entry.suffix == ".js" else [str(entry)]
            self.assertEqual(review["argv"], [*expected, *spec.args])
            self.assertEqual(review["model"], spec.model_name)
            self.assertEqual(review["argv"].count("--model"), 1)
            self.assertEqual(review["argv"][review["argv"].index("--model") + 1], spec.model)
            self.assertNotIn("other", review["argv"])
            self.assertNotIn(spec.model, review["stdin"])
            self.assertEqual(json.loads(review["stdin"])["request"], "change this")
            entry.write_bytes(b"changed since review")
            with self.assertRaises(ValueError):
                bridge.handle(dict(op="run_harness", id=review["id"], token=request["token"]))
            with self.assertRaises(ValueError):
                bridge.handle(dict(request, entry="different"))
        self.launch.assert_not_called()
