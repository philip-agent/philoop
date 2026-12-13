"""Compare bounded Airlathe signals without running a processor or playing audio."""

from collections.abc import Mapping


def compare_phrases(clips, *, target=None, match=False):
    """Compare two or more named Previews over the same project frames.

    Select a target node or each preview's first target. Return a JSON-ready
    report of raw levels, differences from the first clip and applied gains,
    plus separate float32 listening arrays under audio. Set match=True for
    equal non-silent RMS. Both modes attenuate as needed to keep peaks <= 1.
    """
    import numpy as np
    from airlathe import Preview, audio

    if (not isinstance(clips, Mapping) or len(clips) < 2
            or not all(isinstance(k, str) and k for k in clips)):
        raise ValueError("expected at least two named previews")
    if target is not None and (not isinstance(target, str) or not target):
        raise ValueError("expected a target node name")
    if type(match) is not bool:
        raise ValueError("match must be a boolean")

    versions, signals = {}, {}
    for name, clip in clips.items():
        if not isinstance(clip, Preview):
            raise ValueError(f"{name!r}: expected an Airlathe Preview")
        manifest = clip.manifest
        node = target or manifest["targets"][0]
        try:
            signal = clip.audio(node)
        except KeyError as exc:
            raise ValueError(f"{name!r}: preview must retain target {node!r}") from exc
        if not signals:
            reference = name
            rate, start, stop = manifest["rate"], manifest["start"], manifest["stop"]
        if (manifest["rate"], manifest["start"], manifest["stop"]) != (rate, start, stop):
            raise ValueError(f"{name!r}: preview rate and frame interval must match")
        signals[name] = signal
        if (signal.ndim != 2 or signal.shape != signals[reference].shape
                or signal.shape[1] != stop - start):
            raise ValueError(f"{name!r}: expected matching channels and frame count")
        versions[name] = dict(target=node, levels=audio.analyze(signal, rate),
                              difference=audio.compare(signals[reference], signal),
                              wall_seconds=manifest.get("wall_seconds"))

    # The quietest RMS after peak protection is reachable without boosting
    # any clip. Keep channel balance intact by using one gain per version.
    levels = [v["levels"] for v in versions.values()]
    common_gain = 1 / max(1., max(x["peak"] for x in levels))
    safe_levels = (x["rms"] / max(1., x["peak"]) for x in levels if x["rms"])
    target_rms = min(safe_levels, default=0.)
    listening = {}
    for name, version in versions.items():
        raw = version["levels"]["rms"]
        gain = target_rms / raw if match and raw else common_gain
        version["gain"] = gain
        listening[name] = np.multiply(signals[name], gain, dtype=np.float64).astype(np.float32)
    report = dict(rate=rate, start=start, stop=stop, reference=reference, match=match,
                  versions=versions)
    return dict(report=report, audio=listening)
