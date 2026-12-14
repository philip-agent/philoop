"""Python event dictionaries for the native Standard MIDI File codec."""

from pathlib import Path

from . import _native


def _rate(rate):
    if type(rate) is not int or rate <= 0:
        raise ValueError("rate must be a positive integer")
    return rate


def read(path, rate):
    """Import SMF 0/1 as frame, midi, track dictionaries in timeline order."""
    return _native.invoke(dict(action="media", op="midi_read", rate=_rate(rate), path=str(Path(path))))


def _event(event):
    # A producer may attach arbitrary Python objects. Only these fields belong
    # to the file. Accept bytes as well as JSON sequences for channel messages.
    try:
        frame, message = event["frame"], event["midi"]
        track = event.get("track", 0)
    except (KeyError, TypeError, AttributeError) as exc:
        raise ValueError("expected MIDI event with frame and midi") from exc
    if type(frame) is not int or type(track) is not int:
        raise ValueError("expected integer frame and track")
    if not isinstance(message, (bytes, list, tuple)) or any(type(v) is not int for v in message):
        raise ValueError("invalid MIDI channel message")
    return dict(frame=frame, track=track, midi=list(message))


def write(path, events, rate):
    """Write channel events using a constant tempo with at least one tick per frame."""
    _native.invoke(dict(action="media", op="midi_write", rate=_rate(rate),
                        path=str(Path(path)), events=[_event(e) for e in events]))
