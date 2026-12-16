memory: float = 0.0


def tick(rate: float, sample: float, drive: float) -> float:
    global memory
    memory = memory + 0.06 * (sample - memory)
    return sample + drive * (memory - sample)
