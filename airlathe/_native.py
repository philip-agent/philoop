"""Synchronous bindings for the shared Rust Batch engine."""
import ctypes as C
import json
from functools import lru_cache

from . import _mix
from .project import canonical, sha


_CALLBACK = C.CFUNCTYPE(C.c_int, C.c_uint32, C.c_void_p, C.c_size_t)


@lru_cache(maxsize=1)
def library():
    path = _mix.LIBRARY
    if not path.is_file():
        _mix.backend()  # Preserve the explicit AIRLATHE_MIX=rust diagnostic.
        raise FileNotFoundError("build Airlathe with cargo build --manifest-path core/Cargo.toml "
                                "--release --locked or install a platform wheel")
    before = sha(path)
    fn = C.CDLL(str(path)).airlathe_batch_v1
    fn.argtypes = [C.c_char_p, C.c_size_t, _CALLBACK]
    fn.restype = C.c_int
    if sha(path) != before:
        raise RuntimeError("airlathe-core changed while loading, retry the render")
    return fn, before


def invoke(request, processor=None):
    """The callback runs on this thread, only inside the existing limited worker."""
    fn, _ = library()
    result = error = None

    @_CALLBACK
    def receive(event, address, length):
        nonlocal result, error
        if error is not None:
            return 1
        try:
            data = C.string_at(address, length)
            if event == 0:
                result = json.loads(data)
            elif event == 2 and processor is not None:
                processor(json.loads(data))
            elif event == 3:
                raise FileNotFoundError(data.decode())
            else:
                raise ValueError(data.decode())
        except BaseException as exc:
            # Never unwind a Python exception across the C ABI.
            error = exc
            return 1
        return 0

    raw = canonical(request)
    status = fn(raw, len(raw), receive)
    if error is not None:
        raise error
    if status or result is None:
        raise RuntimeError("native Batch call failed")
    return result


def environment(project, order):
    from . import engine, transport
    env = engine.environment()
    if any(project["nodes"][name]["op"] == "patch" for name in order):
        env["patch_sha256"] = sha(transport._binary())
    return env


def execute(job, action, project, targets, **options):
    from .engine import processor
    from .vst3 import _DLL
    from .project import validate

    (job / "stage").write_text("snapshot", encoding="utf8")
    order = validate(project, targets)
    request = dict(options, action=action, vst3=str(_DLL), project=project, targets=targets, job=str(job),
                   environment=environment(project, order))
    return invoke(request, processor)
