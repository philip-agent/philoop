"""Monitor a compiled arrangement through a fixed bank of stereo stems."""

import os
import struct
import tempfile
from copy import deepcopy
from dataclasses import dataclass, field
from pathlib import Path

import airlathe as al

from .arrangement import _digest, _is_revision
from .mixer import levels, sum_signals
from .revisions import _check_arrangement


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


def prepare_mix(project, wav, *, root=None, store=".airlathe", base=None):
    """Render trusted pre-fader stems once into a new WAV. Return a LiveMix for playback."""
    import numpy as np

    path = Path(wav).absolute()
    if os.path.lexists(path):
        raise FileExistsError(path)
    project = deepcopy(project)
    stems, gains, signature = _layout(project)
    frames = project["frames"]
    header = _header(len(stems), project["rate"], frames)
    run = al.render(project, root=root, store=store, targets=stems, retain="targets", base=base)
    with tempfile.TemporaryDirectory(dir=path.parent) as temporary:
        scratch = Path(temporary) / "stems.wav"
        with scratch.open("xb") as out:
            out.write(header)
            for start in range(0, frames, 16384):
                stop = min(start + 16384, frames)
                block = np.empty((stop - start, 2 * len(stems)), dtype="<f4")
                for i, stem in enumerate(stems):
                    block[:, 2*i:2*i+2] = run.audio(stem, start=start, stop=stop).T
                out.write(block)
        os.link(scratch, path)
    tracks = project["metadata"]["arrangement"]["score"]["tracks"]
    initial = tuple((key, tuple(tracks.get(key, {}).get(k, v) for k, v in _DEFAULTS.items()))
                    for key in gains)
    return LiveMix(path, initial, signature)
