//! Explicit trusted stdio entry point. The short-lived listen-only lease has
//! a separate entry point and never grants access to this command dispatcher.
use crate::Desk;
use anyhow::Result;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub fn describe() -> Value {
    json!({
        "formats":{"workspace":"philoop.workspace/1","revision":"philoop.revision/1","graph":"philoop.graph/1"},
        "session":"New starts a Playlist. Use playlist:false for the direct timeline or open with path. Inspect before writing. Mutations require the current token. Concurrent writes are rejected.",
        "length":"A song has no length setting. frames is the first bar line after its last note, sampler hit, clip, placement, region, marker or automation point. Edits past the end lengthen it and removals shorten it, up to 24 hours. listen, preview and export ranges can reach past the end into the tail and the silence after it. export of the whole song or of regions takes tail keep (default: render after the end until the output stays below -90 dBFS for 2 s, at most 30 s, like Leave remainder in FL Studio; after a passage nothing new starts while its releases and echoes finish), cut (stop exactly at the end) or wrap (one pass as Repeat plays it, so the echoes from the end sound over the start, for loops). Repeat keeps reverb, echoes and releases ringing into the next pass, like FL Studio. WAVs past 4 GiB are RF64.",
        "operations":[
            "show_workspace","route_effect","print_graph","graph_drafts","save_graph_draft","graph_digest","take_links","compare_take","adopt_take","branch_take","set_hit","set_pattern_hit","sequence","edit_history","start_monitor","release","monitor_status","audition","pull","cancel","commit","stop_monitor","preview","render","play_graph","describe","new","open","demo","inspect","changes","arrange","edit_patch","clone_pattern",
            "import","load_pad","render_track","restore_track","reverse_edit","source","digest",
            "move_placement","move_pattern","clone_to_track","delete_pattern","typed_template","read_python","propose","adopt","authorize","edit","listen","handoff",
            "publish","fork","export","bundle","undo","redo","preview_revert","revert","section"
        ],
        "monitor":"start_monitor with token, visits and optional repeat, or with pattern instead of visits to loop one MIDI clip on its own through its track, as pattern mode does. audition with gesture and edits, pull with frames, commit or cancel with gesture. For repeated gestures use release with a unique gesture to enqueue a write and monitor_status for receipts. All monitor requests require token. Manual output only.",
        "handoff":"token, path (new sibling request JSON), text and optional focus: frames or regions, track with notes, clips or selection. Optional audio_notes lists 1 to 16 WAV paths in order. Philoop saves each beside the request as <name>.note-1.wav, <name>.note-2.wav and so on, mono 16-bit at 48 kHz or less and up to 2 minutes each, and records each file, sha256 and seconds. With notes, text may be empty. Writes a separate revision. Never runs a harness.",
        "playlist":{
            "history":"Use can_undo and can_redo on this take. For undo_target or redo_target, call preview_revert with token and target. Supply its reviewed digest as checked with undo or redo and the same token. can_inspect_previous and can_inspect_next only describe read-only history offsets.",
            "private_preview":"Use preview with token, start, stop and proposed edits to hear the full mix with unsaved MIDI clip, instrument or graph changes. Drop it to discard. Use arrange with the same token to save. For continuous audition use monitor gestures for mixer controls and existing stock or processor params. Set tracks/<track>/effects to bypass one patch or reconnect it in its original slot.",
            "route_effect":"track, effect, connected. Reconnecting on the same track restores its previous position.",
            "show_workspace":"Explicitly share the paired agent page (1 Playlist, 2 Controls, 3 Graph), frame, optional track and placement with the desktop. A placement opens its MIDI clip in the Playlist's docked editor. Use a confirmed token after edits or pulls. Use share_page on pull to publish its returned playhead. Never sends audition data.",
            "instrument_panels":"arrange playlist/panels/<instrument> as {name,pins:[parameter names]}. Add actual params on instruments/<instrument>/params in the same edit. Slash-separated patch node IDs group stages recursively in Graph.",
            "paired_takes":"fork with paired:true protects the open Playlist main and enters a musician take. Use take_links to locate its agent sibling. Compare or adopt between peers. Final adoption on protected main requires desktop review.",
            "set_hit":"selection {pattern,placement,event,events?} with velocity and/or pan (-100 left to 100 right), or a single replacement note. events lists all selected IDs including event. Copies only this placement when linked. set_pattern_hit omits placement and changes every linked occurrence.",
            "sequence":"token and operations including route_effect, outcomes per operation and receipts only for new edits. Use edit_token for reversal. Check stopped and failed_index for partial failure.",
            "time":"960 ticks per beat, 240 per sixteenth. Markers and audio use frames. Optional score meter [beats, unit], default [4,4], groups beats into bars for display, the end of the song and new MIDI clips. Events never move, but like FL Studio a new meter moves the end to one of its bar lines, which changes where Repeat starts over and the length of a whole-song cut or wrap export. Set it with arrange path [\"meter\"].",
            "arrange":"One transaction of edits [{path:[...],value:...}]. Omit value to remove an existing entry. Edit playlist.patterns[id].events to change every copy of a MIDI clip.",
            "tracks":"The Playlist is track-based. A MIDI clip is stored as playlist.patterns[id] with its notes and the track whose instruments or sampler play it. Each copy is playlist.placements[id] with pattern and tick, on the clip's track. On a sampler track a note without a pad stays silent. An audio clip plays through clips/<id>/track. Set that path to move it onto another track.",
            "note":{"tick":0,"duration":240,"pitch":36,"velocity":95},
            "placement":{"pattern":"beat","tick":0},
            "move_placement":"placement and tick. A copy stays on its MIDI clip's track.",
            "move_pattern":"pattern and track. Moves the MIDI clip with every copy to that track, whose instrument or sampler then plays it. The copies keep sharing notes. A track with no instrument or a rendered track refuses it.",
            "clone_to_track":"placement, track and id. Adds a new MIDI clip id with that copy's notes on the track at the same tick, so both tracks play it. The original stays.",
            "delete_pattern":"pattern. Deletes the MIDI clip with every copy, as deleting a pattern does in FL Studio. A copy given its own notes is a clip of its own and stays. A rendered track refuses it. Reverse it like any edit.",
            "clone_pattern":"placement, id (new pattern ID). Only that copy changes and gets its own notes. Set own_sound:true to also copy its track's instrument, mixer and inserts onto a new track and move the copy there.",
            "edit_patch":"id (patch effect), graph (nodes and outputs). Validate playback before committing.",
            "load_pad":"sampler, pitch, path (WAV). Import uses path, start frame and optional track. Without track the clip gets its own new track.",
            "graph_drafts":"Read local draft rows [take, graph digest, text] with token. Drafts never change the music.",
            "save_graph_draft":"Supply token, take, digest of the printed graph, prior and draft as text or null. Null clears the draft.",
            "print_graph":"Use graph_digest with project, review it, then supply checked (that digest), project, token, engine (absolute trusted renderer), start and optional track. Use score.takes paths as sample files. Inspect playlist.recipes for the editable original.",
            "render_track":"track. Places a pre-fader render on that track and suspends the original. A rendered track holds only its print. restore_track takes track.",
            "reverse_edit":"target (the token returned by the edit), token (current). Reverses only that operation if no later edit overlaps it."
        }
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
