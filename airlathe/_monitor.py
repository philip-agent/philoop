"""Trusted insert worker. One configuration line, then duplex float32 PCM."""

import json
import os
import sys
from contextlib import ExitStack
from pathlib import Path


def _prepare(stack, config):
    from airlathe import _blocks, clap
    from airlathe.audio import planar
    from airlathe.engine import Context, plugin_changes
    from airlathe.monitor import monitor_project, pin_effects
    from airlathe.project import _input, dependencies

    root = Path(config["root"]).resolve(strict=True)
    project = monitor_project(config)
    pin_effects(config["chain"])  # Verify the controller's digest in this process.
    channels, frames, rate = config["channels"], project["frames"], project["rate"]
    steps = []
    for name, node in project["nodes"].items():
        if name == "dry":
            continue
        for filename in dependencies(node):
            _input(root, filename)
        if node["op"] == "python":
            block = stack.enter_context(_blocks.processor(name, node, root, project, width=channels))

            def step(a, b, data, process=block):
                # Don't freeze an upstream processor's reusable scratch allocation.
                data = data.view()
                data.flags.writeable = False
                out, _ = process(a, b, {"audio": data}, {"audio": data[:, :0]})
                return out
        else:
            c = Context(name, node, {}, root, rate, frames, 0)
            state = c.files["state"].read_bytes() if "state" in c.files else None
            effect = stack.enter_context(clap._stream(
                node["path"], node.get("index", 0), channels, frames, rate, plugin_changes(c), state))

            def step(a, b, data, process=effect):
                return planar(process(data))
        steps.append(step)
    return steps


def _serve(source, sink):
    import numpy as np

    config = json.loads(source.readline())
    frames, channels = config["frames"], config["channels"]
    with ExitStack() as stack:
        steps = _prepare(stack, config)
        sink.write(b"ready\n")
        sink.flush()
        for a in range(0, frames, 512):
            b = min(frames, a + 512)
            size = (b - a) * channels * 4
            raw = source.read(size)
            if not raw:  # The transport can stop early.
                return
            if len(raw) != size:
                raise ValueError("incomplete monitor input block")
            data = np.frombuffer(raw, "<f4").reshape(-1, channels).T.copy()
            if not np.isfinite(data).all():
                raise ValueError("nonfinite monitor input")
            for step in steps:
                data = step(a, b, data)
            sink.write(data.T.tobytes())
            sink.flush()


def main():
    # Reserve the original pipes for PCM. A processor's print or a native
    # library writing directly to stdout must never enter the monitor signal.
    with os.fdopen(os.dup(0), "rb") as source, os.fdopen(os.dup(1), "wb") as sink:
        with open(os.devnull, "rb") as empty:
            os.dup2(empty.fileno(), 0)
        os.dup2(2, 1)
        if os.name == "nt":
            import ctypes
            import msvcrt
            for std, fd in ((-10, 0), (-11, 1)):
                handle = ctypes.c_void_p(msvcrt.get_osfhandle(fd))
                if not ctypes.windll.kernel32.SetStdHandle(std, handle):
                    raise ctypes.WinError()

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
