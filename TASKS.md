# Endpin development tasks

Start with [the handoff trial](examples/production.py) and [Night Crossing](examples/song.py). Before extending the public API, try implementing the new production strategy entirely in a project. Promote shared mechanisms when two different strategies need the same guarantee.

## Verified workflows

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

Airlathe owns device timing, raw capture, applied-frame logs, DSP, plugins, storage and playback. Send a minimal synthetic reproducer to its maintainer when its public mechanisms fall short.
