"""Compile an editable score and resolve musical visits without playing audio."""

import argparse
import json
import sys
from pathlib import Path

from . import arrange, describe, load, route


def _dispatch(args):
    if args.command == "describe":
        info = describe()
        return info[args.section] if args.section else info
    project = load(args.project)
    if args.command == "route":
        return route(project, args.regions)
    score = json.loads(args.score.read_text(encoding="utf-8-sig"))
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
    info.add_argument("--section", choices=["api", "score_example"])
    compile_score = commands.add_parser("arrange", help="compile a score over an Airlathe project")
    compile_score.add_argument("project", type=Path)
    compile_score.add_argument("score", type=Path)
    compile_score.add_argument("--out", type=Path, help="new file beside PROJECT, default stdout")
    visits = commands.add_parser("route", help="resolve named visits to frame pairs")
    visits.add_argument("project", type=Path)
    visits.add_argument("regions", nargs="+", help="region names in play order")
    for p in [info, compile_score, visits]:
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
