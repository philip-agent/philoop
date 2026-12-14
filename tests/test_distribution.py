"""Keep freestanding compiler inputs in both source-build allowlists."""
from fnmatch import fnmatchcase
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class DistributionTests(unittest.TestCase):
    def test_compiler_inputs_are_shipped(self):
        def patterns(file, directive):
            return {
                token
                for line in (ROOT / file).read_text().splitlines()
                if line.startswith(directive + " ")
                for token in line.split()[1:]
            }

        manifest = patterns("MANIFEST.in", "include")
        docker = patterns("sandbox/Dockerfile", "COPY")
        allowed = (ROOT / "sandbox/Dockerfile.dockerignore").read_text().splitlines()
        required = [*ROOT.glob("core/src/processor/*"), *ROOT.glob("core/examples/processors/*.json"),
                    ROOT / "LICENSE-MIT", ROOT / "LICENSE-APACHE"]
        for path in required:
            name = path.relative_to(ROOT).as_posix()
            self.assertTrue(any(fnmatchcase(name, p) for p in manifest), name)
            self.assertTrue(any(fnmatchcase(name, p) and "!" + p in allowed for p in docker), name)
        for name in ["docs/processors.md", "core/examples/processors/*.py", "python-compiler/Cargo.toml",
                     "python-compiler/Cargo.lock", "python-compiler/src/*.rs"]:
            self.assertIn(name, manifest)
