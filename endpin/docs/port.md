# Rust port inventory

Base 0d4d522 had 18 host modules, nine runnable script examples, 25 test or support files and two typed DSP fixtures. The old suites declared 148 scripting tests and 22 Rust tests. Several Rust session tests launched an interpreter. The new regression suite groups behaviors by musical outcome. It does not run the obsolete bindings, package installers, old script CLI, external player adapter or their implementation-specific race tests.

| Earlier capability | Rust surface | Evidence under core |
| --- | --- | --- |
| Arrangement, time, regeneration, graph edits, tempo, layout and mixer | arrange, time, score, workspace/layout, project with arrange, route, span, beat_frame, retime, apply_edits | tests/musical exact tempo and ownership, tests/production invalid routes, tests/project identity and exact digits |
| Notes, timed MIDI and actual file conversion | midi, note_events, import_notes, import_midi, export_midi | tests/musical boundary retrigger, round trip, ambiguous pairs, non-note events |
| Calibration, rehearsal, pass evidence and punch | alignment, takes, capture, backing_slices, performance_project, monitor_project | tests/musical fractional inversion, failure cases, seeks, gaps, partial capture and replay of the recorded monitor |
| Revision verification, session export, branch, diff, arbitrary graph inputs, playback assets | workspace/revision and handoff, save_revision, verify, inspect_json, branch, diff, export_session, open_session, checkout, bundle | tests/production portable takes, re-open after deleting originals, mutated pins, tests/project checkout |
| File analysis, previews, render, stems, comparison, tracking a moved note | workspace/preview, listening, analyze, analyze_wav, compare_wav, compare_phrases | examples/production, tests/musical level matching, tests/production raw equality and fresh vs cached Batch |
| Live mixer, auditions, channel maps, routes and faders | prepare_mix, mix_route, mix_sync, mix_graph, Session | tests/production packed channels, effects and selection tail, tests/session live event deltas |
| Workspace, actors, retained evidence, reconnect, sessions and source replacement | project, Session, store, workspace/reversal, historical, recover, preflight, receipt | tests/project two writers, controls, neutral edits, source receipts, tests/production race, rollback and selective undo/redo |
| Immediate interactive play, Stop, seeks, contextual loops, output and pacing | Session, Stop, Output, --session, --pcm | tests/project context, tests/session preparation cancellation, reference, 50k-note scale, tests/production raw PCM with empty PATH |
| Continuous playback through structural revisions | Playback, --follow, --pcm, prepare_mix | tests/production quantized swap, fade, missing evidence, retry, loop clock |
| Stock and custom sound | stock, starter, Processor, Registry, program, play_graph | starter v1 samples and echoes, tests/starter silent assignments, source pins, CLI and Rust Play, tests/session independent reference and roles, tests/project approved C and Faust, tests/typed_python compiler-free restore and optional independent stage comparison |
| Launch, discovery, packaging | endpin-native describe, Rust public API, Cargo, [Philoop CI](../../.github/workflows/rust.yml) | examples/endpin_audit, CLI subprocess tests and device-free trial |

## Deliberate changes and limits

* The control owner uses Session for fast note and fader gestures. Playback handles larger structural changes on a preparation thread. Choose a fully prepared selection or a bounded manual engine with one lookahead block, contextual seek and observable misses. The earlier persistent stem cache, player process and tuning flags have retired. Raw PCM leaves output to the caller. Packed banks support 128 stereo pairs independently of simultaneous live bus limits.
* Manual and paced playback need an admitted score. Use Airlathe Batch for independent offline graphs, external plugins and custom routing. Simple stock voices have no toolchain. A registered host kernel still needs its trusted Rust implementation. Always retain the editable revision even with a listening bundle.
* New workspaces retain evidence. Earlier database preflight and guarded migration remain Rust-only protections for existing data. There is no schema downgrade writer. Cross-account permissions depend on the filesystem. Existing absolute plugin locations cannot be bundled.
* The local Airlathe library and CLI support native sessions, Batch v1 and independent processor graph execution.
* The only Python source files in this component are examples/processors/pulse.py and shimmer.py. Their JSON fixtures carry the same typed source. Tests include inline compiler diagnostic cases. The compiler environment key, language enum, audit denylist and explanatory text are the other categories. The helper is a separate Rust executable. There is no host interpreter, dependency installer, wheel or binding in Endpin.
