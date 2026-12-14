"""Windowed launcher for the Rust desktop binary in a source checkout."""

import os
import subprocess
import sys
from pathlib import Path


def main():
    name = "roomful.exe" if os.name == "nt" else "roomful"
    binary = Path(__file__).resolve().parents[1] / "target" / "release" / name
    if not binary.is_file():
        raise FileNotFoundError("Build Roomful with cargo build --release --locked first.")
    python = Path(sys.executable)
    if os.name == "nt":
        python = python.with_name("python.exe")
    subprocess.Popen([binary], env=dict(os.environ, ROOMFUL_PYTHON=str(python)))


if __name__ == "__main__":
    main()
