# Edit a song while it plays

Can the next attack land later while a previous note's delay keeps ringing?
The [Rust trial](../core/tests/session.rs) compares a registered voice with
a fresh render, moves an attack, checks its predecessor's delay and cancels
the edit. The [paced trial](../examples/native.py) measures changes in
captured samples. Both run without a device.

## Build from two trusted checkouts

For the [native authoring API](authoring.md) use stable Rust, a platform
linker and a matching Airlathe checkout. The tested Airlathe commit is
`84c2ddc3173b47c51366400f9ba172792a9291fb`. Verify its checkout separately.
The lockfile pins registry packages. The integration revision is local,
so supply its source using a private `.deps/local.toml` in the directory
where you invoke Cargo. Use an absolute path outside version control.

```toml
[patch.crates-io]
airlathe-core = { path = "/path/to/airlathe/core" }
```

```sh
cargo --config .deps/local.toml build --manifest-path core/Cargo.toml --release --locked
cargo --config .deps/local.toml test --manifest-path core/Cargo.toml --release --locked --test project
```

Only the cross-language legacy tests in `core/tests/session.rs`, the
Python examples and Python suite require the optional Python environment
and matching Airlathe library described in the README.

```sh
cargo --config .deps/local.toml test --manifest-path core/Cargo.toml --release --locked
python -m unittest discover -v
python examples/native.py
```

Activate the virtual environment or set `ENDPIN_PYTHON` for the Rust tests.
The optional scale trial uses `--test session -- --ignored --nocapture` after
the Cargo test options. `ENDPIN_SESSION_LIBRARY` can point Python at the
built `endpin_session.dll`, `libendpin_session.so` or `libendpin_session.dylib`.
Set it when using a wheel or a custom target directory. The library loads
only when opening a NativeSession.

The migration and repair tests extract earlier producers from Endpin
`770ea2f` and `27f1596` into temporary directories. Run them in a checkout
with those commits available. They skip when the historical source is unavailable.

A Rust host adds `endpin-session = "0.1.0"` to its dependencies and
overrides both crates in the host's local `[patch.crates-io]` table with
`endpin-session = { path = "/path/to/endpin/core" }` and
`airlathe-core = { path = "/path/to/airlathe/core" }`. Build the host with `cargo --config
.deps/local.toml build --release`. Enable `endpin-session/devices` for a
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
history on cold open and structural reload. The older `open` and
`open_with_stop` signatures ignore the interpreter argument. Rust owns the indexed score,
exact tempo integration, hit and bus identities, transient changes, engine
submission, transport, observation and SQLite writer. The ctypes wrapper
is for control and testing. Its manual arrays cross a JSON boundary.
Use the Rust API for an audio host. `Output::Paced` runs independently.
Drain its bounded `capture()` regularly. Never run cold import, preparation,
receipt lookup, session destruction or polling inside an audio callback.

## Edit one object

```python
import endpin as ep
import time
import uuid

with ep.NativeSession("song.sqlite", actor="stable-editor-id") as s:
    # This example uses a new workspace created with schema=2.
    s.prepare(block=128, output="manual")
    state = s.status()
    s.command("play", epoch=state["epoch"], repeat=True)
    gesture = uuid.uuid4().hex
    change = [dict(path=["tracks", "voice", "gain"], value=.7)]
    preview = s.command("audition", version=state["version"], gesture=gesture, edits=change)
    audio = s.pull(128)
    operation = s.operation_id(gesture)
    result = s.command("commit", version=preview["version"], gesture=gesture, edits=change)
    while s.status()["pending"]:
        for event in s.poll():
            if event["kind"] == "error":
                raise RuntimeError(event)
        time.sleep(.01)
    if result["operation"]:
        print(ep.Workspace("song.sqlite").receipt(operation))
    s.stop()
```

* Commands in Rust take a JSON object with an `op` key. Python takes the
  op as the first argument. The current `version` is required for every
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
* Paths are literal keys as in `Workspace.edit`. Change gain, pan, mute,
  solo or name on an existing track. The first mixer field on an implicit
  backing track creates the row. Undo removes it again. Change individual fields of a note or
  clip, supply a complete object at its ID to create or replace it, or omit
  the value there to delete it. Use existing instruments and takes. Use
  `Workspace.edit` for arbitrary score changes and revision branches for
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
  `audition_voice` in Rust. Python offers `prepare_audition()` and
  `audition_wav(path, epoch=epoch)`. This reuses an open sink or creates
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
  returns serializable `Timing` with unsigned 64-bit fields. Python returns
  a dict. `blocks` includes stopped output and `active_blocks` counts blocks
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

Opening, inspection, Play, audition, cancellation, authorization and
net-zero releases leave a legacy workspace unchanged. For an existing
workspace, check `status()["upgrade_required"]`. Call `preflight()` on
a cold path. Both Rust and Python return the schema, token, origin,
session identity, pinned hashes, current and historical names, unretained
names and `unavailable_historical_inputs`. Inspect these before approving.
The preflight can read historical files to verify availability.

**Close legacy editors first.** The first approved, nonempty native
release upgrades SQLite user_version 1 to 2 and copies verified current
and available historical inputs, including code and discarded recordings,
into the database. Everyone with database access can read these bytes.
Allow space for the archive, a checkpoint of existing history and SQLite
transaction files. Unavailable historical names keep their hashes and are
excluded from new retention. See [input recovery](workspace.md).

The host decides when to show this choice. A valid release needing
approval raises `ep.UpgradeRequired` or returns an error matching
`e.is::<endpin_session::UpgradeRequired>()` in Rust. A prior audition
stays active. On decline, cancel it. After an affirmative decision, pass
the original preflight to `s.authorize_upgrade(&plan)?` in Rust or
`s.authorize_upgrade(plan)` in Python. Retry the same gesture at the
same local version. For example, an agent can use its own retention policy
without a prompt.

```python
def authorize_if_allowed(session, policy):
    if session.status()["upgrade_required"]:
        plan = session.preflight()
        if not policy(plan):
            return False
        session.authorize_upgrade(plan)
    return True
```

Authorization is scoped to that session and workspace head. After a peer
edit or a failed save, review a fresh plan. The writer rechecks the schema,
identity, token and approved manifest under the write lock. The schema,
archive, recovery checkpoint, score and receipt commit together. On
interruption reopen and check the receipt. SQLite rolls back an incomplete
transaction. No migration occurs on an ordinary Python or CLI edit.

An older client cannot read the new history format. A database trigger
also rejects a v1 client's cursor writes if it stayed open. For legacy
tools, call `workspace.export_v1(new_path, expected=token, before_upgrade=True)`
to recover the pre-upgrade state, including the old redo branch and
original retention scope. Omit `before_upgrade` to fork the current
state with full v1 history rows. Use a new sibling filename. Each fork
receives a new identity. Keep the schema 2 database for native receipts,
targeted history and retained bytes. A workspace created directly in
schema 2 has no pre-upgrade checkpoint. Score and compiled-project
formats and digests are unchanged.

The save queue accepts up to 128 outstanding groups. Each depends on the
preceding token. A separate worker checks identity and sequence under
BEGIN IMMEDIATE, stores the delta, action, actor, gesture and operation
receipt together and reports success after commit. A pending draft can
be lost on abrupt process exit. After a missing reply, use `receipt(id)`
on Workspace or Session before resubmission. Python Workspace returns
forward and inverse edits too. Reusing a durable gesture is rejected.

`undo` and `redo` take the local version and can also take the exact
`target` from `undo_target` or `redo_target` and a unique `gesture` for
recovery. They act on the editor's latest eligible group, including a
pending release. They append conditional inverse or forward edits.
Disjoint intervening objects survive. A competing edit of the same object,
overlapping solo operations or unknown structural dependencies fence the
target. Solo overlap depends on which tracks actually enter or leave the
solo set in each transaction. Naming an implicit backing track or setting
its gain leaves an unrelated solo eligible. Separate competing solo changes
still count when a later change restores the previous mix.
A stale write invalidates its dependents. Inspect the new head.
Standalone Workspace undo and redo still traverse global history.

## Playback eligibility

Admission uses the compiled backing and verified score. The session can
route stereo track sums, pre-fader inserts, registered instruments,
compatible patches with mono or stereo outputs and mono/stereo WAVs.
Clips, sample instruments and sample backing use the same signed
[varispeed](arrangement.md#time-and-audio) at the WAV's own rate.
Offsets count source frames. Spans and fades count project frames.
An edit, seek or loop reads from the position relative to the clip start.
For example, at 48 kHz, a 24 kHz take with `offset=2` and `speed=-0.5`
reaches source frame 1 four project frames into the clip. Existing scores
need no migration. Mixer changes ramp over 64 frames.
An edit replaces only affected hits and levels. Independent delay history
advances across edits. By default direct jumps reset stream effects.
Request `context:true` to include preceding notes, delays and releases.
Structural changes stop playback for a verified reload. Reprepare and
choose a new route explicitly.

Only reachable takes are staged for native playback. A previously unused
take can require cold media admission on its first clip. Unsupported
library formats remain editable. All declared inputs still require
verification. Dry track sums retain their channel count through inserts.
The stereo stem broadcasts mono after the inserts. Header and patch facts
are collected during import. Native routing changes update per-track
source counts and check affected layouts as one group before submission.
Standalone workspace edits check the same constraints. Python instruments
and inserts can declare their output width with `capabilities.channels`.
Layout checks use these declarations without executing the code. An
undeclared processor remains editable and its output width stays unknown
until execution. Use a fresh offline render to verify the result.

For isolated source instruments and effects see [authoring](authoring.md).
For a trusted legacy native kernel use `Registry::register` with an exact source
SHA-256 and an `Arc<dyn Processor>`. See the Rust trial for a complete
example. Validate parameters in `effect` even for empty instruments.
The session calls `effect` on an instrument's voice sum and `insert` for
an assigned track effect. Both receive the original score declaration,
which can be identical in the two roles. By default `insert` delegates to
`effect` for compatibility. Override it to implement different track
processing or reject an unsupported role. An instrument may return
`Ok(None)` for a dry voice sum. A track insert must supply an effect.
Override `admit` to check any additional files against verified hashes
or explicitly handle automation. `voice` receives the original note
including channel and release velocity, literal ID, resolved interval,
rate and project length. Return an immutable age-indexed Voice plus
release frames. A mutable Effect can carry state across events. Keep
sample and reset methods bounded and free of allocation, locks and I/O.
The host is responsible for proving semantic agreement with the source.

Explicit instrument event streams, unregistered code, arbitrary downstream
graphs, plugin inserts, sample slices, sample or mix automation outside
the built-in clip envelope, patch edits or input gaps, and media or engine
budgets can prevent preparation. No fallback voice or batch render is
selected. These projects remain available to the independent Python API
and CLI. Use the original graph and its declared inputs for offline work.

## Reading the measurements

A Windows x64 release run with Airlathe `ad72004` used the real workspace, 48 kHz,
128-frame manual blocks and 100 repetitions per score size. The source
was a registered square pulse instrument with a delayed tap. Each row
times one changed object, submission and one synchronous block together.
Times are milliseconds. Cold times include opening and preparing an
already created, verified workspace.

| Notes | Cold seconds | Note p95 / p99 / max | Gain p95 / p99 / max |
| ---: | ---: | ---: | ---: |
| 1,000 | 0.364 | 0.0163 / 0.0264 / 0.0507 | 0.0121 / 0.0169 / 0.0176 |
| 10,000 | 1.831 | 0.0231 / 0.0415 / 0.0504 | 0.0203 / 0.0221 / 0.0238 |
| 50,000 | 6.041 | 0.0284 / 0.0844 / 0.1701 | 0.0220 / 0.0252 / 0.0258 |

Command-only p95 for notes was 0.0078, 0.0091 and 0.0113 ms respectively.
For gain it was 0.0037, 0.0060 and 0.0069 ms. Timings vary with machine
load. Earlier 50,000-note cold runs took 21.969 seconds before reuse of
the verified graph at position zero and 10.209 seconds afterwards.

A separate 100-cycle paced WAV run
measured time from Python intent to observing the requested level in
captured output. First and next gain p95 were 3.041 and 3.162 ms, maxima
3.130 and 3.529 ms. Stop p99 was 3.156 ms and maximum 3.240 ms. This
run reported 400 active blocks, zero misses, gaps or dropped capture
frames, a maximum engine time of 35,300 ns and maximum wake lateness of
502,569 ns. These measurements establish
neither hardware latency nor a deadline guarantee under desktop load.
Check the counters on every repeat. The two-second locked writer trial
in `tests/test_native.py` separately checks pending Undo, first writable
block silence, stale Play rejection and durable recovery.
