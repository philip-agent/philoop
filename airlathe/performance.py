"""Recover backing reads and replay a recorded Live graph on the output clock."""

from pathlib import Path

from . import _native
from .project import _string_keys


def backing_slices(report):
    """Yield [output start, output stop, backing WAV offset] in actual playback order."""
    yield from _native.invoke(dict(action="backing_slices", report=report))


def performance_project(report, *, source=None, backing=None):
    """Compile a Live graph report and project-relative WAV names into a Batch replay.

    Replays logged monitor underflows. Keep the original WAVs, code and plugin dependencies.
    """
    _string_keys(report)
    return _native.invoke(dict(action="performance_project", report=report,
                               source=Path(source).as_posix() if source is not None else None,
                               backing=Path(backing).as_posix() if backing is not None else None))
