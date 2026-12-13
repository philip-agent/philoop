"""Preview a verified score without running its stateless mixer over the whole timeline."""

from dataclasses import dataclass

import airlathe as al

from .arrangement import _digest
from .mixer import levels, sum_signals


_SILENCE = dict(op="patch", graph=dict(nodes={"zero": dict(op="control", value=0)},
                                      outputs=["zero", "zero"]))
_DEFAULTS = dict(gain=1, pan=0, mute=False, solo=False)


def _sources(project, stems):
    # Only the generated stereo widening, faders and pairwise sums are local.
    # Keep user processors, including their native input widths, in Airlathe.
    metadata = project.get("metadata")
    arrangement = metadata.get("arrangement") if isinstance(metadata, dict) else None
    if project["output"] != "score/mix" or arrangement is None:
        return project, None, None
    nodes = project["nodes"]
    score = arrangement["score"]
    silent = arrangement["backing"] == "silence" and nodes["silence"] == _SILENCE
    if "tracks" in score:
        gains = levels(score)
        names = stems or [f"score/stem/{key}" for key in gains]
        signals = {name: nodes[name]["inputs"]["audio"] for name in names}
        backing = "score/source/backing"
    elif silent:
        gains = None
        backing = "score/mix"
        signals = {backing: backing}
    else:
        return project, None, None

    for name, source in signals.items():
        # Unary mix inserts scale each channel independently. A Python,
        # patch or plugin insert can observe its input width, so stop there.
        while source.startswith("score/effect/") and nodes[source]["op"] == "mix":
            source = nodes[source]["inputs"]["audio"]
        ports = nodes[source].get("inputs", {})
        if ports == {"silence": "score/silence"}:
            signals[name] = None
        elif source == backing and silent:
            # Omit the new song's stereo zero when mono can broadcast later.
            remaining = {k: v for k, v in ports.items() if k != "backing"}
            if remaining:
                nodes = {**nodes, source: dict(op="mix", inputs=remaining)}
                project = dict(project, nodes=nodes)
            else:
                signals[name] = None
    return project, signals, gains


def can_pin(project):
    """Only use the native audition path when every requested signal is built in."""
    graph, signals, _ = _sources(project, None)
    targets = [src for src in signals.values() if src] if signals else None
    return targets != [] and all(graph["nodes"][name]["op"] in ("sample", "mix")
                                 for name in al.validate(graph, targets=targets))


def preview_window(project, start, stop, *, root, store, base=None, timeout=120, memory_mb=2048,
                   stems=None, allow_full=True, fallback_span=None, audition=None, cached_mix=False):
    """Return audio and full-timeline node IDs for a compiled, verified project.

    A host can request a longer fallback_span to reuse unavoidable full work.
    Without stems return the project output. With stems return stereo arrays by ID.
    """
    import numpy as np

    original = project
    project, signals, gains = _sources(project, stems)
    targets = [s for s in signals.values() if s is not None] if signals else None
    full = ()
    if targets != []:
        options = dict(root=root, store=store, base=base)
        partial = (start, stop) != (0, project["frames"])
        # Sample and mix graphs never require full-timeline DSP. Avoid an
        # extra file hash pass on the common path.
        check = partial and (not allow_full or fallback_span or base is not None)
        simple = (check or audition is not None) and all(
            project["nodes"][name]["op"] in ("mix", "sample")
            for name in al.validate(project, targets=targets))
        if check and not simple:
            plan = al.plan(project, start=start, stop=stop, targets=targets, **options)
            full = tuple(plan["totals"]["full_fallbacks"])
            if full and signals:
                # A targets-only render might retain the mix or stereo stems
                # without retaining the processors that produced them.
                native = al.plan(original, start=start, stop=stop, targets=stems, **options)
                if not native["totals"]["full_fallbacks"]:
                    project, targets, signals, full = original, stems, None, ()
                elif cached_mix and stems and not al.plan(
                        original, start=start, stop=stop, **options)["totals"]["full_fallbacks"]:
                    # A playable stereo cache can lack the stems needed for a live fader.
                    project, targets, signals, stems, full = original, None, None, None, ()
            if full:
                if not allow_full:
                    raise ValueError("full timeline required by: " + ", ".join(full))
                if fallback_span:
                    start, stop = fallback_span
        if audition is not None and simple:
            result = audition.preview(project, start=start, stop=stop, targets=targets)
        else:
            result = al.preview(project, start=start, stop=stop, targets=targets, timeout=timeout,
                                memory_mb=memory_mb, **options)
        # A retained object may have disappeared between planning and preview.
        # Never publish the wrong extent or an unreported fallback.
        executed = tuple(result.manifest["plan"]["totals"]["full_fallbacks"])
        if executed and partial and (not allow_full or fallback_span and (start, stop) != fallback_span):
            raise RuntimeError("full timeline requirements changed during preparation")
        full = executed or full
        if signals is None:
            if stems is not None:
                return {name: result.audio(name) for name in stems}, full
            return result.audio(), full

    def stereo(source):
        if source is None:
            return np.broadcast_to(np.float32(0), (2, stop - start))
        audio = result.audio(source)
        if len(audio) not in (1, 2):
            raise ValueError(f"{source} must be mono or stereo")
        return np.broadcast_to(audio, (2, stop - start))

    if stems is not None:
        return {name: stereo(src) for name, src in signals.items()}, full
    if gains is None:
        return stereo(signals["score/mix"]), full

    return _sum({name: stereo(src) for name, src in signals.items()}, gains), full


def _sum(stems, gains, section=slice(None)):
    import numpy as np

    # Live controls and the corresponding patch round each gain and product
    # to float32. Preserve that boundary and the compiler's exact sum order.
    with np.errstate(over="raise", invalid="raise"):
        tracks = [stems[f"score/stem/{key}"][:, section] * np.asarray(pair, dtype=np.float32)[:, None]
                  for key, pair in gains.items()]
        return sum_signals(tracks, lambda _, left, right: left + right)


@dataclass(frozen=True, eq=False)
class _Audio:
    start: int
    stop: int
    samples: object
    fallbacks: tuple
    controls: dict | None
    _stems: dict
    _keys: dict

    def mix(self, controls, start, stop):
        """Read a project interval with saved or temporary faders, entirely from memory."""
        if not self.start <= start < stop <= self.stop:
            raise ValueError("outside the prepared audio")
        section = slice(start - self.start, stop - self.start)
        if controls is None:
            return self.samples[:, section]
        if (self.controls is None or not isinstance(controls, dict)
                or controls.keys() != self.controls.keys()
                or any(not isinstance(row, dict) or row.keys() != _DEFAULTS.keys()
                       for row in controls.values())):
            raise ValueError("expected gain, pan, mute and solo for every prepared track ID")
        return self.mix_levels(levels({"tracks": controls}), start, stop)

    def mix_levels(self, gains, start, stop):
        """Use per-channel levels reached partway through a fader gesture."""
        return _sum(self._stems, gains, slice(start - self.start, stop - self.start))


def _keys(project, start, stop):
    """Fingerprint stem dependencies within a workspace of verified, pinned files."""
    project, signals, gains = _sources(project, None)
    if gains is None:
        return None
    nodes = project["nodes"]
    clock = {k: v for k, v in project.items() if k not in ("nodes", "metadata", "attachments")}
    keys = {}
    for stem, signal in signals.items():
        dependencies = {}
        stack = [signal] if signal else []
        while stack:
            name = stack.pop()
            if name in dependencies:
                continue
            if name.startswith("score/track/"):
                return None  # a fader feeds a stem, so changing it requires signal processing
            node = dependencies[name] = nodes[name]
            stack.extend(node.get("inputs", {}).values())

        # Only stateless mixes may ignore the timing of a currently silent clip.
        # Keep its file and port in the key because they can affect channel width.
        if all(node["op"] in ("mix", "sample") for node in dependencies.values()):
            for name, node in dependencies.items():
                if name.startswith("score/clip/"):
                    end, gain = node["automation"]["gain"]["points"][-1]
                    if node["params"]["start"] >= stop or (end <= start and gain == 0):
                        dependencies[name] = dict(node, params=dict(node["params"], start=None),
                                                  automation=None)
        reusable = all(node.get("cache", True) for node in dependencies.values())
        keys[stem] = (_digest([clock, dependencies]) if reusable else None, frozenset(dependencies))
    return keys


def _mix_key(project):
    if any(not node.get("cache", True) for node in project["nodes"].values()):
        return {}
    return {None: _digest({k: v for k, v in project.items() if k not in ("metadata", "attachments")})}


def prepare_audio(project, start, stop, *, reuse=None, **options):
    """Prepare stereo audio and reusable stems for verified views of one workspace."""
    import numpy as np

    fallback = options.get("fallback_span")
    request = start, stop
    if reuse is not None and (reuse.start, reuse.stop) != request:
        if not (reuse.fallbacks and options.get("allow_full", True)
                and fallback == (reuse.start, reuse.stop)):
            reuse = None
    if reuse is not None and not reuse._stems and reuse._keys and reuse._keys == _mix_key(project):
        return reuse

    # Retain an expanded span only while a full processor still contributes.
    # A change elsewhere shouldn't have to execute that processor again.
    if reuse is not None:
        start, stop = reuse.start, reuse.stop
    keys = _keys(project, start, stop)
    retained, stems, controls = (), {}, None
    if keys and reuse is not None:
        stems = {name: reuse._stems[name] for name in keys
                 if keys[name][0] is not None and reuse._keys.get(name) == keys[name]}
        retained = tuple(node for node in reuse.fallbacks if any(node in keys[k][1] for k in stems))
    if (start, stop) != request and not retained:
        start, stop = request
        keys, stems = _keys(project, start, stop), {}

    if keys is None:
        samples, full = preview_window(project, start, stop, **options)
        if full and fallback:
            start, stop = fallback
    else:
        missing = [name for name in keys if name not in stems]
        full = ()
        if missing:
            fresh, full = preview_window(project, start, stop, stems=missing, cached_mix=True, **options)
            if not isinstance(fresh, dict):
                samples, stems = fresh, {}
            else:
                if full and fallback and fallback != (start, stop):
                    # A newly introduced processor needs more frames than the old stems cover.
                    start, stop = fallback
                    keys = _keys(project, start, stop)
                    if stems:
                        stems, extra = preview_window(project, start, stop, stems=list(stems), **options)
                        full += extra
                stems.update(fresh)
        if stems:
            full = tuple(dict.fromkeys(retained + full))
            score = project["metadata"]["arrangement"]["score"]
            gains = levels(score)
            controls = {key: {name: score["tracks"].get(key, {}).get(name, default)
                              for name, default in _DEFAULTS.items()} for key in gains}
            samples = _sum(stems, gains)

    if samples.shape not in ((1, stop - start), (2, stop - start)):
        raise ValueError("continuous playback needs a mono or stereo mix")
    if not np.isfinite(samples).all():
        raise ValueError("nonfinite playback samples")
    return _Audio(start, stop, np.broadcast_to(samples, (2, stop - start)), full,
                  controls, stems, keys if stems else _mix_key(project))
