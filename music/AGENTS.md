# Operating Philoop

Use the [Philoop workspace](../SESSION.md#integration-build) and its root lock. Commands here assume `music/`. Start with [README.md](README.md), [the revision contract](docs/revisions.md), [the score contract](docs/arrangement.md) and [capture alignment](docs/alignment.md). Philoop is the headless music production library. The [synthetic session](core/examples/production.rs) is a complete, device-free exercise.

Follow the [shared editing, verification and review guidance](../AGENTS.md).

## Producing and testing

* Build the locked Rust crate under core. Start with `philoop-score describe`, the production example and the full release tests in README. Run formatting, Clippy and the `music_audit` example before publishing.
* Inspect declarations with inspect_json. Verify trusted input hashes and expected revision IDs. Branch into new names. Export selected alternatives and reopen session.json before discarding staging files.
* Use the same expected workspace token throughout a proposal. Never auto-retry a conflict. Follow changes or poll a native Session, inspect peer edits and reconsider. Test selective Undo after reconnecting.
* Compare identical frame intervals and stems. Test raw preview against fresh render and check unchanged regions. Level matching is for listening. Test Stop during preparation independently from emitted-frame continuity.
* Prefer manual output and synthetic file-only rehearsal. Devices need explicit intent. Protect private workspaces, archives, builds and recordings. Only build reviewed isolated source. Typed Python is optional DSP input only.
* Keep score edits reversible, call arrange after changing a graph and preserve generated nodes. Record applied visits, calibration uncertainty and reasons for a punch. See docs for contracts and TASKS.md for future work.
