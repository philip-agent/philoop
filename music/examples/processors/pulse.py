phase: float = 0.0

def tick(rate: float, freq: float, gate: float, level: float) -> float:
    global phase
    phase = phase + freq / rate
    if phase >= 1.0:
        phase = phase - 1.0
    sample = -0.25
    if phase < 0.25:
        sample = 0.75
    return gate * sample * level
