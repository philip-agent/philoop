# philoop-agent

Headless authoring service, CLI, and MCP server for [Philoop](../README.md). Builds and runs with zero GUI libraries and zero audio-device dependencies (no Wayland, X11, ALSA, `eframe`, or `cpal`).

Build and test from the repository root (see [docs/testing.md](../docs/testing.md)):

```sh
cargo build -p philoop-agent --release --locked
cargo test -p philoop-agent --release --locked
```

Run `target/release/philoop-agent` for JSON lines on stdin/stdout, or `target/release/philoop-agent --mcp` for MCP over stdio. See [docs/agent-api.md](../docs/agent-api.md) for the full command set and [docs/arrangement.md](../docs/arrangement.md) for the score and Playlist contract.
