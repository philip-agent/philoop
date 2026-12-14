phase: float = 0.0
air: float = 0.0


def tick(rate: float, freq: float, gate: float, level: float, edge: float) -> float:
    global phase, air
    phase = phase + freq / rate
    if phase >= 1.0:
        phase = phase - 1.0
    air = air + 0.02 * (gate - air)
    wave = 2.0 * phase - 1.0
    return 0.54 * air * level * (wave + edge * (wave * wave * wave - wave))
