"""Rebuild and benchmark Airlathe on Windows x64. No audio device access."""
import argparse
import json
import platform
import subprocess
import sys
import tempfile
from contextlib import chdir
from pathlib import Path

import numpy as np

import graph
from build import HERE, build


def replay(work, worker):
    """Insert an intact raw take at a deliberately non-block-aligned position."""
    import airlathe as ep
    from airlathe import audio

    dry = np.fromfile(work / "reference.f32", dtype="<f4").reshape(-1, 16).T
    audio.write(work / "take.wav", dry, 48000)
    start = 137
    expected = np.pad(dry, ((0, 0), (start, 91)))
    project = dict(version=1, rate=48000, frames=expected.shape[1], output="dry", nodes={
        "dry": dict(op="sample", files={"audio": "take.wav"}, params={"start": start})})
    take = ep.render(project, root=work, store=work / "replay")
    graph.check_worker(take, worker)
    take.verify()
    reopened = ep.render(take.project, fresh=True, store=work / "replay")
    graph.check_worker(reopened, worker)
    if any(r.audio().tobytes() != expected.tobytes() for r in (take, reopened)):
        raise AssertionError("dry take moved or changed on replay")
    return dict(channels=len(dry), frames=dry.shape[1], start=start, replay_bit_exact=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=HERE.parents[1])
    parser.add_argument("--output", type=Path, default=Path(".airlathe/comparison.json"))
    parser.add_argument("--quick", action="store_true", help="one measured trial per case")
    args = parser.parse_args()
    if sys.platform != "win32" or platform.machine().lower() not in ("amd64", "x86_64"):
        parser.error("this benchmark host requires Windows x64")
    rounds, repeats, takes = (1, 1, 1) if args.quick else (8, 10, 3)
    repo = args.repo.resolve()
    worker = graph.select(repo)
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        results = dict(python=platform.python_version(), numpy=np.__version__,
                       platform=sys.platform, machine=platform.machine(), compilers=build(work))
        # Older checkouts started workers with the current directory first.
        with chdir(repo):
            results["graph"] = graph.run(repo, work, rounds, worker)
        subprocess.run([sys.executable, HERE / "blocks.py", work, str(repeats), str(takes)],
                       check=True)
        results.update(json.loads((work / "blocks.json").read_text(encoding="utf8")))
        with chdir(repo):
            results["take"] = replay(work, worker)

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(results, indent=2, allow_nan=False) + "\n", encoding="utf8")
    print("All numerical and capture-log checks passed. Results written to", args.output)


if __name__ == "__main__":
    main()
