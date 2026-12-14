"""Structured CLI. Every successful command returns one JSON document."""

import argparse
import json
import sys
from pathlib import Path

from . import (batch, collect, describe, inspect_project, inventory, load, open_run, plan,
               preview, probe, render, sandbox, scan, validate)
from .transport import devices, perform, play, record, rehearse


def _graph_options(parser, *, required=False):
    if required:
        parser.add_argument("graph", metavar="GRAPH", help="Live graph JSON file")
    else:
        parser.add_argument("--graph", metavar="FILE", help="Live graph JSON replacing gain controls")
    parser.add_argument("--tap", dest="taps", action="append", metavar="NAME",
                        help="tap a Live graph signal, repeat for multiple signals")


def cli():
    parser = argparse.ArgumentParser(prog="airlathe", description=__doc__)
    commands = parser.add_subparsers(dest="op", required=True)
    p = commands.add_parser("describe", help="project schema and callable signatures")
    p.add_argument("--section", choices=["api", "schema", "context", "plugins", "run",
                                        "example", "example_files", "transport", "execution", "live",
                                        "storage", "policies"])
    p.add_argument("--pretty", action="store_true", help="indent JSON for terminal reading")
    commands.add_parser("devices", help="list local audio devices without opening streams")
    p = commands.add_parser("perform", help="play a Live graph on a physical output without capture")
    _graph_options(p, required=True)
    p.add_argument("--frames", type=int, required=True, help="maximum output frames")
    p.add_argument("--rate", type=int, default=48000)
    p.add_argument("--output-device")
    p.add_argument("--output-channels", type=int, default=2)
    p = commands.add_parser("play", help="play a WAV on a physical audio device")
    p.add_argument("wav")
    p.add_argument("--output-device")
    p.add_argument("--output-channels", type=int, default=2)
    p.add_argument("--gain", type=float, default=1.0)
    _graph_options(p)
    for op in ("record", "rehearse"):
        live = op == "record"
        p = commands.add_parser(op, help="record hardware input to a new WAV" if live else
                                "test recording with WAV input and no device access")
        if live:
            p.add_argument("--input-device")
            p.add_argument("--output-device")
            p.add_argument("--channels", type=int, default=2)
            p.add_argument("--frames", type=int, required=True, help="maximum input frames")
            p.add_argument("--rate", type=int, default=48000)
        else:
            p.add_argument("source")
            p.add_argument("--monitor-file", help="monitor WAV destination, required with --graph")
            p.add_argument("--paced", action="store_true")
        p.add_argument("take")
        _graph_options(p)
        p.add_argument("--backing")
        p.add_argument("--output-channels", type=int, default=2)
        p.add_argument("--monitor-gain", type=float, default=0.0 if live else None)
        p.add_argument("--backing-gain", type=float, default=1.0)
        p.add_argument("--block", type=int, default=256, help="frames per recording queue slot")
        p.add_argument("--slots", type=int, default=128)
    p = commands.add_parser("check", help="validate routing and events without executing")
    p.add_argument("project")
    p = commands.add_parser("inspect", help="list declared dependencies and code without opening them")
    p.add_argument("project")
    p.add_argument("--target", dest="targets", action="append")
    p = commands.add_parser("sandbox", help="preview in a restricted local Linux container")
    p.add_argument("project")
    p.add_argument("--image", help="trusted local Docker image ID, defaults to AIRLATHE_SANDBOX_IMAGE")
    p.add_argument("--target", dest="targets", action="append")
    p.add_argument("--start", type=int)
    p.add_argument("--stop", type=int)
    p.add_argument("--timeout", type=float, default=120)
    p.add_argument("--memory-mb", type=int, default=2048)
    p.add_argument("--wav", help="export the first target to a caller-selected WAV")
    for op, help_text in (("inventory", "inspect immutable storage and budget"),
                          ("collect", "plan orphan removal, dry run unless --apply")):
        p = commands.add_parser(op, help=help_text)
        p.add_argument("--store", default=".airlathe")
        p.add_argument("--budget-bytes", type=int, help="report excess bytes without automatic eviction")
        if op == "collect":
            p.add_argument("--retire", action="append", default=[], metavar="MANIFEST",
                           help="retire a named run, repeatable")
            p.add_argument("--apply", action="store_true", help="remove selected runs and unreachable data")
    p = commands.add_parser("verify", help="verify a committed run from its manifest")
    p.add_argument("manifest")
    p = commands.add_parser("checkout", help="recover editable sources to a new directory")
    p.add_argument("manifest")
    p.add_argument("directory")
    p = commands.add_parser("scan", help="find CLAP and VST3 files without loading")
    p.add_argument("dirs", nargs="*")
    p = commands.add_parser("probe", help="inspect a plugin in a worker")
    p.add_argument("plugin")
    p.add_argument("--index", type=int, default=0)
    p.add_argument("--timeout", type=float, default=15)
    p.add_argument("--memory-mb", type=int, default=2048)
    for name, hint in [("plan", "predict work and cache reuse without executing processors"),
                       ("preview", "execute a trusted project over one or more frame ranges"),
                       ("render", "commit a trusted project"),
                       ("batch", "render trusted project paths in parallel")]:
        p = commands.add_parser(name, help=hint)
        if name == "batch":
            p.add_argument("projects", nargs="+")
            p.add_argument("--jobs", type=int, default=2)
        else:
            p.add_argument("project")
        if name in ("plan", "preview", "render"):
            p.add_argument("--base", help="prior run manifest for change analysis and checkpoint reuse")
        if name != "plan":
            p.add_argument("--timeout", type=float, default=120)
            p.add_argument("--memory-mb", type=int, default=2048)
        if name == "render":
            p.add_argument("--wav", help="export first target as float WAV")
        if name == "preview":
            p.add_argument("--wav", action="append", help="export first target, one path per window")
        if name in ("plan", "preview"):
            p.add_argument("--start", type=int, help="first project frame")
            p.add_argument("--stop", type=int, help="exclusive end frame")
            p.add_argument("--window", dest="windows", type=int, nargs=2, action="append",
                           metavar=("START", "STOP"), help="repeat in place of --start and --stop")
            p.add_argument("--pretty", action="store_true", help="indent JSON for terminal reading")
        p.add_argument("--retain", choices=["targets", "metrics"] if name == "preview" else
                       ["all", "targets", "metrics"], default=argparse.SUPPRESS,
                       help="keep all audio for runs or target audio for previews by default")
        p.add_argument("--target", dest="targets", action="append", help="output node ID, repeatable")
        p.add_argument("--fresh", action="store_true", help="bypass cache for all dependencies")
        p.add_argument("--store", default=".airlathe")
    p = commands.add_parser("export", help="write a signal from a previous run")
    p.add_argument("manifest")
    p.add_argument("wav")
    p.add_argument("--node")
    p.add_argument("--pcm16", action="store_true")
    p = commands.add_parser("analyze", help="measure a WAV")
    p.add_argument("wav")
    p = commands.add_parser("compare", help="strict, sample-aligned WAV null test")
    p.add_argument("left")
    p.add_argument("right")
    return parser


def summary(run):
    return dict(manifest=str(run.path), project=str(run.project), **run.manifest)


def dispatch(args):
    op = args.pop("op")
    args.pop("pretty", None)
    if op == "describe":
        info = describe()
        return info[args["section"]] if args["section"] else info
    if op == "devices":
        return devices()
    if op in ("perform", "play", "record", "rehearse"):
        if args.get("graph") is not None:
            args["graph"] = json.loads(Path(args["graph"]).read_bytes())
            if not isinstance(args["graph"], dict):
                raise ValueError("expected a Live graph JSON object")
        return {"perform": perform, "play": play, "record": record, "rehearse": rehearse}[op](**args)
    if op == "check":
        return {"order": validate(load(args["project"]))}
    if op == "inspect":
        return inspect_project(**args)
    if op == "inventory":
        return inventory(**args)
    if op == "collect":
        return collect(**args)
    if op == "sandbox":
        wav = args.pop("wav")
        result = sandbox(**args)
        if wav is not None:
            result.export(wav)
        return result.manifest
    if op == "scan":
        return scan(*args["dirs"])
    if op == "verify":
        return {"verified": open_run(args["manifest"]).verify()}
    if op == "checkout":
        return {"project": str(open_run(args["manifest"]).checkout(args["directory"]))}
    if op == "probe":
        return probe(args.pop("plugin"), **args)
    if op == "plan":
        return plan(**args)
    if op == "batch":
        return [summary(run) for run in batch(**args)]
    if op in ("render", "preview"):
        wav = args.pop("wav")
        if wav is not None and args.get("retain") == "metrics":
            raise ValueError("--wav requires retained audio, remove --retain metrics")
        if op == "preview":
            windows = args["windows"]
            if wav and len(wav) != (len(windows) if windows else 1):
                raise ValueError("provide one --wav per window")
            if wav and len({Path(path).resolve() for path in wav}) != len(wav):
                raise ValueError("use a different --wav path for each window")
            result = preview(**args)
            if wav:
                for clip, path in zip(result if windows else [result], wav, strict=True):
                    clip.export(path)
            return result.manifest
        run = render(**args)
        if wav is not None:
            run.export(wav)
        return summary(run)
    if op == "export":
        run = open_run(args["manifest"])
        return dict(wav=str(run.export(args["wav"], args["node"], pcm16=args["pcm16"])))
    from . import audio
    if op == "analyze":
        rate, a = audio.read(args["wav"])
        return audio.analyze(a, rate)
    rate, a = audio.read(args["left"])
    other, b = audio.read(args["right"])
    if rate != other:
        raise ValueError("sample rates differ")
    return audio.compare(a, b)


def main():
    args = cli().parse_args()
    try:
        indent = 2 if getattr(args, "pretty", False) else None
        print(json.dumps(dispatch(vars(args)), allow_nan=False, indent=indent))
    except Exception as exc:
        print(json.dumps(dict(error=type(exc).__name__, message=str(exc))), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
