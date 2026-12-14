"""An original, editable 16-bar song and the blank project template."""

import shutil
import wave
from pathlib import Path

import endpin as ep
import numpy as np

VOICES = {"Keys": "Glass Keys", "Pad": "Velvet Pad", "Bass": "Sub Bass", "Pluck": "Ripple Arp"}
RATE = 48000


def _samples(folder, beat):
    """Make two synthetic PCM takes. Neither file comes from an audio device."""
    rng = np.random.default_rng(41)
    length = beat(16)

    def write(name, data):
        with wave.open(str(folder / name), "wb") as out:
            out.setparams((1, 2, RATE, 0, "NONE", ""))
            out.writeframes((np.clip(data, -1, 1) * 32767).astype("<i2").tobytes())

    drum = np.zeros(length)
    t = np.arange(int(.36 * RATE)) / RATE
    kick = .47 * np.sin(2 * np.pi * (53 * t + 2.5 * (1 - np.exp(-55 * t)))) * np.exp(-12 * t)
    snare = (.23 * np.sin(2 * np.pi * 183 * t) + .13 * rng.normal(size=len(t))) * np.exp(-20 * t)
    hat = np.diff(rng.normal(size=len(t) + 1)) * np.exp(-60 * t) * .047

    def hit(position, sound):
        start = beat(position)
        drum[start:start + len(t)] += sound[:length - start]

    for bar in range(4):
        for i in (0, 1.75, 2.5 if bar % 2 else 2):
            hit(bar * 4 + i, kick)
        for i in (1, 3):
            hit(bar * 4 + i, snare)
        for i in range(8):
            hit(bar * 4 + i * .5, hat * (.45 if i % 2 == 0 else 1))
    write("Pocket.wav", drum)
    noise = rng.normal(size=beat(8))
    air = np.convolve(noise, np.hanning(18) / 18, "same")
    x = np.linspace(0, 1, len(air))
    write("Swell.wav", air * .46 * np.sin(np.pi * x) ** 2 * (.8 + .2 * np.cos(16 * np.pi * x)))


def create(folder, *, demo=True, bpm=108, bars=16, seconds=None):
    """Return a compiled score. The caller owns a fresh, private media directory."""
    tempo = [[0, bpm]]

    def beat(value):
        return ep.beat_frame(RATE, value, tempo)

    def span(start, stop):
        return [{"beat": start}, {"beat": stop}]

    folder.mkdir()
    shutil.copyfile(Path(__file__).with_name("voices.py"), folder / "Keys.py")
    song = ep.new_song(frames=beat(bars * 4) if seconds is None else seconds * RATE, rate=RATE)
    score = song["metadata"]["arrangement"]["score"]
    score["tempo"] = tempo
    for i, voice in enumerate(VOICES):
        key = f"{i + 1:02d}"
        score["tracks"]["backing" if not i else key] = dict(
            name=VOICES[voice], instruments=[key], gain=[.9, .72, .84, .8][i], pan=[0, -.12, 0, .18][i])
        score["instruments"][key] = dict(op="python", source=f"{folder.name}/Keys.py",
                                         params=dict(voice=voice, delay=beat(.75)))
    if not demo:
        return ep.arrange(song, score)

    for i, name in enumerate(("Intro", "Verse", "Chorus", "Outro")):
        score["regions"][name] = span(i * 16, (i + 1) * 16)

    def add(voice, pitch, start, duration, velocity):
        key = f"n{len(score['notes']):03d}"
        score["notes"][key] = dict(instrument=voice, pitch=pitch, velocity=velocity,
                                   span=span(start, start + duration))

    # Fmaj9, Am7, Cmaj7, G6. The last phrase resolves back to C.
    chords = [(53, 60, 64, 69), (57, 60, 64, 67), (52, 59, 62, 67), (55, 59, 62, 64)]
    melody = [(72, 76, 79, 76, 69), (72, 76, 74, 72, 67),
              (67, 71, 74, 76, 79), (76, 74, 71, 69, 67)]
    for bar in range(16):
        base = bar * 4
        chord = chords[bar % 4]
        line = melody[bar % 4]
        if 8 <= bar < 12:
            line = line[1:] + line[:1]
        if bar == 15:
            line = (76, 74, 72)
        for i, pitch in enumerate(line):
            add("01", pitch, base + (0, .75, 1.5, 2.5, 3)[i],
                (.68, .46, .84, .4, .68)[i] if bar != 15 or i < 2 else 2, (92, 73, 84, 69, 80)[i])
        if bar < 14:
            for pitch in chord:
                add("02", pitch, base, 3.87, 70)
        if 4 <= bar < 14:
            low = (41, 33, 36, 31)[bar % 4]
            for delay, length, jump in [(0, 1.32, 0), (1.75, .58, 12), (2.5, 1.23, 0)]:
                add("03", low + jump, base + delay, length, 85)
        if 2 <= bar < 6 or 8 <= bar < 13:
            for step, index in enumerate((0, 2, 1, 3, 2, 1, 2, 3)):
                add("04", chord[index] + 12, base + step * .5, .32, 55 if step % 2 else 72)

    _samples(folder, beat)
    for key, title, take, positions in [
        ("05", "Pocket Drums", "Pocket", [(16, 32), (32, 48)]),
        ("06", "Air Swell", "Swell", [(12, 20), (28, 36), (44, 52)])]:
        score["tracks"][key] = dict(name=title, gain=.81)
        score["takes"][take] = f"{folder.name}/{take}.wav"
        for i, (left, right) in enumerate(positions):
            score["clips"][f"{take} {i + 1}"] = dict(track=key, take=take, span=span(left, right))
    return ep.arrange(song, score)
