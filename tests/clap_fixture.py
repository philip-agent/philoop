"""Build the synthetic effect for Python host and interoperability tests."""
import shutil
import sys
import unittest
from pathlib import Path

from tests import _process


def build_plugin(path, *flags):
    compiler = shutil.which("gcc") or shutil.which("clang")
    if not compiler:
        raise unittest.SkipTest("GCC or Clang required for the CLAP fixture")
    source = Path(__file__).resolve().with_name("fixture.clap.c")
    pic = [] if sys.platform == "win32" else ["-fPIC"]
    _process.run([compiler, "-std=c11", "-shared", *pic, "-O2", *flags, source, "-o", path.name],
                   cwd=path.parent, check=True, timeout=30)
