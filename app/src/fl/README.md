# The desktop workspace

[fl.rs](../fl.rs) coordinates the docked panes, floating plugins, the browser, the
toolbar, playback and the state the editors share. The [musician's guide](../../../docs/editor.md#the-workspace)
describes the gestures. The Playlist and Mixer show the same ordered tracks.
The Piano roll edits the open MIDI clip while playback follows the song.

| Surface | Implementation | Open from | Rehearsals |
| --- | --- | --- | --- |
| Workspace and toolbar | [fl.rs](../fl.rs), [toolbar.rs](toolbar.rs), [windows.rs](../windows.rs) | Launch, VIEW | [fl.rs](../rehearsal/fl.rs), [window tests](../windows/tests.rs) |
| Browser and agent sessions | [browser.rs](browser.rs), [agent.rs](../agent.rs) | Show/Hide button or Alt+F8 | [browser.rs](../rehearsal/browser.rs), [audio_note.rs](../rehearsal/audio_note.rs) |
| `Pane::Playlist` | [playlist.rs](playlist.rs) | Always visible | [playlist.rs](../rehearsal/playlist.rs) |
| `Pane::PianoRoll` | [roll.rs](roll.rs) | Click its tab, press F7 or double-click a MIDI clip | [roll.rs](../rehearsal/roll.rs) |
| `Pane::Mixer` | [mixer.rs](mixer.rs) | Click its tab or press F9 | [mixer.rs](../rehearsal/mixer.rs) |
| `Win::Instrument(track_id)` | [instrument.rs](instrument.rs) and the shared plugin UI | Instrument name in the header | [instrument.rs](../rehearsal/instrument.rs), [pact.rs](../rehearsal/pact.rs) |
| `Win::Effect(effect_id)` | [plugin_ui.rs](plugin_ui.rs), [faceplate.rs](faceplate.rs) | Effect name in a Mixer slot | [pact.rs](../rehearsal/pact.rs) |

## Drawing

`Studio::panes` draws the Playlist above a shared Mixer and Piano roll
pane. `TitleBar::pane` gives each a clipped body and a header with its
own tools, title and menu. The lower pane starts at 40% height.
`WorkspaceLayout` saves the divider height, selected tab, collapsed
state and floating plugins in `settings.json`. The browser stores its
own widths and collapsed state. Older layouts reset once.

`Windows::show` draws floating plugin windows. `Studio::window` dispatches
their bodies in the workspace or a detached viewport.
For example, the Playlist entry point is

```rust
pub(super) fn playlist(&mut self, ui: &mut Ui, bar: &mut TitleBar, s: &Song, d: &Pages)
```

Use `ui.max_rect()` for the body, `ui.painter()` and [style.rs](../style.rs)
for drawing, and [controls.rs](../controls.rs) for `Knob`, `Light`, `Fader`,
`Number`, `Meter` and `Toggle`. Set `bar.title(...)`, add tools with
`bar.tool(...)` or `bar.custom(...)`, and fill `bar.menu(...)`. The window
manager appends Detached only for plugins. Check `bar.minimized()` before doing expensive
work in a hidden body. Put local state in the module's `State`. `Fl` holds
`playlist`, `roll`, `mixer`, `instruments`, `plugins` and `browser`.

### Reading a song

[Pages](../bridge.rs) contains the partial score `d.score`, the parsed
`d.playlist`, the tick/frame clock `d.clock` and the display projection
`d.view`. [PlaylistView](../../../agent/src/display.rs) provides the same
shape for a saved song and for a pending edit.

- `tracks` runs top to bottom in Playlist order. Each `TrackView` has an ID,
  zero-based index, kind, name, optional instrument, `strip`, solo and
  audible state (`heard`), output, sends, cut groups and swing mix. `heard`
  describes solo routing. Check `strip.mute` separately.
- `master` is a separate `Strip`. Each strip supplies gain, pan, mute, color,
  DSP settings, three EQ bands, 25 fixed FX slots, the playing effects and
  input track IDs. `s.tracks` puts Master first, followed by the tracks in
  the same order as `d.view.tracks`. Strip number `index + 1` is a display
  position. Address edits by ID so they survive a reorder.
- `clips` contains MIDI clips with their track, start tick, length, offset,
  name, color, mute, group and link state. `bounds` maps a clip ID to its
  frame interval. `miniatures` gives each note's start and end frames and
  pitch. Read the note events using the placement's `pattern` key in
  `d.playlist.patterns`. Linked clips share that internal key. The editor
  addresses a clip by its own ID.
- `audio` has the take, track, frame span, source rate, offset, speed,
  playback settings and group for each audio clip. Its waveform lives on
  the corresponding row of `s.tracks`. `sampler_waves` holds the Sampler
  displays by track. `markers` carries both ticks and frames. `pan_law` and
  `swing` are project settings.

The [edit queue](../pages/saves.rs) builds a draft from the command with
`ArrangementEdit::plan` and reuses resolved labels and waveforms for
unchanged media. Only the original command goes to the editor that checks
the full score. Never save the partial display score as the project.

## The shared state

- `self.fl.track` is the current track ID (`"backing"` for Master).
  `self.fl.tracks` is the selected set and includes `track`.
  `select_track(id)` selects just one and sets agent focus. Both headers
  and strips extend the set with Shift and toggle membership with Ctrl.
- `self.fl.clip: Option<String>` names the open MIDI clip. `open_clip(id)`
  looks up its track in the current song, selects it, sets `Focus::Clip`
  and opens the Piano roll. Keep song borrows within a frame. Session
  updates need unique access to the song before the next frame. Picking
  another track or clip for a command leaves the open clip alone.
- `fl_opened` selects the first track or Master and clears the open clip
  and focus. `fl_follow` repairs selection and
  forgets deleted clips, stale focus and obsolete Instrument or Effect
  windows. `open_instrument(track)` toggles one track's window. Use
  `open_window`, `toggle_window` and `close_window` so window changes
  requested during drawing wait for the dispatch loop to finish.
- Space plays the song from `self.position`. The [session](../session.rs)
  uses `visits` for the ruler range or section order. `song_position(frame)`
  seeks inside the current range. `set_range` sets or clears it. In the
  Playlist, Ctrl+L or Ctrl+Enter sets the range from the earliest selected
  clip start to the latest end using MIDI and audio frame bounds. With no
  selected clips it leaves the range alone. Repeat starts on.
  The session loads the mix when the song opens. Play starts with fresh
  effects. Dragging the ruler during playback calls `scrub` and sends live
  jumps. The worker keeps the latest move. Release leaves the song playing.
- The Piano roll draws the playing song position relative to the open
  clip's first tick only while the playhead is inside that clip. Ctrl+L
  in this pane applies Quick legato.
- `self.fl.clipboard` holds notes, MIDI placements with relative ticks,
  audio clip data and a copied control value. `playlist.copied_notes`
  preserves note data for independent paste after a cut. The rename dialog
  uses `RenameTarget::Track` or `RenameTarget::Clip`. Global snap,
  left-edge resizing and clock display also live on `Fl`.

## Edits

Use the [shared operations](../../../docs/agent-api.md#playlist-operations).
`fl_edit(op)` goes through `page_write` for an undoable edit in the working
copy. `fl_edit_later(op)` queues operations that must wait for earlier saves,
including file loads and plugin actions. `fl_send_later` sends them in order.
The musician's file changes on explicit Save.

| Gesture | Operations |
| --- | --- |
| Create, replace or edit a sound | `add_track` with `kind`, `instrument` for replacement, `load_sample` on a Sampler, `sampler` for sample controls, `track` for cut groups and swing mix. `pact_file` supplies an instrument bundle. |
| Manage tracks and routing | `track` including `output`, `clone_track`, `move_track`, `delete_track`, `group_tracks`, `solo` with the entire solo set, `send` and `track_eq`. Check output and send choices with `Routes::read(&d.score).would_loop(from, to)`. |
| Draw, paint or edit MIDI clips | `add_clip`, `clip`, `move_clip`, `duplicate_clip` (independent unless `linked: true`), `unlink_clip`, `delete_clip`, `trim_clip`, `slip_clip`, `slice_clip`, `mute_clip`, `group_clips` and `merge_clips`. |
| Edit notes | One `notes` operation with `clip` and the changed `set` and/or `remove`. Bar 1 in the roll starts at the visible clip start. Add `clip.offset` when writing note ticks back to the source. |
| Place recordings, markers and time edits | `import` with a start frame and optional audio track ID. Audio clip properties, markers and compound edits use `arrange`. |
| Manage FX | `add_effect`, `replace_effect`, `move_effect`, `route_effect` for bypass or reconnect, `effect_mix` and `remove_effect`. Slot indices are zero-based in the view and 1–25 in commands. |
| Edit plugin controls | `plugin_set`, `plugin_tool` and `plugin_view` take `track` for a PACT instrument or `effect` for an effect. Gain and Lowpass controls use `arrange`. Patch edits use `edit_patch`. |

`playlist_send` checks the planned edits against the displayed score. For
several changes in one gesture, `combine` plans in sequence and produces
one `arrange`. One Undo removes a whole paint stroke. Output → New bus
groups one track in one edit. Add send → New bus queues two edits so the
new bus exists before the send.

## Knobs and faders, live

```rust
let live = Fader::volume(row.gain).probe("mixer-fader-kick").show(ui, id, rect);
self.fl_control(&["tracks", "kick", "gain"], &live);
```

`fl_control` shows the hint and calls `fl_ride` for the audible preview,
`fl_ride_commit` on release or `fl_ride_cancel` on Esc. `fl_control_menu`
adds reset, copy, paste and typed values. A released mix value stays audible
while the queued edit saves. `ride_op` maps these paths to commands.

| Path | Command |
| --- | --- |
| `["tracks", id, field]` for `gain`, `pan` or `stereo_sep` | `track` |
| `["tracks", id, "sends", bus]` | `send` with `to` and `gain` |
| `["tracks", id, "eq", band, field]` for `db`, `hz` or `width` | `track_eq` with band 0–2 |
| `["playlist", "fx", effect, "mix"]` | `effect_mix` |
| `["playlist", "swing"]` | `swing` on commit only, since it changes event timing |

The Instrument window's swing mix is a per-track setting. PACT gestures
draw locally during a drag and send the parameter change on commit.
The plugin window and both track menus use `SavePluginTarget::Track` for
a PACT instrument. An effect window or FX slot uses `SavePluginTarget::Effect`.
The `save_plugin` reply refreshes the browser's User Library, which appears
before Places in the categories and instrument menus. Graph effects expose
their node editor in `Win::Effect`.

## Meters and audition

`fl_level_track(id)` returns stereo levels from `self.fl.meters.tracks` for
a header, a strip or Master. The Mixer's Current meter reads `self.fl.track`.
Peaks rise immediately and fall 24 dB per second. `fl_frame` requests
repaints while meters fall. `controls::Meter` draws its peak tick.

`audition(track, pitch)` plays a key and `audition_note(track, note)` sends
a full note through that track with `play_note`. [Input handling](../actions.rs)
captures the reference epoch before layout. Only audition while stopped
with a valid epoch and no running agent or pending refresh. A WAV preview
from the browser uses `play_file` and stops after at most five seconds.
Playlist Playback seeks the song. Piano roll Playback auditions notes.

## Windows, hints and focus

Use `hint(text)` for this frame's pointer hint. `bar.focused()` controls
which pane or floating plugin reads local keys. `self.fl.focus` separately tells
[agent context](../agent/context.rs) what the musician picked.

| Focus | Request fields |
| --- | --- |
| `Focus::Track(id)` | `track` |
| `Focus::Notes { clip, events }` | The clip's `track` and `selection` with `clip` and `events` |
| `Focus::Clip(id)` | MIDI `frames` from `bounds` and `selection.clip` |
| `Focus::Audio(id)` | `track`, `clips` and the audio clip's `frames` |
| `Focus::None` | Ruler range, section order or whole song |

A Playlist selection focuses the earliest clip, breaking ties by track
order. Clear only the focus your window owns. A change in keyboard focus
alone leaves the agent's selection intact.

## Keys and drops

Clicking a pane gives it local keyboard focus. F7 and F9 select the
Piano roll and Mixer. Either shortcut collapses its own visible view.
Clicking a tab always opens it, as does `open_clip` for the Piano roll.
[Windows](../windows.rs) handles F12 to close floating plugins.
[Global shortcuts](../main.rs) include Space, F2, Alt+F8, Ctrl+F and
Undo. Detached windows forward keys and file drops through `workspace`.
Ctrl+D duplicates Playlist clips and clears the Piano roll note selection.
Ctrl+G groups tracks in the Playlist or Mixer and glues notes in the roll.

A single `.phlp` goes to `prompt_open`. Other drops go to the plugin
or visible pane under the pointer. Browser drags use `drop_target` and `browser_drop`.

- `playlist_drop` classifies OS files with `Item::from_file` and advances
  one row per file. Both sources reach `playlist_load`. An instrument
  creates a track below the last row or replaces the instrument on an
  instrument header or lane. A sample on an instrument header loads a
  Sampler. An audio lane uses the snapped drop time, an audio header the
  song position, and empty space creates an audio track. Invalid targets
  show a hint without editing. An effect goes on a header.
- `instrument_drop` takes the first sample for that instrument track.
  `mixer_drop` handles `.pact` files. `mixer.empty` is the instrument
  target. `mixer.drops` maps strip and slot rectangles to track IDs and
  optional slots. `load_track_effect` chooses the first free slot unless
  aimed at a slot, replacing an effect only on an occupied target slot.
- Browser double-clicks append an instrument track, fill a selected
  strip's first free FX slot or load a sample. Samples use the selected
  Sampler if present and otherwise create an audio track at the song
  position. `browser_files` adds folders to Places or attaches audio to
  the visible agent session. A drop with no position can also attach to
  that session. See the [drop table](../../../docs/editor.md#where-to-drop-sounds).

## Tests

Start with a synthetic regression in the relevant [rehearsal](../rehearsal.rs)
module. Drive the real egui gesture, wait for the edit, check its effect
on the score and sound, undo, then verify the original. Run from the
checkout root through the [worktree runner](../../../docs/testing.md#builds-in-several-worktrees).
For example, the command inside the runner for the Playlist is

```sh
cargo test -p philoop --release --locked --bin philoop -- rehearsal::playlist --test-threads=1
```

- [pages::open()](../rehearsal/pages.rs) creates the
  [shared fixture](../../../agent/tests/fixture/mod.rs) with Manual output.
  The seven Sampler tracks in order are `kick`, `snare`, `hat`, `keys`,
  `pad`, `bass` and `pluck`. All feed Master. Keys has the Colour lowpass.
  At 48 kHz and 120 BPM each 4/4 bar is 96,000 frames or 3,840 ticks.
  The first four tracks each have eight independent one-bar clips
  (`kick.1` through `kick.8` and so on). Opening and Turn mark bars 1 and 5.
- [untitled::launch()](../rehearsal/untitled.rs) starts a new 140 BPM song
  with one empty Sampler, Master and no clips. `Desktop::open(mode, Output::Manual)`
  uses [fixtures.rs](../rehearsal/fixtures.rs) for smaller audio, note-load
  and error cases. Each test gets its own temporary workspace.
- Name controls with `.probe("key")` and other points with
  `self.pages.probe("key", pos)`. Find them with `pages::at(&d, "key")`
  or use `pages::click` and `pages::double_click`. `texts(&mut d)` reads the
  next painted frame. Use `d.files(Some(at), &paths, true)` for an OS drop,
  `d.key(key, modifiers)` for a shortcut and `d.space()` for transport.
- Capture `pages::token(&d)` before editing. `pages::settle(&mut d, &old)`
  waits for the changed revision. For a refusal, wait with `pages::saved`
  and check the token stayed put. Test close and reopen with explicit Save
  when persistence matters.
- Compare `d.pull(n)` with `d.reference()` for the whole song or
  `d.render(stop)` for a fresh render from zero. Match the same frames.
  `d.looped(range, frames)` plays a range in a separate Manual session.
  Compare both passes with that session to account for fresh effects on
  Play and ringing tails across the wrap. For a single start at a nonzero
  frame, use `d.played(start, frames)`. See [workflow checks](../../../docs/testing.md#workflow-checks)
  and [offscreen films](../../../docs/testing.md#offscreen-movement-rehearsal).

## Desktop tests to recreate

These are remaining behaviors to exercise through the desktop. Keep the
existing track, copy, peer-edit, ride and range rehearsals. Extend them where
a sequence below spans more than one window.

- **Playlist and browser.** Drag a playing clip while a future note is
  pending. Check the heard frames, then cancel. Cancel a ruler drag with
  Esc and with pointer loss and verify the earlier range. Check a peer
  save during a clip drag and during passive inspection. Trim a recording
  at a different sample rate to exact source samples. Cancel a browser
  drag with Esc over a valid target and check that nothing loads.
- **Instrument and Mixer together.** Open and close an Instrument by
  clicking its header button twice. Check selection, the Mixer title,
  Input, Output and FX as the musician changes tracks. Drop a 44.1 kHz
  stereo WAV on a Sampler, play C5 and compare with a fresh render. Check
  the original rate and Undo. The native-rate Playlist test covers the
  audio-clip case.
- **Mixer.** Exercise Home, four-strip jumps, Ctrl+A and the S key after
  a multi-selection. Verify the selected strip, solo set and audible paths.
  Cancel a pan ride and double-click a changed fader back to unity during
  playback. Check the heard levels and number of saved edits. Check that
  a failed independent audition leaves a held fader intact.
- **Piano roll.** Move and delete a note in a chord while saves queue,
  switch clips and return. Check untouched notes, linked and unlinked
  copies, Undo and the sound of each affected bar. Check topmost note
  picking after a mix edit and after a sweep across overlaps. Exercise
  failed audition during drawing, rapid repeated nudges with changing
  modifiers, and close with the last nudge pending.
- **Input and playback.** Race a key preview against Space, Play and Stop,
  including Stop in the same input batch. An old reply must never restart
  audio or discard an edit. Exercise fast drags with press and release in
  one frame and later motion in that frame. Compare slow and fast diagonal
  erasure, selection at the grid boundary, phrase offsets at the edges,
  free placement across tempo changes and zoom around the pointer on a
  very short song.

For the earlier timeline cases, `git show 323c55c:app/src/timeline.rs` and
`git show 323c55c:app/src/rehearsal/pages.rs` show the original fixtures and
input sequences.
