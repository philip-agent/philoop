# Philoop

Philoop is a Rust desktop music editor. Edit songs in FL Studio's workspace alongside a local agent, keep the parts you like, change individual notes or open an instrument to see how it makes sound.

## Build and open

There are no desktop releases yet, so build Philoop from source. Use a trusted checkout and stable Rust. Linux desktop/device builds need ALSA, Wayland and xkbcommon development headers (`philoop-agent` alone does not). Run these commands from the repository root.

```sh
cargo build --workspace --release --locked
cargo test --workspace --release --locked
```

Open `target/release/philoop` (`philoop.exe` on Windows). The helper programs for playback and agent work are beside it. You can play and edit songs without installing a DSP compiler. The optional typed Python compiler is written in Rust. No Python interpreter is required.

**Headless / Linux servers** — For agent training, scripts or servers without a display or sound card, use the standalone `philoop-agent` package in `agent/`. Download `Philoop-headless-linux-x86_64.tar.gz` from [GitHub Actions](https://github.com/philip-roy-jones/philoop/actions/workflows/rust.yml), or build and install it directly from source with zero GUI or ALSA packages:

```sh
cargo build -p philoop-agent --release --locked
# or install directly from Git:
cargo install --git https://github.com/philip-roy-jones/philoop --locked philoop-agent
```

Run `philoop-agent` for JSON lines on stdin/stdout or `philoop-agent --mcp` for MCP over stdio. See [Headless setup](docs/agent-api.md#headless-setup).

Like FL Studio, Philoop starts with a new untitled song at 140 BPM, ready to play and edit. It no longer opens **After Hours** at launch. Open desktop songs edit an isolated working copy in `Philoop/Unsaved` so saved songs on disk stay untouched until you choose **FILE → Save** (**Ctrl+S**) or **Save as…** (**Ctrl+Shift+S**), and **FILE → Open demo song** creates or reopens After Hours in `Philoop/Demos/After Hours`. Philoop's home is under `LOCALAPPDATA` on Windows, `~/Library/Application Support` on macOS or `$XDG_DATA_HOME`, by default `~/.local/share`, on Linux. Like FL Studio, a song's first save starts in `Philoop/Projects` in your Documents folder and gives the song a folder of its own there, and unsaved changes from a session that ended without closing wait in a `Backup` folder for **FILE → Revert to last backup**. Set `PHILOOP_HOME` to choose a different home. It then holds `Projects` too. Playback and agent tools wait for you to start them.

## Try one change

1. Choose **FILE → Open demo song**. Philoop opens After Hours in FL Studio's workspace, in SONG mode. Press **Space** to hear the beat.
2. Choose **FILE → Copy song path** and start `philoop-agent` from `target/release`. Send `{"op":"open","path":"…"}` with that path, then `{"op":"make_unique","token":"T","placement":"pocket.8"}` and `{"op":"notes","token":"T","pattern":"pocket-2","set":{"snare-4":{"channel":"snare","tick":1080,"duration":240,"pitch":60,"velocity":105}}}`. Replace T with the token each reply returns. Make unique gives the last Pocket clip its own copy, and its snare comes a little later.
3. Press **Space** again. Only the last bar changed. Send `reverse_edit` with the current token and each edit's token as `target` to hear the original.

Edit by hand in FL Studio's Playlist, Channel rack, Piano roll, Mixer and channel windows, or alongside an agent. The [editor guide](docs/editor.md) covers each window, Playlist songs, saving and recovery.

## Work with an agent

Open the **Agent** window on the right, pick a passage or leave **Whole song** active, type a request or [record audio notes](docs/editor.md#record-audio-notes) to hum or say what you mean, and click **Send**. The agent edits the open working copy directly (your saved `.phlp` file on disk stays untouched until you choose **Save**). **Send** runs the external tool at once, so read [what a request shares](docs/editor.md#ask-for-an-edit) first.

## Reference

| Goal | Guide |
| --- | --- |
| Edit or listen through the CLI, MCP or Rust | [Agent API and philoop-agent](docs/agent-api.md) |
| Write custom instruments or effects (including typed Python DSP) | [Editable processors](docs/processors.md) |
| Inspect the score, Playlist and song-length model | [Arrangement contract](docs/arrangement.md) |
| Build and test a change | [Build and test guide](docs/testing.md) |
| Contribute to Philoop | [Working on Philoop](AGENTS.md) |

## License

You may use Philoop under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).

Philoop programs built with audio device support include the unmodified [audio_thread_priority](https://github.com/padenot/audio_thread_priority) 0.35 crate, which raises the audio threads to real-time priority. It is licensed under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/) and its source code is available from [crates.io](https://crates.io/crates/audio_thread_priority/0.35.1).
