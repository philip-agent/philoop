# Philoop

Philoop is a Rust desktop music editor. You and an agent can work on separate takes of the same song. Keep a part you like, change individual notes or open an instrument to see how it makes sound.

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

On first launch Philoop creates **After Hours** in `Philoop/Demos/After Hours` under `LOCALAPPDATA` on Windows, `~/Library/Application Support` on macOS or `~/.local/share` on Linux. Set `PHILOOP_HOME` to choose a different home. Playback and agent tools wait for you to start them.

## Try one change

1. Press **Space** to hear the beat. In **Playlist**, click the last **Pocket** clip on the Pocket kit track.
2. In the editor docked below the tracks, open the **Piano Roll**, select a snare hit and check **This hit only**. Drag the hit slightly later.
3. Compare the last repeat with the previous one. The other seven copies still share their original timing. Press **Ctrl+Z** to hear the original and **Ctrl+Y** to restore the edit. On Mac, use **Command+Z** and **Shift+Command+Z**.

Explore **Controls** and **Graph** to change the instrument behind the notes. Drag a MIDI clip onto another track to hear that track's instrument play it. The [editor guide](docs/editor.md) covers all three pages, arranging on tracks, saving, recovery and the classic timeline.

## Work with an agent

Start [paired takes](docs/editor.md#work-on-two-takes) to try ideas separately. Use **Follow Agent** to see the other take, listen to confirmed edits and choose what to bring back to the song. Type a request or [record audio notes](docs/editor.md#record-audio-notes) to hum or say what you mean. **Send** runs the external tool at once, so read [what a request shares](docs/editor.md#ask-for-an-edit) first.

## Reference

| Goal | Guide |
| --- | --- |
| Edit or listen through the CLI, MCP or Rust | [Agent API and philoop-agent](docs/agent-api.md) |
| Work with notes, arrangements and revisions | [Music library and philoop-score](music/README.md) |
| Build processors, run graphs or render audio | [Audio engine and philoop-render](audio/README.md) |
| Test a change or verify a portable build | [Build and test guide](docs/testing.md) |
| Contribute to Philoop | [Working on Philoop](AGENTS.md) |

The portable folder includes the guides. Links to source code, test fixtures and build scripts refer to the repository.

## License

You may use Philoop under either the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`). Keep the [music](music/LICENSE-MIT) and [audio](audio/LICENSE-MIT) notices and their Apache licenses with the distribution.

Philoop programs built with audio device support include the unmodified [audio_thread_priority](https://github.com/padenot/audio_thread_priority) 0.35 crate, which raises the audio threads to real-time priority. It is licensed under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/) and its source code is available from [crates.io](https://crates.io/crates/audio_thread_priority/0.35.1).
