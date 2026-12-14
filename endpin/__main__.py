"""Edit, audition and publish musical arrangements."""

import argparse
import json
import sqlite3
import sys
from pathlib import Path

from . import (Conflict, Workspace, arrange, create_workspace, describe, export_session,
               inspect_revision, load, open_revision, route, save_revision)
from .arrangement import _is_revision


def _json(path):
    value = json.loads(path.read_text(encoding="utf-8-sig"))
    if not isinstance(value, dict):
        raise ValueError(f"expected a JSON object in {path}")
    return value


def _workspace(args):
    if args.action == "create":
        source = open_revision(args.revision, expected=args.expected)
        return create_workspace(source, args.database, shared=args.shared, schema=args.schema,
                                retain_inputs=not args.no_archive).snapshot()
    work = Workspace(args.database)
    if args.action == "show":
        return work.snapshot(verify=args.verify)
    if args.action == "changes":
        return work.changes(args.since, limit=args.limit)
    if args.action == "publish":
        decision = _json(args.decision) if args.decision else None
        revision = work.publish(args.out, expected=args.expected, decision=decision)
        return dict(id=revision.id, parent=revision.parent, project=str(args.out))
    if args.action == "edit":
        text = sys.stdin.read() if args.input == "-" else Path(args.input).read_text(encoding="utf-8-sig")
        return work.edit(json.loads(text), expected=args.expected, actor=args.actor, gesture=args.gesture)
    operation = work.undo if args.action == "undo" else work.redo
    return operation(expected=args.expected, actor=args.actor)


def _dispatch(args):
    if args.command == "workspace":
        return _workspace(args)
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
    info.add_argument("--section", choices=["api", "score_example", "revisions", "workspace", "playback"])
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
    listen = commands.add_parser("listen", help="follow a trusted workspace through FFplay or raw PCM")
    listen.add_argument("database", type=Path)
    listen.add_argument("--loop", action="store_true", help="repeat until stopped")
    listen.add_argument("--region", help="named score region instead of the whole song")
    listen.add_argument("--start", type=int, help="first project frame, requires --stop")
    listen.add_argument("--stop", type=int, help="exclusive project frame, requires --start")
    listen.add_argument("--position", type=int, help="start at this project frame inside the region")
    listen.add_argument("--initial-frames", type=int, help="prepare this many frames before starting")
    listen.add_argument("--no-full", action="store_true", help="refuse full-timeline preview fallbacks")
    listen.add_argument("--fade", type=int, default=128, help="transition length in frames")
    listen.add_argument("--quantum", type=int, default=1, help="switch on multiples of these output frames")
    listen.add_argument("--block", type=int, default=512, help="frames per write (default 512)")
    listen.add_argument("--store", type=Path, default=Path(".airlathe"))
    listen.add_argument("--stdout", action="store_true",
                        help="write interleaved stereo f32le to stdout without opening a player")
    workspace = commands.add_parser("workspace", help="share a local editable score")
    actions = workspace.add_subparsers(required=True, dest="action")
    for action in ("create", "show", "edit", "undo", "redo", "changes", "publish"):
        p = actions.add_parser(action)
        p.add_argument("database", type=Path)
        p.add_argument("--pretty", action="store_true")
        if action == "create":
            p.add_argument("revision", type=Path)
            p.add_argument("--expected", help="require this source revision id")
            p.add_argument("--shared", action="store_true",
                           help="use the project folder's normal file permissions for the database and history")
            p.add_argument("--schema", type=int, choices=[1, 2], default=1,
                           help="start a new workspace in schema 1 or 2")
            p.add_argument("--no-archive", action="store_true",
                           help="store input hashes only at creation (schema 1)")
        if action == "show":
            p.add_argument("--verify", action="store_true", help="check declared inputs")
        if action in ("edit", "undo", "redo", "publish"):
            p.add_argument("--expected", required=True, help="workspace token")
        if action in ("edit", "undo", "redo"):
            p.add_argument("--actor", required=True)
        if action == "edit":
            p.add_argument("input", help="JSON edits or complete score file, use - for stdin")
            p.add_argument("--gesture", help="group consecutive edits for undo")
        if action == "changes":
            p.add_argument("--since", required=True)
            p.add_argument("--limit", type=int, default=100)
        if action == "publish":
            p.add_argument("--out", type=Path, required=True)
            p.add_argument("--decision", type=Path)
    for p in [info, compile_score, visits, inspect, verify, revise, diff, export]:
        p.add_argument("--pretty", action="store_true", help="indent JSON output")
    args = parser.parse_args()
    try:
        if args.command == "listen":
            from .output import run_listener
            try:
                return run_listener(args)
            except KeyboardInterrupt:
                return 130
        print(json.dumps(_dispatch(args), indent=2 if args.pretty else None, allow_nan=False))
    except (OSError, ValueError, TypeError, RuntimeError, OverflowError, sqlite3.Error) as exc:
        error = dict(error=type(exc).__name__, message=str(exc))
        if isinstance(exc, Conflict):
            error.update(current=exc.current, expected=exc.expected)
        print(json.dumps(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
