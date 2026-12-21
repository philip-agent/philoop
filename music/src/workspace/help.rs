//! The path is the CLI argument. Fields belong in one JSON request.
use serde_json::{json, Value};

fn signatures(rows: &[(&str, &str, &str)]) -> Value {
    let mut out = json!({});
    for (commands, path, fields) in rows {
        let (optional, required): (Vec<_>, Vec<_>) =
            fields.split_whitespace().partition(|s| s.ends_with('?'));
        let optional: Vec<_> = optional.iter().map(|s| s.trim_end_matches('?')).collect();
        for op in commands.split_whitespace() {
            out[op] = json!({"path":path,"required":required,"optional":optional});
        }
    }
    out
}

pub(super) fn commands() -> Value {
    let cold = signatures(&[
        (
            "create",
            "new workspace",
            "rate? project? score? files? playable? shared?",
        ),
        ("inspect", "workspace", "expected? actor?"),
        ("token", "workspace", ""),
        ("changes", "workspace", "since"),
        ("recover", "workspace", "expected name out"),
        (
            "edit",
            "workspace",
            "expected actor edits gesture? files? playable? checked?",
        ),
        (
            "undo redo",
            "workspace",
            "expected actor checked? global? playable?",
        ),
        ("preview_revert", "workspace", "expected target"),
        ("revert", "workspace", "expected actor target checked"),
        ("listen", "workspace", "expected start stop"),
        (
            "export",
            "workspace",
            "expected out region? start? stop? tail?",
        ),
        (
            "preview",
            "workspace",
            "expected region? start? stop? edits? targets? store? base? fresh? retain?",
        ),
        (
            "render",
            "workspace",
            "expected out? region? start? stop? tail? edits? store? base? fresh? targets? retain?",
        ),
        ("play_graph", "workspace", "expected targets? edits?"),
        (
            "prepare_mix",
            "workspace",
            "expected out region? start? stop? edits?",
        ),
        ("mix_route", "workspace", "expected bank visits"),
        ("mix_sync", "workspace", "expected bank"),
        ("mix_graph", "unused", "controls"),
        ("arrange", "unused", "project score"),
        ("apply_edits", "unused", "score edits"),
        ("beat_frame", "unused", "score rate beat"),
        ("span", "unused", "score rate frames interval"),
        ("route", "unused", "score rate frames visits"),
        ("retime", "unused", "score rate frames interval new_span"),
        ("calibrate", "unused", "reference recorded windows max_lag"),
        ("passes", "unused", "report take region alignment?"),
        ("punch", "unused", "report take region visit? alignment?"),
        ("import_notes", "unused", "events instrument prefix?"),
        ("read_midi", "SMF", "rate"),
        ("import_midi", "SMF", "rate instrument track? prefix?"),
        ("export_midi", "new SMF", "rate events"),
        ("note_events", "unused", "score rate frames instrument"),
        ("capture", "trusted Philoop audio executable", "plan"),
        (
            "performance_project monitor_project backing_slices",
            "unused",
            "report source? backing?",
        ),
        ("compare_phrases", "unused", "clips target? match?"),
        ("analyze", "unused", "audio rate"),
        ("analyze_wav", "WAV", ""),
        ("compare_wav", "left WAV", "right"),
    ]);
    let session = signatures(&[
        ("open", "workspace", "actor expected"),
        (
            "status snapshot poll capture timing levels stop prepare_audition",
            "open session",
            "",
        ),
        ("object", "open session", "kind id"),
        ("prepare", "open session", "output?"),
        (
            "play seek",
            "open session",
            "epoch jump? visits? repeat? visit? frame?",
        ),
        ("repeat", "open session", "epoch repeat"),
        ("pull", "open session", "frames"),
        ("audition_wav", "open session", "epoch path"),
        ("audition_note", "open session", "epoch track note"),
        ("commit audition", "open session", "version gesture edits"),
        ("cancel", "open session", "version"),
        ("undo redo", "open session", "version gesture? target?"),
        ("operation_id", "open session", "gesture"),
        ("receipt", "open session", "id? gesture?"),
    ]);
    let follow = signatures(&[
        (
            "open",
            "workspace",
            "expected range quantum? fade? bounded?",
        ),
        ("play", "open follower", "repeat?"),
        ("stop retry events status", "open follower", ""),
        ("seek", "open follower", "frame"),
        ("pull try_pull", "open follower", "frames"),
    ]);
    json!({"cold":cold,"session":session,"follow":follow,
        "usage":[
            "Optional score.playlist makes a song like a traditional DAW's. Every score track except backing (Master, always there) is a Playlist track and a Mixer strip with a kind: instrument, audio or bus, a name and a position among the tracks with the same output. A track that outputs to a bus is that bus's member and shows under it, so the Playlist and Mixer show a tree: the tracks on Master by position, each bus followed by its members; a bus may be folded, which only hides its members. An instrument track holds one instrument, its Sampler in playlist.samplers or its PACT instrument in instruments under the track's ID. Its MIDI clips (playlist.placements, at a tick, 960 per beat) play their notes (playlist.patterns): a pattern used by one clip is that clip's own, and clips sharing one are linked copies. Audio clips are score clips on audio tracks. Bus tracks hold no clips. Each track outputs to Master or a bus and sends to buses after its fader, or before it with pre_sends; loops are refused. Mute silences a track and its pre-fader sends; solo keeps each soloed track's path and what feeds it. Edit the source notes, never generated @pattern/ rows. See docs/arrangement.md.",
            "Optional score.meter [beats, unit] groups quarter-note beats into bars for display, the end of the song and new clips. It defaults to [4,4]. It never moves events, but like FL Studio a new meter moves the end to one of its bar lines. PACT plugins hear it as their time signature.",
            "philoop_music::project(path, request) takes one JSON object with op. Use . for unused paths. New outputs must be absent.",
            "Session and Playback expose the stateful session and follow commands in Rust.",
            "Create takes no frames. A song ends on the bar line after its last note or clip, and never before the end of a base project that makes sound. Render requires out for native WAV or store for Batch.",
            "Expected is a workspace token.",
            "Use the captured epoch for transport and the current version for edits. Like a DAW, play and seek start at once: effects start fresh and instruments strike the notes that sound there. A play or seek with jump moves a playing mix, as at the loop point. Frames are zero-based. Stops are exclusive.",
            "For session recovery open as the original actor. Before commit use operation_id with gesture. After a lost reply query receipt by that id or by gesture. Null means no durable receipt yet. Poll and inspect before retrying.",
            "Cold edits sharing actor and gesture consecutively form one global Undo step. Session commit gestures must be unique per actor."
        ],
        "limits":{"preview_frames":1000000,"pull_frames":1000000,"visits":65536,"changes_page":100,"session_pending":128,"follow_events":256}
    })
}
