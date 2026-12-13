# Measure capture timing

When input and output follow independent clocks, the same performance can
start late and gradually drift. `ep.calibrate` estimates one affine map from
a dedicated loopback channel. It reads arrays and never opens a device.

```python
import numpy as np
import endpin as ep

t = np.arange(100000)
x = np.random.default_rng(7).normal(0, .05, len(t))
y = np.interp((t - 123.3) / 1.0001, t, x)
fit = ep.calibrate(x, y, windows=[[1000, 1512], [48000, 48512], [98000, 98512]],
                   max_lag=3000)
assert abs(fit["offset"] - 123.3) < .25
assert abs(fit["drift_ppm"] - 100) < 3
```

The output guide is `x`. The recorded guide is `y`. Both are real 1D arrays
at the same nominal rate, starting at their respective session frame zero.
For an output frame `t`, read the recording at
`fit["offset"] + fit["speed"] * t`. A positive offset means the marker
arrived late. A speed of 1.0001 consumes 100 extra recorded frames per
million output frames. Pass the fit to `ep.punch(..., alignment=fit)` for
[clip placement](arrangement.md). Keep the original recording and fit
together so you can revise the selection.

## Choosing and checking markers

* Use an isolated guide that shares the input clock and timing path of the
  material you want to align. Keep this signal out of the musical mix.
  Include distinct broadband markers near the beginning and end of the
  take, and more between them. Measure each take independently.
* Give at least two ordered, nonoverlapping `[start, stop)` intervals in the
  output guide, each at least 16 frames. Try 512 frames for noise markers.
  Choose a positive integer `max_lag` large enough to cover both latency
  and accumulated drift. The search tests complete recorded windows within
  that many frames of the reference start in either direction.
* Each window reports its measured lag, signed normalized correlation and
  strongest competing peak magnitude. The estimator removes DC, tolerates
  gain changes and accepts a consistent polarity inversion. It rejects
  correlations below 0.65 in magnitude and competitors within 0.1 of the
  peak. One same-polarity adjacent sample can share a peak below 0.9.
  Interior fractional lags use a local parabolic estimate.
* The fit uses window centers. It rejects drift over 1% or any lag residual
  over 0.75 frames. `max_error` reports the largest residual in frames.
  Two markers determine a line exactly, so use at least three to test that
  assumption. Check the capture report for gaps and inspect measurements
  near the search boundary. A fit cannot reconstruct lost samples, remove
  monitoring delay or establish timing for another signal path.
