"""Musician controls and optional local requests for an Endpin project."""

import json
from pathlib import Path

import endpin as ep

__all__ = ["preview_region", "handoff"]


def preview_region(project, region):
    """Preview one named region of a trusted project without starting playback."""
    path = Path(project).resolve()
    song = ep.load(path)
    start, stop = ep.route(song, [region])[0]
    return ep.preview(song, root=path.parent, start=start, stop=stop)


def _task(path, request, region):
    if not isinstance(request, str) or not request.strip():
        raise ValueError("supply a nonempty request")
    song = ep.load(path)
    digest = ep.inspect_project(song)["project_sha256"]
    task = dict(version=1, project=path.name, project_sha256=digest,
                request=request)
    if region is not None:
        if not isinstance(region, str):
            raise ValueError("supply a region name")
        task.update(region=region, frames=ep.route(song, [region])[0])
    return task


def handoff(project, request, *, out, region=None):
    """Write a new local request beside the project. No agent or processor runs."""
    path, out = Path(project).resolve(), Path(out)
    if out.parent.resolve() != path.parent:
        raise ValueError("save the request beside the project")
    task = _task(path, request, region)
    with out.open("x", encoding="utf-8") as stream:
        json.dump(task, stream, indent=2, ensure_ascii=False)
        stream.write("\n")
    return out
