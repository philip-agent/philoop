"""Isolated interpreter entry for custom Python nodes inside the sandbox."""
import json
import sys
from pathlib import Path


if __name__ == "__main__":
    job = Path(sys.argv[1])
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from airlathe.worker import _legacy_imports
    from airlathe._native import invoke
    from airlathe.engine import processor

    _legacy_imports()
    invoke(json.loads((job / "request.json").read_bytes()), processor)
