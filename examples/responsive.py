"""Time a six-track session from opening to ready, then measure warm transport controls."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
from time import perf_counter

import numpy as np
from airlathe import audio

import endpin as ep


def benchmark(root):
    rate, frames, cursor = 48000, 1706667, 96000
    score = dict(tracks={}, takes={}, clips={})
    t = np.arange(frames) / rate
    for i, pitch in enumerate([45, 52, 57, 60, 64, 71]):
        name = "backing" if i == 0 else f"voice{i}"
        tone = np.sin(2 * np.pi * 440 * 2 ** ((pitch - 69) / 12) * t)
        audio.write(root / f"{name}.wav", .1 * tone * np.exp(-4 * ((t + i / 8) % 1)), rate)
        score["takes"][name] = f"{name}.wav"
        score["tracks"][name] = dict(pan=(i - 3) / 5)
        score["clips"][name] = dict(track=name, take=name, span=[0, frames])
    project = ep.arrange(ep.new_song(frames=frames, rate=rate), score)
    work = ep.create_workspace(ep.save_revision(project, root / "song.json"), root / "edit.sqlite")

    samples, times = [], []
    started = perf_counter()
    with ep.PlaybackSession(work, position=cursor, store=root / "cache",
                            allow_full=False, fade=0) as session:
        session.wait_ready(timeout=15)
        opened = perf_counter() - started
        # Revisit different points in the first second without waiting on a worker.
        for i in range(200):
            offset = (i * 997) % (rate - 512)
            before = perf_counter()
            session.seek(cursor + offset)
            cued = perf_counter()
            session.play()
            block = session.read(512)
            delivered = perf_counter()
            session.stop()
            stopped = perf_counter()
            times.append((cued - before, delivered - cued, stopped - delivered))
            samples.append((offset, block))

        # A reversible fader audition during playback leaves the score untouched.
        controls = session.controls
        controls["voice5"]["mute"] = True
        session.seek(cursor)
        session.play()
        session.adjust(controls, fade=0)
        muted = session.read(512)
        session.adjust(None, fade=0)
        restored = session.read(512)

    reference = dict(root=root, store=root / "reference", start=cursor, stop=cursor + rate, fresh=True)
    original = ep.preview(project, **reference).audio()
    for offset, block in samples:
        np.testing.assert_array_equal(block, original[:, offset:offset + 512])
    score["tracks"]["voice5"]["mute"] = True
    alternative = ep.preview(ep.arrange(project, score), **reference).audio()
    np.testing.assert_array_equal(muted, alternative[:, :512])
    np.testing.assert_array_equal(restored, original[:, 512:1024])
    metrics = {"open_to_ready_ms": opened * 1000, "trials": len(times)}
    for name, values in zip(("seek_ms", "play_to_512_frames_ms", "stop_ms"), np.array(times).T):
        median, p95 = np.percentile(values * 1000, [50, 95])
        metrics[name] = dict(median=median, p95=p95)
    return metrics


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        print(json.dumps(benchmark(Path(tmp)), indent=2))
