# Score and arrangement

Call `arrange(project, score)` or send `{"op":"arrange","project":...,"score":...}` to compile a new graph. Load a sealed parent through verify first. The backing stays in the project. Recompilation protects the digest of generated score/ nodes and preserves downstream routing. All takes remain declared, including unused alternatives.

## Playlist

The optional `score.playlist` object holds an FL Studio song: the Channel rack, patterns, the Playlist and markers. Score `tracks` are the mixer: `"1"` to `"125"` are inserts and `backing` is Master. This fragment assumes a take named Kick, a stock instrument named glass on insert 1 and a mixer track `"2"`.

```json
{
  "channels":{
    "kick":{"name":"Kick","position":0,"volume":1.0,"pan":0.0,"mute":false,"solo":false},
    "glass":{"name":"Glass Keys","position":1,"volume":0.8,"pan":-0.2,"mute":false,"solo":false}
  },
  "samplers":{"kick":{"track":"2","take":"Kick","frames":19200}},
  "patterns":{"pocket":{"name":"Pattern 1","events":{
    "k":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":110},
    "c":{"channel":"glass","tick":960,"duration":480,"pitch":64,"velocity":90,"pan":-20}}}},
  "placements":{"first":{"pattern":"pocket","tick":0,"track":1}},
  "tracks":{"3":{"name":"Vocals","mute":true}},
  "markers":{"Opening":0,"Turn":15360}
}
```

Use 960 ticks per quarter note. Event ticks are relative to the pattern. Placement and marker ticks are absolute. The tempo map resolves them at playback and export, so a marker stays on its bar when the tempo changes.

* **Channels.** Every instrument that plays notes (`native`, `stock` or `processor`) and every Sampler is a channel, keyed by its ID. `position` orders the rack, and ties go by ID. `volume` is a linear gain from 0 to 1.25, `pan` runs from -1 to 1. They act after the instrument or Sampler, before its insert, with the mixer's pan law. Like FL's channel light, `mute` silences a channel and any soloed channel silences the others. Volume, pan, mute and solo play live, like faders: a session edits `["playlist","channels",id,field]` without rebuilding playback, and holds volume and pan with `ride`. An instrument channel plays through the one insert whose `instruments` list holds it, or through Master when that is `backing`. A Sampler names its insert in `track`.
* **Samplers.** Like FL's Sampler in Resample mode, a note plays the take from its start at speed 2^((pitch − 60)/12), so C5 (MIDI 60) is the original pitch, C6 doubles the speed and C4 halves it. The note's duration doesn't cut it, because FL steps have no note-off: the take plays `frames / speed` frames, at the note's velocity over 127. Past the end of the song it rings on like a release. A Sampler without a `take` is silent, like the one in FL's empty project. `frames` is the take's length in project frames.
* **Patterns.** A pattern holds notes for any channels. Like FL's automatic length, it reaches to the end of the last bar that holds a note, at least one bar, so a new `meter` changes it.
* **Pattern clips.** Each placement plays a pattern at a tick on a Playlist track from 1 to 500. A clip is as long as its pattern, and every clip of a pattern shares its notes. Make unique gives one clip a copy of its own. Deleting a pattern deletes every clip of it.
* **Playlist tracks.** Tracks are free lanes for any clip. An absent one is called "Track n" and plays. `mute` silences every clip on the track, pattern and audio, without removing it.
* **Audio clips.** A score clip shows on Playlist track `lane` (default 1) and plays through its insert `track`, or Master when it has none.

`Playlist` in Rust lists the rack with each channel's insert, computes pattern lengths, tells whether a channel's notes fit the step sequencer, names the next "Pattern N" and finds the next free insert. Its builders return the path edits for adding, routing, changing and deleting channels, loading a sample, making, renaming, cloning and deleting patterns, changing notes, placing, moving and deleting clips, and Make unique. Philoop doesn't open songs from earlier Playlists, which kept lanes apart from tracks, tied patterns to one instrument or track, kept per-copy variations, drum pads or rendered tracks. It says so and leaves the file alone.

The optional top-level `meter` sets the time signature as `[beats, unit]`, for example `[3,4]` or `[6,8]`. It defaults to `[4,4]` and allows 1 to 16 beats over a unit of 1, 2, 4, 8 or 16. Bar lines, bar numbers, the end of the song and the length of each pattern follow it. 6/8, 9/8 and 12/8 count dotted beats. Ticks and the tempo map still count quarter notes, so changing the meter never moves an event. Like FL Studio, it moves the end to a bar line of the new meter, which changes where Repeat starts over and the length of a whole-song `cut` or `wrap` export.

Markers leave routing and sound unchanged. Remove individual clips or patterns to clear music while preserving the Playlist.

Philoop expands each clip on a playing Playlist track into transient `@pattern/` rows: a note for an instrument channel, and a clip carrying its `channel` and `speed` for a Sampler. Edit the pattern notes or placements in the score. The reserved prefix prevents collisions. Each compilation accepts up to 262,144 placed events. The workspace stores inverse receipts for Playlist edits. Only explicit reversals cancel corresponding changes in overlap checks.

FL Studio's pattern mode plays one pattern on its own: `prepare_pattern` prepares the song holding only that pattern, once from the start on Playlist track 1, with no audio clips, raw notes or backing. It plays through the normal mixer, with every mute and solo as it is.

## Song length

A song ends on the first bar line of its `meter` after the last thing in it: a note, audio clip, pattern clip, region, marker or automation point. A pattern clip ends with its pattern, even when a sample rings on. Muted clips count too. Every compilation recomputes the end, so an edit after the end makes the song longer and removing the last music makes it shorter. Undo and checkout restore the earlier end from the score. An empty song is one bar long. A song built on an original project that makes sound keeps at least that project's length, also after publish, checkout, fork or branch. Once arranged, the project's `frames` follow the score, so `metadata.arrangement` keeps the original length as `backing_frames` next to the `backing` node ID. Philoop no longer opens songs saved without it. There is no length to set, so `create` takes no `frames`. A song can be up to 24 hours long.

Releases and echoes are not part of the song. Prepared playback reaches the horizon, 24 hours and 30 seconds, so the end can move while a song plays. Without a selection Play runs on through the tail and the empty bars after the end, or starts over at the end with Repeat. Like FL Studio, Repeat keeps effects ringing into the next pass, lets notes that ended release over it and ends a held note at the loop point. Listening, render and export ranges can reach past the end.

A whole-song export or stem keeps rendering after the end until the output stays below -90 dBFS for two seconds, then ends the file on its last audible frame. This matches "Leave remainder" in FL Studio and "Include Audio Tail" in Logic. A tail that never fades, such as a drone or a noisy effect, stops after 30 seconds with a 60 ms fade. `export` and `render` take `tail`: `keep` (the default), `cut` to stop at the end like "Cut remainder", or `wrap` like "Wrap remainder". As in FL Studio, a range takes the same choice. After a range `keep` starts nothing new: notes that ended release, held notes end like a note-off, clips stop and effects ring on. `cut` renders the range exactly. `wrap` plays the song or range on repeat until a tail of up to 30 seconds has come around and writes the last pass. The file is exactly as long as the song or range and sounds like Repeat, effects included. FL Studio rolls in only the last bar, so a tail from earlier notes is not wrapped there. A file past the 4 GiB RIFF limit is written as RF64 (EBU Tech 3306). Philoop reads both.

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
