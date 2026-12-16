phase: float = 0.0
breath: float = 0.0

def curve(x: float) -> float:
    return x * (1.5 - 0.5 * x * x)

def tick(rate: float, freq: float, gate: float, level: float) -> float:
    global phase, breath
    phase = phase + freq / rate
    if phase >= 1.0:
        phase = phase - 1.0
    breath = breath + (gate - breath) * 0.0125
    return curve(2.0 * phase - 1.0) * breath * level
