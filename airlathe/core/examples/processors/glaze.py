tail: float = 0.0

def tick(rate: float, sample: float, drive: float) -> float:
    global tail
    delta = sample - tail
    tail = tail + (0.1 + 0.5 * drive) * delta
    return sample + drive * (tail - sample)
