"""One invocation per isolated job. Native plug-ins may write to stdout."""

import json
import os
import sys
from pathlib import Path


def _legacy_imports():
    """Reserve the old runtime name only in disposable v1 processor workers."""
    import airlathe
    from airlathe import audio, engine, midi, network

    # Keep class identity intact even when a helper uses the new spelling.
    sys.modules.update({"endpin": airlathe, "endpin.engine": engine, "endpin.audio": audio,
                        "endpin.midi": midi, "endpin.network": network})


def main():
    job = Path(sys.argv[1])
    sys.stdin.buffer.read()
    # Pin this Airlathe installation in sys.modules before making the working
    # directory first again for other imports, including processor helpers.
    package = Path(__file__).resolve().parent
    sys.path.insert(0, str(package.parent))
    from airlathe.isolation import child_limits
    from airlathe.project import canonical, sha
    if Path(sys.modules["airlathe"].__file__).resolve().parent != package:
        raise ImportError("a different Airlathe installation was loaded at startup")
    if not os.environ.get("PYTHONSAFEPATH"):
        sys.path.insert(0, os.getcwd())
    child_limits(int(sys.argv[2]))
    request = json.loads((job / "request.json").read_bytes())
    from airlathe.engine import backend
    from airlathe._native import execute
    action = request.pop("action")
    if action == "probe":
        path = request["path"]
        (job / "stage").write_text(f"probe {path}", encoding="utf8")
        result = backend(path).probe(**request)
        result.update(path=path, binary_sha256=sha(path))
    else:
        _legacy_imports()
        result = execute(job, action, **request)
    (job / "result.json").write_bytes(canonical(result))


if __name__ == "__main__":
    main()
