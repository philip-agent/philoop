# Philoop

Philoop is a Rust desktop music editor. Edit songs in FL Studio's workspace alongside a local agent, keep the parts you like, change individual notes or open an instrument to see how it makes sound.

## Build and open

**Windows** — There is no Windows download yet. Build the portable folder as shown under **From source**, then open `philoop.exe` in it. There is no installer. Helper programs for playback and agent work are in its `bin` folder, so move the whole folder if you move Philoop.

**macOS 15 or later** — In [GitHub Actions](https://github.com/philip-roy-jones/philoop/actions/workflows/rust.yml), open a successful run and download `Philoop-macOS-arm64.zip` for Apple Silicon or `Philoop-macOS-x86_64.zip` for Intel. Extract the ZIP and keep `Philoop.app` intact. These development builds use ad hoc signing. macOS may block downloaded copies because they lack Developer ID signing and Apple notarization. You can also [build the app locally](docs/testing.md#macos-application).

**From source** — Use a trusted checkout and stable Rust. Linux device builds need ALSA development headers. Run these commands from the repository root.

```sh
cargo build --workspace --release --locked
cargo test --workspace --release --locked
```

Open `target/release/philoop` (`philoop.exe` on Windows). To build a Windows portable folder with MSVC and the Windows SDK, choose a new destination and run the following in PowerShell.

```powershell
.\tools\package.ps1 -Destination .\dist\Philoop
```

The script builds and checks the folder with synthetic music. You can play and edit songs without installing a DSP compiler. The optional typed Python compiler is written in Rust. No Python interpreter is required.

Like FL Studio, Philoop starts with a new untitled song at 140 BPM, ready to play and edit. Open desktop songs edit an isolated working copy in `Philoop/Unsaved` so saved songs on disk stay untouched until you choose **FILE → Save** (**Ctrl+S**) or **Save as…** (**Ctrl+Shift+S**). Philoop has no built-in instruments or demo song: its sounds come from your own WAV and AIFF files. Philoop's home is under `LOCALAPPDATA` on Windows, `~/Library/Application Support` on macOS or `$XDG_DATA_HOME`, by default `~/.local/share`, on Linux. Like FL Studio, a song's first save starts in `Philoop/Projects` in your Documents folder and gives the song a folder of its own there, and unsaved changes from a session that ended without closing wait in a `Backup` folder for **FILE → Revert to last backup**. Set `PHILOOP_HOME` to choose a different home. It then holds `Projects` too. Playback and agent tools wait for you to start them.

## Try one change

1. Drag a WAV or AIFF, such as a kick drum, from your file manager onto the Channel rack below its rows. Philoop adds a Sampler named after the file. Click steps 1, 5, 9 and 13 on its row and press **Space** to hear Pattern 1 loop.
2. Choose **FILE → Copy song path** and start `philoop-agent` from the `bin` folder. Send `{"op":"open","path":"…"}` with that path, then `{"op":"notes","token":"T","pattern":"pattern-1","set":{"late":{"channel":"kick","tick":3600,"duration":240,"pitch":60,"velocity":100}}}` with your Sampler's channel ID from the reply, such as `kick` for kick.wav. Replace T with the token each reply returns. The pattern gets one more hit on its last sixteenth.
3. Press **Space** again to hear it. Send `reverse_edit` with the current token and the edit's token as `target` to hear the original.

Edit by hand in FL Studio's Playlist, Channel rack, Piano roll, Mixer and channel windows, or alongside an agent. The [editor guide](docs/editor.md) covers each window, Playlist songs, saving and recovery.

## Work with an agent

Open the **Agent** window on the right, pick a passage or leave **Whole song** active, type a request or [record audio notes](docs/editor.md#record-audio-notes) to hum or say what you mean, and click **Send**. The agent edits the open working copy directly (your saved `.phlp` file on disk stays untouched until you choose **Save**). **Send** runs the external tool at once, so read [what a request shares](docs/editor.md#ask-for-an-edit) first.

## Reference

| Goal | Guide |
| --- | --- |
| Edit or listen through the CLI, MCP or Rust | [Agent API and philoop-agent](docs/agent-api.md) |
| Work with notes, arrangements and workspaces | [Music library and philoop-score](music/README.md) |
| Build processors, run graphs or render audio | [Audio engine and philoop-render](audio/README.md) |
| Test a change or verify a portable build | [Build and test guide](docs/testing.md) |
| Contribute to Philoop | [Working on Philoop](AGENTS.md) |

The portable folder includes the guides. Links to source code, test fixtures and build scripts refer to the repository.

## License

You may use Philoop under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`). Keep the [music](music/LICENSE-MIT) and [audio](audio/LICENSE-MIT) notices and their Apache licenses with the distribution.

Philoop programs built with audio device support include the unmodified [audio_thread_priority](https://github.com/padenot/audio_thread_priority) 0.35 crate, which raises the audio threads to real-time priority. It is licensed under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/) and its source code is available from [crates.io](https://crates.io/crates/audio_thread_priority/0.35.1).
