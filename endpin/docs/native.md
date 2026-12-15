# Edit a song while it plays

`endpin-native describe` lists command paths and required and optional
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

Run `cargo build --manifest-path core/Cargo.toml --release --locked`. Use [authoring](authoring.md) for cold project operations and [session](session.md) for the line protocol.

A Rust host using `endpin-session` from Git must also copy the
`[patch.crates-io]` entry from [Endpin's manifest](../core/Cargo.toml)
into its workspace root. Cargo only applies patches from the root.
Enable `endpin-session/devices` for a
host that explicitly requests hardware. Put the matching `airlathe-audio`
executable beside the host or set `AIRLATHE_AUDIO`. Default builds use
manual or paced output and need no physical audio device.

## Control ownership

```rust
use endpin_session::{Output, Registry, Session, Stop};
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
  A legacy draft with an invalid layout can be repaired in one group.
  Preview and commit the entire repair. Cancel restores the original
  draft. If the restored score cannot play, the session stops and releases
  song playback. Prepare again after fixing the layout.
* Paths are literal keys as in the cold `edit` operation. Change gain, pan, mute,
  solo or name on an existing track. The first mixer field on an implicit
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
  For a trusted standalone WAV or a dry
  voice, call `prepare_audition(128, output)` and then `audition_wav` or
  `audition_voice` in Rust. This reuses an open sink or creates
  one at the project rate without requiring song admission. The reference
  replaces the current playback route. Use ordinary `prepare` before song
  Play if Rust `prepared()` is false. A failed reference request does not
  invalidate an edit version.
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

Endpin resolves the score spans and calls Airlathe's `play_context_from`.
The writer advances a private graph through the necessary prefix in
128-frame chunks and saves state for requested starts. The live engine
restores this state at discontinuities and loops. It retains no selection
PCM. The first late request can take seconds. Repeated starts can reuse
checkpoints within the revision. File reads or an in-flight processor
call can delay cancellation. A failed start never substitutes a cold jump.

* Faders follow track inserts, so fader changes can remain live.
  A fresh contextual start uses the latest submitted fader targets
  immediately, even if no samples were pulled after the last gesture.
  During playback the normal ramp continues across visits and loops.
  A committed change to a processor control, note or clip affecting
  the prefix of a future visit or repeat stops that context route.
  Status reports `context_invalidated:true` and the local version in
  `context_invalidated_at`. Wait for an explicit Play or Seek, which
  clears the notice on success. A single pass can continue with live
  history. Turning repeat on after its prefix changed requires a new
  start. Edits beginning at or after a visit's start do not affect its
  prefix. Cancel a transient audition explicitly.
* New revision submissions invalidate Airlathe's prepared history cache.
  A new contextual start always uses the current score. It reconstructs
  the score's state, excluding a listener's past live gestures or ramps.
* Scheduled processors, native Patch and Delay support history. Trusted
  stateless inserts may implement `Effect::clone_stateless`. Unsupported
  stateful inserts reject nonzero context starts. This engine version
  bounds stateful routes to 30 minutes of prefix, 128 distinct nonzero
  destinations, 12 MiB of estimated state per destination and 64 MiB of
  total snapshots. Time and memory budgets still depend on the graph.

The device-free `contextual_patch_repeats_and_direct_jumps` test runs
without a toolchain. After reviewing the C and Faust fixtures, run
`contextual_release_and_edit_invalidation` with `--ignored --nocapture`
for overlapping notes, releases, cache timing, peer edits and cancellation.

## Recovery and compatibility

Use a new schema 2 database. Keep old databases intact. For supported earlier
SQLite layouts inspect `preflight` including history-only inputs and retained
evidence. Only authorize the returned plan after reviewing retention and closing
earlier clients. The first durable save checks the plan again. Use `fork`
to create a separate workspace instead. Unsupported old processors require
a separate migration of the source.

## Playback eligibility

Native sessions require a score/mix output and supported routing. Simple sample
and patch backing, stock voices, registered native kernels, approved isolated
processors, static mix inserts and supported patches run directly. Explicit
patch routing, graph edits, sliced or automated sample instruments, external
plugins and downstream masters can require [Batch](listening.md). Verify
all declared files and approved identities. Use a new preparation for
structural changes. Keep an external Stop handle during preparation.
