# Building and testing Philoop

## Integration build

Follow [Build and open](../README.md#build-and-open) at the Philoop root. The four Rust packages share the root `Cargo.lock`. Run commands in this guide from the checkout root unless a step specifies a scratch directory. Run `cargo tree --workspace --locked --depth 1` to inspect the graph. The headless authoring service and `philoop-agent` live in [agent/](../agent/README.md) with zero GUI or audio-device dependencies, and the desktop in `app/` re-exports and builds on it. The [music library](../music/README.md) derives the arrangement and performance. The [audio runtime](../audio/README.md) executes the graph.

Each package keeps its code in `src/` and its integration tests in `tests/` where applicable. The root `tests/` holds shared fixtures and the check of the agent tools. Audits, benchmarks, build utilities and the agent tools live in `tools/`. To launch the desktop from the workspace root after building all helpers, run `cargo run --release --locked -p philoop`.

The workspace builds the command line tools together. Use `philoop-agent` for headless song editing, listening and MCP, and `philoop-output` for isolated audio delivery and out-of-process plugin probing.

For focused checks, run these commands from the Philoop root. Keep both file-only builds in a separate target directory to preserve the workspace CLI and desktop playback helper. A package-only build of `philoop` leaves the existing helper in place. To restore a replaced helper, rebuild the full workspace with the same target settings as the desktop.

```sh
cargo test -p philoop-agent --release --locked
cargo build --workspace --release --locked
cargo test -p philoop-music --release --locked --target-dir target/file-only
cargo test -p philoop-engine --release --locked --no-default-features --target-dir target/file-only
```

With default Cargo settings, `target/release/philoop-output philoop-output-v1` should reject with `missing device mapping`, while `target/file-only/release/philoop-output devices` should report `built without audio device support`.

The [root workflow](../.github/workflows/rust.yml) runs independent engine checks, a synthetic production example and source audits on Windows, Linux and both Mac architectures. A separate `headless-linux` job builds, tests and smoke-checks `philoop-agent` on bare `ubuntu-latest` with zero `apt-get` packages. The native workflow points the rehearsal tests at the workspace audio helper.

## Workflow checks

Run the full locked suite from the workspace root. The tests below cover the desktop, authoring service and shared engine.

| Workflow | Implementation | Repeatable evidence |
| --- | --- | --- |
| Launch, desktop pipe and shutdown | Native desktop, bridge and session threads | `rehearsal::shutdown`, `rehearsal::editing` and `native::standalone_agent_and_mcp` |
| Docked workspace, menus and floating plugins | `fl`, `windows`, `controls`, `modal` and `fl::toolbar` | `rehearsal::fl::dock_` checks launch with Sampler selected, Playlist above Mixer, F7/F9, tab clicks, divider drag, the browser rail and Alt+F8, layout persistence and fallback. `rehearsal::playlist::double_click_on_a_clip_or_an_empty_lane_opens_one_clip` opens the Piano roll from a collapsed pane. `rehearsal::fl` covers the menus, indexed PACT instruments, F2, project drops and unsupported files. `detached_windows_take_keys_and_drops_as_the_main_window_does` sends Space, Undo, F7, F12 and a WAV to a detached Instrument. See also `windows::tests`, `controls::tests` and `modal::tests`. |
| Browser, instruments, samples and effects | `fl::browser`, Playlist, Mixer and Instrument drop targets | `rehearsal::browser::instruments_and_effects_load_by_double_click_or_a_drag_onto_a_window` checks double-clicks, new tracks below the Playlist and in empty Mixer space, targeted FX replacement and Undo. `pact_and_sampler_drops_replace_only_the_instrument_and_respect_track_kind` checks replacement and refusal on audio tracks and buses. `a_folder_added_to_places_lists_its_audio_to_preview_and_load` covers preview, sample menu choices, drops and loading at the song position. `the_current_project_lists_tracks_and_changes` and `ctrl_f_searches_sessions_instruments_the_project_and_places` cover project navigation and search. The same module checks saved folders, widths and collapse. |
| Agent sessions and selection | `agent::picker`, `agent::thread`, `agent::context` and `fl::browser` | `rehearsal::browser::agent_sessions_live_under_agents_with_their_own_drafts` covers creating and cancelling sessions, separate providers and drafts, deletion and changing songs. `files_dropped_on_the_browser_join_the_session_or_places` checks file targets. `a_run_reports_to_the_session_that_sent_it` checks a reply while another session shows. `a_picked_track_scopes_a_request_by_id` and `picked_notes_and_clips_carry_their_selection_and_frames` check track, note, clip and range requests. |
| New, untitled and explicit Save | `template`, `untitled` and the desktop's `unsaved` | `rehearsal::untitled::a_launch_opens_a_new_untitled_song_at_140_bpm` checks the isolated working copy, one empty Sampler track, Master and no clips. `rehearsal::untitled` exercises New, Open and close prompts, first Save, Save as, cancellation, Undo back to saved state, crash recovery and Revert to last backup. `untitled::tests` in the agent checks cleanup, backup naming, numbering, retention and atomic saves. `playlist_agent::cli_and_mcp_refuse_a_demo_song` checks refusal without leaving a file. `native::standalone_agent_and_mcp` compares all 768,000 frames of the synthetic song against a fresh render and checks a fixed hash on Windows x64. |
| Tempo, as in FL Studio | The toolbar's `tempo` on `controls::Number`, the shared `tempo` operation and `Clock::follow` | `rehearsal::pages::the_tempo_drags_scrolls_and_types_like_fl_studio` drags, cancels a drag with Esc, turns the wheel and types a tempo, checks one edit per gesture, a marker and an audio clip on their bars and Ctrl+Z for each. `a_new_tempo_plays_on_from_the_same_beat` changes it during playback and hears the song go on from the same beat as a fresh render does. `playlist_agent::cli_and_mcp_change_the_tempo_and_keep_things_on_their_bars` covers `describe`, the 140 BPM default, three decimals, reversal, FL Studio's 10 to 522 BPM range and a plain score's refusal |
| Song length, tail and playing past the end | `music::length`, `arrange`, live `Score` refit, the engine song route, Playlist and timeline grid | `music/tests/length.rs` covers each kind of content, tempo, the meter, cold and live edits while playing, peer edits, Undo, songs saved without explicit length, `create` without a length, Repeat at the end, the measured export tail, cut and wrapped exports, a drone stopped after 30 seconds, render comparison, and a selection that keeps its tail or wraps exactly like live Repeat. `rehearsal::pages::export_keeps_cuts_or_wraps_the_echo_after_the_end` checks the Export dialog for the song and a selection, and `project_settings_regroup_bars_until_undo` the song length in each meter. `rehearsal::playlist::a_new_song_grows_while_it_plays_and_the_timeline_runs_on` checks frame counts and compares playback to a fresh render as clips extend the song. `session::horizon::a_song_repeats_at_its_end_and_otherwise_plays_into_silence` checks the engine and `workspace::playback::a_wav_past_the_riff_limit_becomes_rf64` the RF64 writer. `rehearsal::a_clip_after_the_end_extends_a_growing_song` and `playlist_agent::a_new_song_follows_its_clips_hits_and_recordings` check the desktop, CLI and MCP |
| Repeat and loop tails, as in FL Studio | Engine `Jump::Loop` carry and `Effect::relocate`, scheduled note-off, `play_out` | `session::horizon::a_loop_lets_echoes_and_releases_ring_into_the_next_pass` and `a_route_rings_out_with_nothing_new_after_its_end` pin the engine. `audio/tests/context.rs` checks a loop against the song played on and a streamed echo fed continuously. `project::contextual_patch_repeats_and_direct_jumps` and `production::selection_tail_stems_and_faders` cover score playback. Desktop loops compare with `Desktop::looped`, and `standalone_agent_and_mcp` compares the desktop loop with the agent monitor |
| Song view, time and waveforms | `display::PlaylistView`, musical beat and span APIs | `display::the_playlist_view_shows_tracks_routing_and_clips_on_the_tempo_map` and `rehearsal::pages::a_playlist_song_shows_its_tracks_and_clips` check the score projection and desktop fixture. `rehearsal::fl::draft_tracks_follow_the_mix_and_reuse_the_saved_waveform` checks pending edits. `display` also tests reverse playback, fractional boundaries, extreme speeds and isolated transients. |
| Playlist tracks, MIDI and audio clips | `fl::playlist` and `rehearsal::playlist` | `headers_select_group_and_move_tracks_with_their_strips`, `header_mute_and_solo_are_independent_and_reversible` and `add_menu_and_output_choices_only_offer_routes_without_feedback` check headers. `double_click_on_a_clip_or_an_empty_lane_opens_one_clip`, `paint_crosses_four_bars_as_one_edit` and `duplicate_and_shift_drag_copy_the_notes_and_only_linked_copies_follow_edits` cover creation, independent copies, links and Unlink. `drop_audio_on_a_track` checks header, lane and new-track drops, refused moves across kinds and playback at the drop time. `audio_moves_close_and_reopen` checks persistence. |
| Piano roll | `fl::roll` and `rehearsal::roll` | `the_piano_roll_waits_for_a_double_click_then_edits_that_clip`, `every_clip_counts_from_its_own_bar_1` and `trimmed_clip_starts_at_bar_one_and_edits_source_ticks` check clip identity and timing. `scope_drag`, `scope_velocity` and `scope_shared` compare changes by bar for independent and linked clips. Other rehearsals cover audition, gestures, note properties, score tools and cancelling a drag on a peer edit. |
| Mixer, buses and meters | `fl::mixer`, `rehearsal::mixer` and `rehearsal::fl` | `master_and_one_strip_per_track_follow_add_move_delete_and_undo` checks strip order. `group_selected_tracks_and_route_buses_without_feedback` and `post_and_pre_sends_follow_mute_solo_and_undo` check routing and the sound of mute and solo. `master_fx_and_eq_are_audible_and_undoable`, `fixed_25_fx_slots_replace_mix_knob_shift_wheel_and_shortcuts` and `track_eq_and_strip_dsp_controls_are_audible_and_resettable` exercise the inspector. `meters_move_while_the_song_plays_and_fall_to_zero_after_stop` checks live meters. |
| Sampler and PACT windows | `fl::instrument`, `fl::plugin_ui` and `fl::faceplate` | `rehearsal::instrument::a_sampler_takes_a_dropped_sample_and_undo_restores_its_instrument` and `sampler_waveform_dsp_toggles_trim_pitch_and_cut_itself` cover loading, trim, playback controls, cut groups and swing mix. `rehearsal::pact::browser_discovers_and_loads_pact_plugins_from_places_folder` and `dropping_pact_effects_on_a_strip_fills_its_first_free_slot` check discovery and drops. `pact_synth_and_effect_windows_render_oac_views_jit_surfaces_stock_ui_and_audio` checks controls, actions and sound. See [the headless PACT test](../agent/tests/pact.rs) for compilation, Undo and transfer. |
| Edits while playing, saving or closing | Live rides, the desktop edit queue and score transactions | `rehearsal::mixer::late_ride_under_writer_lock`, `pending_rides_hold_across_confirmations` and `pending_rides_rejected_while_held` cover faders. `rehearsal::playlist::delayed_writes_keep_each_gesture_and_undo_in_order` and `rehearsal::roll::a_peer_between_receipts_cannot_receive_our_queued_tail` check edit ordering. `rehearsal::sync` and `rehearsal::shutdown` cover refresh, rejected edits and close with work pending. See [remaining desktop checks](../app/src/fl/README.md#desktop-tests-to-recreate). |
| Track and clip operations through the CLI and MCP | `ArrangementEdit` and the shared Playlist builders | In [playlist_agent.rs](../agent/tests/playlist_agent.rs), `cli_and_mcp_build_a_song_from_the_empty_project` reverses each gesture back to the empty project. `every_track_and_clip_operation_works_through_cli_and_mcp` checks the operations, audio against a fresh render and checked Undo. `cli_and_mcp_refuse_the_removed_and_earlier_operations` checks rejected commands and fields. [playlist.rs](../agent/tests/playlist.rs) covers independent and linked notes, Unlink across reopen, track cloning and deletion, audio placement, Sampler playback, sends and buses. |
| Track sound and routing | The music library's live session, render and batch graph | [studio.rs](../music/tests/studio.rs) includes `linked_copies_share_notes_and_independent_copies_do_not`, `outputs_sends_and_solo_follow_each_tracks_path`, `a_feedback_loop_is_refused_untouched`, `sends_mutes_and_solos_change_live_as_fresh_renders`, `mixer_dsp_mix_and_sends_match_between_live_render_and_batch` and `songs_with_an_earlier_playlist_are_refused_untouched`. It also covers Sampler pitch and trim, cut groups, swing, EQ, stereo separation and track meters. |
| Set the song range from selected clips | Playlist Ctrl+L, `Studio::set_range`, `visits` and `repeat` | `rehearsal::playlist::ctrl_l_loops_the_selected_clips_as_a_song_range` selects MIDI and audio clips, checks a fresh render and two passes at the exact frame boundaries, then checks empty selection, Undo and Repeat off. `rehearsal::roll::space_plays_the_song_even_when_the_open_clip_is_elsewhere` checks that opening a clip leaves playback in place. `trimmed_clip_starts_at_bar_one_and_edits_source_ticks` checks the playhead across a range wrap. |
| Import, save and export | `Desk::request`, `save_workspace` and project storage | `agent/tests/workflows.rs`, float64 desktop import, sibling ACLs, failed copy cleanup, missing and invalid media, stale paths and isolated playback in `app/tests/native.rs`. `playlist::native_rate_wav_and_aiff_load_like_fl_studio_without_import_resampling` checks native rates and sharing a sample between a Sampler and an audio clip. `a_new_sound_takes_a_name_no_other_sound_has` checks the `_2` suffix when another song already uses that name. |
| Region preview, sidecar and explicit program | `Desk::preview`, handoff, `harness::ask`, `verify_request` | Literal requests and tamper checks, free-frame tail comparison, separate synthetic executable |
| Discovery, install, review, launch and revoke | `harness`, desktop picker and agent sessions | `agent/tests/providers.rs` runs a separate native driver with synthetic executables, edited installer, fake installation and both provider plans. Follow-ups carry the earlier messages. The fakes write Codex and Antigravity event streams, and the driver sees the first message and the listening step before the run ends. `harness::transcript` covers both event formats and plain output. `agent::thread` covers sending, refused runs and new sessions. A desktop rehearsal clicks **Send**. A failed check keeps the draft. A checked message posts and runs at once, and a refused run returns it. Library tests cover cancellation, exit and partial staging. |
| Listening, request ranges and original cache | `listen::Listener`, `philoop-agent --listen` | Pipe-level MCP startup and revocation, repeated windows, moved and missing events, changed tempo, limits and revision races. `playlist_agent::cli_and_mcp_listen_to_bars_added_after_the_first_listen` hears bars added after the first listen as a fresh render does, still pairs the first window with its original and stops 30 seconds past the new end |
| Audio notes | `note`, `agent::recorder`, the `audio_note` tool and `handoff` | A paced file rehearsal through the real audio helper records two notes, continues one, plays on Manual output and saves both beside a request. Files attach by picker, by a drop on the session in the browser or with no known drop position, while a drop on a window is not attached. Synthetic harnesses fetch every sent note, only the first or none, and the summary says which. Tampered, revoked, forged and out-of-range notes fail. The helper stops a take when its host closes the pipe. A take with an input glitch keeps its audio. The next start deletes a note left by a killed desktop, while a running desktop's note, a run's folder after listening ends and unrelated files stay. The rehearsal finds the helper from either Cargo test layout. |
| Synthetic songs and concurrent sessions | [Shared song](../agent/tests/fixture/mod.rs), [desktop fixtures](../app/src/rehearsal/fixtures.rs), independent score writes and a test-only SQLite writer lock | `rehearsal::pages::a_playlist_song_shows_its_tracks_and_clips` checks seven Sampler tracks, 32 independent clips and the markers. Run the normally ignored `rehearsal::timing::paced_fixture_song` alone with `--ignored --nocapture` to measure paced playback. Other fixtures supply deterministic WAVs, reference mixes and note loads. |

Keep every new rehearsal in an empty directory. Measure transport timing with the actual playback mode and record the revision and selected interval.

## Run the checks

From the checkout root on Windows, use PowerShell.

```powershell
cargo fmt --all --check
cargo build --workspace --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
.\tools\audit.ps1
```

The Windows workflow removes interpreter directories from PATH. The ACL comparison uses Windows PowerShell on a synthetic folder. On Unix, `cargo test --locked --release --test workflows workspaces_and_required_assets_inherit_sibling_access` compares new databases, saved copies, inputs and journals with normal siblings under umasks 0002 and 0077. Its second writer uses the same OS account. To confirm cross-account access use a trusted shared test directory and a separate account with group access.

The native tests copy the desktop and agent to a new directory, set PATH and home folders there, and play a synthetic song. They also check that the desktop finds its helpers beside it and nowhere else. No interpreter, compiler, provider, physical device or installed application is needed.

To repeat the desktop, agent and listening check, run this.

```powershell
cargo test --release --locked --test native standalone_agent_and_mcp -- --nocapture
```

The audit checks tracked inputs, the locked workspace graph including build dependencies and the separate runtime tree, and active host build scripts. It is a regression guard, not a proof about arbitrary third-party code. The main application has no Wasm runtime, parser or Python interpreter dependencies.

### Builds in several worktrees

Every worktree runs the same `cargo`, `rustc`, test and desktop programs, so a process's name, path or command line never tells whose it is. The tools below work on Windows, macOS and Linux, and `bash tests/agent-tools.sh` checks them on each. On Windows run that check from Git Bash: `bash` in PowerShell or cmd can start WSL, which can't read a Windows worktree.

Start each build or test with `tools/run.sh "<command line>"`, or with `.\tools\run.ps1 "<command line>"` in PowerShell, where cmd runs the line. Stop a run by stopping the task that started it. On Windows the line runs in a job of its own at below-normal priority. Every process it starts, through Git Bash too, ends when the line finishes, when the script is stopped or when a shell around it exits. Elsewhere the line runs at lower priority, and those systems let a build replace a running program.

`tools/dev-window.sh`, or `.\tools\dev-window.ps1` in PowerShell, copies the built desktop and its helpers from `target/release` to a new folder under `target/dev-window` and opens it for the musician outside the agent's task. A rebuild then never meets the window's files, the window keeps helpers that match it, and it stays open when the session ends. The window plays with its own copy of `philoop-output`, even when `PHILOOP_OUTPUT` names another. On macOS and Linux its output goes to `window.log` in the copy. It refuses to open until every program in the workspace is built, and it copies whatever is there, so open it once the build has finished. With `CARGO_BUILD_TARGET` set it copies from `target/<target>/release`. If a Cargo config sets `build.target`, set `CARGO_BUILD_TARGET` to the same target. `PHILOOP_HOME` is `Philoop-<worktree>` beside Philoop's own home unless you pass `-PhiloopHome DIR`, which is relative to where you run the tool. Each start deletes the earlier copies that nothing runs from, once they're a minute old. A copy lists the files it holds and only those are deleted, so other folders, links and files you add to a copy stay. `target/dev-window` must be a folder of its own, not a link.

`tools/guard.awk` is a PreToolUse hook for Claude Code in `.claude/settings.json` and for Codex in `.codex/hooks.json`. Both run it through git, which brings its own shell and awk on Windows, so it needs nothing else installed. It refuses shell commands that stop or close processes found by name, path, window title or command line, such as `Stop-Process -Name`, `taskkill /IM`, `pkill` or `Get-Process … | Stop-Process`, and tells the agent why. Stopping one process by its ID still works. Matching command text can't catch every form, so the guard is a backstop for the tools above. Codex runs a project hook only after you review it with `/hooks`. The hook runs this checkout's `tools/guard.awk` for every shell command an agent runs here, and neither agent asks again when only that file changes. Review changes to it and to the two hook files like any code you run.

If PowerShell refuses to run scripts, start them as `powershell -ExecutionPolicy Bypass -File tools\run.ps1 "<command line>"`. The `.sh` tools do this themselves.

### Offscreen movement rehearsal

Create an empty scratch directory and set `PHILOOP_TRACE_DIR` to its absolute path. From the checkout root run the following command through the [worktree runner](#builds-in-several-worktrees).

```sh
cargo test --release --locked -p philoop --bin philoop -- a_playlist_song_shows_its_tracks_and_clips project_settings_regroup_bars_until_undo film_the_ scope_drag scope_velocity scope_shared --test-threads=1 --nocapture
```

These offscreen tests use synthetic music, Manual output and egui meshes. The [film writer](../app/src/rehearsal/pages/motion.rs) numbers 1536 × 960 RGB frames from `000` for each prefix.

| Test filter | Frames to look for |
| --- | --- |
| `a_playlist_song_shows_its_tracks_and_clips` | `summary000.rgb` |
| `project_settings_regroup_bars_until_undo` | `meter000.rgb` and `meter001.rgb` |
| `film_the_fl_workspace` | `fl-skeleton000.rgb`, `fl-skeleton-song000.rgb` and `fl-docked-roll000.rgb` |
| `film_the_windows` | `windows-default.rgb`, `windows-minimized.rgb` and `windows-dragging.rgb` |
| `film_the_controls` | `controls.png` |
| `film_the_browser` | `browser000.rgb` through `browser004.rgb` |
| `film_the_playlist` | `fl-playlist000.rgb` and `fl-playlist-drag000.rgb` |
| `film_the_piano_roll` | `fl-roll000.rgb` and `fl-roll001.rgb` |
| `film_the_mixer` | `fl-mixer000.rgb` |
| `film_the_instrument_windows` | `fl-instrument000.rgb` |
| `scope_drag`, `scope_velocity` and `scope_shared` | Sequences starting at `move000.rgb`, `velocity000.rgb` and `shared000.rgb` |

To film a fader or a bypass during playback, substitute `late_ride_under_writer_lock lab_bypass late_selection_refreshes_after_bypass` for the filters between `--` and `--test-threads=1`. These write the `ride`, `bypass`, `bypass-late` and `reconnect` sequences. The captioned frames show the order of events. Leave `PHILOOP_TRACE_DIR` unset for timing measurements.

With FFmpeg available, run this in the scratch directory for a numbered RGB sequence. Replace `meter` with the prefix you want to view.

```sh
ffmpeg -framerate 2 -f image2 -video_size 1536x960 -pixel_format rgb24 -vcodec rawvideo -i meter%03d.rgb -vf fps=24 -pix_fmt yuv420p meter.mp4
```
