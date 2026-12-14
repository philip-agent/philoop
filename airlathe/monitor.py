"""Compile the monitor insert list to an ordinary, editable Batch project."""

from pathlib import Path

from . import _native
from .project import _string_keys


def _check_chain(chain):
    if not isinstance(chain, list):
        raise ValueError("effects must be a nonempty list")
    _string_keys(chain)


def pin_effects(chain):
    """Pin local CLAP binaries on a private copy before launching the transport."""
    _check_chain(chain)
    return _native.invoke(dict(action="pin_effects", chain=chain))


def monitor_project(config, source="dry.wav"):
    """Build a v1 project from report['effects'] and a project-relative dry WAV path.

    The config needs rate, channels, frames and a chain of Python block or CLAP
    nodes without inputs. This only validates declarations. Render from the root
    containing the dry take, processor sources and declared files.
    """
    _check_chain(config.get("chain") if isinstance(config, dict) else None)
    if isinstance(source, Path):
        source = source.as_posix()
    return _native.invoke(dict(action="monitor_project", config=config, source=source))
