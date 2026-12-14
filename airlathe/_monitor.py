"""Trusted insert worker. One configuration line, then duplex float32 PCM."""

import ctypes as C
import json
import os
import sys
from contextlib import ExitStack
from pathlib import Path


def _handle(pipe):
    if os.name == "nt":
        import msvcrt
        return msvcrt.get_osfhandle(pipe.fileno())
    return pipe.fileno()


def _serve(source, sink):
    import numpy as np
    from airlathe import _blocks, _native

    callback = C.CFUNCTYPE(C.c_int, C.c_uint32, C.c_size_t, C.c_size_t, C.c_void_p, C.c_size_t)
    run = _native.library()[0]._dll.airlathe_monitor_v1
    run.argtypes = [C.c_ssize_t, C.c_ssize_t, callback]
    run.restype = C.c_int
    blocks = {}
    error = None

    @callback
    def process(event, index, start, address, size):
        nonlocal error
        if error is not None:
            return 1
        try:
            raw = C.string_at(address, size)
            if event == 0:
                spec = json.loads(raw)
                block = _blocks.processor(spec["name"], spec["node"], Path(spec["root"]).resolve(),
                                          spec, width=spec["channels"])
                blocks[index] = stack.enter_context(block), spec["channels"]
            elif event == 4:
                block, channels = blocks[index]
                # Processors may retain inputs. Each read-only array owns a
                # private copy even after the Rust block has been reused.
                data = np.frombuffer(raw, np.float32).reshape(channels, -1)
                out, _ = block(start, start + data.shape[1], {"audio": data}, {"audio": data[:, :0]})
                out = np.ascontiguousarray(out, dtype=np.float32)
                if out.nbytes != size:
                    raise ValueError("invalid monitor output size")
                C.memmove(address, out.ctypes.data, size)
            else:
                raise ValueError(raw.decode())
        except BaseException as exc:
            error = exc
            return 1
        return 0

    with ExitStack() as stack:
        status = run(_handle(source), _handle(sink), process)
        if error is not None:
            raise error
        if status:
            raise RuntimeError("monitor worker failed")


def main():
    # Reserve the original pipes for PCM. A processor's print or a native
    # library writing directly to stdout must never enter the monitor signal.
    with os.fdopen(os.dup(0), "rb") as source, os.fdopen(os.dup(1), "wb") as sink:
        with open(os.devnull, "rb") as empty:
            os.dup2(empty.fileno(), 0)
        os.dup2(2, 1)
        if os.name == "nt":
            import msvcrt
            for std, fd in ((-10, 0), (-11, 1)):
                handle = C.c_void_p(msvcrt.get_osfhandle(fd))
                if not C.windll.kernel32.SetStdHandle(std, handle):
                    raise C.WinError()

        # Match the Batch worker's import order even outside this checkout.
        package = Path(__file__).resolve().parent
        sys.path.insert(0, str(package.parent))
        import airlathe
        if Path(airlathe.__file__).resolve().parent != package:
            raise ImportError("a different Airlathe installation was loaded at startup")
        if not os.environ.get("PYTHONSAFEPATH"):
            sys.path.insert(0, os.getcwd())
        from airlathe.worker import _legacy_imports
        _legacy_imports()
        _serve(source, sink)


if __name__ == "__main__":
    main()
