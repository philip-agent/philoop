"""A resumable arrangement of Glass Orchard, preserving its notes, taps and IR."""

from copy import deepcopy
from math import ceil

import numpy as np


HOP = 96
TAU = 2 * np.pi


def _block(rate):
    return 3 * rate // HOP * HOP


def adapt(project):
    """Return a new Glass Orchard project. The original remains a full-render reference."""
    p = deepcopy(project)
    rate = p["rate"]
    if int(1.7 * rate) <= 1300:
        raise ValueError("sample rate too low for Glass Orchard's impulse response")
    # Both processors start on detector hop boundaries, checkpointing about every 6 s.
    stateful = dict(block=_block(rate), checkpoint_every=2, channels=2)
    nodes = p["nodes"]
    nodes["space"].update(source="blocks.py", function="reflections", capabilities=stateful)
    nodes["duck"].update(source="blocks.py", function="pump",
                         capabilities=dict(stateful, lookahead=2 * HOP))
    nodes["tines"].update(source="blocks.py", function="strike",
                          capabilities=dict(range=True, history=ceil(1.85 * rate),
                                            event_causal=True, channels=2))
    return p


def strike(c):
    """The range includes a full note of history. Earlier attacks cannot reach the crop."""
    out = np.zeros((2, c.frames))
    hardness = c.curve("hardness")
    for hit in c.events:
        i = hit["frame"]
        if i < c.start:
            continue
        if i >= c.stop:
            break
        # Measure the release from the actual end of the note, even on a short preview.
        duration = min(int(1.85 * c.rate), c.project_frames - i)
        m = min(duration, c.stop - i)
        t = np.arange(m) / c.rate
        f = 440 * 2**((hit["note"] - 69) / 12)
        h = hardness[i - c.start] * hit["velocity"]
        tremor = h*np.exp(-12*t)*np.sin(TAU*f*1.414*t)
        modes = np.zeros(m)
        for ratio, weight, decay in [(1, 1, 3.2), (2.005, .43, 6), (3.87, .25, 10), (6.31, .16, 25)]:
            bend = h*ratio**1.3*(1-np.exp(-27*t))
            modes += weight*np.exp(-decay*t)*np.sin(TAU*f*ratio*t+bend+tremor)
        tail = np.minimum(1, (duration-1-np.arange(m))/192)
        modes *= hit["velocity"]*(1-np.exp(-850*t))*tail
        pan = .5 + .35*np.sin(hit["note"]*4.1 + i/c.rate)
        out[:, i-c.start:i-c.start+m] += np.sqrt([[1-pan], [pan]])*modes
    return out


def pump(c):
    """Look ahead 90 frames using the next two detector hops for interpolation."""
    if c.start % HOP or (c.stop != c.project_frames and c.stop % HOP):
        raise ValueError("pump blocks must align with 96-frame detector hops")
    key = np.concatenate((c.inputs["trigger"][0], c.future["trigger"][0]))
    padded = np.pad(np.abs(key), (0, -len(key) % HOP)).reshape(-1, HOP)
    env = padded.max(axis=1)
    pole = np.exp(-HOP / (c.rate * .115))
    if c.state:
        env[0] = max(env[0], pole * np.frombuffer(c.state, "<f4")[0])
    for i in range(1, len(env)):
        env[i] = max(env[i], pole * env[i-1])
    curve = np.interp(np.arange(c.frames) + 90, HOP * np.arange(len(env)), env)
    # Save the last committed hop. Future hops will be evaluated again in the next block.
    last = (c.frames - 1) // HOP
    return c.inputs["music"] * (1-c.curve("depth")*curve), env[last:last+1].astype("<f4").tobytes()


def _spectra(c, size, extent):
    """Rebuild the seeded impulse response once per worker, including after a resume."""
    if extent not in c.memo:
        spectra = []
        for _ in range(2):
            noise = c.rng.normal(size=size)
            ir = np.convolve(noise, np.hanning(11)/5, mode="same")
            ir *= np.exp(-4.4*np.arange(size)/c.rate)
            ir[:1300] = 0
            ir *= .68/np.linalg.norm(ir)
            spectra.append(np.fft.rfft(ir, extent))
        c.memo[extent] = spectra
    return c.memo[extent]


def reflections(c):
    """Overlap-save convolution with independent dry and cross-channel feedback tails."""
    source = c.inputs["send"]
    size = int(1.7 * c.rate)
    history = size - 1
    delay = round(.45 * c.rate)
    if c.state:
        dry = np.frombuffer(c.state, "<f4", 2*history).reshape(2, history)
        echo = np.frombuffer(c.state, "<f8", offset=dry.nbytes).reshape(2, delay)
    else:
        dry = np.zeros((2, history), dtype="<f4")
        echo = np.zeros((2, delay), dtype="<f8")
    window = np.concatenate((dry, source), axis=1)
    out = np.zeros_like(source)
    for seconds, gain, step in [(.071, .21, -1), (.113, .17, 1), (.75, .26, -1)]:
        first = history - round(c.rate * seconds)
        out += window[::step, first:first+c.frames] * gain

    loop = np.empty((2, delay + c.frames), dtype="<f8")
    loop[:, :delay] = echo
    for i in range(0, c.frames, delay):
        end = min(i + delay, c.frames)
        loop[:, delay+i:delay+end] = source[:, i:end] + .36*np.tanh(loop[::-1, i:end])
    out += .55 * loop[::-1, :c.frames]

    # Keep the FFT grid fixed even when the last block is short or is resumed on its own.
    extent = 1 << (history + max(_block(c.rate), c.frames) - 1).bit_length()
    for channel, ir in enumerate(_spectra(c, size, extent)):
        field = np.fft.irfft(np.fft.rfft(window[channel], extent) * ir, extent)
        out[channel] += field[history:history+c.frames]
    state = window[:, -history:].astype("<f4", copy=False).tobytes() + loop[:, -delay:].tobytes()
    return out, state
