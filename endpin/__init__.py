"""Musical time and editable performance decisions for Airlathe projects."""

from airlathe import inspect_project, load, play, record, rehearse, save, validate

from .alignment import calibrate
from .arrangement import arrange, beat_frame, route, span
from .listening import compare_phrases
from .revisions import (Revision, export_session, inspect_revision, open_revision,
                        open_session, preview, render, save_revision)
from .takes import passes, punch

__all__ = ["arrange", "beat_frame", "span", "route", "punch", "passes", "calibrate", "describe",
           "Revision", "save_revision", "inspect_revision", "open_revision", "export_session",
           "open_session", "compare_phrases",
           "inspect_project", "load", "save", "validate", "preview", "render", "play",
           "record", "rehearse"]


def describe():
    """Return signatures, the score convention and the boundary with Airlathe."""
    import inspect

    functions = {name: globals()[name] for name in __all__ if name != "Revision"}
    for name in ("verify", "branch", "diff", "preview", "render"):
        functions["Revision." + name] = getattr(Revision, name)
    return dict(
        api={name: dict(signature=str(inspect.signature(fn)), help=inspect.getdoc(fn))
             for name, fn in functions.items()},
        score_example=dict(tempo=[[0, 120]], regions={"line": [0, {"beat": 1}]},
                           takes={"a": "dry.wav"}, clips={"phrase": {"take": "a", "span": "line"}}),
        timing="Integer project frames or beat objects. Spans are half-open.",
        compile="arrange(project, score) returns an Airlathe v1 project with metadata.arrangement.score",
        capture="Pass route(project, visits) to Airlathe. Map a dry take with calibrate and punch.",
        revisions=dict(version=1, field="metadata.endpin", index="session.json",
                       identity="SHA-256 of the compiled graph, parent id, decision and declared file hashes",
                       workflow="inspect_revision before trust. open_revision verifies local inputs. "
                                "Use revision.score or revision.project to branch, then export_session.",
                       safety="Use trusted files for verification. Preview and render can execute code."),
        runtime="Use airlathe.describe() for engine contracts, capabilities and limits.",
        example="python examples/production.py runs a file-only session from an Endpin checkout",
    )
