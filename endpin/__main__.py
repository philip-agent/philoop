"""Compile an editable score and resolve musical visits without playing audio."""

import argparse
import json
import sys
from pathlib import Path

from . import (arrange, describe, export_session, inspect_revision, load,
               open_revision, route, save_revision)
from .arrangement import _is_revision


def _json(path):
    value = json.loads(path.read_text(encoding="utf-8-sig"))
    if not isinstance(value, dict):
        raise ValueError(f"expected a JSON object in {path}")
    return value


def _dispatch(args):
    if args.command == "describe":
        info = describe()
        return info[args.section] if args.section else info
    if args.command == "inspect":
        return inspect_revision(args.project)
    if args.command == "verify":
        revision = open_revision(args.project, expected=args.expected)
        return dict(id=revision.id, parent=revision.parent, verified=True)
    if args.command == "diff":
        return open_revision(args.project).diff(open_revision(args.other))
    if args.command == "export":
        index = export_session(args.projects, args.out)
        return dict(index=str(index), revisions=_json(index)["revisions"])
    project = load(args.project)
    if args.command == "route":
        return route(project, args.regions)
    if args.command == "revise":
        if args.out.parent.resolve() != args.project.resolve().parent:
            raise ValueError("save the revision beside the original project")
        score = _json(args.score) if args.score else None
        decision = _json(args.decision) if args.decision else None
        if _is_revision(project) or args.expected is not None:
            parent = open_revision(args.project, expected=args.expected)
            rev = parent.branch(args.out, score=score, decision=decision)
        else:
            if score is not None:
                project = arrange(project, score)
            rev = save_revision(project, args.out, decision=decision)
        return dict(id=rev.id, parent=rev.parent, project=str(args.out))
    score = _json(args.score)
    compiled = arrange(project, score)
    if args.out is None:
        return compiled
    # Match Airlathe's asset root even when a file symlink selects the revision.
    if args.out.parent.resolve() != args.project.resolve().parent:
        raise ValueError("save the arrangement beside the original project to preserve asset paths")
    data = json.dumps(compiled, indent=2, sort_keys=True, allow_nan=False)
    with args.out.open("x", encoding="utf-8") as out:
        out.write(data + "\n")
    return {"project": str(args.out), "output": compiled["output"]}


def main():
    parser = argparse.ArgumentParser(prog="endpin", description=__doc__)
    commands = parser.add_subparsers(required=True, dest="command")
    info = commands.add_parser("describe", help="show the production API and a sample score")
    info.add_argument("--section", choices=["api", "score_example", "revisions"])
    compile_score = commands.add_parser("arrange", help="compile a score over an Airlathe project")
    compile_score.add_argument("project", type=Path)
    compile_score.add_argument("score", type=Path)
    compile_score.add_argument("--out", type=Path, help="new file beside PROJECT, default stdout")
    visits = commands.add_parser("route", help="resolve named visits to frame pairs")
    visits.add_argument("project", type=Path)
    visits.add_argument("regions", nargs="+", help="region names in play order")
    inspect = commands.add_parser("inspect", help="read a revision without following declared inputs")
    verify = commands.add_parser("verify", help="check revision and local input hashes")
    revise = commands.add_parser("revise", help="save a first revision or branch an existing one")
    diff = commands.add_parser("diff", help="compare two verified revisions without rendering")
    for p in [inspect, verify, revise, diff]:
        p.add_argument("project", type=Path)
    for p in [verify, revise]:
        p.add_argument("--expected", help="require this input revision id")
    revise.add_argument("--out", type=Path, required=True, help="new project beside the original")
    revise.add_argument("--score", type=Path, help="replacement score JSON")
    revise.add_argument("--decision", type=Path, help="JSON object explaining this choice")
    diff.add_argument("other", type=Path)
    export = commands.add_parser("export", help="copy selected revisions and their declared files")
    export.add_argument("projects", nargs="+", type=Path)
    export.add_argument("--out", type=Path, required=True, help="new session directory")
    for p in [info, compile_score, visits, inspect, verify, revise, diff, export]:
        p.add_argument("--pretty", action="store_true", help="indent JSON output")
    args = parser.parse_args()
    try:
        print(json.dumps(_dispatch(args), indent=2 if args.pretty else None, allow_nan=False))
    except (OSError, ValueError, TypeError, RuntimeError, OverflowError) as exc:
        print(json.dumps(dict(error=type(exc).__name__, message=str(exc))), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
