"""One invocation per isolated job. Native plug-ins may write to stdout."""

import json
import sys
from pathlib import Path

from .isolation import child_limits
from .project import canonical, sha


def main():
    job = Path(sys.argv[1])
    sys.stdin.buffer.read()
    child_limits(int(sys.argv[2]))
    request = json.loads((job / "request.json").read_bytes())
    from .engine import backend, execute
    if request.pop("action") == "probe":
        path = request["path"]
        (job / "stage").write_text(f"probe {path}", encoding="utf8")
        result = backend(path).probe(**request)
        result.update(path=path, binary_sha256=sha(path))
    else:
        result = execute(job, **request)
    (job / "result.json").write_bytes(canonical(result))


if __name__ == "__main__":
    main()
