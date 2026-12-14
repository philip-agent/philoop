# Author a song through Rust or JSON

Can two overlapping notes keep their release when the effect drive changes?
The [device-free trial](../core/tests/project.rs) plays the old song,
builds alternate source, rejects a trap and a stale proposal, edits pitch
and drive together, then checks the original audio again after Undo.

[Build the two local crates](native.md#build-from-two-trusted-checkouts).
Review the [C reed](../examples/processors/reed.json), [Faust
insert](../examples/processors/fold.json) and test code before running
the explicit compiler trial. Select trusted compiler binaries with
`AIRLATHE_CLANG`, `AIRLATHE_WASM_LD` and `AIRLATHE_FAUST`, or use a
trusted toolchain PATH. Only the build step needs compilers.

~~~sh
cargo --config .deps/local.toml test --manifest-path core/Cargo.toml --release --locked --test project native_proof -- --ignored --nocapture
~~~

## One contract for scripts and hosts

`endpin_session::project(path: &Path, request: serde_json::Value)` returns
`anyhow::Result<Value>`. `project_with_registry(path, request, registry)`
also accepts a host Registry. The CLI `endpin-native PATH` reads one UTF-8
JSON object from stdin and prints the result or an object containing
`error` with nonzero exit status. Use `{"op":"describe"}` for discovery.
The pathname is a workspace unless specified below. Use your own new
directory and new output names. Cold operations can read and hash all
inputs. Keep them off the audio thread.

~~~rust
use endpin_session::{project, render, Registry};
use serde_json::json;
use std::path::Path;

fn first_phrase(db: &Path) -> anyhow::Result<Vec<[f32; 2]>> {
    let v = project(db, json!({"op":"create","frames":96000,"rate":48000}))?;
    let w = project(db, json!({"op":"edit","expected":v["token"],"actor":"writer",
        "edits":[{"path":["regions","answer"],"value":[0,{"beat":2}]}]}))?;
    render(db, w["token"].as_str().unwrap(), 0, 48000, Registry::default())
}
~~~

* `create` writes a sibling origin JSON and a schema 2 SQLite workspace.
  Supply optional `score`, editable base `project` and `files` mapping
  project-relative paths to approved SHA-256 hashes. The default is a
  stereo silent backing and empty track score. To add a WAV, write a
  unique sibling file, pin it with `files` on the same edit that adds
  `["takes","dry"]` and a clip such as `{"take":"dry","span":[0,4800]}`.
  The database retains the first bytes for each hash. Names cannot be
  rebound to other content, including after Undo.
* `inspect` returns the verified editable `project`, `score`, `files`,
  `frames`, `rate`, `origin`, `schema`, `token`, `digest` of project and
  active pins, `project_sha256`, required processor identities in
  `authorizations`, and `legacy` node names. Treat identities as claims.
  Keep approvals outside the project. For a previous or next view
  include `offset` of -1 or 1 and `expected` with the current token.
* Supply `expected` for every workspace change, build, listen and export.
  On conflict inspect the new head and reconsider. `changes` takes
  `since` with an earlier token and returns up to 100 ordered changes.
  Continue from `next` until it matches the returned head token.
* `edit` accepts an `actor` and an atomic list of `edits`. Each has an
  object-key `path` and a `value`. Omit value to remove a key.
  Edits log net changes. A no-op checks the token and keeps both history
  branches intact. Reintroduce a previously unavailable recording by
  supplying its original pin explicitly so Endpin can archive its bytes.
  `undo` and `redo` with actor move the global history cursor. For global
  Undo first inspect offset -1 and pass its digest as `checked`. Only an
  immediate Undo of your own edit can omit this unless you explicitly
  pass `global:true`. Global Undo can undo a peer's edits. Supply
  `playable:true` and execution approvals to test a full render before
  any of these writes. Default edit permits nonplaying legacy drafts.
  See [targeted session Undo](native.md) for musician gestures.
* `arrange` accepts `project` and `score` and returns the compiled graph.
  `span` and `route` take `score`, `rate`, `frames` and either `interval`
  or `visits`. `beat_frame` takes `score`, `rate`, `beat`. These ignore PATH.
  Rust also exposes `arrange`, `span` and `beat_frame` directly.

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
whole accepted transaction, including accompanying edits. Earlier
workspaces need no migration. Only new edits produce these receipts.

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
and up to 32 assigned instances including effects. Airlathe also enforces
fuel, memory, schedule and bus budgets. Measure timing on the target host.

## Listen, save and hand off

* `listen` takes start and stop frames and returns raw stereo `audio`
  pairs for up to one million frames. Rust `render(path, expected, start,
  stop, registry)` returns a vector of stereo samples. Both warm effects
  from frame zero. `export` writes the full float32 WAV at `out` and
  returns the file hash. The same 128-frame manual path checks processor
  faults, applied revision and output clock. No automatic offline fallback.
* `endpin-native PATH --session` reads one JSON command per line. Start
  with `open` including `actor` and `expected`, then `prepare` with the
  approved identities, `{"op":"play","epoch":0}` and
  `{"op":"pull","frames":128}`. See [session commands](native.md) for
  audition, cancel, commit, stop, seek, repeat and undo. Poll for saves,
  external changes and faults. Use version from status for gestures and
  epoch for transport. Notes and `["effects","fold","params","drive"]`
  updates replace only affected schedules without rebuilding modules.
  Structural changes require re-preparation. The CLI never opens hardware.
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
  Airlathe v1 playback, `mix.wav` and `edit/revision.json` with the
  declared inputs. This freezes the mix for Airlathe. Reopen the editable
  revision in Endpin for changes. Review all alternatives before sharing.
  External plugin binaries are excluded by rejecting such bundles.

## Compatibility boundary

Python remains optional for the Rust path. The existing Python authoring
and storage APIs handle standard v1 scores, including older workspace
checkpoints and native path deltas. Keep the original schema 1 database or
[approve an upgrade](native.md#recovery-and-compatibility) explicitly.
New processor nodes require this native reader. Earlier Python clients
and Airlathe Batch cannot execute that graph extension. Use a fresh
workspace for these additions and the frozen entry point for interchange.

For custom Python, only an explicitly registered trusted kernel can supply
native behavior. Otherwise review and render with the optional legacy
environment separately. Unsupported plugins, downstream routing and media
remain subject to [native admission](native.md#playback-eligibility).
Python still provides the calibration and take-selection helpers, MIDI
import, independent batch transforms, phrase comparisons, stem packing
and continuous preview workflows. No device latency or musical quality
claim follows from sample equality.
