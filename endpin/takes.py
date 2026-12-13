"""Select non-destructive clips from an Airlathe recording report."""

import math
from collections import deque
from collections.abc import Mapping

import airlathe as al

from .arrangement import _digest, _number


def _gap_queue(gaps):
    return None if gaps is None else deque(sorted(gaps, key=lambda pair: pair[0]))


def _overlap(gaps, start, stop):
    if gaps is None:
        return None
    # Output and capture starts both advance in play order. Keep a gap
    # until it cannot overlap another visit, even after fractional drift.
    while gaps and gaps[0][1] <= start:
        gaps.popleft()
    found = []
    for lo, hi in gaps:
        if lo >= stop:
            break
        if hi > start:
            found.append([max(start, lo), min(stop, hi)])
    return found


def _query(report, take, region, alignment, visit=0):
    start, stop = region
    if (any(type(v) is not int for v in (visit, start, stop)) or visit < 0 or not 0 <= start < stop
            or not isinstance(take, str) or not take or report["mode"] not in ("record", "rehearse")):
        raise ValueError("expected a take, nonnegative visit and integer frame interval")
    alignment = {} if alignment is None else alignment
    if not isinstance(alignment, Mapping):
        raise ValueError("expected an alignment object")
    speed, latency = alignment.get("speed", 1), alignment.get("offset", 0)
    if not _number(speed) or speed <= 0 or not _number(latency):
        raise ValueError("expected a finite offset and positive speed")
    frames = report.get("frames")
    dry = _gap_queue(report.get("gaps"))

    def place(lo, hi, output):
        # The sample node advances from the rounded offset. Include the last
        # interpolation neighbour, even when drift is less than one frame.
        first = math.floor(latency + speed * output + .5)
        end = math.ceil(first + speed * (hi - lo - 1)) + 1
        gaps = _overlap(dry, first, end)
        reasons = []
        if (lo, hi) != (start, stop):
            reasons.append("partial")
        if first < 0:
            reasons.append("before_capture")
        if frames is None:
            reasons.append("unknown_length")
        elif end > frames:
            reasons.append("truncated")
        if gaps is None:
            reasons.append("unknown_gaps")
        elif gaps:
            reasons.append("capture_gap")
        clip = None if reasons else dict(take=take, span=[lo, hi], offset=first, speed=speed)
        return dict(capture=[first, end], gaps=gaps, reasons=reasons, clip=clip)

    return start, stop, place


def passes(report, take, region, *, alignment=None):
    """List observed passes overlapping a [start, stop) backing phrase in play order.

    Each id identifies one applied backing slice within a named take, independent
    of the query and clock fit. A complete, available pass has a punch-compatible
    clip. Otherwise clip is None and reasons explain why. Monitor gaps concern
    output only. Omit alignment to assume equal clocks with zero delay.
    """
    start, stop, place = _query(report, take, region, alignment)
    monitor = _gap_queue(report.get("monitor_gaps"))
    result = []
    for a, b, source in al.backing_slices(report):
        lo, hi = max(start, source), min(stop, source + b - a)
        if lo >= hi:
            continue
        left, right = a + lo - source, a + hi - source
        row = place(lo, hi, left)
        applied = [a, b, source]
        row.update(id=_digest([take, applied]), take=take, slice=applied, requested=[start, stop],
                   backing=[lo, hi], output=[left, right],
                   monitor_gaps=_overlap(monitor, left, right))
        result.append(row)
    return result


def punch(report, take, region, *, visit=0, alignment=None):
    """Select a [start, stop) backing phrase from a dry take by zero-based occurrence.

    Return a score clip. The take is a score takes key. Pass calibrate() output
    to map output time to the recording clock. Reject gaps and truncated punches.
    """
    start, stop, place = _query(report, take, region, alignment, visit)
    for a, b, source in al.backing_slices(report):
        if source <= start and stop <= source + b - a:
            if visit:
                visit -= 1
                continue
            row = place(start, stop, a + start - source)
            if row["clip"] is None:
                raise ValueError("punch crosses missing or unavailable capture frames")
            return row["clip"]
    raise ValueError("phrase not played continuously on that visit")
