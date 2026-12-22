//! Explicit trusted stdio entry point. The short-lived listen-only lease has
//! a separate entry point and never grants access to this command dispatcher.
use crate::Desk;
use anyhow::Result;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub fn describe() -> Value {
    let mut playlist = json!({
        "model":"A Playlist song is laid out like a traditional DAW's. Every score track except backing is a Playlist track and its own Mixer strip. Tracks nest under the bus they output to: a track whose output is a bus is that bus's member and shows directly under it, one step deeper, in the Playlist and the Mixer; sends make no members, so a bus that only receives sends stays flat, and buses can nest. Display order (Playlist top to bottom, Mixer left to right after Master) is that tree: the tracks on Master by position, each bus followed by its members, and theirs, by position. tracks/<id> has kind (instrument, audio or bus), name, position (0-based among its siblings, the tracks with the same output), optional color, gain (linear 0 to 1.903, 1 = 0 dB, the default), pan (-1 to 1, centred by default, with the project's pan_law, Circular or Triangular), mute, solo, output (a bus's ID; absent means Master), sends {bus: linear gain}, pre_sends [the sends that tap before the fader; the others tap after it], effects (25 fixed FX slots, with each effect's slot and wet/dry mix in playlist.fx), fx_enabled, stereo_sep, swap_stereo, invert_phase, delay_samples, a 3-band eq and separator. A bus also takes folded (true hides its members, and theirs, in the Playlist and Mixer; it only shows and never changes the sound). Instrument tracks also take cut_self and cut_by (cut groups 1 to 255, across tracks) and swing_mix (0 to 1, the share of playlist.swing). tracks/backing is Master, always there, with gain, pan, mute, effects, fx_enabled, stereo_sep, swap_stereo, invert_phase, delay_samples, eq and color, and no kind, position, output, sends or solo. An instrument track T holds exactly one instrument: a Sampler at playlist.samplers/T, or at instruments/T a PACT instrument ({op:pact, files:{bundle}, params, state}) or a native one. Its MIDI clips play it. An audio track holds audio clips, clips/<id> {take, span, track, optional mute, group, color, reverse, gain, pan, speed, offset, fades}. A bus holds no clips and sums the tracks that output or send to it. Outputs and sends go to buses only, and a feedback loop through outputs and sends, even at zero gain, is refused. Mute silences a track and its pre-fader sends. Solo is in place: with any track soloed, a track is heard only if it is soloed, downstream of a soloed track (its output chain and send targets) or feeding one; Master is always heard. playlist.markers holds ticks.",
        "clips":"A MIDI clip is playlist.placements/<id> {pattern, tick, track, offset?, length?, mute?, group?} on an instrument track. It plays the notes playlist.patterns/<pattern> {name, events, color?}, whose name and color show on the clip; a new clip's notes have the clip's ID. Copies are independent: duplicate_clip copies the notes, so editing one copy leaves the others as they are. duplicate_clip with linked:true makes a linked copy that shares the notes, so editing either changes both, until unlink_clip gives it notes of its own. slice_clip makes two independent clips and merge_clips one new one. Deleting a clip deletes its notes unless a linked copy still plays them. A clip is length ticks long when set, else to the end of the last bar holding a note, at least one bar, minus offset.",
        "note":{"tick":0,"duration":240,"pitch":60,"velocity":100},
        "note_fields":"tick and duration count ticks from the clip's start. pitch 0 to 127 (a Sampler plays its sample as it is on C5, 60), velocity 1 to 127, optional pan (-100 to 100), mute, fine_pitch (cents), release (0 to 127) and color (0 to 15, sent as the MIDI channel). A note plays its clip's track's instrument.",
        "sampler_model":"A Sampler plays its trimmed take (start/length) for each note, forward or reversed, at 2^((pitch-60)/12 + (pitch_cents+fine_pitch)/1200) in Resample mode, with optional normalize, swap_stereo and invert_phase. The note's length doesn't cut it. cut_self/cut_by chokes overlapping notes. An empty Sampler is silent.",
        "samples":"Like an FL Studio project folder, add_track, instrument, load_sample and import copy a sound once into the song's Samples folder under its own name, and takes/<name> holds that relative path. A sound the song already has reuses its copy. Another sound with a taken name gets _2, _3 and so on.",
        "ids":"Track IDs are lowercase words made from names, like kick, kick-2 or acid-sub, never backing or master. Fields named track, to and tracks take track IDs, and master where Master makes sense (track, track_eq, effects). plugin_inspect, plugin_set, plugin_tool, plugin_view and save_plugin take track for an instrument track's PACT instrument. add_track, clone_track, group_tracks, add_clip, duplicate_clip, unlink_clip (the new notes), slice_clip (the right clip), merge_clips, add_effect, replace_effect and import (the clip, with its track as track) return the new ID as id."
    });
    let ops = [
        ("add_track", "kind instrument, audio or bus, optional name, id, at (0-based position among the tracks with its output, default the end) and output (a bus's ID, which makes it that bus's member, or master). An instrument track holds a Sampler on file (a mono or stereo WAV or AIFF at any valid sample rate, preserved natively), a portable PACT instrument (pact_source compiled with zero external compilers, or pact_file, a .pact bundle; optional pact_ui monolithic FaceplateSpec JSON for its own faceplate, plus optional params/state), or neither for an empty Sampler. Names default to the file's name, the plugin's name, Sampler, Audio N or Bus N. A new track plays at 0 dB, centred, into Master. One edit."),
        ("track", "track (its ID, or master) and any of name, color (#RRGGBB or null), gain (0 to 1.903), pan (-1 to 1), mute, solo, output (a bus's ID or master), stereo_sep, swap_stereo, invert_phase, delay_samples, fx_enabled, separator, on a bus folded, and on instrument tracks cut_self, cut_by and swing_mix. A bus as output makes the track (with its members, if a bus) that bus's last member; master puts it on the top level right after the block of the top-level track it was under. Or reset:true alone, which puts the strip back as a new track has it, without effects, into Master as an output change does. One edit. Refuses outputs to anything but a bus, and feedback loops."),
        ("solo", "tracks: exactly the soloed set; [] clears every solo. A click on S solos one track alone, and Ctrl+click adds it to the set or takes it out."),
        ("delete_track", "track. Deletes it with its clips (and their notes unless a linked copy elsewhere plays them), its instrument, Sampler, pinned controls and effects. Sends to it go. A bus's members take its output and its place, in their order, so they stay inside any group around it. Its samples stay in the song."),
        ("clone_track", "track, optional id and name. A copy right after it among its siblings, named Name #2, with its instrument, effects, mixer settings, output, sends and its MIDI and audio clips as independent copies. A bus's copy has no members and isn't folded."),
        ("move_track", "track and to, the 0-based row it lands on among the other tracks in display order (a bus's members left out, since a bus moves with them; past the last row is the end). It joins the bus of the track it lands before, a place inside that bus's block, and at the end or before a top-level track it outputs to Master. So a place right after a bus's last member is outside the bus. Alt+Up is to = its row - 1, Alt+Down its row + 1. Refuses feedback loops. One edit."),
        ("group_tracks", "tracks, optional name (default Bus N) and id. Ctrl+G: a new bus where the first selected track (top to bottom) was, among that track's siblings, holding the selected tracks as its members in their order. It outputs where that first track did, or to Master if that would loop, then right after the block of the top-level track the first track was under. Returns the bus as id."),
        ("send", "track, to (a bus), optional gain (default 1, 0 dB), pre (true taps before the fader, false after it) and remove:true. Adds, changes or removes a send. Refuses Master, anything but a bus, and feedback loops."),
        ("track_eq", "track (its ID, or master) and band (0 to 2) with db, hz and width, or eq (all 3 bands), or reset:true."),
        ("instrument", "track (an instrument track) and file or pact_source/pact_file (with optional pact_ui and params/state) as add_track takes them, or neither for an empty Sampler. Replaces its instrument. Its clips, mixer and effects stay and its pinned controls go."),
        ("load_sample", "track (a Sampler track) and file, a mono or stereo WAV or AIFF at any valid sample rate (preserved natively and resampled live at playback). The Sampler plays it from then on."),
        ("sampler", "track (a Sampler track) and any of start, length, pitch_cents, pitch_range, reverse, normalize, swap_stereo and invert_phase."),
        ("add_clip", "track (an instrument track), tick, optional length (ticks; without it the clip follows its notes, one bar while empty), name (default the track's name) and id. A new empty MIDI clip with notes of its own."),
        ("notes", "clip, set {event ID: note} to add or change notes and remove [event IDs]. One edit for the whole gesture. Linked copies play the same notes."),
        ("clip", "clip and name or color (#RRGGBB or null): what its notes show on it, and on its linked copies."),
        ("duplicate_clip", "clip, optional tick (default right after its end), track (an instrument track, default the same), linked (default false) and id. Ctrl+D: an independent copy with notes of its own. With linked:true, Ctrl+Alt+D: a linked copy that shares them."),
        ("unlink_clip", "clip and optional id for its new notes. Gives a linked copy notes of its own. Refuses a clip that isn't linked."),
        ("move_clip", "clip and a new tick, track (an instrument track) or both."),
        ("delete_clip", "clip. Its notes go too unless a linked copy still plays them."),
        ("trim_clip", "clip and any of tick, offset and length (null follows the notes again). Non-destructive."),
        ("slice_clip", "clip and tick (an absolute tick inside the clip), optional id for the right clip. Two independent clips."),
        ("mute_clip", "clip and mute (boolean)."),
        ("slip_clip", "clip and delta, a signed tick shift of the clip's content."),
        ("group_clips", "clips (MIDI clip IDs) and/or audio (audio clip IDs) and group (a name, or null to ungroup)."),
        ("merge_clips", "clips on one track and optional id. Ctrl+J: one new independent clip spanning them, named after the first. Muted clips add no notes."),
        ("import", "path (a mono or stereo WAV or AIFF; Playlist songs preserve any valid sample rate natively and scale the clip to song frames), optional start frame (default 0) and track (an audio track). Without track it lands on a new audio track named after the file at the end. Returns the clip as id and its track as track."),
        ("add_effect", "track (its ID, or master), either kind (gain or lowpass) OR pact_source/pact_file (portable PACT effect, with optional pact_ui monolithic FaceplateSpec JSON and params/state), and optional slot (1 to 25). Adds the effect in that fixed slot or the first free one."),
        ("replace_effect", "track, slot (1 to 25), and either kind (gain or lowpass) OR pact_source/pact_file (with optional pact_ui monolithic FaceplateSpec JSON and params/state). Replaces the slot's effect in one undoable edit."),
        ("pact_compile", "source (PACT DSP source text) and optional pact_ui (monolithic FaceplateSpec JSON). Compiles directly to a sandboxed PACT v1 .wasm bundle in milliseconds with zero installed compilers, returning ok:true with manifest/has_monolithic_ui/bundle or ok:false with structured line/col diagnostics."),
        ("plugin_inspect", "track (an instrument track's PACT instrument) or effect, in the open song, or plugin_path (optional index) for local CLAP/VST3 plugins. Returns unified OAC manifest, current param values, structured JSON state, has_monolithic_ui, ui_mode (monolithic|agent_oac|stock), active_view, stock_ui flag, and auto_view."),
        ("plugin_set", "track (its PACT instrument) or effect, plus params {key: value} and/or state JSON object. Validates against the OAC manifest and updates parameters/state in one atomic undoable edit."),
        ("plugin_tool", "track (its PACT instrument) or effect, tool (semantic tool name), and optional arguments object. Runs the sandboxed PACT tool and commits the resulting state in one atomic undoable edit."),
        ("plugin_view", "Agent-only OAC dynamic UI surface control: track (its PACT instrument) or effect, plus view (custom focused OAC ViewSpec for the musician to dial in a specific task) or clear:true (dismiss agent OAC view back to the plugin's UI). Do not use plugin_view as a plugin's static faceplate—use pact_ui for that."),
        ("save_plugin", "Save a PACT instrument (by its track) or effect from the open song into the producer's User Library (PHILOOP_HOME/Plugins, or optional library_dir) or export it to an explicit .pact path. Choose path or library_dir, never both. Optional token checks the current revision. Song inputs and archived folders are protected. Optional name, bake_state (default true: bakes current dialed-in params/state as the saved bundle's defaults), and overwrite (default false)."),
        ("move_effect", "track, from (1 to 25) and to (1 to 25). Moves or swaps fixed FX slots."),
        ("effect_mix", "effect (ID) and mix (0 to 1 wet/dry blend)."),
        ("remove_effect", "track and slot (1 to 25). Deletes the effect in that slot from the strip and the song."),
        ("route_effect", "track, connected, and either effect (ID) or slot (1 to 25). Bypasses or reconnects an effect while keeping its fixed slot."),
        ("swing", "swing (0 to 1). Sets project main swing (50% = 2:1 triplet shuffle on odd 16ths), scaled by each instrument track's swing_mix."),
        ("pan_law", "pan_law: circular (default) or triangular."),
        ("edit_patch", "id (patch effect), graph (nodes and outputs). Validate playback before committing."),
        ("arrange", "One transaction of edits [{path:[...],value:...}]. Omit value to remove an existing entry."),
        ("tempo", "bpm, 10 to 522 with up to three decimals, as in FL Studio. It sets the first entry of the tempo map (see time). Everything stays on its bar."),
        ("time", "960 ticks per beat, 240 per sixteenth. Notes, MIDI clips and markers use ticks. Audio uses frames. The score's tempo map is [[beat, bpm], ...]: each beat counts quarter notes from the song's start, not ticks, the first is 0 and each later one is greater, so [[0,100],[16,140]] plays 100 BPM for four bars of 4/4, then 140. Arrange it at path [\"tempo\"]. Optional score meter [beats, unit], default [4,4]; PACT plugins hear it as their time signature."),
        ("history", "Use can_undo and can_redo on this song. For undo_target or redo_target, call preview_revert with token and target."),
        ("sequence", "token and operations, each without a token, run in order."),
        ("reverse_edit", "target (the token returned by the edit), token (current). Reverses only that operation if no later edit overlaps it."),
        ("private_preview", "Use preview with token, start, stop and proposed edits to hear the full mix with unsaved changes."),
        ("instrument_panels", "arrange playlist/panels/<track> as {name,pins:[parameter names]} to pin an instrument track's controls."),
    ];
    let map = playlist.as_object_mut().unwrap();
    for (k, v) in ops {
        map.insert(k.into(), json!(v));
    }
    let example_theme: Value = serde_json::from_str(
        r##"{
            "palette": {
                "background_top": "#0f1219",
                "background": "#191e2a",
                "panel": "#1d2331",
                "screen": "#07090e",
                "border": "#30394d",
                "accent": "#ff6b2b",
                "accent_secondary": "#ffc145",
                "text": "#eef2f8",
                "muted": "#8a95aa",
                "glow": true
            },
            "default_control": {
                "cap": "hardware",
                "tick_marks": true,
                "corner_radius": 8
            }
        }"##,
    )
    .expect("valid example modular theme JSON");
    let example_faceplate: Value = serde_json::from_str(
        r##"{
            "width": 520,
            "header": {
                "title": "WARM SUB",
                "subtitle": "ANALOG BASS SYNTHESIZER",
                "badge": "8-VOICE",
                "meter": "peak"
            },
            "body": {
                "type": "column",
                "gap": 10,
                "children": [
                    {
                        "type": "row",
                        "gap": 10,
                        "children": [
                            {"type": "display", "kind": "filter", "title": "LOWPASS RESPONSE", "params": ["filter/cutoff", "filter/res"], "height": 84, "color": "#ff6b2b"},
                            {"type": "display", "kind": "waveshaper", "title": "SATURATION", "params": ["tone/drive"], "height": 84, "color": "#ffc145"}
                        ]
                    },
                    {
                        "type": "row",
                        "gap": 10,
                        "children": [
                            {
                                "type": "section",
                                "title": "FILTER",
                                "accent": "#ff6b2b",
                                "children": [{
                                    "type": "row",
                                    "gap": 12,
                                    "children": [
                                        {"type": "knob", "param": "filter/cutoff", "radius": 26, "style": "hardware", "ticks": true},
                                        {"type": "knob", "param": "filter/res", "radius": 22, "style": "beveled"}
                                    ]
                                }]
                            },
                            {
                                "type": "section",
                                "title": "DRIVE & ENV",
                                "accent": "#ffc145",
                                "children": [{
                                    "type": "row",
                                    "gap": 12,
                                    "children": [
                                        {"type": "knob", "param": "tone/drive", "radius": 26, "style": "neon_ring", "color": "#ffc145"},
                                        {"type": "knob", "param": "env/release", "radius": 22, "style": "beveled"}
                                    ]
                                }]
                            }
                        ]
                    }
                ]
            }
        }"##,
    )
    .expect("valid example faceplate JSON");
    let example_oac_view: Value = serde_json::from_str(
        r##"{
            "id": "bass-punch",
            "title": "Bass Punch",
            "root": {
                "node": "layout",
                "kind": "row",
                "children": [
                    {
                        "node": "layout",
                        "kind": "group",
                        "title": "Tone",
                        "children": [
                            {"node": "control", "kind": "knob", "param": "filter/cutoff", "emphasis": "accent"},
                            {"node": "control", "kind": "knob", "param": "tone/drive"}
                        ]
                    },
                    {"node": "visualizer", "kind": "meter", "telemetry": "peak", "height": 56}
                ]
            }
        }"##,
    )
    .expect("valid example OAC ViewSpec JSON");
    json!({
        "formats":{"workspace":"philoop.workspace/1","graph":"philoop.graph/1"},
        "session":"New starts a Playlist song at path like FL Studio's empty project in track form: 140 BPM, one instrument track named Sampler (ID sampler) holding an empty Sampler, Master, and no clips. Supply bpm (10 to 522, up to three decimals) for another tempo. Use playlist:false for an empty plain score with the direct timeline or open with path. Inspect before writing. Mutations require the current token. Concurrent writes are rejected.",
        "length":"A song has no length setting. frames is the first bar line after the end of its last MIDI clip, audio clip, note, region, marker or automation point. A Sampler's sample, releases and echoes ring on past it, like a tail. Edits past the end lengthen it and removals shorten it, up to 24 hours. listen, preview and export ranges can reach past the end into the tail and the silence after it. export of the whole song or of regions takes tail keep (default: render after the end until the output stays below -90 dBFS for 2 s, at most 30 s, like Leave remainder in FL Studio; after a passage nothing new starts while its releases and echoes finish), cut (stop exactly at the end) or wrap (one pass as Repeat plays it, so the echoes from the end sound over the start, for loops). Repeat keeps reverb, echoes and releases ringing into the next pass, like FL Studio. WAVs past 4 GiB are RF64.",
        "operations":[
            "describe","new","open","inspect","changes","edit",
            "add_track","track","solo","delete_track","clone_track","move_track","group_tracks","send","track_eq",
            "instrument","load_sample","sampler",
            "add_clip","notes","clip","duplicate_clip","unlink_clip","move_clip","delete_clip","trim_clip","slice_clip","mute_clip","slip_clip","group_clips","merge_clips",
            "add_effect","replace_effect","move_effect","effect_mix","remove_effect","route_effect","edit_patch",
            "pact_compile","plugin_inspect","plugin_set","plugin_tool","plugin_view","save_plugin",
            "swing","pan_law","arrange","tempo","import","section",
            "sequence","reverse_edit","edit_history","undo","redo","preview_revert","revert",
            "start_monitor","release","monitor_status","audition","pull","cancel","commit","stop_monitor","preview","render","play_graph","listen",
            "export","handoff"
        ],
        "monitor":"start_monitor with token, visits and optional repeat. audition with gesture and edits, pull with frames, commit or cancel with gesture. For repeated gestures use release with a unique gesture to enqueue a write and monitor_status for receipts. All monitor requests require token. Each response carries levels.tracks: the loudest sample on each side of each track and of Master (backing) since the last response, as linear gain, as the meters on the track headers and Mixer strips show them. Manual output only.",
        "handoff":"token, path (new request JSON), text and optional focus: frames or regions, a selection {clip, events?} of a MIDI clip or notes in it, or track (a track's ID, or backing for Master) with notes or clips on it. Optional audio_notes lists 1 to 16 WAV paths in order. Philoop saves each beside the request as <name>.note-1.wav, <name>.note-2.wav and so on, mono 16-bit at 48 kHz or less and up to 2 minutes each, and records each file, sha256 and seconds. With notes, text may be empty. References the open workspace directly. Never runs a harness.",
        "pact_language": {
            "summary": "Zero-install pure-Rust DSP compiler targeting sandboxed portable PACT v1 .wasm bundles. Put DSP in pact_source and give the plugin its own bespoke monolithic faceplate via pact_ui (FaceplateSpec JSON)—loaded deterministically just like VST3/CLAP. Reserve OAC plugin_view strictly for temporary agent-managed focused micro-surfaces.",
            "syntax": "plugin \"Name\" { id: \"org.me.slug\", kind: instrument|effect|utility, voices: 8, tail: 4800 } | param key: f32|hz|ms|s|db|pct|st|x|int|bool|\"unit\" = default (min..max, log|exp|linear, group: \"Group\", labels: [\"A\",\"B\"]) | telemetry key: meter[2]|scope[64]|spectrum[32] (\"Label\") | state { let x: f32 = 0.0; let filt: Svf; let buf: [f32; 64]; } | voice { let phase: f32 = 0.0; let env: Adsr; fn render(note: Note) -> (f32, f32) { ... } } (note fields: note.hz, note.key, note.velocity, note.gate, note.active, note.age) | fn process(l: f32, r: f32) -> (f32, f32) { ... } | fn track_changed() { ... } (optional, see host) | tool \"name\" (\"Description\") { let a = arg(\"k\", 1.0); cutoff = clamp(...); }",
            "host": "Read-only f32 values from the host, as PACT v1 defines them (pact/SPEC.md section 4). playing, recording, looping, pre_roll and offline are 1.0 or 0.0. tempo is in BPM, 120 without one. beat is the song position in quarter notes at this frame, the same however the host splits blocks; bar and bar_start are the number and start (in quarter notes) of the bar at this frame; time_sig_num and time_sig_den default to 4/4; seconds is the song position; loop_start and loop_end are the loop in quarter notes while looping. has_tempo, has_beats, has_seconds, has_time_sig and has_bar are 1.0 when the host gives that value. on_audio, on_instrument, on_bus, on_return and on_master give the track's kind; track_red, track_green and track_blue (0 to 1), has_track_color and track_channels its colour and channels. beat_phase(period) is the position in a cycle of period quarter notes at this frame, from 0 to just under 1, exact even late in a long song: sine(beat_phase(1.0)) swings once per quarter note. The optional fn track_changed() { ... } runs when the host tells the plugin its track, and again after a reset; it may set state fields but not params. Philoop gives the song's tempo map and meter; Repeat's range, or the whole song without one, as the loop; playing while the song plays or renders, not for a note auditioned while stopped; offline for exports and stems, while playback and the renders compared with it are realtime, so a plugin that changes its sound offline sounds different in an export; and the track's kind (a bus that only receives sends is a return), name, colour and 2 channels. It never records or pre-rolls.",
            "stdlib": "Constants/math: sample_rate, inv_sample_rate, pi, tau, saw_blep(phase,dt), square_blep(phase,dt,pw), tri(phase), sine(phase), noise(), beat_phase(period) (see host), wrap(x), clamp(x,lo,hi), lerp(a,b,t), db_to_lin(db), lin_to_db(x), midi_to_hz(m), sin, cos, tan, tanh, exp, exp2, ln, log2, pow, sqrt, abs, min, max, floor, ceil, emit(telemetry_key, v0, ...). Stateful types (in state{} or voice{}): Svf (.lowpass/.highpass/.bandpass/.notch(x,hz,res)), Biquad (.lowpass/.highpass/.bandpass(x,hz,q), .peak/.lowshelf/.highshelf(x,hz,q,db)), OnePole (.lowpass/.highpass(x,hz)), Adsr (.tick(gate,a_ms,d_ms,sustain,r_ms), .is_active()), Smooth (.tick(target,ms)), EnvFollower (.tick(x,a_ms,r_ms)), Delay(N) (.write(x), .read(samples), .process(x,samples,fb)), Allpass(N) (.tick(x,samples,coeff)).",
            "modular_theme_schema": "Pass pact_theme (OAC Layer 3 ThemeSpec JSON) on pact_compile / add_track / instrument / add_effect / replace_effect — single source of truth styling BOTH monolithic pact_ui faceplates and temporary Agent OAC Views (all fields have defaults): {palette:{background, background_top?, panel, screen, border, accent, accent_secondary, text, muted, warn, meter_low, meter_mid, meter_high, glow}, spacing?, font_scale?, default_control:{cap:'flat'|'beveled'|'ring_only'|'hardware', sweep_degrees?, arc_width?, tick_marks?, corner_radius?, accent_override?}, control_skins?:{name: ControlSkin}}.",
            "example_theme": example_theme,
            "monolithic_ui_schema": "Pass pact_ui JSON on pact_compile / add_track / instrument / add_effect / replace_effect (uses the bundle's single modular `theme` for all colors/gradients/glow): {width?, height?, header?:{title,subtitle?,badge?,meter?}, body:<node>}. Nodes (tag 'type'): row{gap,children}, column{gap,children}, grid{columns,gap,children}, section{title?,accent?,fill?,children}, display{kind:'envelope'|'waveshaper'|'filter'|'meter'|'scope'|'spectrum'|'led', title?, params:[...], telemetry?, height?, color?}, knob{param,label?,radius?,style:'beveled'|'hardware'|'neon_ring'|'vintage'|'flat',color?,ticks?,bipolar?}, fader{param,label?,height?,color?}, toggle{param,label?,color?}, select{param,label?}, xy_pad{x_param,y_param,label?,size?,color?}, button{tool,args?,label?,color?}, text{text,size?,bold?,color?}, divider{color?}, spacer{size?}. Param keys use 'group_slug/name' when param has a group (e.g. 'filter/cutoff'), or 'name' when ungrouped.",
            "oac_view_schema": "Pass view (OAC ViewSpec JSON) on plugin_view to surface a temporary focused agent micro-UI (automatically styled with the plugin's mandatory modular ThemeSpec and brought to the foreground in desktop): {id, title, preferred_width?, preferred_height?, root:<node>}. Nodes (tag 'node'): layout{kind:'row'|'column'|'grid'|'group'|'tabs'|'split', title?, columns?, children:[...]}, control{kind:'knob'|'fader'|'toggle'|'select'|'xy_pad'|'envelope'|'eq_curve'|'button', param?, params?, tool?, tool_args?, label?, size?:'sm'|'md'|'lg', emphasis?:'normal'|'accent'|'muted'|'warn', skin?}, visualizer{kind:'meter'|'scope'|'spectrum'|'response_curve'|'voice_leds', telemetry, label?, height?}, label{text, emphasis?}, spacer{size?}. Pass {op:'plugin_view', track|effect, clear:true} to dismiss.",
            "example_oac_view": example_oac_view,
            "example_instrument": "plugin \"Warm Sub\" { id: \"org.pact.warm-sub\", kind: instrument, voices: 8, tail: 4800 }\nparam cutoff: hz = 900.0 (40.0..18000.0, log, group: \"Filter\")\nparam res: pct = 0.25 (0.0..0.9, group: \"Filter\")\nparam drive: db = 2.0 (0.0..24.0, group: \"Tone\")\nparam release: ms = 180.0 (5.0..2000.0, log, group: \"Env\")\ntelemetry peak: meter[2] (\"Peak\")\nvoice {\n    let phase: f32 = 0.0;\n    let env: Adsr;\n    let filt: Svf;\n    fn render(note: Note) -> (f32, f32) {\n        let dt = note.hz * inv_sample_rate;\n        phase = wrap(phase + dt);\n        let osc = saw_blep(phase, dt) * 0.7 + sine(phase * 0.5) * 0.35;\n        let g = env.tick(note.gate, 4.0, 40.0, 0.75, release);\n        let y = filt.lowpass(tanh(osc * db_to_lin(drive)), cutoff, res) * g * note.velocity * 0.4;\n        (y, y)\n    }\n}\nfn process(l: f32, r: f32) -> (f32, f32) { emit(peak, l, r); (l, r) }",
            "example_faceplate": example_faceplate,
            "example_effect": "plugin \"Tape Glow\" { id: \"org.pact.tape-glow\", kind: effect, tail: 2400 }\nparam drive: db = 4.0 (0.0..24.0, group: \"Tape\")\nparam tone: hz = 6500.0 (400.0..18000.0, log, group: \"Tape\")\nparam mix: pct = 1.0 (0.0..1.0, group: \"Output\")\nstate {\n    let lp_l: OnePole;\n    let lp_r: OnePole;\n}\nfn process(l: f32, r: f32) -> (f32, f32) {\n    let g = db_to_lin(drive);\n    let wl = lp_l.lowpass(tanh(l * g), tone);\n    let wr = lp_r.lowpass(tanh(r * g), tone);\n    (lerp(l, wl, mix), lerp(r, wr, mix))\n}",
            "example_tempo_effect": "plugin \"Pulse\" { id: \"org.pact.pulse\", kind: effect }\nparam depth: pct = 0.6 (0.0..1.0, group: \"Pulse\")\nparam beats: \"beats\" = 1.0 (0.25..4.0, log, group: \"Pulse\")\nstate {\n    let reach: f32 = 1.0;\n}\nfn track_changed() {\n    reach = 1.0 - 0.5 * on_master;\n}\nfn process(l: f32, r: f32) -> (f32, f32) {\n    let lfo = 0.5 + 0.5 * sine(beat_phase(beats));\n    let g = 1.0 - depth * reach * lfo * playing;\n    (l * g, r * g)\n}"
        },
        "playlist": playlist
    })
}

fn dispatch(desk: &mut Desk, request: &Value, ready: &mut bool) -> Value {
    let mut reply = json!({"jsonrpc":"2.0","id":request["id"]});
    let params = &request["params"];
    match request["method"].as_str() {
        Some("initialize") => {
            *ready = true;
            let version = params["protocolVersion"]
                .as_str()
                .filter(|s| matches!(*s, "2025-03-26" | "2025-06-18"))
                .unwrap_or("2025-11-25");
            reply["result"] = json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"philoop","version":env!("CARGO_PKG_VERSION")}});
        }
        Some("ping") => reply["result"] = json!({}),
        Some("tools/list") if *ready => {
            reply["result"] = json!({"tools":[{
                "name":"philoop","description":"Trusted local Philoop JSON command. Start with describe. Open or create an editable song, inspect it, listen, edit, reverse or export using the same operations as philoop-agent.",
                "inputSchema":{"type":"object","required":["op"],"properties":{"op":{"type":"string"}},"additionalProperties":true}
            }]});
        }
        Some("tools/call") if *ready && params["name"] == "philoop" => {
            let input = &params["arguments"];
            reply["result"] = match desk.request(input, false) {
                Ok(out) if input["op"] == "listen" => out,
                Ok(out) => json!({"content":[{"type":"text","text":out.to_string()}]}),
                Err(error) => {
                    json!({"isError":true,"content":[{"type":"text","text":format!("{error:#}")}]})
                }
            }
        }
        _ => reply["error"] = json!({"code":-32601,"message":"Unknown method or tool"}),
    }
    reply
}

pub fn serve(input: impl BufRead, mut output: impl Write) -> Result<()> {
    let mut desk = Desk::default();
    let mut ready = false;
    for line in input.lines() {
        let reply = match serde_json::from_str::<Value>(&line?) {
            Ok(value) if value.get("id").is_none() => continue,
            Ok(request) => dispatch(&mut desk, &request, &mut ready),
            Err(_) => {
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Invalid JSON"}})
            }
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
    Ok(())
}
