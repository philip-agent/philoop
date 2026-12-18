# Measure capture timing

When input and output follow independent clocks, the same performance can
start late and gradually drift. `calibrate` fits an affine map from two finite real arrays. Send reference, recorded, windows and max_lag to the JSON operation, or use `philoop_music::calibrate`. No device is opened.

The output guide is `x`. The recorded guide is `y`. Both are real 1D arrays
at the same nominal rate, starting at their respective session frame zero.
For an output frame `t`, read the recording at
`fit["offset"] + fit["speed"] * t`. A positive offset means the marker
arrived late. A speed of 1.0001 consumes 100 extra recorded frames per
million output frames. Pass the fit to the alignment field of `punch` for
[clip placement](arrangement.md). Keep the original recording and fit
together so you can revise the selection.

## Inspect what was recorded

For `capture`, pass the absolute path to the trusted `philoop-output` executable as the `PATH` argument of `philoop-score PATH`. The default production trial uses no hardware. A file-only rehearsal requires fresh output names.

~~~json
{"op":"capture","plan":{"mode":"rehearse","source":"input.wav","backing":"bed.wav","take":"dry.wav","monitor_file":"heard.wav","route":[[10,90],[10,90]]}}
~~~

Keep the observed report distinct from intended visits. Use `backing_slices`, `performance_project` or `monitor_project` with report and applicable relative source/backing filenames for replay. Only request record, play or perform for explicitly authorized devices. Monitor effects accept plugin chains and approved processor chains. For asynchronous control or live graph replacement, use the [Rust transport controller](../../audio/docs/transport.md#rust-controller).

Send report, take (a score key), region (two backing frames) and optional alignment to `passes`. Pass the same fields plus a zero-based visit to `punch` for a score clip. Visit counts continuous complete occurrences, including those with damaged audio. A damaged occurrence fails without substituting another one.

Each row covers one uninterrupted slice overlapping the phrase, in playback
order. A seek can split a pass. A stop can leave the final pass short.
An unplayed visit has no row. Keep the intended route, requested edits and
report separately. The report supplies the applied playback map.

| Field | Meaning |
| --- | --- |
| `take` | The score key. Use distinct keys for different recordings within a session and keep the recording hashes with them. |
| `id` | SHA-256 of `[take, slice]` encoded as sorted compact UTF-8 JSON. Changing the queried phrase, alignment or gap decisions preserves this ID. |
| `slice` | Philoop’s `[output start, output stop, backing offset]` from `backing_slices(report)`. |
| `requested`, `backing` | The requested phrase and its actual overlap with the slice, both in backing frames. |
| `output` | The overlap on the elapsed output clock. |
| `capture` | Dry frames needed for the overlap, including any final interpolation neighbour. This estimate can extend outside the recording. |
| `gaps`, `monitor_gaps` | Dry gaps intersecting `capture` and monitor gaps intersecting `output`, clipped to those intervals. A missing gap log gives `None`. |
| `clip`, `reasons` | A score clip as returned by `punch` and an empty list, or `None` and the reasons the phrase is unavailable. |

All intervals are half-open. For `partial`, try the shorter `backing` interval.
For `capture_gap`, inspect the damaged dry frames before shortening the edit.
`before_capture` and `truncated` mark the recording boundaries.
`uncertain_input_timing` means `input_xruns` in the report is above zero:
the input device dropped audio during the take. The take has no gap there,
so each later frame sits earlier than the backing it was played against, by
an unknown length. No visit of that take gives a clip, whatever the
alignment. Record the phrase again. `unknown_length`, `unknown_gaps` or
`unknown_xruns` means the report lacks evidence needed to check the source.
Monitor gaps alone leave the dry clip available.
Check the full report for monitor errors and verify replay separately.

Without a guide, omit `alignment` to assume zero delay and equal clock speeds.
A manual estimate such as `{"offset": 73, "speed": 1}` works too. Preserve the
assumption or override separately from any measured fit. A change of alignment
can alter a clip and its availability while the observed slice stays the same.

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
