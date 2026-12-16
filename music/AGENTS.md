# Operating Philoop

Use the [Philoop workspace](../docs/testing.md#integration-build) and its root lock. Commands here assume `music/`. Start with [README.md](README.md), [the revision contract](docs/revisions.md), [the score contract](docs/arrangement.md) and [capture alignment](docs/alignment.md). The `philoop-music` library provides the shared score and performance APIs for the desktop and local clients. The [synthetic session](examples/production.rs) is a complete, device-free exercise.

Follow the [shared editing, verification and review guidance](../AGENTS.md).

## Producing and testing

* Build the `philoop-music` package from `music/` with the workspace lockfile. Start with `philoop-score describe`, the production example and the full release tests in README. Run formatting, Clippy and the `music_audit` example before publishing.
* Inspect declarations with inspect_json. Verify trusted input hashes and expected revision IDs. Branch into new names. Export selected alternatives and reopen session.json before discarding staging files.
* Use the same expected workspace token throughout a proposal. Never auto-retry a conflict. Follow changes or poll a native Session, inspect peer edits and reconsider. Test selective Undo after reconnecting.
* Compare identical frame intervals and stems. Test raw preview against fresh render and check unchanged regions. Level matching is for listening. Test Stop during preparation independently from emitted-frame continuity.
* Prefer manual output and synthetic file-only rehearsal. Devices need explicit intent. Protect private workspaces, archives, builds and recordings. Only build reviewed isolated source. Typed Python is optional DSP input only.
* Keep score edits reversible, call arrange after changing a graph and preserve generated nodes. Record applied visits, calibration uncertainty and reasons for a punch. See the [score contract](docs/arrangement.md) and the music library backlog in `music/TASKS.md` in the source checkout.
