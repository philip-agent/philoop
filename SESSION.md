# Native rehearsal and migration

## Integration build

Use a disposable clone or a fresh workspace for local integration. This branch requires `endpin_session::starter` with Starter v1 in Endpin's default registry. The old published pin cannot compile this branch. Until newer public pins are available, put these lines in the **ignored** `.cargo/config.toml` in that disposable workspace. Replace both placeholders with the absolute forward-slash paths of reviewed Rust-only checkouts.

```toml
[patch.crates-io]
endpin-session = { path = "<Endpin checkout>/core" }
airlathe-core = { path = "<Airlathe checkout>/core" }
```

Run `cargo metadata --format-version 1` once to resolve the local patch. Review the lockfile difference. Keep the temporary lock and config in that disposable workspace. CI uses the published pins and needs their coordinated update before release. Never commit local overrides or unpublished Git revisions.

## What changed

The base at `98a1b5f` had 98 Rust tests and 51 interpreter-driven tests (32 desktop, 11 listening and 8 provider checks). Several already exercised equivalent workflows. The following groups identify where the old behavior lives now. The new suite has 107 Rust tests on Windows, plus a separate synthetic provider executable. Rust tests often exercise multiple operations in one song.

| Former responsibility | Current owner | Repeatable evidence |
| --- | --- | --- |
| Package launcher, desktop pipe and shutdown | Native desktop, bridge and session threads | `rehearsal::shutdown`, `editing`, `processors::feedback`, `standalone_agent_and_mcp` |
| New song, Night Bloom and voices | `template` and Endpin's shared `starter` | Endpin covers A4 levels, release lengths and alternating echoes. Roomful checks frozen stereo samples, the full Windows x64 1,706,667-frame hash, pin tampering and deletion, default registry rendering, instrument and insert routing, starter panel and independent faders. |
| Song view, time and waveform | `display`, `model`, Endpin beat and span APIs | `display` reverse, fractional, extreme-speed and transient checks, varispeed transport, ordered regions and exact section deletion |
| Note, mixer, clip and section edits | Session gestures, Desk, Endpin transactions | Desktop pencil, erase, drag, undo, peer conflict, queued changes, writer lock, interrupted close and receipt recovery |
| Import, fork, checkout, archive and export | `Desk::request` and Endpin projects | `tests/workflows.rs`, float64 desktop import, sibling ACLs, failed copy cleanup, missing and invalid media, stale paths, checked-out and bundled audio in `tests/native.rs` |
| Region preview, sidecar and explicit program | `Desk::preview`, handoff, `harness::ask`, `verify_request` | Literal requests and tamper checks, free-frame tail comparison, separate synthetic executable |
| Discovery, install, review, launch and revoke | `harness`, desktop picker and Agent | `tests/providers.rs` runs a separate native driver with synthetic executables, edited installer, fake installation and both provider plans. Library tests cover cancellation, exit and partial staging. |
| Listening, request ranges and original cache | `listen::Listener`, `roomful-agent --listen` | Pipe-level MCP startup and revocation, repeated windows, moved and missing events, changed tempo, limits and revision races |
| Authoring examples and processor replay | Desk proposals, source panel, Endpin archives and Airlathe | Explicit tests in `rehearsal::processors` and `tests/native.rs`, including failed diagnostics, seven processors across six languages, repeats, seek, cancellation and reversible edits |
| Test fixture scripts | `rehearsal::fixtures`, independent Endpin writes and a test-only SQLite writer lock | Deterministic Rust WAVs, reference renders, numeric note loads and concurrent sessions |

Obsolete format 1 migration, historical writer emulation, interpreter hosting, arbitrary script export and distribution wheels are retired. The current peer test verifies that an invalid channel change cannot commit half an edit. Earlier timing measurements used different binaries and fixtures. Rerun the opt-in timing tests on a quiet machine for device-free observations. They do not measure hardware latency.

## Run the checks

```powershell
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
.\audit.ps1
.\package.ps1 -Destination .\dist\Roomful
.\audit.ps1 -Package .\dist\Roomful
```

The Windows workflow removes interpreter directories from PATH. The ACL comparison uses Windows PowerShell on a synthetic folder. On Unix, `cargo test --locked --release --test workflows workspaces_and_required_assets_inherit_sibling_access` compares new databases, origins, inputs and journals with normal siblings under umasks 0002 and 0077. Its second writer uses the same OS account. To confirm cross-account access use a trusted shared test directory and a separate account with group access.

The portable check copies the built desktop and agent to a new directory, sets PATH and home folders there, and starts a synthetic song with no optional compiler. The typed test copies only the trusted DSP compiler for the build, removes the copy before replay and checks the editable result. Set `ROOMFUL_PACKAGE` to the absolute portable folder to use its binaries in the [standalone tests](NATIVE.md). No provider, physical device or installed application is needed.

The audit checks tracked inputs, both locked dependency trees including build dependencies, active host build scripts, and exact portable contents and hashes. It is a regression guard, not a proof about arbitrary third-party code. The two .py files are optional numerical DSP examples for Flare and Veil. The optional airlathe-python executable is Rust, with RustPython parser crates and waspy for compilation. The binding feature in malachite-nz 0.4.22 is disabled and the audit rejects its activation. The main application has neither parser nor interpreter dependencies. Remaining language references describe the compiler contract, editable drafts, negative compiler fixtures, checks or documentation.
