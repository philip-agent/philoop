"""Synthesis and effects for Seven Steps Offshore."""

import numpy as np


def strike(c):
    """Stereo event player. The brush is a WAV, the pitched voices are synthesized."""
    out = np.zeros((2, c.frames))
    kind = c.params["voice"]
    for e in c.events:
        start = e["frame"]
        n = min(e["length"], c.frames - start)
        t = np.arange(n) / c.rate
        pan = e["pan"]
        if kind == "brush":
            x = c.inputs["grain"][0]
            idx = np.arange(n) * c.rng.uniform(0.87, 1.16)
            y = np.interp(idx, np.arange(n), x[:n], right=0)
        elif kind == "kick":
            phase = 2 * np.pi * (49 * t + 2.9 * (1 - np.exp(-45 * t)))
            y = np.sin(phase) * np.exp(-11 * t)
        else:
            phase = 2 * np.pi * t * 440 * 2 ** ((e["pitch"] - 69) / 12)
            if kind == "bass":
                y = np.tanh(1.5 * np.sin(phase) + 0.4 * np.sin(2 * phase))
                y *= (1 - np.exp(-160 * t)) * np.exp(-2 * t)
            else:
                # A struck tine. The inharmonic partials fade before the fundamental.
                mod = 1.8 * np.sin(3.51 * phase) * np.exp(-14 * t)
                y = np.sin(phase + mod) + 0.28 * np.sin(2.004 * phase)
                y *= (1 - np.exp(-550 * t)) * np.exp(-4.2 * t)
        y *= np.minimum(1, (n - 1 - np.arange(n)) / (0.012 * c.rate))
        gains = np.sqrt([1 - pan, 1 + pan])
        out[:, start:start + n] += gains[:, None] * e["amp"] * y
    return out


def foam(c):
    """Throw selected phrases across the stereo field on a dotted eighth."""
    src = c.inputs["dry"] * c.curve("send")
    wet = np.zeros_like(src)
    for i in range(1, 6):
        delay = c.params["frames"] * i
        tap = src[::-1] if i % 2 else src
        wet[:, delay:] += tap[:, :-delay] * 0.55 ** i
    return wet
