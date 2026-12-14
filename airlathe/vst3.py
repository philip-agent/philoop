"""Windows x64 VST3 bindings. Only call from a trusted disposable worker."""
import platform
import sys
from pathlib import Path

import numpy as np

from . import _plugin
from .project import sha

_DLL = Path(__file__).resolve().parents[1] / "native" / "airlathe_vst3.dll"


def available() -> bool:
    """Report local build presence without loading any plugin."""
    return (platform.system() == "Windows" and sys.maxsize > 2**32
            and platform.machine().lower() in ("amd64", "x86_64") and _DLL.is_file())


def _request(path, index):
    if not available():
        raise RuntimeError("VST3 needs Windows x64 and the native adapter. See docs/vst3.md")
    path = Path(path).resolve(strict=True)
    if path.is_dir():
        path = path / "Contents" / "x86_64-win" / path.name
    if not path.is_file() or path.suffix.lower() != ".vst3":
        raise ValueError(f"Expected a Windows x64 .vst3 binary at {path}")
    return dict(path=str(path), index=index, vst3=str(_DLL), environment={"vst3_sha256": sha(_DLL)})


def probe(path: str, index: int = 0) -> dict:
    """Inspect one audio class, using normalized VST3 units for all values."""
    return _plugin.probe(_request(path, index))


def process(path: str, index: int, audio: np.ndarray, rate: int,
            changes: list[tuple[int, int, float]], state: bytes | None
            ) -> tuple[np.ndarray, bytes | None]:
    """Render a matching-bus effect with steps and return its final component state."""
    request = dict(_request(path, index), op="process", rate=rate, changes=_plugin.changes(changes))
    return _plugin.call(request, audio, state)
