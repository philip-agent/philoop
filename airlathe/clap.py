"""Small CLAP 1.x offline effect host. Only load this in a disposable worker.

ABI reference: https://github.com/free-audio/clap/tree/main/include/clap
Native code runs in the caller's process. The worker owns the main thread,
which also serves as the symbolic audio thread during serial processing.
"""
from __future__ import annotations

import ctypes as C
import io
import threading
from contextlib import contextmanager
from pathlib import Path

import numpy as np


_BLOCK = 512
_MAX_STATE = 64 << 20
_PARAM_VALUE = 5
_READONLY = 1 << 3
_STEPPED = 1

# Only the prefix of each read-only native table that we use is declared.
Ptr, Str, UInt, Bool = C.c_void_p, C.c_char_p, C.c_uint32, C.c_bool
Fn, Real = C.CFUNCTYPE, C.c_double
Version = UInt * 3
Action = Fn(None, Ptr)
Extension = Fn(Ptr, Ptr, Str)


class Entry(C.Structure):
    _fields_ = [
        ("version", Version), ("init", Fn(Bool, Str)),
        ("deinit", Fn(None)), ("factory", Fn(Ptr, Str)),
    ]


class Factory(C.Structure):
    _fields_ = [
        ("count", Fn(UInt, Ptr)), ("descriptor", Fn(Ptr, Ptr, UInt)),
        ("create", Fn(Ptr, Ptr, Ptr, Str)),
    ]


class Descriptor(C.Structure):
    _fields_ = [
        ("abi", Version), ("id", Str), ("name", Str), ("vendor", Str),
        ("url", Str), ("manual", Str), ("support", Str), ("version", Str),
    ]


class Host(C.Structure):
    _fields_ = [
        ("version", Version), ("data", Ptr), ("name", Str), ("vendor", Str),
        ("url", Str), ("release", Str), ("extension", Extension),
        ("restart", Action), ("wake", Action), ("callback", Action),
    ]


class Plugin(C.Structure):
    _fields_ = [
        ("desc", Ptr), ("data", Ptr), ("init", Fn(Bool, Ptr)),
        ("destroy", Action), ("activate", Fn(Bool, Ptr, Real, UInt, UInt)),
        ("deactivate", Action), ("start", Fn(Bool, Ptr)), ("stop", Action),
        ("reset", Action), ("process", Fn(C.c_int32, Ptr, Ptr)),
        ("extension", Extension), ("on_main_thread", Action),
    ]

    def ext(self, key, table):
        address = self.extension(C.byref(self), key)
        return table.from_address(address) if address else None


class Port(C.Structure):
    _fields_ = [
        ("id", UInt), ("name", C.c_char * 256), ("flags", UInt),
        ("channels", UInt), ("kind", Str), ("pair", UInt),
    ]


class Ports(C.Structure):
    _fields_ = [("count", Fn(UInt, Ptr, Bool)), ("get", Fn(Bool, Ptr, UInt, Bool, Ptr))]


class Param(C.Structure):
    _fields_ = [
        ("id", UInt), ("flags", UInt), ("cookie", Ptr),
        ("name", C.c_char * 256), ("module", C.c_char * 1024),
        ("low", Real), ("high", Real), ("default", Real),
    ]


class Params(C.Structure):
    _fields_ = [
        ("count", Fn(UInt, Ptr)), ("info", Fn(Bool, Ptr, UInt, Ptr)),
        ("value", Fn(Bool, Ptr, UInt, Ptr)),
    ]


class Render(C.Structure):
    _fields_ = [("hard_realtime", Fn(Bool, Ptr)), ("set", Fn(Bool, Ptr, C.c_int32))]


class State(C.Structure):
    _fields_ = [("save", Fn(Bool, Ptr, Ptr)), ("load", Fn(Bool, Ptr, Ptr))]


Transfer = Fn(C.c_int64, Ptr, Ptr, C.c_uint64)


class Stream(C.Structure):
    _fields_ = [("ctx", Ptr), ("transfer", Transfer)]


class Change(C.Structure):
    _fields_ = [
        ("size", UInt), ("time", UInt), ("space", C.c_uint16),
        ("type", C.c_uint16), ("flags", UInt),
        ("id", UInt), ("cookie", Ptr), ("note", C.c_int32),
        ("port", C.c_int16), ("channel", C.c_int16), ("key", C.c_int16),
        ("value", Real),
    ]


class InputEvents(C.Structure):
    _fields_ = [("ctx", Ptr), ("size", Fn(UInt, Ptr)), ("get", Fn(Ptr, Ptr, UInt))]


class OutputEvents(C.Structure):
    _fields_ = [("ctx", Ptr), ("push", Fn(Bool, Ptr, Ptr))]


class Buffer(C.Structure):
    _fields_ = [
        ("planes", C.POINTER(Ptr)), ("double_planes", Ptr),
        ("channels", UInt), ("latency", UInt), ("constant", C.c_uint64),
    ]

    @classmethod
    def at(cls, array, offset):
        planes = (Ptr * len(array))(*(row.ctypes.data + offset * 4 for row in array))
        return cls(planes, None, len(array), 0, 0)


class Process(C.Structure):
    _fields_ = [
        ("time", C.c_int64), ("frames", UInt), ("transport", Ptr),
        ("inputs", C.POINTER(Buffer)), ("outputs", C.POINTER(Buffer)),
        ("n_in", UInt), ("n_out", UInt),
        ("events", C.POINTER(InputEvents)), ("out_events", C.POINTER(OutputEvents)),
    ]


def _text(raw):
    return (raw or b"").decode("utf-8", errors="replace")


@contextmanager
def _open(path, index):
    if threading.current_thread() is not threading.main_thread():
        raise RuntimeError("Load CLAP on the worker main thread")
    path = Path(path).resolve(strict=True)
    lib = C.CDLL(str(path))
    entry = Entry.in_dll(lib, "clap_entry")
    if entry.version[0] != 1 or not entry.init(str(path).encode()):
        raise RuntimeError("Expected a CLAP 1.x module that initializes successfully")
    try:
        address = entry.factory(b"clap.plugin-factory")
        if not address:
            raise RuntimeError("Missing CLAP plugin factory")
        factory = Factory.from_address(address)
        count = factory.count(address)
        if not 0 <= index < count:
            raise ValueError(f"CLAP factory index {index} outside [0, {count})")
        location = factory.descriptor(address, index)
        if not location:
            raise RuntimeError("Missing CLAP plugin descriptor")
        desc = Descriptor.from_address(location)
        callback, restart = threading.Event(), threading.Event()
        host = Host(
            Version(1, 2, 11), None, b"Airlathe", b"Airlathe", b"", b"1",
            Extension(lambda *args: None), Action(lambda _: restart.set()),
            Action(lambda _: None), Action(lambda _: callback.set()),
        )
        handle = factory.create(address, C.byref(host), desc.id)
        if not handle:
            raise RuntimeError(f"Cannot create CLAP plugin {_text(desc.id)}")
        plugin = Plugin.from_address(handle)
        try:
            if not plugin.init(handle):
                raise RuntimeError("CLAP plugin initialization failed")

            def poll():
                if callback.is_set():
                    callback.clear()
                    plugin.on_main_thread(handle)
                if restart.is_set():
                    raise RuntimeError("Dynamic CLAP restart requested during offline render")

            poll()
            yield plugin, desc, count, poll
        finally:
            plugin.destroy(handle)
    finally:
        entry.deinit()


def _ports(plugin, is_input):
    table = plugin.ext(b"clap.audio-ports", Ports)
    if not table:
        return []
    result = []
    for index in range(table.count(C.byref(plugin), is_input)):
        info = Port()
        if not table.get(C.byref(plugin), index, is_input, C.byref(info)):
            raise RuntimeError(f"Cannot inspect CLAP port {index}")
        result.append(dict(name=_text(info.name), channels=info.channels, id=info.id,
                           main=bool(info.flags & 1)))
    return result


def _parameters(plugin, *, internal=False):
    table = plugin.ext(b"clap.params", Params)
    if not table:
        return {}
    result = {}
    for index in range(table.count(C.byref(plugin))):
        info, value = Param(), Real()
        if not table.info(C.byref(plugin), index, C.byref(info)):
            raise RuntimeError(f"Cannot inspect CLAP parameter {index}")
        present = table.value(C.byref(plugin), info.id, C.byref(value))
        result[str(info.id)] = dict(
            name=_text(info.name), module=_text(info.module), flags=info.flags,
            min=info.low, max=info.high, default=info.default,
            value=value.value if present else None,
        )
        if internal:
            result[str(info.id)]["cookie"] = info.cookie
    return result


def probe(path: str, index: int = 0) -> dict:
    """Inspect a native module without activating its audio processor."""
    with _open(path, index) as (plugin, desc, count, _):
        ins, outs = _ports(plugin, True), _ports(plugin, False)
        return dict(
            name=_text(desc.name), id=_text(desc.id), vendor=_text(desc.vendor),
            version=_text(desc.version), index=index, count=count,
            params=_parameters(plugin), state=plugin.ext(b"clap.state", State) is not None,
            inputs=sum(port["channels"] for port in ins), input_ports=ins,
            outputs=sum(port["channels"] for port in outs), output_ports=outs,
        )


def _restore(plugin, extension, data):
    if not extension or len(data) > _MAX_STATE:
        raise ValueError("CLAP state unsupported or exceeds 64 MiB")
    src = io.BytesIO(data)

    @Transfer
    def read(_, dest, size):
        chunk = src.read(min(size, len(data)))
        if chunk:
            C.memmove(dest, chunk, len(chunk))
        return len(chunk)

    if not extension.load(C.byref(plugin), C.byref(Stream(None, read))):
        raise ValueError("CLAP state rejected")


def _save(plugin, extension):
    if not extension:
        return None
    dest = io.BytesIO()
    overflow = False

    @Transfer
    def write(_, src, size):
        nonlocal overflow
        if dest.tell() + size > _MAX_STATE:
            overflow = True
            return -1
        return dest.write(C.string_at(src, size))

    if not extension.save(C.byref(plugin), C.byref(Stream(None, write))) or overflow:
        raise RuntimeError("Failed to save CLAP state within 64 MiB")
    return dest.getvalue()


def _validate(changes, params, frames):
    ordered = []
    for frame, pid, value in changes:
        if not isinstance(frame, int) or not 0 <= frame < frames:
            raise ValueError(f"Invalid CLAP event frame {frame}")
        param = params.get(str(pid))
        if not param or param["flags"] & _READONLY:
            raise ValueError(f"Unknown or read-only CLAP parameter {pid}")
        if not param["min"] <= value <= param["max"]:
            raise ValueError(f"CLAP parameter {pid} out of range")
        if param["flags"] & _STEPPED and not float(value).is_integer():
            raise ValueError(f"CLAP parameter {pid} requires an integer")
        ordered.append((frame, pid, value, param["cookie"]))
    return sorted(ordered, key=lambda item: item[0])


def _layout(plugin, direction, channels):
    ports = _ports(plugin, direction)
    widths = [p["channels"] for p in ports]
    if not widths or min(widths) <= 0:
        raise ValueError("Expected a CLAP audio effect with input and output ports")
    if sum(widths) == channels:
        return widths, 0
    if ports[0]["main"] and widths[0] == channels:
        return widths, sum(widths[1:])
    raise ValueError(f"CLAP expected full port layout {widths} or main port, got {channels} channels")


class _Buses:
    """Bind all ports in plugin order. Missing auxiliary buses use silent scratch space."""

    def __init__(self, audio, layout):
        self.widths, unused = layout
        self.audio = audio
        self.scratch = np.zeros((unused, _BLOCK), dtype=np.float32)

    def at(self, frame):
        self.scratch.fill(0)
        buffers = []
        pos = 0
        for width in self.widths:
            if pos < len(self.audio):
                buffers.append(Buffer.at(self.audio[pos:pos + width], frame))
            else:
                offset = pos - len(self.audio)
                buffers.append(Buffer.at(self.scratch[offset:offset + width], 0))
            pos += width
        return (Buffer * len(buffers))(*buffers)


def _renderer(plugin, changes, poll, layouts, channels, frames):
    """Keep a single event cursor and sample clock across calls from the worker."""
    events = []
    size = Fn(UInt, Ptr)(lambda _: len(events))
    get = Fn(Ptr, Ptr, UInt)(lambda _, i: C.addressof(events[i]) if i < len(events) else None)
    incoming = InputEvents(None, size, get)
    outgoing = OutputEvents(None, Fn(Bool, Ptr, Ptr)(lambda *_: False))
    cursor = clock = 0

    def run(audio):
        nonlocal cursor, clock
        audio = np.array(audio, dtype=np.float32, order="C", copy=True)
        if (audio.ndim != 2 or len(audio) != channels or
                not 0 < audio.shape[1] <= frames - clock):
            raise ValueError("invalid CLAP input dimensions")
        out = np.zeros_like(audio)
        inputs, outputs = _Buses(audio, layouts[0]), _Buses(out, layouts[1])
        for start in range(0, audio.shape[1], _BLOCK):
            count = min(_BLOCK, audio.shape[1] - start)
            events.clear()
            while cursor < len(changes) and changes[cursor][0] < clock + count:
                frame, pid, value, cookie = changes[cursor]
                events.append(Change(C.sizeof(Change), frame - clock, 0, _PARAM_VALUE, 0,
                                     pid, cookie, -1, -1, -1, -1, value))
                cursor += 1
            ins, outs = inputs.at(start), outputs.at(start)
            block = Process(clock, count, None, ins, outs, len(ins), len(outs),
                            C.pointer(incoming), C.pointer(outgoing))
            if plugin.process(C.byref(plugin), C.byref(block)) <= 0:
                raise RuntimeError(f"CLAP processing failed at frame {clock}")
            poll()
            clock += count
        return out

    return run


@contextmanager
def _active(plugin, poll, channels, frames, rate, changes, state):
    handle = C.byref(plugin)
    if state is not None:
        _restore(plugin, plugin.ext(b"clap.state", State), state)
        poll()
    layouts = [_layout(plugin, direction, channels) for direction in (True, False)]
    ordered = _validate(changes, _parameters(plugin, internal=True), frames)
    render = plugin.ext(b"clap.render", Render)
    if render and (render.hard_realtime(handle) or not render.set(handle, 1)):
        raise RuntimeError("CLAP plugin does not accept offline processing")
    if not plugin.activate(handle, rate, 1, _BLOCK):
        raise RuntimeError("CLAP activation failed")
    try:
        if not plugin.start(handle):
            raise RuntimeError("CLAP processing start failed")
        try:
            yield _renderer(plugin, ordered, poll, layouts, channels, frames)
        finally:
            plugin.stop(handle)
    finally:
        plugin.deactivate(handle)


@contextmanager
def _stream(path, index, channels, frames, rate, changes, state):
    """Process blocks with one persistent effect. Only use in a disposable worker."""
    with _open(path, index) as (plugin, _, _, poll):
        with _active(plugin, poll, channels, frames, rate, changes, state) as run:
            yield run


def process(path: str, index: int, audio: np.ndarray, rate: int,
            changes: list[tuple[int, int, float]], state: bytes | None
            ) -> tuple[np.ndarray, bytes | None]:
    """Render one effect with plain parameter values at absolute sample offsets."""
    if audio.ndim != 2 or not audio.size or rate <= 0:
        raise ValueError("Expected nonempty (channels, frames) audio and positive rate")
    with _open(path, index) as (plugin, _, _, poll):
        with _active(plugin, poll, len(audio), audio.shape[1], rate, changes, state) as run:
            out = run(audio)
        return out, _save(plugin, plugin.ext(b"clap.state", State))
