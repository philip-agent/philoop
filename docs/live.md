# Change the mix during playback

This guide covers fixed stems on an Airlathe transport. To follow a
changing arrangement, including clip moves and new processors, use
[continuous playback](playback.md) from the start of the session.
For an interactive host that needs both score edits and temporary faders
without packing a WAV, use a [persistent session](session.md).

Prepare the audio once, then move faders while the song plays. A prepared
mix holds every track after its inserts and before its fader. Muted tracks
are available immediately. Each update sends one stereo mix to Airlathe so
that a solo change can adjust all tracks at the same output frame.

## Try a fader move without a device

Run [the synthetic session](../examples/production.py) and set `root` to
its printed output folder. Use a trusted project. Preparing stems can run
processors. Choose fresh filenames for each run.

~~~python
from pathlib import Path
import endpin as ep

root = Path("artifacts/production/REPLACE_WITH_RUN_DIRECTORY")
first, second = ep.open_session(root)
score = first.score
score["tracks"] = {"voice": {}}
score["clips"]["answer"]["track"] = "voice"
song = ep.arrange(first.project, score)
mix = ep.prepare_mix(song, root / "stems.wav", root=root)

score["tracks"]["voice"].update(pan=-0.6, gain=0.75)
edit = ep.arrange(song, score)
start, stop = ep.route(song, ["answer"])[0]
live = ep.rehearse(root / "backing.wav", root / "dry-test.wav",
                   monitor_file=root / "heard-test.wav", backing=mix.path,
                   graph=mix.graph, paced=True, wait=False)
try:
    requested = mix.sync(live, edit, frame=start, fade=128)
    report = live.wait()
finally:
    if live.running():
        live.stop()
print(requested, report["graph"]["patch"]["edits"])
~~~

The synthetic input drives the rehearsal clock. The graph only reads the
packed backing. Listen to `heard-test.wav`. Opening `stems.wav` in a player
would expose the unmixed channels. Treat this file as private audio.

## Prepare just one phrase

Supply a region name or an inline `[start, stop]` to pack a shorter WAV.
The bank still contains every track, so a muted voice can come back on
the next fader move. Using the song above, prepare two visits to the
same phrase from one copy of its stems.

~~~python
phrase = ep.prepare_mix(song, root / "answer.wav", root=root, region="answer",
                        allow_full=False)
visits = phrase.route(song, ["answer", "answer"])
assert visits == [[0, phrase.stop - phrase.start]] * 2
print(phrase.start, phrase.stop, phrase.prepare_seconds)
~~~

`phrase.start` and `phrase.stop` are half-open project bounds. Backing
frame zero is project frame `phrase.start`. Use `route=visits` with the
bank and its graph. `phrase.route` rejects visits outside the bank.
Airlathe reports backing offsets relative to the WAV. Add `phrase.start`
to those offsets for project positions. Scheduled fader edits still
use the elapsed output clock.

Omit `region` for the whole song. With an excerpt, some processors need
the entire timeline. By default their IDs appear in `phrase.full_fallbacks`
and only the requested audio goes in the WAV. Use `allow_full=False` to
reject that work before executing processors. Preparation time covers
the call through publication of the bank. Device startup is separate.
To start listening while the rest of a visit is still being prepared,
use [continuous playback](playback.md).

## Follow a shared session

Prepare a compiled project dictionary from `ws.snapshot(verify=True)["project"]`
for a trusted workspace `ws`. Use `revision.project` for an opened, verified
revision. Supply the asset directory as `root`. Pass a prior render as
`base` for incremental preparation when appropriate. To play on a physical
device, explicitly call `ep.play(mix.path, graph=mix.graph, wait=False)`.
For a loop, supply a finite `route` from `mix.route(project, visits)`. Use
the same prepared backing and graph together for the lifetime of that
transport.

* Commit a fader change in the shared session and pass the resulting
  compiled project to `mix.sync(live, project)`. A track's `gain`, `pan`,
  `mute` and `solo` all work, including on the `backing` track. If that
  track is implicit, add its row at `["tracks", "backing"]` when first
  saving changes to it. The initial graph stays available as `mix.graph`.
  An undo can sync an earlier mix.
* Use a single controller to submit accepted versions in order. Airlathe
  permits one pending replacement. Coalesce rapid edits and retry the
  latest desired version after the previous change takes effect. A failed
  request leaves the saved decision intact. A timeout can leave the audible
  state uncertain. Check the final report before claiming what played.
* Omit `frame` to request the next available output frame. Scheduled edits
  use nondecreasing absolute output frames. A loop or `live.seek(position)`
  changes the backing position while output time keeps advancing. The fade
  length is in frames and defaults to 128. A zero-length fade can click.
* The return value is a queue acknowledgment. Inspect `live.status()` during
  playback and `report["graph"]["patch"]["edits"]` after `wait()` or `stop()`
  for applied changes. Keep the prepared backing and the report to reconstruct
  the performance with Airlathe's `performance_project`. Save a revision to
  preserve a chosen static mix separately from the fader movements.

## Audition a drag, commit once

During a drag, keep a local copy of the current controls. Each call to
`mix.adjust` takes a complete set of `gain`, `pan`, `mute` and `solo` for
every prepared track ID, including `backing`. The adjustment queues audio
without writing the workspace, compiling the score or checking sources.
Use this route only while the prepared stems remain current.

For example, take `view` from `ws.snapshot(verify=True)` in a workspace
with a `voice` track. Prepare the mix from `view["project"]` before starting
the transport. Keep the initial token until the gesture finishes.

~~~python
controls = mix.controls
controls["voice"]["gain"] = 0.75
mix.adjust(live, controls)

# On release, commit one edit against the version the performer heard.
pending_restore = None
try:
    view = ws.edit([dict(path=["tracks", "voice", "gain"], value=0.75)],
                   expected=view["token"], actor="performer")
except ep.Conflict:
    view = ws.snapshot(verify=True)
    pending_restore = view["project"]
~~~

Use a single queue for both temporary and accepted mixes. When the
transition finishes, call `mix.sync(live, pending_restore)` if a restore
is pending. See the [running conflict test](../tests/test_live.py) for
the status checks. If the accepted project needs different stems, stop
and prepare again. On cancellation, restore the current workspace mix
the same way. Keep only the latest requested controls during rapid
movement. Each `adjust` spends the same replacement budget as `sync`.
The `controls` property always gives a fresh copy of
the **initial** settings. For later gestures, update each row from the
accepted score with defaults of unity gain, centered pan and both switches
off for absent fields.

## When to prepare again

Each bank fixes the source audio, effects, order and clock. Sync checks the
compiled graph and allows fader edits and metadata changes that leave the
stems unchanged. Reprepare and restart for changed clips, notes, routing,
inserts, track IDs, or the original source's `backing_gain`. Sync never
rereads recordings or code. Keep these inputs and the packed WAV unchanged
during playback. Prepare again if their bytes change at the same path.

Use a score with `tracks` and the standard `score/mix` output. A downstream
master processor or a stem that depends on another fader requires a different
monitoring graph. One bank supports up to 128 stereo tracks including backing,
subject to Airlathe's processing limits. The new WAV needs eight bytes per
frame per track plus its 56-byte header, a filesystem supporting hard links,
and a file size within the 32-bit RIFF limit. Large banks also consume memory
in the transport. Airlathe caps cumulative edits at 65,536 and 16 MiB per
session. Replacements include the whole mixer graph.
