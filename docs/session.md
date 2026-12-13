# Keep a project ready to play

Open one `ep.PlaybackSession` when a trusted project opens. Keep it alive
while the musician edits, listens and stops. An agent can keep working
through the same [workspace](workspace.md) in another process. Neither
client owns the device clock. **Trust every writer and processor.** The
session automatically follows commits that can introduce executable code.

## Connect the transport

The [synthetic benchmark](../examples/responsive.py) measures project
opening separately from 200 warm seeks, starts and stops. It exercises
temporary faders and compares samples with independent fresh previews.
Run `python examples/responsive.py` without an audio device.

~~~python
import endpin as ep

with ep.PlaybackSession(workspace, position=96000, allow_full=False) as session:
    # Optional synchronization for a test or control worker.
    session.wait_ready(frames=512, timeout=10)
    session.play()
    first = session.read(512)
    session.stop()
    session.seek(120000)
    session.wait_ready(frames=512, timeout=10)
    session.play()
    second = session.read(512)
~~~

* Construction opens the workspace and resolves the clock and region.
  Pass an open `Workspace` to avoid reopening its revision. Snapshot
  verification, pinning and audio preparation run in the background.
  Use `status()` to update a host without blocking on a render.
* `position` and `seek(frame)` are absolute project frames inside the
  fixed half-open `region` (a name or pair of frames, default whole song).
  A seek moves the cursor immediately. Cached positions are available
  immediately. For a cold jump the worker prioritizes the new cursor
  after any in-flight work finishes.
* `play()` starts or resumes. `stop()` holds the next frame. At the end
  of a one-shot visit the session stops and prepares the start for the
  next Play. `loop=True` repeats until stopped. Only `close()` terminates
  the workers. It waits for in-flight work and releases private snapshots.
* Run `read(n)` on one feeder thread outside hardware callbacks. It
  returns up to `n` stereo float32 frames, channels first. A short block
  can reach a buffer boundary or the end. An empty array means stopped.
  `None` means the requested audio is still missing. Leave the device
  deadline and any output padding to the host. Missing frames never
  count as delivered. For a feeder that can wait and needs quantized
  switches, use [Playback](playback.md).
* `wait_ready(frames=1, token=None, timeout=None)` can wait for up to
  one window of audio from the cursor, clipped to the one-shot end.
  Pass the token returned by a workspace edit to wait for that version.
  A later version can supersede it and cause `Conflict`. Keep waits off
  the user interface and feeder. The host can request Play while the
  cursor is still cold.

## Listen to a fader move

With a prepared track score, `session.controls` returns a private copy
of every track's gain, pan, mute and solo settings. Custom master outputs
and cached stereo mixes without stems have no editable faders.

~~~python
controls = session.controls
if controls is not None:
    controls["backing"]["gain"] = 0.6
    session.adjust(controls, fade=128)
    # Read blocks while auditioning, then restore the saved controls.
    session.adjust(None, fade=128)
~~~

Temporary controls mix the buffered pre-fader stems as blocks are read.
They leave the workspace unchanged. To keep a move, commit the selected
fields with `Workspace.edit` against the token the operator saw. A new
active revision clears temporary controls. During playback a change fades
from the previous mix over up to 128 frames by default, bounded by the
previous prepared window. Stop and seek cut any remaining fade.
Several moves before a read collapse to the latest destination. Reversing
a fade starts at the balance reached on the last delivered frame.

## Observe preparation and recovery

The default window is two seconds. Set `window_frames` in project frames.
The worker prepares the cursor window, its successor and, when stopped,
the previous window when space allows. `cache_windows` limits retained
windows across versions (default eight, minimum three). Allow memory for
the stereo mix, each editable stereo stem, a transition and in-flight work.
Each stereo float32 signal needs eight bytes per frame. A processor that
requires the whole timeline can expand one window to the selected region.
Set `allow_full=False` to reject that fallback for excerpts.

Endpin reuses matching stems from verified versions of the same workspace.
On simple sample and mix paths, a clip moved entirely outside the window
can leave that window unchanged. Inserts with state require more conservative
invalidation. Edits prepare independently of the playing version. A stale
result cannot replace a newer observed edit. Polling defaults to 50 ms.

For eligible sample and mix paths, Endpin uses a private temporary Airlathe
store to pin input files through a one-frame silent render. This can copy
all declared files including attachments. The [Airlathe request for direct
pinning](https://github.com/philip-roy-jones/airlathe/issues/1) describes
the current cost. The playing version continues from those verified bytes.
Each new edit checks the original files again. Pass `base=run` to use an
existing render instead. Keep inputs stable and use new names for new takes.

`status()` reports `active` and `pending` tokens, `prepared` ranges,
cursor readiness, `first_block_seconds`, `full_fallbacks` and `misses`.
Inspect `error` for rejected edits and `buffer_error` for a failed
continuation. Restore inputs and call `retry()` or commit a correction.
The previous active score remains available after a failed edit.

`events()` separates control requests, version activation and the first
`deliver` after Play or a running seek. Its delay includes the host's wait
before calling `read`. Project position can jump, while `emitted` counts
frames supplied to the host across stops and loops. Verify listener timing
from device reports or a recorded monitor. For an export, publish a revision
and render its compiled graph independently.
