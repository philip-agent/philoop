"""Monitor a compiled arrangement through a fixed bank of stereo stems."""

import os
import struct
import tempfile
import time
from copy import deepcopy
from dataclasses import dataclass, field
from pathlib import Path

import airlathe as al

from .arrangement import _digest, _is_revision, route
from .mixer import levels, sum_signals
from .revisions import _check_arrangement
from .windows import preview_window


_DEFAULTS = dict(gain=1, pan=0, mute=False, solo=False)


def _layout(project):
    if not isinstance(project, dict) or _is_revision(project):
        raise ValueError("expected a compiled project dict, use revision.project for a saved revision")
    metadata = project.get("metadata")
    arrangement = metadata.get("arrangement") if isinstance(metadata, dict) else None
    score = arrangement.get("score") if isinstance(arrangement, dict) else None
    if not isinstance(score, dict) or "tracks" not in score:
        raise ValueError("compile an arrangement with tracks before preparing a live mix")
    if project.get("output") != "score/mix":
        raise ValueError("live mix needs score/mix as output, downstream processing cannot be heard")
    _check_arrangement(project)
    gains = levels(score)
    if len(gains) > 128:
        raise ValueError("live mix supports up to 128 stereo tracks including backing")
    stems = [f"score/stem/{key}" for key in gains]
    faders = {f"score/track/{key}" for key in gains}
    if faders.intersection(al.validate(project, targets=stems)):
        raise ValueError("a pre-fader stem cannot depend on a track fader during live mixing")
    # Faders are the only generated nodes that can change during playback.
    # Bind the packing order as well as the audio graph and clock.
    fixed = {k: v for k, v in project.items() if k not in ("metadata", "attachments", "nodes")}
    fixed["nodes"] = {k: v for k, v in project["nodes"].items() if k not in faders}
    return stems, gains, _digest([stems, fixed])


def _graph(gains):
    nodes, outputs = {}, []
    for channel in range(2):
        parts = []
        for index, pair in enumerate(gains.values()):
            slot = 2 * index + channel
            nodes[f"s{slot}"] = dict(op="backing", channel=slot)
            nodes[f"g{slot}"] = dict(op="control", value=pair[channel])
            nodes[f"v{slot}"] = dict(op="mul", a=f"s{slot}", b=f"g{slot}")
            parts.append(f"v{slot}")

        def join(index, a, b):
            name = f"sum{channel}/{index}"
            nodes[name] = dict(op="add", a=a, b=b)
            return name

        outputs.append(sum_signals(parts, join))
    return dict(nodes=nodes, outputs=outputs)


@dataclass(frozen=True)
class LiveMix:
    """Prepared transport backing. Start a graph session with path and graph."""

    path: Path
    _initial: tuple = field(repr=False)
    _signature: str = field(repr=False)
    start: int
    stop: int
    full_fallbacks: tuple
    prepare_seconds: float

    def route(self, project, visits):
        """Resolve project visits to backing frames within this prepared bank."""
        spans = route(project, visits)
        if any(a < self.start or b > self.stop for a, b in spans):
            raise ValueError("visit outside the prepared mix")
        return [[a - self.start, b - self.start] for a, b in spans]

    @property
    def controls(self):
        """Return editable initial gain, pan, mute and solo controls keyed by track ID."""
        return {key: dict(zip(_DEFAULTS, values)) for key, values in self._initial}

    @property
    def graph(self):
        """Return a fresh copy of the initial stereo Live graph."""
        return _graph(levels({"tracks": self.controls}))

    def adjust(self, transport, controls, *, frame=None, fade=128):
        """Audition a complete set of temporary controls without compiling or saving the score."""
        if (not isinstance(controls, dict) or controls.keys() != {k for k, _ in self._initial}
                or any(not isinstance(row, dict) or row.keys() != _DEFAULTS.keys()
                       for row in controls.values())):
            raise ValueError("expected gain, pan, mute and solo for every prepared track ID")
        graph = _graph(levels({"tracks": controls}))
        return transport.replace(graph, frame=frame, fade=fade)

    def sync(self, transport, project, *, frame=None, fade=128):
        """Queue a fader update on a running graph. Return the Airlathe queue acknowledgment."""
        _, gains, signature = _layout(project)
        if signature != self._signature:
            raise ValueError("stem sources or routing changed, prepare a new live mix")
        return transport.replace(_graph(gains), frame=frame, fade=fade)


def _header(count, rate, frames):
    # Stream IEEE float WAV in bounded blocks so packing a large arrangement
    # doesn't require several copies of every stem in RAM.
    channels = 2 * count
    stride = channels * 4
    size = stride * frames
    if max(48 + size, rate * stride) >= 2**32:
        raise ValueError("live mix exceeds the 32-bit WAV size or byte rate limit")
    return struct.pack("<4sI8sIHHIIHH4sII4sI", b"RIFF", 48 + size, b"WAVEfmt ", 16,
                       3, channels, rate, rate * stride, stride, 32,
                       b"fact", 4, frames, b"data", size)


def prepare_mix(project, wav, *, region=None, allow_full=True, root=None, store=".airlathe", base=None):
    """Pack trusted pre-fader stems for a region or the whole project into a new WAV.

    Return a LiveMix with project bounds, preparation time and full-timeline
    fallback nodes. Set allow_full=False to reject such fallbacks on excerpts.
    """
    started = time.perf_counter()
    import numpy as np

    if type(allow_full) is not bool:
        raise ValueError("expected a boolean allow_full")
    path = Path(wav).absolute()
    if os.path.lexists(path):
        raise FileExistsError(path)
    project = deepcopy(project)
    stems, gains, signature = _layout(project)
    start, stop = (0, project["frames"]) if region is None else route(project, [region])[0]
    frames = stop - start
    header = _header(len(stems), project["rate"], frames)
    if frames == project["frames"]:
        run = al.render(project, root=root, store=store, targets=stems, retain="targets", base=base)
        samples, fallbacks = None, ()
    else:
        samples, fallbacks = preview_window(project, start, stop, root=root, store=store,
                                            base=base, stems=stems, allow_full=allow_full)
    with tempfile.TemporaryDirectory(dir=path.parent) as temporary:
        scratch = Path(temporary) / "stems.wav"
        with scratch.open("xb") as out:
            out.write(header)
            for offset in range(0, frames, 16384):
                end = min(offset + 16384, frames)
                block = np.empty((end - offset, 2 * len(stems)), dtype="<f4")
                for i, stem in enumerate(stems):
                    chunk = (run.audio(stem, start=offset, stop=end) if samples is None
                             else samples[stem][:, offset:end])
                    block[:, 2*i:2*i+2] = chunk.T
                out.write(block)
        os.link(scratch, path)
    tracks = project["metadata"]["arrangement"]["score"]["tracks"]
    initial = tuple((key, tuple(tracks.get(key, {}).get(k, v) for k, v in _DEFAULTS.items()))
                    for key in gains)
    return LiveMix(path, initial, signature, start, stop, fallbacks, time.perf_counter() - started)
