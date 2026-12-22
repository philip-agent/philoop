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

Run `philoop-agent` for JSON lines on stdin/stdout or `philoop-agent --mcp` for MCP over stdio. See [Headless setup](docs/agent-api.md#headless-setup).

Like FL Studio, Philoop starts with a new untitled song at 140 BPM, ready to play and edit. Open desktop songs edit an isolated working copy in `Philoop/Unsaved` so saved songs on disk stay untouched until you choose **FILE → Save** (**Ctrl+S**) or **Save as…** (**Ctrl+Shift+S**). Philoop has no built-in instruments or demo song: its sounds come from your own WAV and AIFF files. Philoop's home is under `LOCALAPPDATA` on Windows, `~/Library/Application Support` on macOS or `$XDG_DATA_HOME`, by default `~/.local/share`, on Linux. Like FL Studio, a song's first save starts in `Philoop/Projects` in your Documents folder and gives the song a folder of its own there, and unsaved changes from a session that ended without closing wait in a `Backup` folder for **FILE → Revert to last backup**. Set `PHILOOP_HOME` to choose a different home. It then holds `Projects` too. Like a DAW, the desktop opens your sound device and loads the song's instruments and effects as the song opens, so Play starts at once. Nothing plays and no agent tool runs until you start it.

## Try one change

1. A new song has one instrument track, Sampler, holding an empty Sampler. Drag a WAV or AIFF, such as a kick drum, from your file manager onto that track's header in the Playlist. Philoop loads it into the track's Sampler. Double-click the track's lane in bar 1 to make a one-bar clip and open it in the Piano roll. Click a note at C5 on each beat. In the Playlist above, select the clip with **Ctrl+click** and press **Ctrl+L** to set the song range. **Repeat** is on by default. Press **Space** to loop that bar and **Space** again to stop.
2. Choose **FILE → Copy song path** and start `philoop-agent` from `target/release`. Send `{"op":"open","path":"…"}` with that path, then `{"op":"notes","token":"T","clip":"sampler.1","set":{"late":{"tick":3600,"duration":240,"pitch":60,"velocity":100}}}` with your clip's ID from the reply, such as `sampler.1` for the first clip on the Sampler track. Replace T with the token each reply returns. The clip gets one more hit on its last sixteenth.
3. Press **Space** again to hear it. Send `reverse_edit` with the current token and the edit's token as `target` to hear the original.

Edit by hand or alongside an agent. The Playlist stays above the Mixer and Piano roll tabs. Click an instrument name to open its controls in a floating window. Every Playlist track is an instrument, audio or bus track with its own Mixer strip. The [editor guide](docs/editor.md) covers the workspace, Playlist songs, saving and recovery.

## Work with an agent

The browser on the left lists Philoop's instruments and effects, your sample folders and your agent sessions under **Agents**. Click **New session** to choose a harness, pick a passage or leave **Whole song** active, type a request or [record audio notes](docs/editor.md#record-audio-notes) to hum or say what you mean, and click **Send**. The agent edits the open working copy directly (your saved `.phlp` file on disk stays untouched until you choose **Save**). **Send** runs the external tool at once, so read [what a request shares](docs/editor.md#ask-for-an-edit) first.

## Reference

| Goal | Guide |
| --- | --- |
| Edit or listen through the CLI, MCP or Rust | [Agent API and philoop-agent](docs/agent-api.md) |
| Inspect the score, Playlist and song-length model | [Arrangement contract](docs/arrangement.md) |
| Build and test a change | [Build and test guide](docs/testing.md) |
| Contribute to Philoop | [Working on Philoop](AGENTS.md) |

## License

You may use Philoop under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).

Philoop programs built with audio device support include the unmodified [audio_thread_priority](https://github.com/padenot/audio_thread_priority) 0.35 crate, which raises the audio threads to real-time priority. It is licensed under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/) and its source code is available from [crates.io](https://crates.io/crates/audio_thread_priority/0.35.1).
