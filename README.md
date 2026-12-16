# Philoop

Philoop is a Rust desktop music editor. You and an agent can work on separate takes of the same song. Keep a part you like, change individual notes or open an instrument to see how it makes sound.

## Build and open

**Windows portable folder** — Open `philoop.exe`. Keep the folder together. The desktop uses `philoop-output.exe` for playback and `philoop-agent.exe` for local agent work.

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

On first launch Philoop creates **After Hours** in `Philoop/Demos/After Hours` under `LOCALAPPDATA` or `~/.local/share`. Set `PHILOOP_HOME` to choose a different home. Playback and agent tools wait for you to start them.

## Try one change

1. Press **Space** to hear the beat. In **Playlist**, double-click the last **Pocket** block.
2. In **Material**, open the **Piano Roll**, select a snare hit and check **This hit only**. Drag the hit slightly later.
3. Compare the last repeat with the previous one. The other seven repeats still share their original timing. Press **Ctrl+Z** to hear the original and **Ctrl+Y** to restore the edit.

Explore **Controls**, **Graph** and **Source** to change the instrument behind the notes. The [editor guide](docs/editor.md) covers all five pages, saving, recovery and the classic timeline.

## Work with an agent

Start [paired takes](docs/editor.md#work-on-two-takes) to try ideas separately. Use **Follow Agent** to see the other take, listen to confirmed edits and choose what to bring back to the song. Review the [request and audio sharing settings](docs/editor.md#ask-for-an-edit) before running an external tool.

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
