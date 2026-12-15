# Validation and migration

Start in `airlathe/` in a clean Roomful checkout. Rust and Cargo are sufficient for the default build with a linker and system audio headers. Remove interpreter directories and optional compiler tools from PATH. Keep the system toolchain available. Use synthetic files with new destinations. No physical audio access is needed.

~~~sh
cargo fmt --manifest-path core/Cargo.toml -- --check
cargo clippy --manifest-path core/Cargo.toml --locked --all-targets --all-features -- -D warnings
cargo build --manifest-path core/Cargo.toml --locked --release --bins
cargo test --manifest-path core/Cargo.toml --locked --release
cargo test --manifest-path core/Cargo.toml --locked --release --no-default-features --target-dir ../target/file-only
cargo test --manifest-path core/Cargo.toml --locked --release --features preserve-order
~~~

Use GCC or Clang on PATH to include the disposable [CLAP fixture](clap.md). Run the [optional compiler suite](processors.md) in a separate step. After the [workspace build](../../README.md#build-and-open) run `cargo run --manifest-path core/Cargo.toml --locked --release --example airlathe_audit`. Append `-- ABSOLUTE_DIRECTORY` to check an ordinary release containing the two executables and both license files. Run on staged or committed sources. The audit checks tracked names, dependency markers, both resolved feature trees and exact DSP fixture identity. It is a regression check, not a sandbox or proof about arbitrary build scripts. Review changed build scripts and generated artifacts separately. [CI](../../.github/workflows/rust.yml) exercises Windows, Linux and the headless guest recipe.

## Coverage map

The pre-migration revision `84c2ddc` had 137 scripting test methods and 235 Rust test annotations. The runtime already held much of the implementation. Equivalent behavior is checked at Rust boundaries. Script import resolution, bindings, SDK wheels, interpreter selection, script exceptions and the alternate array mixer were intentionally retired.

| Former workflow and tests | Current Rust implementation and checks |
| --- | --- |
| Entry point, API, runtime selection, distribution | `cli.rs`, `describe`, `request`, `native_batch`, `author`, audit and CI |
| Project, graph, assets, block schema and end-to-end authoring | `batch::project`, `batch::local`, validation and asset suites, [studio](../examples/studio.rs) |
| Engine, context, network, custom workers and mix reference | `local::Block`, `network::run`, `author`, sample/mixer and checkpoint tests. Immutable slices replace the pointer ABI. |
| Incremental, sample ranges, chunks, checkpoints, revisions | `batch::iteration`, planning, execution and store, tests in [batch](../core/src/batch/tests), `iteration_cli` and `author` |
| Storage, manifests, isolated execution, sandbox | `batch::collection`, `archive`, `worker` and `sandbox`, collection, native CLI and guest protocol tests |
| Audio, analysis, MIDI and native Batch | `Wave`, `batch::media`, `Signal::stats`, media unit tests, native batch and CLI MIDI round trip |
| Playback, live API, graph, patch, performance, transport | `session::Session`, `batch::session::run` and replay actions, tests `context`, `playback`, `session`, `live` and [file rehearsal](../examples/takes.rs) |
| CLAP, VST3, monitor | `batch::process_plugin`, disposable Batch and monitor workers, `build_vst3`, native fixture, parameter-order tests and archived-stage parity. The opt-in VST3 state and automation test needs a trusted external module. |
| Editable processors | [Six languages](processors.md), `processors`, `python_dsp` and optional compiler tests. Independent f64 recurrence with f32 boundaries checks 48,000 stereo frames. |
| Pulse, Glass, Seven Steps, revisit, overdub, patch | [Studio](../README.md#try-the-experiments), revision WAVs, fresh signal hashes, previews, dry and monitor comparisons |
| Iteration, revisions, checkpoints, windows and Live cost | `cargo run --manifest-path core/Cargo.toml --locked --release --example iteration` for separate, sparse, continuous and checkpoint timings, `studio` experiment reports and block timings, `session_latency` example, checkpoint and sparse-window regression tests |

## Decisions to revisit

The Glass producer compares the three saved scores sequentially. Its gain
correction follows the existing print envelope on a new mix bus. It measures
the print after any bass change, with a target peak between 0.859 and 0.861.
The earlier experiment regenerated the scores, rendered two variants in
parallel and adjusted the original print automation from the sum peak.
Seven Steps omits the former third plugin and preset arrangement. Native
plugin state and automation have separate tests.

Registered Rust kernels execute inside the calling application. They have
no disposable supervisor, CLI registration or isolated preview. Use
`batch::local::run` for previews with a baseline. The verified audition
workflow is available via the lower-level `host_audition` request protocol.
Custom archived monitor stages accept mono or stereo and produce stereo.
Arbitrary multichannel custom inserts require a compatible CLAP layout.
Planar f32 audio and f64 measurements do not preserve exact integer
comparisons above 2^53 or rational rate annotations.

Old arbitrary host callbacks require a port. Retain original material in a separate checkout and compare against authorized references. The Glass examples retain the three editable score variants. The Rust producer uses deterministic index-addressed noise and a radix-two FFT. Fresh output is tested within this implementation. Random textures and rounding can differ from historical prints. The straight and swung trial renders produce the deck before any optional plugin. Archive separate native plugin modules and state if that coloration matters. Use the artist's judgment for comparisons.
