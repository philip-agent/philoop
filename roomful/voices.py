"""Standalone instruments for the Roomful starter song. Runs inside Airlathe."""

import numpy as np


def process(c):
    voice = c.params["voice"]
    stops = {e["note_id"]: e["frame"] for e in c.events if e["midi"][0] >> 4 == 8}
    signal = np.zeros(c.frames)
    for event in c.events:
        status, pitch, velocity = event["midi"]
        if status >> 4 != 9:
            continue
        start = event["frame"]
        gate = (stops.get(event["note_id"], c.frames) - start) / c.rate
        release = {"Keys": .72, "Pad": .85, "Bass": .09, "Pluck": .35}[voice]
        stop = min(c.frames, start + round((gate + release) * c.rate))
        t = np.arange(stop - start) / c.rate
        phase = 2 * np.pi * 440 * 2 ** ((pitch - 69) / 12) * t
        attack = .19 if voice == "Pad" else .006
        envelope = np.minimum(t / attack, 1) * np.maximum(0, 1 - np.maximum(t - gate, 0) / release) ** 2
        if voice == "Keys":
            tine = np.sin(phase * 2.003) * np.exp(-6 * t)
            tone = np.sin(phase + .82 * tine) + .32 * np.sin(phase * 1.002) + .23 * tine
            tone *= .16 * np.exp(-1.65 * t)
        elif voice == "Pad":
            tone = (np.sin(phase * .997) + np.sin(phase * 1.003)
                    + .38 * np.sin(phase * 2.001) + .14 * np.sin(phase * 3)) * .041
        elif voice == "Bass":
            tone = .23 * np.tanh(1.4 * np.sin(phase) + .46 * np.sin(2 * phase))
        else:
            tone = .12 * (np.sin(phase) + .42 * np.sin(phase * 3)) * np.exp(-13 * t)
        signal[start:stop] += tone * envelope * velocity / 110

    stereo = np.stack([signal, signal])
    if voice != "Bass":
        delay = c.params["delay"]
        for repeat, level in enumerate((.24, .15, .09, .055), 1):
            shift = delay * repeat
            if 0 < shift < c.frames:
                stereo[repeat % 2, shift:] += signal[:-shift] * level
    fade = min(c.frames, int(.06 * c.rate))
    if fade:
        stereo[:, -fade:] *= np.linspace(1, 0, fade)
    return stereo
