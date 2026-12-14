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
    from airlathe.project import canonical
    if Path(sys.modules["airlathe"].__file__).resolve().parent != package:
        raise ImportError("a different Airlathe installation was loaded at startup")
    if not os.environ.get("PYTHONSAFEPATH"):
        sys.path.insert(0, os.getcwd())
    if os.name == "nt":
        import ctypes
        ctypes.windll.kernel32.SetErrorMode(0x8003)
    request = json.loads((job / "request.json").read_bytes())
    from airlathe._native import invoke
    from airlathe.engine import environment, processor
    _legacy_imports()
    if Path(request["job"]) != job or request["action"] not in ("render", "preview"):
        raise ValueError("invalid processor worker request")
    actual = environment()
    if any(actual.get(k) != v for k, v in request["environment"].items() if k != "patch_sha256"):
        raise RuntimeError("processor environment changed during startup")
    (job / "stage").write_text("snapshot", encoding="utf8")
    result = invoke(request, processor)
    (job / "result.json").write_bytes(canonical(dict(result=result)))


if __name__ == "__main__":
    main()
