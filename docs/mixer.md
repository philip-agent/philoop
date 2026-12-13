# Mix a recording with instruments

Use `ep.new_song(frames=96000, rate=48000)` to start with silence, or add
`tracks` to an existing [score](arrangement.md). A track groups clips and
instruments, processes them through an ordered list of effects and sends
the result through a stereo fader. The display name can change while
the ID stays the same.

## Hear a vocal in context

Run [the synthetic session](../examples/production.py) first. Set `root`
to its printed directory. This example moves the chosen take onto a new
track, trims it before the fader and auditions the voice and full mix
over exactly the same interval.

~~~python
from pathlib import Path
import endpin as ep

root = Path("artifacts/production/REPLACE_WITH_RUN_DIRECTORY")
first, second = ep.open_session(root)
score = first.score
score["tracks"] = {
    "backing": {"name": "Band"},
    "lead": {"name": "Vocal", "gain": 0.9, "pan": -0.2, "effects": ["trim"]},
}
score["effects"] = {"trim": {"op": "mix", "params": {"audio": 0.8}}}
score["clips"]["answer"]["track"] = "lead"
proposal = first.branch(root / "left.json", score=score,
                        decision={"intent": "Give the vocal its own space"})
clip = proposal.preview("answer", targets=["score/mix", "score/stem/lead"])
mix = clip.audio("score/mix")
voice = clip.audio("score/stem/lead")
~~~

## Track controls

The presence of `tracks`, even an empty object, enables stereo mixing.
Without it the original score compiler keeps its channel count and node
digest. Each map key is a nonempty string ID. Use IDs for references
and edits. Each track accepts the following optional fields.

| Field | Default | Meaning |
| --- | --- | --- |
| `name` | Absent | Display label, independent of the ID |
| `gain` | 1 | Nonnegative linear gain in the finite float32 range. Use `10 ** (dB / 20)` to convert decibels. |
| `pan` | 0 | Linear stereo balance from -1 to +1. Positive values attenuate the left channel, negative values attenuate the right. Center preserves both. |
| `mute` | false | Silence this track even if soloed |
| `solo` | false | If any track is soloed, silence every track outside the solo group |
| `instruments` | `[]` | Instrument IDs whose signals join the assigned clips |
| `effects` | `[]` | Effect IDs in signal order |

The `backing` track always exists. Include its key to change its settings.
It carries the original project output and clips with no `track` field.
`backing_gain` scales only the original output. The backing track's
`gain` scales the combined result. Empty tracks receive silence.

## Instruments and effects

Declare `instruments` and `effects` at score level as separate maps from
ID to Airlathe node specification. Omit `inputs` on both. Each ID can
appear in at most one slot in its category. To process two tracks
independently with the same algorithm, use separate IDs referencing the
same source file. Unassigned processors remain declared in the graph
and travel with an export. They are outside the default mix.

* An instrument uses `sample`, `python` or `patch`. A Python instrument
  can receive [editable notes](notes.md). All instrument outputs and
  clips on a track sum before the first effect.
* A serial effect uses `python`, `plugin` or `mix` with an automatically
  connected `audio` input, or `patch` with an `input` port. Each effect
  receives the preceding signal at its native width. Declare code and
  dependencies on the corresponding nodes.
* For a trusted native plugin, supply the absolute binary path and
  `binary_sha256` in the effect spec. Compute the pin with
  `hashlib.file_digest(stream, "sha256").hexdigest()` using a binary
  file stream. Revision verification checks that exact binary.
  Install the plugin separately on each host.

## Signals and playback

The compiled graph exposes stable target names for listening and analysis.

| Target | Signal |
| --- | --- |
| `score/clip/<id>` | A single clip with its cuts and fades |
| `score/instrument/<id>` | Instrument output |
| `score/source/<track>` | Sum before inserts |
| `score/effect/<id>` | Output from one insert |
| `score/stem/<track>` | Stereo after inserts, before fader, mute and solo |
| `score/track/<track>` | Stereo contribution to the mix |
| `score/mix` | Stereo sum in sorted track ID order, using pairwise addition |

Use mono or stereo sources. Mono broadcasts across two channels when
combined with stereo, including at the pre-fader stem. Wider signals
need an explicit downmix before that stage. Leave headroom for sums.
Faders do not normalize or limit peaks.

For repeated adjustments, [prepare the stems once](live.md). A fresh
Batch fader uses an Airlathe patch, which can process the whole timeline
even for a short preview. Airlathe limits each patch input and output
to 134,217,728 samples. Inspect `airlathe.describe()` for runtime limits.
