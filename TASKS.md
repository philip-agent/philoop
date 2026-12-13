# Endpin development tasks

Start with [the handoff trial](examples/production.py) and [Night Crossing](examples/song.py). Before extending the public API, try implementing the new production strategy entirely in a project. Promote shared mechanisms when two different strategies need the same guarantee.

## Verified workflows

* [Follow arrangement edits](docs/playback.md) in a single stream. [Paper Lanterns](examples/continuous.py) changes a note and moves a phrase after it sounds. The [playback tests](tests/test_playback.py) cover delayed and failed edits, superseded work, frame boundaries and recovery.
* [Audition one second](examples/phrase.py) with a bounded stem bank and a rolling playback window. Measure startup and seek delays. Compare the chosen frames before and after a fader edit with fresh previews.
* [Keep a project ready](docs/session.md) between gestures. The [six-track trial](examples/responsive.py) separates opening cost from Play, Stop and seek times. [Race tests](tests/test_session_races.py) exercise slow rendering, abandoned cursor requests, failed edits and shutdown.

* [Share a score](docs/workspace.md) across local processes. [Concurrent edits](tests/test_workspace.py) test conflicts, rollback and undo. A [file-only performance](examples/shared.py) switches melodies at a loop boundary and checks the entire transition against independent replay.
* [Mix tracks and inserts](docs/mixer.md), [change faders while playing](docs/live.md) and [edit notes](docs/notes.md) with stable IDs. The tests include a MIDI file round trip and a temporary fader audition superseded by another operator.

* [Reopen and revise](docs/revisions.md) a recorded performance after the original workspace disappears. The [second producer](examples/reconsider.py) selects a different take using its own timing criterion. [Independent replay](tests/test_production.py) checks both decisions and the monitor in a fresh process.
* [Inspect passes](docs/alignment.md) across gaps, seeks and incomplete capture. A [file-only rehearsal](tests/test_takes.py) changes the monitor graph, seeks, stops early and replays the exported performance.
* [Compare a region](docs/listening.md) across alternatives and retained stems. The full song trial changes one answer and checks every sample outside it.
* [Refuse stale inputs](tests/test_revisions.py) before trusted execution. A revision covers declared code and evidence, including unselected takes. A project-only hash cannot detect files changed in place.

## Next experiments

1. **Long sessions.** Measure hashing, copying and retained storage for multi-hour takes and hundreds of proposals. Compare separate branches against one batched export. Investigate reusing verified Airlathe snapshots without weakening changed-input detection or duplicating the engine's cache.
2. **Independent timing strategies.** Record two synthetic takes with different clock drift. Replace one fit with a manually annotated correction, preserve the observations and audition both joins with fades. Test the fallback when guide markers are ambiguous.
3. **Musical time.** Try a piece with a pickup, meter changes and a tempo edit. Keep fixed recordings anchored in frames and let beat-relative events move. Determine which timing operations producers cannot express reliably with the existing score.
4. **Collaboration.** Have two producers branch from the same revision and a listener accept parts of both. Record the chosen sources and verify a later operator can reconstruct each original and undo the combined choice. Keep the human interface and harness integration in Roomful.
5. **Compatibility.** Keep an archival fixture from the first revision format and render it under future supported Airlathe builds. Test a project with separately installed dependencies. Document exact versions needed to replay the result.
6. **Long playback windows.** Measure the delay from a score edit to the first changed output sample on large songs. Compare rolling previews, bounded loops and full remaining spans with and without a pinned baseline. Measure how much lead time different processors need to keep a feeder supplied. Keep device scheduling in Airlathe or the consuming host.

Airlathe owns device timing, raw capture, applied-frame logs, DSP, plugins, storage and playback. Send a minimal synthetic reproducer to its maintainer when its public mechanisms fall short.
