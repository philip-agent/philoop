# Roomful score and session reference

Endpin is a headless Rust music production library and JSON command line. It owns musical time, scores, arrangement, timing estimation and take selection. Airlathe owns signal execution, capture, storage and device clocks. The editor and agent call this library directly. The headless tools can run on their own.

## First song

Follow the [Roomful build](../README.md#build-and-open). Run commands in this reference and its guides from `endpin/`. The workspace CLI is `../target/release/endpin-native` with `.exe` on Windows. The focused commands below keep their own device-free CLI in `../target/file-only/release`.

~~~sh
cargo build --manifest-path core/Cargo.toml --release --locked --target-dir ../target/file-only
cargo run --manifest-path core/Cargo.toml --release --locked --target-dir ../target/file-only --example production -- trial
~~~

[The example](core/examples/production.rs) plays no sound. It writes two WAVs into a **new** directory and compares the same phrase with one changed pitch. It checks the bass in isolation, reopens both revisions from the handoff, and checks raw previews against exports.

For a device-free [capture and comp trial](core/examples/comp.rs), set `ENDPIN_AUDIO` to a trusted `airlathe-audio` executable. Run `cargo run --manifest-path core/Cargo.toml --release --locked --target-dir ../target/file-only --example comp -- comp-trial` with a new destination. It measures a simulated seven-frame delay, rehearses two visits, joins the first attack to the second answer and checks every output sample against the dry source. The workspace retains the input, backing, dry take, monitor and decision evidence.

Put the executable on PATH or invoke it by its full path. No runtime installation, account, DSP compiler, interpreter or audio device is needed to use stock voices, edit scores, audition arrays or export approved builds. In a shell that supports single-quoted strings, run these in a new project directory.

~~~sh
endpin-native describe
echo '{"op":"create","frames":48000,"score":{"tracks":{"keys":{"instruments":["bell"]}},"instruments":{"bell":{"op":"stock"}},"notes":{"a":{"instrument":"bell","pitch":69,"velocity":100,"span":[0,24000]}}}}' | endpin-native song.sqlite
echo '{"op":"inspect"}' | endpin-native song.sqlite
~~~

Use the returned token for `expected` below. The CLI reads one JSON object from stdin. `--session` and `--follow` accept one per line.

~~~json
{"op":"preview","expected":"TOKEN","region":[23000,25000],"targets":["score/mix","score/stem/keys"]}
{"op":"edit","actor":"writer","expected":"TOKEN","edits":[{"path":["notes","a","pitch"],"value":70}]}
{"op":"export","expected":"NEW_TOKEN","out":"answer.wav"}
~~~

Songs using [Starter v1](docs/mixer.md#starter-v1) play directly with the same keys, pad, bass and pluck in Endpin and Roomful. Keep the pinned source file with the song. To read it, send `{"op":"source","expected":"TOKEN","kind":"instruments","id":"02"}` to the workspace.

## Contracts

* [Authoring](docs/authoring.md) covers Rust `endpin_session::project`, source review, approval, adoption, undo and compiler-free restore. Isolated processors support C, C++, Rust, Faust, Cmajor and optional typed Python DSP compiled by Airlathe's Rust helper.
* [Arrangement](docs/arrangement.md), [notes](docs/notes.md) and [mixer](docs/mixer.md) explain exact beats, clip fades and speeds, MIDI import, stock instruments and routing.
* [Alignment](docs/alignment.md) covers calibration, rehearsal, recorded timing and selecting a take.
* [Revisions](docs/revisions.md) and [workspaces](docs/workspace.md) cover project inspection, branch, history and handoff.
* [Native transport](docs/native.md), [continuous playback](docs/playback.md), [session](docs/session.md), [live mix](docs/live.md), [output](docs/output.md) and [listening](docs/listening.md) cover controls, signals, stems and offline graphs.
* [Port inventory](docs/port.md) maps the earlier workflows and tests to their replacements. The earlier scripting API and host processors are retired. Keep earlier checkouts separate for old projects.

## Verify

~~~sh
cargo fmt --manifest-path core/Cargo.toml --check
cargo clippy --manifest-path core/Cargo.toml --release --locked --target-dir ../target/file-only --all-targets -- -D warnings
cargo test --manifest-path core/Cargo.toml --release --locked --target-dir ../target/file-only
cargo run --manifest-path core/Cargo.toml --release --locked --target-dir ../target/file-only --example endpin_audit -- ../dist-endpin
~~~

The last command audits tracked files and the locked dependency tree, stages a fresh distribution from the built executable and prints file hashes. Omit the destination for a source-only check. Run from a Git checkout. The binary distribution includes the manual and DSP fixtures. Code links and Cargo commands refer to the source repository.

For opt-in tests, review the fixtures, use the trusted compiler paths in [authoring](docs/authoring.md), set `ENDPIN_AUDIO` and `ENDPIN_BATCH` to the Airlathe audio process and CLI, and append `-- --include-ignored` to the test command. This includes the 50,000-note trial. Set `ENDPIN_STAGE_ENGINE` to its CLI to compare independent execution of the typed instrument and insert.
