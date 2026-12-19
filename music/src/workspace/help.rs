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
        ("create","new workspace","rate? project? score? files? playable? shared? authorized?"),
        ("inspect","workspace","expected? offset? actor?"),
        ("token","workspace",""),
        ("historical","workspace","expected"),
        ("changes","workspace","since"),
        ("recover","workspace","expected name out"),
        ("edit","workspace","expected actor edits gesture? files? playable? checked? authorized?"),
        ("undo redo","workspace","expected actor checked? global? playable? authorized?"),
        ("publish","workspace","expected out decision? shared?"),
        ("fork","workspace","expected out shared?"),
        ("bundle","workspace","expected out authorized?"),
        ("source","workspace","expected kind id offset? previous?"),
        ("draft","workspace","expected id spec kind? previous? dependencies? voices? release? params?"),
        ("digest","unused","spec dependencies?"),
        ("build","workspace","expected authorized_digest draft? draft_digest? spec? id? kind? previous? dependencies? voices? release? params?"),
        ("check","workspace","expected authorized candidate? candidates? edits? files?"),
        ("adopt","workspace","expected actor checked authorized candidate? candidates? edits? files?"),
        ("adopt_direct","workspace","expected actor authorized candidate? candidates? edits? files?"),
        ("preview_revert","workspace","expected target authorized?"),
        ("revert","workspace","expected actor target checked authorized?"),
        ("listen","workspace","expected start stop authorized?"),
        ("export","workspace","expected out region? start? stop? tail? authorized?"),
        ("preview","workspace or sealed JSON","expected region? start? stop? edits? targets? authorized? engine? store? base? fresh? retain?"),
        ("render","workspace or sealed JSON","expected out? region? start? stop? tail? edits? authorized? engine? store? base? fresh? targets? retain?"),
        ("play_graph","workspace or sealed JSON","expected authorized? targets? edits?"),
        ("prepare_mix","workspace or sealed JSON","expected out region? start? stop? edits? authorized?"),
        ("mix_route","workspace or sealed JSON","expected bank visits"),
        ("mix_sync","workspace or sealed JSON","expected bank"),
        ("mix_graph","unused","controls"),
        ("inspect_json verify","project JSON","expected?"),
        ("verify_json","project JSON","expected"),
        ("checkout","project JSON","expected out files? shared?"),
        ("save_revision","new project JSON","project score? files? decision? shared?"),
        ("branch","sealed JSON","expected out project? score? files? decision? shared?"),
        ("diff","sealed JSON","expected other other_id"),
        ("open_session","handoff directory",""),
        ("export_session","new handoff directory","revisions shared?"),
        ("arrange","unused","project score"),
        ("apply_edits","unused","score edits"),
        ("beat_frame","unused","score rate beat"),
        ("span","unused","score rate frames interval"),
        ("route","unused","score rate frames visits"),
        ("retime","unused","score rate frames interval new_span"),
        ("calibrate","unused","reference recorded windows max_lag"),
        ("passes","unused","report take region alignment?"),
        ("punch","unused","report take region visit? alignment?"),
        ("import_notes","unused","events instrument prefix?"),
        ("read_midi","SMF","rate"),
        ("import_midi","SMF","rate instrument track? prefix?"),
        ("export_midi","new SMF","rate events"),
        ("note_events","unused","score rate frames instrument"),
        ("capture","trusted Philoop audio executable","plan"),
        ("performance_project monitor_project backing_slices","unused","report source? backing?"),
        ("compare_phrases","unused","clips target? match?"),
        ("analyze","unused","audio rate"),
        ("analyze_wav","WAV",""),
        ("compare_wav","left WAV","right"),
    ]);
    let session = signatures(&[
        ("open", "workspace", "actor expected"),
        (
            "status snapshot poll capture timing levels stop prepare_audition",
            "open session",
            "",
        ),
        ("object", "open session", "kind id"),
        ("prepare", "open session", "authorized? output? pattern?"),
        (
            "play seek",
            "open session",
            "epoch context? version? expected? visits? repeat? visit? frame?",
        ),
        ("repeat", "open session", "epoch repeat"),
        ("pull", "open session", "frames"),
        ("audition_wav", "open session", "epoch path"),
        ("audition_note", "open session", "epoch note"),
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
            "expected range quantum? fade? authorized? bounded?",
        ),
        ("play", "open follower", "repeat?"),
        ("stop retry events status", "open follower", ""),
        ("seek", "open follower", "frame"),
        ("pull try_pull", "open follower", "frames"),
    ]);
    json!({"cold":cold,"--session":session,"--follow":follow,
        "--pcm":signatures(&[("plan","workspace","expected range quantum? fade? authorized? repeat? bounded?")]),
        "usage":[
            "Optional score.playlist is FL Studio's song: channels (instruments or samplers, each sent to one insert or Master, with volume, pan, mute and solo), patterns of notes for any channels (960 ticks per beat), pattern clips as placements at a tick on Playlist tracks 1 to 500, track names and mutes, and markers in ticks. Score tracks are mixer inserts and backing is Master, which sums them. An audio clip shows on a Playlist lane and plays through its insert. Edit the source notes, never generated @pattern/ rows. See docs/arrangement.md.",
            "Optional score.meter [beats, unit] groups quarter-note beats into bars for display, the end of the song and new patterns. It defaults to [4,4]. It never moves events, but like FL Studio a new meter moves the end to one of its bar lines.",
            "philoop-score PATH reads one JSON object with op. Use . for unused paths. New outputs must be absent.",
            "Session and follow modes read one object per line, beginning with open. PCM reads a single plan without op and emits stereo f32 little-endian.",
            "Create takes no frames. A song ends on the bar line after its last note or clip, and never before the end of a base project that makes sound. Inspect with offset requires the current expected token. Render requires out for native WAV or engine and store for Batch.",
            "Expected is a workspace token or sealed revision ID. Check and adopt take candidate or candidates. Build takes a reviewed draft with draft_digest or inline id and spec.",
            "Use the captured epoch for transport and the current version for edits and contextual play or seek. Frames are zero-based. Stops are exclusive.",
            "For session recovery open as the original actor. Before commit use operation_id with gesture. After a lost reply query receipt by that id or by gesture. Null means no durable receipt yet. Poll and inspect before retrying.",
            "Cold edits sharing actor and gesture consecutively form one global Undo step. Session commit gestures must be unique per actor."
        ],
        "limits":{"preview_frames":1000000,"pull_frames":1000000,"visits":65536,"changes_page":100,"session_pending":128,"follow_events":256}
    })
}
