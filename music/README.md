# Philoop score and session reference

The music library resolves timing, arrangement, selection and history for the desktop and agent. The file-only score command also exposes timing estimates, performances and raw project operations.

## First song

Follow the [Philoop build](../README.md#build-and-open). Run commands in this reference and its guides from `music/`. The workspace CLI is `../target/release/philoop-score` with `.exe` on Windows. The focused commands below keep their own device-free CLI in `../target/file-only/release`.

~~~sh
cargo build --release --locked --target-dir ../target/file-only
cargo run --release --locked --target-dir ../target/file-only --example production -- trial
~~~

[The example](examples/production.rs) plays no sound. Two Samplers play synthetic takes. It writes two WAVs into a **new** directory and compares the same phrase with one changed pitch. It checks the bass in isolation, verifies raw previews against exports, and saves a standalone workspace copy.

For a device-free [capture and comp trial](examples/comp.rs), set `PHILOOP_OUTPUT` to a trusted `philoop-output` executable. Run `cargo run --release --locked --target-dir ../target/file-only --example comp -- comp-trial` with a new destination. It measures a simulated seven-frame delay, rehearses two visits, joins the first attack to the second answer and checks every output sample against the dry source. The workspace retains the input, backing, dry take, monitor and decision evidence.

Put the executable on PATH or invoke it by its full path. No runtime installation, account, DSP compiler, interpreter or audio device is needed to play samples, edit scores, audition arrays or export approved builds. In a shell that supports single-quoted strings, run these in a new project directory. Put a WAV file named `loop.wav` there first and use its SHA-256, for example from `sha256sum loop.wav`, in place of `HASH`.

~~~sh
philoop-score describe
echo '{"op":"create","files":{"loop.wav":"HASH"},"score":{"tracks":{"keys":{}},"takes":{"loop":"loop.wav"},"clips":{"a":{"take":"loop","track":"keys","span":[0,24000]}}}}' | philoop-score song.sqlite
echo '{"op":"inspect"}' | philoop-score song.sqlite
~~~

Use the returned token for `expected` below. The CLI reads one JSON object from stdin. `--session` and `--follow` accept one per line.

~~~json
{"op":"preview","expected":"TOKEN","region":[23000,25000],"targets":["score/mix","score/stem/keys"]}
{"op":"edit","actor":"writer","expected":"TOKEN","edits":[{"path":["clips","a","gain"],"value":0.5}]}
{"op":"export","expected":"NEW_TOKEN","out":"answer.wav"}
~~~

Score notes play through an instrument the song brings: a [native processor](docs/mixer.md#native-instruments) the host registers or a [compiled processor](docs/authoring.md). A Playlist Sampler plays its take for each note.

## Contracts

* [Authoring](docs/authoring.md) covers Rust `philoop_music::project`, source review, approval, adoption, undo and compiler-free restore. Isolated processors support C, C++, Rust, Faust, Cmajor and optional typed Python DSP compiled by Philoop’s Rust helper.
* [Arrangement](docs/arrangement.md), [notes](docs/notes.md) and [mixer](docs/mixer.md) explain exact beats, clip fades and speeds, MIDI import, instruments and routing.
* [Alignment](docs/alignment.md) covers calibration, rehearsal, recorded timing and selecting a take.
* [Workspaces](docs/workspace.md) cover concurrent editing, history and recovery.
* [Native transport](docs/native.md), [continuous playback](docs/playback.md), [session](docs/session.md), [live mix](docs/live.md), [output](docs/output.md) and [listening](docs/listening.md) cover controls, signals, stems and offline graphs.
* [Musical workflow checks](docs/port.md) link the score, playback and storage APIs to representative tests.

## Verify

~~~sh
cargo fmt --check
cargo clippy --release --locked --target-dir ../target/file-only --all-targets -- -D warnings
cargo test --release --locked --target-dir ../target/file-only
cargo run --release --locked --target-dir ../target/file-only --example music_audit -- ../dist-music
~~~

The last command audits tracked files and the locked dependency tree, stages a fresh distribution from the built executable and prints file hashes. Omit the destination for a source-only check. Run from a Git checkout. The binary distribution keeps the manual under `music/` and the DSP fixtures at the same paths as the checkout. Code links and Cargo commands refer to the source repository.

For opt-in tests, review the fixtures, use the trusted compiler paths in [authoring](docs/authoring.md), set `PHILOOP_OUTPUT` and `PHILOOP_RENDER` to the Philoop audio process and CLI, and append `-- --include-ignored` to the test command. This includes the 50,000-note trial. Set `PHILOOP_RENDER` to its CLI to compare independent execution of the typed instrument and insert.
