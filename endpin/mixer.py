"""Compile score tracks and share fader arithmetic with live playback."""

from copy import deepcopy

from .arrangement import _is_digest, _mapping


# Airlathe control nodes accept finite float32 values in both playback modes.
_MAX_GAIN = float.fromhex("0x1.fffffep+127")


def levels(score):
    """Return stereo multipliers in deterministic summation order."""
    tracks = {"backing": {}, **_mapping(score["tracks"], "tracks")}
    for key, track in tracks.items():
        fields = _mapping(track, f"track {key!r}").keys()
        if fields - {"name", "gain", "pan", "mute", "solo", "instruments", "effects"}:
            raise ValueError(f"unknown track field in {key!r}")
        if "name" in track and not isinstance(track["name"], str):
            raise ValueError(f"track {key!r} requires a string name")
        if any(type(track.get(k, False)) is not bool for k in ("mute", "solo")):
            raise ValueError(f"track {key!r} mute and solo must be booleans")
        gain, pan = track.get("gain", 1), track.get("pan", 0)
        if type(gain) not in (int, float) or not 0 <= gain <= _MAX_GAIN:
            raise ValueError(f"track {key!r} requires a nonnegative finite float32 gain")
        if type(pan) not in (int, float) or not -1 <= pan <= 1:
            raise ValueError(f"track {key!r} pan must be between -1 and 1")

    solo = any(track.get("solo") for track in tracks.values())
    result = {}
    for key in sorted(tracks):
        track = tracks[key]
        gain, pan = track.get("gain", 1), track.get("pan", 0)
        if track.get("mute") or (solo and not track.get("solo")):
            gain = 0
        result[key] = (gain * (1 - max(0, pan)), gain * (1 + min(0, pan)))
    return result


def sum_signals(ids, join):
    """Build the same binary sum in Live and Batch, including rounding order."""
    index = 0
    while len(ids) > 1:
        combined = []
        for i in range(1, len(ids), 2):
            combined.append(join(index, ids[i - 1], ids[i]))
            index += 1
        if len(ids) % 2:
            combined.append(ids[-1])
        ids = combined
    return ids[0]


def _fader(stem, gains):
    nodes = {}
    for i, side in enumerate(("left", "right")):
        nodes["in_" + side] = dict(op="input", channel=i)
        nodes["gain_" + side] = dict(op="control", value=gains[i])
        nodes[side] = dict(op="mul", a="in_" + side, b="gain_" + side)
    return dict(op="patch", inputs={"input": stem}, graph=dict(nodes=nodes, outputs=["left", "right"]))


def _processors(score, kind, allowed):
    result = {}
    for key, node in _mapping(score.get(kind, {}), kind).items():
        _mapping(node, f"{kind} {key!r}")
        if node.get("op") not in allowed or node.get("inputs", {}) != {}:
            raise ValueError(f"{kind} {key!r} requires one of {allowed} without explicit inputs")
        if node["op"] == "plugin" and not _is_digest(node.get("binary_sha256")):
            raise ValueError(f"effect {key!r} requires a plugin binary_sha256")
        result[key] = deepcopy(node)
    return result


def _assignments(tracks, field, processors):
    used = set()
    for track in tracks.values():
        ids = track.get(field, [])
        if not isinstance(ids, list):
            raise ValueError(f"expected a list of {field}")
        for key in ids:
            if not isinstance(key, str) or key not in processors:
                raise ValueError(f"unknown id in {field}: {key!r}")
            if key in used:
                raise ValueError(f"duplicate id in {field}: {key!r}")
            used.add(key)


def compile_tracks(score, backing, resolve, frames):
    """Build source, insert, stem, fader and sum nodes for a track-based score."""
    gains = levels(score)
    tracks = score["tracks"]
    instruments = _processors(score, "instruments", ("python", "sample", "patch"))
    effects = _processors(score, "effects", ("python", "plugin", "patch", "mix"))
    _assignments(tracks, "instruments", instruments)
    _assignments(tracks, "effects", effects)
    if "notes" in score:
        from .notes import _compile_notes, merge_events
        for key, events in _compile_notes(score, resolve, frames).items():
            merge_events(instruments[key], events)

    # Mono broadcasts when mixed with this stereo zero. Preserve each source's
    # native width through its effects, then present two channels to the fader.
    zero = "score/silence"
    nodes = {zero: dict(op="patch", graph=dict(nodes={"z": dict(op="control", value=0)},
                                              outputs=["z", "z"]))}
    for key, node in instruments.items():
        nodes["score/instrument/" + key] = node
    sources = {key: {} for key in gains}
    sources["backing"]["backing"] = backing
    for name, clip in score.get("clips", {}).items():
        track = clip.get("track", "backing")
        if not isinstance(track, str) or track not in sources:
            raise ValueError(f"unknown track in clip {name!r}")
        key = "score/clip/" + name
        sources[track][key] = key

    outputs, inserts = [], {}
    for key, factors in gains.items():
        track = tracks.get(key, {})
        ports = sources[key]
        for item in track.get("instruments", []):
            name = "score/instrument/" + item
            ports[name] = name
        dry = "score/source/" + key
        nodes[dry] = dict(op="mix", inputs=ports or {"silence": zero})
        if key == "backing":
            nodes[dry]["params"] = {"backing": score.get("backing_gain", 1)}
        signal = dry
        for item in track.get("effects", []):
            inserts[item] = signal
            signal = "score/effect/" + item
        stem = "score/stem/" + key
        nodes[stem] = dict(op="mix", inputs={"audio": signal, "silence": zero})
        output = "score/track/" + key
        nodes[output] = _fader(stem, factors)
        outputs.append(output)

    # An unassigned insert still declares its code, state and dependencies.
    for key, node in effects.items():
        port = "input" if node["op"] == "patch" else "audio"
        node["inputs"] = {port: inserts.get(key, zero)}
        nodes["score/effect/" + key] = node

    def join(index, left, right):
        name = "score/mix" if index == len(outputs) - 2 else f"score/sum/{index}"
        nodes[name] = dict(op="mix", inputs={"left": left, "right": right})
        return name

    if len(outputs) == 1:
        nodes["score/mix"] = dict(op="mix", inputs={"backing": outputs[0]})
    else:
        sum_signals(outputs, join)
    return nodes
