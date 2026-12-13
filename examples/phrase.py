"""Measure a one-second audition, jump to its offbeat and replay it quieter. No devices."""

import json
import wave
from pathlib import Path
from tempfile import TemporaryDirectory
from time import perf_counter

import numpy as np

import endpin as ep


def audition(root):
    rate, frames = 48000, 480000
    # A softer second pulse makes a misplaced seek audible even between beats.
    beat = np.zeros(rate, dtype="<i2")
    beat[0], beat[rate // 2] = 16384, 8192
    with wave.open(str(root / "pulse.wav"), "wb") as wav:
        wav.setparams((1, 2, rate, frames, "NONE", ""))
        wav.writeframes(beat.tobytes() * 10)
    score = dict(tracks={"backing": {}}, takes={"x": "pulse.wav"},
                 clips={"a": dict(take="x", span=[0, frames])},
                 regions={"phrase": [96000, 144000]})
    project = ep.arrange(ep.new_song(frames=frames, rate=rate), score)
    opening = ep.save_revision(project, root / "song.json")
    work = ep.create_workspace(opening, root / "edit.sqlite")
    view = work.snapshot(verify=True)

    # Use independent stores so neither startup measurement reuses the other's work.
    mix = ep.prepare_mix(view["project"], root / "mix.wav", root=root, store=root / "bank",
                         region="phrase", allow_full=False)
    assert (mix.start, mix.stop) == (96000, 144000) and not mix.full_fallbacks
    started = perf_counter()
    with ep.Playback(work, region="phrase", fade=0, initial_frames=4096,
                     allow_full=False, store=root / "stream") as stream:
        first = stream.read(512)
        elapsed = perf_counter() - started
        initial = stream.status()
        assert initial["position"] == 96512
        forward = stream.seek(120000)
        offbeat = stream.read(512)
        assert stream.status()["position"] == 120512
        back = stream.seek(96000)
        assert (forward["output_frame"], back["output_frame"]) == (512, 1024)
        edit = work.edit([dict(path=["tracks", "backing", "gain"], value=.5)],
                         expected=view["token"], actor="listener")
        stream.wait(edit["token"], timeout=10)
        phrase = stream.read(rate)
        assert stream.status()["position"] == 144000 and stream.status()["ended"]

    reference = dict(root=root, store=root / "reference", fresh=True, start=96000, stop=144000)
    before = ep.preview(view["project"], **reference).audio()
    after = ep.preview(edit["project"], **reference).audio()
    np.testing.assert_array_equal(first, before[:, :512])
    np.testing.assert_array_equal(offbeat, before[:, 24000:24512])
    np.testing.assert_array_equal(phrase, after)
    np.testing.assert_array_equal(after, before * .5)
    return dict(bank_bytes=mix.path.stat().st_size, full_bank_bytes_expected=56 + 8 * frames,
                bank_seconds=mix.prepare_seconds, prepared=initial["prepared"],
                first_block_seconds=initial["first_block_seconds"], first_read_seconds=elapsed,
                jumps=[forward, back])


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        print(json.dumps(audition(Path(tmp)), indent=2))
