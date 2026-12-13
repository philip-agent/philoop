"""Work directly with Endpin, or prepare a local request for a coding agent."""

import argparse
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

import endpin as ep

from . import _task, handoff, preview_region


def _preview(project, region, wav):
    if wav.exists() or wav.is_symlink():
        raise FileExistsError(f"choose a new WAV name: {wav}")
    clip = preview_region(project, region)
    # Export to a private file first. Opening the destination exclusively also
    # protects against another preview finishing while this one was rendering.
    with tempfile.TemporaryDirectory() as folder:
        source = Path(folder) / "clip.wav"
        clip.export(source)
        with source.open("rb") as audio, wav.open("xb") as dest:
            shutil.copyfileobj(audio, dest)
    return {"wav": str(wav)}


def main(argv=None):
    parser = argparse.ArgumentParser(prog="roomful", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("describe", help="show Endpin's production API")
    route = commands.add_parser("route", help="show the frame range for each visit")
    route.add_argument("project")
    route.add_argument("regions", nargs="+", metavar="region")
    preview = commands.add_parser("preview", help="export a trusted project's region to a new WAV")
    preview.add_argument("project")
    preview.add_argument("region")
    preview.add_argument("--wav", type=Path, required=True)
    play = commands.add_parser("play", help="play a WAV on the default audio device")
    play.add_argument("wav")
    request = commands.add_parser("handoff", help="save a local request without contacting an agent")
    ask = commands.add_parser("ask", help="run a chosen harness in a trusted song folder")
    for command in [request, ask]:
        command.add_argument("project")
        command.add_argument("request")
        command.add_argument("--region")
    request.add_argument("--out", required=True, help="new JSON file beside the project")
    ask.add_argument("--agent", required=True, nargs=argparse.REMAINDER,
                     help="command and arguments, last on the line. Receives UTF-8 JSON via stdin")
    args = parser.parse_args(argv)
    try:
        if args.command == "describe":
            result = ep.describe()
        elif args.command == "route":
            result = ep.route(ep.load(args.project), args.regions)
        elif args.command == "preview":
            result = _preview(args.project, args.region, args.wav)
        elif args.command == "play":
            result = ep.play(args.wav)
        elif args.command == "ask":
            if not args.agent:
                parser.error("--agent needs a command")
            path = Path(args.project).resolve()
            task = _task(path, args.request, args.region)
            # Only the caller selects the executable. Project and request
            # content travels as data, never as command-line arguments.
            data = (json.dumps(task, ensure_ascii=False) + "\n").encode("utf-8")
            subprocess.run(args.agent, cwd=path.parent, input=data, check=True)
            return
        else:
            path = handoff(args.project, args.request, region=args.region, out=args.out)
            result = {"handoff": str(path)}
        print(json.dumps(result, indent=2))
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode) from None
    except (OSError, ValueError, RuntimeError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
