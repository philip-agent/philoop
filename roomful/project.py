"""Project an Endpin workspace into display data for the native editor."""

import shutil
import tempfile
from contextlib import contextmanager
from pathlib import Path
from uuid import uuid4

import endpin as ep
import numpy as np
import soundfile as sf

from . import starter


def editable(path):
    path = Path(path).resolve()
    if {".airlathe", ".endpin"} & {part.lower() for part in path.parts}:
        raise ValueError("Check out this snapshot in a writable song folder first.")
    return path


@contextmanager
def _new_copy(source, target):
    """Keep the new file only once both the copy and its caller succeed."""
    out = target.open("xb")
    try:
        with out, source.open("rb") as src:
            shutil.copyfileobj(src, out)
        yield
    except Exception:
        target.unlink(missing_ok=True)
        raise


def _wav_info(path, rate):
    """Validate import without loading a playback engine."""
    with path.open("rb") as stream:
        header = stream.read(12)
        if header[:4] == b"RIFF" and 8 + int.from_bytes(header[4:8], "little") > path.stat().st_size:
            raise ValueError("truncated WAV")
    with sf.SoundFile(path) as f:
        if (f.format not in ("WAV", "WAVEX") or f.endian == "BIG"
                or f.subtype not in {"PCM_U8", "PCM_16", "PCM_24", "PCM_32", "FLOAT", "DOUBLE"}):
            raise ValueError("Choose a little-endian PCM or float WAV.")
        if f.channels > 2:
            raise ValueError("Choose a mono or stereo WAV.")
        if f.samplerate != rate:
            raise ValueError(f"Choose a WAV at {rate} Hz.")
        if f.subtype in ("FLOAT", "DOUBLE"):
            for block in f.blocks(blocksize=65536):
                if not np.isfinite(block).all():
                    raise ValueError("Choose a WAV with finite samples.")
        return dict(frames=f.frames, channels=f.channels, subtype=f.subtype)


def read_peaks(path):
    """Read a bounded display envelope for a local WAV."""
    with sf.SoundFile(path) as f:
        if (f.format not in ("WAV", "WAVEX") or f.channels > 2 or not f.frames
                or f.endian == "BIG" or f.subtype not in
                {"PCM_U8", "PCM_16", "PCM_24", "PCM_32", "FLOAT", "DOUBLE"}):
            raise ValueError("Choose a mono or stereo little-endian PCM or float WAV.")
        if f.frames > f.samplerate * 600:
            return f.samplerate, f.frames, None
        step = max(1, (f.frames + 4095) // 4096)
        blocks = []
        for block in f.blocks(blocksize=step * 64, dtype="float32", always_2d=True):
            peaks = np.abs(block).max(axis=1)
            blocks.extend(np.maximum.reduceat(peaks, np.arange(0, len(peaks), step)))
        data = np.nan_to_num(np.array(blocks))
        return f.samplerate, f.frames, data / max(.001, data.max())


def new_workspace(path, *, demo=False, bpm=108, bars=16, seconds=None):
    path = Path(path).absolute()
    editable(path.parent)
    if path.suffix.lower() != ".sqlite":
        raise ValueError("Choose a workspace name ending in .sqlite.")
    if path.exists() or path.is_symlink():
        raise FileExistsError("Choose a new workspace name.")
    media = path.parent / ("roomful-" + uuid4().hex[:10])
    base = path.with_name(path.stem + " - original.json")
    if base.exists() or base.is_symlink():
        raise FileExistsError(f"Choose a new name. {base.name} already exists.")
    project = starter.create(media, demo=demo, bpm=bpm, bars=bars, seconds=seconds)
    # Give local editors the same file access as the rest of the song folder.
    return ep.create_workspace(ep.save_revision(project, base), path, shared=True, schema=2)


def fork(song, path, token):
    """Start a new history from this exact revision. Relative sources stay in place."""
    path = Path(path).absolute()
    if (path.parent.resolve() != song.root or path.suffix.lower() != ".sqlite"
            or path.exists() or path.is_symlink()):
        raise ValueError("Choose a new .sqlite name beside this workspace.")
    base = path.with_name(path.stem + " - original.json")
    if base.exists() or base.is_symlink():
        raise FileExistsError(f"Choose a new name. {base.name} already exists.")
    return ep.create_workspace(song.ws.publish(base, expected=token), path, shared=True, schema=2)


def checkout(path, expected):
    """Only called for a trusted JSON file after inspection in the UI."""
    path = editable(path)
    project = ep.load(path)
    if ep.inspect_project(project)["project_sha256"] != expected:
        raise ValueError("The project changed. Please review it again.")
    metadata = project.get("metadata")
    if isinstance(metadata, dict) and "endpin" in metadata:
        revision = ep.open_revision(path, expected=metadata["endpin"]["id"])
    else:
        revision = ep.save_revision(project, path.with_name(f"{path.stem}-{uuid4().hex[:8]}.json"))
    return ep.create_workspace(revision, path.with_name(f"{path.stem}-{uuid4().hex[:8]}.sqlite"),
                               shared=True, schema=2)


class Song:
    def __init__(self, workspace):
        self.ws = workspace
        self.root = editable(workspace.path.parent)
        self.waveforms = {}
        self.grid = {}
        self.track_order = {}
        self.note_order = {}
        self.clip_order = {}
        self.read(workspace.snapshot())

    @staticmethod
    def _ordered(order, rows):
        # Endpin may return a map in key order after a commit. Keep the
        # original stacking order for ties and draw new objects on top.
        order.update(dict.fromkeys(rows))
        return {key: rows[key] for key in order if key in rows}

    def read(self, view):
        project, score = view["project"], view["score"]
        rows = {"backing": {}, **score.get("tracks", {})}
        tracks = self._ordered(self.track_order, rows)
        notes = self._ordered(self.note_order, score.get("notes", {}))
        clips = self._ordered(self.clip_order, score.get("clips", {}))
        instruments = {voice: key for key, track in tracks.items()
                       for voice in track.get("instruments", [])}
        sections = sorted(score.get("regions", {}))
        items = [(key, data, data.get("track", "backing"))
                 for key, data in clips.items()]
        items += [(key, data, instruments[data["instrument"]])
                  for key, data in notes.items()
                  if data["instrument"] in instruments]
        visits = sections + [data["span"] for _, data, _ in items]
        pairs = []
        for start in range(0, len(visits), 65536):
            pairs.extend(ep.route(project, visits[start:start + 65536]))
        regions = [dict(name=name, start=a, end=b) for name, (a, b) in zip(sections, pairs)]
        lanes = {}
        for key, row in tracks.items():
            instrument = next((k for k in row.get("instruments", [])
                               if score["instruments"][k]["op"] == "python"), None)
            name = row.get("name") or ("Backing" if key == "backing" else key)
            lanes[key] = dict(id=key, name=name, instrument=instrument, instruments=row.get("instruments", []), notes=[], clips=[],
                              gain=row.get("gain", 1), pan=row.get("pan", 0),
                              mute=row.get("mute", False), solo=row.get("solo", False))
        for (key, data, track), (left, right) in zip(items, pairs[len(sections):]):
            if "pitch" in data:
                lanes[track]["notes"].append(dict(id=key, start=left, end=right,
                                                   pitch=data["pitch"], velocity=data["velocity"]))
            else:
                path = score["takes"][data["take"]]
                wave = self.waveform(path, data, project["rate"], right - left)
                lanes[track]["clips"].append(dict(id=key, name=data["take"], start=left,
                                                   end=right, wave=wave, offset=data.get("offset", 0),
                                                   speed=data.get("speed", 1)))
        tempo = score.get("tempo", [[0, 120]])
        frames, rate = project["frames"], project["rate"]
        if self.grid.get("tempo") != tempo:
            ticks = []
            # Sixteenth-note display positions, resolved by Endpin (including tempo changes).
            for i in range(65537):
                value = ep.beat_frame(rate, i / 4, tempo)
                ticks.append(min(frames, value))
                if value >= frames:
                    break
            self.grid = dict(tempo=tempo, ticks=ticks)
        self.view = view
        self.display = dict(token=view["token"], workspace=str(self.ws.path), title=self.ws.path.stem,
                            undo=view["can_undo"], redo=view["can_redo"], frames=frames, rate=rate,
                            bpm=str(tempo[0][1]), ticks=self.grid["ticks"], tracks=list(lanes.values()),
                            regions=sorted(regions, key=lambda r: r["start"]))

    def waveform(self, filename, clip, rate, length):
        if filename not in self.waveforms:
            path = (self.root / filename).resolve()
            result = None
            if path.is_relative_to(self.root) and path.is_file():
                try:
                    result = read_peaks(path)
                except (OSError, RuntimeError, ValueError):
                    pass
            self.waveforms[filename] = result
        info = self.waveforms[filename]
        if info is None or info[2] is None:
            return []
        audio_rate, count, data = info
        offset = clip.get("offset", 0)
        speed = float(clip.get("speed", 1))
        # Cover every envelope bin crossed by a display column, even in reverse.
        # Use the same bin width as read_peaks, including a partial last bin.
        step = (count + 4095) // 4096
        edges = np.arange(641) * length // 640
        # Follow Airlathe's operation order. Even if later positions overflow
        # past the take, the first frame must still land on the source offset.
        elapsed = np.array([edges[:-1], np.maximum(edges[:-1], edges[1:] - 1)], dtype=float)
        with np.errstate(over="ignore"):
            first, last = offset + elapsed * audio_rate * speed / rate
        lo, hi = np.minimum(first, last), np.maximum(first, last)
        bins = (np.clip([lo, hi], 0, count - 1) // step).astype(int)
        bins[1] += 1
        peaks = np.maximum.reduceat(np.append(data, 0), bins.T.ravel())[::2]
        epsilon = 4 * np.spacing(float(max(count, offset)))
        return np.where((hi >= -epsilon) & (lo <= count - 1 + epsilon), peaks, 0).round(3).tolist()

    def order(self, regions):
        return ep.route(self.view["project"], regions or [[0, self.display["frames"]]])

    def edit(self, cmd):
        op, score = cmd["op"], self.view["score"]
        options = dict(actor="musician", expected=cmd["token"])
        if op == "undo":
            return self.ws.undo(**options)
        if op == "redo":
            return self.ws.redo(**options)
        if op == "track":
            key, field = cmd["track"], cmd["field"]
            if field not in ("gain", "pan", "mute", "solo", "name"):
                raise ValueError("Unknown track control.")
            tracks = score.get("tracks", {})
            if key not in tracks and key != "backing":
                raise ValueError("Unknown track.")
            tracks = {**tracks, key: {**tracks.get(key, {}), field: cmd["value"]}}
            edits = [dict(path=["tracks"], value=tracks)]
        elif op in ("note", "notes"):
            notes = dict(score.get("notes", {}))
            # One Endpin transaction per gesture, including a whole drawn phrase.
            for item in [cmd] if op == "note" else cmd["items"]:
                key = item["id"]
                if item.get("remove"):
                    del notes[key]
                    continue
                note = dict(notes[key]) if key else dict(instrument=item["instrument"])
                note.update(pitch=item["pitch"], velocity=item["velocity"])
                if not key or item.get("move"):
                    note["span"] = item["span"]
                notes[key or uuid4().hex] = note
            edits = [dict(path=["notes"], value=notes)]
        elif op == "erase":
            # Omit value to remove the placement through Endpin. Keep the
            # underlying takes and files, including those shared by other clips.
            edits = [dict(path=[kind, key]) for kind in ("notes", "clips")
                     for key in dict.fromkeys(cmd.get(kind, []))]
            if not edits:
                raise ValueError("Choose notes or clips to erase.")
        elif op == "section":
            regions = dict(score.get("regions", {}))
            name = cmd["name"]
            edits = []
            if cmd.get("remove"):
                # Keep the exact frame or beat pair wherever the name set timing.
                span = regions.pop(name)
                for kind in ("notes", "clips"):
                    for key, item in score.get(kind, {}).items():
                        if item["span"] == name:
                            edits.append(dict(path=[kind, key, "span"], value=span))
            else:
                name = name.strip()
                if not name or name in regions:
                    raise ValueError("Choose a new section name.")
                start, end = self.order([cmd["span"]])[0]
                regions[name] = [start, end]
            edits.append(dict(path=["regions"], value=regions))
        elif op == "clip":
            key = cmd["id"]
            clip = score["clips"][key]
            left, right = ep.span(self.view["project"], score, clip["span"])
            edits = [dict(path=["clips", key, "span"], value=[cmd["start"], cmd["start"] + right - left])]
        elif op == "import":
            self.ws.snapshot(expected=cmd["token"])
            source = Path(cmd["path"]).resolve()
            info = _wav_info(source, self.display["rate"])
            key, start = uuid4().hex, cmd["start"]
            if not 0 <= start < self.display["frames"]:
                raise ValueError("Place the playhead inside the song before importing audio.")
            stop = min(self.display["frames"], start + info["frames"])
            target = self.root / f"roomful-{key}.wav"
            edits = []
            for field, value in (("tracks", dict(name=source.stem)), ("takes", target.name),
                                 ("clips", dict(take=key, track=key, span=[start, stop]))):
                edits.append(dict(path=[field], value={**score.get(field, {}), key: value}))
            with _new_copy(source, target):
                if _wav_info(target, self.display["rate"]) != info:
                    raise ValueError("The WAV changed during import. Try again.")
                return self.ws.edit(edits, **options)
        else:
            raise ValueError("Unknown edit.")
        return self.ws.edit(edits, **options)


def export_wav(project, root, bounds, wav):
    """Export the exact Endpin interval without ever replacing an existing path."""
    wav = Path(wav)
    if wav.exists() or wav.is_symlink():
        raise FileExistsError("Choose a new WAV filename.")
    with tempfile.TemporaryDirectory() as folder:
        source = Path(folder) / "clip.wav"
        clip = ep.preview(project, root=root, start=bounds[0], stop=bounds[1])
        clip.export(source)
        with _new_copy(source, wav):
            return wav
