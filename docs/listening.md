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
