"""Compile addressable score notes and recover them from timed MIDI messages."""

from copy import deepcopy

from .arrangement import _mapping, _timeline


def _integer(value, low, high, field):
    if type(value) is not int or not low <= value <= high:
        raise ValueError(f"{field}: expected an integer in [{low}, {high}]")
    return value


def _instrument(instruments, name):
    spec = instruments.get(name) if isinstance(name, str) else None
    if not isinstance(spec, dict) or spec.get("op") != "python":
        raise ValueError(f"expected a Python instrument for notes: {name!r}")


def _compile_notes(score, resolve, frames):
    instruments = _mapping(score.get("instruments", {}), "instruments")
    result = {}
    for key, note in _mapping(score.get("notes", {}), "notes").items():
        if _mapping(note, key).keys() - {"instrument", "pitch", "velocity", "release", "channel", "span"}:
            raise ValueError(f"unknown note field in {key!r}")
        name = note.get("instrument")
        _instrument(instruments, name)
        pitch = _integer(note.get("pitch"), 0, 127, "pitch")
        velocity = _integer(note.get("velocity"), 1, 127, "velocity")
        release = _integer(note.get("release", 0), 0, 127, "release")
        channel = _integer(note.get("channel", 0), 0, 15, "channel")
        start, stop = resolve(note.get("span"))
        events = result.setdefault(name, [])
        events.append(dict(frame=start, midi=[0x90 | channel, pitch, velocity], note_id=key))
        # A project has no event slot beyond the last sample. External MIDI
        # still needs that final release to avoid leaving a hanging voice.
        if frames is None or stop < frames:
            events.append(dict(frame=stop, midi=[0x80 | channel, pitch, release], note_id=key))
    for events in result.values():
        # Same-frame releases precede retriggers. JSON object order must
        # never affect playback, even after a revision sorts the keys.
        events.sort(key=lambda e: (e["frame"], e["midi"][0] >> 4, e["note_id"]))
    return result


def merge_events(spec, generated):
    """Insert generated events into a copied instrument, preserving user ties."""
    if generated:
        events = spec.get("events", [])
        if not isinstance(events, list) or not all(
                isinstance(e, dict) and type(e.get("frame")) is int for e in events):
            raise ValueError("expected a list of instrument events with integer frames")
        spec["events"] = sorted(events + generated, key=lambda e: e["frame"])


def note_events(project, score, instrument):
    """Return a Python instrument's score notes as MIDI events, including final releases.

    Each event has frame, midi and note_id. Instrument-specific events are separate.
    """
    resolve = _timeline(project, score)
    _instrument(_mapping(score.get("instruments", {}), "instruments"), instrument)
    return _compile_notes(score, resolve, None).get(instrument, [])


def import_notes(events, instrument, *, prefix="note"):
    """Pair ordered MIDI events into an editable notes map and a list of other events.

    Use one instrument per call. Pair by source track, channel, pitch and optional
    note_id. Reject ambiguous overlaps and unmatched or zero-duration notes.
    """
    if not all(isinstance(s, str) and s for s in (instrument, prefix)):
        raise ValueError("expected nonempty instrument and prefix strings")
    notes, active, other = {}, {}, []
    previous = -1
    for event in events:
        frame = _mapping(event, "event").get("frame")
        if type(frame) is not int or frame < 0 or frame < previous:
            raise ValueError("expected ordered nonnegative integer event frames")
        previous = frame
        if "midi" not in event:
            other.append(deepcopy(event))
            continue
        data = event["midi"]
        if not isinstance(data, list) or not data:
            raise ValueError("expected a MIDI byte list")
        status = _integer(data[0], 128, 255, "status")
        if status >> 4 not in (8, 9):
            other.append(deepcopy(event))
            continue
        if len(data) != 3:
            raise ValueError("expected three MIDI note bytes")
        pitch = _integer(data[1], 0, 127, "pitch")
        velocity = _integer(data[2], 0, 127, "velocity")
        channel = status & 15
        track = event.get("track", 0)
        if type(track) is not int or track < 0:
            raise ValueError("expected a nonnegative MIDI track number")
        tag = event.get("note_id")
        if "note_id" in event and (not isinstance(tag, str) or not tag):
            raise ValueError("expected a nonempty note_id string")
        key = (track, channel, pitch, tag)
        if status >> 4 == 9 and velocity:
            if key in active:
                raise ValueError("ambiguous overlapping MIDI notes")
            name = tag or f"{prefix}-{len(notes) + 1}"
            if name in notes:
                raise ValueError(f"duplicate note id {name!r}")
            active[key] = name
            notes[name] = dict(instrument=instrument, channel=channel, pitch=pitch,
                               velocity=velocity, span=[frame])
        else:
            if key not in active:
                raise ValueError("unmatched MIDI release")
            note = notes[active.pop(key)]
            if frame == note["span"][0]:
                raise ValueError("zero-length MIDI note")
            note["span"].append(frame)
            if velocity:
                note["release"] = velocity
    if active:
        raise ValueError("missing MIDI release")
    return dict(notes=notes, other=other)
