# Author a song through Rust or JSON

[Build with Cargo](native.md#build-with-cargo). See the [workspace tests](../tests/project.rs) and [production example](../examples/production.rs) for device-free trials of concurrent editing, receipts, undo and rendering.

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

* `create` writes a Philoop SQLite workspace with its base graph embedded.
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
  `frames`, `rate`, `schema`, `token`, `digest` of project and
  active pins, `project_sha256` and `external_nodes`.
* Supply `expected` for every workspace change, listen and export.
  On conflict inspect the new head and reconsider. `changes` takes
  `since` with an earlier token and returns up to 100 ordered changes.
  Continue from `next` until it matches the returned head token.
* `edit` accepts an `actor` and an atomic list of `edits`. Each has an
  object-key `path` and a `value`. Omit value to remove a key.
  Consecutive cold writes from the same actor with the same nonempty
  `gesture` form one timeline cursor step. Use a
  fresh gesture for each drag. An intervening peer write ends the group.
  Edits log net changes. A no-op checks the token and keeps both history
  branches intact. Reintroduce a previously unavailable recording by
  supplying its original pin explicitly so Philoop can archive its bytes.
  For a Playlist, inspect with your actor. `can_undo` and `can_redo` describe
  the current workspace. Use `preview_revert` on the corresponding `undo_target`
  or `redo_target`, then pass its digest as `checked` with your actor and
  expected token. A reversal appends a receipt.
  On a score without a Playlist, `undo` and `redo` move the global cursor
  (with optional `checked` digest verification). Both
  operations reject `global:false` and any `target`. To reverse a sound
  by receipt use `preview_revert` then `revert` instead. Supply
  `playable:true` to test a full render before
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
integer. For an exact standalone copy use Rust `save_workspace`. For editing,
send narrow leaf edits or use a lossless JSON library retaining original
number tokens.

## Revert a change while keeping a peer's later notes

Save the resulting `token` when a Playlist edit or a cold `edit` of only
native processor parameters returns `reversible:true`. A receipt covers the
whole accepted transaction, including accompanying edits.
Playlist Undo and Redo follow checked receipts across reopening.

1. Send `{"op":"preview_revert","expected":"CURRENT","target":"RECEIPT"}`.
   Inspect the restored score. This runs no project code.
2. After review, send `revert` with the same expected and target tokens,
   `actor` and `checked` set to the preview digest. A full Manual render
   precedes the conditional save. No additional edits are accepted.
3. To redo, reverse the new receipt using the latest token. Reversal
   preserves later edits to disjoint fields. It rejects intervening
   changes to any affected processor or its controls, even after their
   values have been restored. A new proposal is needed on conflict.

## Listen, save and hand off

* `listen` takes start and stop frames and returns raw stereo `audio`
  pairs for up to one million frames. Rust `render(path, expected, start,
  stop, registry)` returns a vector of stereo samples. Both warm effects
  from frame zero. `export` writes a float32 WAV at `out` and returns its hash.
  Omit the range for the full song or select a `region` or a pair of
  `start` and `stop` frames. See [listening](listening.md) for stem renders. The same 128-frame manual path checks processor
  faults, applied revision and output clock. No automatic offline fallback.
* `philoop-score PATH --session` reads one JSON command per line. Start
  with `open` including `actor` and `expected`, then `prepare`,
  `{"op":"play","epoch":0}` and `{"op":"pull","frames":128}`. See
  [session commands](native.md) for audition, cancel, commit, stop, seek,
  repeat and undo. Poll for saves, external changes and faults. Use
  version from status for gestures and epoch for transport. Compatible
  insert edits can keep playing across a loop. A structural change that
  the current session cannot accept requires a new preparation.
  See [in-context playback](native.md#in-context-playback).
* `recover` extracts retained input `name` to a new file at `out`.
  In Rust, `save_workspace` snapshots a workspace and its pinned files
  atomically to a new `.phlp` path.

## Independent playback

Use `play_graph` to extract the nodes reachable from the requested targets
for offline Batch rendering. Host kernels require the native session.
