"""Worker and benchmark provenance across independent checkouts."""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from airlathe import _mix


ROOT = Path(__file__).resolve().parents[1]
BENCH = ROOT / "benchmarks" / "native-comparison"


class RuntimeSelectionTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.other = Path(tmp.name) / f"other{os.pathsep} checkout"
        package = self.other / "airlathe"
        shutil.copytree(ROOT / "airlathe", package, ignore=shutil.ignore_patterns("__pycache__"))
        # Give the other installation a distinct Python runtime hash.
        (package / "marker.py").write_text("# another checkout\n")

    def test_benchmark_and_worker_use_selected_package_despite_cwd(self):
        shutil.copy2(_mix.LIBRARY, self.other / "airlathe")
        code = """
import sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import graph
repo = Path(sys.argv[2])
expected = graph.select(repo)
import airlathe as ep
info = ep.describe()
for name, content in info["example_files"].items():
    (repo / name).write_text(content, encoding="utf8")
render = ep.render(info["example"], root=repo, store=repo / "store")
graph.check_worker(render, expected)
assert expected["mix"]["backend"] == "rust"
assert render.manifest["environment"]["core_sha256"] == expected["mix"]["sha256"]
assert ep._mix.LIBRARY.parent == repo / "airlathe"
for key, wrong in (("runtime", "stale"), ("mix", {"backend": "rust"})):
    try:
        graph.check_worker(render, {**expected, key: wrong})
    except RuntimeError:
        continue
    raise AssertionError(f"benchmark accepted wrong {key}")
try:
    graph.select(Path.cwd())
except RuntimeError:
    pass
else:
    raise AssertionError("already-imported checkout masked requested checkout")
"""
        subprocess.run([sys.executable, "-c", code, BENCH, self.other], check=True, cwd=ROOT,
                       env=dict(os.environ, AIRLATHE_MIX="auto", PYTHONPATH=str(ROOT)), timeout=20)

    def test_cli_schema_works_when_forced_rust_is_missing_but_render_fails(self):
        def cli(*args):
            env = dict(os.environ, AIRLATHE_MIX="rust")
            env.pop("PYTHONSAFEPATH", None)
            env.pop("PYTHONPATH", None)
            return subprocess.run([sys.executable, "-m", "airlathe", *args], cwd=self.other,
                                  env=env, capture_output=True, timeout=20)

        schema = cli("describe", "--section", "schema")
        self.assertEqual(schema.returncode, 0, schema.stderr)
        self.assertEqual(json.loads(schema.stdout),
                         json.loads((self.other / "airlathe/project.schema.json").read_bytes()))
        render = cli("render", ROOT / "examples/pulse/project.json", "--store", self.other / "store")
        self.assertEqual(render.returncode, 1)
        self.assertIn("AIRLATHE_MIX=rust requires", json.loads(render.stderr)["message"])

    def test_benchmark_tolerance_only_applies_to_matching_layouts(self):
        code = """
import sys
import numpy as np
from unittest import TestCase
sys.path.insert(0, sys.argv[1])
from graph import check_signal
ref = np.ones((1, 4), dtype="f4")
test = TestCase()
for changed in (np.vstack([ref, ref]), ref[:, :1], ref.astype("f8"), ref + .01, ref * np.nan):
    test.assertRaises(AssertionError, check_signal, "low", changed, ref)
test.assertLess(check_signal("low", ref + np.float32(1e-7), ref), 1e-6)
"""
        subprocess.run([sys.executable, "-c", code, BENCH], check=True, timeout=20)

    def test_worker_pins_airlathe_but_prefers_cwd_for_other_imports(self):
        (self.other / "local_helper.py").write_text("value = 0.125\n")
        (self.other / "voice.py").write_text(
            "from local_helper import value\n"
            "def process(c):\n    return [value] * c.frames\n")
        code = """
import sys
sys.path.insert(0, sys.argv[1])
import airlathe
from airlathe.engine import environment
p = dict(version=1, frames=2, rate=48000, output="voice",
         nodes={"voice": dict(op="python", source="voice.py", cache=False)})
r = airlathe.render(p)
assert r.manifest["environment"]["runtime"] == environment()["runtime"]
assert r.audio().tolist() == [[.125, .125]]
"""
        env = dict(os.environ, AIRLATHE_MIX="numpy")
        env.pop("PYTHONPATH", None)
        env.pop("PYTHONSAFEPATH", None)
        selected = self.other.parent / f"selected{os.pathsep} checkout"
        shutil.copytree(ROOT / "airlathe", selected / "airlathe",
                        ignore=shutil.ignore_patterns("__pycache__"))
        shutil.copy2(_mix.LIBRARY, selected / "airlathe")
        # A module beside the selected install must not shadow a processor's
        # working-directory helper. Both directories also contain Airlathe.
        (selected / "local_helper.py").write_text("value = 0.75\n")
        subprocess.run([sys.executable, "-c", code, selected], check=True,
                       cwd=self.other, env=env, timeout=20)

    def test_v1_processor_imports_do_not_shadow_producer_in_caller(self):
        # Stand in for a separate production library on the caller's import path.
        (self.other / "endpin.py").write_text("role = 'producer'\n")
        (self.other / "voice.py").write_text("""
from endpin.engine import Context
from endpin.network import Node, run
from airlathe.network import Node as CurrentNode

def process(c):
    assert __name__ == "__endpin__" and isinstance(c, Context) and Node is CurrentNode
    voice = Node(1, {}, lambda span, ports: [.25] * c.frames)
    return run(c.frames, {"voice": voice})["voice"]
""")
        code = """
import sys
from pathlib import Path
sys.path[:0] = [sys.argv[1], str(Path.cwd())]
import airlathe
import endpin
assert endpin.role == "producer"
p = dict(version=1, frames=4, rate=48000, output="voice",
         nodes={"voice": dict(op="python", source="voice.py")})
r = airlathe.render(p, store=".endpin")
assert (r.store / ".endpin.lock").is_file()
again = airlathe.render(r.project, fresh=True)
assert again.store == Path(".airlathe").resolve()
assert (again.store / ".endpin.lock").is_file()
assert again.audio().tolist() == r.audio().tolist() == [[.25] * 4]
assert sys.modules["endpin"] is endpin and "endpin.network" not in sys.modules
"""
        subprocess.run([sys.executable, "-c", code, ROOT], cwd=self.other, check=True, timeout=20)

    def test_safe_path_does_not_prepend_working_directory(self):
        helpers = self.other.parent / "trusted"
        helpers.mkdir()
        (helpers / "local_helper.py").write_text("value = .25\n")
        (self.other / "local_helper.py").write_text("value = .75\n")
        (self.other / "voice.py").write_text(
            "from local_helper import value\n"
            "def process(c):\n    return [value] * c.frames\n")
        code = """
import sys
sys.path.insert(0, sys.argv[1])
import airlathe
p = dict(version=1, frames=2, rate=48000, output="voice",
         nodes={"voice": dict(op="python", source="voice.py", cache=False)})
print(airlathe.render(p).audio()[0, 0])
"""
        for flags, setting in (([], "1"), (["-P"], "")):
            with self.subTest(flags=flags, setting=setting):
                env = dict(os.environ, AIRLATHE_MIX="numpy", PYTHONSAFEPATH=setting,
                           PYTHONPATH=str(helpers))
                out = subprocess.check_output([sys.executable, *flags, "-c", code, ROOT],
                                              cwd=self.other, env=env, timeout=20)
                self.assertEqual(float(out), .25)
