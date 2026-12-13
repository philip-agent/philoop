# Endpin agent handoff

Start by running the [synthetic session](examples/production.py). The current package compiles a score, resolves repeated regions, estimates timing from a guide, and selects dry passages. The example assembles the session by hand. The next step is to make that session recoverable and editable across agent runs.

## First milestone — reopen and revise a performance

1. **Define a versioned session document.** Store the source score, backing reference, capture reports, selection program, calibration inputs and results, alternatives and creative intent. Reference large files by relative path and hash. Keep engine manifests with their store. Prove that moving an exported session to a fresh directory preserves every required file and that missing inputs are reported before execution.
2. **Make decisions reversible.** Give a recorded pass and each selection a stable identity. Let a new agent branch from a saved decision, replace a single phrase and compare alternatives. Reopen both versions and confirm the previous output remains reproducible. The first test should replace the RMS criterion in the example with a different criterion using the same take.
3. **Connect the session to an Airlathe performance.** Turn regions into frame visits, retain requested and applied changes separately, and recover incomplete takes. Rehearse a seek, a graph swap and an early stop with synthetic audio. Show which passages are usable, preserve the raw recording and explain any missing replay input. Do not assume a clean capture means a clean monitor.
4. **Test the project boundary.** Extend [the independent replay test](tests/test_boundary.py) with an archival score and an installation containing only Airlathe. Compare its output to the original audition. Record compatible engine revisions or capabilities for installation and CI.

## Next — improve the producer's tools

* **Timing and comping.** Keep measured clock fit, correction and manual override distinct. Test ambiguous guides, drift, partial passes and dropouts. Support phrase choices across multiple takes and audition joins with configurable fades. Preserve an explicit fallback for sessions without a guide.
* **Musical time.** Add meter changes, pickups and tempo-relative events when a real score needs them. A tempo revision should make the treatment of recorded audio explicit. Retain exact frame positions for fixed material.
* **Audition and listening.** Let an agent request bounded, level-matched comparisons and inspect stems, costs and differences. Keep aesthetic preferences separate from technical measurements. Compare multiple proposals without requiring one ranking algorithm.
* **Musician collaboration.** Expose revision and selection operations to Roomful so a musician can listen, annotate a region, accept a take and reverse a decision. Keep the interface and harness integration in Roomful. Test a handoff between two agents and a musician without relying on chat history.

## Requests for the Airlathe maintainer

Keep real-time scheduling, device access, DSP and plugin hosting, applied-frame logging, render caches, snapshots and verification in Airlathe. Send a small reproducer and a proposed input/output contract when the public surface falls short. Endpin owns the producer workflow and the interpretation of those results.
