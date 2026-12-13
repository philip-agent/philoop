"""Recover backing reads and replay a recorded Live graph on the output clock."""

from bisect import bisect_right
from copy import deepcopy
from itertools import accumulate
from pathlib import Path

from .monitor import monitor_project
from .project import validate


def backing_slices(report):
    """Yield [output start, output stop, backing WAV offset] in actual playback order."""
    frames = report.get("backing_frames")
    if not frames:
        raise ValueError("expected a session with a backing WAV")
    order = report.get("route") or [[0, frames]]
    ends = list(accumulate(b - a for a, b in order))
    cursor = position = 0
    played = report["played_frames"]
    for seek in [*report.get("graph", {}).get("seeks", []), dict(frame=played, position=0)]:
        stop = seek["frame"]
        if not cursor <= stop <= played:
            raise ValueError("invalid seek order")
        i = bisect_right(ends, position)
        while cursor < stop and i < len(order):
            source = order[i][0] + position - (ends[i-1] if i else 0)
            length = min(stop - cursor, ends[i] - position)
            if length <= 0 or not 0 <= source < source + length <= frames:
                raise ValueError("invalid route or seek")
            yield [cursor, cursor + length, source]
            cursor += length
            position += length
            i += 1
        cursor, position = stop, seek["position"]


def performance_project(report, *, source=None, backing=None):
    """Compile a Live graph report and project-relative WAV names into a Batch replay.

    Replays logged monitor underflows. Keep the original WAVs, code and plugin dependencies.
    """
    graph = report.get("graph")
    frames = report["played_frames"]
    if not graph or not frames or graph["nonfinite_frames"] or report["stream_error"]:
        raise ValueError("expected a played, finite Live graph")
    capture = report["mode"] in ("rehearse", "record")
    if capture != (source is not None) or bool(report["backing_frames"]) != (backing is not None):
        raise ValueError("provide exactly the session's source and backing WAV paths")
    if source is not None:
        source = Path(source).as_posix()
    if backing is not None:
        backing = Path(backing).as_posix()
    nodes, inputs = {}, {}
    gaps = report.get("monitor_gaps") or []
    consumed = frames - report["monitor_underflow_frames"]
    if capture:
        if (report["frames"] is None or report["frames"] < consumed or report["gaps"] != []
                or sum(b - a for a, b in gaps) != frames - consumed or report["monitor_overflow_frames"]):
            raise ValueError("cannot reconstruct interrupted monitor input from dry audio")
        effects = report.get("effects")
        if effects:
            if effects["error"] or effects["processed_frames"] < consumed or effects["frames"] != frames:
                raise ValueError("incomplete monitor effects")
            project = monitor_project(effects, source)
            nodes = project["nodes"]
            inputs["input"] = project["output"]
        else:
            nodes["dry"] = dict(op="sample", files={"audio": source})
            inputs["input"] = "dry"
    if backing is not None:
        nodes["backing"] = dict(op="sample", files={"audio": backing},
                                params={"slices": list(backing_slices(report))})
        inputs["backing"] = "backing"
    nodes["monitor"] = dict(deepcopy(graph["patch"]), inputs=inputs)
    if gaps:
        nodes["monitor"]["input_gaps"] = deepcopy(gaps)
    project = dict(version=1, frames=frames, rate=report["rate"], output="monitor", nodes=nodes)
    validate(project)
    return project
