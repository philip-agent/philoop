# Score and arrangement

Call `arrange(project, score)` or send `{"op":"arrange","project":...,"score":...}` to compile a new graph. Load a sealed parent through verify first. The backing stays in the project. Recompilation protects the digest of generated score/ nodes and preserves downstream routing. All takes remain declared, including unused alternatives.

## Playlist

The optional `score.playlist` object stores reusable musical material on tracks. This fragment assumes a take named Kick and a mixer track named drums.

```json
{
  "samplers":{"kit":{"track":"drums","pads":{"36":{"take":"Kick","frames":12000}}}},
  "patterns":{"beat":{"name":"Pulse","track":"drums","length":3840,
    "events":{"one":{"tick":0,"duration":240,"pitch":36,"velocity":110}}}},
  "placements":{"first":{"pattern":"beat","tick":0}},
  "markers":{"Opening":0},
  "renders":{}
}
```

Use 960 ticks per quarter note. Event ticks are relative to the pattern. Placement ticks are absolute. The tempo map resolves both at playback and export. The desktop calls a pattern a MIDI clip. Each pattern belongs to one `track`, as in a track-based DAW, and every sampler and instrument on that track plays it, like the layers of an instrument rack. On a sampler track a note without a pad stays silent, like a drum rack. Each placement repeats the pattern on its track at a tick, and these linked copies share the events. `move_placement` changes a placement's tick. `move_pattern` moves a pattern, with every placement, to another track. `clone_to_track` copies one placement onto another track at the same tick as a new pattern with its own events. `delete_pattern` removes a pattern with every placement. A variation made for one placement is a pattern of its own and stays. A track needs an instrument or sampler to take a pattern, even one with no placements. The sampler maps each pitch to a pinned take, with one-shot length in frames. Ordinary instrument notes use their duration in ticks. Tails can outlast a placement up to the end of the song.

The optional top-level `meter` sets the time signature as `[beats, unit]`, for example `[3,4]` or `[6,8]`. It defaults to `[4,4]` and allows 1 to 16 beats over a unit of 1, 2, 4, 8 or 16. Bar lines, bar numbers and the length of a new MIDI clip follow it. 6/8, 9/8 and 12/8 count dotted beats. Ticks and the tempo map still count quarter notes, so changing the meter never moves an event or changes the sound.

Use `markers` for named frame positions. Markers leave routing and sound unchanged. An audio clip plays through its `track`, or `backing` when it has none. Earlier Playlists kept display `lanes` apart from the sounding track, tied each pattern to one `instrument`, or let each placement choose its own `track`. Philoop no longer opens those songs. A rendered track stores its parked clips, instrument, sampler and effect assignments plus the replacement clip ID under `renders`. Restore the live track before changing its instruments, inserts or routing. While rendered, a track holds only its printed clip and takes no new placements or audio. Placements already on it stay silent until you restore it. The workspace checks the original channel layout when saving a pattern or sampler edit. Remove individual placements or patterns to clear music while preserving the Playlist.

Philoop expands placements into transient `@pattern/` notes and clips for playback and compilation. Edit the pattern events or placement IDs in the score. The reserved prefix prevents collisions. Each compilation accepts up to 262,144 placed events. The workspace stores inverse receipts for Playlist edits. Only explicit reversals cancel corresponding changes in overlap checks.

## Crossfade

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
