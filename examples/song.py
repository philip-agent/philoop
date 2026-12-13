"""Night Crossing. Should the theme settle or climb before the coda?"""
import json
from pathlib import Path
from shutil import copyfile
from tempfile import TemporaryDirectory
from uuid import uuid4

import numpy as np

import endpin as ep
from airlathe import audio


RATE = 32000
TEMPO = [[0, 96]]
GAIN = 1.3
TAU = 2 * np.pi

# (Beat, MIDI pitch, length in beats). The call comes back over different harmony.
CALL = [(0, 76, .8), (1, 74, .4), (1.56, 71, 1.2), (3.55, 67, .35),
        (4, 66, 1.3), (5.56, 69, .65), (6.5, 71, 1)]
FALL = [(0, 74, 1.1), (1.54, 71, .6), (2.53, 67, .4), (3, 64, .82),
        (4.53, 66, .8), (5.54, 69, .35), (6, 62, 1.22)]
RISE = [(.54, 71, .4), (1, 74, .45), (1.55, 76, 1.3), (3.52, 79, .42),
        (4, 78, .92), (5, 76, .32), (5.54, 78, .38), (6, 81, 1.35)]


def frame(beat):
    return ep.beat_frame(RATE, beat, TEMPO)


def add(track, beat, wave, volume, pan=0):
    start = frame(beat)
    out = track[:, start:start + len(wave)]
    gains = volume * np.sqrt([[1 - pan], [1 + pan]])
    out += gains * wave[:out.shape[1]]


def room(track):
    """Give the pitched instruments a common room, with a short gap before the reflections."""
    dry = track.mean(axis=0)
    size = len(dry) + 2*RATE
    t = np.arange(2*RATE) / RATE
    rng = np.random.default_rng(83)
    spectrum = np.fft.rfft(dry, size)
    for channel in track:
        tail = rng.normal(size=len(t)) * np.exp(-3.6*t) * (t > .024)
        tail = np.convolve(tail, np.ones(5) / 5, mode="same") * .0048
        channel += np.fft.irfft(spectrum * np.fft.rfft(tail, size), size)[:len(dry)]


def note(track, beat, pitch, length, volume, kind, pan=0):
    hold = frame(length) / RATE
    t = np.arange(frame(length) + RATE // 2) / RATE
    phase = TAU * 440 * 2 ** ((pitch - 69) / 12) * t
    if kind == "bass":
        wave = np.tanh(1.4 * np.sin(phase) + .3 * np.sin(2 * phase))
        decay, release = .7, 35
    elif kind == "keys":
        # The tine's bright attack decays into two slightly detuned fundamentals.
        wave = np.sin(phase + .95 * np.exp(-6*t) * np.sin(2*phase))
        wave += .34 * np.sin(1.002 * phase) + .23 * np.sin(2*phase) * np.exp(-1.8*t)
        decay, release = .91, 15
    else:
        phase += .18 * np.sin(TAU * 5.1 * t) * np.minimum(1, 3*t)
        wave = np.sin(phase) + .34 * np.sin(2.76 * phase) * np.exp(-7*t)
        wave += .22 * np.sin(2 * phase) * np.exp(-2*t) + .25 * np.sin(5.4*phase) * np.exp(-24*t)
        decay, release = 1.45, 13
    wave *= (1 - np.exp(-230*t)) * np.exp(-decay*t - release*np.maximum(0, t - hold))
    add(track, beat, wave, volume, pan)
    if kind == "bell":
        add(track, beat + .75, wave, volume * .20, -.7)
        add(track, beat + 1.5, wave, volume * .09, .7)


def melody(track, start, notes, volume):
    for beat, pitch, length in notes:
        accent = 1 if length > .7 else .77
        note(track, start + beat, pitch, length, volume * accent, "bell", .08)


def rhythm(track, beat, bar, rng):
    t = np.arange(RATE // 3) / RATE
    kick = np.sin(TAU * (53*t - 2.2*np.exp(-42*t))) * np.exp(-15*t)
    kick *= 1 - np.exp(-1400*t)
    for when in ([0, 2.54] if bar % 2 == 0 else [0, 1.55, 2.27]):
        add(track, beat + when, kick, .30 if when == 0 else .23)
    for when in ([3.03] if 8 <= bar < 11 else [1.03, 3.03]):
        rim = np.sin(TAU * 205 * t) * np.exp(-42*t)
        rim += rng.normal(0, .46, len(t)) * np.exp(-27*t)
        add(track, beat + when, rim, .115, -.14)
    if bar in (7, 11, 15):
        add(track, beat + 3.55, rim, .056, .24)
        add(track, beat + 3.8, rim, .074, -.24)
    for step in range(8):
        hiss = np.diff(rng.normal(size=len(t))) * np.exp(-t[1:] * (24 if step == 7 else 65))
        add(track, beat + step // 2 + .56*(step % 2), hiss, .026 if step % 2 else .014, .46)


def band():
    # Bass note and four keyboard voices, one chord per bar.
    verse = [(36, 52, 59, 62, 67), (35, 50, 57, 62, 66),
             (40, 55, 59, 62, 66), (38, 54, 57, 59, 64)]
    bridge = [(33, 52, 55, 59, 60), (38, 54, 60, 64, 71),
              (31, 50, 57, 59, 66), (35, 51, 57, 60, 66)]
    coda = [bridge[0], bridge[3], verse[2]]
    rng = np.random.default_rng(27)
    track = np.zeros((2, frame(80)), np.float32)
    groove = np.zeros_like(track)
    for bar, (bass, *chord) in enumerate(verse * 2 + bridge + verse + coda):
        beat = 4 * bar
        length = 6 if bar == 18 else 3.4 if bar < 4 or 8 <= bar < 12 else 2
        for i, key in enumerate(chord):
            delay = i * (.18 if bar < 4 or bar == 18 else .018)
            note(track, beat + delay, key, length, .055, "keys", .4*i - .6)
            if 4 <= bar < 8 or 12 <= bar < 16:
                note(track, beat + 2.55 + .01*i, key, .66, .036, "keys", .45 - .3*i)
            if 8 <= bar < 16:
                note(track, beat + .55 + .5*i, key + 12, .48, .038, "keys", .55 - .35*i)
        if bar >= 2:
            note(groove, beat + .06, bass, 5 if bar == 18 else 1.42, .165, "bass")
        if 4 <= bar < 16:
            note(groove, beat + 1.56, bass + 12, .34, .095, "bass")
            note(groove, beat + 2.1, bass + (7 if bar % 2 else 0), 1.21, .138, "bass")
            rhythm(groove, beat, bar, rng)

    melody(track, 8, CALL[:3], .108)
    melody(track, 16, CALL, .144)
    melody(track, 24, FALL, .138)
    melody(track, 32, [(0, 72, 1.4), (1.55, 71, .4), (2, 69, 2), (4.5, 66, .7),
                       (5.56, 69, .35), (6, 72, .95), (7.54, 76, .35), (8, 74, 2),
                       (10.55, 71, 1), (12, 69, 1), (13, 66, .48), (13.56, 75, 1.8)], .145)
    melody(track, 48, CALL, .154)
    # Leave beats 56-64 for the two competing answers.
    melody(track, 64, CALL[:4] + [(4, 66, 1), (5.55, 69, .43), (6, 75, 1.7),
                                  (8, 76, 2.3), (10.55, 71, .42), (11, 64, 3)], .122)
    room(track)
    track[:, -RATE//4:] *= np.linspace(1, 0, RATE//4)
    return track + groove


def compose(root):
    copyfile(__file__, root / "song.py")
    audio.write(root / "band.wav", band(), RATE)
    project = dict(version=1, rate=RATE, frames=frame(80), output="band",
                   nodes={"band": dict(op="sample", files={"audio": "band.wav"})},
                   metadata={"title": "Night Crossing"}, attachments={"program": "song.py"})
    regions = {name: [{"beat": start}, {"beat": end}] for name, start, end in [
        ("intro", 0, 16), ("theme", 16, 32), ("bridge", 32, 48), ("return", 48, 64),
        ("answer", 56, 64), ("coda", 64, 80)]}
    score = dict(tempo=TEMPO, regions=regions, takes={}, backing_gain=GAIN,
                 clips={"answer": dict(take="fall", span="answer", gain=GAIN, fade_out=frame(.28))})
    start, end = ep.span(project, score, "answer")
    for take, line in [("fall", FALL), ("rise", RISE)]:
        voice = np.zeros((2, end - start), np.float32)
        melody(voice, 0, line, .152)
        room(voice)
        score["takes"][take] = f"{take}.wav"
        audio.write(root / score["takes"][take], voice, RATE)

    first = ep.save_revision(ep.arrange(project, score), root / "A-fall.json",
                             decision=dict(region="answer", intent="Echo the theme down to D4"))
    edit = first.score
    edit["clips"]["answer"]["take"] = "rise"
    second = first.branch(root / "B-rise.json", score=edit,
                          decision=dict(region="answer", intent="Climb to A5 before the coda"))
    return first, second


def audition(root, store):
    first, second = ep.open_session(root)
    assert second.parent == first.id and first.diff(second)["clips"] == ["answer"]
    previews, mixes = {}, {}
    for revision in (first, second):
        name = revision.path.stem
        previews[name] = revision.preview("answer", store=store)
        run = revision.render(fresh=True, store=store)
        run.verify()
        mixes[name] = run.audio()
        assert audio.analyze(mixes[name], RATE)["peak"] < 1
        audio.write(root / f"{name}.wav", mixes[name], RATE)

    comparison = ep.compare_phrases(previews, match=True)
    report = comparison["report"]
    report["revisions"] = {rev.path.stem: rev.id for rev in (first, second)}
    start, stop = report["start"], report["stop"]
    a, b = mixes.values()
    np.testing.assert_array_equal(a[:, :start], b[:, :start])
    np.testing.assert_array_equal(a[:, stop:], b[:, stop:])
    assert not np.array_equal(a[:, start:stop], b[:, start:stop])
    for name, mix in mixes.items():
        np.testing.assert_array_equal(previews[name].audio(), mix[:, start:stop])
        audio.write(root / f"{name}-answer.wav", comparison["audio"][name], RATE)
    (root / "comparison.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    destination = Path("artifacts/song") / uuid4().hex
    with TemporaryDirectory() as work:
        ep.export_session(compose(Path(work)), destination)
    with TemporaryDirectory() as cache:
        audition(destination, Path(cache))
    print(destination)
