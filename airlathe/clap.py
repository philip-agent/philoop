"""CLAP bindings. Only load trusted native code on the worker main thread."""
from pathlib import Path
import threading

import numpy as np

from . import _plugin


def _main_thread():
    if threading.current_thread() is not threading.main_thread():
        raise RuntimeError("Load CLAP on the worker main thread")


def probe(path: str, index: int = 0) -> dict:
    """Inspect a native module without activating its audio processor."""
    _main_thread()
    return _plugin.probe(dict(path=str(Path(path).resolve(strict=True)), index=index))


def process(path: str, index: int, audio: np.ndarray, rate: int,
            changes: list[tuple[int, int, float]], state: bytes | None
            ) -> tuple[np.ndarray, bytes | None]:
    """Render one effect with plain parameter values at absolute sample offsets."""
    _main_thread()
    request = dict(op="process", path=str(Path(path).resolve(strict=True)),
                   index=index, rate=rate, changes=_plugin.changes(changes))
    return _plugin.call(request, audio, state)
