"""Measure actual Airlathe renders, with only two source nodes replaced."""
import shutil
import sys
import tempfile
from copy import deepcopy
from pathlib import Path
from time import perf_counter

import numpy as np

from build import BACKENDS, HERE


def identity(environment):
    # Pre-native releases did not record a separate mix implementation.
    return {"runtime": environment["runtime"], "mix": environment.get("mix")}


def select(repo):
    """Pin a checkout before compiling or timing anything."""
    package = (repo / "airlathe" / "__init__.py").resolve(strict=True)
    sys.path.insert(0, str(repo))
    try:
        import airlathe as ep
        if Path(ep.__file__).resolve() != package:
            raise RuntimeError("another Airlathe checkout is already imported")
        from airlathe.engine import environment
        return identity(environment())
    finally:
        sys.path.pop(0)


def check_worker(render, expected):
    actual = identity(render.manifest["environment"])
    if actual != expected:
        raise RuntimeError(f"worker runtime or mixer changed: expected {expected}, got {actual}")


def check_signal(name, actual, reference):
    """A numerical tolerance must never allow channel or frame broadcasting."""
    if actual.shape != reference.shape or actual.dtype != reference.dtype:
        raise AssertionError(f"{name}: expected {reference.shape} {reference.dtype}, "
                             f"got {actual.shape} {actual.dtype}")
    peak = float(np.max(np.abs(actual.astype(np.float64) - reference)))
    if not peak <= 1e-6:
        raise AssertionError((name, peak))
    return peak


def run(repo, work, rounds, expected):
    import airlathe as ep

    glass = repo / "examples" / "glass"
    for name in ("space.py", "instruments.py"):
        shutil.copyfile(glass / name, work / name)
    shutil.copyfile(HERE / "bridge.py", work / "bridge.py")
    score = ep.load(glass / "project.json")
    projects = {"numpy": score}
    for backend in BACKENDS[1:]:
        project = projects[backend] = deepcopy(score)
        for name, module in (("pad", "dsp"), ("tines", "synth")):
            project["nodes"][name].update(source="bridge.py", files={"kernel": f"{backend}_{module}.dll"})

    def measure(p, store, fresh):
        start = perf_counter()
        render = ep.render(p, root=work, store=store, fresh=fresh)
        wall = (perf_counter() - start) * 1000
        check_worker(render, expected)
        nodes = render.manifest["nodes"]
        return render, dict(wall_ms=wall, nodes_ms={k: v["seconds"] * 1000 for k, v in nodes.items()},
                            cached=sum(n["cached"] for n in nodes.values()))

    # Hash every output. For mismatches, measure actual sample differences.
    ref = {}
    hashes = {}
    results = []
    for i in range(rounds + 1):
        off = max(0, i-1) % len(BACKENDS)
        for name in BACKENDS[off:] + BACKENDS[:off]:
            with tempfile.TemporaryDirectory(dir=work) as store:
                r, row = measure(projects[name], store, True)
                if row["cached"]:
                    raise AssertionError("unexpected cache hit")
                if not ref:
                    r.verify()
                    for k, v in r.manifest["nodes"].items():
                        ref[k] = np.asarray(r.audio(k)).copy()
                        hashes[k] = v["sha256"]
                if r.manifest["nodes"].keys() != ref.keys():
                    raise AssertionError("different node set")
                diffs = {}
                for k, v in r.manifest["nodes"].items():
                    if v["sha256"] != hashes[k]:
                        diffs[k] = check_signal(k, np.array(r.audio(k)), ref[k])
                print("graph", i, name, round(row["wall_ms"]), "ms", diffs, flush=True)
                if i:
                    results.append(dict(backend=name, trial=i, peak_errors=diffs, **row))

    # A different final fader value on every iteration makes only "print" stale.
    edits = []
    with tempfile.TemporaryDirectory(dir=work) as store:
        measure(score, store, False)
        for i in range(1, rounds+1):
            _, hit = measure(score, store, False)
            branch = deepcopy(score)
            branch["nodes"]["print"]["automation"]["out"]["points"][0][1] *= 1 - i * .001
            r, edit = measure(branch, store, False)
            if (hit["cached"], edit["cached"]) != (len(ref), len(ref)-1):
                raise AssertionError("incorrect cache invalidation")
            if r.manifest["nodes"]["print"]["sha256"] == hashes["print"]:
                raise AssertionError("edit did not change the mix")
            edits.append(dict(trial=i, hit_ms=hit["wall_ms"], edit_ms=edit["wall_ms"]))
    return dict(rate=score["rate"], frames=score["frames"], baseline_sha256=hashes,
                fresh=results, cached=edits, worker=expected)
