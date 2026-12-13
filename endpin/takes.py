"""Select non-destructive clips from an Airlathe recording report."""

import math

import airlathe as al

from .arrangement import _number


def punch(report, take, region, *, visit=0, alignment=None):
    """Select a [start, stop) backing phrase from a dry take by zero-based occurrence.

    Return a score clip. The take is a score takes key. Pass calibrate() output
    to map output time to the recording clock. Reject gaps and truncated punches.
    """
    start, stop = region
    if (any(type(v) is not int for v in (visit, start, stop)) or visit < 0 or not 0 <= start < stop
            or not isinstance(take, str) or not take or report["mode"] not in ("record", "rehearse")):
        raise ValueError("expected a take, nonnegative visit and integer frame interval")
    alignment = {} if alignment is None else alignment
    speed, latency = alignment.get("speed", 1), alignment.get("offset", 0)
    if not _number(speed) or speed <= 0 or not _number(latency):
        raise ValueError("expected a finite offset and positive speed")
    for a, b, source in al.backing_slices(report):
        if source <= start and stop <= source + b - a:
            if visit:
                visit -= 1
                continue
            first = math.floor(latency + speed * (a + start - source) + .5)
            last = math.ceil(first + speed * (stop - start - 1))
            if (first < 0 or report["frames"] is None or last >= report["frames"]
                    or report["gaps"] is None or any(lo <= last and hi > first for lo, hi in report["gaps"])):
                raise ValueError("punch crosses missing or unavailable capture frames")
            return dict(take=take, span=[start, stop], offset=first, speed=speed)
    raise ValueError("phrase not played continuously on that visit")
