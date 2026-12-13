"""Block throughput, synthetic monitoring and asynchronous capture checks."""
import ctypes as C
import hashlib
import json
import multiprocessing as mp
import sys
import threading
import time
from contextlib import contextmanager
from pathlib import Path

import numpy as np

from build import BACKENDS, NATIVE

RATE = 48000
U, P = C.c_uint32, C.c_void_p
ARGS = [U, U, U, P, P, P, P]
CALLBACK = C.CFUNCTYPE(None, *ARGS)
VARIANTS = (*BACKENDS, "python_to_rust")


class Test:
    def __init__(self, folder, frames):
        self.folder = folder
        self.frames = frames
        rng = np.random.default_rng(774)
        self.src = rng.uniform(-.6, .6, (16, frames)).astype(np.float32)
        self.gain = rng.uniform(.02, .16, (16, frames)).astype(np.float32)
        self.out = np.zeros((2, frames), np.float32)
        self.state = np.zeros(32, np.float32)
        self.scratch = np.zeros_like(self.src)
        self.tmp = np.zeros(16, np.float32)
        self.a, self.b = np.float32(.12), np.float32(.35)
        self.kernels = {}
        for backend in NATIVE:
            fn = C.CDLL(str(folder / f"{backend}_dsp.dll")).process
            fn.argtypes, fn.restype = ARGS, None
            self.kernels[backend] = fn
        self.kernels["numpy"] = CALLBACK(self.numpy)
        self.kernels["python_to_rust"] = CALLBACK(self.forward)
        self.drive = C.CDLL(str(folder / "host.dll")).drive
        self.drive.argtypes = [P, U, U, U, P, P, P, P, P, U, U, C.c_wchar_p]
        self.drive.restype = C.c_int
        self.errors = []
        self.ref = {}
        for kind in (0, 1):
            self.state.fill(0)
            self.numpy(kind, frames, frames, self.src.ctypes.data, None, None, None)
            self.ref[kind] = self.out.copy(), self.state.copy()
        self.check()

    def check(self):
        if self.errors:
            raise self.errors[0]

    def forward(self, *args):
        try:
            self.kernels["rust"](*args)
        except BaseException as exc:
            self.errors.append(exc)

    def numpy(self, kind, n, stride, addr, *_):
        # Views over preallocated storage. Cross-channel vectorization keeps
        # the recurrence in exactly the same float32 arithmetic as native.
        try:
            start = (addr - self.src.ctypes.data) // 4
            sl = slice(start, start + n)
            buf = self.scratch[:, sl]
            if kind == 0:
                np.multiply(self.src[:, sl], self.gain[:, sl], out=buf)
            else:
                x, g = self.src[:, sl], self.gain[:, sl]
                low, smooth = self.state[::2], self.state[1::2]
                t, a, b = self.tmp, self.a, self.b
                for i in range(n):
                    np.subtract(x[:, i], low, out=t)
                    t *= a
                    low += t
                    np.subtract(x[:, i], low, out=t)
                    t -= smooth
                    t *= b
                    smooth += t
                    np.multiply(smooth, g[:, i], out=buf[:, i])
            y = self.out[:, sl]
            y.fill(0)
            for ch in range(16):
                y[ch % 2] += buf[ch]
        except BaseException as exc:
            self.errors.append(exc)  # ctypes callbacks cannot propagate exceptions

    def run(self, name, kind, block, paced=False, stall_ms=0, busy="idle"):
        cap = 6144 // block if paced else 0
        raw = self.folder / "take.f32"
        self.state.fill(0)
        self.out.fill(np.nan)
        log = np.zeros(((self.frames + block - 1) // block, 3), np.float64)
        args = (self.kernels[name], kind, self.frames, block, self.src.ctypes.data,
                self.gain.ctypes.data, self.out.ctypes.data, self.state.ctypes.data,
                log.ctypes.data, cap, stall_ms, str(raw))
        with script_load(busy):
            start = time.perf_counter_ns()
            code = self.drive(*args)
            wall = time.perf_counter_ns() - start
        self.check()
        if code:
            raise OSError(f"host error {code}")
        audio, state = self.ref[kind]
        if self.out.tobytes() != audio.tobytes() or self.state.tobytes() != state.tobytes():
            raise AssertionError((name, kind, block, "output or state changed"))
        if not paced:
            return wall / 1e6, log[:self.frames//block, 0]

        # A gap must be explicit. Check every byte, all channels, and the partial tail.
        dry = np.fromfile(raw, dtype="<f4").reshape(-1, 16)
        expected = self.src.T.copy()
        gaps = []
        for i in np.flatnonzero(log[:, 2] == 0):
            a, b = int(i) * block, min((int(i) + 1) * block, self.frames)
            expected[a:b] = 0
            if gaps and gaps[-1][1] == a:
                gaps[-1][1] = b
            else:
                gaps.append([a, b])
        if dry.tobytes() != expected.tobytes():
            raise AssertionError("recording does not match the drop log")
        if stall_ms == 250 and (not gaps or gaps[-1][1] == self.frames):
            raise AssertionError("overload did not exercise overflow and recovery")
        service, late, fill = log[:self.frames//block].T
        period = 1e9 * block / RATE
        return dict(backend=name, block=block, busy=busy, stall_ms=stall_ms, ring_slots=cap,
                    max_queued=int(max(fill)), frames=self.frames, blocks=len(service),
                    service_us=stats(service / 1000), late_start_us=stats(late / 1000),
                    over_budget=int(sum(service > period)), start_delayed_period=int(sum(late >= period)),
                    late_finish=int(sum(late + service > period)), missing_frames=sum(b-a for a,b in gaps),
                    gaps=gaps, pcm_sha256=hashlib.sha256(dry.tobytes()).hexdigest())


def stats(values):
    return dict(zip(("p50", "p99", "p999", "worst"),
                    np.percentile(values, [50, 99, 99.9, 100]).tolist()))


def editing_script(done, ready):
    ready.set()
    while not done.is_set():
        until = time.perf_counter() + .003
        while time.perf_counter() < until:
            pass
        done.wait(.007)


@contextmanager
def script_load(mode):
    # The shared-interpreter case is deliberate interference. Airlathe normally
    # renders in a separate process. Use the same duty cycle in both cases.
    if mode == "idle":
        yield
        return
    group, launch = (mp, mp.Process) if mode == "process" else (threading, threading.Thread)
    done, ready = group.Event(), group.Event()
    task = launch(target=editing_script, args=(done, ready))
    task.start()
    try:
        if not ready.wait(15):
            raise RuntimeError("script did not start")
        yield
    finally:
        done.set()
        task.join()


def speed(folder, repeats):
    test = Test(folder, RATE + 37)
    rows = []
    for kind in (0, 1):
        for block in (64, 128, 256, test.frames):
            times = {name: [] for name in VARIANTS}
            samples = {name: [] for name in VARIANTS}
            for i in range(-1, repeats):
                k = max(i, 0) % len(VARIANTS)
                for name in VARIANTS[k:] + VARIANTS[:k]:
                    wall, service = test.run(name, kind, block)
                    if i >= 0:
                        times[name].append(wall)
                        samples[name].append(service)
            for name in VARIANTS:
                data = np.concatenate(samples[name])
                rows.append(dict(backend=name, workload=("mix", "monitor")[kind],
                                 frames=test.frames, block=block, elapsed_ms=times[name],
                                 blocks=len(data), service_us=stats(data / 1000)))
            print("speed", kind, block, {k: round(float(np.median(v)), 3)
                                        for k, v in times.items()}, flush=True)
    return rows


def capture(folder, repeats):
    test = Test(folder, RATE*2 + 37)
    rows = []
    for i in range(repeats):
        for block, stall, busy in ((64, 0, "idle"), (128, 0, "idle"), (128, 40, "idle"),
                                   (128, 0, "thread"), (128, 0, "process")):
            k = i % len(VARIANTS)
            for name in VARIANTS[k:] + VARIANTS[:k]:
                row = test.run(name, 1, block, True, stall, busy)
                rows.append(dict(trial=i+1, **row))
                if not (folder / "reference.f32").exists() and not row["gaps"]:
                    (folder / "take.f32").rename(folder / "reference.f32")
                print("capture", i, block, stall, busy, name, row["late_finish"],
                      "late,", row["missing_frames"], "lost frames", flush=True)
    # Same C++ recording path for every kernel. Exercise its failure mode once.
    rows.append(dict(trial=1, **test.run("rust", 1, 128, True, 250)))
    return rows


if __name__ == "__main__":
    # Run separately so Windows unloads all the DLLs before temporary cleanup.
    path = Path(sys.argv[1])
    result = dict(speed=speed(path, int(sys.argv[2])), capture=capture(path, int(sys.argv[3])))
    (path / "blocks.json").write_text(json.dumps(result), encoding="utf8")
