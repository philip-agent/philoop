# Author a song through Rust or JSON

Can two overlapping notes keep their release when the effect drive changes?
The [device-free trial](../tests/project.rs) plays the old song,
builds alternate source, rejects a trap and a stale proposal, edits pitch
and drive together, then checks the original audio again after Undo.

[Build with Cargo](native.md#build-with-cargo).
Review the [C reed](../../audio/src/processor/reed.json), [Faust
insert](../../tests/fixtures/processors/fold.json) and test code before running
the explicit compiler trial. Select trusted compiler binaries with
`PHILOOP_CLANG`, `PHILOOP_WASM_LD` and `PHILOOP_FAUST`, or use a
trusted toolchain PATH. Only the build step needs compilers.

~~~sh
cargo test --release --locked --target-dir ../target/file-only --test project native_proof -- --ignored --nocapture
~~~

## One contract for scripts and hosts

`philoop_music::project(path: &Path, request: serde_json::Value)` returns
`anyhow::Result<Value>`. `project_with_registry(path, request, registry)`
also accepts a host Registry. The CLI `philoop-score PATH` reads one UTF-8
JSON object from stdin and prints the result or an object containing
`error` with nonzero exit status. Use `{"op":"describe"}` for discovery.
The pathname is a workspace unless specified below. Use your own new
directory and new output names. Cold operations can read and hash all
inputs. Keep them off the audio thread.

~~~rust
use philoop_music::{project, render, Registry};
use serde_json::json;
use std::path::Path;

fn first_phrase(db: &Path) -> anyhow::Result<Vec<[f32; 2]>> {
    let v = project(db, json!({"op":"create","rate":48000}))?;
    let w = project(db, json!({"op":"edit","expected":v["token"],"actor":"writer",
        "edits":[{"path":["regions","answer"],"value":[0,{"beat":2}]}]}))?;
    render(db, w["token"].as_str().unwrap(), 0, 48000, Registry::default())
}
~~~

* `create` writes a sibling origin JSON and a Philoop SQLite workspace.
  Supply optional `score`, editable base `project` and `files` mapping
  project-relative paths to approved SHA-256 hashes. The default is a
  stereo silent backing and empty track score. A song has no fixed
  length, so `create` rejects `frames`. The song ends on the bar line
  after its last note or clip, and never before the end of a base
  project that makes sound. To add a WAV, write a
  unique sibling file, pin it with `files` on the same edit that adds
  `["takes","dry"]` and a clip such as `{"take":"dry","span":[0,4800]}`.
  The database retains the first bytes for each hash. Names cannot be
  rebound to other content, including after Undo.
* `inspect` returns the verified editable `project`, `score`, `files`,
  `frames`, `rate`, `origin`, `schema`, `token`, `digest` of project and
  active pins, `project_sha256`, required processor identities in
  `authorizations` and `external_nodes`. Treat identities as claims.
  Keep approvals outside the project. For a previous or next view
  include `offset` of -1 or 1 and `expected` with the current token.
* Supply `expected` for every workspace change, build, listen and export.
  On conflict inspect the new head and reconsider. `changes` takes
  `since` with an earlier token and returns up to 100 ordered changes.
  Continue from `next` until it matches the returned head token.
* `edit` accepts an `actor` and an atomic list of `edits`. Each has an
  object-key `path` and a `value`. Omit value to remove a key.
  Consecutive cold writes from the same actor with the same nonempty
  `gesture` form one timeline cursor step. Every changed sample has a distinct
  token in `changes` and can be reconstructed with `historical`. Use a
  fresh gesture for each drag. An intervening peer write ends the group.
  Edits log net changes. A no-op checks the token and keeps both history
  branches intact. Reintroduce a previously unavailable recording by
  supplying its original pin explicitly so Philoop can archive its bytes.
  For a Playlist, inspect with your actor. `can_undo` and `can_redo` describe
  the current take. Use `preview_revert` on the corresponding `undo_target`
  or `redo_target`, then pass its digest as `checked` with your actor and
  expected token. A reversal appends a receipt. Both editors share the
  history on a linked take. Use offsets for inspection only.
  On a score without a Playlist, `undo` and `redo` move the global cursor. Inspect
  offset -1 for Undo or +1 for Redo and pass its digest as `checked`.
  Immediate Undo of your own edit or immediate Redo after your own
  global Undo can omit this. Pass `global:true` only to deliberately move
  the cursor without a preview, potentially over a peer's work. Both
  operations reject `global:false` and any `target`. To reverse a sound
  by receipt use `preview_revert` then `revert` instead. Supply
  `playable:true` and execution approvals to test a full render before
  any of these writes. A draft without playback may remain editable.
  See [targeted session Undo](native.md) for musician gestures.
* `arrange` accepts `project` and `score` and returns the compiled graph.
  `span` and `route` take `score`, `rate`, `frames` and either `interval`
  or `visits`. `beat_frame` takes `score`, `rate`, `beat`. These ignore PATH.
  Rust also exposes `arrange`, `span` and `beat_frame` directly.

### Preserve numbers when exchanging JSON

The graph identity keeps integers exact and distinct from floating-point
values. Equivalent floating-point spellings such as `0.500` and `0.5`
describe one value. A neutral write creates no receipt or history entry.
The project API restores integral floats in typed processor control
declarations and generated event values for editable JSON input, then
verifies the existing identities and arrangement signature.

The clock integrates decimal beats exactly. An edit returning the same
binary64 float keeps the existing digits at that position, even when
the other endpoint of a span changes. At 48 kHz and 120 bpm the saved
`{"beat":0.0088124999999999992}` starts at frame 211. Returning it as
`{"beat":0.0088125}` with a gain edit keeps frame 211. To move deliberately
to frame 212 use `{"beat":"141/16000"}` or the frame number. Use fractions
when exact beat values must survive transfer to a new song.

Each atomic gesture records only its net changes. A drag back to the
starting pitch with a new velocity saves only velocity, so a selective
source reversal can still restore a previous pitch. Two separate saved
pitch edits each count as changes even if the second restores the first.

JavaScript Number cannot preserve arbitrary graphs. A parse/stringify
cycle may turn `1.0` into `1`, lose a negative zero or round a large
integer. For an exact copy use `fork` or `publish` and `checkout` with
the verified ID. Keep a sealed JSON file byte-for-byte and use
`inspect_json` and `verify_json` directly on that file. For editing,
send narrow leaf edits or use a lossless JSON library retaining original
number tokens. Philoop never rewrites a seal to fit converted data.

## Change a processor

1. Read the original node from the score. The inline `spec` holds source,
   language, role, ABI, latency and control metadata. For a new voice or
   effect start with either fixture. Pass `spec` to `digest`. Optional
   `dependencies` map labels to inline source strings. They are joined in
   sorted label order with a newline after each, before the main source.
   Send identical declarations to `digest` and `build`.
2. Review the entire compilation unit, compiler and environment. The
   toolchain runs with host permissions. Only authorize trusted local
   builds. A digest proves identity, never safety. Use self-contained
   source. Common file imports are diagnosed, but this check cannot
   sandbox a compiler. There is no implicit package manager, setup hook
   or project build script.
3. Call `build` with `expected`, `id`, `spec`, optional dependencies,
   `authorized_digest` matching the approved compilation unit, and
   optional `params`, `voices`, `release` in frames. Retain the returned
   `candidate`. Supply all settings again on replacement. The node holds
   the source, stereo contract, compiler and adapter hashes, isolated
   Wasm image, result hash and execution identity. Approve that exact
   identity independently before execution. Rust hosts use
   `registry.authorize(identity)`. CLI callers pass `authorized` as an
   array of approved identities. Never copy approvals out of a download.
4. Submit `check` with actor, expected token, approved identities, one
   `candidate` or several `candidates`, optional `files` and simultaneous
   edits. For the fixtures with IDs reed and fold, try the following list.

~~~json
[
  {"path":["tracks","lead"],"value":{"instruments":["reed"],"effects":["fold"]}},
  {"path":["notes","entry"],"value":{"instrument":"reed","span":[0,24000],"pitch":64,"velocity":80}}
]
~~~

5. Use the same request with `op` set to `adopt` and `checked` set to the
   preview digest. Adoption validates the entire draft again, runs the
   Manual engine from zero to the end, then conditionally commits one
   checkpoint. A failing build, bad signal, invalid routing or stale
   token leaves the previous head intact. Keep rejected source separately.
   An unattached candidate gets module validation but has no audible path.
   Reviewed adoption requires `checked`. For a deliberate single-step
   validation and write use `adopt_direct` with a built candidate instead.

### Revert a sound while keeping a peer's later notes

Save the resulting `token` when an adoption or a cold `edit` of only
processor parameters returns `reversible:true`. A receipt covers the
whole accepted transaction, including accompanying edits.
Playlist Undo and Redo follow checked take receipts across reopening.

1. Send `{"op":"preview_revert","expected":"CURRENT","target":"RECEIPT"}`.
   Inspect the restored score and source. This runs no project code.
2. After review, send `revert` with the same expected and target tokens,
   `actor`, `checked` set to the preview digest and independently approved
   execution identities for the resulting processors. A full Manual render
   precedes the conditional save. No additional edits are accepted.
3. To redo, reverse the new receipt using the latest token. Reversal
   preserves later edits to disjoint fields. It rejects intervening
   changes to any affected processor or its controls, even after their
   values have been restored. A new proposal is needed on conflict.

Instrument notes drive named freq in Hz, gate and level controls. MIDI
velocity scales level, with unity scaling unless params.level is supplied.
Pitch uses A4 at 440 Hz. Explicit freq and gate parameters conflict with
notes. Every unassigned note lane starts with gate zero, including after
deleting the last note. Set gate explicitly for a free-running voice.
Other controls are freely named. Channel and release velocity remain
in the editable notes. Each onset takes the first free instance in onset
then literal ID order. Gate-off starts the processor's own release. The
reserved tail prevents reuse for the declared release interval. Excess
overlap fails instead of stealing a note. Use 1 to 16 voices per instrument
and up to 32 assigned instances including effects. Philoop also enforces
fuel, memory, schedule and bus budgets. Measure timing on the target host.

### Typed Python

Try the [pulse instrument](../../tests/fixtures/processors/pulse.py) and
[shimmer insert](../../tests/fixtures/processors/shimmer.py). Their complete
[instrument](../../tests/fixtures/processors/pulse.json) and
[effect](../../tests/fixtures/processors/shimmer.json) specs use `"language":"python"`
in a native `processor` node. Edit the UTF-8 text in `spec.source`. The
example files match that inline text. They are never loaded by filename.

Only a trusted build needs Philoop’s separate Rust compiler. Build it
from the same reviewed checkout as the host, outside song directories.
Set `PHILOOP_PYTHON_COMPILER` to the resulting absolute executable path
(`philoop-python.exe` on Windows). The following opt-in test compiles
the reviewed synthetic sources and compares fresh CLI Play and export
after edits, build failures, Undo, Redo and revision checkout.

~~~sh
cargo build -p philoop-python --release --locked
cargo test --release --locked --target-dir ../target/file-only --test typed_python -- --include-ignored --nocapture
~~~

Use typed positional float arguments in control order. An instrument's
`tick(rate, freq, gate, level)` returns a mono sample copied to both
channels. An effect's `tick(rate, sample, mix)` operates on one channel
with independent state for left and right. Declare float globals before
functions and use `global` at function entry to update them. This profile
supports scalar calculations, comparisons, bounded loops and calls to
earlier helpers. Imports, arbitrary top-level code, dynamic calls and
recursion fail. The compiler reports line and column in the combined
`processor.py`, including any inline dependencies prepended to the source.
No Python interpreter, package resolver or external linker is involved.

The [typed DSP compiler](../../audio/docs/processors.md#typed-python) resolves Python identifiers using
Unicode NFKC and supports `!=`. Diagnostics identify the authored spelling
and position of a duplicate argument. The project retains every byte of
the original source, including distinct spellings of the same name.
Previously approved builds retain their original behavior and recipe.
To use a compiler correction, review the source, build a new candidate
and approve its identity explicitly.

1. To read an existing build use `source` with `expected`, `kind`
   (`instruments` or `effects`), `id` and optional history `offset`
   (-1, 0, 1). It returns original source via `spec`, controls, channels,
   settings, dependency texts and SHA-256 hashes, source and artifact
   digests, execution identity and compiler recipe. The recipe for typed
   Python identifies the Waspy compiler executable, its embedded lockfile
   and the intermediate Wasm. The archived module is in the score node.
2. Send `draft` with `expected`, `id`, `spec`, optional settings and
   dependencies. Pass `previous:null` to require an unused ID or the
   exact prior identity to replace a compiled processor. Omit `previous`
   for an explicitly reviewed replacement. All languages support
   this contract. Neither reading nor drafting executes a build.
3. Review the returned `draft` and its `draft_digest`. To compile, send
   `build` with that unchanged pair, the same `expected` token and
   `authorized_digest` matching the reviewed `source_digest`. Keep
   rejected drafts separately. The draft binds the base, old identity
   where available, new settings and exact dependency boundaries.
4. Review and approve the compiled identity separately. Use `check` and
   `adopt` as above. Changes to controls and notes use ordinary edits.
   They never invoke a compiler. On conflict read the latest score and
   draft again. For Cmajor, archives made before the endpoint layout fix
   preserve their original audio. If a reordered stream was silent,
   review and rebuild its source explicitly.

## Listen, save and hand off

* `listen` takes start and stop frames and returns raw stereo `audio`
  pairs for up to one million frames. Rust `render(path, expected, start,
  stop, registry)` returns a vector of stereo samples. Both warm effects
  from frame zero. `export` writes a float32 WAV at `out` and returns its hash.
  Omit the range for the full song or select a `region` or a pair of
  `start` and `stop` frames. See [listening](listening.md) for stem renders. The same 128-frame manual path checks processor
  faults, applied revision and output clock. No automatic offline fallback.
* `philoop-score PATH --session` reads one JSON command per line. Start
  with `open` including `actor` and `expected`, then `prepare` with the
  approved identities, `{"op":"play","epoch":0}` and
  `{"op":"pull","frames":128}`. See [session commands](native.md) for
  audition, cancel, commit, stop, seek, repeat and undo. Poll for saves,
  external changes and faults. Use version from status for gestures and
  epoch for transport. Notes and `["effects","fold","params","drive"]`
  updates replace only affected schedules without rebuilding modules.
  Compatible insert edits can keep playing across a loop. A structural
  change that the current session cannot accept requires a new preparation.
  See [in-context playback](native.md#in-context-playback).
* `publish` creates a sealed sibling revision at `out`, optionally with a
  `decision` object. `fork` creates a separate sibling database.
  `recover` extracts retained input `name` to a new file at `out`.
* With a JSON pathname, `inspect_json` checks declarations without opening
  referenced files. `verify` checks the seal and inputs, optionally against
  an expected revision ID. `checkout` takes the expected revision ID and a
  new sibling database path in `out`. For an unsealed graph review the
  declaration, use `verify_json` with its digest in `expected`, then supply
  that digest and the verified files map to checkout.
* `bundle` creates a new directory at `out` with `play.json` for independent
  Philoop playback, `mix.wav` and `edit/revision.json` with the
  declared inputs. This freezes the mix for Philoop. Reopen the editable
  revision in Philoop for changes. Review all alternatives before sharing.
  External plugin binaries are excluded by rejecting such bundles.

## Independent playback

Use `play_graph` with the approved identities to expand each compiled instrument
lane and effect into a Philoop stage. Keep the original editable revision.
See [offline tools](listening.md) for the engine version requirement. Stock
voices and host kernels require the native session. A portable listening
bundle also carries the full editable graph and its inputs.
