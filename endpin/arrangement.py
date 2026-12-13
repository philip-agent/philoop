"""Compile an editable score into an ordinary version 1 audio graph."""

import hashlib
import json
import math
import re
from bisect import bisect_right
from copy import deepcopy
from fractions import Fraction

import airlathe as al


def _mapping(value, where):
    if not isinstance(value, dict) or not all(isinstance(k, str) and k for k in value):
        raise ValueError(f"{where}: expected an object with nonempty string keys")
    return value


def _number(value):
    return type(value) in (int, float) and math.isfinite(value)


def _digest(nodes):
    # Keep generated nodes editable across the former Roomful and Endpin checkouts.
    data = json.dumps(nodes, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(data.encode()).hexdigest()


def _is_digest(value):
    return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value) is not None


def _is_revision(project):
    metadata = project.get("metadata")
    record = metadata.get("endpin") if isinstance(metadata, dict) else None
    if not isinstance(record, dict):
        return False
    # Older drafts may store their own song id, parent and version here.
    # Recognize the revision even if a single field was lost or corrupted.
    return ("files" in record and "decision" in record
            or _is_digest(record.get("id")) and ("files" in record or "decision" in record))


def _rational(value):
    if _number(value):
        return Fraction(str(value))
    if isinstance(value, str) and re.fullmatch(r"[0-9]+/[0-9]+", value):
        numerator, denominator = map(int, value.split("/"))
        if denominator:
            return Fraction(numerator, denominator)
    raise ValueError("expected a finite number or a fraction such as '2/3'")


def _clock(rate, tempo):
    if type(rate) is not int or rate < 1:
        raise ValueError("expected a positive integer sample rate")
    if not isinstance(tempo, list) or not tempo:
        raise ValueError("expected a nonempty tempo map")
    beats, origins, steps = [], [], []
    for point in tempo:
        if not isinstance(point, list) or len(point) != 2:
            raise ValueError("expected [beat, BPM] tempo points")
        beat, bpm = map(_rational, point)
        if bpm <= 0 or (beat <= beats[-1] if beats else beat != 0):
            raise ValueError("expected positive BPM and increasing beats starting at zero")
        # Keep the fractional remainder across every tempo change.
        origins.append(origins[-1] + (beat - beats[-1]) * steps[-1] if beats else 0)
        beats.append(beat)
        steps.append(rate * 60 / bpm)

    def convert(beat):
        beat = _rational(beat)
        if beat < 0:
            raise ValueError("expected a nonnegative beat")
        i = bisect_right(beats, beat) - 1
        return int(origins[i] + (beat - beats[i]) * steps[i] + Fraction(1, 2))

    return convert


def beat_frame(rate, beat, tempo=None):
    """Convert an absolute beat to the nearest frame, ties up. Default tempo is 120 BPM."""
    return _clock(rate, [[0, 120]] if tempo is None else tempo)(beat)


def _timeline(project, score):
    al.validate(project)
    fields = _mapping(score, "score").keys()
    allowed = {"tempo", "regions", "takes", "clips", "backing_gain"}
    if "tracks" in fields:
        allowed.update({"tracks", "instruments", "effects", "notes"})
    if fields - allowed:
        raise ValueError("unknown score field")
    convert = _clock(project["rate"], score.get("tempo", [[0, 120]]))

    def position(value):
        if type(value) is int:
            return value
        if isinstance(value, dict) and value.keys() == {"beat"}:
            return convert(value["beat"])
        raise ValueError("expected an integer frame or a beat object")

    def bounds(pair):
        if not isinstance(pair, list) or len(pair) != 2:
            raise ValueError("expected [start, stop] region")
        start, stop = map(position, pair)
        if not 0 <= start < stop <= project["frames"]:
            raise ValueError("expected a nonempty region within project frames")
        return start, stop

    regions = {name: bounds(pair)
               for name, pair in _mapping(score.get("regions", {}), "regions").items()}

    def resolve(region):
        if not isinstance(region, str):
            return bounds(region)
        if region not in regions:
            raise ValueError(f"unknown region {region!r}")
        return regions[region]

    return resolve


def span(project, score, region):
    """Resolve a named region or inline [start, stop] pair to half-open project frames."""
    return _timeline(project, score)(region)


def route(project, visits, *, score=None):
    """Resolve a play order of named regions or inline spans. Repeat entries to loop."""
    if score is None:
        metadata = project.get("metadata")
        arrangement = metadata.get("arrangement") if isinstance(metadata, dict) else None
        score = arrangement.get("score", {}) if isinstance(arrangement, dict) else {}
    if not isinstance(visits, list) or not 1 <= len(visits) <= 65536:
        raise ValueError("expected 1 to 65536 visits")
    resolve = _timeline(project, score)
    return [list(resolve(v)) for v in visits]


def _envelope(clip, start, stop, frames):
    gain = clip.get("gain", 1)
    if not _number(gain):
        raise ValueError("expected a finite gain")
    left, right = clip.get("fade_in", 0), clip.get("fade_out", 0)
    if (any(type(n) is not int or n < 0 or n == 1 for n in (left, right))
            or left + right > stop - start):
        raise ValueError("fades must each be zero or at least two frames and fit in the clip")
    # sample.start silences everything before the clip. At the other boundary
    # insert adjacent knots so a hard cut never interpolates across the clip.
    points = [[start, gain]]
    if left:
        points = [[start, 0], [start + left - 1, gain]]
    if right:
        if stop - right > points[-1][0]:
            points.append([stop - right, gain])
        points.append([stop - 1, 0])
    elif stop < frames:
        if left and stop - 1 > points[-1][0]:
            points.append([stop - 1, gain])
        points.append([stop, 0])
    return {"mode": "linear" if left or right else "step", "points": points}


def arrange(project, score):
    """Layer a score over a project or replace its previous score. Return a new v1 dict."""
    resolve = _timeline(project, score)
    if _is_revision(project):
        raise ValueError("open_revision first and edit revision.project or use revision.branch")
    result = deepcopy(project)
    metadata = result.setdefault("metadata", {})
    if not isinstance(metadata, dict):
        raise ValueError("arrangement requires object metadata")
    nodes = result["nodes"]
    old = {name: node for name, node in nodes.items() if name.startswith("score/")}
    backing = result["output"]
    if old or "arrangement" in metadata:
        previous = _mapping(metadata.get("arrangement"), "metadata.arrangement")
        if (previous.keys() != {"score", "backing", "digest"} or "score/mix" not in old
                or previous["digest"] != _digest(old)):
            raise ValueError("score/ nodes were edited or arrangement metadata conflicts")
        backing = previous["backing"]
        for name in old:
            del nodes[name]
    else:
        result["output"] = "score/mix"

    takes = _mapping(score.get("takes", {}), "takes")
    # Even a rejected take belongs to the editable snapshot. These additional
    # declarations remain outside the mix dependency closure.
    generated = {f"score/take/{name}": {"op": "sample", "files": {"audio": path}}
                 for name, path in takes.items()}
    clip_fields = {"take", "span", "offset", "speed", "gain", "fade_in", "fade_out"}
    if "tracks" in score:
        clip_fields.add("track")
    for name, clip in _mapping(score.get("clips", {}), "clips").items():
        fields = _mapping(clip, name).keys()
        if fields - clip_fields:
            raise ValueError(f"unknown clip field in {name!r}")
        take = clip.get("take")
        if not isinstance(take, str) or take not in takes:
            raise ValueError(f"unknown take in {name!r}")
        start, stop = resolve(clip.get("span"))
        params = {"start": start, "offset": clip.get("offset", 0), "speed": clip.get("speed", 1)}
        curve = _envelope(clip, start, stop, project["frames"])
        key = f"score/clip/{name}"
        generated[key] = {"op": "sample", "files": {"audio": takes[take]}, "params": params,
                          "automation": {"gain": curve}}
    if "tracks" in score:
        from .mixer import compile_tracks
        generated.update(compile_tracks(score, backing, resolve, project["frames"]))
    else:
        # Preserve the original v1 node identities, widths and summation.
        ports = {"backing": backing}
        ports.update({key: key for key in generated if key.startswith("score/clip/")})
        generated["score/mix"] = {"op": "mix", "inputs": ports,
                                  "params": {"backing": score.get("backing_gain", 1)}}
    nodes.update(generated)
    metadata["arrangement"] = {"score": deepcopy(score), "backing": backing,
                               "digest": _digest(generated)}
    al.validate(result)
    return result
