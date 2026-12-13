"""Musical time and editable performance decisions for Airlathe projects."""

# Roomful and scripts can act on a session without an agent in the loop.
# Keep the runtime's call signatures, return values and safety policies intact.
from airlathe import (inspect_project, load, play, preview, record, rehearse,
                      render, save, validate)

from .alignment import calibrate
from .arrangement import arrange, beat_frame, route, span
from .takes import punch

__all__ = ["arrange", "beat_frame", "span", "route", "punch", "calibrate", "describe",
           "inspect_project", "load", "save", "validate", "preview", "render", "play",
           "record", "rehearse"]


def describe():
    """Return signatures, the score convention and the boundary with Airlathe."""
    import inspect

    return dict(
        api={name: dict(signature=str(inspect.signature(globals()[name])),
                        help=inspect.getdoc(globals()[name])) for name in __all__},
        score_example=dict(tempo=[[0, 120]], regions={"line": [0, {"beat": 1}]},
                           takes={"a": "dry.wav"}, clips={"phrase": {"take": "a", "span": "line"}}),
        timing="Integer project frames or beat objects. Spans are half-open.",
        compile="arrange(project, score) returns an Airlathe v1 project with metadata.arrangement.score",
        capture="Pass route(project, visits) to Airlathe. Map a dry take with calibrate and punch.",
        runtime="Use airlathe.describe() for engine contracts, capabilities and limits.",
        example="python examples/production.py runs a file-only session from an Endpin checkout",
    )
