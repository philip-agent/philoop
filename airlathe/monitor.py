"""Compile the monitor insert list to an ordinary, editable Batch project."""

from copy import deepcopy
from pathlib import Path

from .project import sha, validate


def _check_chain(chain):
    if not isinstance(chain, list) or not chain:
        raise ValueError("effects must be a nonempty list")
    for node in chain:
        if not isinstance(node, dict) or "inputs" in node:
            raise ValueError("expected a monitor effect node without inputs")
        if node.get("op") == "python":
            caps = node.get("capabilities")
            if not isinstance(caps, dict) or caps.get("block") != 512 or caps.get("lookahead", 0):
                raise ValueError("monitor Python effects require block=512 and zero lookahead")
        elif node.get("op") == "plugin":
            path = node.get("path")
            if (not isinstance(path, str) or not Path(path).is_absolute()
                    or Path(path).suffix.lower() != ".clap"):
                raise ValueError("monitor plugins require an absolute .clap file path")
        else:
            raise ValueError("monitor effects support only Python blocks and CLAP plugins")


def pin_effects(chain):
    """Pin local CLAP binaries on a private copy before launching the transport."""
    chain = deepcopy(chain)
    _check_chain(chain)
    for node in chain:
        if node["op"] == "plugin":
            actual = sha(node["path"])
            if node.setdefault("binary_sha256", actual) != actual:
                raise ValueError(f"plugin binary changed: {node['path']}")
    return chain


def monitor_project(config, source="dry.wav"):
    """Build a v1 project from report['effects'] and a project-relative dry WAV path.

    The config needs rate, channels, frames and a chain of Python block or CLAP
    nodes without inputs. This only validates declarations. Render from the root
    containing the dry take, processor sources and declared files.
    """
    required = {"rate", "channels", "frames", "chain"}
    if not isinstance(config, dict) or required - config.keys():
        raise ValueError("expected rate, channels, frames and chain")
    channels = config["channels"]
    if type(channels) is not int or not 1 <= channels <= 256:
        raise ValueError("expected 1 to 256 monitor channels")
    _check_chain(config["chain"])
    previous = "dry"
    if isinstance(source, Path):
        source = source.as_posix()
    nodes = {previous: dict(op="sample", files={"audio": source})}
    for i, spec in enumerate(config["chain"], 1):
        node = deepcopy(spec)
        name = f"fx{i}"
        if node["op"] == "python":
            if node["capabilities"].setdefault("channels", channels) != channels:
                raise ValueError(f"{name}: monitor effect must preserve channel count")
        nodes[name] = dict(node, inputs={"audio": previous})
        previous = name
    project = dict(version=1, rate=config["rate"], frames=config["frames"],
                   nodes=nodes, output=previous)
    validate(project)
    return project
