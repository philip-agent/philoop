# philoop-music

Internal score, Playlist, mixer, and `.phlp` workspace library for [Philoop](../README.md). Exposes `philoop_music::project`, `Session`, and `Playback` for the desktop app and `philoop-agent`.

Build and test from the repository root (see [docs/testing.md](../docs/testing.md)):

```sh
cargo test -p philoop-music --release --locked --target-dir target/file-only
cargo run -p philoop-music --release --locked --target-dir target/file-only --example production -- trial
```

See [docs/arrangement.md](../docs/arrangement.md) for the score, Playlist, and song-length contract, and [docs/agent-api.md](../docs/agent-api.md) for the authoring operations.
