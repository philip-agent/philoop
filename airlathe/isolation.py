"""Python host identity and interpreter configuration for the Rust supervisor."""

import sys
from pathlib import Path

from . import _native


class WorkerError(RuntimeError):
    """A job failed without publishing a successful run."""


def _settings():
    settings = dict(PYTHONHASHSEED="0", OPENBLAS_NUM_THREADS="1",
                    OMP_NUM_THREADS="1", MKL_NUM_THREADS="1", PYTHONUTF8="1")
    # Worker bootstrap always uses -P. Preserve the caller's own safe-path policy.
    if sys.flags.safe_path:
        settings["PYTHONSAFEPATH"] = "1"
    return settings


def host(timeout=120, memory_mb=2048):
    """Describe this Python installation. Rust selects and limits each worker."""
    from . import engine, transport, vst3

    return dict(environment=engine.environment(), _host=dict(
        python=sys.executable, script=str(Path(__file__).resolve().with_name("worker.py")),
        env=_settings(), binary=str(_native.WORKER), patch_binary=str(transport.BINARY),
        timeout=timeout, memory_mb=memory_mb, vst3=str(vst3._DLL)))
