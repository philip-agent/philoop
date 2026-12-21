# Score and arrangement

Call `arrange(project, score)` or send `{"op":"arrange","project":...,"score":...}` to compile a new graph. The backing stays in the project. Recompilation protects the digest of generated score/ nodes and preserves downstream routing. All takes remain declared, including unused alternatives.

## Playlist

A score with a `playlist` object is a song laid out like a traditional DAW's. Every score track except `backing` is a Playlist track and its own Mixer strip, and `backing` is Master, which is always there. Each track has a `kind`: an **instrument** track holds one instrument and the MIDI clips that play it, an **audio** track holds audio clips, and a **bus** track holds no clips and sums the tracks routed into it. This fragment has a Sampler with a take named Kick inside a Drums bus with a reverb send, a PACT instrument named keys, and a vocal. Top to bottom it shows Keys, Drums, Kick one step in, Verb and Vocal.

```json
{
  "tracks":{
    "keys":{"kind":"instrument","name":"Keys","position":0,"gain":0.8,"pan":-0.2,"sends":{"verb":0.5}},
    "drums":{"kind":"bus","name":"Drums","position":1,"sends":{"verb":0.3},"pre_sends":["verb"]},
    "kick":{"kind":"instrument","name":"Kick","position":0,"output":"drums"},
    "verb":{"kind":"bus","name":"Verb","position":2,"effects":["room"]},
    "vocal":{"kind":"audio","name":"Vocal","position":3},
    "backing":{"gain":0.9}
  },
  "instruments":{"keys":{"op":"pact","files":{"bundle":"keys.pact"}}},
  "clips":{"take1":{"take":"Vocal","track":"vocal","span":[0,96000]}},
  "playlist":{
    "samplers":{"kick":{"take":"Kick","frames":19200}},
    "patterns":{
      "kick.1":{"name":"Kick","events":{"k":{"tick":0,"duration":240,"pitch":60,"velocity":110}}},
      "keys.1":{"name":"Keys","events":{"c":{"tick":960,"duration":480,"pitch":64,"velocity":90,"pan":-20}}}
    },
    "placements":{
      "kick.1":{"pattern":"kick.1","tick":0,"track":"kick"},
      "kick.2":{"pattern":"kick.1","tick":3840,"track":"kick"},
      "keys.1":{"pattern":"keys.1","tick":0,"track":"keys"}
    },
    "markers":{"Opening":0,"Turn":15360}
  }
}
```

Use 960 ticks per quarter note. Note ticks are relative to their clip. Clip and marker ticks are absolute. The tempo map resolves them at playback and export, so a marker stays on its bar when the tempo changes. The map is the top-level `tempo`, `[[beat, bpm], ...]`, with each beat in quarter notes from the song's start, not ticks: `[[0,120],[8,100]]` turns to 100 BPM at beat 8.

* **Tracks.** A track's ID is stable, made from its name in lowercase words (`kick`, `kick-2`, `glass-keys`), and never `backing` or `master`. A song holds at most 500 tracks. Each row needs `kind`, `name` and `position`, its place among its siblings, the tracks with the same `output`. Positions are unique among siblings, and the editor keeps each bus's members, and the tracks on Master, at `0..n-1`. `color` is optional `#RRGGBB`. `separator`, `effects` (25 fixed FX slots, see `playlist.fx`), `fx_enabled`, `stereo_sep`, `swap_stereo`, `invert_phase`, `delay_samples` and `eq` (FL Studio's 3-band EQ) work as on any score track. Instrument tracks also take `cut_self` and `cut_by` (cut groups 1 to 255, across tracks) and `swing_mix` (0 to 1, the share of the main `playlist.swing`).
* **Faders.** Every track has one fader: `gain` is linear from 0 to 1.90328 (FL Studio's +5.6 dB) and defaults to 1, 0 dB. `pan` runs from -1 to 1 and defaults to centred, with the project's `pan_law`, Circular or Triangular, both unity at the centre. A track's sound runs source → Sampler stage → FX slots → strip DSP → stem (`score/stem/<id>`, the pre-fader tap) → fader (`score/track/<id>`) → output. `mute` silences a track completely, its pre-fader sends included. A field at its default is left out.
* **Nesting.** A track whose `output` is a bus is that bus's member and shows directly under it, one step in. The Playlist top to bottom and the Mixer left to right after Master show that tree: the tracks on Master by position, each bus followed by its members, and theirs, by position. Sends make no members, so a bus that only receives sends stays on its own, and buses can nest. A bus with members can be `folded`, which hides its members, and theirs, in both views; it only shows and never changes the sound. A bus as a track's new output makes the track its last member, and Master puts it on the top level right after the block of the top-level track it was under. A moved track joins the bus of the track it lands before. A deleted bus's members take its output and its place, in their order.
* **Routing.** `output` names the bus a track plays into, Master when absent. Buses can output to other buses. `sends` maps buses to linear gains from 0 to 1.90328, a new send starting at 0 dB. A send taps after the fader unless its bus is listed in `pre_sends`, when it taps the stem. Outputs and sends go to buses only, never to a track itself or Master, and a feedback loop through outputs and sends, even at zero gain, is refused. With every track on Master and no sends, Master sums the tracks pairwise; otherwise each target sums what is routed into it after all of it is compiled.
* **Solo.** Solo is non-destructive and in place. With any track soloed, a track is heard only if it is soloed, downstream of a soloed track (its output chain and send targets, transitively) or upstream of one (the tracks feeding it through outputs or sends, transitively). Master is always heard. A track a solo silences loses its fader and its pre-fader sends, like a muted one.
* **Master.** The `backing` row holds `gain`, `pan`, `mute`, `effects`, `fx_enabled`, `stereo_sep`, `swap_stereo`, `invert_phase`, `delay_samples`, `eq` and `color`, and nothing else: no kind, position, output, sends or solo. Master sums every track that outputs to it with the project's backing (`metadata.arrangement.backing`, at `backing_gain`) and runs its own chain to `score/mix`.
* **Instruments.** An instrument track holds exactly one instrument. A Sampler track `T` has `playlist.samplers[T]`; any other instrument track has `instruments[T]`, a PACT instrument or native processor that plays notes (`pact`, `native`) or one that simply plays (`patch`, `sample`). A PACT instrument names its bundle in `files.bundle` and keeps its `params` and `state`. It renders its notes when playback is prepared, so changing them builds the mix again in place. A PACT instrument or effect hears its host as [PACT v1](../pact/SPEC.md#4-host-information) defines it, alike in playback, render and the Batch graph: the song position, the tempo map and the meter, the loop while Repeat is on (its range, or the whole song without one), whether the song plays, the render mode and its track's kind, name, colour and channels. Each block it processes starts with the tempo in effect there and ends where the tempo changes, so a change lands on its frame. Exports and stems render offline, while playback and the renders compared with it run in real time, so a plugin that changes its sound offline sounds different in an export. A bus that only receives sends is a return track. Batch PACT nodes carry these as `tempo` (`[[frame, bpm, beat], ...]`), `meter` (`[beats, unit]`), `track` and `render_mode` (`realtime` or `offline`; without one a `render` request renders offline and any other runs in real time). Audio and bus tracks hold none, and every `instruments` and `samplers` key is an instrument track. A voice sums its notes in stereo (`score/voices/<id>`) before the track's FX. `playlist.panels[T]` keeps the pinned controls of track `T`'s instrument.
* **Samplers.** Like FL's Sampler in Resample mode, a note plays the take from its start at speed 2^((pitch − 60)/12), so C5 (MIDI 60) is the original pitch, C6 doubles the speed and C4 halves it. The note's duration doesn't cut it, because FL steps have no note-off: the take plays `frames / speed` frames, at the note's velocity over 127. Past the end of the song it rings on like a release. A Sampler without a `take` is silent, like the one in FL's empty project. `frames` is the take's length in project frames. `start`, `length`, `pitch_cents`, `pitch_range`, `reverse`, `normalize` and `normalize_gain` shape the sample, and `swap_stereo` and `invert_phase` act on the Sampler's stage (`score/swap/<id>`, `score/polarity/<id>`) before the track's FX.
* **MIDI clips.** `placements[clip] = {pattern, tick, track, offset?, length?, mute?, group?}` plays a pattern at a tick on an instrument track. A clip is `length` ticks long when set, else to the end of the last bar holding a note, at least one bar, minus `offset`, so a new `meter` changes it. `mute` silences one clip, and `group` joins clips that move together.
* **Notes and linked copies.** `patterns[id] = {name, events, color?}` holds the notes a clip plays; its name and color show on the clip. A note has `tick`, `duration`, `pitch`, `velocity` and optionally `pan` (percent), `mute`, `fine_pitch` (cents), `release` and `color` (FL's note color, sent as the MIDI channel). It plays its clip's track's instrument. A pattern used by one clip is that clip's own notes, and a new clip's pattern has the clip's ID. Two or more clips on one pattern are linked copies: editing either changes both. Copies are independent by default, Unlink gives a linked clip a copy of its own, slicing makes two independent clips and merging makes one new one. Deleting a clip deletes its notes unless a linked copy still plays them.
* **Audio clips.** A score clip plays on its audio track `track`, which it must name. Every Playlist track sums in stereo, so mono clips play on both channels (dual mono) before effects and pan. `mute`, `group`, `color` and `reverse` mark it on the Playlist.

`Playlist` in Rust reads the Playlist part, and `track_rows`, `track_order` and `Routes` read the tracks and their routing. Its builders return the path edits for adding, changing, soloing, cloning, moving, grouping and deleting tracks, sends, EQ, replacing an instrument and loading a sample, and for adding, changing, duplicating (independent or linked), unlinking, moving, trimming, slicing, muting, slipping, grouping, merging and deleting clips, and for placing effects in the fixed slots of a track or Master. Philoop doesn't open songs from earlier Playlists: FL Studio's Channel rack (`playlist.channels`), numbered Playlist lanes (`playlist.tracks`, numeric clip tracks, audio clip `lane`), mixer insert counts (`playlist.inserts`), solo masks, filter groups, notes naming a channel, explicit pattern lengths (`length_steps`), Samplers naming an insert, track rows without a `kind`, or the layouts before those. It says "This song comes from an earlier Playlist. Open it in an earlier build or start a new one." and leaves the file alone.

The optional top-level `meter` sets the time signature as `[beats, unit]`, for example `[3,4]` or `[6,8]`. It defaults to `[4,4]` and allows 1 to 16 beats over a unit of 1, 2, 4, 8 or 16. Bar lines, bar numbers, the end of the song and the length of each clip follow it. 6/8, 9/8 and 12/8 count dotted beats. Ticks and the tempo map still count quarter notes, so changing the meter never moves an event. PACT plugins hear it as their time signature and bars. Like FL Studio, it moves the end to a bar line of the new meter, which changes where Repeat starts over and the length of a whole-song `cut` or `wrap` export.

Markers leave routing and sound unchanged. Remove individual clips or tracks to clear music while preserving the Playlist.

Philoop expands each unmuted MIDI clip into transient `@pattern/` rows on its track: a note for an instrument that plays notes, or a clip with `sampler: true` for a Sampler. Cut groups and swing apply per instrument track. Edit the pattern notes or clips in the score. The reserved prefix prevents collisions. Each compilation accepts up to 262,144 placed events. The workspace stores inverse receipts for Playlist edits. Only explicit reversals cancel corresponding changes in overlap checks, and undoing an Unlink, or bringing back a deleted linked copy, waits until later edits to the shared notes are undone.

Levels and meters are reported per track ID, with Master as `backing`.

## Song length

A song ends on the first bar line of its `meter` after the last thing in it: a note, audio clip, MIDI clip, region, marker or automation point. A MIDI clip ends where its length does, even when a sample rings on. Muted clips count too. Every compilation recomputes the end, so an edit after the end makes the song longer and removing the last music makes it shorter. Undo restores the earlier end from the score. An empty song is one bar long. A song built on an original project that makes sound keeps at least that project's length, including in saved copies. Once arranged, the project's `frames` follow the score, so `metadata.arrangement` keeps the original length as `backing_frames` next to the `backing` node ID. Philoop no longer opens songs saved without it. There is no length to set, so `create` takes no `frames`. A song can be up to 24 hours long.

Releases and echoes are not part of the song. Prepared playback reaches the horizon, 24 hours and 30 seconds, so the end can move while a song plays. Without a selection Play runs on through the tail and the empty bars after the end, or starts over at the end with Repeat. Like FL Studio, Repeat keeps effects ringing into the next pass, lets notes that ended release over it and ends a held note at the loop point. Listening, render and export ranges can reach past the end.

A whole-song export or stem keeps rendering after the end until the output stays below -90 dBFS for two seconds, then ends the file on its last audible frame. This matches "Leave remainder" in FL Studio and "Include Audio Tail" in Logic. A tail that never fades, such as a drone or a noisy effect, stops after 30 seconds with a 60 ms fade. `export` and `render` take `tail`: `keep` (the default), `cut` to stop at the end like "Cut remainder", or `wrap` like "Wrap remainder". As in FL Studio, a range takes the same choice. After a range `keep` starts nothing new: notes that ended release, held notes end like a note-off, clips stop and effects ring on. `cut` renders the range exactly. `wrap` plays the song or range on repeat until a tail of up to 30 seconds has come around and writes the last pass. The file is exactly as long as the song or range and sounds like Repeat, effects included. FL Studio rolls in only the last bar, so a tail from earlier notes is not wrapped there. A file past the 4 GiB RIFF limit is written as RF64 (EBU Tech 3306). Philoop reads both.

A track's stem or post-fader render (`score/stem/<id>`, `score/track/<id>`) holds the track and everything routed into it. Master's own stem holds only its backing. A bank of stems (`prepare_mix`) needs every track straight into Master with no sends.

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
* `backing_gain` scales the original output. Omit tracks on plain arrangements to preserve source width. A plain score's tracks list the `instruments` they play and sum into Master; buses, sends and kinds belong to Playlist songs. Use the Batch path (`store` on `preview`/`render`) for graph operations beyond native routing.
