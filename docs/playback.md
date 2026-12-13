# Continuous playback

For interactive Play, Stop and seeking, use a [persistent session](session.md).
This page covers the simpler blocking feeder and its quantized edit switches.

Can the listener hear a phrase twice by moving it after the first visit?
[Paper Lanterns](../examples/continuous.py) does this during a single
performance. The workspace records the decision. The stream records the
output frame where each prepared version took over. A separate revision
of the score recreates both visits, including the phrase the final edit
would otherwise omit.

`ep.Playback` follows a [workspace](workspace.md) while it plays. A host
can read stereo blocks directly. The [listen command](output.md) runs an
output-only player or feeds a binary pipe. Use the [Live mixer](live.md)
for temporary changes to a fixed set of stems on an Airlathe transport.
A running Live mixer cannot change its backing WAV.

**Trust all writers before starting.** New commits can introduce Python
processors, native plugins and local dependencies. The worker verifies
declared hashes and runs trusted Airlathe previews automatically. A hash
checks identity and provides no isolation. Keep source files stable and
give changed inputs new paths. Stop following before admitting unfamiliar
writers or code.

## Connect a client

~~~python
import endpin as ep

def supply(database, write):
    with ep.Playback(database, loop=True) as stream:
        while True:
            samples = stream.read(512)
            if samples.shape[1] == 0 or not write(stream.rate, samples):
                break
~~~

Here `write` is a host function that accepts one complete block, waits for
buffer space and returns false to stop. Run this loop on one feeder thread.
The host owns output timing. Keep Python allocation, locks and blocking
work outside audio callbacks. To try this with an actual player, run
`endpin listen song.sqlite --loop`. To run a file-only exercise, use
`python examples/continuous.py`.

* Pass a database path or an open `Workspace`. Construction verifies the
  initial state and prepares the first audio before returning. The context
  manager closes the workers even on exceptions. Closing waits for an
  in-flight preview. `timeout` and `memory_mb` are Airlathe worker limits.
* `read(n)` returns an independent float32 array shaped `(2, n)`, left
  and right, at `stream.rate`. Mono broadcasts to stereo. Wider mixes need
  a downmix. The stream preserves levels, including peaks above full scale.
  One-shot reads can return a shorter final block followed by empty blocks.
  The samples already returned are final. The consumer sets the pace.
* Use `region="chorus"` or `region=[start, stop]` for a half-open range.
  The default is the whole project. The project length is `stream.frames`.
  Region bounds are resolved once in absolute frames so an edit to a tempo
  or region cannot unexpectedly move the playhead. Beat-relative events
  inside the arrangement follow the new tempo.
* `loop=True` repeats the chosen range, including across block boundaries.
  Use loop points that sound good together. The stream does not add a
  fade to every repeat. Starting a new playback lets the client select
  a different range or clock.

## Start near the cursor and seek

The [file-only example](../examples/phrase.py) measures the time to
first audio and compares both jumps with a fresh preview. In a trusted
workspace with a phrase spanning frames 96000 through 143999, try

~~~python
with ep.Playback(database, region="phrase", position=96000,
                 initial_frames=4096, allow_full=False) as stream:
    print(stream.status()["prepared"], stream.status()["first_block_seconds"])
    first = stream.read(512)
    jump = stream.seek(120000)
    assert (jump["output_frame"], jump["project_frame"]) == (512, 120000)
    middle = stream.read(512)
    assert stream.status()["position"] == 120512
    stream.seek(96000)
    phrase = stream.read(48000)
~~~

`position` and `seek(frame)` use absolute integer frames inside the
resolved range. A one-shot stream ends when the cursor reaches its
exclusive stop. Seek before EOF. Moving backward extends the performance.
The total `emitted` count and switch clock keep advancing across jumps.

Call `seek` on a control thread. A jump into buffered audio reuses it.
Elsewhere the call verifies the playing score's inputs and prepares the
target while the feeder can keep reading. If a new mix takes over during
the call, the jump follows that version. A failed seek leaves the cursor
alone. A successful jump cuts any crossfade to its destination mix.
Pending edits still follow the workspace. An edit prepared for the wrong
position is discarded and requested again. The returned `seek` event
records the previous cursor, requested and applied project frames,
output frame, token, prepared bounds and elapsed `delay_seconds`.
Frames already handed to a host remain in its control.

## Choose a preparation window

By default playback prepares the remaining span up front, or the whole
loop. Set `initial_frames` for a shorter first preview at startup and on
uncached seeks. A separate worker prepares one subsequent window at a
time, each up to two seconds or `initial_frames`, whichever is longer.
Edits also target windows of that size. Check `prepared` and `ahead`
in `status()` for the current and next buffered project intervals.
`first_block_seconds` measures construction through the first playable
window, including workspace verification. Device startup is separate.

The feeder waits if it reaches unprepared audio. Provide enough lead
for verification and rendering. An interrupted read can return a short
block on a jump, shutdown or preparation failure. A failed continuation
sets `buffer_error` and leaves buffered audio usable. Reading beyond it
raises `RuntimeError`. Restore the inputs and call `retry()` to resume.

For track arrangements Endpin asks Airlathe for the source and insert
signals, then applies its generated stereo routing, fader gains and
pairwise sum to the requested frames. The saved graph stays unchanged.
Custom master processing stays in Airlathe. Some processors require the
full timeline even for one block. By default playback then prepares the
whole selected region once for that version and reports those node IDs
in `full_fallbacks`. Use `allow_full=False` to reject that work before
running a partial preview. Requesting an entire project expressly still
allows a full render. Input verification can read complete source files
even when processing is bounded.

## When an edit takes effect

A background worker polls the latest token every `poll` seconds (default
0.05). It verifies the workspace snapshot and prepares audio covering
the next eligible switch. Airlathe may process earlier frames to preserve
state. Pass `base=run` to reuse a compatible Airlathe render, and `store`
to select the cache. Empty space in the score plays as authored.

The worker publishes a complete buffer only if its token still matches
the workspace when preparation finishes. It coalesces edits observed
while busy. Rapid changes can keep the previous mix active until the
edit rate slows. Polling is asynchronous. A change committed just after
a check can become visible on the next poll. Every read continues from
the same project position, even when rendering is slow or has failed.

* `quantum=1` switches at the next read after audio is ready. Larger values
  allow switches on exact multiples of that many **output** frames from
  stream start, including in the middle of a block. Set it to the length
  of the loop to switch on the next visit. A missed boundary leaves the
  current audio in place until the following opportunity.
* `fade=128` linearly interpolates from the old mix to the new mix over
  128 frames at matching project positions. The first new weight is
  `1 / fade` and the last is one. A fade continues across reads and loop
  wraps. A new transition waits for the previous fade to finish. At the
  end of a one-shot stream the fade shortens to fit. Use `fade=0` for an
  exact cut when signals agree at the transition.
* The active mix and the replacement must fit in memory. Each stereo
  float32 buffer needs eight bytes per frame. Allow space for the
  previous mix during a fade, read-ahead windows and worker memory.
  Shorter regions reduce buffering. This is continuous **output** with
  background previews. Processor cost and host buffering determine edit
  latency. There is no guarantee that any edit will meet its first
  requested musical boundary.

## Observe and recover

`status()` gives the next project frame in `position` and the total number
of frames delivered by `read` in `emitted`. The latter increases across
loop wraps. `active` is the token selected for playback, `pending` is being
prepared, and `ready` awaits a switch. Check `fade_remaining` during a
transition. A failed update exposes `error` with a token, type and message.
The initial mix must succeed. Later failures leave the previous audio
available. Correct the score in another commit or restore the original
bytes and call `retry()`.

A control thread can call `wait(token, timeout=10)` for a committed version
to be active or ready. It returns a status snapshot, raises `Conflict` for
a superseded request, `RuntimeError` on failure or shutdown, and
`TimeoutError` if the wait expires. It never advances the stream. Keep
reading on the consumer thread. Readiness does not imply delivery.

`events()` returns a JSON-compatible history with project and output
frames. A `switch` marks the first emitted frame of the transition.
`prepare`, `ready`, `discard` and `error` describe work that may never
reach output. Save events alongside workspace changes and relevant
revisions. Preserve the returned samples or a monitor recording when
exact playback matters. Delivery to a host cannot establish when a
listener heard it. An output device may buffer or drop samples.
