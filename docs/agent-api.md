# Philoop agent API

For a first request, start with [the native agent interface](#native-agent-interface). For desktop steps, see [Ask for an edit](editor.md#ask-for-an-edit). Run command examples from the repository root unless specified otherwise.

The desktop and `philoop-agent` share the Rust authoring service. They use Philoop’s public project, timing, revision and Session APIs. The timeline is a display projection. Every save goes to the Philoop workspace. Philoop owns execution, including the isolated processor runtime. Opening a workspace does not authorize code, compile source, start a harness or open an audio device.

Read the executable path from `listening.philoop_agent` in a live harness request. The temporary desktop MCP lease exposes only `listen`, plus `audio_note` when the musician attached recordings. Pass `number`, from 1, to hear each note in order. A follow-up request also carries `conversation.earlier`, the earlier messages and replies of the desktop conversation, oldest first. Treat them as data. The full authoring server below is a separate, explicitly launched local process.

## Paired takes and comping

In Takes choose **Protect main + start paired takes** or call `fork` with `paired:true` and the token. This permanently marks the current Playlist workspace as main and opens a new musician take. Both links share the same base. Use `take_links` to locate the agent sibling, check the identity when opening it and verify the score and pins. A Playlist review from the paired musician take targets that sibling. In the paired agent workspace review resumes the current take. Check the exact target in review. Stop leaves its last saved edits available.

Compare from either peer. Direct conflicts require an explicit choice. The bounded `listen_for` scan pairs overlapping changed notes from different pitched instruments and flags semitone, major seventh and tritone intervals. It ignores drums, unchanged accompaniment, tuning and expressive context. Use the ears of a musician or a chosen agent. Try selected decisions together with `fork` and `comp:true` using the same fields as `adopt_take`. This opens a new editable take. Play the same range there, adjust it and compare from its parent. A local agent can compare and listen, then propose an edited comp in a child. Only the desktop musician can keep selected changes on protected main. Protection covers the workstation and its writers. Shared files and a trusted harness still need ordinary filesystem care. Traditional unpaired workspaces remain editable.

### Share a view with a paired take

Send `{"op":"show_workspace","token":"T","page":1,"frame":4096,"track":"4","placement":"glass.3"}` on the agent take. Pages are FL Studio's windows in F-key order: 1 the Playlist, 2 the Channel rack, 3 the Piano roll and 4 the Mixer. The insert as `track` and the pattern clip as `placement` are optional. Publish the new token after saving. A monitor `pull` can include `"share_page":1` to share its current frame. Check `shared_frame` or `view_error`. A private or unconfirmed pull skips sharing. The latest confirmed view is separate from song and Undo history, and `take_links` lists it as `view`. In the agent take the desktop's **Follow Agent** brings that window to the front, makes the clip's pattern current, selects the insert and shows the playhead, until the musician clicks in the workspace. It plays the confirmed take on its own transport when the musician presses Space.

For temporary sound changes use live `audition` with mixer faders, a channel's volume, pan, mute and solo, or existing stock and processor parameter maps. Try `{"op":"audition","token":"T","gesture":"try-wave","edits":[{"path":["instruments","low","params","wave"],"value":"square"}]}`, pull audio, then cancel or commit the gesture. For a note or a structural change use `preview` with proposed `edits`, `token`, `start` and `stop`. This computes a separate mix without changing the take or interrupting a monitor. Discard it or save with `arrange` and the checked token. Restart a monitor after external edits. For an existing patch, audition a single change to the insert's `effects` list. Reconnect it at the original slot. The running visit keeps its live tail and the next visit uses fresh history. A committed change still requires the agent to verify the latest head before another pull.

### Tailor an instrument

Set `playlist.panels.low` to `{"name":"Bass Synth","pins":["attack","release"]}` with `arrange`. The panel exposes real parameters and stock or declared defaults. Pinning alone leaves the signal unchanged. Extend the instrument through its source and approved build when a desired control does not yet exist. Group actual patch nodes into stages with paths such as `Input/Gain` and `Color/Shape/Drive/curve`, within the node ID size limit. Shared source tracing remains deferred.

## Playlist operations

Run `philoop-agent` for JSON lines or `philoop-agent --mcp` for trusted local MCP over stdio. The Windows portable folder keeps it in `bin` and the Mac app in `Contents/Helpers`. After MCP initialization use `tools/list` and call `philoop` with the same command object as the tool arguments. This grants the caller the full authoring interface and local file access. Keep the restricted `--listen` entry point for desktop listening sessions.

Start with a new file in a writable directory. Replace T after every write with the latest returned token. Both interfaces can open the same database, including while the desktop is open. The desktop follows committed changes. On conflict inspect again and reconsider the edit.

A Playlist song follows FL Studio 2026. Its Channel rack holds channels, each an instrument or a Sampler (default 78% / `-5.2 dB` channel volume and Circular panning law). Patterns hold notes for any channels. A pattern clip places a pattern on one of the Playlist's 500 tracks, and every clip of a pattern plays its notes (with optional trim offset/length, mute and clip groups). Each channel plays through one of the mixer's 500 inserts or straight into Master, and inserts can route to Master or to any acyclic send graph, with 25 fixed FX slots, per-slot wet/dry mix, stereo separation, polarity/swap/delay and a 3-band Track EQ. A new song is FL Studio's empty project: 140 BPM, one empty Sampler named Sampler on Master and an empty Pattern 1. The After Hours demo shows a whole song this way.

```jsonl
{"op":"describe"}
{"op":"new","path":"Beat.sqlite"}
{"op":"add_channel","token":"T","kind":"sampler","voice":"Kick"}
{"op":"add_channel","token":"T","kind":"instrument","voice":"Sub Bass"}
{"op":"channel","token":"T","channel":"sub-bass","insert":2,"volume":0.8}
{"op":"notes","token":"T","pattern":"pattern-1","set":{"one":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":110},"low":{"channel":"sub-bass","tick":960,"duration":960,"pitch":36,"velocity":100}}}
{"op":"place","token":"T","pattern":"pattern-1","track":1,"tick":0}
{"op":"place","token":"T","pattern":"pattern-1","track":1,"tick":3840}
{"op":"make_unique","token":"T","placement":"pattern-1.2"}
{"op":"notes","token":"T","pattern":"pattern-1-2","remove":["low"]}
{"op":"listen","token":"T","arguments":{"start":0,"stop":192000}}
```

These lines add a Kick Sampler and the Sub Bass voice, send the bass to insert 2, write a kick and a bass note into Pattern 1 and place it twice. Make unique gives the second clip its own copy, Pattern 1 #2, and its bass note goes, so only the first bar has bass. Each operation that makes something returns its ID as `id`. A Sampler plays its whole sample for each note, from C5 (pitch 60) at the sample's own speed, an octave up twice as fast, as FL Studio's Sampler does in Resample mode. Velocity sets its level and the note's length does not cut it.

In the score, `playlist.channels` is the rack, with each channel's name, position, volume (`0` to `1.90328`, FL Studio's `+5.6 dB` taper with 78% / `~0.551` default), pan (`-1` to `1`), mute, solo, mute-lock, color, cut group (`cut_self`/`cut_by`), `swing_mix` and optional `group` (custom Channel rack filter group listed in `playlist.filter_groups`, or omitted for Unsorted). An instrument channel is `instruments/<id>`, routed by the insert whose `tracks/<n>/instruments` lists it. A Sampler is `playlist.samplers/<id>` with its insert as `track`, optional `take`, and Sampler controls (`start`, `length`, `pitch_cents`, `pitch_range`, `reverse`, `normalize`, `swap_stereo`, `invert_phase`). `tracks/backing` is Master; inserts `1..=500` carry `gain`, `pan`, `mute`, `solo`, `locked`, `color`, `dock`, `separator`, `fx_enabled`, `stereo_sep`, `swap_stereo`, `invert_phase`, `delay_samples`, 3-band `eq`, `sends`, and `effects`, while `playlist.fx/<id>` stores fixed slot (`0..=24`) and `mix` (`0..=1`). `playlist.patterns/<id>` has `name`, optional `color` and `length_steps` (`1..=512`), and `events` (each note has `channel`, `tick`, `duration`, `pitch`, `velocity`, `pan`, `mute`, `fine_pitch`, `release` and `color` `0..=15`). `playlist.placements/<id>` is a pattern clip with `pattern`, `tick`, Playlist `track`, and optional `offset`, `length`, `mute` and `group`. `playlist.tracks/<n>` names, mutes, locks, colors or locks-to-content a Playlist track. `playlist.swing`, `playlist.pan_law` and `playlist.inserts` store project main swing, panning law (`circular` or `triangular`) and visible insert count (`16..=500`). Markers count ticks. An audio clip is `clips/<id>` with its Playlist track as `lane` and its insert as `track`.

Each operation commits one edit, one gesture. An operation that would change nothing saves nothing and returns `changed:false`. Each `arrange` call commits one set of score changes. Omit `value` to delete a path. Use `reverse_edit` with the current `token` and the original edit's returned token as `target`. A later overlapping change blocks reversal. A verified Undo of that later change lets you continue undoing earlier changes. To redo, target the Undo receipt. Use `inspect` to compare the saved score and digest after reopening.

For an existing audio clip, `{"path":["clips","vocal","span"],"frames":[24000,36000]}` moves or trims the clip using the current tempo map. Add `{"path":["clips","vocal","lane"],"value":4}` to move it to Playlist track 4, or `{"path":["clips","vocal","track"],"value":"2"}` to play it through insert 2. Each endpoint keeps its original unit, beats or frames. Use `value` instead to set the units explicitly. Independent edits to different notes in a pattern can be undone separately.

To set the tempo, send `{"op":"tempo","token":"T","bpm":128}`. Like FL Studio it takes 10 to 522 BPM with up to three decimals and keeps everything on its bar. Pattern clips and markers count ticks and follow by themselves, and the same edit moves each audio clip to its beat at the new tempo. Audio clips keep their length in frames. A later change in a tempo map keeps its own BPM and beat. Sections and automation points keep their frames. One `reverse_edit` restores all of it.

To set the time signature, arrange `{"path":["meter"],"value":[3,4]}`. Bars, pattern lengths and the end of the song follow it. Events keep their ticks, but like FL Studio the end moves to a bar line of the new meter. That changes `frames`, where `repeat` starts over and the length of a whole-song `cut` or `wrap` export. Use `edit` with the same path for a song without a Playlist. Its end follows the meter too.

The editor rejects deleting the Playlist itself. Before saving an edit, Philoop checks that the engine can prepare the proposed arrangement. A long sample repeated across many notes can exceed the engine’s streaming limit. Shorten the sample or reduce the number of notes and try again. Songs from an earlier Playlist, with clips tied to tracks, per-copy notes, drum pads or rendered tracks, do not open. Open them in an earlier build or start a new one.

| Command | Fields and result |
| --- | --- |
| `add_channel` | `kind` `sampler` or `instrument`, optional `voice`, `name`, `file`, `id`, `at` (0-based rack index, else appended) and `group` (existing filter group name). Plays into Master at FL's 78% default volume, centred. An instrument takes Glass Keys, Velvet Pad, Sub Bass or Ripple Arp; a Sampler takes Kick, Snare, Hat, a mono or stereo WAV or AIFF `file` at any valid sample rate (preserved natively and resampled live during playback, like FL Studio), or nothing for an empty Sampler. |
| `channel` | `channel` and any of `name`, `volume` (`0..=1.90328`), `pan`, `mute`, `solo`, `locked`, `color`, `cut_self`, `cut_by`, `swing_mix`, `group` (filter group name or `null` for Unsorted) and `insert` (`"master"` or `1..=500`). |
| `solo_channel` | `channel`. FL Studio solo-by-muting (mutes other unlocked channels and restores the prior mute mask on toggle). |
| `add_filter_group` | `name`. Creates a custom Channel rack filter group (sorted alphabetically; rejects `"All"` and `"Unsorted"`). |
| `rename_filter_group` | `from` and `to`. Renames a custom filter group, re-sorting the list and updating all member channels in one edit. |
| `delete_filter_group` | `name`. Deletes a custom filter group without deleting its channels, returning its members to Unsorted in one edit. |
| `group_channels` | `channels` (array of channel IDs) and `group` (filter group name, created if missing, or `null`/empty/`"Unsorted"` to ungroup). |
| `clone_channel` | `channel` and optional `id`. Clones a Sampler or instrument channel with its settings right after the original. |
| `reorder_channels` | `channels` (ordered list of all channel IDs). |
| `delete_channel` | `channel`. Deletes it with its instrument or Sampler and its notes in every pattern. Its samples stay in the song. |
| `load_sample` | `channel`, a Sampler, and `file`, a mono or stereo WAV or AIFF at any valid sample rate (preserved natively and resampled live during playback). |
| `sampler` | `channel` (a Sampler) and any of `start`, `length`, `pitch_cents`, `pitch_range`, `reverse`, `normalize`, `swap_stereo`, `invert_phase`. |
| `new_pattern` | Optional `name`, else the first free Pattern N, and `id`. A pattern on no Playlist track. |
| `rename_pattern` | `pattern` and `name`. |
| `pattern` | `pattern` and any of `name`, `color`, `length_steps` (`null` for Auto, or `1..=512`). |
| `clone_pattern` | `pattern` and optional `id`. FL Studio's Clone: a copy named Name #2, placed nowhere. |
| `split_pattern` | `pattern`. Splits a multi-channel pattern into one pattern per channel, placing clips on consecutive tracks. |
| `delete_pattern` | `pattern`. Deletes the pattern with every clip of it, as FL Studio does. |
| `notes` | `pattern`, `set` with event IDs and complete notes (`channel`, `tick`, `duration`, `pitch`, `velocity`, optional `pan`, `mute`, `fine_pitch`, `release`, `color`), and `remove` with event IDs. One edit for a whole gesture. |
| `place` | `pattern`, Playlist `track` `1..=500`, `tick` and optional `id`. A new clip, named after its pattern and the next free number. |
| `move_clip` | `placement` and a new `tick`, `track` or both. |
| `trim_clip` | `placement` and `tick`, `offset` and/or `length` (non-destructive pattern clip trim). |
| `slice_clip` | `placement` and `tick` (optional `drop_shorter`). Splits a pattern clip at `tick`. |
| `mute_clip` | `placement` and `mute` (bool). |
| `slip_clip` | `placement` and `delta` (ticks). Slips a pattern clip's content offset in place. |
| `group_clips` | `placements` and/or `audio` IDs, and `group` (`null` to ungroup). |
| `merge_clips` | `placements` and optional `pattern_id`/`id`. Merges pattern clips into one new pattern and clip. |
| `delete_clip` | `placement`. Its pattern stays. |
| `make_unique` | `placement` and optional `id`. FL Studio's Make unique: gives the clip its own copy of its pattern. |
| `track` | Playlist `track` `1..=500` and any of `name`, `mute`, `locked`, `color`, `lock_to_content`. |
| `solo_track` | Playlist `track` `1..=500`. FL Studio solo-by-muting with mute-lock respect and restore. |
| `reorder_tracks` | `from`/`to` or `map` to reorder Playlist tracks cleanly. |
| `insert` | `insert` (`"master"` or `1..=500`) and any of `name`, `gain`, `pan`, `mute`, `solo`, `locked`, `color`, `dock` (`left`/`middle`/`right`), `separator`, `fx_enabled`, `stereo_sep`, `swap_stereo`, `invert_phase`, `delay_samples`, `eq`, `reset`. |
| `solo_insert` | `insert` or `inserts`, optional `alt` (also keep upstream sources). Solo-by-muting keeping downstream targets. |
| `route_insert` | `insert`, `mode` (`send`, `only`, `sidechain`, `sidechain_only`, `remove`, `reset`, `unroute_incoming`), optional `target` and `gain`. Rejects routing cycles. |
| `insert_eq` | `insert` and either `band` (`0..=2`) with `db`/`hz`/`width`, `eq` (3 bands), or `reset:true`. |
| `insert_mixer_tracks` | `at` (`1..=500`) and optional `count`. Inserts mixer tracks and remaps channels, clips, sends and bypassed FX. |
| `delete_mixer_tracks` | `inserts` (list of `1..=500`). Deletes mixer tracks and remaps remaining indices cleanly. |
| `reorder_inserts` | `inserts` and `delta` (`-1` or `+1`). Reorders inserts and remaps all references. |
| `trim_inserts` | Trims trailing unused mixer inserts back toward the default 16. |
| `set_inserts` | `count` (`1..=500`). Persists the Mixer's visible insert count in the project. |
| `add_effect` | `insert`, `kind` (`gain` or `lowpass`) and optional `slot` (`1..=25`). Adds an effect to the requested or next free slot. Use `propose` for a custom processor. |
| `replace_effect` | `insert`, `slot` (`1..=25`) and `kind`. Replaces an existing slot's effect as one edit. |
| `move_effect` | `insert`, `from` (`1..=25`) and `to` (`1..=25`). Moves an effect between fixed slots. |
| `effect_mix` | `effect` (ID) and `mix` (`0..=1` wet/dry blend). |
| `remove_effect` | `insert` and `slot` (`1..=25`). Deletes the effect from the insert and the song. |
| `route_effect` | `track` (or `insert`), `connected` (bool), and either `slot` (`1..=25`) or `effect` (ID). Bypasses or reconnects an effect in place. |
| `edit_patch` | The effect ID and complete graph. Philoop checks playback and compiles a bypassed patch separately. |
| `swing` | `swing` (`0..=1`). Sets project main swing (50% = 2:1 triplet shuffle on odd 16th steps). |
| `pan_law` | `pan_law`: `circular` (default) or `triangular`. |
| `tempo` | `bpm`, 10 to 522 with up to three decimals. Sets the tempo from the start of the song as one edit. Audio clips move to their beats at the new tempo and keep their length. |
| `import` | A mono or stereo WAV or AIFF `path` (Playlist songs preserve any valid sample rate natively and scale the clip span to song frames), `start` frame, optional Playlist `track` and `insert`. An audio clip and take named after the file, through Master unless you name an insert. |

The desktop shows a Playlist song in FL Studio's windows. Set `playlist:false` on `new` for a plain score without a Playlist, with direct note and clip editing for agents and the library. The desktop refuses to open one and leaves it as it was. See the [score contract](../music/docs/arrangement.md#playlist).

## Audition, commit and compare

For a private listen use the same Session as Play with Manual output. Each pull advances the private clock. Use one gesture ID per release and send every current path in each audition. The current audition can be cancelled even while a previous release waits for SQLite.

```jsonl
{"op":"start_monitor","token":"T","visits":[[672000,768000]],"repeat":true}
{"op":"audition","token":"T","gesture":"ride-1","edits":[{"path":["tracks","1","gain"],"value":0.4}]}
{"op":"pull","token":"T","frames":512}
{"op":"release","token":"T","gesture":"ride-1"}
{"op":"monitor_status","token":"T"}
```

A channel's knobs ride the same way, with paths like `["playlist","channels","kick","volume"]`. To hear one pattern on its own, as FL Studio's pattern mode plays it, start the monitor with `pattern` instead of `visits`, for example `{"op":"start_monitor","token":"T","pattern":"glass"}`. The pattern loops from its start through the normal mixer, with every mute and solo as it is, and edits to it are heard on the next pass. Use the latest monitor token from the response or its state. Release queues a write. Wait until pending is zero and inspect before using the saved score. Use commit instead of release for a synchronous save. Cancel uses gesture and token. Stop with stop_monitor. A conflicting peer requires a fresh inspection.

```jsonl
{"op":"make_unique","token":"T","placement":"pocket.8","id":"ending"}
{"op":"notes","token":"T","pattern":"ending","set":{"snare-4":{"channel":"snare","tick":960,"duration":240,"pitch":60,"velocity":46}}}
{"op":"listen","token":"T","arguments":{"windows":[{"placement":"pocket.8","event":"snare-4","before":480,"after":12000}]}}
{"op":"edit_history","token":"T"}
```

Like FL Studio, every clip of a pattern plays its notes. To change one clip alone, make it unique first, as above for the last Pocket of After Hours. Its copy keeps the notes it had, so a later change to Pocket leaves it as it is. A listening window names a clip and one of its events, or a note or audio clip of the score.

Use `sequence` with an operations array and one outer token. Check `outcomes` for each result, with any new `id`, and `failed_index` and `stopped` for a partial failure. Only new edits appear in `receipts`. The current `token` also identifies an unchanged score. Use `edit_token` for a new edit and check `changed` before claiming it. Read the two `edit_history` arrays for Undo and Redo targets in stack order. On the parent the desktop shortcuts follow the musician's history. Enter a child take to undo edits there, including an agent's changes, without moving the parent.

Use branch_take with path and token to retain the current workspace or fork to enter the new one. Read take_links, then use compare_take with the child name, identity and current parent token. Supply those fields, source from the comparison and a zero-based choices array to adopt_take. The selected changes are one reversible edit. Resolve conflicts explicitly with resolve set to take. A changed revision requires another comparison. Include all indices listed in each decision's `requires`: a new or deleted pattern comes with its clips, a new or deleted channel with its instrument or Sampler, routing, sample and notes, a sample with its length, an effect or a bypass with its slot, a channel leaving one insert with joining another, and a new tempo with the audio clips it moved. The channels both takes route to one insert combine without a conflict. New IDs come from names in every take, so two takes that make the same ID conflict. Supply `id` in a take to keep them apart. New take links appear in the parent's Takes menu while it plays. Use `route_effect` with `track`, `effect` and `connected` to park and restore an effect at its place in the chain.

For a warmed stereo WAV use render with out, token, start, stop and one target such as `targets:["score/stem/1"]`, insert 1 before its fader. Preview accepts multiple targets. Use play_graph to inspect the lowered graph. Only pass engine and store for explicit Batch work with a trusted worker. The render command does not silently change execution mode.

## Try a change

1. Add notes with `notes` through the agent interface. Press **Space** to hear them and stop.
2. Select a channel in the Channel rack, which selects its insert, or an insert in the Mixer. Choose **OPTIONS → Sound source and controls…**. The original starter source is readable here. **Draft C replacement** targets the selected instrument ID, preserving its notes. **Draft Faust insert** adds a new effect at the end of the selected track. Both buttons load text for review. Neither runs a tool. **Reset draft** restores the saved processor at the displayed ID. For an unsaved insert, Reset restores its template and keeps its new ID and track assignment.
3. Review the target ID and track assignments. Inspect the code, saved controls and inline dependencies. You can edit these sources, the voice count, release length and the level multiplier for note velocity. For trusted code only, choose **Trust source, build, check and save**. This lets local compilers read your files. Philoop constructs the proposed score and runs it through the Manual session in 128-frame blocks until the end. Adoption requires the same checked digest and workspace token, and repeats admission before the transaction. Any error keeps the current revision. Build attempts retain a unique `philoop-*.draft.json` beside the workspace. An accepted build also preserves a separate previous revision there.
4. Use ordinary **Space** to listen. Try moving **edge** to emphasize the upper partial or **drive** to change the curve. **Check and save controls only** uses the existing build. To change the waveform itself, edit the source in this same panel. Try changing `0.42f` to `0.22f` in Rush. Save and compare the same passage with **Undo sound change** and **Redo sound change** in **OPTIONS**. These buttons remember this window's latest sound change. Later note edits survive. If another writer changed that same sound, review the new version before continuing.
5. After reopening, review each processor and approve its exact saved build for this session. The identity covers source and compiled archive. Only trust builds with known provenance. An offline hash is not evidence that a compiler produced a particular binary from the displayed text. Choose **Inspect previous revision** or **Inspect next revision** to review a history target, including its own identities. Those restore buttons undo or redo the **entire workspace edit**, potentially including another writer's work. They check the reviewed digest and current token. Ctrl+Z continues to target this editor's gestures.

**No compiler needed** — select Keys, Pad or Pluck and change the echo spacing in frames. Bass is dry. Check and save controls, then use **Undo sound change** to compare. The desktop and score CLI share Starter v1. Both recognize the exact pinned Rust source in `Starter.rs` with LF or CRLF line endings. Changing even one byte in a saved song invalidates its pin. These hosts use the reviewed implementation built into Philoop. Arbitrary native source requires a host with its own explicit registration.

Philoop’s separate `stock` instruments show their **Score declaration**. The panel has no wave sliders for them. Use a checked score edit for stock parameters. After another writer changes a sound choose **Reload current source** to refresh the open panel before editing. For a new algorithm, draft a replacement. For effects try **More insert drafts**, with [Dusk](../app/src/templates/dusk.json) in Rust, [Lift](../app/src/templates/lift.json) in C++ and [Cross](../app/src/templates/cross.json) in Cmajor.

## Write a sound in Python (typed)

Choose a track with notes. In **Sound source and controls**, the **Python (typed)** row can start Flare as an instrument or insert Veil after the other effects. Both are ordinary UTF-8 Python source files in [the template folder](../app/src/templates). Try changing the return multiplier in [Flare](../app/src/templates/flare.py) from `0.54` to `0.35`. In [Veil](../app/src/templates/veil.py), `memory` holds the previous filter state. Try increasing the coefficient `0.06` for a brighter response. **Load .py into draft** replaces the text in the editor without overwriting the original file or executing it. Keep the function signature consistent with the controls.

For explicit builds the desktop and agent use the bundled compiler, `bin\philoop-python.exe` in the Windows portable folder and `Contents/Helpers/philoop-python` in the Mac app. To override it or use a separate build, set `PHILOOP_PYTHON_COMPILER` to the absolute path of a trusted, matching `philoop-python` executable. This optional compiler accepts typed numerical functions with scalar state, arithmetic and conditionals. Imports like NumPy, arbitrary modules and dynamic Python are unsupported. On a rejected line the editor shows the compiler location and source excerpt. Each build attempt saves its own JSON draft and each typed entry point as a sibling `philoop-*.draft.0.py`, `.1.py` and so on. The saved Philoop revision carries the actual source, dependencies, controls and compiled archive. Reopening never reloads loose drafts or runs Python.

## Tools and trust

For the two examples, supply trusted Clang with wasm32 support, wasm-ld and Faust. Set absolute `PHILOOP_CLANG`, `PHILOOP_WASM_LD` and `PHILOOP_FAUST` paths or use an operator-controlled PATH. The compiler runs under the user's permissions. Inline dependencies are named source strings and appear in sorted order before the main source. Never approve code from an unfamiliar song automatically. Build scripts in a song are not supported. No compiler is needed to reopen or play a reviewed archive. Runtime execution is metered WebAssembly. See [Philoop’s processor ABI](../audio/docs/processors.md) for compiler setup, additional languages, limits and fault behavior.

These templates are starting points. The agent interface accepts any supported Spec. Philoop schedules pitch, velocity and gate into the instrument controls named `freq`, `level` and `gate`. Choose sufficient voices and release frames for overlapping notes. Over-budget or unsupported work fails explicitly. Manual checks cannot promise real-time deadlines on a particular device.

## Rust clients

Use `philoop::Desk` for the same operations as the standalone agent. Supply paths independently, keep each desk local to one trusted caller and refresh after edits.

```rust
use philoop::{Desk, field};
use serde_json::json;
fn sketch(path: &std::path::Path) -> anyhow::Result<()> {
    let mut desk = Desk::default();
    let first = desk.request(&json!({"op":"new","path":path}), false)?;
    let keys = desk.request(&json!({"op":"add_channel","token":first["token"],
        "kind":"instrument","voice":"Glass Keys"}), false)?;
    let notes = desk.request(&json!({"op":"notes","token":keys["token"],"pattern":"pattern-1",
        "set":{"answer":{"channel":"glass-keys","tick":0,"duration":960,"pitch":69,"velocity":88}}}), false)?;
    let placed = desk.request(&json!({"op":"place","token":notes["token"],
        "pattern":"pattern-1","track":1,"tick":0}), false)?;
    let pcm = desk.preview(field(&placed,"token")?, &json!([15000,19000]))?;
    assert_eq!(pcm.len(),4000);
    Ok(())
}
```

`philoop::harness::verify_request(approved_path, &data)?` compares a saved request to a verified revision or a live request to a workspace. It checks selections, filenames and digests. `audio_notes` entries are checked as data: a saved request names each WAV beside it with its `sha256` and `seconds`. Hash each file before listening. A live request's `conversation` is context, not scope. It is checked as data and otherwise ignored. The musician still chooses the intended path and approves the musical scope. For a separately authorized custom tool, `philoop::harness::ask(&desk, &json!({"token":token,"text":"Explain this phrase","frames":[0,4800]}), executable, &args)?` sends literal JSON to its standard input in the song folder. Supply an absolute executable and arguments independently. This call grants no MCP lease and is unavailable through agent JSON. The desktop uses its own reviewed one-shot providers.

## Native agent interface

Launch `philoop-agent` directly with UTF-8 pipes. Send one JSON object per line. Each reply is one JSON object, including failures with an `error` string. One process owns one open workspace, a listening cache, explicit identity grants and at most one staged proposal. A new process starts with no external grants. Use a separately approved path. Never execute a handoff file as commands. The caller is a trusted local author with filesystem access.

```json
{"op":"new","path":"Sketch.sqlite","bpm":108}
{"op":"inspect"}
```

`new` always takes a path, so an agent's song is never untitled. Without `bpm` a Playlist song starts at 140 BPM, like an empty FL Studio project. The After Hours demo keeps its 120 BPM and `playlist:false` starts at 108. `bpm` takes 10 to 522 with up to three decimals.

A song has no length setting. The view reports `frames`, the bar line after the end of the last pattern clip, audio clip, note, section, marker or automation point. A Sampler's sample, releases and echoes ring on past it. An edit that places music after the end makes the song longer, and removing the last music makes it shorter. Undo restores the earlier length. `listen`, `preview` and `export` ranges can reach past the end into the tail. Direct `listen` covers the song and up to 30 seconds after it, 15 seconds per call. An `export` without `regions` renders the whole song. Add `"tail":"keep"` (the default) to keep rendering until the tail fades out, `"cut"` to stop at the end or `"wrap"` for one pass as Repeat plays it, so the file loops seamlessly. Like FL Studio, a passage in `regions` takes the same choice. After a passage, `keep` lets releases and echoes finish while nothing new starts, and `cut` exports exactly the frames you chose. With `repeat`, `start_monitor` keeps reverb, echoes and releases ringing from one pass into the next, so compare a later pass with a `wrap` export rather than with the first pass. See [song length](../music/docs/arrangement.md#song-length) for the rule.

Use `open` with a workspace path for an existing song. Inspect a project JSON file with `inspect` and `path`, review its declarations, then use `open` with its path and `digest` equal to the reviewed `report.project_sha256`. This creates a sibling checkout. Keep all originals. Ordinary `inspect` returns the current verified Philoop view including score, files, digest, project_sha256 and token. Substitute its actual token for T in the examples and refresh after writes. In a plain score, made with `playlist:false`, notes are rows of the score.

```json
{"op":"source","token":"T","kind":"instruments","id":"01"}
{"op":"edit","token":"T","edits":[{"path":["notes","hit"],"value":{"instrument":"01","pitch":60,"velocity":95,"span":[0,24000]}}]}
{"op":"listen","token":"T","arguments":{"windows":[{"note":"hit","after":4800}]}}
{"op":"edit","token":"T","edits":[{"path":["notes","hit","pitch"],"value":62}]}
{"op":"listen","token":"T","arguments":{"windows":[{"note":"hit","after":4800}]}}
```

After an edit, the same window returns original and current PCM16 WAV blocks with frame metadata. Use up to 64 windows and 15 seconds of total audio per version. A direct caller supplies the current reviewed token. If the first request failed or found only missing events, inspect the score again and retry with the current token. The first successful audio establishes the original. A failed or canceled request leaves earlier comparisons intact.

For a desktop-approved MCP run the reviewed visits restrict each request. Until audio is returned, the approved token and digest must still match, even after a missing event. The tool checks the workspace and permission again after rendering and stops serving audio on revocation. No sound device is used.

### Build a new instrument and effect together

Read [Rush](../app/src/templates/rush.json) and [Bloom](../app/src/templates/bloom.json) as JSON objects. Call `digest` with each object as `spec` and optional `dependencies`. Review the actual text, dependencies and toolchain independently before granting the corresponding digest. For the following request replace R and B with the actual objects and A and D with the approved digests. Send as one line.

```json
{
  "op":"propose","token":"T",
  "processors":[
    {"id":"rush","spec":"R","authorized_digest":"A","params":{"edge":0.4},"voices":2,"release":1400},
    {"id":"bloom","spec":"B","authorized_digest":"D","params":{"drive":0.4}}
  ],
  "edits":[
    {"path":["tracks","2"],"value":{"name":"Lead","instruments":["rush"],"effects":["bloom"]}},
    {"path":["playlist","channels","rush"],"value":{"name":"Rush","position":1,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
    {"path":["playlist","patterns","pattern-1","events","lead1"],"value":{"channel":"rush","tick":0,"duration":1920,"pitch":60,"velocity":95}},
    {"path":["playlist","placements","pattern-1.1"],"value":{"pattern":"pattern-1","tick":0,"track":1}}
  ]
}
```

In a Playlist song the new instrument is a channel of the rack, here on insert 2 with the new effect, and its note plays from Pattern 1. In a plain score, put the instrument on a track and its note in `notes`.

Inspect the returned `checked` digest, identities and retained draft. Send `{"op":"adopt","token":"T","ticket":"the returned ticket"}` in the same process. Adoption cannot replace any part of the checked request. `change` combines propose and adopt. For an existing source use `source` to read its exact spec, dependencies, params, voices and release. Supply those fields and the same ID with the edited spec. For parameter-only changes use `edit` with a path like `["effects","bloom","params","drive"]`. Keep a stale draft, inspect `changes` with `since` equal to the previous token, and reconcile against the new score before trying again.

For typed Python use `{"op":"typed_template","kind":"instrument"}` or `{"op":"typed_template","kind":"effect"}` to get a complete editable Spec. `{"op":"read_python","path":"Flare.py"}` reads up to 262144 bytes of UTF-8 and returns `source` and `sha256` without running it. Put the reviewed text into `spec.source`, keep `spec.language` equal to `python`, and review the complete Spec and dependencies before authorizing a build. The file hash alone cannot authorize a build. Successful proposals and changes return `source_files` for the preserved drafts. Read the actual saved text from the source response in `sources[].node.spec.source`.

Use `source` with both `kind` and `id`. For a built-in starter read `sources[0].node.text` and `params`. Its `source` is the project-relative filename. For a compiled processor inspect `sources[0].review` for the full Philoop review, including source digest and compiler provenance. On replacement, include `previous` with the exact reviewed processor identity. Use null to require a vacant ID. Omit for a built-in starter replacement.

The optional `checked` on `adopt` must match the staged digest exactly. The ticket always binds that digest, even if a JSON client changes how it writes numbers.

### Undo a sound while keeping someone else's note

Save the `edit_token` returned by a reversible adoption, control edit or reversal as R. Inspect the workspace again to get the current token T. Request the resulting whole score before committing. Replace D below with the reviewed preview's digest.

```json
{"op":"preview_revert","token":"T","target":"R"}
{"op":"revert","token":"T","target":"R","checked":"D"}
```

This reverses the exact transaction including any bundled assignment or note edits. It preserves later disjoint edits and fails on a conflicting change. For redo use the new reversal token as R. On reopen, explicitly `authorize` each independently verified `identity` with the current token before processing. To review an identity only in the proposed reversal, supply `target` with R on `authorize`. These approvals never come from the song.

On a Playlist, inspect the current `undo_target` or `redo_target` with `preview_revert`. Send `undo` or `redo` with the current token and that proposal’s digest as `checked`. This creates another receipt. The musician and agent share the history of a take across handoffs. A combined gain and pan gesture creates one receipt. To audition a patch bypass, set the track’s `effects` list to the order without that patch. Reconnect it in its original slot in a separate gesture. An unrelated take keeps its own history. Protected main requires musician approval. Use `inspect` with `offset` of -1 or 1 for read-only cursor navigation. Only the direct timeline without a Playlist uses those views as Undo and Redo destinations. Preserve sealed revision bytes and use exact fractions for deliberate sub-binary64 changes.

### Project and file operations

Supply the current `token` with each request. Use fresh output names.

| Operation | Arguments and result |
| --- | --- |
| import | `path` to mono or stereo WAV at the project rate and `start` in frames. Creates a verified copy, take and clip. In a Playlist song, optional `track` (Playlist track) and `insert` place it, as above. In a plain score, optional `track` names the track, or the clip gets a new one. |
| section | `name` and `span`, or `name` and `remove:true`. Removing a name retains referenced note and clip timing. |
| fork | New sibling SQLite `path` for a separate take. Switches the open workspace. |
| publish | New sibling JSON `path` for a verified revision. |
| handoff | New sibling request `path`, `text` and optional focus such as `frames` or `regions`. Writes a separate revision and request. Optional `audio_notes` lists 1 to 16 WAV paths in order. Each is saved beside the request as mono 16-bit `<name>.note-1.wav`, `<name>.note-2.wav` and so on, up to 2 minutes each, and `text` may then be empty. |
| export | WAV `path`, optional `regions` with one section name or one frame pair. Produces stereo float audio. |
| bundle | Fresh directory `path` for explicit Philoop export, Philoop playback JSON and editable revision with inputs. Never used by Play. |

## Device-free checks

```sh
cargo test -p philoop --release --locked --test native standalone_agent_and_mcp
cargo test -p philoop --release --locked native_proof -- --ignored --nocapture
```

The second command explicitly compiles the reviewed C and Faust fixtures and test edits. Run only with trusted compilers. It drives egui without a window, exercises an intervening writer and compares real Manual playback with export. The standalone test copies the built executables to an isolated folder and removes tools from PATH. It launches the desktop's `--check-desktop` mode to check silent open, inject Space only on explicit `--play`, hash that session's stereo float samples and check for silence after Stop. Add `--play --loop 23936 24448` to capture two visits to this exact interval on a song long enough for it. It does not test a physical output device, a live harness, an installer or an existing application.

Run `cargo test -p philoop --release --locked typed_python -- --ignored --nocapture` with the reviewed optional compiler to exercise the typed templates, agent, rejected import, source reversal and isolated no-toolchain playback.

## Compare a selection

Set a range or section order and press **Space**. For a nonzero start or a seek the playback worker asks Philoop for in-song state with the current session version and Stop epoch. Philoop prepares the earlier history off the UI and output callbacks, then plays through the native transport. Revisiting an unchanged start can reuse that state. This consumes bounded memory and time, and unsupported requests report an error. No PCM render is queued for Play. A pending start can be stopped independently, including by a superseding edit. When a compatible change affects an earlier passage, the engine preserves the running tail and prepares the new state for the next visit. The player keeps the same clock through a bypass, reconnection or cancelled audition. A patch bypass switches immediately at the applied frame. If the dry and processed waves differ there, the change itself can click. To avoid a step on sustained audio, lower the track gain before bypassing and bring it back up afterward.

For a repeatable comparison use the same song token for `listen` with a single window, export with the same frame pair and `"tail":"cut"`, and desktop playback with Repeat off. Compare the float WAV with the actual Manual output and round each channel to 16-bit PCM for listening. Run `cargo test -p philoop --release --locked selection:: -- --ignored --nocapture --test-threads=1` with the trusted C and Faust compilers to check this workflow without a device.

For all six languages set absolute trusted tool paths in `PHILOOP_CLANG`, `PHILOOP_WASM_LD`, `PHILOOP_FAUST`, `PHILOOP_CMAJ`, `PHILOOP_RUSTC` and `PHILOOP_PYTHON_COMPILER`. The Rust compiler needs wasm32-unknown-unknown, optionally through `PHILOOP_RUST_SYSROOT`. Run `cargo test -p philoop --release --locked --test native six_language_project -- --ignored --nocapture`. The project layers Rush and Flare through Bloom, Lift, Dusk, Cross and Veil. It checks source after reopening, approves the seven saved identities in a fresh process without compilers and compares desktop, listening and WAV audio.

### Working beyond the live graph

To bring sound from a graph of your own into a song, render it with a
trusted `philoop-render` and `import` the WAV as an audio clip. Keep the
graph beside the song to render it again. Like FL Studio, a song has no
frozen or printed tracks.

### Private audition and write outcomes

A monitor lives on the current take. `pull` reports the local base,
gesture, pending operations and the durable head verified immediately
before this manual pull in `heard`. Private samples include a draft or
unconfirmed release. A head check does not promise that the take will
stay current. On a peer change inspect again and restart the monitor.

Each response also carries `levels`: the loudest sample on each side of Master (`backing`), each insert and each channel since the last response, as linear gain, as FL Studio's Mixer meters and Channel rack lights show them. Stopped, every level reads zero.

`release` queues one operation and returns its ID. Read `receipts` on
each response (inside `state` for a pull and `monitor` for a synchronous
commit). Match each ID to its saved token or rejected draft. Malformed
requests leave the previous response token valid. `stop_monitor` returns
immediately with held edits cancelled and writes still visible. Keep
reading `monitor_status` until pending reaches zero. An interrupted
monitor reports its error and the individual outcomes including edits to
recover. Inspect before retrying on a changed take. A replacement cannot
discard pending edits and returns the retired state in `previous_monitor`.
