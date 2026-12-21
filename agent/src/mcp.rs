//! Explicit trusted stdio entry point. The short-lived listen-only lease has
//! a separate entry point and never grants access to this command dispatcher.
use crate::Desk;
use anyhow::Result;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub fn describe() -> Value {
    let mut playlist = json!({
        "model":"A Playlist song follows FL Studio 2026. playlist.channels is the Channel rack: each channel is an instrument (instruments/<id>) or a Sampler (playlist.samplers/<id>) with name, position, volume (linear gain 0 to 1.903, FL default 78% = -5.2 dB), pan (-1 to 1), mute, solo, optional locked, color, cut_self, cut_by, swing_mix and group (custom Channel rack filter group listed in playlist.filter_groups, or absent for Unsorted). Project panning law defaults to Circular (or Triangular via pan_law). tracks/backing is Master and tracks/1 to tracks/500 are the inserts (playlist.inserts defaults to 16), supporting DAG sends, 25 fixed FX slots with per-slot wet/dry mix (playlist.fx), 3-band EQ, stereo_sep, swap_stereo, invert_phase, delay_samples, fx_enabled, dock and separator. playlist.patterns/<id> has name, events (with optional mute, fine_pitch, release, color 0..15), optional color and length_steps. playlist.placements/<id> is a pattern clip {pattern,tick,track,offset?,length?,mute?,group?} on Playlist track 1 to 500. playlist.tracks/<n> configures Playlist tracks (name, mute, locked, color, lock_to_content). playlist.markers holds ticks. Audio clips are clips/<id> with take, span, lane (1..500), track (insert) and optional mute, group, color and reverse.",
        "note":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":100},
        "sampler_model":"A Sampler plays its trimmed take (start/length) for each note, forward or reversed, at 2^((pitch-60)/12 + (pitch_cents+fine_pitch)/1200) in Resample mode, with optional normalize, swap_stereo and invert_phase. cut_self/cut_by chokes overlapping notes. An empty Sampler is silent.",
        "samples":"Like an FL Studio project folder, add_channel, load_sample and import copy a sound once into the song's Samples folder under its own name, and takes/<name> holds that relative path. A sound the song already has reuses its copy. Another sound with a taken name gets _2, _3 and so on.",
        "ids":"add_channel, clone_channel, new_pattern, clone_pattern, make_unique, place, slice_clip, merge_clips, split_pattern, add_effect, replace_effect and import return the new ID as id."
    });
    let ops = [
        ("add_channel", "A Sampler (optional file WAV/AIFF; else empty Sampler) OR a portable PACT instrument (pact_source compiled with zero external compilers, or pact_file path to a .pact bundle; optional pact_ui monolithic FaceplateSpec JSON for a custom bespoke instrument UI, plus optional params/state). Optional name, id, at (0-based rack index) and group. Plays into Master at FL's default 78% (-5.2 dB) volume, centred."),
        ("channel", "channel and any of name, volume, pan, mute, solo, locked, color, cut_self, cut_by, swing_mix, group (filter group name or null for Unsorted) and insert (\"master\" or 1 to 500). One edit."),
        ("clone_channel", "channel and optional id. Duplicates a Sampler or instrument right after the original with its settings and insert, without notes."),
        ("reorder_channels", "channels: ordered list of every channel ID."),
        ("solo_channel", "channel or channels. FL Studio solo-by-muting with saved mute-mask restore, respecting locked channels."),
        ("add_filter_group", "name. Creates a custom Channel rack filter group (kept sorted alphabetically; rejects All and Unsorted)."),
        ("rename_filter_group", "from and to. Renames a custom filter group, re-sorting the list and updating all member channels in one edit."),
        ("delete_filter_group", "name. Deletes a custom filter group without deleting its channels, moving its members back to Unsorted in one edit."),
        ("group_channels", "channels (array of channel IDs) and group (filter group name, created if missing, or null/empty/Unsorted to ungroup)."),
        ("delete_channel", "channel. Deletes the channel with its instrument or Sampler and its notes in every pattern, in one edit. Its samples stay in the song."),
        ("load_sample", "channel (a Sampler) and file, a mono or stereo WAV or AIFF at any valid sample rate (preserved natively and resampled live at playback). The Sampler plays it from then on."),
        ("sampler", "channel (a Sampler) and any of start, length, pitch_cents, pitch_range, reverse, normalize, swap_stereo and invert_phase."),
        ("new_pattern", "Optional name, else the first free Pattern N. An empty pattern on no Playlist track."),
        ("rename_pattern", "pattern and name."),
        ("pattern", "pattern and any of name, color (#RRGGBB or null) and length_steps (1..512 or null for Auto)."),
        ("clone_pattern", "pattern. FL Studio's Clone: a copy named Name #2, on no Playlist track."),
        ("delete_pattern", "pattern. Deletes the pattern with every clip of it, as FL Studio does."),
        ("split_pattern", "pattern. Splits a multi-channel pattern into one pattern per channel."),
        ("notes", "pattern, set {event ID: note} to add or change notes and remove [event IDs]. One edit for the whole gesture, heard in every clip of the pattern."),
        ("place", "pattern, track (Playlist track 1 to 500) and tick. A new clip of the pattern there."),
        ("move_clip", "placement and a new tick, track or both."),
        ("trim_clip", "placement, tick, offset and optional length (null restores full pattern length)."),
        ("slice_clip", "placement and tick (absolute song tick inside the clip) plus optional id for the right clip."),
        ("mute_clip", "placement and mute (boolean)."),
        ("slip_clip", "placement and delta (signed tick shift of clip content offset)."),
        ("group_clips", "placements and/or audio ID arrays and group (string or null to ungroup)."),
        ("merge_clips", "placements array (and optional pattern_id, id). Merges pattern clips into one pattern and clip."),
        ("delete_clip", "placement. Deletes that clip only. The pattern stays."),
        ("make_unique", "placement. FL Studio's Make unique: the clip gets its own copy of its pattern, named Name #2."),
        ("track", "track (1 to 500) and any of name, mute, locked, color and lock_to_content."),
        ("solo_track", "track (1 to 500). FL Studio solo-by-muting with saved mute-mask restore, respecting locked tracks."),
        ("reorder_tracks", "from and to (1 to 500), or map {old:new}. Moves Playlist tracks and their clips."),
        ("insert", "insert (\"master\" or 1 to 500) and any of name, gain, pan, mute, solo, locked, color, dock, separator, fx_enabled, stereo_sep, swap_stereo, invert_phase, delay_samples, eq or reset:true."),
        ("solo_insert", "insert or inserts, plus optional alt:true (keep upstream sources). FL Studio solo-by-muting preserving downstream targets and locked inserts."),
        ("route_insert", "insert, mode (send, only, sidechain, sidechain_only, remove, reset, unroute_incoming), optional target and gain. Rejects routing cycles."),
        ("insert_eq", "insert and band (0..2) with db/hz/width, or eq [3 bands], or reset:true."),
        ("insert_mixer_tracks", "at (1..501) and optional count (default 1). Inserts mixer tracks, shifting higher tracks up."),
        ("delete_mixer_tracks", "inserts array (1..500). Deletes mixer tracks, rerouting their channels and clips to Master."),
        ("reorder_inserts", "inserts array and delta (-1 or 1). Moves mixer tracks left or right."),
        ("trim_inserts", "Trims trailing unused mixer inserts."),
        ("set_inserts", "count (1..500). Sets persistent visible mixer insert count."),
        ("add_effect", "insert, either kind (gain or lowpass) OR pact_source/pact_file (portable PACT effect, with optional pact_ui monolithic FaceplateSpec JSON and params/state), and optional slot (1 to 25). Adds the effect in that fixed slot or the next free one."),
        ("replace_effect", "insert, slot (1 to 25), and either kind (gain or lowpass) OR pact_source/pact_file (with optional pact_ui monolithic FaceplateSpec JSON and params/state). Replaces the slot's effect in one undoable edit."),
        ("pact_compile", "source (PACT DSP source text) and optional pact_ui (monolithic FaceplateSpec JSON). Compiles directly to a sandboxed PACT v1 .wasm bundle in milliseconds with zero installed compilers, returning ok:true with manifest/has_monolithic_ui/bundle or ok:false with structured line/col diagnostics."),
        ("plugin_inspect", "channel or effect (for PACT cores in the open song), or plugin_path (optional index) for local CLAP/VST3 plugins. Returns unified OAC manifest, current param values, structured JSON state, has_monolithic_ui, ui_mode (monolithic|agent_oac|stock), active_view, stock_ui flag, and auto_view."),
        ("plugin_set", "channel or effect, plus params {key: value} and/or state JSON object. Validates against the OAC manifest and updates parameters/state in one atomic undoable edit."),
        ("plugin_tool", "channel or effect, tool (semantic tool name), and optional arguments object. Runs the sandboxed PACT tool and commits the resulting state in one atomic undoable edit."),
        ("plugin_view", "Agent-only OAC dynamic UI surface control: channel or effect, plus view (custom focused OAC ViewSpec for the musician to dial in a specific task) or clear:true (dismiss agent OAC view back to the plugin's UI). Do not use plugin_view as a plugin's static faceplate—use pact_ui for that."),
        ("save_plugin", "Save a PACT channel or effect from the open song into the producer's User Library (PHILOOP_HOME/Plugins, or optional library_dir) or export it to an explicit .pact path. Optional name, bake_state (default true: bakes current dialed-in params/state as the saved bundle's defaults), and overwrite (default false)."),
        ("move_effect", "insert, from (1 to 25) and to (1 to 25). Moves or swaps fixed FX slots."),
        ("effect_mix", "effect (ID) and mix (0 to 1 wet/dry blend)."),
        ("remove_effect", "insert and slot (1 to 25). Deletes the effect in that slot from the insert and the song."),
        ("route_effect", "track (insert), connected, and either effect (ID) or slot (1 to 25). Bypasses or reconnects an effect while keeping its fixed slot."),
        ("swing", "swing (0 to 1). Sets project main swing (50% = 2:1 triplet shuffle on odd 16ths)."),
        ("pan_law", "pan_law: circular (default) or triangular."),
        ("edit_patch", "id (patch effect), graph (nodes and outputs). Validate playback before committing."),
        ("import", "path (a mono or stereo WAV or AIFF; Playlist songs preserve any valid sample rate natively and scale clip length to song frames), start frame, optional track (Playlist track, default 1) and insert (default Master). Adds an audio clip named after the file."),
        ("arrange", "One transaction of edits [{path:[...],value:...}]. Omit value to remove an existing entry."),
        ("tempo", "bpm, 10 to 522 with up to three decimals, as in FL Studio. Everything stays on its bar."),
        ("time", "960 ticks per beat, 240 per sixteenth. Notes, pattern clips and markers use ticks. Audio uses frames. Optional score meter [beats, unit], default [4,4]."),
        ("history", "Use can_undo and can_redo on this song. For undo_target or redo_target, call preview_revert with token and target."),
        ("sequence", "token and operations, each without a token, run in order."),
        ("reverse_edit", "target (the token returned by the edit), token (current). Reverses only that operation if no later edit overlaps it."),
        ("private_preview", "Use preview with token, start, stop and proposed edits to hear the full mix with unsaved changes."),
        ("instrument_panels", "arrange playlist/panels/<instrument> as {name,pins:[parameter names]}."),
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
        "session":"New starts a Playlist song at path like FL Studio's empty project: 140 BPM, one empty Sampler named Sampler on Master, an empty Pattern 1 and nothing on the Playlist. Supply bpm (10 to 522, up to three decimals) for another tempo. Use playlist:false for an empty plain score with the direct timeline or open with path. Inspect before writing. Mutations require the current token. Concurrent writes are rejected.",
        "length":"A song has no length setting. frames is the first bar line after the end of its last pattern clip, audio clip, note, region, marker or automation point. A Sampler's sample, releases and echoes ring on past it, like a tail. Edits past the end lengthen it and removals shorten it, up to 24 hours. listen, preview and export ranges can reach past the end into the tail and the silence after it. export of the whole song or of regions takes tail keep (default: render after the end until the output stays below -90 dBFS for 2 s, at most 30 s, like Leave remainder in FL Studio; after a passage nothing new starts while its releases and echoes finish), cut (stop exactly at the end) or wrap (one pass as Repeat plays it, so the echoes from the end sound over the start, for loops). Repeat keeps reverb, echoes and releases ringing into the next pass, like FL Studio. WAVs past 4 GiB are RF64.",
        "operations":[
            "describe","new","open","inspect","changes","edit",
            "add_channel","channel","delete_channel","clone_channel","reorder_channels","solo_channel","add_filter_group","rename_filter_group","delete_filter_group","group_channels","load_sample","sampler",
            "new_pattern","rename_pattern","pattern","clone_pattern","delete_pattern","split_pattern","notes",
            "place","move_clip","trim_clip","slice_clip","mute_clip","slip_clip","group_clips","merge_clips","delete_clip","make_unique",
            "track","solo_track","reorder_tracks",
            "insert","solo_insert","route_insert","insert_eq","insert_mixer_tracks","delete_mixer_tracks","reorder_inserts","trim_inserts","set_inserts",
            "add_effect","replace_effect","move_effect","effect_mix","remove_effect","route_effect","edit_patch",
            "pact_compile","plugin_inspect","plugin_set","plugin_tool","plugin_view","save_plugin",
            "swing","pan_law","arrange","tempo","import","section",
            "sequence","reverse_edit","edit_history","undo","redo","preview_revert","revert",
            "start_monitor","release","monitor_status","audition","pull","cancel","commit","stop_monitor","preview","render","play_graph","listen",
            "export","handoff"
        ],
        "monitor":"start_monitor with token, visits and optional repeat, or with pattern instead of visits to loop one pattern from its start through the normal mixer, as FL Studio's pattern mode (PAT) does. audition with gesture and edits, pull with frames, commit or cancel with gesture. For repeated gestures use release with a unique gesture to enqueue a write and monitor_status for receipts. All monitor requests require token. Each response carries levels: the loudest sample on each side of Master (backing), each insert and each channel since the last response, as linear gain, as FL Studio's Mixer meters show them. Manual output only.",
        "handoff":"token, path (new request JSON), text and optional focus: frames or regions, a selection {pattern,event,events?,placement?} of notes, or track (insert) with notes or clips. Optional audio_notes lists 1 to 16 WAV paths in order. Philoop saves each beside the request as <name>.note-1.wav, <name>.note-2.wav and so on, mono 16-bit at 48 kHz or less and up to 2 minutes each, and records each file, sha256 and seconds. With notes, text may be empty. References the open workspace directly. Never runs a harness.",
        "pact_language": {
            "summary": "Zero-install pure-Rust DSP compiler targeting sandboxed portable PACT v1 .wasm bundles. Put DSP in pact_source and give the plugin its own bespoke monolithic faceplate via pact_ui (FaceplateSpec JSON)—loaded deterministically just like VST3/CLAP. Reserve OAC plugin_view strictly for temporary agent-managed focused micro-surfaces.",
            "syntax": "plugin \"Name\" { id: \"org.me.slug\", kind: instrument|effect|utility, voices: 8, tail: 4800 } | param key: hz|ms|db|pct|st|ratio|int|bool|enum = default (min..max, log|exp|linear, group: \"Group\", labels: [\"A\",\"B\"]) | telemetry key: meter[2]|scope[64]|spectrum[32] (\"Label\") | state { let x: f32 = 0.0; let filt: Svf; let buf: [f32; 64]; } | voice { let phase: f32 = 0.0; let env: Adsr; fn render(note: Note) -> (f32, f32) { ... } } (note fields: note.hz, note.key, note.velocity, note.gate, note.active, note.age) | fn process(l: f32, r: f32) -> (f32, f32) { ... } | tool \"name\" (\"Description\") { let a = arg(\"k\", 1.0); cutoff = clamp(...); }",
            "stdlib": "Constants/math: sample_rate, inv_sample_rate, pi, tau, saw_blep(phase,dt), square_blep(phase,dt,pw), tri(phase), sine(phase), noise(), wrap(x), clamp(x,lo,hi), lerp(a,b,t), db_to_lin(db), lin_to_db(x), midi_to_hz(m), sin, cos, tan, tanh, exp, exp2, ln, log2, pow, sqrt, abs, min, max, floor, ceil, emit(telemetry_key, v0, ...). Stateful types (in state{} or voice{}): Svf (.lowpass/.highpass/.bandpass/.notch(x,hz,res)), Biquad (.lowpass/.highpass/.bandpass(x,hz,q), .peak/.lowshelf/.highshelf(x,hz,q,db)), OnePole (.lowpass/.highpass(x,hz)), Adsr (.tick(gate,a_ms,d_ms,sustain,r_ms), .is_active()), Smooth (.tick(target,ms)), EnvFollower (.tick(x,a_ms,r_ms)), Delay(N) (.write(x), .read(samples), .process(x,samples,fb)), Allpass(N) (.tick(x,samples,coeff)).",
            "modular_theme_schema": "Pass pact_theme (OAC Layer 3 ThemeSpec JSON) on pact_compile / add_channel / add_effect / replace_effect — single source of truth styling BOTH monolithic pact_ui faceplates and temporary Agent OAC Views (all fields have defaults): {palette:{background, background_top?, panel, screen, border, accent, accent_secondary, text, muted, warn, meter_low, meter_mid, meter_high, glow}, spacing?, font_scale?, default_control:{cap:'flat'|'beveled'|'ring_only'|'hardware', sweep_degrees?, arc_width?, tick_marks?, corner_radius?, accent_override?}, control_skins?:{name: ControlSkin}}.",
            "example_theme": example_theme,
            "monolithic_ui_schema": "Pass pact_ui JSON on pact_compile / add_channel / add_effect / replace_effect (uses the bundle's single modular `theme` for all colors/gradients/glow): {width?, height?, header?:{title,subtitle?,badge?,meter?}, body:<node>}. Nodes (tag 'type'): row{gap,children}, column{gap,children}, grid{columns,gap,children}, section{title?,accent?,fill?,children}, display{kind:'envelope'|'waveshaper'|'filter'|'meter'|'scope'|'spectrum'|'led', title?, params:[...], telemetry?, height?, color?}, knob{param,label?,radius?,style:'beveled'|'hardware'|'neon_ring'|'vintage'|'flat',color?,ticks?,bipolar?}, fader{param,label?,height?,color?}, toggle{param,label?,color?}, select{param,label?}, xy_pad{x_param,y_param,label?,size?,color?}, button{tool,args?,label?,color?}, text{text,size?,bold?,color?}, divider{color?}, spacer{size?}. Param keys use 'group_slug/name' when param has a group (e.g. 'filter/cutoff'), or 'name' when ungrouped.",
            "oac_view_schema": "Pass view (OAC ViewSpec JSON) on plugin_view to surface a temporary focused agent micro-UI (automatically styled with the plugin's mandatory modular ThemeSpec and brought to the foreground in desktop): {id, title, preferred_width?, preferred_height?, root:<node>}. Nodes (tag 'node'): layout{kind:'row'|'column'|'grid'|'group'|'tabs'|'split', title?, columns?, children:[...]}, control{kind:'knob'|'fader'|'toggle'|'select'|'xy_pad'|'envelope'|'eq_curve'|'button', param?, params?, tool?, tool_args?, label?, size?:'sm'|'md'|'lg', emphasis?:'normal'|'accent'|'muted'|'warn', skin?}, visualizer{kind:'meter'|'scope'|'spectrum'|'response_curve'|'voice_leds', telemetry, label?, height?}, label{text, emphasis?}, spacer{size?}. Pass {op:'plugin_view', channel|effect, clear:true} to dismiss.",
            "example_oac_view": example_oac_view,
            "example_instrument": "plugin \"Warm Sub\" { id: \"org.pact.warm-sub\", kind: instrument, voices: 8, tail: 4800 }\nparam cutoff: hz = 900.0 (40.0..18000.0, log, group: \"Filter\")\nparam res: pct = 0.25 (0.0..0.9, group: \"Filter\")\nparam drive: db = 2.0 (0.0..24.0, group: \"Tone\")\nparam release: ms = 180.0 (5.0..2000.0, log, group: \"Env\")\ntelemetry peak: meter[2] (\"Peak\")\nvoice {\n    let phase: f32 = 0.0;\n    let env: Adsr;\n    let filt: Svf;\n    fn render(note: Note) -> (f32, f32) {\n        let dt = note.hz * inv_sample_rate;\n        phase = wrap(phase + dt);\n        let osc = saw_blep(phase, dt) * 0.7 + sine(phase * 0.5) * 0.35;\n        let g = env.tick(note.gate, 4.0, 40.0, 0.75, release);\n        let y = filt.lowpass(tanh(osc * db_to_lin(drive)), cutoff, res) * g * note.velocity * 0.4;\n        (y, y)\n    }\n}\nfn process(l: f32, r: f32) -> (f32, f32) { emit(peak, l, r); (l, r) }",
            "example_faceplate": example_faceplate,
            "example_effect": "plugin \"Tape Glow\" { id: \"org.pact.tape-glow\", kind: effect, tail: 2400 }\nparam drive: db = 4.0 (0.0..24.0, group: \"Tape\")\nparam tone: hz = 6500.0 (400.0..18000.0, log, group: \"Tape\")\nparam mix: pct = 1.0 (0.0..1.0, group: \"Output\")\nstate {\n    let lp_l: OnePole;\n    let lp_r: OnePole;\n}\nfn process(l: f32, r: f32) -> (f32, f32) {\n    let g = db_to_lin(drive);\n    let wl = lp_l.lowpass(tanh(l * g), tone);\n    let wr = lp_r.lowpass(tanh(r * g), tone);\n    (lerp(l, wl, mix), lerp(r, wr, mix))\n}"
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
