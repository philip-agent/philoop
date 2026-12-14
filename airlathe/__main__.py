"""Supply this Python installation to the shared Rust command line."""
import argparse
import json
import subprocess
import sys

from . import _native, describe, isolation
from .project import canonical


def _describe(args):
    # Callable signatures are Python-specific. Keep discovery usable before
    # the first build, even when the selected native backend is unavailable.
    info = describe()
    parser = argparse.ArgumentParser(prog="airlathe describe")
    parser.add_argument("--section", choices=sorted(info))
    parser.add_argument("--pretty", action="store_true")
    opts = parser.parse_args(args)
    print(json.dumps(info[opts.section] if opts.section else info, indent=2 if opts.pretty else None))


def main():
    args = sys.argv[1:]
    try:
        if args[:1] == ["describe"]:
            _describe(args[1:])
            return 0
        config = isolation.host()
        if args == ["--host-info"]:
            sys.stdout.buffer.write(canonical(config))
            return 0
        with subprocess.Popen([_native.WORKER, "--python-host", *args], stdin=subprocess.PIPE) as proc:
            try:
                proc.communicate(canonical(config))
            except KeyboardInterrupt:
                # The Live controller receives the console interrupt too. Let it
                # finish the dry take and emit its final report.
                proc.wait()
            return proc.returncode
    except Exception as exc:
        print(json.dumps(dict(error=type(exc).__name__, message=str(exc))), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
