"""Sources for Glass Orchard. All oscillators are defined in sample time."""

import numpy as np

TAU = 2 * np.pi


def strike(c):
    """Dispersive tine struck with felt. Modulate inharmonicity and coupling per note."""
    out = np.zeros((2, c.frames))
    hardness = c.curve("hardness")
    for hit in c.events:
        i = hit["frame"]
        m = min(int(1.85*c.rate), c.frames-i)
        t = np.arange(m)/c.rate
        f = 440*2**((hit["note"]-69)/12)
        h = hardness[i] * hit["velocity"]
        tremor = h*np.exp(-12*t)*np.sin(TAU*f*1.414*t)
        modes = np.zeros(m)
        for ratio, weight, decay in [(1, 1, 3.2), (2.005, .43, 6), (3.87, .25, 10), (6.31, .16, 25)]:
            # The higher resonances sharpen on the attack and relax into tune.
            bend = h*ratio**1.3*(1-np.exp(-27*t))
            modes += weight*np.exp(-decay*t)*np.sin(TAU*f*ratio*t+bend+tremor)
        tail = np.minimum(1, (m-1-np.arange(m))/192)
        modes *= hit["velocity"]*(1-np.exp(-850*t))*tail
        pan = .5 + .35*np.sin(hit["note"]*4.1 + i/c.rate)
        out[:, i:i+m] += np.sqrt([[1-pan], [pan]])*modes
    return out


def bloom(c):
    """A pair of slightly detuned reeds moving through a four-channel field."""
    field = np.zeros((4, c.frames))
    for hit in c.events:
        i = hit["frame"]
        m = min(round(c.rate*3.48), c.frames-i)
        t = np.arange(m)/c.rate
        env = (1-np.exp(-5*t))*np.minimum(1, np.maximum(0, (3.4-t)/1.2))**2
        for j, note in enumerate(hit["notes"]):
            f = 440*2**((note-69)/12)
            for sign in (-1, 1):
                p = TAU*f*(1+sign*.002)*t + c.rng.uniform(-np.pi, np.pi)
                y = np.sin(p) + .22*np.sin(2*p) + .11*np.sin(3*p)
                field[(j + (sign == 1) + hit["rotation"]) % 4, i:i+m] += env*y
    return field


def bass(c):
    y = np.zeros(c.frames)
    for e in c.events:
        i = e["frame"]
        t = np.arange(min(e["length"], c.frames-i))/c.rate
        phase = TAU*440*2**((e["note"]-69)/12)*t
        envelope = (1-np.exp(-170*t))*np.minimum(1, (t[-1]-t)*14)*np.exp(-1.2*t)
        y[i:i+len(t)] += np.tanh(1.35*np.sin(phase)+.45*np.sin(phase*2)*np.exp(-4*t))*envelope
    return y


def drum(c):
    y = np.zeros(c.frames)
    for hit in c.events:
        i = hit["frame"]
        t = np.arange(min(int(c.rate*.5), c.frames-i))/c.rate
        p = TAU*(49*t+3.1*(1-np.exp(-42*t)))
        y[i:i+len(t)] += hit["velocity"]*np.sin(p)*np.exp(-10*t)*(1-np.exp(-2500*t))
    return y


def air(c):
    stereo = np.zeros((2, c.frames))
    for e in c.events:
        i = e["frame"]
        length = min(int(c.rate*.28), c.frames-i)
        t = np.arange(length)/c.rate
        n = c.rng.standard_normal(length+2)
        if e["rim"]:
            a = (n[2:]-n[:-2])*.34 + .5*np.sin(TAU*t*204)*np.exp(-16*t)
            a *= np.exp(-28*t)*(1+.7*np.sin(176*t))
        else:
            a = np.diff(n, n=2)*.15*np.exp(-e["decay"]*t)
        pan = c.rng.uniform(.25, .75)
        stereo[:, i:i+length] += np.sqrt([[pan], [1-pan]])*e["velocity"]*a*(1-np.exp(-1500*t))
    return stereo
