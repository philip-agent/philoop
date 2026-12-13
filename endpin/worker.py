"""One invocation per isolated job. Native plug-ins may write to stdout."""

import json
import os
import sys
from pathlib import Path


def main():
    job = Path(sys.argv[1])
    sys.stdin.buffer.read()
    # Pin this Endpin installation in sys.modules before making the working
    # directory first again for other imports, including processor helpers.
    package = Path(__file__).resolve().parent
    sys.path.insert(0, str(package.parent))
    from endpin.isolation import child_limits
    from endpin.project import canonical, sha
    if Path(sys.modules["endpin"].__file__).resolve().parent != package:
        raise ImportError("a different Endpin installation was loaded at startup")
    if not os.environ.get("PYTHONSAFEPATH"):
        sys.path.insert(0, os.getcwd())
    child_limits(int(sys.argv[2]))
    request = json.loads((job / "request.json").read_bytes())
    from endpin.engine import backend, execute
    action = request.pop("action")
    if action == "probe":
        path = request["path"]
        (job / "stage").write_text(f"probe {path}", encoding="utf8")
        result = backend(path).probe(**request)
        result.update(path=path, binary_sha256=sha(path))
    elif action == "preview":
        from endpin.incremental import _worker
        result = _worker(job, **request)
    else:
        result = execute(job, **request)
    (job / "result.json").write_bytes(canonical(result))


if __name__ == "__main__":
    main()
