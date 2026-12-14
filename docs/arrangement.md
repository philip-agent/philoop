# Score and arrangement

Call `arrange(project, score)` or send `{"op":"arrange","project":...,"score":...}` to compile a new graph. Load a sealed parent through verify first. The backing stays in the project. Recompilation protects the digest of generated score/ nodes and preserves downstream routing. All takes remain declared, including unused alternatives.

At 48 kHz and 120 bpm this score crossfades two takes for five milliseconds around beat six.

~~~json
{
  "tempo":[[0,120],[8,100]],
  "regions":{"chorus":[{"beat":4},{"beat":8}]},
  "tracks":{"voice":{"gain":0.8}},
  "takes":{"a":"takes/01.wav","b":"takes/02.wav"},
  "clips":{
    "opening":{"track":"voice","take":"a","span":[96000,144120],"fade_out":240},
    "answer":{"track":"voice","take":"b","span":[143880,192000],"offset":47880,"fade_in":240}
  }
}
~~~

* Tempo starts at beat zero. Changes are strictly increasing. Decimal numbers and fractions such as `"7/3"` integrate exactly with one ties-up rounding to frames. The default is 120 bpm. An integer endpoint is a fixed frame, a beat object moves with tempo. All spans are nonempty and half-open.
* `span` takes score, rate, frames and interval. `route` resolves 1–65,536 named or inline visits. `retime` takes interval and new_span in frames and returns the old units, detaching named spans. `beat_frame` takes score, rate and beat.
* Overlapping clips sum. Offset counts source frames. Elapsed project frame t reads offset + t × source rate × speed / project rate with linear interpolation and silence outside the recording. Speed defaults to one, zero holds, negative reads backward. Pitch follows speed. Gain is linear. Fades count project frames and include both endpoints. Each is zero or at least two frames, and both must fit.
* `backing_gain` scales the original output. Omit tracks on plain arrangements to preserve source width. See [mixer](mixer.md) for stereo scores. Use the [Batch path](listening.md) for graph operations beyond native routing.
