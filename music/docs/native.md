# Edit a song while it plays

`philoop-score describe` lists command paths and required and optional
fields in `commands`. Use `--session` to hold a single actor open. During
a drag, send `audition` for temporary changes then one durable `commit`.
Use a unique gesture for each commit. To recover after a lost reply,
open the same workspace with the same actor and the current token.

~~~json
{"op":"operation_id","gesture":"fader-27"}
{"op":"receipt","gesture":"fader-27"}
~~~

The operation ID can also be computed before committing. Either that ID
in `id` or the original `gesture` works for receipt lookup. Null means
there is no durable receipt yet. Poll and inspect before retrying.

## Build with Cargo

Run `cargo build --release --locked --target-dir ../target/file-only`. Use [authoring](authoring.md) for cold project operations and [session](session.md) for the line protocol.

The [workspace](../../Cargo.toml) resolves `philoop-music` and its `philoop-engine` dependency locally.
Enable `philoop-music/devices` for a
host that explicitly requests hardware. Put the matching `philoop-output`
executable beside the host, in its `bin` folder or Mac `Contents/Helpers`
when that folder holds Philoop helpers, or set `PHILOOP_OUTPUT`. Default builds use
manual or paced output and need no physical audio device.

## Control ownership

```rust
use philoop_music::{Output, Registry, Session, Stop};
use serde_json::json;
use std::path::Path;

fn first_block(path: &Path) -> anyhow::Result<Vec<[f32; 2]>> {
    let stop = Stop::default();
    let epoch = stop.epoch();
    // Keep a clone with the caller before dispatching either cold operation.
    let mut s = Session::open_native(path, "editor-id", stop.clone())?;
    s.prepare(128, Output::Manual, Registry::default())?;
    s.command(json!({"op":"play", "epoch":epoch}))?;
    let audio = s.pull(128)?;
    stop.stop();
    Ok(audio)
}
```

Use one ordinary control owner. Keep a clone of Stop with the initiating
thread. Capture `epoch()` when a transport request is made, including before
cold work. `stop.stop()` advances the epoch directly at the engine, even
while the control owner is unavailable. Older Play, Seek and audition
requests cannot start against a newer epoch. Explicitly cancel a held edit
on aborted gestures. Stop preserves released writes.

Rust verifies workspace origins, revision IDs, file pins, compiled nodes and
history on cold open and structural reload. Rust owns the indexed score,
exact tempo integration, hit and bus identities, transient changes, engine
submission, transport, observation and SQLite writer.
Use the Rust API for an audio host. `Output::Paced` runs independently.
Drain its bounded `capture()` regularly. Never run cold import, preparation,
receipt lookup, session destruction or polling inside an audio callback.

## Edit one object

* Commands take a JSON object with an `op` key. The current `version` is required for every
  edit. Use a unique gesture per release and one stable actor per editor.
  Each audition replaces the previous draft of that gesture. `cancel`
  restores the preceding intent. `commit` supplies the complete final
  edit list, with or without audition. A no-op with no queued write returns
  a null operation, including a compound release that returns every object
  to its original state. A channel layout conflict cancels that gesture's
  previous audition. Other rejected commands leave the audition intact.
  A draft with an invalid layout can be repaired in one group.
  Preview and commit the entire repair. Cancel restores the original
  draft. If the restored score cannot play, the session stops and releases
  song playback. Prepare again after fixing the layout.
* Paths are literal keys as in the cold `edit` operation. Change gain, pan, mute,
  solo or name on an existing track, or a Playlist channel's volume, pan,
  mute or solo at `["playlist","channels",id,field]`. Both ramp like
  faders without a new preparation. The first mixer field on an implicit
  backing track creates the row. Undo removes it again. Change individual fields of a note or
  clip, supply a complete object at its ID to create or replace it, or omit
  the value there to delete it. Use existing instruments and takes. Use
  the cold `edit` operation for arbitrary score changes and revision branches for
  graph changes. Never replace a workspace with an old session snapshot.
* `object(kind, id)` returns the current value and resolved span, or null
  after removal. Pass `"notes"`, `"clips"`, `"tracks"` or `"regions"`.
  `retime(old_span, [start, stop])` keeps frame and beat units, converting
  with exact rational tempo segments. Moving a named span detaches a local
  copy so unrelated region users keep their location. `snapshot()` copies
  the complete score. Command replies supply incremental `edits` from
  the preceding view, including any reversal of a transient draft.
* `play` accepts `visits` (region names or half-open pairs), zero-based
  `visit`, absolute `frame` and `repeat`. Defaults are the whole project,
  first visit, its first frame and no repeat. `seek` reuses the order unless
  a replacement is supplied. `repeat` changes the loop flag in place.
  Always pass the captured `epoch`. For a selection that should match
  this part of a full-song export, use [in-context playback](#in-context-playback).
  For FL Studio's pattern mode, Rust `prepare_pattern(pattern, 128, output,
  registry)` prepares the song holding only that pattern, once from its
  start, with no audio clip, raw note or backing. It plays through the
  normal mixer, with every mute and solo as it is. Play without visits
  then loops the pattern, and edits to the song, from a peer, a channel
  knob or a mixer ride, reach the loop. An edit that changes its sound's
  shape stops it. `looping()` names the prepared pattern. Call `release()`
  after Stop to prepare the song or another pattern. `philoop-score` takes
  the same `pattern` in `prepare`.
  For a trusted standalone WAV or a dry
  voice, call `prepare_audition(128, output)` and then `audition_wav` or
  `audition_voice` in Rust. This reuses an open sink or creates
  one at the project rate without requiring song admission. The reference
  replaces the current playback route. Use ordinary `prepare` before song
  Play if Rust `prepared()` is false. A failed reference request does not
  invalidate an edit version. After either preparation, Rust
  `audition_note(epoch, note, registry)` plays one Playlist note the way a
  Piano Roll plays a key or note you click, through the note's `channel`:
  at the channel's volume and pan and the faders of its insert and Master,
  without effects, also in place of the route. Only that instrument or
  sample loads, never the whole song. A Sampler plays its sample repitched
  from C5 to its end. For an instrument the note's tick in the song sets
  its length, and it adds its release. It returns false for a Sampler with
  no sample. A compiled instrument plays whole schedules, so it cannot
  preview a single note yet.
* Call `poll()` on every control tick, even during continuous gestures.
  `saved` confirms a committed operation, `external` supplies ordered path
  changes, `reset` requires a fresh snapshot and explicit preparation, and
  `error` reports a failed operation or audio error. Inspect rejected
  `drafts` before deciding to reapply. A blocked session needs recovery
  through poll or reopen. Wait for receipts before closing. Closing drains
  the writer and can wait for a busy database.
* Apply every `external` event in order, including changes that cannot
  play. Its `edits` include any local draft reversal and every change
  through the reported token. If a running song cannot accept the result,
  playback stops and a separate `error` follows with no edits. Continue
  polling for a repair and prepare again before Play. If the session cannot
  replay a change at all, it keeps the prior token and requests a verified
  snapshot on the workspace thread. If a poll contains a `reset`, refresh
  the entire score from `snapshot()`. That view includes all changes in
  the returned batch.
* `status()` separates local intent `version`, acknowledged local `saved`,
  durable workspace `token`, unconfirmed count `pending`, engine `applied`
  and `applied_at` on its output clock. `starting` distinguishes queued
  playback from a finished route. `frame` identifies the next project
  frame, `visit` its occurrence, `iteration` the wrap number and `output`
  the engine clock. Check `missed`, `gaps`, `capture_dropped` and `failed`.
  With device output a dropout keeps playing. `missed` counts dropouts,
  `gaps` their silent frames and `failed` stays false. `realtime` is true
  when both device audio threads run with real-time priority.
  These report engine observations. They do not prove physical delivery.
* Query `timing()` separately for a cumulative paced snapshot. Rust
  returns serializable `Timing` with unsigned 64-bit fields. `blocks` includes stopped output and `active_blocks` counts blocks
  considered for misses. Active maxima in nanoseconds are
  `max_wake_late_ns`, `max_wake_gap_ns`, `max_process_ns` and
  `max_capture_ns`. The sums `process_ns` and `capture_ns` measure engine
  processing including command application, and copying to the sink ring,
  respectively. `missed_before`, `missed_process` and `missed_capture`
  classify the first deadline crossing. `over_budget` counts engine times
  longer than a period. `streaks` counts runs of misses and `longest_streak`
  records the longest. Manual, device and unprepared sessions return zeros.
* Call `levels()` on each display frame for FL Studio's Mixer meters and
  Channel rack lights. `Levels` holds the loudest sample on each side
  since the last call, as linear gain. `inserts` has Master, `backing`,
  and each insert after its effects and fader, the `score/mix` and
  `score/track/ID` stages of the [graph](mixer.md). `channels` has each
  channel after its volume, pan, mute and solo, its `score/channel/ID`
  stage. Every insert and channel of the song has a key, also before
  playback and after a rebuild. Stopped, all read zero at once. Hold the
  peaks on screen and let them fall, as FL does. With device output they
  follow what the device has played. A Piano Roll `audition_note` plays
  outside the mixer and reads zero.

## In-context playback

To hear a selection with the same history as `render`, `listen` or export,
prepare the authorized song once and send this command to the session
owner. Substitute the captured Stop epoch, current local version and
optional expected session token. A direct jump without `context` keeps
its original fast reset behavior.

~~~json
{"op":"play","context":true,"version":1,"epoch":0,"expected":"WORKSPACE.0","visits":[[15472,16720],[5520,16128]],"repeat":true}
~~~

For `seek`, pass `context:true` again, with the version and epoch.
Capture the epoch at intent, before queueing. Serialize version checks
and the command on a worker outside the UI and device callbacks. Check
the version of the view the user chose, including any pending edits.
Poll for durable peer updates. A stale version, mismatched session token
or pending peer revision rejects the request. The independent workspace
follower cancels preparation when it observes a new revision from a peer.
For superseding local intent call `Stop::stop()` directly before enqueueing
the replacement. A fresh Play or Seek needs the new epoch.

The music library resolves score spans and calls the audio engine’s `play_context_from`.
The writer advances a private graph through the necessary prefix in
128-frame chunks and saves state for requested starts. The live engine
restores this state at discontinuities and loops. It retains no selection
PCM. The first late request can take seconds. Repeated starts can reuse
checkpoints within the revision. File reads or an in-flight processor
call can delay cancellation. A failed start never substitutes a cold jump.

* Faders follow track inserts and channel knobs follow their channel, so
  fader and knob changes can remain live. Rust `ride` holds, releases,
  cancels, settles or rejects a drag of track gain and pan or channel
  volume and pan without saving it.
  A fresh contextual start uses the latest submitted fader targets
  immediately, even if no samples were pulled after the last gesture.
  During playback the normal ramp continues across visits and loops.
  When a compatible change affects a later visit’s history, the scheduling
  thread prepares the replacement state before submitting the edit. The
  running visit retains its live processor tail, and so does the next
  pass after the loop point. The next jump between visits restores the new
  pre-roll. Bypass and reconnect use the original insert slot. Cancel a
  transient audition explicitly. A graph that requires different hardware
  or incompatible processor state still needs a new preparation.
* New revision submissions invalidate Philoop’s prepared history cache.
  A new contextual start always uses the current score. It reconstructs
  the score's state, excluding a listener's past live gestures or ramps.
* Scheduled processors, native Patch and Delay support history. Trusted
  stateless inserts may implement `Effect::clone_stateless`. Unsupported
  stateful inserts reject nonzero context starts. This engine version
  applies [history limits](../../audio/docs/session.md#selections-with-prior-dsp-history)
  to prefix length, destination count and snapshot memory. Preparation
  time also depends on the graph.

The device-free `contextual_patch_repeats_and_direct_jumps` test runs
without a toolchain. After reviewing the C and Faust fixtures, run
`contextual_release_and_edit_invalidation` with `--ignored --nocapture`
for overlapping notes, releases, cache timing, peer edits and cancellation.

## Recovery

Open a current workspace with its sealed origin beside it. A supported
interrupted journal is verified on a temporary copy before SQLite rolls
back the original. A corrupt checkpoint or unsupported format fails
without a write. For missing media, check the head with `token`, then
use `recover` with the expected token, pinned name and vacant output.
The recovered bytes must match the recorded SHA-256.

## Playback eligibility

Native sessions require a score/mix output and supported routing. Simple sample
and patch backing, stock voices, registered native kernels, approved isolated
processors, static mix inserts and supported patches run directly. Explicit
patch routing, graph edits, sliced or automated sample instruments, external
plugins and downstream masters can require [Batch](listening.md). Verify
all declared files and approved identities. Use a new preparation for
structural changes. Keep an external Stop handle during preparation.
