"""Synthetic packet and isolation tests. Only the explicit image test uses Docker."""
import importlib
import io
import json
import os
import stat
import struct
import sys
import tempfile
import unittest
from contextlib import nullcontext
from operator import attrgetter
from pathlib import Path
from unittest.mock import Mock, patch

import numpy as np

import airlathe as ep
from airlathe import WorkerError
from airlathe import _sandbox_worker

sb = importlib.import_module("airlathe.sandbox")
IMAGE = "sha256:" + "3" * 64


class SandboxTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.voice = self.root / "tone.py"
        self.voice.write_text(
            "import numpy as np\n"
            "def process(c):\n"
            "    print('processor log')\n"
            "    return np.arange(c.frames) / 16\n", encoding="utf8")
        self.p = dict(version=1, rate=48000, frames=16, output="mix", metadata={"private": "text"},
                      nodes=dict(src={"op": "python", "source": "tone.py"},
                                 mix={"op": "mix", "inputs": {"main": "src"},
                                      "params": {"main": .25}},
                                 unused={"op": "python", "source": "absent.py"}))

    def call(self, **opts):
        return sb.sandbox(self.p, root=self.root, image=IMAGE, **opts)

    def test_discovery_lists_callable_paths(self):
        api = ep.describe()["api"]
        self.assertIn("airlathe.sandbox", api)
        for name in api:
            with self.subTest(name=name):
                self.assertTrue(name.startswith("airlathe."))
                self.assertTrue(callable(attrgetter(name.removeprefix("airlathe."))(ep)))

    def test_redirected_ancestor_rejected_for_project_and_explicit_root(self):
        actual = self.root / "outside"
        actual.mkdir()
        link = self.root / "redirect"
        attributes = nullcontext()
        try:
            link.symlink_to(actual, target_is_directory=True)
        except OSError:
            # Simulate the reparse flag where Windows disallows creating links.
            link = actual
            lstat = Path.lstat

            def junction(path):
                info = lstat(path)
                if path == link:
                    return Mock(st_mode=info.st_mode,
                                st_file_attributes=stat.FILE_ATTRIBUTE_REPARSE_POINT)
                return info

            attributes = patch.object(Path, "lstat", junction)
        folder = actual / "score"
        folder.mkdir()
        (folder / "tone.py").write_bytes(self.voice.read_bytes())
        ep.save(self.p, folder / "project.json")
        redirected = link / "score"
        with attributes, patch.object(sb, "_run") as launch:
            with self.assertRaisesRegex(ValueError, "real directories"):
                ep.inspect_project(redirected / "project.json")
            with self.assertRaisesRegex(ValueError, "real directories"):
                ep.sandbox(redirected / "project.json", image=IMAGE)
            with self.assertRaisesRegex(ValueError, "real directories"):
                ep.sandbox(self.p, root=redirected, image=IMAGE)
            launch.assert_not_called()

    def test_packet_and_response_with_trusted_fixture(self):
        # Exercise the actual worker body on our own source in a private directory.
        # This bypasses preflight solely for the test and never evaluates downloaded code.
        def fixture(packet, output, image, memory_mb, timeout, limit):
            self.assertEqual(image, IMAGE)
            with tempfile.TemporaryDirectory() as tmp, patch("sys.stderr", io.StringIO()):
                _sandbox_worker._process(packet, output, Path(tmp))
                self.assertFalse((Path(tmp)/"source"/"absent.py").exists())
                self.assertFalse((Path(tmp)/"source"/"sibling").exists())
            self.assertLessEqual(output.tell(), limit)
            output.seek(0)

        self.p["attachments"] = {"private": "sibling", "missing": "absent.bin"}
        request, _ = sb._request(self.p, self.root, None, None, None)
        self.assertNotIn("attachments", request["project"])
        self.assertEqual(request["files"], ["tone.py"])
        (self.root/"sibling").write_text("unrelated")
        path = self.root/"project.json"
        path.write_text(json.dumps(self.p))
        with patch.object(sb, "_run", fixture):
            clip = sb.sandbox(path, image=IMAGE, targets=["mix", "src"], start=3, stop=11)
        x = np.arange(3, 11, dtype="f4")[None, :] / 16
        np.testing.assert_array_equal(clip.audio(), x*.25)
        np.testing.assert_array_equal(clip.audio("src"), x)
        self.assertFalse(clip.audio().flags.writeable)
        self.assertEqual(clip.manifest["execution"], "sandboxed")
        self.assertEqual(clip.manifest["stats"]["mix"]["frames"], 8)
        self.assertEqual(list(clip.manifest["files"]), ["tone.py"])
        self.assertNotIn("private", json.dumps(clip.manifest))
        self.assertFalse((self.root/".airlathe").exists())

    def test_rejects_image_tags_ambiguous_inputs_and_invalid_limits(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(sb, "_run") as run:
            for image in (None, ".:latest", IMAGE.upper(), IMAGE+"\n", "--privileged"):
                with self.subTest(image=image), self.assertRaisesRegex(ValueError, "image"):
                    sb.sandbox(self.p, root=self.root, image=image)
            with self.assertRaisesRegex(ValueError, "root"):
                sb.sandbox(self.p, image=IMAGE)
            for options in (dict(start=0), dict(stop=1), dict(start=2, stop=1), dict(memory_mb=1),
                            dict(timeout=float("nan")), dict(timeout=False), dict(targets=["src", "src"])):
                with self.subTest(options=options), self.assertRaises(ValueError):
                    self.call(**options)
            run.assert_not_called()

    def test_invalid_files_and_plugins_fail_before_launch(self):
        with patch.object(sb, "_run") as run:
            for path in ("../voice.py", "C:/not-a-project-file", "NUL", "a/.. /b", "tone.py.",
                         "tone.py:stream", "./tone.py", "tone.py\0", "CONOUT$.py", "conin$",
                         "project.json/voice.py"):
                with self.subTest(path=path), patch.dict(self.p["nodes"]["src"], source=path):
                    with self.assertRaises(ValueError):
                        self.call()
            node = dict(op="plugin", path=str(self.root/"unloaded.clap"), inputs={"audio": "src"})
            with patch.dict(self.p["nodes"], unused=node), self.assertRaisesRegex(ValueError, "plugin"):
                self.call()
            os.link(self.voice, self.root/"linked.py")
            with self.assertRaisesRegex(ValueError, "unlinked"):
                self.call()
            run.assert_not_called()

    def test_rejects_directory_links_and_reparse_points(self):
        info = self.voice.stat()
        with patch.object(Path, "lstat") as fake:
            fake.return_value.st_file_attributes = stat.FILE_ATTRIBUTE_REPARSE_POINT
            fake.return_value.st_nlink = 1
            fake.return_value.st_mode = info.st_mode
            with self.assertRaisesRegex(ValueError, "real directories"):
                sb._check(self.voice)
        try:
            (self.root/"link").symlink_to(self.root, target_is_directory=True)
        except OSError:
            return  # Windows may disallow creation of links.
        self.p["nodes"]["src"]["source"] = "link/tone.py"
        with self.assertRaisesRegex(ValueError, "real directories"):
            self.call()

    def test_untrusted_responses_rejected_before_use(self):
        header = b"EPS1" + struct.pack("<H", 1)
        for data in (b"bad!", b"EPS1", header, header + b"\0"*65, b"EPS1\x00\x00",
                     b"EPS1\x01\x01", header + struct.pack("<f", np.nan)*16):
            def fake(_packet, out, *_args):
                out.write(data)
                out.seek(0)
            with self.subTest(data=data), patch.object(sb, "_run", fake), self.assertRaises(WorkerError):
                self.call()

    def test_requires_local_engine_without_privileged_mounts_or_user_config(self):
        with patch.object(sb, "_docker", return_value="docker"):
            cmd, cleanup = sb._command("/config", IMAGE, "airlathe-test", 1024, 4)
        for arg in ("--network=none", "--pull=never", "--read-only", "--cap-drop=ALL",
                    "--user=65534:65534", "--pids-limit=64", "--memory=1024m",
                    "--memory-swap=1024m", "--security-opt=no-new-privileges=true",
                    "--security-opt=seccomp=builtin", "--log-driver=none", "--config",
                    "--cgroupns=private", IMAGE):
            self.assertIn(arg, cmd)
        self.assertFalse(any(x.startswith(("--mount", "--volume", "-v", "--privileged",
                                           "--device", "--env")) for x in cmd))
        self.assertIn(cmd[cmd.index("--host")+1],
                      ("unix:///var/run/docker.sock", "npipe:////./pipe/docker_engine"))
        self.assertEqual(cleanup[-3:], ["rm", "--force", "airlathe-test"])
        with patch.object(sb, "_docker", side_effect=WorkerError("unavailable")):
            self.voice.write_text("raise AssertionError('must never execute')")
            with self.assertRaisesRegex(WorkerError, "unavailable"):
                self.call()

    def test_both_cgroup_layouts_fail_closed_on_missing_or_unbounded_controls(self):
        for version in (1, 2):
            cgroup = self.root / f"v{version}"
            cgroup.mkdir()
            if version == 1:
                (cgroup / "memory").mkdir()
                (cgroup / "pids").mkdir()
                (cgroup / "cpu").mkdir()
                cpu = cgroup / "cpu" / "cpu.cfs_quota_us"
                cpu.write_text("200000")
                (cgroup / "cpu" / "cpu.cfs_period_us").write_text("100000")
                swap = cgroup / "memory" / "memory.memsw.limit_in_bytes"
                swap.write_text(str(512 * 1024**2))
                memory = cgroup / "memory" / "memory.limit_in_bytes"
                pids = cgroup / "pids" / "pids.max"
            else:
                (cgroup / "cgroup.controllers").touch()
                cpu, swap = cgroup / "cpu.max", cgroup / "memory.swap.max"
                cpu.write_text("200000 100000")
                swap.write_text("0")
                memory, pids = cgroup / "memory.max", cgroup / "pids.max"
            memory.write_text(str(512 * 1024**2))
            with self.assertRaises(FileNotFoundError):
                _sandbox_worker._limits(cgroup, 512)
            pids.write_text("64\n")
            _sandbox_worker._limits(cgroup, 512)
            for path, invalid in [(swap, "max"), (cpu, "-1" if version == 1 else "300000 100000"),
                                  (memory, "max"), (memory, "9223372036854771712"),
                                  (memory, "0"), (pids, "65"), (pids, "max"), (pids, "-1")]:
                valid = path.read_text()
                with self.subTest(version=version, field=path.name, value=invalid):
                    path.write_text(invalid)
                    with self.assertRaises((ValueError, RuntimeError)):
                        _sandbox_worker._limits(cgroup, 512)
                    path.write_text(valid)

    def test_output_overflow_timeout_and_process_failure(self):
        for program, expected, timeout in [
            ("import sys; sys.stdout.buffer.write(bytes(262144))", "limit", 5),
            ("import time; time.sleep(5)", "timed out", .1),
            ("import sys; sys.exit(1)", "sandbox failed", 5)
        ]:
            cmds = ([sys.executable, "-I", "-c", program], [sys.executable, "-I", "-c", "pass"])
            with self.subTest(program=program), patch.object(sb, "_command", return_value=cmds):
                with self.assertRaisesRegex(WorkerError, expected):
                    self.call(timeout=timeout)

    @unittest.skipUnless(os.environ.get("AIRLATHE_SANDBOX_TEST_IMAGE"), "build sandbox image first")
    def test_real_sandbox_rust_patch_and_host_policy(self):
        graph = dict(nodes={"level": dict(op="control", value=.125)}, outputs=["level"])
        project = dict(version=1, rate=48000, frames=100, output="voice",
                       nodes={"voice": dict(op="patch", graph=graph)})
        clip = ep.run(project, policy="sandboxed", image=os.environ["AIRLATHE_SANDBOX_TEST_IMAGE"],
                      start=97, stop=100)
        np.testing.assert_array_equal(clip.audio(), np.full((1, 3), .125, dtype="f4"))
        self.assertEqual(clip.manifest["execution"], "sandboxed")

    @unittest.skipUnless(os.environ.get("AIRLATHE_SANDBOX_TEST_IMAGE"), "build sandbox image first")
    def test_container_boundary_and_worker(self):
        self.voice.write_text(
            "import os, pathlib\n"
            "from endpin.network import Node, run\n"
            "def process(c):\n"
            "    assert os.getuid() == 65534\n"
            "    assert os.listdir('/sys/class/net') == ['lo']\n"
            "    assert os.getenv('AIRLATHE_SECRET_TEST') is None\n"
            "    assert not pathlib.Path('/var/run/docker.sock').exists()\n"
            "    assert not (c.files['helper'].parent/'sibling').exists()\n"
            "    return [0.25] * c.frames\n", encoding="utf8")
        (self.root/"sibling").write_text("private")
        (self.root/"helper").touch()
        self.p["nodes"]["src"]["files"] = dict(helper="helper")
        with patch.dict(os.environ, AIRLATHE_SECRET_TEST="fake"):
            clip = sb.sandbox(self.p, root=self.root, image=os.environ["AIRLATHE_SANDBOX_TEST_IMAGE"])
        np.testing.assert_array_equal(clip.audio(), np.full((1, 16), .0625, dtype="f4"))
