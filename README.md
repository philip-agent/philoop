# Philoop

Philoop is a Rust desktop music editor. Edit songs in FL Studio's workspace alongside a local agent, keep the parts you like, change individual notes or open an instrument to see how it makes sound.

## Build and open

There are no releases yet, so build Philoop from source. Use a trusted checkout and stable Rust. Linux desktop/device builds need ALSA, Wayland and xkbcommon development headers (`philoop-agent` alone does not). Run these commands from the repository root.

```sh
cargo build --workspace --release --locked
cargo test --workspace --release --locked
```

Open `target/release/philoop` (`philoop.exe` on Windows). The helper programs for playback and agent work are beside it. No DSP compiler or Python interpreter is required.

**Headless / Linux servers** — For agent training, scripts or servers without a display or sound card, build or install the standalone `philoop-agent` package in `agent/` from source with zero GUI or ALSA packages:

```sh
cargo build -p philoop-agent --release --locked
# or install directly from Git:
cargo install --git https://github.com/philip-roy-jones/philoop --locked philoop-agent
```

Run `philoop-agent` for JSON lines on stdin/stdout or `philoop-agent --mcp` for trusted local MCP over stdio. Send `{"op":"describe"}` as one line or as arguments to the `philoop` tool. For one command, send `{"op":"describe","operation":"listen"}`. Neither request needs an open song.

Like FL Studio, Philoop starts with a new untitled song at 140 BPM, ready to play and edit. Open desktop songs edit an isolated working copy in `Philoop/Unsaved` so saved songs on disk stay untouched until you choose **FILE → Save** (**Ctrl+S**) or **Save as…** (**Ctrl+Shift+S**). Philoop has no built-in instruments or demo song: its sounds come from your own WAV and AIFF files. Philoop's home is under `LOCALAPPDATA` on Windows, `~/Library/Application Support` on macOS or `$XDG_DATA_HOME`, by default `~/.local/share`, on Linux. Like FL Studio, a song's first save starts in `Philoop/Projects` in your Documents folder and gives the song a folder of its own there, and unsaved changes from a session that ended without closing wait in a `Backup` folder for **FILE → Revert to last backup**. Set `PHILOOP_HOME` to choose a different home. It then holds `Projects` too. Like a DAW, the desktop opens your sound device and loads the song's instruments and effects as the song opens, so Play starts at once. Nothing plays and no agent tool runs until you start it.

## Work with an agent

Under **Agents** in the browser, click **New session** to choose a harness. Pick a passage or leave **Whole song** active, then type a request or record audio notes.

**Send** starts the external tool immediately. It can share your request, earlier messages, song audio and attached notes with its provider. Selecting a passage leaves access to the song folder unchanged. The agent edits the working copy. Your saved `.phlp` file stays untouched until you choose **Save**.

## Reference

| Goal | Guide |
| --- | --- |
| Edit or listen through the CLI, MCP or Rust | Send `{"op":"describe"}` to `philoop-agent` or `philoop_agent::Desk::request` |
| Inspect the audio graph | [Project JSON schema](audio/schema/project.schema.json) |
| Compare straight and swung rhythms in 7/8 | [Studio example](audio/examples/studio.rs) · `cargo run -p philoop-engine --example studio --release --locked -- trial NEW_DIRECTORY` |
| Build plugins and controls | [PACT](pact/SPEC.md) and [OAC](oac/SPEC.md) specifications |
| Contribute to Philoop | [Working on Philoop](AGENTS.md) and [build and test commands](.github/workflows/rust.yml) |

## License

You may use Philoop under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).

Philoop programs built with audio device support include the unmodified [audio_thread_priority](https://github.com/padenot/audio_thread_priority) 0.35 crate, which raises the audio threads to real-time priority. It is licensed under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/) and its source code is available from [crates.io](https://crates.io/crates/audio_thread_priority/0.35.1).
