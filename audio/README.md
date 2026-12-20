# philoop-engine

Internal audio runtime crate for [Philoop](../README.md). Provides the live playback session, isolated `philoop-output` device/rehearsal/plugin-probe helper, pure-Rust CLAP/VST3 plugin hosting (`philoop_engine::plugin`), and offline Batch rendering (`philoop_engine::batch`).

Build and test from the repository root (see [docs/testing.md](../docs/testing.md)):

```sh
cargo test -p philoop-engine --release --locked
cargo test -p philoop-engine --release --locked --no-default-features --target-dir target/file-only
```

Reference docs live in `docs/`: [session](../docs/session.md) and [format](../docs/format.md). Device builds include the unmodified [audio_thread_priority](https://github.com/padenot/audio_thread_priority) 0.35 crate under [MPL-2.0](https://mozilla.org/MPL/2.0/).
