"""Python sandbox bindings and optional end-to-end tests of the pinned image."""
import os
import tempfile
import unittest
from operator import attrgetter
from pathlib import Path
from unittest.mock import patch

import numpy as np

import airlathe as ep
from airlathe import WorkerError
from airlathe import _native

IMAGE = "sha256:" + "3" * 64


def link_directory(path, target):
    if os.name == "nt":
        # Exercise a real junction without needing symlink privileges.
        import _winapi
        _winapi.CreateJunction(str(target), str(path))
    else:
        path.symlink_to(target, target_is_directory=True)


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
        return ep.sandbox(self.p, root=self.root, image=IMAGE, **opts)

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
        link_directory(link, actual)
        folder = actual / "score"
        folder.mkdir()
        (folder / "tone.py").write_bytes(self.voice.read_bytes())
        ep.save(self.p, folder / "project.json")
        redirected = link / "score"
        with self.assertRaisesRegex(ValueError, "real directories"):
            ep.inspect_project(redirected / "project.json")
        with self.assertRaisesRegex(ValueError, "real directories"):
            ep.sandbox(redirected / "project.json", image=IMAGE)
        with self.assertRaisesRegex(ValueError, "real directories"):
            ep.sandbox(self.p, root=redirected, image=IMAGE)

    def test_python_preview_owns_read_only_results_after_temporary_job(self):
        expected = np.arange(3, 11, dtype="f4")[None, :] / 16
        paths = []

        def fixture(req, receive):
            self.assertEqual(req["action"], "host_sandbox")
            self.assertEqual(req["image"], IMAGE)
            self.assertEqual(req["project"], str(self.root / "project.json"))
            self.assertEqual(req["targets"], ("mix", "src"))
            self.assertEqual((req["start"], req["stop"]), (3, 11))
            with tempfile.TemporaryDirectory() as tmp:
                paths.append(Path(tmp))
                for i, value in enumerate((expected * .25, expected)):
                    path = Path(tmp) / f"{i}.npy"
                    np.save(path, value)
                    receive(dict(name=req["targets"][i], path=path))
            manifest = dict(targets=req["targets"], execution="sandboxed", retain="targets")
            return dict(manifest=manifest, updates={})

        with patch.object(_native, "invoke", fixture):
            clip = ep.sandbox(self.root / "project.json", image=IMAGE, targets=("mix", "src"),
                              start=3, stop=11)
        self.assertFalse(paths[0].exists())
        np.testing.assert_array_equal(clip.audio(), expected * .25)
        np.testing.assert_array_equal(clip.audio("src"), expected)
        self.assertFalse(clip.audio().flags.writeable)
        self.assertEqual(clip.manifest["execution"], "sandboxed")

    def test_rejects_python_values_that_json_would_reinterpret(self):
        with patch.dict(self.p["nodes"], {1: self.p["nodes"]["src"]}):
            with self.assertRaisesRegex(ValueError, "string keys"):
                self.call()
        with self.assertRaises(ValueError):
            self.call(timeout=float("nan"))

    def test_local_engine_unavailable_never_starts_trusted_processors(self):
        self.voice.write_text("raise AssertionError('must never execute')")
        with patch.dict(os.environ, PATH=""):
            with self.assertRaisesRegex(WorkerError, "local Docker"):
                self.call()
        self.assertFalse((self.root/".airlathe").exists())

    def test_explicit_root_and_image_errors(self):
        with patch.dict(os.environ, PATH="", AIRLATHE_SANDBOX_IMAGE="invalid"):
            with self.assertRaisesRegex(ValueError, "image"):
                ep.sandbox(self.p, root=self.root)
            with self.assertRaisesRegex(ValueError, "root"):
                ep.sandbox(self.p, image=IMAGE)
            with self.assertRaisesRegex(ValueError, "timeout"):
                self.call(timeout=False)
            os.link(self.voice, self.root/"linked.py")
            with self.assertRaisesRegex(ValueError, "unlinked"):
                self.call()

    def test_rejects_directory_links_and_reparse_points(self):
        actual = self.root / "actual"
        actual.mkdir()
        (actual / "tone.py").write_bytes(self.voice.read_bytes())
        link_directory(self.root / "link", actual)
        self.p["nodes"]["src"]["source"] = "link/tone.py"
        with self.assertRaisesRegex(ValueError, "real directories"):
            self.call()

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
            clip = ep.sandbox(self.p, root=self.root, image=os.environ["AIRLATHE_SANDBOX_TEST_IMAGE"])
        np.testing.assert_array_equal(clip.audio(), np.full((1, 16), .0625, dtype="f4"))
