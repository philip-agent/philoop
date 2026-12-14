# Arrange takes over a project

Keep the musical decision in a score. A region says where the chorus is, a
take names one source recording, and a clip selects a passage. Change a
selection and recompile to compare versions against the same backing.
`ep.arrange(project, score)` takes two dictionaries and returns a new
Airlathe version 1 graph. Compilation reads no files. For a [saved
revision](revisions.md), use `revision.branch(path, score=score)` or edit
`revision.project` and recompile. This keeps the previous decision intact.

For a stereo [track mixer](mixer.md), add a `tracks` map. A clip can
select a track by ID. A track can carry [editable notes](notes.md) through
an instrument and an ordered effects chain. The [workspace](workspace.md)
compiles score edits automatically. Scores without `tracks` keep their
existing output width and generated node identities.

## Comp two performances

Assume a 48 kHz project at least 192,000 frames long. Both takes start at the
chorus downbeat and share its clock. Use the first two beats of A and the last
two of B. Overlap them for 240 frames, or 5 ms, around the cut.

```python
from copy import deepcopy
from pathlib import Path
import airlathe as al
import endpin as ep

root = Path("song")
project = al.load(root / "backing.json")
score = {
    "tempo": [[0, 120], [8, 100]],
    "regions": {"chorus": [{"beat": 4}, {"beat": 8}]},
    "takes": {"a": "takes/01.wav", "b": "takes/02.wav"},
}
start, stop = ep.span(project, score, "chorus")
cut = ep.beat_frame(project["rate"], 6, score["tempo"])
score["clips"] = {
    "opening": dict(take="a", span=[start, cut + 120], fade_out=240),
    "answer": dict(take="b", span=[cut - 120, stop], fade_in=240,
                   offset=cut - 120 - start),
}
p = ep.arrange(project, score)
al.save(p, root / "comp.json")
run = al.render(p, root=root)
other = deepcopy(p["metadata"]["arrangement"]["score"])
other["clips"]["answer"]["take"] = "a"
alternative = ep.arrange(p, other)
excerpt = al.preview(alternative, root=root, base=run, start=start, stop=stop)
excerpt.export(root / "alternative.wav")
```

## Time and audio

* `tempo` defaults to `[[0, 120]]`. Each pair sets BPM at an absolute beat.
  The first beat must be zero. List further changes in strictly increasing
  order. Beats and BPM accept JSON numbers or fractions such as `"7/3"`.
  Conversion integrates piecewise constant tempo using rational arithmetic
  and rounds once to the nearest sample, ties up. Supply your own meter or
  phrase logic when generating beat numbers.
* `regions` maps names to nonempty, half-open `[start, stop]` intervals
  within the project. Use absolute integer frames or `{"beat": value}` at
  either end. Only beat positions move with tempo. Resolve them again when
  rebuilding decisions that use frame arithmetic. `ep.span` accepts a region
  name or an inline interval.
* `takes` maps names to project-relative WAV paths. Each named entry in
  `clips` requires a `take` name and a `span`. Overlapping clips sum.
  `offset` is a nonnegative integer frame in the source (default zero).
  `speed` and linear `gain` default to one. For elapsed project frames `t`,
  the sample node reads `offset + t * source_rate * speed / project_rate`
  with linear interpolation and silence outside the file. Speed is signed
  varispeed. Pitch follows speed, zero holds the offset sample and a negative
  value reads backwards. For example, `speed=0.5` plays an octave lower
  over the same clip span. A tempo edit can move a cut without changing speed.
* `fade_in` and `fade_out` count project frames. Each defaults to zero or
  accepts at least two frames. Together they must fit in the clip. Each
  linear fade includes both endpoint samples. Overlap by the fade length
  for complementary gains. The optional score field `backing_gain` scales
  the original project output and defaults to one.

## Loop a region and select a pass

Use the project rate and a backing WAV exported from frame zero. The
[complete example](../examples/production.py) also generates the rehearsal
input, captures a guide and checks replay.

~~~python
from copy import deepcopy
import airlathe as al
import endpin as ep

song = al.load("song.json")
score = deepcopy(song["metadata"]["arrangement"]["score"])
order = ep.route(song, ["chorus"] * 3)
al.render("song.json").export("backing.wav")
report = al.rehearse("source.wav", "dry.wav", backing="backing.wav",
                     route=order, monitor_file="heard.wav")
score.setdefault("takes", {})["session"] = "dry.wav"
score.setdefault("clips", {})["answer"] = ep.punch(report, "session", order[0], visit=1)
al.save(ep.arrange(song, score), "second-pass.json")
~~~

Use a rehearsal source long enough for three passes. A route contains
1–65,536 named or inline spans. Pass an explicit `score=` to `ep.route`
if you have not compiled it yet. Airlathe receives only frame pairs.
The backing can jump while the recording keeps advancing. Iterate
`al.backing_slices(report)` to inspect the actual output-to-backing map.

`ep.punch` counts from zero among uninterrupted visits covering the entire
requested phrase in one slice. It selects a clip after capture and leaves
the whole dry take intact. Supply `alignment=ep.calibrate(...)` from a
[recorded guide](alignment.md) when the recording and output clocks differ.
The default assumes zero offset and equal clock speeds. The first source
position rounds to the nearest frame. The clip advances at the fitted speed.
Leave room for latency after the last pass. A missing visit, truncated source
or capture gap within a selection raises an error.

## Editing and storage

The compiler reserves `metadata.arrangement` and node names under `score/`.
Use object metadata or leave it absent. Read the original decision from
`metadata.arrangement.score`. Rendering uses the compiled nodes, so call
`arrange` again after editing the score. Recompilation replaces those nodes
and keeps any downstream processing. It refuses to overwrite hand edits to
generated nodes. To customize routing, reference `score/clip/<name>` or
`score/mix` from your own nodes.

Each clip renders a full project-length signal on a full render. Use
`al.preview` for short decisions. Separate `score/take/<name>`
sample declarations keep all alternatives in a committed snapshot, including
those outside the mix. Review them before sharing. Use
`run.checkout(directory)` to recover a writable project and its takes.
