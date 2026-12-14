"""Cold verified import for native consumers. No user code runs here."""

import json
import sys

from .workspace import Workspace, _archive


def load(path):
    ws = Workspace(path)
    with ws._transaction() as db:
        cursor, token, _ = ws._head(db, None)
        score = ws._score(db, cursor)
        files = dict(db.execute("SELECT name,digest FROM files"))
        archived = (set(row[0] for row in db.execute("SELECT DISTINCT digest FROM evidence"))
                    if db.execute("SELECT 1 FROM sqlite_master WHERE name='evidence'").fetchone()
                    else set())
    # Workspace just verified the original revision and all of its declared
    # files. Reuse that graph at position zero instead of recompiling it.
    if cursor == 0 and score == ws._base.score:
        project = ws._base._graph
        if any(files.get(n) != d for n, d in project["metadata"]["endpin"]["files"].items()):
            raise ValueError("workspace file pins differ from the verified origin")
    else:
        project = ws._project(score)
        ws._verify_project(project, files)
    missing = {n: d for n, d in files.items() if d not in archived}
    if missing:
        with ws._transaction(write=True) as db:
            ws._head(db, token)
            _archive(db, ws.path.parent, missing)
    arrangement = project.get("metadata", {}).get("arrangement", {})
    backing = arrangement.get("backing", project["output"])
    # A hand-authored graph may route a generated clip directly. Do not
    # allow an incremental deletion to leave a dangling v1 input.
    references = {project["output"]}
    for key, node in project["nodes"].items():
        if not key.startswith("score/"):
            references.update(node.get("inputs", {}).values())
    return dict(token=token, score=score, files=files,
                clip_inputs={key.removeprefix("score/clip/"): True for key in references
                             if key.startswith("score/clip/")},
                rate=project["rate"], frames=project["frames"],
                backing=project["nodes"][backing], output=project["output"])


if __name__ == "__main__":
    print(json.dumps(load(sys.argv[1]), allow_nan=False, separators=(",", ":")))
