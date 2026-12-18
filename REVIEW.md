# Reviewing Philoop changes

This file says how to review a change to Philoop. Agents running the panel-review skill read it, and it works as a checklist for a person too. The working rules are in [AGENTS.md](AGENTS.md); this file says how a reviewer applies them.

## Base

- `main` is the default branch. `batch1` collects the day's work. Its pull request into `main` is reviewed overnight, so review doesn't interrupt the day.
- A pull request is reviewed against its own base, and `batch1` itself against `main`.
- A branch that forked from `batch1` is reviewed against `batch1`, so the day's other work isn't reviewed again. It forked from `batch1` when `git merge-base --is-ancestor $(git merge-base <head> batch1) main` fails.
- Anything else is reviewed against `main`.

## State of the codebase

Philoop combined three repositories on 2026-12-14: Roomful became `app/`, Endpin became `music/` and Airlathe became `audio/` (renamed on 2026-12-16). Each component still keeps its own AGENTS.md, README, docs and audit, and several topics, such as sessions, revisions and live playback, are documented in more than one component. Below the surface the code is inconsistent.

- Judge the change on its own terms. Matching nearby code is no defense when that code is wrong, and a finding stands even if similar code exists elsewhere.
- New code that copies a bad pattern is a finding. A pre-existing problem the change doesn't touch is not; list it under noticed.
- When docs and code disagree, the code is what runs. Report a doc that the change makes wrong.

## Rules for every reviewer

- Don't build, test or run anything. Other worktrees on this machine build constantly, and extra load has caused audio dropouts while the musician plays.
- Philoop is pre-release. Old formats and options should be removed or rejected cleanly; a new legacy mode or compatibility shim is a finding.
- Where DAWs disagree, Philoop follows FL Studio.
- Treat these as high severity: allocation, locks, file access or plugin calls in a device callback; opening a device, launching a harness, compiling or sending recordings without an explicit request; losing or corrupting a saved song.

## Lenses

Philoop adds four lenses and extends correctness, tests and integration. Its lenses cover its written rules, so skip the generic rules lens.

| Lens | Runs when |
| --- | --- |
| realtime | a path under `audio/src/` other than `audio/src/batch/` and `audio/src/cli.rs`, or under `audio/native/`, changed |
| persistence | `music/src/` store, score, starter, takes, playlist, evidence, program, stock or workspace files; `audio/src/batch/` store, archive, project, collection, identity, stage, session, replay or media; `audio/schema/`; `app/src/` takes, sources, template, print or session; or `app/src/templates/` changed |
| surfaces | `app/src/` lib, bridge, agent, mcp, monitor, listen, harness, actions, typed or check; `app/src/agent/` or `app/src/bin/`; `music/src/bin/`; `music/src/tools.rs`, `music/src/workspace.rs` or `music/src/workspace/`; `audio/src/cli.rs`; or any `docs/`, `README.md` or `AGENTS.md` changed |
| ux | `app/src/` pages, panels, display, timeline, style, editor, arrangement or model (files or folders), or `app/src/rehearsal/` pages, keys or editing changed |

### Additions to correctness

- Units and coordinates: frames, samples, ticks, beats, bars and seconds; sample-rate and tempo-map conversions; 128-frame block edges; meter changes.
- Concurrency outside the audio callback: the SQLite writer lock, peer writers, queued writes, Stop during preparation, the desktop and an agent editing at once.
- Temporary audition, applied frames and committed choices must stay separate.

### Additions to tests

- Tests are device-free: Manual output, synthetic files and empty scratch directories.
- Where audio output changes, compare preview audio against a fresh reference render over identical frame intervals.
- Where an action exists in both, exercise the desktop path and the agent path.

### Additions to integration

- Meanings that changed on the base: units, defaults, meter, song format, and request options that were removed.

### realtime: Real-time audio

Review real-time safety in the audio path. Device callbacks are built in `audio/src/device.rs` and used from `audio/src/live.rs` and the output helper in `audio/src/main.rs`. The desktop render thread feeds them from `audio/src/session/bridge.rs`.
- Code that can run inside a device callback must not allocate or free (Vec growth, Box, String or format!, cloning heap data, collect), take a lock another thread can hold, touch files or the network, log, call a plugin, block on a channel, or panic (unwrap, expect, unchecked indexing).
- Per-block work on the render thread must stay bounded. Flag new allocation, locking or I/O there when it can delay a block.
- Check lock-free handoffs (ordering, wraparound, torn reads), the 40 ms lead while playing, dropout accounting (missed and gaps stay non-fatal), thread priority promotion, and shutdown and device-loss paths.
- Monitor output must match a fresh render of the same frames. Flag any path where they can diverge.

### persistence: Project files and recovery

Review the saved project and the files around it.
- Round trip: save, reopen and inspect must give the same score, digest and identities for notes, controls and sources.
- Recovery after an interrupted write, close or crash, including receipts and journals.
- Unsupported or invalid files must be rejected without creating, changing or deleting anything in their directories.
- Retention and deletion choices are honored. Supporting files are archived as attachments. DSP dependencies are declared on their nodes.
- Approved dry inputs, timing uncertainty, applied visits and useful alternatives are preserved.
- Saved songs never contain machine paths, prompts, agent identities or credentials.

### surfaces: Editing service and agent API

Review the shared authoring service and the interfaces built on it. The desktop, `philoop-agent` (JSON lines and `--mcp`) and the CLIs (`philoop-score`, `philoop-render`) must reach each musical action through one implementation: `Desk` in `app/src/lib.rs` and the music library's workspace APIs.
- Flag logic duplicated in a UI handler or a single interface, and new actions that one surface can't reach.
- Requests: fields are validated and treated as data; tokens and digests are checked; conflicts are reported, never retried automatically; another writer's work is never silently replaced.
- A file-only path to the action still exists.
- `describe` output, examples and docs (`docs/agent-api.md`, `docs/editor.md`, component READMEs and docs) match the new behavior.

### ux: Musician-facing UI

Review musician-facing behavior in the desktop UI against FL Studio and [PHILOSOPHY.md](PHILOSOPHY.md): the musician can inspect and adjust each choice, hear what it contributes, return to the original and reuse what they learn.
- Report concrete, user-visible defects: a gesture Undo can't reverse, a display that disagrees with what plays or saves, a control that acts on the wrong target or selection, focus or shortcut conflicts, and keyboard or mouse behavior that contradicts Philoop's existing conventions or FL Studio's documented behavior (name the source).
- Leave out taste, wording and layout preferences.

## Keep out of the repository

Recordings and renders, songs and stores, plugin binaries and state, files over 1 MB, absolute machine paths (except in tests that build temporary paths), lockfiles other than the root `Cargo.lock`, and typed DSP sources outside `app/src/templates` and `tests/fixtures/processors`. `tools/audit.ps1` enforces part of this.

## Proving a finding

- Packages: `philoop` (app), `philoop-music`, `philoop-engine` and the typed DSP compiler's package. Run only the new test, with `cargo test --release --locked -p <package> --test <file> <name>`, or `--lib` or `--bin philoop` for a unit test.
- Work in a separate worktree. Its own target directory keeps the build away from the musician's running `target/release/philoop.exe`.
- If a test fails only because cmd.exe can't find a script in its own directory, rerun it with `NoDefaultCurrentDirectoryInExePath` unset. That failure comes from the shell, not the code.
