"""Paper Lanterns. What if we move a phrase that has already played? No devices."""

import json
import runpy
import shutil
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

import numpy as np

import endpin as ep
from airlathe import audio


# This instrument stays with the song. It receives ordinary MIDI events and
# can run on an Airlathe host without Endpin or this producer.
INSTRUMENT = """import numpy as np

def process(c):
    out = np.zeros(c.frames)
    ends = {e["note_id"]: e["frame"] for e in c.events if e["midi"][0] >> 4 == 8}
    for e in c.events:
        status, pitch, velocity = e["midi"]
        if status >> 4 != 9:
            continue
        a, b = e["frame"], ends.get(e["note_id"], c.frames)
        t = np.arange(b - a) / c.rate
        phase = 2 * np.pi * 440 * 2 ** ((pitch - 69) / 12) * t
        phase += .09 * np.sin(32 * t) * np.minimum(1, t * 4)
        env = (1 - np.exp(-95 * t)) * np.exp(-1.7 * t)
        env *= np.minimum(1, 9 * t[::-1])
        wave = np.sin(phase) + .31 * np.sin(2 * phase) + .17 * np.sin(3 * phase)
        out[a:b] += wave * env * velocity / 580
    return out
"""


def compose(root):
    # Reuse Night Crossing's timbres for a five-bar tune at 96 BPM.
    source = Path(__file__).with_name("song.py")
    kit = runpy.run_path(str(source))
    frame, rate = kit["frame"], kit["RATE"]
    band = np.zeros((2, frame(20)), dtype="f4")
    drums = np.zeros_like(band)
    rng = np.random.default_rng(54)
    home, away = (38, 54, 61, 64, 69), (35, 54, 57, 62, 66)
    for bar, (bass, *chord) in enumerate([home, away, (31, 55, 59, 62, 66), away, home]):
        beat = bar * 4
        for i, key in enumerate(chord):
            kit["note"](band, beat + .07*i, key, 3, .06, "keys", .38*i - .6)
        kit["note"](drums, beat, bass, 2.3, .17, "bass")
        if bar < 4:
            kit["rhythm"](drums, beat, bar, rng)
    kit["room"](band)
    band += drums
    band[:, -rate//2:] *= np.linspace(1, 0, rate//2)
    bells = np.zeros((2, frame(4)), dtype="f4")
    kit["melody"](bells, 0, [(0, 78, .85), (1, 76, .4), (1.55, 74, .5), (2.5, 71, 1)], .16)
    kit["room"](bells)
    audio.write(root / "band.wav", band, rate)
    audio.write(root / "bells.wav", bells, rate)
    (root / "reed.py").write_text(INSTRUMENT, encoding="utf8")
    shutil.copyfile(source, root / "song.py")
    shutil.copyfile(__file__, root / "continuous.py")
    project = ep.new_song(frames=frame(20), rate=rate)
    project["attachments"] = dict(producer="continuous.py", timbres="song.py")
    score = dict(tempo=kit["TEMPO"], takes={"band": "band.wav", "bells": "bells.wav"},
                 tracks={"reed": dict(instruments=["reed"], pan=-.2), "bells": dict(pan=.25)},
                 instruments={"reed": dict(op="python", source="reed.py")}, notes={},
                 regions={"early": [frame(4), frame(8)], "late": [frame(12), frame(16)]},
                 clips={"band": dict(take="band", span=[0, frame(20)]),
                        "reply": dict(take="bells", track="bells", span="early", fade_out=frame(.2))})
    for name, beat, pitch, length in [
        ("start", .5, 69, .6), ("lift", 1.5, 73, .5), ("call", 2, 74, 1.8),
        ("peak", 8, 67, 1.4), ("turn", 9.55, 78, .7), ("rest", 10.5, 74, 1.4),
        ("return", 16, 69, .5), ("step", 16.55, 73, .5), ("home", 17, 74, 2.75),
    ]:
        score["notes"][name] = dict(instrument="reed", pitch=pitch, velocity=91,
                                    span=[{"beat": beat}, {"beat": beat + length}])
    return ep.save_revision(ep.arrange(project, score), root / "opening.json",
                            decision={"intent": "Leave a space after the second call"})


def perform(root, store):
    opening = compose(root)
    work = ep.create_workspace(opening, root / "song.sqlite")
    producer = ep.Workspace(work.path)
    initial = producer.snapshot()
    early, late = ep.route(opening.project, ["early", "late"])
    blocks = []

    # Both handoffs occur where the two scores agree, so no crossfade is needed.
    with ep.Playback(work, store=store, fade=0) as stream:
        def read_to(stop, token=None):
            while stream.status()["emitted"] < stop:
                state = stream.status()
                count = min(1024, stop - state["emitted"])
                if token and state["active"] != token:
                    # Consume the previous mix while the worker prepares the new
                    # one. Bound this file-only exercise on a slow machine.
                    if state["emitted"] + count == stop:
                        stream.wait(token, timeout=15)
                    else:
                        time.sleep(count / stream.rate)
                block = stream.read(count)
                assert block.shape == (2, count)
                blocks.append(block)
            if token:
                assert stream.status()["active"] == token

        read_to(early[0] // 2)
        high = producer.edit([dict(path=["notes", "peak", "pitch"], value=79)],
                             expected=initial["token"], actor="producer")
        read_to(early[1], high["token"])
        read_to((early[1] + late[0]) // 2)
        moved = work.edit([dict(path=["clips", "reply", "span"], value="late")],
                          expected=high["token"], actor="listener")
        read_to(late[0], moved["token"])
        read_to(stream.frames)
        assert stream.read(1).shape == (2, 0)
        events = stream.events()
    raised = opening.branch(root / "high.json", score=high["score"],
                            decision={"intent": "Lift the third bar by an octave"})
    final = work.publish(root / "late.json", expected=moved["token"],
                         decision={"intent": "Move the bell answer to bar four"})
    samples = np.concatenate(blocks, axis=1)

    # A fresh render of the last edit would lose the reply that already
    # sounded. Keep that first visit in an independently playable score.
    played = final.score
    played["clips"]["first-reply"] = opening.score["clips"]["reply"]
    report = dict(events=events, edits=work.changes(initial["token"]),
                  revisions={v.path.stem: v.id for v in (opening, raised, final)})
    (root / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")
    audio.write(root / "Paper Lanterns.wav", samples, stream.rate)
    project = ep.arrange(final.project, played)
    project["attachments"].update(log="report.json", reference="Paper Lanterns.wav")
    performance = final.branch(root / "performance.json", project=project,
                               decision={"intent": "Preserve both visits to the bell answer"})
    versions = [opening, raised, final, performance]
    before, middle, after, replay = [v.render(store=store, fresh=True).audio() for v in versions]
    np.testing.assert_array_equal(samples[:, :early[1]], before[:, :early[1]])
    np.testing.assert_array_equal(samples[:, early[1]:late[0]], middle[:, early[1]:late[0]])
    np.testing.assert_array_equal(samples[:, late[0]:], after[:, late[0]:])
    np.testing.assert_array_equal(samples, replay)
    assert not np.array_equal(before[:, early[1]:late[0]], middle[:, early[1]:late[0]])
    assert not np.array_equal(samples[:, :early[1]], after[:, :early[1]])
    return versions


def main():
    root = Path("artifacts/continuous") / uuid4().hex
    with TemporaryDirectory() as tmp:
        work = Path(tmp)
        ep.export_session(perform(work, work / ".airlathe"), root)
    print(root / "Paper Lanterns.wav")


if __name__ == "__main__":
    main()
