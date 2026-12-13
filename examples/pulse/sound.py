import numpy as np


def process(c):
    out = np.zeros(c.frames)
    for hit in c.events:
        start = hit["frame"]
        t = np.arange(c.frames - start) / c.rate
        phase = 2*np.pi*hit["hz"]*t
        out[start:] += .4*np.sin(phase + 2*np.sin(3.01*phase)*np.exp(-15*t))*np.exp(-9*t)
    return out


def echo(c):
    mono = c.inputs["dry"][0]
    stereo = np.stack([mono, mono])
    for channel, delay in enumerate((9213, 13779)):
        stereo[channel, delay:] += c.params["gain"]*mono[:-delay]
    return stereo
