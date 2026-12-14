# Edit a song while it plays

Can the next attack land later while a previous note's delay keeps ringing?
The [Rust trial](../core/tests/session.rs) compares a registered voice with
a fresh render, moves an attack, checks its predecessor's delay and cancels
the edit. The [paced trial](../examples/native.py) measures changes in
captured samples. Both run without a device.

## Build from two trusted checkouts

Use the Python environment and Airlathe release build in the README.
Airlathe must provide its public Rust `session` module. The Python package
alone supports independent authoring, inspection, revision management,
offline transforms and render. Python wheels do not embed the optional
Endpin native library.

For unpublished Rust dependencies, create a local `.deps/local.toml`
in the directory where you invoke Cargo. Use absolute paths to the two
checkout core directories. Keep this override outside version control.

```toml
[patch.crates-io]
airlathe-core = { path = "/path/to/airlathe/core" }
```

```sh
cargo --config .deps/local.toml build --manifest-path core/Cargo.toml --release --locked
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

A Rust host adds `endpin-session = "0.1.0"` to its dependencies and
`endpin-session = { path = "/path/to/endpin/core" }` to the same local
patch table alongside Airlathe. Build the host with `cargo --config
.deps/local.toml build --release`. Enable `endpin-session/devices` for a
host that explicitly requests hardware. Put the matching `airlathe-audio`
executable beside the host or set `AIRLATHE_AUDIO`. Default builds use
manual or paced output and need no physical audio device.

## Control ownership

```rust
use endpin_session::{Output, Registry, Session, Stop};
use serde_json::json;
use std::path::Path;

fn first_block(path: &Path, python: &Path) -> anyhow::Result<Vec<[f32; 2]>> {
    let stop = Stop::default();
    let epoch = stop.epoch();
    // Keep a clone with the caller before dispatching either cold operation.
    let mut s = Session::open_with_stop(path, python, "editor-id", stop.clone())?;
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

Python runs only for the verified cold workspace import and full reload
after structural changes or failed transactions. The interpreter must
import both packages from trusted locations. Rust owns the indexed score,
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
  a null operation. A rejected command leaves the previous audition intact.
* Paths are literal keys as in `Workspace.edit`. Change gain, pan, mute,
  solo or name on an existing track. Change individual fields of a note or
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
  Always pass the captured `epoch`. Rust hosts can also audition a trusted
  standalone file with `audition_wav` or a dry kernel with `audition_voice`.
* Call `poll()` on every control tick, even during continuous gestures.
  `saved` confirms a committed operation, `external` supplies ordered path
  changes, `reset` requires a fresh snapshot and explicit preparation, and
  `error` reports a failed operation or audio error. Inspect rejected
  `drafts` before deciding to reapply. A blocked session needs recovery
  through poll or reopen. Wait for receipts before closing. Closing drains
  the writer and can wait for a busy database.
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

## Recovery and compatibility

The first native write atomically upgrades SQLite user_version 1 to 2.
Upgrade all clients before writing or keep a separate untouched database
for older clients. Older Endpin builds reject this workspace. Export an
ordinary v1 revision and create a new workspace for a downgrade without
the private history. Score and compiled-project formats and digests are
unchanged. Native history rows hold path deltas between checkpoints.
Python authoring writes full checkpoints. The append-only change log
retains discarded branches. See [input retention](workspace.md).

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
target. A stale write invalidates its dependents. Inspect the new head.
Standalone Workspace undo and redo still traverse global history.

## Playback eligibility

Admission uses the compiled backing and verified score. The session can
route stereo track sums, pre-fader inserts, registered instruments,
compatible stereo patches and mono/stereo project-rate WAVs with unit
speed, offsets, clip gains and fades. Mixer changes ramp over 64 frames.
An edit replaces only affected hits and levels. Independent delay history
advances across edits. Airlathe resets stream effects on transport starts
and discontinuities. Seeking into a delay does not reconstruct pre-roll.
Structural changes stop playback for a verified reload. Reprepare and
choose a new route explicitly.

For a trusted native kernel use `Registry::register` with an exact source
SHA-256 and an `Arc<dyn Processor>`. See the Rust trial for a complete
example. Validate parameters in `effect` even for empty instruments.
Override `admit` to check any additional files against verified hashes
or explicitly handle automation. `voice` receives the original note
including channel and release velocity, literal ID, resolved interval,
rate and project length. Return an immutable age-indexed Voice plus
release frames. A mutable Effect can carry state across events. Keep
sample and reset methods bounded and free of allocation, locks and I/O.
The host is responsible for proving semantic agreement with the source.

Explicit instrument event streams, unregistered code, arbitrary downstream
graphs, plugin inserts, time stretching and unsupported media or engine
budgets can prevent preparation. No fallback voice or batch render is
selected. These projects remain available to the independent Python API
and CLI. Use the original graph and its declared inputs for offline work.

## Reading the measurements

A Windows x64 release run used the real workspace, 48 kHz,
128-frame manual blocks and 100 repetitions per score size. The source
was a registered square pulse instrument with a delayed tap. Each row
times one changed object, submission and one synchronous block together.
Times are milliseconds. Cold times include opening and preparing an
already created, verified workspace.

| Notes | Cold seconds | Note p95 / p99 / max | Gain p95 / p99 / max |
| ---: | ---: | ---: | ---: |
| 1,000 | 0.329 | 0.0215 / 0.0232 / 0.0710 | 0.0191 / 0.0225 / 0.0333 |
| 10,000 | 1.325 | 0.0204 / 0.0232 / 0.0462 | 0.0185 / 0.0225 / 0.0255 |
| 50,000 | 5.846 | 0.0160 / 0.0178 / 0.0451 | 0.0150 / 0.0175 / 0.0192 |

Command-only p95 for notes was 0.0105, 0.0086 and 0.0050 ms respectively.
For gain it was 0.0069, 0.0063 and 0.0033 ms. Timings vary with machine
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
