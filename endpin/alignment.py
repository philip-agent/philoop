"""Estimate a capture clock from isolated loopback markers, without device access."""

def _center(signal):
    import numpy as np

    x = signal.astype(np.float64)
    peak = np.max(np.abs(x))
    if not peak or not np.isfinite(peak):
        raise ValueError("silent or invalid guide channel")
    x /= peak
    x -= x.mean()
    return x


def _match(reference, recorded, start, stop, max_lag):
    import numpy as np

    width = stop - start
    lo = max(0, start - max_lag)
    hi = min(len(recorded) - width, start + max_lag)
    if hi < lo:
        raise ValueError(f"no complete capture window near frame {start}")
    x = _center(reference[start:stop])
    y = _center(recorded[lo:hi + width])
    power = x @ x
    if power < 1e-12:
        raise ValueError(f"silent or constant reference near frame {start}")

    # Only valid shifts are used, so no circular wrap enters the dot products.
    n = 1 << (len(y) - 1).bit_length()
    dots = np.fft.irfft(np.fft.rfft(y, n) * np.fft.rfft(x, n).conj(), n)[:hi - lo + 1]

    def sums(values):
        prefix = np.concatenate(([0.], values.cumsum()))
        return prefix[width:] - prefix[:-width]

    energy = sums(y * y) - sums(y)**2 / width
    valid = energy > 32 * np.finfo(float).eps * len(y)
    correlations = np.zeros_like(dots)
    correlations[valid] = dots[valid] / np.sqrt(power * energy[valid])
    np.clip(correlations, -1, 1, out=correlations)
    i = int(np.argmax(np.abs(correlations)))
    peak = float(correlations[i])
    if abs(peak) < .65:
        raise ValueError(f"weak guide correlation near frame {start}")

    # A fractional delay can split one peak over two adjacent frames.
    signed = correlations * np.sign(peak)
    other = np.abs(signed)
    other[i] = 0
    j = int(np.argmax(other))
    # Two near-perfect matches or a broad plateau cannot locate a marker.
    if abs(i - j) == 1 and abs(peak) < .9 and signed[j] > 0:
        other[j] = 0
    runner = float(other.max())
    if abs(peak) - runner < .1:
        raise ValueError(f"ambiguous guide correlation near frame {start}")
    lag = float(lo + i - start)
    if 0 < i < len(signed) - 1 and abs(peak) < .999999:
        a, b, c = signed[i - 1:i + 2]
        lag += float((c - a) / (2 * (2*b - a - c)))
    return dict(start=start, stop=stop, lag=lag, correlation=peak, runner_up=runner)


def calibrate(reference, recorded, *, windows, max_lag):
    """Fit recorded_position = offset + speed * output_frame from 1D loopback channels."""
    import numpy as np

    reference = np.asarray(reference)
    recorded = np.asarray(recorded)
    for signal in (reference, recorded):
        if (signal.ndim != 1 or not signal.size or signal.dtype.kind not in "fiu"
                or not np.isfinite(signal).all()):
            raise ValueError("expected finite real 1D guide channels")
    if type(max_lag) is not int or max_lag <= 0:
        raise ValueError("max_lag must be a positive integer frame count")
    if not isinstance(windows, (list, tuple)) or len(windows) < 2:
        raise ValueError("supply at least two separate reference windows")
    matches = []
    end = 0
    for pair in windows:
        if (not isinstance(pair, (list, tuple)) or len(pair) != 2
                or any(type(x) is not int for x in pair)
                or not end <= pair[0] <= pair[1] - 16 or pair[1] > len(reference)):
            raise ValueError("expected ordered, disjoint reference windows of at least 16 frames")
        start, end = pair
        matches.append(_match(reference, recorded, start, end, max_lag))

    polarity = 1 if matches[0]["correlation"] > 0 else -1
    if any(m["correlation"] * polarity < 0 for m in matches):
        raise ValueError("inconsistent guide polarity")
    centers = np.array([(m["start"] + m["stop"] - 1) / 2 for m in matches])
    lags = np.array([m["lag"] for m in matches])
    t = centers - centers.mean()
    slope = float(t @ (lags - lags.mean()) / (t @ t))
    offset = float(lags.mean() - slope * centers.mean())
    error = float(np.max(np.abs(lags - (offset + centers * slope))))
    if abs(slope) > .01 or error > .75:
        raise ValueError("inconsistent guide timing or excessive clock drift")
    return dict(offset=offset, speed=1 + slope, drift_ppm=slope * 1e6, polarity=polarity,
                max_error=error, windows=matches)
