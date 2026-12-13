import numpy as np
from airlathe.network import Node, run


def orbit(c):
    """Moving quad-to-stereo decoder."""
    a, b, d, e = c.inputs["quad"]
    move = c.curve("move")
    return np.stack([a+.53*b+move*e+(1-move)*d, d+.53*e+move*b+(1-move)*a])


def pump(c):
    """An offline lookahead ducking envelope derived from the actual kick signal."""
    key = np.abs(c.inputs["trigger"][0])
    hop = 96
    padded = np.pad(key, (0, -len(key) % hop)).reshape(-1, hop)
    env = np.maximum(0, padded.max(axis=1))
    pole = np.exp(-hop/(c.rate*.115))
    for i in range(1, len(env)):
        env[i] = max(env[i], pole*env[i-1])
    curve = np.interp(np.arange(len(key))+90, hop*np.arange(len(env)), env)
    return c.inputs["music"] * (1-c.curve("depth")*curve)


def reflections(c):
    """Cross-channel irregular early returns, a dotted delay and a diffuse decaying field."""
    source = c.inputs["send"]
    out = np.zeros_like(source)
    for index, delay in enumerate([.071, .113, .75]):
        n = round(c.rate*delay)
        out[:, n:] += source[::-1 if index%2 == 0 else 1, :-n]*[.21,.17,.26][index]
    # Echoes swap sides on every trip around this delayed feedback loop.
    def bounce(span, ports):
        return source[:, span] + .36*np.tanh(ports["echo"][::-1])

    delay = round(.45*c.rate)
    loop = run(c.frames, {"tap": Node(2, {"echo": ("tap", delay)}, bounce)}, block=4096)
    out[:, delay:] += .55*loop["tap"][::-1, :-delay]
    size = int(1.7*c.rate)
    extent = 1 << (c.frames+size-1).bit_length()
    for j in range(2):
        noise = c.rng.normal(size=size)
        ir = np.convolve(noise, np.hanning(11)/5, mode="same")
        ir *= np.exp(-4.4*np.arange(size)/c.rate)
        ir[:1300] = 0
        ir *= .68/np.linalg.norm(ir)
        spectrum = np.fft.rfft(source[j], extent)*np.fft.rfft(ir, extent)
        out[j] += np.fft.irfft(spectrum, extent)[:c.frames]
    return out
