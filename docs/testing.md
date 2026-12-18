# Building and testing Philoop

## Integration build

Follow [Build and open](../README.md#build-and-open) at the Philoop root. The four Rust packages share the root `Cargo.lock`. Run commands in this guide from the checkout root unless a step specifies a scratch directory. Run `cargo tree --workspace --locked --depth 1` to inspect the graph. The desktop and `philoop-agent` share the authoring service in `app/`. The [music library](../music/README.md) derives the arrangement and performance, including Starter v1. The [audio runtime](../audio/README.md) executes the graph. The Rust compiler in `audio/python-compiler` accepts optional typed DSP. It is a separate executable and embeds the root lock for build provenance. New builds can have different identities. Keep approved archives and source together.

Each package keeps its code in `src/` and its integration tests in `tests/` where applicable. The root `tests/` holds shared fixtures and packaging checks. Build and release utilities live in `tools/`. To launch the desktop from the workspace root after building all helpers, run `cargo run --release --locked -p philoop`.

The command line tools ship together. Use `philoop-score` for lower-level score, capture and timing operations, `philoop-render` for raw graphs, analysis and Batch, `philoop-output` for isolated audio delivery and `philoop-python` for optional typed DSP.

Keep the release binaries, manuals and both component licenses together.

For focused checks, run these commands from the Philoop root. Keep both file-only builds in a separate target directory to preserve the workspace CLI and desktop playback helper. A package-only build of `philoop` leaves the existing helper in place. To restore a replaced helper, rebuild the full workspace with the same target settings as the desktop.

```sh
cargo build --workspace --release --locked
cargo test -p philoop-music --release --locked --target-dir target/file-only
cargo test -p philoop-engine --release --locked --no-default-features --target-dir target/file-only
```

With default Cargo settings, `target/release/philoop-render describe --section transport` should still report playback. The CLI in `target/file-only/release` should list only rehearsal. On Windows, run `.\tests\package-paths.ps1 -Scratch .\dist\package-regression` after these checks with a new scratch directory. It tests a configured host build, stale release files and mismatched helpers.

The [root workflow](../.github/workflows/rust.yml) runs independent engine checks, a synthetic production example, release inventory audits and typed DSP on Windows, Linux and both Mac architectures. It points the independent Stage, Batch and rehearsal tests at the workspace CLI and audio helper. It builds the container on Linux, stages the portable folder on Windows and uploads each Mac ZIP after the corresponding native job passes its tests. Component manuals use paths relative to their component directory.

## macOS application

Use a native Mac shell, stable Rust, Xcode Command Line Tools and `jq`. From a trusted checkout, choose a new destination directory.

```sh
bash tools/package-macos.sh dist/mac
```

The script builds `Philoop.app` and a ZIP for the host architecture with a macOS 15 deployment target. The desktop program `philoop` is alone in `Philoop.app/Contents/MacOS` and the other five programs are in `Contents/Helpers`. For a local MCP client, select the absolute path to `philoop-agent` in `Contents/Helpers` and pass `--mcp`. Guides, licenses and editable templates are in `Contents/Resources`. Keep your working copies of songs and processors outside the signed app.

The script checks native architectures and ad hoc signatures, unpacks the ZIP into another directory and rehearses the desktop with synthetic stereo audio. The package tests compare playback and export, exercise CLI and MCP edits and build the reviewed typed instruments with an empty search path. The workflow also tests recovery and file-only operation. These checks run without opening an audio device. Before a public release, verify Finder launch, playback, latency and recording permissions on hardware. The optional Windows x64 VST3 adapter is unavailable on macOS.

## Workflow checks

Run the full locked suite from the workspace root. The tests below cover the desktop, authoring service and shared engine.

| Workflow | Implementation | Repeatable evidence |
| --- | --- | --- |
| Package launcher, desktop pipe and shutdown | Native desktop, bridge and session threads | `rehearsal::shutdown`, `editing`, `processors::feedback`, `standalone_agent_and_mcp` |
| New song, Night Bloom and voices | `template` and the shared `starter` | The music library covers A4 levels, release lengths and alternating echoes. Philoop checks frozen stereo samples, the full Windows x64 1,706,667-frame hash, pin tampering and deletion, default registry rendering, instrument and insert routing, starter panel and independent faders. |
| Song length, tail and playing past the end | `music::length`, `arrange`, live `Score` refit, the engine song route, Playlist and timeline grid | `music/tests/length.rs` covers each kind of content, tempo, the meter, cold and live edits while playing, peer edits, Undo, Repeat at the end, the measured export tail, cut and wrapped exports, a drone stopped after 30 seconds, render comparison, and a selection that keeps its tail or wraps exactly like live Repeat. `rehearsal::pages::export_keeps_cuts_or_wraps_the_echo_after_the_end` checks the Export dialog for the song and a selection, and `project_settings_regroup_bars_until_undo` the End on a bar line of each meter. `session::horizon::a_song_repeats_at_its_end_and_otherwise_plays_into_silence` checks the engine and `workspace::playback::a_wav_past_the_riff_limit_becomes_rf64` the RF64 writer. `rehearsal::pages::a_new_song_grows_while_it_plays_and_the_timeline_runs_on`, `rehearsal::a_pencil_note_after_the_end_extends_a_growing_timeline` and `playlist_agent::a_new_song_follows_its_placements_hits_and_recordings` check the desktop, CLI and MCP |
| Repeat and loop tails, as in FL Studio | Engine `Jump::Loop` carry and `Effect::relocate`, scheduled note-off, `play_out` | `session::horizon::a_loop_lets_echoes_and_releases_ring_into_the_next_pass` and `a_route_rings_out_with_nothing_new_after_its_end` pin the engine. `audio/tests/context.rs` checks a loop against the song played on and a streamed echo fed continuously. `project::contextual_patch_repeats_and_direct_jumps` and `production::selection_tail_stems_and_faders` cover score playback. The explicit `project::a_loop_ends_held_notes_and_lets_releases_ring` builds the C reed with clang and wasm-ld and checks releases, note-offs, restrikes and a selection tail against straight renders. Desktop loops compare with `Desktop::looped` or with an exact echo model in `rehearsal::pages::inserts`, and `standalone_agent_and_mcp` compares the desktop loop with the agent monitor |
| Playlist ruler, clips and Stop, as in FL Studio | Playlist ruler and clip gestures, `Studio::release_range` and `stop_transport` | `rehearsal::pages::the_playlist_ruler_clips_and_stop_work_like_fl_studio` drags, Ctrl+drags, clicks and double-clicks the ruler while stopped and while playing, clicks inside, after and before a selection, checks where Stop returns with and without one, right-clicks a clip and zooms with Ctrl+wheel. `changing_the_playing_loop_follows_the_new_range_through_wrap` Ctrl+drags a new range while it plays |
| Song view, time and waveform | `display`, `model`, musical beat and span APIs | `display` reverse, fractional, extreme-speed and transient checks, varispeed transport, ordered regions and exact section deletion |
| Note, mixer, clip and section edits | Session gestures, Desk, score transactions | Desktop pencil, erase, drag, undo, peer conflict, queued changes, writer lock, interrupted close and receipt recovery |
| Track rows, MIDI clips tied to their tracks and the docked editors | `pages::playlist`, `pages::dock`, `Playlist::voices`, `Playlist::move_edits`, `Playlist::move_to`, `Playlist::clone_to`, `move_placement`, `move_pattern` and `clone_to_track` | `rehearsal::pages` places clips on their tracks, keeps overlapping clips in one row, keeps a dragged Glass copy on its track, moves Glass with all eight copies to Sub Bass from its right-click menu and hears the Piano Roll play through the bass, clones the last Glass copy onto Velvet Pad and hears only the last bar change, offers no audio track in the menus, starts a clip with a click on an empty track and with **+ New** at the selected track's first free bar, puts a full track's new clip after the End so the song grows, deletes Glass with all eight copies from the MIDI clip list while it loops, switching to the song, and brings it back with Undo, draws in them, paints a linked copy on the clip's own track, deletes it from the menu and drops audio on a track or below. The music library covers moves with every copy, clones with their own notes, deletes that keep a copy's own notes, clips with no copies, silent notes without pads, layered instruments, rendered tracks and earlier Playlists. `a_midi_clip_plays_the_instrument_of_its_track`, `delete_a_midi_clip_with_every_copy`, which deletes Glass, hears it gone as if each copy were removed by hand and reverses it, `audio_lands_on_the_track_it_was_given` and the CLI and MCP clone, move and delete cover the agent. |
| The FL Studio-style Piano Roll and pattern mode | `pages::roll`, `Playlist::insert_edits`, `Session::audition_note` and `Session::prepare_pattern` | `rehearsal::pages::roll` draws a note that copies the last note touched, moves a note a step and a semitone, resizes both ends, removes four notes with one right-drag, selects two with a Ctrl+drag box, then transposes, moves, deletes and restores them with the keys, copies a note with Shift+drag, sets velocities in the lane, selects a pitch with Ctrl+click on its key, counts every copy from the clip's first bar, shows the playhead wherever a copy plays and keeps the notes in view as the editor resizes until you scroll. Each gesture is one Undo. `a_note_or_key_you_press_plays_and_lights_up` plays a pressed note, the pitch it is dragged to and a pressed key, each sample for sample, lights the key while held, keeps Ctrl+click silent and never interrupts playback. `hold_and_drag_along_the_keyboard_for_a_glissando` plays each key a drag reaches, keeps a long hold lit and plays a white key from its wide end beside a black key. `space_loops_the_open_clip_on_its_own` loops the open clip alone with Space, sample for sample, keeps the song's playhead still, counts the clip's own time, drops a note removed mid-loop from the next pass and plays the song once you let go of the clip. `playback_follows_the_clip_you_open_or_let_go` switches mid-song to a clip's loop from its start, then to another clip's, then back to the song from its beginning, without a Stop. `an_open_clip_loops_until_the_ruler_returns_to_the_song` loops the open clip even with a song range selected, then lets go of it and plays the song from a range Ctrl+dragged on the ruler, from **Select range** and from a ruler click made while stopped. `a_looping_clip_starts_over_at_its_new_length` stops **Steps** where the clip would lose a note, lengthens Glass past the End so the song grows, and restarts the loop at each new length. `a_note_pushed_past_the_clip_end_stays_on_the_grid` keeps a dragged note and a newly drawn note on the last grid line inside the clip. `copies_of_several_notes_arrive_as_one_edit` covers shared and local copies in the music library, and `a_clicked_note_sounds_as_its_track_plays_it` matches a synth note and a drum pad against a fresh render. `a_midi_clip_loops_on_its_own_in_pattern_mode` matches each pass against a render of the clip alone and follows a peer's edit, and `an_agent_monitor_loops_one_clip_on_its_own` gives an agent the same loop. |
| Import, fork, checkout, archive and export | `Desk::request` and project storage | `app/tests/workflows.rs`, float64 desktop import, sibling ACLs, failed copy cleanup, missing and invalid media, stale paths, checked-out and bundled audio in `app/tests/native.rs` |
| Region preview, sidecar and explicit program | `Desk::preview`, handoff, `harness::ask`, `verify_request` | Literal requests and tamper checks, free-frame tail comparison, separate synthetic executable |
| Discovery, install, review, launch and revoke | `harness`, desktop picker and Agent | `app/tests/providers.rs` runs a separate native driver with synthetic executables, edited installer, fake installation and both provider plans. Follow-ups carry the earlier messages. The fakes write Codex and Gemini event streams, and the driver sees the first message and the listening step before the run ends. `harness::transcript` covers both event formats and plain output. `agent::thread` covers sending, refused runs and new conversations. A desktop rehearsal clicks **Send**. A failed check keeps the draft. A checked message posts and runs at once, and a refused run returns it. Library tests cover cancellation, exit and partial staging. |
| Listening, request ranges and original cache | `listen::Listener`, `philoop-agent --listen` | Pipe-level MCP startup and revocation, repeated windows, moved and missing events, changed tempo, limits and revision races |
| Audio notes | `note`, `agent::recorder`, the `audio_note` tool and `handoff` | A paced file rehearsal through the real audio helper records two notes, continues one, plays on Manual output and saves both beside a request. Files attach by picker, by a drop on the pane or with no known drop position, while a Playlist drop stays on the Playlist. Synthetic harnesses fetch every sent note, only the first or none, and the summary says which. Tampered, revoked, forged and out-of-range notes fail. The helper stops a take when its host closes the pipe. |
| Authoring examples and processor replay | Desk proposals, source panel, archives and audio execution | Explicit tests in `rehearsal::processors` and `app/tests/native.rs`, including failed diagnostics, seven processors across six languages, repeats, seek, cancellation and reversible edits |
| Test fixture scripts | `rehearsal::fixtures`, independent score writes and a test-only SQLite writer lock | Deterministic Rust WAVs, reference renders, numeric note loads and concurrent sessions |

Keep every new rehearsal in an empty directory. Measure transport timing with the actual playback mode and record the revision and selected interval.

## Run the checks

From the checkout root on Windows, use PowerShell and choose a new package destination. If you already built the folder, skip `tools/package.ps1` and point the final audit at that folder.

```powershell
cargo fmt --all --check
cargo build --workspace --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
.\tools\audit.ps1
.\tools\package.ps1 -Destination .\dist\Philoop
.\tools\audit.ps1 -Package .\dist\Philoop
```

The Windows workflow removes interpreter directories from PATH. The ACL comparison uses Windows PowerShell on a synthetic folder. On Unix, `cargo test --locked --release --test workflows workspaces_and_required_assets_inherit_sibling_access` compares new databases, origins, inputs and journals with normal siblings under umasks 0002 and 0077. Its second writer uses the same OS account. To confirm cross-account access use a trusted shared test directory and a separate account with group access.

`tools/package.ps1` builds all six release binaries together with `--locked` and an explicit Windows host target from `rustc -vV`. The folder holds `philoop.exe` and puts the other five programs in `bin`. Each program links the Visual C++ runtime statically and uses the Universal C Runtime that ships with Windows 10 and later, so the folder starts without the Visual C++ Redistributable. Unset `RUSTFLAGS` before packaging. The audit rejects any packaged program that imports `vcruntime140.dll`. Cross-packaging is unsupported. Both scripts use Cargo's target directory and its `<host-triple>/release` subdirectory, even when the build target is unset. Paths may contain spaces. Run the separate audit with the same checkout, toolchain and target directory before rebuilding. It compares every byte to the source or host build and only then runs the staged transport and helper checks. The helper must recognize `philoop-output-v1` and reject the missing mapping before any device access.

The portable check copies the desktop and agent to a new directory in the shipped layout, sets PATH and home folders there, and plays a synthetic song without a DSP compiler. It also checks that the desktop finds every helper in `bin` and never uses a copy left beside `philoop.exe`. The typed test adds `philoop-python.exe` beside the agent for the build, removes the copy before replay and checks the editable result. Python is supported only as optional typed DSP source. No interpreter, provider, physical device or installed application is needed.

To repeat the compiler-free desktop, agent and listening check against that folder, run this in a fresh PowerShell session with the same Cargo setup.

```powershell
$env:PHILOOP_PACKAGE = (Resolve-Path .\dist\Philoop).Path
cargo test --release --locked --test native standalone_agent_and_mcp -- --nocapture
```

See [device-free checks](agent-api.md#device-free-checks) for the optional processor tests.

The audit checks tracked inputs, the locked workspace graph including build dependencies and the separate runtime tree, active host build scripts, and exact portable contents and hashes. It is a regression guard, not a proof about arbitrary third-party code. The desktop embeds the seven editable sounds in [app/src/templates](../app/src/templates), including the typed DSP for Flare and Veil. The portable folder ships those files at the same paths. The audio and music tests share [processor fixtures](../tests/fixtures/processors) in the checkout. The optional philoop-python executable is Rust, with RustPython parser crates and waspy for compilation. The binding feature in malachite-nz 0.4.22 is disabled and the audit rejects its activation. The main application has neither parser nor interpreter dependencies. Remaining language references describe the compiler contract, editable drafts, negative compiler fixtures, checks or documentation.

### Offscreen movement rehearsal

Create an empty scratch directory and set `PHILOOP_TRACE_DIR` to its absolute path. Run `cargo test --release --locked --bin philoop -- late_ride_under_writer_lock scope_drag scope_velocity scope_shared --test-threads=1 --nocapture`. The fixtures use synthetic music, Manual output and egui triangles. They write 1536 by 960 RGB frames named `ride000.rgb`, `move000.rgb`, `velocity000.rgb` and `shared000.rgb` in order. The log reports the first changed sample and affected frames. Captions and a pointer overlay mark gesture steps. Playback of these images illustrates order only. Leave the variable unset for timing measurements.

With FFmpeg available, run this in the scratch directory for each prefix.

```sh
ffmpeg -framerate 2 -f image2 -video_size 1536x960 -pixel_format rgb24 -vcodec rawvideo -i ride%03d.rgb -vf fps=24 -pix_fmt yuv420p ride.mp4
```
