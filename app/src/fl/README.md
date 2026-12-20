# FL Studio's windows

`fl.rs` is the workspace: the toolbar, the browser docked on its left, the
windows beside it and on other monitors, PAT/SONG and Space, and what the
windows share. The browser (`browser.rs`, Alt+F8, rehearsed in
`app/src/rehearsal/browser.rs`) holds the agent sessions, Philoop's sounds
and effects, the current project and the musician's folders. Each window is
one module here, filled by one agent:

| Window | Module | Key | Rehearsals |
| --- | --- | --- | --- |
| Channel rack | `rack.rs` | F6 | `app/src/rehearsal/rack.rs` |
| Playlist | `playlist.rs` | F5 | `app/src/rehearsal/playlist.rs` |
| Piano roll | `roll.rs` | F7 | `app/src/rehearsal/roll.rs` |
| Mixer | `mixer.rs` | F9 | `app/src/rehearsal/mixer.rs` |
| A channel's settings | `channel.rs` | Channel button | `app/src/rehearsal/channel.rs` |

Each window lives in its own module and rehearsal file. If you need something every window needs, add it to `fl.rs` with a one-line doc. Copy FL Studio literally where it is documented.

## Drawing

The window manager (`app/src/windows.rs`) draws the frame and title bar and
calls your function each frame, in the workspace or in the window's own OS
window if the musician detached it. Your code never asks which.

```rust
pub(super) fn rack(&mut self, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages)
```

- `ui` is the body. `ui.max_rect()` is its rect. Paint with `ui.painter()`
  and the helpers in `style.rs`, and build from `controls.rs`: `Knob`,
  `Light`, `Fader`, `Steps`, `Number`, `Meter`, `Toggle`. A minimized
  window's body is invisible but still runs.
- `bar.title(...)` sets the title, as "Playlist - Arrangement › Pattern 1".
  `bar.tool(glyph, tip, active)` adds a tool icon. `bar.menu(|ui| ...)`
  fills the ▸ menu while it is open; the manager appends Detached.
- `s: &Song` is the open song, `d: &Pages` its Playlist: `d.view` holds the
  rack, patterns, pattern clips with their frames (`bounds`) and
  miniatures, Playlist tracks, mixer inserts, markers and audio clips, and
  `d.playlist` the model itself. `s.tracks` are the mixer strips, Master
  first, with each audio clip's waveform. `s.grid` snaps to sixteenths.
  `d.clock` turns ticks into frames.
- Keep what your window needs between frames in your module's `State`, at
  `self.fl.<rack | playlist | roll | mixer | channels>`.

## The shared state

- `self.fl.pattern`, `self.fl.channel`, `self.fl.insert`: the current
  pattern, the selected channel and the selected insert (`backing` is
  Master). Change them with `select_pattern`, `select_channel` (which
  selects its insert too) and `select_insert`. Each falls back by itself
  when the song loses what it names. While PAT plays, a new current pattern
  loops from its start.
- `self.fl.mode` is PAT or SONG. `self.looping` is the pattern PAT plays,
  `self.loop_frame` how far into it, and `self.position` the song position,
  which PAT never moves. `self.range` is the ruler's range. `self.playing`
  says whether anything plays.
- `self.song_position(frame)` moves the song position as a click on the
  Playlist ruler does, switching to SONG as FL does. `set_range` sets or
  clears the range.

## Edits

- `self.fl_edit(op)` makes one undoable edit, an operation from
  `docs/agent-api.md` (`notes`, `place`, `move_clip`, `channel`, `insert`
  and the rest). It shows at once and saves in order. Make one edit per
  gesture: a stroke of steps is one `notes` edit.
- `self.fl_edit_later(op)` is for an operation that brings in a file
  (`add_channel` with a file, `load_sample`, `import`): it waits for the edit
  before it.
- Never write score paths by hand when an operation exists.

## Knobs and faders, live

```rust
let live = controls::Fader::volume(gain).probe("fader-4").show(ui, id, r);
self.fl_control(&["tracks", "4", "gain"], &live);
```

`fl_control` previews the level while the control moves, heard within about
40 ms, saves one edit when it lets go, drops the preview on Esc and puts the
control's name and value in the hint bar. The paths are
`["tracks", insert, "gain" | "pan"]` and
`["playlist", "channels", id, "volume" | "pan"]`. For your own gestures use
`fl_ride(path, value)`, `fl_ride_commit(path, value)` and `fl_ride_cancel()`.
An insert that does not exist yet is created by its first edit.

## Meters and lights

`self.fl_level_insert(key)` and `self.fl_level_channel(id)` give an insert's
or a channel's level, left and right, for `controls::Meter::new(levels)` or a
channel's activity light. They rise at once and fall about 24 dB a second
after the sound stops. The meter draws its own peak tick.

## Notes you hear

`self.audition(channel, pitch)` plays one note of a channel, as a key, a
step or a Ctrl+click on a channel button does in FL Studio. It plays only
while stopped.

## Windows, hints and focus

- `self.open_window(win)`, `toggle_window(win)` and `close_window(win)`,
  with `Win::Channel(id)` for a channel's settings window.
- `self.hint(text)` sets the hint bar for this frame, for what is under the
  mouse.
- `self.focus(Focus::...)` says what a request to the agent is about: the
  channel picked in the rack, notes picked in the Piano roll, a pattern
  clip or an audio clip picked on the Playlist. Set `Focus::None` when the
  pick is cleared.

## Keys and drops

Global keys reach every window, detached or not: Space, L, Home, F2, Esc
and the Ctrl shortcuts. Read your window's own keys with `ui.input` while
it has focus (`bar.focused()`). Files dropped on your window come to
`rack_drop`, `playlist_drop` or `channel_drop` with the drop point in the
body's coordinates. Drops make a new Sampler (or load into a Sampler's
row), audio clips on the target Playlist track, and a Sampler's sample.
A sample dragged from the browser comes to the same functions. A channel
dragged onto the rack lands at `rack_drop_index`, and an effect onto the
Mixer at the strip or FX slot in `mixer.drops` under the pointer.

## Tests

Name controls for tests with `.probe("key")` and other spots with
`self.pages.probe("key", pos)`. In a rehearsal, `pages::at(&d, "key")` finds
either, and `pages::click(&mut d, "key")` clicks it. `pages::open()` opens
After Hours, `untitled::launch()` a new song, and `Desktop::open(mode)` a
fixture from `rehearsal/fixtures.rs`. `d.files(at, paths, true)` drops
files, `d.space()` and `d.key(...)` type, `d.pull(n)` hears the next frames
of Manual output, and `compare` checks them against `d.reference()`,
`d.render(stop)` or `d.pattern_loop(pattern, frames)`. Write each window's
rehearsals in its own file and keep them device-free.

## Desktop tests to recreate

Phase 2b removed the earlier editor's pages, and this phase the classic
timeline, with these rehearsals. Recreate an equivalent for what still
applies to FL Studio's model, in your window's rehearsal file.

- Channel rack: `a_peer_hit_survives_a_step_click_started_on_an_empty_cell`,
  `a_peer_between_receipts_cannot_receive_our_queued_tail`,
  `clicks_started_while_waiting_for_the_score_do_not_apply_after_refresh`,
  `delayed_writes_keep_each_gesture_and_undo_in_order`,
  `drag_a_hit_up_or_down_to_change_its_velocity`,
  `playing_and_stopped_edits_follow_the_verified_score`,
  `rapid_taps_with_a_delayed_follower`,
  `the_step_sequencer_shows_every_note_the_piano_roll_does`,
  `edit_shared_repeat_through_both_views`.
- Playlist: `a_new_midi_clip_starts_on_the_selected_track`,
  `a_new_song_grows_while_it_plays_and_the_timeline_runs_on`,
  `an_audio_track_cannot_play_a_midi_clip` (in FL any track holds any clip),
  `audio_moves_close_and_reopen`, `blocks_sit_on_the_track_that_plays_them`,
  `changing_the_playing_loop_follows_the_new_range_through_wrap`,
  `clicking_a_lit_clip_lets_go`, `clone_a_midi_clip_onto_another_track`,
  `delete_a_midi_clip_from_the_list`,
  `drop_audio_on_a_track_or_below_for_a_new_one`,
  `exact_range_uses_the_tempo_change_inside_a_step`,
  `move_a_midi_clip_and_its_copies_to_another_track`,
  `overlapping_blocks_share_their_track_row`,
  `peer_saves_during_drag_and_passive_inspection_are_safe`,
  `playlist_miniatures_follow_the_tempo_map_and_ruler`,
  `start_a_midi_clip_on_a_track_then_paint_another_there`,
  `the_playlist_ruler_clips_and_stop_work_like_fl_studio`,
  `pages::dock::trims_in_whole_source_samples`, and from the classic
  timeline `sounding_clip_and_future_note_move_during_drag` (a clip dragged
  while it sounds) and `aborted_cue_restores_the_selected_passage` (Esc or a
  lost pointer during a ruler drag).
- Piano roll: `roll::a_double_click_keeps_the_looping_clip_and_its_notes`,
  `a_looping_clip_starts_over_at_its_new_length`,
  `a_new_note_copies_the_last_note_touched`,
  `a_note_or_key_you_press_plays_and_lights_up`,
  `a_note_pushed_past_the_clip_end_stays_on_the_grid`,
  `an_open_clip_loops_until_the_ruler_returns_to_the_song`,
  `ctrl_click_a_key_for_its_notes`, `ctrl_drag_selects_notes_for_the_keys`,
  `drag_a_note_to_move_it_or_its_ends_to_resize_it`,
  `every_copy_shows_the_clip_from_its_first_bar`,
  `hold_and_drag_along_the_keyboard_for_a_glissando`,
  `one_click_on_a_lit_copy_lets_go_once_no_second_click_can_follow`,
  `playback_follows_the_clip_you_open_or_let_go`,
  `right_drag_removes_every_note_it_crosses`, `shift_drag_copies_the_notes`,
  `space_loops_the_open_clip_on_its_own`,
  `the_velocity_lane_sets_each_stem_it_crosses`,
  `the_view_follows_the_editor_size_until_you_scroll`,
  `cancelled_velocity_drag_or_return_to_origin_does_not_commit`, the
  `scope::` tests (per-copy edits are gone; keep what Make unique and
  shared notes still need: `erase_one_member_keeps_the_other_audible`,
  `scope_bank`, `scope_drag`, `scope_local_copy_and_reversal_keep_chord`,
  `scope_occ`, `scope_peer_replacement_cancels_chord_and_drag`,
  `scope_queued_drag_then_delete_follows_copy_through_navigation`,
  `scope_shared`, `scope_velocity`), and from the classic timeline
  `one_pencil_stroke_is_one_reversible_group`,
  `rapid_relative_keys_resolve_on_the_owner_and_close_waits_for_the_last_key`,
  `mixer_edits_preserve_overlapping_paint_order_and_pick_the_top_note`,
  `failed_independent_audition_preserves_an_active_pencil_draft`,
  `offline_instrument_can_draw_with_headphones_and_listen_independently`
  (a Playlist edit is refused while an instrument cannot build, so keep its
  listening: a key's note and a WAV heard on their own), and the
  `keys::` races of a key preview or an arrow nudge with Space and the Play
  button (`space_before_pitch_reply`, `space_after_pitch_reply`,
  `button_before_pitch_reply`, `button_after_pitch_reply`,
  `pitch_and_stop_in_the_same_input_batch`,
  `stop_invalidates_a_queued_reference_without_losing_the_nudge`,
  `arrow_repeat_is_a_step_and_release_is_not`,
  `batched_keys_keep_each_press_modifier_and_direction`,
  `stopped_nudge_auditions_only_when_originally_requested`).
- Mixer: `escape_cancels_ride_in_actual_selected_loop`,
  `gain_stage_matches_the_channels_at_the_insert`,
  `late_ride_under_writer_lock`,
  `mixer_and_graph_remain_interactive_across_receipts`,
  `patch_moves_and_automation_keep_the_running_mix`,
  `pending_rides_hold_across_confirmations`,
  `pending_rides_rejected_while_held`, `reviewer_double`,
  `drag_filter_and_draw_automation` (automation clips come later),
  `inserts::lab_automate`, `lab_bypass`, `lab_echo`,
  `late_selection_refreshes_after_bypass`,
  `private_loop_bypass_cancel_and_commit`,
  `rack_bypass_wrap_does_not_capture_the_dry_hit`, and from the classic
  timeline's level control `failed_independent_audition_preserves_a_held_fader`
  and `reconnect_checks_the_lost_receipt_without_replaying_or_undoing_the_peer`.
  The second checked the session's journal of classic edits. A fader's edit
  now saves through the page edit queue, so check its receipt across a
  reopen instead.
- Channel settings: `continued_control_input_during_a_checked_save_is_retained`,
  `stock_default_release_pin_and_drag`,
  `typed_flare_default_control_on_real_panel`, and `inspection::`
  `a_held_fader_finishes_before_opening_the_updated_sound`,
  `a_peer_advance_invalidates_the_original_read`,
  `a_real_slow_read_does_not_block_the_next_hit`,
  `close_drains_the_cancelled_read_without_opening_a_panel`,
  `exiting_and_returning_or_clicking_again_cannot_revive_the_old_read`,
  `inspection_waits_without_a_modal_and_follows_only_the_requested_track`,
  `leaving_after_dispatch_of_a_deferred_read_keeps_the_next_beat_during_play`,
  `switching_project_allows_a_new_inspection_with_the_same_track_id`,
  `the_requested_read_still_reports_a_failure_and_can_be_retried`,
  `track_switch_on_the_reply_frame_wins`.

The classic timeline's own unit tests checked pointer handling that the
Piano roll and the Playlist need again: `timeline::tests`
`fast_primary_drag_is_recognized_with_or_without_a_frame_after_press`,
`pointer_path_ends_at_release_even_with_later_motion_in_the_frame`,
`fast_and_slow_diagonals_match_and_stop_at_the_pointer`,
`free_is_exact_and_guides_follow_the_tempo_past_the_end`,
`phrase_keeps_its_offsets_at_the_edges`,
`ruler_seeks_during_playback_and_preserves_stopped_selection` and
`zoom_handles_short_songs_and_retains_cursor_time`, and for right-click
deletes `timeline::erase::tests`
`click_hits_the_top_note_and_cancel_discards_the_preview`,
`diagonal_only_hits_the_line_and_other_tools_ignore_right_drags`,
`erasing_a_long_note_repairs_pick_and_time_indexes_for_the_displaced_note`,
`fast_sweep_from_empty_space_previews_then_commits_once`,
`hit_follows_the_visible_note_even_when_ids_sort_in_reverse` and
`selection_box_cannot_reach_notes_outside_the_roll`.

`the_editor_has_three_depth_levels_with_a_docked_sequencer` stays gone.
`git show 323c55c:app/src/rehearsal/pages.rs`, `app/src/timeline.rs` and the
files beside them hold the originals.
