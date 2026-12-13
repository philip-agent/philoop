"""Compile into a private temporary directory. The test host targets Windows x64."""
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
NATIVE = ("rust", "gcc", "clang")
BACKENDS = ("numpy", *NATIVE)


def build(folder):
    flags = ["-std=c++17", "-O3", "-march=native", "-ffp-contract=off", "-shared", "-static"]
    versions = {}
    for compiler in ("rustc", "g++", "clang++"):
        version = subprocess.check_output([compiler, "--version"], text=True).splitlines()[0]
        print(version, flush=True)
        versions[compiler] = version
    subprocess.run(["g++", *flags, HERE / "host.cpp", "-o", "host.dll"], cwd=folder, check=True)
    for module in ("dsp", "synth"):
        for backend, compiler in (("gcc", "g++"), ("clang", "clang++")):
            subprocess.run([compiler, *flags, HERE / f"{module}.cpp", "-o",
                            f"{backend}_{module}.dll"], cwd=folder, check=True)
        subprocess.run(["rustc", "--edition=2021", "-C", "opt-level=3", "-C", "target-cpu=native",
                        "--crate-type", "cdylib", HERE / f"{module}.rs", "-o",
                        f"rust_{module}.dll"], cwd=folder, check=True)
    return versions
