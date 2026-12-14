"""Cold verified import for native consumers. No user code runs here."""

import json
import sys

from ._layout import layout
from .workspace import Workspace


def load(path):
    ws = Workspace(path)
    with ws._transaction() as db:
        cursor, token, _ = ws._head(db, None)
        schema, = db.execute("PRAGMA user_version").fetchone()
        score = ws._score(db, cursor)
        files = dict(db.execute("SELECT name,digest FROM files"))
    # Workspace just verified the original revision and all of its declared
    # files. Reuse that graph at position zero instead of recompiling it.
    if cursor == 0 and score == ws._base.score:
        project = ws._base._graph
        current = project["metadata"]["endpin"]["files"]
        if any(files.get(n) != d for n, d in current.items()):
            raise ValueError("workspace file pins differ from the verified origin")
    else:
        project = ws._project(score)
        current = ws._verify_project(project, files)
    arrangement = project.get("metadata", {}).get("arrangement", {})
    backing = arrangement.get("backing", project["output"])
    # A hand-authored graph may route a generated clip directly. Do not
    # allow an incremental deletion to leave a dangling v1 input.
    references = {project["output"]}
    for key, node in project["nodes"].items():
        if not key.startswith("score/"):
            references.update(node.get("inputs", {}).values())
    return dict(token=token, schema=schema, origin=ws._base.id, score=score, files=current,
                layout=layout(project, ws.path.parent),
                clip_inputs={key.removeprefix("score/clip/"): True for key in references
                             if key.startswith("score/clip/")},
                rate=project["rate"], frames=project["frames"],
                backing=project["nodes"][backing], output=project["output"])


if __name__ == "__main__":
    print(json.dumps(load(sys.argv[1]), allow_nan=False, separators=(",", ":")))
