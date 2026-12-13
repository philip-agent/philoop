"""Standard MIDI Files ↔ frame-indexed MIDI 1.0 channel messages."""

from io import BytesIO
from pathlib import Path
from struct import pack, unpack


def _take(stream, size):
    data = stream.read(size)
    if len(data) != size:
        raise ValueError("truncated MIDI file or track")
    return data


def _number(stream):
    value = 0
    for _ in range(4):
        byte = _take(stream, 1)[0]
        value = value * 128 + (byte & 127)
        if byte < 128:
            return value
    raise ValueError("MIDI variable-length quantity exceeds four bytes")


def _delta(value):
    if not 0 <= value <= 0x0FFFFFFF:
        raise ValueError("gap between MIDI events exceeds 28-bit delta limit")
    result = bytearray([value & 127])
    while value >= 128:
        value >>= 7
        result.append(128 | (value & 127))
    return result[::-1]


def _size(status):
    if not 0x80 <= status <= 0xEF:
        raise ValueError("expected MIDI channel status 0x80..0xEF")
    return 2 if 0xC0 <= status <= 0xDF else 3


def _track(data, index):
    stream = BytesIO(data)
    tick = running = 0
    while stream.tell() < len(data):
        tick += _number(stream)
        first = _take(stream, 1)[0]
        if first >= 0xF0:
            running = 0
            if first in (0xF0, 0xF7):
                _take(stream, _number(stream))  # SysEx or escape
                continue
            if first != 0xFF:
                raise ValueError(f"unsupported MIDI system status {first:#x}")
            kind = _take(stream, 1)[0]
            payload = _take(stream, _number(stream))
            if kind == 0x2F:
                if payload or stream.tell() != len(data):
                    raise ValueError("invalid MIDI end-of-track")
                return
            if kind == 0x51:
                tempo = int.from_bytes(payload, "big")
                if len(payload) != 3 or not tempo:
                    raise ValueError("invalid MIDI tempo")
                yield tick, index, tempo
            continue
        if first >= 0x80:
            running = first
            message = [running]
        elif running:
            message = [running, first]
        else:
            raise ValueError("MIDI data without running status")
        message.extend(_take(stream, _size(running) - len(message)))
        if max(message[1:]) > 127:
            raise ValueError("MIDI data bytes must be 7-bit")
        yield tick, index, message
    raise ValueError("missing MIDI end-of-track")


def _check_rate(rate):
    if type(rate) is not int or rate <= 0:
        raise ValueError("rate must be a positive integer")


def read(path, rate):
    """Import SMF 0/1 as frame, midi, track dictionaries in timeline order."""
    _check_rate(rate)
    stream = BytesIO(Path(path).read_bytes())
    tag, size = unpack(">4sI", _take(stream, 8))
    if tag != b"MThd" or size < 6:
        raise ValueError("invalid MIDI header")
    fmt, count, division = unpack(">HHH", _take(stream, size)[:6])
    if fmt not in (0, 1) or not count or (fmt == 0 and count != 1):
        raise ValueError("expected MIDI format 0 (one track) or 1")
    smpte = division & 0x8000
    if smpte:
        fps, ticks = 256 - (division >> 8), division & 255
        if fps not in (24, 25, 29, 30) or not ticks:
            raise ValueError("invalid MIDI SMPTE division")
        scale, divisor = (1001, 30000 * ticks) if fps == 29 else (1, fps * ticks)
    elif division:
        scale, divisor = 500_000, division * 1_000_000
    else:
        raise ValueError("invalid MIDI division")

    timeline = []
    for index in range(count):
        while True:
            tag, size = unpack(">4sI", _take(stream, 8))
            data = _take(stream, size)
            if tag == b"MTrk":
                timeline.extend(_track(data, index))
                break
    # Keep fractional frames across all tempo changes. A stable sort retains
    # file order for simultaneous messages, including program changes.
    elapsed = last = 0
    events = []
    for tick, index, item in sorted(timeline, key=lambda x: x[0]):
        elapsed += (tick - last) * scale
        last = tick
        if isinstance(item, int):
            if not smpte:
                scale = item
        else:
            frame = (elapsed * rate + divisor // 2) // divisor
            events.append({"frame": frame, "midi": item, "track": index})
    return events


def write(path, events, rate):
    """Write channel events using a constant tempo with at least one tick per frame."""
    _check_rate(rate)
    division = min(32767, max(1, rate // 2))
    tempo = division * 1_000_000 // rate
    if not tempo:
        raise ValueError("rate exceeds MIDI export resolution")
    tracks = {0: []}
    for event in events:
        try:
            frame, message = event["frame"], event["midi"]
            track = event.get("track", 0)
        except (KeyError, TypeError, AttributeError) as exc:
            raise ValueError("expected MIDI event with frame and midi") from exc
        if type(frame) is not int or frame < 0 or type(track) is not int or not 0 <= track < 65535:
            raise ValueError("expected frame >= 0 and track in 0..65534, both integers")
        if (not isinstance(message, (bytes, list, tuple)) or not message
                or any(type(v) is not int for v in message)
                or len(message) != _size(message[0])
                or any(not 0 <= v < 128 for v in message[1:])):
            raise ValueError("invalid MIDI channel message")
        tick = (frame * division * 1_000_000 + rate * tempo // 2) // (rate * tempo)
        tracks.setdefault(track, []).append((tick, bytes(message)))

    count = max(tracks) + 1
    output = bytearray(pack(">4sIHHH", b"MThd", 6, int(count > 1), count, division))
    for index in range(count):
        data = bytearray()
        if index == 0:
            data += b"\x00\xff\x51\x03" + tempo.to_bytes(3, "big")
        last = 0
        for tick, message in sorted(tracks.get(index, []), key=lambda x: x[0]):
            data += _delta(tick - last) + message
            last = tick
        data += b"\x00\xff\x2f\x00"
        output += pack(">4sI", b"MTrk", len(data)) + data
    Path(path).write_bytes(output)
