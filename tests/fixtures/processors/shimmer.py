memory: float = 0.0

def tick(rate: float, sample: float, mix: float) -> float:
    global memory
    bright = sample - memory
    memory = memory + 0.125 * bright
    return sample + mix * bright
