# Native rehearsal and migration

## Integration build

Follow [Build and open](README.md#build-and-open) at the Philoop root. The workspace builds all four packages with one lock. Run `cargo tree --workspace --locked --depth 1` to inspect the graph. The desktop and `philoop-agent` use the same Rust authoring service. The [music library](music/README.md) derives the arrangement and performance, including Starter v1. The [audio runtime](audio/README.md) executes the graph. The Rust compiler in `audio/python-compiler` accepts optional typed DSP. It is a separate executable and embeds the root lock for build provenance. New builds can have different identities. Keep approved archives and source together.

The command line tools ship together. Use `philoop-score` for lower-level score, capture and timing operations, `philoop-render` for raw graphs, analysis and Batch, `philoop-output` for isolated audio delivery and `philoop-python` for optional typed DSP. Older projects retain the exact Starter v1 bytes, metadata.endpin seals, .airlathe store, lock names, environment variables and processor ABI. No automatic project conversion is needed. New take links and inverse receipts are additional SQLite tables in format 2.

These public main commits are historical inputs. The imports preserve both Git histories. Cargo only uses local paths for the components. No other checkout, Git dependency or Cargo patch is required.

| Source | Commit | Location |
| --- | --- | --- |
| philip-roy-jones/roomful | `65f3de37df1f7dbf30d5a72a6686875b9b606bab` | root |
| philip-roy-jones/endpin | `6e1106ca4ae9cf83af527f4aedea34a85aa5d646` | `music/` |
| philip-roy-jones/airlathe | `d0cdb2f8c23dd9afa3e630722681b4b65234195f` | `audio/` |

For focused checks, run these commands from the Philoop root. Keep both file-only builds in a separate target directory to preserve the workspace CLI and desktop playback helper. A package-only build of `philoop` leaves the existing helper in place. To restore a replaced helper, rebuild the full workspace with the same target settings as the desktop.

```sh
cargo build --workspace --release --locked
cargo test -p philoop-music --release --locked --target-dir target/file-only
cargo test -p philoop-engine --release --locked --no-default-features --target-dir target/file-only
```

With default Cargo settings, `target/release/philoop-render describe --section transport` should still report playback. The CLI in `target/file-only/release` should list only rehearsal. On Windows, run `.\tests\package-paths.ps1 -Scratch .\dist\package-regression` after these checks with a new scratch directory. It tests a configured host build, stale release files and mismatched helpers.

The [root workflow](.github/workflows/rust.yml) runs independent engine checks, a synthetic production example, release inventory audits and typed DSP on Windows and Linux. It points the independent Stage, Batch and rehearsal tests at the workspace CLI and audio helper. It builds the container from the Philoop root and stages the portable product on Windows. Component manuals use paths relative to their component directory.

## What changed

The base at `98a1b5f` had 98 Rust tests and 51 interpreter-driven tests (32 desktop, 11 listening and 8 provider checks). Several already exercised equivalent workflows. By `c0b4112`, the desktop package had 107 Rust tests on Windows and a separate synthetic provider executable. Philoop adds a first-launch check that protects the original Roomful home. The table maps the earlier workflows to their current tests.

| Former responsibility | Current owner | Repeatable evidence |
| --- | --- | --- |
| Package launcher, desktop pipe and shutdown | Native desktop, bridge and session threads | `rehearsal::shutdown`, `editing`, `processors::feedback`, `standalone_agent_and_mcp` |
| New song, Night Bloom and voices | `template` and the shared `starter` | The music library covers A4 levels, release lengths and alternating echoes. Philoop checks frozen stereo samples, the full Windows x64 1,706,667-frame hash, pin tampering and deletion, default registry rendering, instrument and insert routing, starter panel and independent faders. |
| Song view, time and waveform | `display`, `model`, musical beat and span APIs | `display` reverse, fractional, extreme-speed and transient checks, varispeed transport, ordered regions and exact section deletion |
| Note, mixer, clip and section edits | Session gestures, Desk, score transactions | Desktop pencil, erase, drag, undo, peer conflict, queued changes, writer lock, interrupted close and receipt recovery |
| Import, fork, checkout, archive and export | `Desk::request` and project storage | `tests/workflows.rs`, float64 desktop import, sibling ACLs, failed copy cleanup, missing and invalid media, stale paths, checked-out and bundled audio in `tests/native.rs` |
| Region preview, sidecar and explicit program | `Desk::preview`, handoff, `harness::ask`, `verify_request` | Literal requests and tamper checks, free-frame tail comparison, separate synthetic executable |
| Discovery, install, review, launch and revoke | `harness`, desktop picker and Agent | `tests/providers.rs` runs a separate native driver with synthetic executables, edited installer, fake installation and both provider plans. Library tests cover cancellation, exit and partial staging. |
| Listening, request ranges and original cache | `listen::Listener`, `philoop-agent --listen` | Pipe-level MCP startup and revocation, repeated windows, moved and missing events, changed tempo, limits and revision races |
| Authoring examples and processor replay | Desk proposals, source panel, archives and audio execution | Explicit tests in `rehearsal::processors` and `tests/native.rs`, including failed diagnostics, seven processors across six languages, repeats, seek, cancellation and reversible edits |
| Test fixture scripts | `rehearsal::fixtures`, independent score writes and a test-only SQLite writer lock | Deterministic Rust WAVs, reference renders, numeric note loads and concurrent sessions |

Obsolete format 1 migration, historical writer emulation, interpreter hosting, arbitrary script export and distribution wheels are retired. The current peer test verifies that an invalid channel change cannot commit half an edit. Earlier timing measurements used different binaries and fixtures. Rerun the opt-in timing tests on a quiet machine for device-free observations. They do not measure hardware latency.

## Run the checks

From the checkout root on Windows, use PowerShell and choose a new package destination. If you already built the folder, skip `package.ps1` and point the final audit at that folder.

```powershell
cargo fmt --all --check
cargo build --workspace --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
.\audit.ps1
.\package.ps1 -Destination .\dist\Philoop
.\audit.ps1 -Package .\dist\Philoop
```

The Windows workflow removes interpreter directories from PATH. The ACL comparison uses Windows PowerShell on a synthetic folder. On Unix, `cargo test --locked --release --test workflows workspaces_and_required_assets_inherit_sibling_access` compares new databases, origins, inputs and journals with normal siblings under umasks 0002 and 0077. Its second writer uses the same OS account. To confirm cross-account access use a trusted shared test directory and a separate account with group access.

`package.ps1` builds all six release binaries together with `--locked` and an explicit Windows host target from `rustc -vV`. Cross-packaging is unsupported. Both scripts use Cargo's target directory and its `<host-triple>/release` subdirectory, even when the build target is unset. Paths may contain spaces. Run the separate audit with the same checkout, toolchain and target directory before rebuilding. It compares every byte to the source or host build and only then runs the staged transport and helper checks. The helper must recognize `philoop-output-v1` and reject the missing mapping before any device access.

The portable check copies the desktop and agent to a new directory, sets PATH and home folders there, and plays a synthetic song without a DSP compiler. The typed test adds `philoop-python.exe` for the build, removes the copy before replay and checks the editable result. Python is supported only as optional typed DSP source. No interpreter, provider, physical device or installed application is needed.

To repeat the compiler-free desktop, agent and listening check against that folder, run this in a fresh PowerShell session with the same Cargo setup.

```powershell
$env:PHILOOP_PACKAGE = (Resolve-Path .\dist\Philoop).Path
cargo test --release --locked --test native standalone_agent_and_mcp -- --nocapture
```

See [device-free checks](NATIVE.md#device-free-checks) for the optional processor tests.

The audit checks tracked inputs, the locked workspace graph including build dependencies and the separate runtime tree, active host build scripts, and exact portable contents and hashes. It is a regression guard, not a proof about arbitrary third-party code. The portable folder contains two typed DSP inputs for Flare and Veil. Each engine has another pair of test inputs in the source tree. The optional philoop-python executable is Rust, with RustPython parser crates and waspy for compilation. The binding feature in malachite-nz 0.4.22 is disabled and the audit rejects its activation. The main application has neither parser nor interpreter dependencies. Remaining language references describe the compiler contract, editable drafts, negative compiler fixtures, checks or documentation.

### Offscreen movement rehearsal

Create an empty scratch directory and set `PHILOOP_TRACE_DIR` to its absolute path. Run `cargo test --release --locked --bin philoop -- late_ride_under_writer_lock scope_drag scope_velocity scope_shared --test-threads=1 --nocapture`. The fixtures use synthetic music, Manual output and egui triangles. They write 1536 by 960 RGB frames named `ride000.rgb`, `move000.rgb`, `velocity000.rgb` and `shared000.rgb` in order. The log reports the first changed sample and affected frames. Captions and a pointer overlay mark gesture steps. Playback of these images illustrates order only. Leave the variable unset for timing measurements.

With FFmpeg available, run this in the scratch directory for each prefix.

```sh
ffmpeg -framerate 2 -f image2 -video_size 1536x960 -pixel_format rgb24 -vcodec rawvideo -i ride%03d.rgb -vf fps=24 -pix_fmt yuv420p ride.mp4
```
