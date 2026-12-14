# Compare one phrase

Does the change still stand out when the levels match? Request the same
interval from each trusted arrangement. Keep the mix and the voice so you
can hear both without rendering again. Here each project has an `answer`
region and a clip with that name.

```python
import endpin as ep
from airlathe import audio

projects = {"original": "first.json", "revision": "second.json"}
start, stop = ep.route(ep.load(projects["original"]), ["answer"])[0]
voice = "score/clip/answer"
clips = {}
for name, path in projects.items():
    clips[name] = ep.preview(path, start=start, stop=stop,
                             targets=[ep.load(path)["output"], voice])

mixes = ep.compare_phrases(clips)
voices = ep.compare_phrases(clips, target=voice, match=True)
print(mixes["report"]["versions"]["revision"]["difference"])
for name, samples in voices["audio"].items():
    audio.write(f"{name}-voice.wav", samples, voices["report"]["rate"])
```

Supply two or more named Airlathe previews with retained audio, identical
`[start, stop)` project frames, sample rate and channel count. The first
name is the reference. Omit `target` to compare each preview's first target.
The comparison runs on those arrays without opening devices or changing
the project. A preview can still require earlier processing. Inspect
`clips[name].manifest["plan"]` for work outside the phrase.

* `report` is JSON-ready. Each entry in `versions` gives the selected
  `target`, raw `levels` from Airlathe, raw `difference` from the reference
  (sample equality, peak and RMS error), linear listening `gain` and
  `wall_seconds` for the whole preview when available.
* `audio` maps each name to a new float32 array shaped `[channels, frames]`.
  By default all versions share one gain, reduced only if a sample exceeds
  full scale. With `match=True` each non-silent clip is attenuated to the
  highest common RMS achievable without boosting any clip or exceeding
  a sample peak of one. One gain applies across all channels. Silence
  stays silent and is excluded from the match.

Equal RMS can still sound different in loudness. Keep the original previews
for other listening tests and use their unscaled samples to check a fresh
render.

```python
import numpy as np

for name, path in projects.items():
    full = ep.render(path, fresh=True)
    np.testing.assert_array_equal(clips[name].audio(), full.audio(start=start, stop=stop))
```

Here the mix was requested first. For another retained stem, pass its node
name to both `audio` calls. The preview already spans the requested window.
The render uses absolute project frames.

## Follow a kick across edits

Run `python examples/hits.py` or `.\endpin.cmd script examples/hits.py` on
Windows. In the printed folder, listen to `original.wav`, `late.wav` and
`skip.wav`. Each covers the whole 2.5-second phrase. The [example](../examples/hits.py)
places one kick sample twice over a continuous 55 Hz bass. One edit delays
the second kick by 20 ms. Another removes the first. Both start from the
same saved score and stay in memory.

Open `comparison.json` at `hits.second.late`. Each window includes 100 ms
before its anchor and 200 ms after. Compare the mix and each stem under
`files` with the corresponding files in `hits.second.original`.

| Question | Original frames | Late frames | What stays identical? |
| --- | --- | --- | --- |
| `fixed` · What changed here? | [91200, 105600) | [91200, 105600) | Bass. The kick peak moves from offset 4800 to 5760. |
| `relative` · What surrounds this hit? | [91200, 105600) | [92160, 106560) | Kick. The bass is at a different phase at the onset. |

The fixed comparison uses `ep.compare_phrases` for each target. To follow a
hit, resolve the same clip ID in each score with `ep.span`. When it moves,
compare the raw, equal-length arrays with `airlathe.audio.compare` and keep
both absolute intervals. The script checks every excerpt against a fresh
render. The WAVs and differences use unscaled samples at 48 kHz.

Look at `hits.first.skip`. The fixed window still contains the bass.
The onset and relative window are null because that placement is gone.
The remaining kick still belongs to `second`, even though it plays first.

To try another timing in a trusted copy, set `root` to the printed directory.
The report records each edit against `original.json`. Keep the whole folder
to retain the listening files and report alongside the revision.

```python
import json
from pathlib import Path
import endpin as ep

root = Path("artifacts/hits/REPLACE_WITH_RUN_DIRECTORY")
report = json.loads((root / "comparison.json").read_text(encoding="utf8"))
base = ep.open_revision(root / "original.json", expected=report["revision"])
score = ep.apply_edits(base.score, report["edits"]["late"])
score["clips"]["second"]["span"] = [96480, 98880]  # Try 10 ms late.
trial = ep.arrange(base.project, score)
ep.preview(trial, root=root, start=91200, stop=105600).export(root / "trial.wav")
```
