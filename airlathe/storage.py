"""Python context lifetimes and bindings to the Rust store scanner."""

import ctypes as C
import os
from contextlib import contextmanager
from functools import lru_cache

from . import _native


@lru_cache(maxsize=1)
def _bindings():
    dll = _native.library()[0]._dll
    acquire = dll.airlathe_store_lock_v1
    acquire.argtypes = [C.c_char_p, C.c_size_t, C.c_bool, C.c_bool, C.POINTER(C.c_void_p),
                        _native._CALLBACK]
    acquire.restype = C.c_int
    release = dll.airlathe_store_unlock_v1
    release.argtypes = [C.c_void_p]
    release.restype = None
    return acquire, release


def _failure(message):
    error = RuntimeError if message.startswith("Airlathe store busy") else ValueError
    return error(message)


@contextmanager
def _locked(root, *, create, exclusive):
    acquire, release = _bindings()
    path = os.fsdecode(root).encode()
    handle = C.c_void_p()
    error = None

    @_native._CALLBACK
    def receive(event, address, size):
        nonlocal error
        try:
            error = _failure(C.string_at(address, size).decode())
        except BaseException as exc:
            error = exc
        return 1

    # Rust writes the handle inside the try block. Even an interrupted ctypes
    # return will release exactly this guard, leaving any outer guard intact.
    try:
        if acquire(path, len(path), create, exclusive, C.byref(handle), receive):
            raise error or RuntimeError("native store lock failed")
        yield
    finally:
        release(handle)


@contextmanager
def guard(store, *, create=True):
    """Hold a shared job lock. Pass create=False for reads without creating a store."""
    with _locked(store, create=create, exclusive=False):
        yield


def _inspect(store, retire, apply, budget_bytes, verify):
    if budget_bytes is not None and (type(budget_bytes) is not int or budget_bytes < 0):
        raise ValueError("budget_bytes must be a nonnegative integer")
    if type(apply) is not bool:
        raise ValueError("apply must be a boolean")
    if isinstance(retire, (str, os.PathLike)):
        retire = [retire]
    try:
        return _native.invoke(dict(action="collect" if verify else "inventory", store=os.fspath(store),
                                   retire=[os.fspath(path) for path in retire], apply=apply,
                                   budget_bytes=budget_bytes))
    except ValueError as exc:
        raise _failure(str(exc)) from exc


def inventory(store=".airlathe", *, budget_bytes=None):
    """Count managed content once per physical file. Compare usage to an optional byte budget."""
    return _inspect(store, (), False, budget_bytes, False)


def collect(store=".airlathe", *, retire=(), apply=False, budget_bytes=None):
    """Verify a deletion plan. Only apply=True removes orphaned data and explicitly retired runs."""
    return _inspect(store, retire, apply, budget_bytes, True)
