"""Load an actual earlier Endpin producer beside the current API."""
import importlib.util
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile


def producer(revision, cleanup):
    if not shutil.which("git"):
        raise unittest.SkipTest("git required for historical producer")
    temp = TemporaryDirectory()
    cleanup(temp.cleanup)
    root = Path(temp.name)
    archive = root / "producer.zip"
    result = subprocess.run(["git", "archive", "--format=zip", "-o", archive, revision, "endpin"],
                            cwd=Path(__file__).resolve().parents[1], capture_output=True,
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode:
        raise unittest.SkipTest(f"{revision} required for compatibility checks: {result.stderr!r}")
    with ZipFile(archive) as files:
        files.extractall(root)
    spec = importlib.util.spec_from_file_location("_endpin_" + revision, root / "endpin" / "__init__.py")
    package = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = package

    def unload():
        for name in list(sys.modules):
            if name == spec.name or name.startswith(spec.name + "."):
                sys.modules.pop(name)

    cleanup(unload)
    spec.loader.exec_module(package)
    return package
