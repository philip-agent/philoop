"""Build a platform wheel containing the Rust runtime used by the Python API."""
import json
import shutil
import subprocess
import sys
from pathlib import Path

from setuptools import Distribution, setup
from setuptools.command.build_py import build_py


class PlatformDistribution(Distribution):
    def has_ext_modules(self):
        return True


class BuildRuntime(build_py):
    def run(self):
        super().run()
        manifest = Path(__file__).resolve().parent / "core" / "Cargo.toml"
        options = ["--manifest-path", str(manifest), "--locked"]
        flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        subprocess.run(["cargo", "build", "--release", *options], check=True, creationflags=flags)
        metadata = subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", *options],
            creationflags=flags)
        release = Path(json.loads(metadata)["target_directory"]) / "release"
        dest = Path(self.build_lib) / "airlathe"
        dest.mkdir(parents=True, exist_ok=True)
        library = {"win32": "airlathe_core.dll", "darwin": "libairlathe_core.dylib"}.get(
            sys.platform, "libairlathe_core.so")
        suffix = ".exe" if sys.platform == "win32" else ""
        for name in (library, "airlathe-audio" + suffix, "airlathe" + suffix):
            shutil.copy2(release / name, dest / name)


setup(cmdclass={"build_py": BuildRuntime}, distclass=PlatformDistribution)
