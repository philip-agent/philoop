"""Build the optional Windows x64 VST3 worker library against external headers."""
import argparse
import os
from pathlib import Path
import subprocess

here = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--sdk", type=Path, default=os.environ.get("VST3_SDK"))
parser.add_argument("--compiler", default="g++")
args = parser.parse_args()
if not args.sdk or not (args.sdk / "pluginterfaces/vst/ivstaudioprocessor.h").is_file():
    parser.error("Set VST3_SDK or --sdk to the directory containing pluginterfaces/")
target = here / "airlathe_vst3.dll"
subprocess.run([args.compiler, "-std=c++17", "-O2", "-Wall", "-Wextra",
                "-isystem", args.sdk, "-shared", "-static", "-s",
                here / "vst3.cpp", "-o", target], check=True)
print(target)
