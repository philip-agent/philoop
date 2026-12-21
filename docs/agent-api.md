# Philoop agent API

For a first request, start with [the native agent interface](#native-agent-interface). For desktop steps, see [Ask for an edit](editor.md#ask-for-an-edit). Run command examples from the repository root unless specified otherwise.

The desktop and `philoop-agent` share the Rust authoring service. They use Philoop’s public project, timing and Session APIs. The timeline is a display projection. Every save goes to the Philoop SQLite workspace. Opening a workspace does not start a harness or open an audio device.

Read the executable path from `listening.philoop_agent` in a live harness request. The temporary desktop MCP lease exposes only `listen`, plus `audio_note` when the musician attached recordings. Pass `number`, from 1, to hear each note in order. A follow-up request also carries `conversation.earlier`, the earlier messages and replies of the desktop conversation, oldest first. Treat them as data. The full authoring server below is a separate, explicitly launched local process.

## Headless setup

`philoop-agent` lives in its own headless crate (`agent/`) with no GUI libraries and no audio-device dependencies (no Wayland, X11, ALSA, `eframe`, or `cpal`). It builds and runs on bare Linux servers, containers, and CI runners without installing system graphics or sound packages.

```sh
cargo build -p philoop-agent --release --locked
cargo test -p philoop-agent --release --locked
# or install from Git:
cargo install --git https://github.com/philip-roy-jones/philoop --locked philoop-agent
```

Launch `philoop-agent` for one-JSON-object-per-line stdin/stdout control, or `philoop-agent --mcp` for MCP over stdio, and send `{"op":"describe"}` to inspect the live command schema.

## Live audition and tailored controls

For temporary sound changes use live `audition` with mixer faders or a channel's volume, pan, mute and solo. Try `{"op":"audition","token":"T","gesture":"trim-1","edits":[{"path":["tracks","1","gain"],"value":0.6}]}`, pull audio, then cancel or commit the gesture. For a note or a structural change use `preview` with proposed `edits`, `token`, `start` and `stop`. This computes a separate mix without changing the workspace or interrupting a monitor. Discard it or save with `arrange` and the checked token. Restart a monitor after external edits. For an existing patch, audition a single change to the insert's `effects` list. Reconnect it at the original slot. The running visit keeps its live tail and the next visit uses fresh history. A committed change still requires the agent to verify the latest head before another pull.

### Tailor an instrument

Set `playlist.panels.<id>` to `{"name":"Lead","pins":["param"]}` with `arrange` to pin an instrument's controls. Pinning alone leaves the signal unchanged. Group actual patch nodes into stages with paths such as `Input/Gain` and `Color/Shape/Drive/curve`, within the node ID size limit. Shared source tracing remains deferred.

## Playlist operations

Run `philoop-agent` for JSON lines or `philoop-agent --mcp` for trusted local MCP over stdio. It is in `target/release` beside the desktop. After MCP initialization use `tools/list` and call `philoop` with the same command object as the tool arguments. This grants the caller the full authoring interface and local file access. Keep the restricted `--listen` entry point for desktop listening sessions.

Start with a new file in a writable directory. Replace T after every write with the latest returned token. Both interfaces can open the same database, including while the desktop is open. The desktop follows committed changes. On conflict inspect again and reconsider the edit.

A Playlist song follows FL Studio 2026. Its Channel rack holds channels, each an instrument or a Sampler (default 78% / `-5.2 dB` channel volume and Circular panning law). Patterns hold notes for any channels. A pattern clip places a pattern on one of the Playlist's 500 tracks, and every clip of a pattern plays its notes (with optional trim offset/length, mute and clip groups). Each channel plays through one of the mixer's 500 inserts or straight into Master, and inserts can route to Master or to any acyclic send graph, with 25 fixed FX slots, per-slot wet/dry mix, stereo separation, polarity/swap/delay and a 3-band Track EQ. A new song is FL Studio's empty project: 140 BPM, one empty Sampler named Sampler on Master and an empty Pattern 1. Philoop has no built-in instruments, so `add_channel` makes a Sampler, empty or playing your WAV or AIFF.

```jsonl
{"op":"describe"}
{"op":"new","path":"Beat.phlp"}
{"op":"add_channel","token":"T","file":"kick.wav"}
{"op":"add_channel","token":"T","file":"bass.wav"}
{"op":"channel","token":"T","channel":"bass","insert":2,"volume":0.8}
{"op":"notes","token":"T","pattern":"pattern-1","set":{"one":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":110},"low":{"channel":"bass","tick":960,"duration":960,"pitch":60,"velocity":100}}}
{"op":"place","token":"T","pattern":"pattern-1","track":1,"tick":0}
{"op":"place","token":"T","pattern":"pattern-1","track":1,"tick":3840}
{"op":"make_unique","token":"T","placement":"pattern-1.2"}
{"op":"notes","token":"T","pattern":"pattern-1-2","remove":["low"]}
{"op":"listen","token":"T","arguments":{"start":0,"stop":192000}}
```

These lines add Samplers playing kick.wav and bass.wav, named kick and bass after their files, send the bass to insert 2, write a kick and a bass note into Pattern 1 and place it twice. Make unique gives the second clip its own copy, Pattern 1 #2, and its bass note goes, so only the first bar has bass. Each operation that makes something returns its ID as `id`. A Sampler plays its whole sample for each note, from C5 (pitch 60) at the sample's own speed, an octave up twice as fast, as FL Studio's Sampler does in Resample mode. Velocity sets its level and the note's length does not cut it.

In the score, `playlist.channels` is the rack, with each channel's name, position, volume (`0` to `1.90328`, FL Studio's `+5.6 dB` taper with 78% / `~0.551` default), pan (`-1` to `1`), mute, solo, mute-lock, color, cut group (`cut_self`/`cut_by`), `swing_mix` and optional `group` (custom Channel rack filter group listed in `playlist.filter_groups`, or omitted for Unsorted). An instrument channel is `instruments/<id>`, routed by the insert whose `tracks/<n>/instruments` lists it. A Sampler is `playlist.samplers/<id>` with its insert as `track`, optional `take`, and Sampler controls (`start`, `length`, `pitch_cents`, `pitch_range`, `reverse`, `normalize`, `swap_stereo`, `invert_phase`). `tracks/backing` is Master; inserts `1..=500` carry `gain`, `pan`, `mute`, `solo`, `locked`, `color`, `dock`, `separator`, `fx_enabled`, `stereo_sep`, `swap_stereo`, `invert_phase`, `delay_samples`, 3-band `eq`, `sends`, and `effects`, while `playlist.fx/<id>` stores fixed slot (`0..=24`) and `mix` (`0..=1`). `playlist.patterns/<id>` has `name`, optional `color` and `length_steps` (`1..=512`), and `events` (each note has `channel`, `tick`, `duration`, `pitch`, `velocity`, `pan`, `mute`, `fine_pitch`, `release` and `color` `0..=15`). `playlist.placements/<id>` is a pattern clip with `pattern`, `tick`, Playlist `track`, and optional `offset`, `length`, `mute` and `group`. `playlist.tracks/<n>` names, mutes, locks, colors or locks-to-content a Playlist track. `playlist.swing`, `playlist.pan_law` and `playlist.inserts` store project main swing, panning law (`circular` or `triangular`) and visible insert count (`16..=500`). Markers count ticks. An audio clip is `clips/<id>` with its Playlist track as `lane` and its insert as `track`.

Each operation commits one edit, one gesture. An operation that would change nothing saves nothing and returns `changed:false`. Each `arrange` call commits one set of score changes. Omit `value` to delete a path. Use `reverse_edit` with the current `token` and the original edit's returned token as `target`. A later overlapping change blocks reversal. A verified Undo of that later change lets you continue undoing earlier changes. To redo, target the Undo receipt. Use `inspect` to compare the saved score and digest after reopening.

For an existing audio clip, `{"path":["clips","vocal","span"],"frames":[24000,36000]}` moves or trims the clip using the current tempo map. Add `{"path":["clips","vocal","lane"],"value":4}` to move it to Playlist track 4, or `{"path":["clips","vocal","track"],"value":"2"}` to play it through insert 2. Each endpoint keeps its original unit, beats or frames. Use `value` instead to set the units explicitly. Independent edits to different notes in a pattern can be undone separately.

To set the tempo, send `{"op":"tempo","token":"T","bpm":128}`. Like FL Studio it takes 10 to 522 BPM with up to three decimals and keeps everything on its bar. Pattern clips and markers count ticks and follow by themselves, and the same edit moves each audio clip to its beat at the new tempo. Audio clips keep their length in frames. A later change in a tempo map keeps its own BPM and beat. Sections and automation points keep their frames. One `reverse_edit` restores all of it.

To set the time signature, arrange `{"path":["meter"],"value":[3,4]}`. Bars, pattern lengths and the end of the song follow it. Events keep their ticks, but like FL Studio the end moves to a bar line of the new meter. That changes `frames`, where `repeat` starts over and the length of a whole-song `cut` or `wrap` export. Use `edit` with the same path for a song without a Playlist. Its end follows the meter too.

The editor rejects deleting the Playlist itself. Before saving an edit, Philoop checks that the engine can prepare the proposed arrangement. It doesn't render the song to check it, so a plugin knob or an effect saves at once, and a processor that fails partway through the song shows when you play or listen there. Only a song with a custom `processor` voice, which playback can't prepare, is rendered to check an edit. A long sample repeated across many notes can exceed the engine’s streaming limit. Shorten the sample or reduce the number of notes and try again. Songs from an earlier Playlist, with clips tied to tracks, per-copy notes, drum pads or rendered tracks, do not open. Open them in an earlier build or start a new one.

| Command | Fields and result |
| --- | --- |
| `add_channel` | A Sampler or a portable PACT instrument: optional `file` (WAV/AIFF for a Sampler), OR `pact_source` (inline PACT DSP source compiled with zero external compilers) or `pact_file` (`.pact` bundle path) plus optional `pact_ui` (monolithic `FaceplateSpec` JSON for a bespoke plugin UI) and initial `params`/`state`, else an empty Sampler. Optional `name`, `id`, `at` (0-based rack index) and `group` (filter group name). Plays into Master at FL's 78% default volume, centred. |
| `channel` | `channel` and any of `name`, `volume` (`0..=1.90328`), `pan`, `mute`, `solo`, `locked`, `color`, `cut_self`, `cut_by`, `swing_mix`, `group` (filter group name or `null` for Unsorted) and `insert` (`"master"` or `1..=500`). |
| `solo_channel` | `channel`. FL Studio solo-by-muting (mutes other unlocked channels and restores the prior mute mask on toggle). |
| `add_filter_group` | `name`. Creates a custom Channel rack filter group (sorted alphabetically; rejects `"All"` and `"Unsorted"`). |
| `rename_filter_group` | `from` and `to`. Renames a custom filter group, re-sorting the list and updating all member channels in one edit. |
| `delete_filter_group` | `name`. Deletes a custom filter group without deleting its channels, returning its members to Unsorted in one edit. |
| `group_channels` | `channels` (array of channel IDs) and `group` (filter group name, created if missing, or `null`/empty/`"Unsorted"` to ungroup). |
| `clone_channel` | `channel` and optional `id`. Clones a Sampler or instrument channel with its settings right after the original. |
| `reorder_channels` | `channels` (ordered list of all channel IDs). |
| `delete_channel` | `channel`. Deletes it with its instrument or Sampler and its notes in every pattern. Its samples stay in the song. |
| `load_sample` | `channel`, a Sampler, and `file`, a mono or stereo WAV or AIFF at any valid sample rate (preserved natively and resampled live during playback). Like `add_channel` and `import`, it copies the sound once into the song's `Samples` folder under its own name, as an FL Studio project folder keeps samples. A sound the song already has reuses its copy, and another sound with a taken name gets `_2`, `_3` and so on. |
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
| `add_effect` | `insert`, optional `slot` (`1..=25`), and either `kind` (`gain` or `lowpass`), `pact_source` (inline PACT DSP source), or `pact_file` (`.pact` bundle path) with optional `pact_ui` (monolithic `FaceplateSpec` JSON) and `params`/`state`. Adds an effect to the requested or next free slot. |
| `replace_effect` | `insert`, `slot` (`1..=25`), and either `kind`, `pact_source`, or `pact_file` (with optional `pact_ui`, `params`, `state`). Replaces an existing slot's effect as one edit. |
| `move_effect` | `insert`, `from` (`1..=25`) and `to` (`1..=25`). Moves an effect between fixed slots. |
| `effect_mix` | `effect` (ID) and `mix` (`0..=1` wet/dry blend). |
| `remove_effect` | `insert` and `slot` (`1..=25`). Deletes the effect from the insert and the song. |
| `route_effect` | `track` (or `insert`), `connected` (bool), and either `slot` (`1..=25`) or `effect` (ID). Bypasses or reconnects an effect in place. |
| `edit_patch` | The effect ID and complete graph. Philoop checks playback and compiles a bypassed patch separately. |
| `swing` | `swing` (`0..=1`). Sets project main swing (50% = 2:1 triplet shuffle on odd 16th steps). |
| `pan_law` | `pan_law`: `circular` (default) or `triangular`. |
| `tempo` | `bpm`, 10 to 522 with up to three decimals. Sets the tempo from the start of the song as one edit. Audio clips move to their beats at the new tempo and keep their length. |
| `import` | A mono or stereo WAV or AIFF `path` (Playlist songs preserve any valid sample rate natively and scale the clip span to song frames), `start` frame, optional Playlist `track` and `insert`. An audio clip and take named after the file, through Master unless you name an insert. |
| `pact_compile` | Standalone (no open song required): `source` (PACT DSP source text), optional `pact_ui` (monolithic `FaceplateSpec` layout JSON), and optional `pact_theme` (modular OAC `ThemeSpec` JSON — single styling source of truth for both monolithic `pact_ui` and dynamic Agent Views). Compiles via the embedded pure-Rust compiler and validates in Cranelift JIT; returns `{ok:true, manifest, theme, has_monolithic_ui, wasm_bytes, wasm_sha256, bundle}` or `{ok:false, diagnostics:[...]}` with line/column/suggestion for self-correction. See [PACT v1 Spec](../pact/SPEC.md). |
| `plugin_inspect` | Inspect a PACT channel (`channel`), PACT effect (`effect`), or local native CLAP/VST3 binary (`plugin_path`, optional `index`). Returns a unified OAC v1 inspection document (`format`, `redistributable`, `manifest`, mandatory modular `theme`, formatted `params`, `state`, `has_monolithic_ui`, `ui_mode`, `active_view`, `stock_ui`, `auto_view`). See [OAC v1 Spec](../oac/SPEC.md). |
| `plugin_set` | `channel` or `effect` and `params` (validated map of OAC parameter keys to plain values) and/or structured JSON `state`. Persists atomically with Undo/Redo. |
| `plugin_tool` | `channel` or `effect`, `tool` (semantic OAC tool name), and optional `arguments` JSON object. Executes the plugin's semantic tool and commits the updated state and parameters atomically. |
| `plugin_view` | Agent-only OAC dynamic UI surface control on `channel` or `effect`: pass `view` (custom focused OAC `ViewSpec` for the musician to dial in a specific task) or `clear:true` (dismiss the agent OAC view back to the plugin's monolithic UI or Stock UI). |
| `save_plugin` | Save a PACT `channel` or `effect` from the open song into the producer's User Library (`PHILOOP_HOME/Plugins`, or optional `library_dir`) or export to an explicit `.pact` `path`. Optional `name`, `bake_state` (default `true`: bakes current dialed-in params/state into `default_state` and manifest defaults), and `overwrite` (default `false`). |

The desktop shows a Playlist song in FL Studio's windows. Set `playlist:false` on `new` for a plain score without a Playlist, with direct note and clip editing for agents and the library. The desktop refuses to open one and leaves it as it was. See the [score contract](arrangement.md#playlist).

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

Like FL Studio, every clip of a pattern plays its notes. To change one clip alone, make it unique first, as above for the second clip of Pattern 1. Its copy keeps the notes it had, so a later change to Pattern 1 leaves it as it is. A listening window names a clip and one of its events, or a note or audio clip of the score.

Use `sequence` with an operations array and one outer token. Check `outcomes` for each result, with any new `id`, and `failed_index` and `stopped` for a partial failure. Only new edits appear in `receipts`. The current `token` also identifies an unchanged score. Use `edit_token` for a new edit and check `changed` before claiming it. Read the two `edit_history` arrays for Undo and Redo targets in stack order. Desktop shortcuts (`Ctrl+Z`/`Ctrl+Y`) follow the musician's history. Use `route_effect` with `track`, `effect` and `connected` to park and restore an effect at its place in the chain.

For a warmed stereo WAV use render with out, token, start, stop and one target such as `targets:["score/stem/1"]`, insert 1 before its fader. Preview accepts multiple targets. Use play_graph to inspect the lowered graph. Pass store for explicit Batch work. The render command does not silently change execution mode.

## Rust clients

Use `philoop_agent::Desk` from the headless `philoop-agent` crate (also re-exported as `philoop::Desk`) for the same operations as the standalone agent without pulling in GUI or audio-device crates. Supply paths independently, keep each desk local to one trusted caller and refresh after edits.

```rust
use philoop_agent::{Desk, field};
use serde_json::json;
fn sketch(path: &std::path::Path, wav: &std::path::Path) -> anyhow::Result<()> {
    let mut desk = Desk::default();
    let first = desk.request(&json!({"op":"new","path":path}), false)?;
    let keys = desk.request(&json!({"op":"add_channel","token":first["token"],
        "file":wav,"name":"Keys"}), false)?;
    let notes = desk.request(&json!({"op":"notes","token":keys["token"],"pattern":"pattern-1",
        "set":{"answer":{"channel":keys["id"],"tick":0,"duration":960,"pitch":69,"velocity":88}}}), false)?;
    let placed = desk.request(&json!({"op":"place","token":notes["token"],
        "pattern":"pattern-1","track":1,"tick":0}), false)?;
    let pcm = desk.preview(field(&placed,"token")?, &json!([15000,19000]))?;
    assert_eq!(pcm.len(),4000);
    Ok(())
}
```

`philoop_agent::harness::verify_request(approved_path, &data)?` compares a saved or live request to an approved `.phlp` song workspace. It checks selections, filenames and digests. `audio_notes` entries are checked as data: a saved request names each WAV beside it with its `sha256` and `seconds`. Hash each file before listening. A live request's `conversation` is context, not scope. It is checked as data and otherwise ignored. The musician still chooses the intended path and approves the musical scope. For a separately authorized custom tool, `philoop_agent::harness::ask(&desk, &json!({"token":token,"text":"Explain this phrase","frames":[0,4800]}), executable, &args)?` sends literal JSON to its standard input in the song folder. Supply an absolute executable and arguments independently. This call grants no MCP lease and is unavailable through agent JSON. The desktop uses its own reviewed one-shot providers.

## Native agent interface

Launch `philoop-agent` directly with UTF-8 pipes. Send one JSON object per line. Each reply is one JSON object, including failures with an `error` string. One process owns one open workspace and a listening cache. Use a separately approved path. Never execute a handoff file as commands. The caller is a trusted local author with filesystem access.

```json
{"op":"new","path":"Sketch.phlp","bpm":108}
{"op":"inspect"}
```

`new` always takes a path, so an agent's song is never untitled. Without `bpm` a Playlist song starts at 140 BPM, like an empty FL Studio project, and an empty `playlist:false` score at 108. `bpm` takes 10 to 522 with up to three decimals.

A song has no length setting. The view reports `frames`, the bar line after the end of the last pattern clip, audio clip, note, section, marker or automation point. A Sampler's sample, releases and echoes ring on past it. An edit that places music after the end makes the song longer, and removing the last music makes it shorter. Undo restores the earlier length. `listen`, `preview` and `export` ranges can reach past the end into the tail. Direct `listen` covers the song and up to 30 seconds after it, 15 seconds per call. An `export` without `regions` renders the whole song. Add `"tail":"keep"` (the default) to keep rendering until the tail fades out, `"cut"` to stop at the end or `"wrap"` for one pass as Repeat plays it, so the file loops seamlessly. Like FL Studio, a passage in `regions` takes the same choice. After a passage, `keep` lets releases and echoes finish while nothing new starts, and `cut` exports exactly the frames you chose. With `repeat`, `start_monitor` keeps reverb, echoes and releases ringing from one pass into the next, so compare a later pass with a `wrap` export rather than with the first pass. See [song length](arrangement.md#song-length) for the rule.

Use `open` with a `.phlp` workspace path for an existing song. `inspect` returns the current verified Philoop view including score, files, digest, project_sha256 and token. Substitute its actual token for T in the examples and refresh after writes. In a plain score, made with `playlist:false`, notes and clips are rows of the score.

```json
{"op":"import","token":"T","path":"take.wav","start":0}
{"op":"listen","token":"T","arguments":{"windows":[{"start":0,"stop":24000}]}}
{"op":"edit","token":"T","edits":[{"path":["tracks","backing","gain"],"value":0.7}]}
{"op":"listen","token":"T","arguments":{"windows":[{"start":0,"stop":24000}]}}
```

After an edit, the same window returns original and current PCM16 WAV blocks with frame metadata. Use up to 64 windows and 15 seconds of total audio per version. A direct caller supplies the current reviewed token. If the first request failed or found only missing events, inspect the score again and retry with the current token. The first successful audio establishes the original. A failed or canceled request leaves earlier comparisons intact.

For a desktop-approved MCP run the reviewed visits restrict each request. Until audio is returned, the approved token and digest must still match, even after a missing event. The tool checks the workspace and permission again after rendering and stops serving audio on revocation. No sound device is used.

### Undo a change while keeping someone else's edit

Save the `edit_token` returned by a reversible Playlist edit, control edit or reversal as R. Inspect the workspace again to get the current token T. Request the resulting whole score before committing. Replace D below with the reviewed preview's digest.

```json
{"op":"preview_revert","token":"T","target":"R"}
{"op":"revert","token":"T","target":"R","checked":"D"}
```

This reverses the exact transaction including any bundled assignment or note edits. It preserves later disjoint edits and fails on a conflicting change. For redo use the new reversal token as R.

On a Playlist, inspect the current `undo_target` or `redo_target` with `preview_revert`. Send `undo` or `redo` with the current token and that proposal’s digest as `checked`. This creates another receipt. A combined gain and pan gesture creates one receipt. To audition a patch bypass, set the track’s `effects` list to the order without that patch. Reconnect it in its original slot in a separate gesture. On a score without a Playlist, `undo` and `redo` move the global history cursor. Use exact fractions for deliberate sub-binary64 changes.

### Project and file operations

Supply the current `token` with each request. Use fresh output names.

| Operation | Arguments and result |
| --- | --- |
| import | `path` to mono or stereo WAV at the project rate and `start` in frames. Creates a verified copy, take and clip. In a Playlist song, optional `track` (Playlist track) and `insert` place it, as above. In a plain score, optional `track` names the track, or the clip gets a new one. |
| section | `name` and `span`, or `name` and `remove:true`. Removing a name retains referenced note and clip timing. |
| handoff | New request `path`, `text` and optional focus such as `frames` or `regions`. Writes a JSON request referencing the open `.phlp` workspace. Optional `audio_notes` lists 1 to 16 WAV paths in order. Each is saved beside the request as mono 16-bit `<name>.note-1.wav`, `<name>.note-2.wav` and so on, up to 2 minutes each, and `text` may then be empty. |
| export | WAV `path`, optional `regions` with one section name or one frame pair. Produces stereo float audio. |

## Device-free checks

```sh
cargo test -p philoop-agent --release --locked
cargo build --workspace --release --locked --bins
cargo test -p philoop --release --locked --test native standalone_agent_and_mcp
```

The first command runs the headless agent, Playlist, workflow, and provider suites without building GUI or audio-device crates. The standalone test copies the built executables to an isolated folder and removes tools from PATH. It launches the desktop's `--check-desktop` mode to check silent open, inject Space only on explicit `--play`, hash that session's stereo float samples and check for silence after Stop. Add `--play --loop 23936 24448` to capture two visits to this exact interval on a song long enough for it. It does not test a physical output device, a live harness, an installer or an existing application.

## Compare a selection

Set a range or section order and press **Space**. Like a DAW, it plays at once from the start of the range, with nothing prepared: effects start fresh, and notes that started earlier and still sound there play, as with FL Studio's Play truncated notes. Session `play` and `seek` start the same way. With `"jump":true`, while the song plays it moves there at once and the mix rings on, as at the loop point, and once stopped it starts cold. The desktop sends one for each move of the song position while the song plays, and the worker plays only the latest move it has waiting. No PCM render is queued for Play. A compatible change keeps the running tail. A change the running graph cannot take, such as new routing, processors or media, builds the graph again in place, and the song plays on from where it is. Only a graph that cannot be built stops playback, with an error. A pattern that changes length while it loops plays on from where it is. The player keeps the same clock through a bypass, reconnection or cancelled audition. A patch bypass switches immediately at the applied frame. If the dry and processed waves differ there, the change itself can click. To avoid a step on sustained audio, lower the track gain before bypassing and bring it back up afterward.

For a repeatable comparison use the same song token for `listen` with a single window, export with the same frame pair and `"tail":"cut"`, and desktop playback with Repeat off. Compare the float WAV with the actual Manual output and round each channel to 16-bit PCM for listening.

### Working beyond the live graph

To bring sound from an offline graph of your own into a song, render it with
`philoop_engine::batch` and `import` the WAV as an audio clip. Keep the
graph beside the song to render it again. Like FL Studio, a song has no
frozen or printed tracks.

### Private audition and write outcomes

A monitor lives on the current workspace. `pull` reports the local base,
gesture, pending operations and the durable head verified immediately
before this manual pull in `heard`. Private samples include a draft or
unconfirmed release. A head check does not promise that the workspace will
stay current. On a peer change inspect again and restart the monitor.

Each response also carries `levels`: the loudest sample on each side of Master (`backing`), each insert and each channel since the last response, as linear gain, as FL Studio's Mixer meters and Channel rack lights show them. Stopped, every level reads zero.

`release` queues one operation and returns its ID. Read `receipts` on
each response (inside `state` for a pull and `monitor` for a synchronous
commit). Match each ID to its saved token or rejected draft. Malformed
requests leave the previous response token valid. `stop_monitor` returns
immediately with held edits cancelled and writes still visible. Keep
reading `monitor_status` until pending reaches zero. An interrupted
monitor reports its error and the individual outcomes including edits to
recover. Inspect before retrying on a changed workspace. A replacement cannot
discard pending edits and returns the retired state in `previous_monitor`.
