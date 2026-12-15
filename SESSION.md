# Native rehearsal and migration

## Integration build

Roomful and Endpin use the same Airlathe engine. Endpin supplies Starter v1 through `endpin_session::starter` and its default registry. The checked-in manifest and lockfile select these Git revisions.

| Dependency | Git source | Revision |
| --- | --- | --- |
| `endpin-session` | https://github.com/philip-roy-jones/endpin.git | `11b9817c41a256f3b19d1b567e54a6a08ea08c12` |
| `airlathe-core` | https://github.com/philip-roy-jones/airlathe.git | `d299f74c21c6a0c90562494162a00a0f842d6def` |

**Normal build.** Once both revisions are reachable on their remotes, Cargo fetches them directly. From a clean Roomful checkout, run `cargo tree --locked --depth 1` to check the selected revisions, then follow [Build and open](README.md#build-and-open). No sibling checkouts or local overrides are needed.

**Before publication.** A fresh remote build cannot fetch an unpublished commit. Use a separate PowerShell session with `CARGO_HOME` pointing to a trusted, isolated Cargo cache containing both exact Git objects under their canonical remotes, the registry index and the required crate archives. Include the crates for Airlathe's separate `python-compiler/Cargo.lock` for Windows packaging and the audit. Set `$env:CARGO_NET_OFFLINE = "true"` in that session and run the same locked commands. If an object is missing, obtain the matching cache or wait for publication. Keep the manifest and lockfile unchanged.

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

From the checkout root on Windows, use PowerShell and choose a new package destination. If you already built the folder, skip `package.ps1` and point the final audit at that folder.

```powershell
cargo fmt --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
.\audit.ps1
.\package.ps1 -Destination .\dist\Roomful
.\audit.ps1 -Package .\dist\Roomful
```

The Windows workflow removes interpreter directories from PATH. The ACL comparison uses Windows PowerShell on a synthetic folder. On Unix, `cargo test --locked --release --test workflows workspaces_and_required_assets_inherit_sibling_access` compares new databases, origins, inputs and journals with normal siblings under umasks 0002 and 0077. Its second writer uses the same OS account. To confirm cross-account access use a trusted shared test directory and a separate account with group access.

`package.ps1` builds the release binaries with `--locked`, including the optional typed DSP compiler from the same Airlathe revision under its own lockfile. It audits the portable folder and runs the packaged smoke tests. The portable check copies the desktop and agent to a new directory, sets PATH and home folders there, and plays a synthetic song without a DSP compiler. The typed test adds `airlathe-python.exe` for the build, removes the copy before replay and checks the editable result. Python is supported only as optional typed DSP source. No interpreter, provider, physical device or installed application is needed.

To repeat the compiler-free desktop, agent and listening check against that folder, run this in a fresh PowerShell session with the same Cargo setup.

```powershell
$env:ROOMFUL_PACKAGE = (Resolve-Path .\dist\Roomful).Path
cargo test --release --locked --test native standalone_agent_and_mcp -- --nocapture
```

See [device-free checks](NATIVE.md#device-free-checks) for the optional processor tests.

The audit checks tracked inputs, both locked dependency trees including build dependencies, active host build scripts, and exact portable contents and hashes. It is a regression guard, not a proof about arbitrary third-party code. The two .py files are optional numerical DSP examples for Flare and Veil. The optional airlathe-python executable is Rust, with RustPython parser crates and waspy for compilation. The binding feature in malachite-nz 0.4.22 is disabled and the audit rejects its activation. The main application has neither parser nor interpreter dependencies. Remaining language references describe the compiler contract, editable drafts, negative compiler fixtures, checks or documentation.
