"""Static facts about the channels in compile_tracks. Zero means opaque.

A dry mix broadcasts mono only to the widest source. Channels are preserved
through mix inserts. The stereo silence at the stem comes *after* inserts.
Unknown processors remain available for authoring without running any code.
"""

from airlathe import audio

from .revisions import _input


def _declared_output(spec):
    # Airlathe enforces Python capabilities.channels on the returned signal.
    # Processors need not preserve the number of channels in their inputs.
    if spec["op"] == "python":
        return spec.get("capabilities", {}).get("channels", 0)
    if spec["op"] == "patch":
        return len(spec["graph"]["outputs"])
    return 0


def _channel_error(effects, track, width):
    for key, spec in effects:
        if spec["op"] == "mix":
            continue
        if spec["op"] != "patch":
            width = _declared_output(spec)
            continue
        graphs = [spec["graph"]] + [e["graph"] for e in spec.get("edits", []) if "graph" in e]
        for graph in graphs:
            for node in graph["nodes"].values():
                if node["op"] == "input" and width and node["channel"] >= width:
                    return (f"score/effect/{key}: invalid graph input channel {node['channel']} "
                            f"on track {track!r} with {width} input channel(s)")
                if node["op"] == "backing":
                    return f"score/effect/{key}: invalid graph backing channel"
        width = _declared_output(spec)
    if width > 2:
        return f"score/stem/{track}: mix expects matched channels or mono"


def layout(project, root):
    """Compile a small per-track table indexed by the actual dry bus width."""
    arrangement = project["metadata"].get("arrangement", {})
    score = arrangement.get("score", {})
    if "tracks" not in score:
        return dict(takes={}, tracks={})
    headers = {}

    def channels(name):
        if name not in headers:
            path = _input(root, name)
            try:
                headers[name] = audio.info(path)["channels"]
            except (ValueError, OSError):
                # Header inspection cannot establish a width for this format.
                # Verification and live media admission have separate checks.
                headers[name] = 0
        return headers[name]

    def source(spec):
        if spec["op"] == "sample":
            return channels(spec["files"]["audio"])
        return _declared_output(spec)

    takes = {key: channels(name) for key, name in score.get("takes", {}).items()}
    widths = {0, 1, 2, *takes.values()}
    tracks = {}
    for key, row in {"backing": {}, **score["tracks"]}.items():
        fixed = [source(score["instruments"][k]) for k in row.get("instruments", [])]
        if key == "backing":
            fixed.append(source(project["nodes"][arrangement["backing"]]))
        effects = [(k, score["effects"][k]) for k in row.get("effects", [])]
        errors = {}
        for width in widths.union(fixed):
            error = _channel_error(effects, key, width)
            if error:
                errors[str(width)] = error
        tracks[key] = dict(fixed=fixed, errors=errors)
    return dict(takes=takes, tracks=tracks)


def validate_layout(project, root):
    """Reject provable routing errors without rendering or executing processors."""
    info = layout(project, root)
    if not info["tracks"]:
        return
    widths = {key: set(row["fixed"]) for key, row in info["tracks"].items()}
    score = project["metadata"]["arrangement"]["score"]
    for clip in score.get("clips", {}).values():
        widths[clip.get("track", "backing")].add(info["takes"][clip["take"]])
    for key, sources in widths.items():
        wide = sources - {0, 1}
        if len(wide) > 1:
            raise ValueError(f"score/source/{key}: mix expects matched channels or mono")
        # Empty tracks receive stereo silence. An opaque source plus only
        # mono inputs has an unknown width at the first insert.
        width = next(iter(wide)) if wide else min(sources, default=2)
        error = info["tracks"][key]["errors"].get(str(width))
        if error:
            raise ValueError(error)
