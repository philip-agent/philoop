//! A single project, exercised through the same requests as the desktop.
//! After Hours follows FL Studio: the Kick, Snare and Hat Samplers and the
//! Glass Keys, Velvet Pad, Sub Bass and Ripple Arp voices each play through
//! inserts 1 to 7, and the Pocket and Glass patterns play on Playlist
//! tracks 1 and 2 for eight bars of 96,000 frames.
use anyhow::{Context, Result};
use philoop::Desk;
use serde_json::{json, Value};
use std::path::Path;

const BAR: usize = 96000;

fn song(dir: &Path) -> Result<(Desk, Value)> {
    let path = dir.join("song.sqlite");
    let mut desk = Desk::default();
    let v = desk.request(
        &json!({"op":"new","playlist":true,"demo":true,"bpm":120,"path":path}),
        false,
    )?;
    Ok((desk, v))
}
fn hear(desk: &Desk, v: &Value) -> Result<Vec<[f32; 2]>> {
    desk.preview(v["token"].as_str().unwrap(), &json!([0, 768000]))
}
/// One operation on the current token.
fn act(desk: &mut Desk, mut cmd: Value, v: &Value) -> Result<Value> {
    cmd["token"] = v["token"].clone();
    desk.request(&cmd, false)
}
fn reverse(desk: &mut Desk, v: &Value, target: &Value) -> Result<Value> {
    desk.request(
        &json!({"op":"reverse_edit","token":v["token"],"target":target["token"]}),
        false,
    )
}
/// A note of a pattern as the score has it, with new fields.
fn note(v: &Value, pattern: &str, id: &str, change: Value) -> Value {
    let mut n = v["score"]["playlist"]["patterns"][pattern]["events"][id].clone();
    for (key, value) in change.as_object().unwrap() {
        n[key] = value.clone();
    }
    n
}
fn silent(audio: &[[f32; 2]]) -> bool {
    audio.iter().all(|f| *f == [0.; 2])
}

#[test]
fn a_pattern_plays_its_channels_on_any_playlist_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let original = hear(&desk, &v)?;
    // Playlist tracks are lanes for clips. A clip on another track sounds
    // the same, as in FL Studio.
    let moved = act(
        &mut desk,
        json!({"op":"move_clip","placement":"glass.8","track":5}),
        &v,
    )?;
    assert_eq!(
        moved["score"]["playlist"]["placements"]["glass.8"],
        json!({"pattern":"glass","tick":26880,"track":5})
    );
    assert_eq!(hear(&desk, &moved)?, original);
    // Later, past the End, the song grows by a bar.
    let later = act(
        &mut desk,
        json!({"op":"move_clip","placement":"glass.8","tick":30720}),
        &moved,
    )?;
    assert_eq!(later["frames"], 9 * BAR);
    let late = desk.preview(later["token"].as_str().unwrap(), &json!([0, 9 * BAR]))?;
    assert_eq!(late[..7 * BAR], original[..7 * BAR]);
    assert_ne!(late[7 * BAR..8 * BAR], original[7 * BAR..]);
    // A note changed in the pattern plays in every clip of it.
    let lower = note(&v, "glass", "key0", json!({"pitch":57}));
    let edited = act(
        &mut desk,
        json!({"op":"notes","pattern":"glass","set":{"key0":lower}}),
        &later,
    )?;
    let shared = desk.preview(edited["token"].as_str().unwrap(), &json!([0, 9 * BAR]))?;
    assert_ne!(late[..BAR], shared[..BAR]);
    assert_ne!(late[8 * BAR..], shared[8 * BAR..]);
    // Glass Keys sent straight to Master skips insert 4 and its Colour.
    let routed = act(
        &mut desk,
        json!({"op":"channel","channel":"keys","insert":"master"}),
        &edited,
    )?;
    assert_eq!(routed["score"]["tracks"]["4"]["instruments"], json!([]));
    assert_eq!(
        routed["score"]["tracks"]["backing"]["instruments"],
        json!(["keys"])
    );
    let direct = desk.preview(routed["token"].as_str().unwrap(), &json!([0, 9 * BAR]))?;
    assert_ne!(direct[..BAR], shared[..BAR]);
    // Every change reverses on its own.
    let mut back = routed.clone();
    for target in [&routed, &edited, &later, &moved] {
        back = reverse(&mut desk, &back, target)?;
    }
    assert_eq!(back["score"]["playlist"], v["score"]["playlist"]);
    assert_eq!(back["score"]["tracks"], v["score"]["tracks"]);
    assert_eq!(hear(&desk, &back)?, original);
    Ok(())
}

#[test]
fn delete_a_pattern_with_every_clip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let original = hear(&desk, &v)?;
    // Like FL Studio, deleting Glass takes all eight clips with it.
    let deleted = act(
        &mut desk,
        json!({"op":"delete_pattern","pattern":"glass"}),
        &v,
    )?;
    let list = &deleted["score"]["playlist"];
    assert!(list["patterns"].get("glass").is_none());
    let placements = list["placements"].as_object().unwrap();
    assert!(placements.values().all(|p| p["pattern"] == "pocket"));
    assert_eq!(placements.len(), 8);
    let without = hear(&desk, &deleted)?;
    assert_ne!(original, without);
    // Undo brings it back with every clip.
    let back = reverse(&mut desk, &deleted, &deleted)?;
    assert_eq!(back["score"]["playlist"], v["score"]["playlist"]);
    assert_eq!(hear(&desk, &back)?, original);
    // It sounds as if each clip had been deleted by hand, one edit each.
    let operations: Vec<Value> = (1..=8)
        .map(|n| json!({"op":"delete_clip","placement":format!("glass.{n}")}))
        .collect();
    let by_hand = desk.request(
        &json!({"op":"sequence","token":back["token"],"operations":operations}),
        false,
    )?;
    assert_eq!(by_hand["receipts"].as_array().unwrap().len(), 8);
    let by_hand = desk.request(&json!({"op":"inspect"}), false)?;
    assert!(by_hand["score"]["playlist"]["patterns"]["glass"].is_object());
    assert_eq!(hear(&desk, &by_hand)?, without);
    let unknown = act(
        &mut desk,
        json!({"op":"delete_pattern","pattern":"gone"}),
        &by_hand,
    );
    assert!(format!("{:#}", unknown.unwrap_err()).contains("Unknown pattern"));
    Ok(())
}

/// An agent hears one pattern on its own, as FL Studio's pattern mode plays
/// it, through the same shared session.
#[test]
fn an_agent_monitor_loops_one_pattern_through_the_mixer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let path = dir.path().join("song.sqlite");
    let refused = desk.request(
        &json!({"op":"start_monitor","token":v["token"],"pattern":"glass","visits":[[0,4096]]}),
        false,
    );
    assert!(format!("{:#}", refused.unwrap_err()).contains("Omit visits"));
    let pulls = |desk: &mut Desk, m: &Value, passes: usize| -> Result<Vec<[f32; 2]>> {
        let mut heard: Vec<[f32; 2]> = vec![];
        let mut token = m["token"].clone();
        for _ in 0..2 * passes {
            let pull = desk.request(&json!({"op":"pull","token":token,"frames":48000}), false)?;
            heard.extend(serde_json::from_value::<Vec<[f32; 2]>>(
                pull["audio"].clone(),
            )?);
            token = pull["state"]["token"].clone();
        }
        Ok(heard)
    };
    let m = desk.request(
        &json!({"op":"start_monitor","token":v["token"],"pattern":"glass"}),
        false,
    )?;
    // Two passes of the one-bar pattern.
    let heard = pulls(&mut desk, &m, 2)?;
    // The shared session's pattern mode, as the desktop will play it.
    let mut s =
        philoop_music::Session::open_native(&path, "check", philoop_music::Stop::default())?;
    s.prepare_pattern(
        "glass",
        128,
        philoop_music::Output::Manual,
        philoop::starter::registry(),
    )?;
    let state = s.status();
    s.command(json!({"op":"play","epoch":0,"repeat":true,"context":true,
        "version":state["version"],"expected":state["token"]}))?;
    let alone = s.pull(2 * BAR)?;
    assert_eq!(heard, alone);
    // It is Glass alone, never the whole song.
    assert_ne!(heard[..BAR], hear(&desk, &v)?[..BAR]);
    assert!(heard.iter().any(|x| x[0].abs() > 0.01));
    // It plays through the normal mixer: with insert 4 muted, it is silent.
    let muted = act(&mut desk, json!({"op":"insert","insert":4,"mute":true}), &v)?;
    let m = desk.request(
        &json!({"op":"start_monitor","token":muted["token"],"pattern":"glass"}),
        false,
    )?;
    assert!(silent(&pulls(&mut desk, &m, 1)?));
    Ok(())
}

#[test]
fn audio_lands_on_its_playlist_track_and_insert() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let original = hear(&desk, &v)?;
    let wav = dir
        .path()
        .join(v["score"]["takes"]["Kick"].as_str().unwrap());
    let error = format!(
        "{:#}",
        act(
            &mut desk,
            json!({"op":"import","path":wav,"start":0,"lane":2}),
            &v
        )
        .unwrap_err()
    );
    assert!(error.contains("Unexpected field lane"), "{error}");
    // Like a drop on FL Studio's Playlist: on track 3, through insert 2.
    let onto = act(
        &mut desk,
        json!({"op":"import","path":wav,"start":96000,"track":3,"insert":2}),
        &v,
    )?;
    assert_eq!(onto["id"], "kick");
    assert_eq!(
        onto["score"]["clips"]["kick"],
        json!({"take":"Kick 2","span":[96000,115200],"lane":3,"track":"2"})
    );
    assert_eq!(onto["score"]["tracks"], v["score"]["tracks"]);
    assert_ne!(hear(&desk, &onto)?, original);
    // A muted Playlist track silences its audio clips too.
    let muted = act(
        &mut desk,
        json!({"op":"arrange","edits":[{"path":["playlist","tracks","3"],"value":{"mute":true}}]}),
        &onto,
    )?;
    assert_eq!(hear(&desk, &muted)?, original);
    // Without a track or insert it lands on track 1 and plays into Master.
    // An insert that never changed appears for it.
    let first = act(
        &mut desk,
        json!({"op":"import","path":wav,"start":0}),
        &muted,
    )?;
    assert_eq!(
        first["score"]["clips"]["kick-2"],
        json!({"take":"Kick 3","span":[0,19200]})
    );
    let fresh = act(
        &mut desk,
        json!({"op":"import","path":wav,"start":0,"insert":9}),
        &first,
    )?;
    assert_eq!(fresh["score"]["tracks"]["9"], json!({}));
    assert_eq!(fresh["score"]["clips"]["kick-3"]["track"], "9");
    // Moving an audio clip is a score edit of its lane and insert.
    let moved = act(
        &mut desk,
        json!({"op":"arrange","edits":[
            {"path":["clips","kick","lane"],"value":4},
            {"path":["clips","kick","track"],"value":"9"}]}),
        &fresh,
    )?;
    assert_eq!(moved["score"]["clips"]["kick"]["lane"], 4);
    assert!(act(
        &mut desk,
        json!({"op":"import","path":wav,"start":0,"track":501}),
        &moved
    )
    .is_err());
    Ok(())
}

#[test]
fn a_shared_pattern_and_a_unique_ending_survive_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    assert_eq!(v["score"]["clips"], json!({}));
    assert_eq!(v["score"]["notes"], json!({}));
    let original = hear(&desk, &v)?;
    let fill = json!({"channel":"snare","tick":1920,"duration":240,"pitch":60,"velocity":110});
    let a = act(
        &mut desk,
        json!({"op":"notes","pattern":"pocket","set":{"fill":fill}}),
        &v,
    )?;
    let shared = hear(&desk, &a)?;
    for bar in 0..8 {
        let at = bar * BAR + 48000;
        assert_ne!(original[at..at + 500], shared[at..at + 500]);
    }
    // A stale token changes nothing.
    let stale = act(
        &mut desk,
        json!({"op":"make_unique","placement":"pocket.8","id":"ending"}),
        &v,
    );
    assert!(stale.is_err());
    // Make unique gives the last clip its own copy. It sounds the same.
    let b = act(
        &mut desk,
        json!({"op":"make_unique","placement":"pocket.8","id":"ending"}),
        &a,
    )?;
    assert_eq!(
        b["score"]["playlist"]["patterns"]["ending"]["name"],
        "Pocket #2"
    );
    assert_eq!(shared, hear(&desk, &b)?);
    // Its fill moves alone. Markers count ticks.
    let later = note(&b, "ending", "fill", json!({"tick":1970}));
    let moves = act(
        &mut desk,
        json!({"op":"sequence","operations":[
            {"op":"notes","pattern":"ending","set":{"fill":later}},
            {"op":"arrange","edits":[{"path":["playlist","markers","Turn"],"value":28800}]}
        ]}),
        &b,
    )?;
    let c = desk.request(&json!({"op":"inspect"}), false)?;
    assert_eq!(c["token"], moves["token"]);
    let last = hear(&desk, &c)?;
    assert_eq!(shared[..720000], last[..720000]);
    assert_ne!(shared[720000..], last[720000..]);
    let mut other = Desk::default();
    let reopened = other.request(
        &json!({"op":"open","path":dir.path().join("song.sqlite")}),
        false,
    )?;
    assert_eq!(last, hear(&other, &reopened)?);
    let peer = other.request(
        &json!({"op":"arrange","token":c["token"],"edits":[{"path":["playlist","markers","End"],"value":30719}]}),
        false,
    )?;
    // Undo both moves around the peer's marker.
    let mut head = peer.clone();
    for receipt in moves["receipts"].as_array().unwrap().iter().rev() {
        head = desk.request(
            &json!({"op":"reverse_edit","token":head["token"],"target":receipt}),
            false,
        )?;
    }
    assert_eq!(head["score"]["playlist"]["markers"]["End"], 30719);
    assert_eq!(head["score"]["playlist"]["markers"]["Turn"], 15360);
    assert_eq!(shared, hear(&desk, &head)?);
    Ok(())
}

#[test]
fn undo_keeps_a_peers_other_hit_in_a_shared_pattern() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut first, start) = song(dir.path())?;
    let mut peer = Desk::default();
    peer.request(
        &json!({"op":"open","path":dir.path().join("song.sqlite")}),
        false,
    )?;
    let edit = |v: &Value, key: &str, velocity: u8| {
        json!({"op":"notes","token":v["token"],"pattern":"pocket",
            "set":{key:note(v, "pocket", key, json!({"velocity":velocity}))}})
    };
    let kick = first.request(&edit(&start, "kick-0", 42), false)?;
    let snare = peer.request(&edit(&kick, "snare-4", 87), false)?;
    let undo = first.request(
        &json!({"op":"reverse_edit","token":snare["token"],"target":kick["token"]}),
        false,
    )?;
    let hits = &undo["score"]["playlist"]["patterns"]["pocket"]["events"];
    assert_eq!(hits["kick-0"]["velocity"], 105);
    assert_eq!(hits["snare-4"]["velocity"], 87);
    let changed = peer.request(&edit(&undo, "kick-0", 78), false)?;
    assert!(first
        .request(
            &json!({"op":"reverse_edit","token":changed["token"],"target":undo["token"]}),
            false
        )
        .is_err());
    assert_eq!(
        peer.request(&json!({"op":"inspect"}), false)?["token"],
        changed["token"]
    );
    Ok(())
}

#[test]
fn waveform_edits_keep_independent_beat_and_frame_endpoints() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, song) = song(dir.path())?;
    let clips = desk.request(
        &json!({"op":"arrange","token":song["token"],"edits":[
            {"path":["clips","beats"],"value":{"take":"Kick","span":[{"beat":1},{"beat":2}]}},
            {"path":["clips","mixed"],"value":{"take":"Snare","span":[12000,{"beat":1}]}}
        ]}),
        false,
    )?;
    let trimmed = desk.request(
        &json!({"op":"arrange","token":clips["token"],"edits":[
            {"path":["clips","beats","span"],"frames":[24000,36000]},
            {"path":["clips","mixed","span"],"frames":[36000,48000]}
        ]}),
        false,
    )?;
    assert_eq!(
        trimmed["score"]["clips"]["beats"]["span"][0],
        json!({"beat":1})
    );
    assert_eq!(trimmed["score"]["clips"]["mixed"]["span"][0], 36000);
    let faster = desk.request(
        &json!({"op":"arrange","token":trimmed["token"],"edits":[
            {"path":["tempo"],"value":[[0,150]]}
        ]}),
        false,
    )?;
    let score = &faster["score"];
    let bounds = |id: &str| philoop_music::span(score, 48000, 768000, &score["clips"][id]["span"]);
    assert_eq!(bounds("beats")?, [19200, 28800]);
    assert_eq!(bounds("mixed")?, [36000, 38400]);
    Ok(())
}

#[test]
fn streaming_limits_are_checked_in_both_edit_orders() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, start) = song(dir.path())?;
    let wav = dir.path().join("long.wav");
    std::fs::write(
        &wav,
        philoop::listen::wav(48000, &vec![[0.05, 0.03]; 288000], true)?,
    )?;
    // The Hat Sampler plays its whole sample for each note.
    let hits = |token: &Value, count: usize| {
        let events = (0..count)
            .map(|i| {
                (
                    format!("hat{i}"),
                    json!({"channel":"hat","pitch":60,"tick":192*i,"duration":120,"velocity":90}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        json!({"op":"arrange","token":token,"edits":[
            {"path":["playlist","patterns","pocket","events"],"value":events}
        ]})
    };
    let load = |token: &Value| json!({"op":"load_sample","token":token,"channel":"hat","file":wav});
    let refuse = |desk: &mut Desk, cmd: Value| -> Result<()> {
        let err = desk.request(&cmd, false).unwrap_err();
        assert!(
            format!("{err:#}").contains("too many streamed intervals"),
            "{err:#}"
        );
        assert_eq!(
            desk.request(&json!({"op":"inspect"}), false)?["token"],
            cmd["token"]
        );
        Ok(())
    };
    let many = desk.request(&hits(&start["token"], 17), false)?;
    refuse(&mut desk, load(&many["token"]))?;
    let fewer = desk.request(&hits(&many["token"], 16), false)?;
    let full = desk.request(&load(&fewer["token"]), false)?;
    let before = hear(&desk, &full)?;
    refuse(&mut desk, hits(&full["token"], 17))?;
    assert_eq!(before, hear(&desk, &full)?);
    Ok(())
}

#[test]
fn playlist_refuses_destructive_or_unplayable_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, state) = song(dir.path())?;
    let source = &state["score"]["instruments"]["keys"]["source"];
    assert!(source.is_string());
    for (edit, reason) in [
        (
            json!({"path":["takes","idle"],"value":source}),
            "mono or stereo WAV",
        ),
        (
            json!({"path":["takes","Kick"],"value":source}),
            "mono or stereo WAV",
        ),
        (json!({"path":["playlist"]}), "Keep the Playlist"),
        (
            json!({"path":["clips","extra"],"value":{"take":"Kick","span":[0,12000],"gain":1e100}}),
            "Clip gain",
        ),
        (
            json!({"path":["playlist","channels","keys"]}),
            "needs a channel",
        ),
    ] {
        let err = desk
            .request(
                &json!({"op":"arrange","edits":[edit],"token":state["token"]}),
                false,
            )
            .unwrap_err();
        assert!(format!("{err:#}").contains(reason), "{err:#}");
        assert_eq!(
            desk.request(&json!({"op":"inspect"}), false)?["token"],
            state["token"]
        );
    }
    Ok(())
}

#[test]
fn inactive_patch_edits_cannot_break_a_reconnect() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, live) = song(dir.path())?;
    let original = hear(&desk, &live)?;
    let mut graph = live["score"]["effects"]["colour"]["graph"].clone();
    graph["nodes"]["warm_l"]["input"] = json!("warm_l");
    let reject = |desk: &mut Desk, state: &Value, reason: &str| -> Result<()> {
        for cmd in [
            json!({"op":"edit_patch","id":"colour","graph":graph,"token":state["token"]}),
            json!({"op":"arrange","token":state["token"],"edits":[
                {"path":["effects","colour","graph"],"value":graph}
            ]}),
        ] {
            let err = desk.request(&cmd, false).unwrap_err();
            assert!(format!("{err:#}").contains(reason), "{err:#}");
            assert_eq!(
                desk.request(&json!({"op":"inspect"}), false)?["token"],
                state["token"]
            );
        }
        Ok(())
    };
    reject(&mut desk, &live, "cycle")?;
    // Bypassed on insert 4, the Colour patch is still checked before an edit.
    let route = |state: &Value, effects: Value| {
        json!({"op":"arrange","token":state["token"],
        "edits":[{"path":["tracks","4","effects"],"value":effects}]})
    };
    let bypassed = desk.request(&route(&live, json!([])), false)?;
    assert_ne!(hear(&desk, &bypassed)?, original);
    reject(&mut desk, &bypassed, "cycle")?;
    let connected = desk.request(&route(&bypassed, json!(["colour"])), false)?;
    assert_eq!(hear(&desk, &connected)?, original);
    Ok(())
}

#[test]
fn invalid_pattern_is_atomic() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    for (field, value) in [
        ("instrument", json!(["kick", "keys"])),
        ("clips", json!({})),
        ("patterns", json!({})),
        ("track", json!(1)),
        ("length", json!(3840)),
        ("name", json!(" ")),
        (
            "events",
            json!({"bad":{"channel":"kick","tick":2,"pitch":111,"velocity":0,"duration":500}}),
        ),
        (
            "events",
            json!({"bare":{"tick":0,"pitch":60,"velocity":90,"duration":240}}),
        ),
        (
            "events",
            json!({"lost":{"channel":"gone","tick":0,"pitch":60,"velocity":90,"duration":240}}),
        ),
    ] {
        let result=desk.request(&json!({"op":"arrange","token":v["token"],"edits":[{"path":["playlist","patterns","pocket",field],"value":value}]}),false);
        assert!(result.is_err(), "{field} {value}");
    }
    assert_eq!(
        desk.request(&json!({"op":"inspect"}), false)?["token"],
        v["token"]
    );
    Ok(())
}

#[test]
fn automation_and_nested_undo_on_an_insert_effect() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let before = hear(&desk, &v)?;
    let p = json!([
        "effects",
        "colour",
        "graph",
        "nodes",
        "Brightness",
        "events"
    ]);
    let automate = |token: &Value, v| json!({"op":"arrange","token":token,"edits":[{"path":p,"value":[{"frame":672000,"value":v,"ramp":96000}]}]});
    let a = desk.request(&automate(&v["token"], 260), false)?;
    let changed = hear(&desk, &a)?;
    assert_eq!(changed[..672000], before[..672000]);
    assert_ne!(changed[672000..], before[672000..]);
    let b = desk.request(&automate(&a["token"], 1600), false)?;
    let reverse = |from: &Value, target: &Value| json!({"op":"reverse_edit","token":from["token"],"target":target["token"]});
    assert!(desk.request(&reverse(&b, &a), false).is_err());
    let ub = desk.request(&reverse(&b, &b), false)?;
    let ua = desk.request(&reverse(&ub, &a), false)?;
    assert_eq!(ua["digest"], v["digest"]);
    let ra = desk.request(&reverse(&ua, &ua), false)?;
    let rb = desk.request(&reverse(&ra, &ub), false)?;
    assert_eq!(rb["digest"], b["digest"]);
    Ok(())
}

#[test]
fn markers_leave_tails_intact() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let pickup = json!({"channel":"snare","tick":3839,"duration":120,"pitch":60,"velocity":127});
    let a = act(
        &mut desk,
        json!({"op":"notes","pattern":"pocket","set":{"pickup":pickup}}),
        &v,
    )?;
    let before = hear(&desk, &a)?;
    let b = desk.request(
        &json!({"op":"arrange","token":a["token"],"edits":[
            {"path":["playlist","markers","Turn"],"value":3840},
            {"path":["playlist","markers","Opening"]}
        ]}),
        false,
    )?;
    assert_eq!(before, hear(&desk, &b)?);
    assert_eq!(
        desk.preview(b["token"].as_str().unwrap(), &json!([95940, 97000]))?,
        before[95940..97000]
    );
    Ok(())
}

#[test]
fn meter_regroups_bars_without_moving_sound() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    assert!(v["score"].get("meter").is_none());
    let before = hear(&desk, &v)?;
    for bad in [
        json!([3, 3]),
        json!([0, 4]),
        json!([7, 32]),
        json!("3/4"),
        json!(null),
    ] {
        let rejected = desk.request(
            &json!({"op":"arrange","token":v["token"],"edits":[{"path":["meter"],"value":bad}]}),
            false,
        );
        let error = format!("{:#}", rejected.unwrap_err());
        assert!(error.contains("meter"), "{error}");
    }
    let waltz = desk.request(
        &json!({"op":"arrange","token":v["token"],"edits":[{"path":["meter"],"value":[3,4]}]}),
        false,
    )?;
    assert_eq!(waltz["score"]["meter"], json!([3, 4]));
    assert_eq!(waltz["score"]["playlist"], v["score"]["playlist"]);
    assert_eq!(before, hear(&desk, &waltz)?);
    let reopened = Desk::default().request(
        &json!({"op":"open","path":dir.path().join("song.sqlite")}),
        false,
    )?;
    assert_eq!(reopened["score"]["meter"], json!([3, 4]));
    let prior = desk.request(
        &json!({"op":"source","token":waltz["token"],"offset":-1}),
        false,
    )?;
    assert!(prior["differences"].to_string().contains("meter"));
    let undo = reverse(&mut desk, &waltz, &waltz)?;
    assert!(undo["score"].get("meter").is_none());
    assert_eq!(before, hear(&desk, &undo)?);
    // A score without a Playlist accepts the same setting through edit.
    let classic = desk.request(
        &json!({"op":"new","playlist":false,"bpm":90,"path":dir.path().join("classic.sqlite")}),
        false,
    )?;
    let compound = desk.request(
        &json!({"op":"edit","token":classic["token"],"edits":[{"path":["meter"],"value":[6,8]}]}),
        false,
    )?;
    assert_eq!(compound["score"]["meter"], json!([6, 8]));
    Ok(())
}

#[test]
fn first_audio_rows_on_a_minimal_playlist() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.sqlite");
    let mut desk = Desk::default();
    let v = desk.request(
        &json!({"op":"new","playlist":true,"bpm":120,"path":path}),
        false,
    )?;
    let wav = dir.path().join("hit.wav");
    std::fs::write(&wav, philoop::listen::wav(48000, &[[0.5; 2]; 4800], false)?)?;
    // FL Studio's empty project needs no takes or clips at all.
    let a = act(
        &mut desk,
        json!({"op":"arrange","edits":[{"path":["clips"]},{"path":["takes"]}]}),
        &v,
    )?;
    assert!(a["score"].get("clips").is_none() && a["score"].get("takes").is_none());
    for cmd in [
        json!({"op":"load_sample","channel":"sampler","file":wav}),
        json!({"op":"add_channel","kind":"sampler","voice":"Kick"}),
        json!({"op":"import","path":wav,"start":1000}),
    ] {
        let now = desk.request(&json!({"op":"inspect"}), false)?;
        let b = act(&mut desk, cmd, &now)?;
        assert!(b["score"]["takes"].is_object());
        let restored = reverse(&mut desk, &b, &b)?;
        assert_eq!(restored["digest"], a["digest"]);
    }
    Ok(())
}

#[test]
fn a_scoped_snare_and_a_shared_choice_survive_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let path = desk.path()?.to_owned();
    let selection = json!({"pattern":"pocket","event":"snare-4","placement":"pocket.8"});
    let request = philoop::harness::task(
        &path,
        &v,
        &json!({"text":"Soften this hit","selection":selection}),
    )?;
    philoop::harness::verify_request(&path, &request)?;
    let old = hear(&desk, &v)?;
    // FL Studio's way to change one clip: Make unique, then edit its notes.
    let soft = note(&v, "pocket", "snare-4", json!({"velocity":39}));
    let done = act(
        &mut desk,
        json!({"op":"sequence","operations":[
            {"op":"make_unique","placement":request["selection"]["placement"],"id":"ending"},
            {"op":"notes","pattern":"ending","set":{"snare-4":soft}}
        ]}),
        &v,
    )?;
    let receipts = done["receipts"].as_array().unwrap().clone();
    assert_eq!(receipts.len(), 2);
    let unique = desk.request(
        &json!({"op":"source","token":done["token"],"offset":-1}),
        false,
    )?;
    assert!(unique["differences"].to_string().contains("ending"));
    let change = desk.request(&json!({"op":"inspect"}), false)?;
    let changed = hear(&desk, &change)?;
    assert!(old[..696000] == changed[..696000]);
    assert!(old[696000..708000] != changed[696000..708000]);
    assert!(old[708000..] == changed[708000..]);
    // Undo and redo each gesture after reopening.
    let mut after_unique = v["score"].clone();
    after_unique["playlist"]["patterns"]["ending"] =
        json!({"name":"Pocket #2","events":v["score"]["playlist"]["patterns"]["pocket"]["events"]});
    after_unique["playlist"]["placements"]["pocket.8"]["pattern"] = json!("ending");
    let mut current = change.clone();
    for (stack, expected) in [
        (0, &after_unique),
        (0, &v["score"]),
        (1, &after_unique),
        (1, &change["score"]),
    ] {
        desk = Desk::default();
        let opened = desk.request(&json!({"op":"open","path":path}), false)?;
        assert_eq!(current["token"], opened["token"]);
        let h = desk.request(
            &json!({"op":"edit_history","token":current["token"]}),
            false,
        )?;
        let target = h["history"][stack].as_array().unwrap().last().unwrap();
        current = desk.request(
            &json!({"op":"reverse_edit","target":target,"token":current["token"]}),
            false,
        )?;
        assert_eq!(current["score"], *expected);
    }
    // A shared change and a fader in one sequence, each its own receipt.
    let shared = note(&v, "pocket", "snare-4", json!({"velocity":39}));
    let done = desk.request(
        &json!({"op":"sequence","token":current["token"],"operations":[
            {"op":"notes","pattern":"pocket","set":{"snare-4":shared}},
            {"op":"insert","insert":"master","gain":0.6}
        ]}),
        false,
    )?;
    assert_eq!(done["receipts"].as_array().unwrap().len(), 2);
    let undone = desk.request(
        &json!({"op":"reverse_edit","token":done["token"],"target":done["receipts"][1]}),
        false,
    )?;
    let all = hear(&desk, &undone)?;
    for bar in 0..7 {
        let start = bar * BAR + 24000;
        assert!(all[start..start + 512] != old[start..start + 512]);
    }
    Ok(())
}

#[test]
fn take_comparison_keeps_conflicts_and_unrelated_choices() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut main, v) = song(dir.path())?;
    let other = dir.path().join("alternate.sqlite");
    let alt = main.request(
        &json!({"op":"branch_take","token":v["token"],"path":other}),
        false,
    )?;
    let mut agent = Desk::default();
    let opened = agent.request(&json!({"op":"open","path":other}), false)?;
    assert_eq!(opened["token"], alt["token"]);
    assert_eq!(opened["links"][0]["child"], false);
    // The Kick insert's fader.
    let ride = |x: f64| json!({"op":"insert","insert":1,"gain":x});
    let soft = note(&v, "pocket", "snare-4", json!({"velocity":45}));
    let done = agent.request(
        &json!({"op":"sequence","token":alt["token"],"operations":[
            ride(0.25),
            {"op":"notes","pattern":"pocket","set":{"snare-4":soft}}
        ]}),
        false,
    )?;
    assert_eq!(done["receipts"].as_array().unwrap().len(), 2);
    assert_eq!(
        main.request(&json!({"op":"inspect"}), false)?["score"],
        v["score"]
    );
    let mut human = ride(0.9);
    human["token"] = v["token"].clone();
    let current = main.request(&human, false)?;
    let path = main.path()?.to_owned();
    main = Desk::default();
    let reopened = main.request(&json!({"op":"open","path":path}), false)?;
    let link = &reopened["links"][0];
    let mut request = json!({"op":"compare_take","token":current["token"],"name":link["name"],"identity":link["identity"]});
    let diff = main.request(&request, false)?;
    let choices = diff["comparison"]["choices"].as_array().unwrap();
    assert_eq!(choices.len(), 2);
    let conflict = choices.iter().position(|v| v["conflict"] == true).unwrap();
    assert_eq!(
        choices[conflict]["edit"]["path"],
        json!(["tracks", "1", "gain"])
    );
    request["op"] = json!("adopt_take");
    request["choices"] = json!([conflict]);
    request["source"] = done["token"].clone();
    assert!(main.request(&request, false).is_err());
    request["choices"] = json!((0..choices.len())
        .filter(|&i| i != conflict)
        .collect::<Vec<_>>());
    let result = main.request(&request, false)?;
    assert_eq!(result["score"]["tracks"]["1"]["gain"], 0.9);
    let original = agent.request(&json!({"op":"inspect"}), false)?;
    assert_eq!(result["score"]["playlist"], original["score"]["playlist"]);
    assert_eq!(original["score"]["tracks"]["1"]["gain"], 0.25);
    assert!(main.request(&request, false).is_err());
    Ok(())
}

/// A take that gives one clip its own pattern and another that changes the
/// shared pattern merge in either order. Like FL Studio, the unique clip
/// keeps the notes it had when it was made.
#[test]
fn a_unique_clip_and_a_shared_change_merge_both_ways() -> Result<()> {
    for unique_first in [false, true] {
        let dir = tempfile::tempdir()?;
        let (mut parent, base) = song(dir.path())?;
        let path = parent.path()?.to_owned();
        let kick = |v: &Value, velocity: u8| json!({"op":"notes","pattern":"pocket","set":{"kick-0":note(v, "pocket", "kick-0", json!({"velocity":velocity}))}});
        let snare = note(&base, "pocket", "snare-4", json!({"velocity":41}));
        let mut children = vec![];
        for (name, operations) in [
            ("shared", json!([kick(&base, 18)])),
            (
                "unique",
                json!([
                    {"op":"make_unique","placement":"pocket.8","id":"ending"},
                    {"op":"notes","pattern":"ending","set":{"snare-4":snare}}
                ]),
            ),
            ("overlap", json!([kick(&base, 22)])),
        ] {
            let file = dir.path().join(format!("{name}.sqlite"));
            parent.request(
                &json!({"op":"branch_take","token":base["token"],"path":file}),
                false,
            )?;
            let mut child = Desk::default();
            let v = child.request(&json!({"op":"open","path":file}), false)?;
            child.request(
                &json!({"op":"sequence","token":v["token"],"operations":operations}),
                false,
            )?;
            let after = child.request(&json!({"op":"inspect"}), false)?;
            children.push((format!("{name}.sqlite"), file, after));
        }
        let compare = |c: &mut Desk, head: &Value, i: usize| -> Result<Value> {
            let (name, _, source) = &children[i];
            let identity = source["token"].as_str().unwrap().split_once('.').unwrap().0;
            let mut r = c.request(
                &json!({"op":"compare_take","token":head["token"],"name":name,"identity":identity}),
                false,
            )?["comparison"]
                .clone();
            r["op"] = json!("adopt_take");
            r["choices"] = json!((0..r["choices"].as_array().unwrap().len()).collect::<Vec<_>>());
            Ok(r)
        };
        let first = usize::from(unique_first);
        let mut head = base.clone();
        let mut adoptions = vec![];
        for index in [first, 1 - first] {
            let all = compare(&mut parent, &head, index)?;
            if index == 1 {
                // The new pattern and the clip that plays it go together.
                for i in [0, 1] {
                    let mut part = all.clone();
                    part["choices"] = json!([i]);
                    assert!(parent.request(&part, false).is_err());
                    assert_eq!(philoop::snapshot(&path, None)?["score"], head["score"]);
                }
            }
            head = parent.request(&all, false)?;
            adoptions.push(head.clone());
            assert!(parent.request(&all, false).is_err());
        }
        // Bars 1 to 7 play Pocket with the softer kick. Bar 8 plays its own
        // copy, made before that change, with its softer snare.
        let p = &head["score"]["playlist"];
        assert_eq!(p["patterns"]["pocket"]["events"]["kick-0"]["velocity"], 18);
        assert_eq!(
            p["patterns"]["pocket"]["events"]["snare-4"]["velocity"],
            105
        );
        assert_eq!(p["placements"]["pocket.8"]["pattern"], "ending");
        assert_eq!(p["patterns"]["ending"]["events"]["kick-0"]["velocity"], 105);
        assert_eq!(p["patterns"]["ending"]["events"]["snare-4"]["velocity"], 41);
        let audio = hear(&parent, &head)?;
        let shared = philoop_music::render(
            &children[0].1,
            children[0].2["token"].as_str().unwrap(),
            0,
            768000,
            philoop::starter::registry(),
        )?;
        let unique = philoop_music::render(
            &children[1].1,
            children[1].2["token"].as_str().unwrap(),
            0,
            768000,
            philoop::starter::registry(),
        )?;
        assert_eq!(audio[..7 * BAR], shared[..7 * BAR]);
        assert_eq!(audio[7 * BAR..], unique[7 * BAR..]);
        // The overlapping kick conflicts with the one kept.
        let conflict = compare(&mut parent, &head, 2)?;
        assert!(parent.request(&conflict, false).is_err());
        assert_eq!(philoop::snapshot(&path, None)?["token"], head["token"]);
        for (name, file, child) in &children {
            let after = philoop::snapshot(file, None)?;
            assert_eq!(child["token"], after["token"], "{name}");
            assert_eq!(child["score"], after["score"]);
        }
        // Each adoption reverses on its own after reopening.
        let mut fresh = Desk::default();
        let mut undo = fresh.request(&json!({"op":"open","path":path}), false)?;
        for adopted in adoptions.iter().rev() {
            undo = reverse(&mut fresh, &undo, adopted)?;
        }
        assert_eq!(undo["score"], base["score"]);
        eprintln!("Unique first {unique_first}: 768000 frames match both takes after adoption");
    }
    Ok(())
}

#[test]
fn selective_undo_keeps_a_unique_clips_own_notes() -> Result<()> {
    for unique in [false, true] {
        let dir = tempfile::tempdir()?;
        let (mut desk, base) = song(dir.path())?;
        let soft = note(&base, "pocket", "kick-0", json!({"velocity":18}));
        let kick = act(
            &mut desk,
            json!({"op":"notes","pattern":"pocket","set":{"kick-0":soft}}),
            &base,
        )?;
        let next = if unique {
            act(
                &mut desk,
                json!({"op":"make_unique","placement":"pocket.8","id":"ending"}),
                &kick,
            )?
        } else {
            let snare = note(&base, "pocket", "snare-4", json!({"velocity":41}));
            act(
                &mut desk,
                json!({"op":"notes","pattern":"pocket","set":{"snare-4":snare}}),
                &kick,
            )?
        };
        let mix = act(
            &mut desk,
            json!({"op":"insert","insert":1,"gain":0.39}),
            &next,
        )?;
        let undo = reverse(&mut desk, &mix, &kick)?;
        let list = &undo["score"]["playlist"];
        // The shared kick returns. A unique copy keeps the kick it was made
        // with, and the fader stays.
        assert_eq!(
            list["patterns"]["pocket"]["events"]["kick-0"]["velocity"],
            105
        );
        let last = list["placements"]["pocket.8"]["pattern"].as_str().unwrap();
        assert_eq!(
            list["patterns"][last]["events"]["kick-0"]["velocity"],
            if unique { 18 } else { 105 }
        );
        if !unique {
            assert_eq!(
                list["patterns"]["pocket"]["events"]["snare-4"]["velocity"],
                41
            );
        }
        assert_eq!(undo["score"]["tracks"]["1"]["gain"], 0.39);
    }
    Ok(())
}

#[test]
fn four_bar_chord_on_eighth_repeat() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.sqlite");
    let mut desk = Desk::default();
    let v = desk.request(
        &json!({"op":"new","path":path,"playlist":true,"bpm":120}),
        false,
    )?;
    let v = act(
        &mut desk,
        json!({"op":"add_channel","kind":"instrument","voice":"Sub Bass"}),
        &v,
    )?;
    let mut edits = vec![
        json!({"path":["playlist","patterns","bass"],"value":{"name":"Answer","events":{
        "a":{"channel":"sub-bass","tick":0,"duration":960,"velocity":88,"pitch":36},
        "b":{"channel":"sub-bass","tick":0,"duration":960,"velocity":74,"pitch":43},
        "c":{"channel":"sub-bass","tick":7680,"duration":960,"velocity":90,"pitch":40}
        }}}),
    ];
    for i in 0..8 {
        edits.push(json!({"path":["playlist","placements",format!("bar{i}")],"value":{"pattern":"bass","tick":i*15360,"track":1}}));
    }
    let v = act(&mut desk, json!({"op":"arrange","edits":edits}), &v)?;
    let scope = json!({"pattern":"bass","placement":"bar7","event":"a","events":["a","b"]});
    let task = philoop::harness::task(
        &path,
        &v,
        &json!({"text":"Soften this chord","selection":scope}),
    )?;
    philoop::harness::verify_request(&path, &task)?;
    let listen =
        |d: &Desk, s: &Value| d.preview(s["token"].as_str().unwrap(), &json!([0, 3072000]));
    let old = listen(&desk, &v)?;
    // Make the last clip unique, then soften its chord and pan it left.
    let quiet = |id: &str| note(&v, "bass", id, json!({"velocity":42,"pan":-100}));
    let done = act(
        &mut desk,
        json!({"op":"sequence","operations":[
            {"op":"make_unique","placement":task["selection"]["placement"]},
            {"op":"notes","pattern":"answer-2","set":{"a":quiet("a"),"b":quiet("b")}}
        ]}),
        &v,
    )?;
    let receipts = done["receipts"].as_array().unwrap().clone();
    assert_eq!(done["outcomes"][0]["id"], "answer-2");
    let changed = desk.request(&json!({"op":"inspect"}), false)?;
    let after = listen(&desk, &changed)?;
    let start = 7 * 384000;
    assert!(old[..start] == after[..start]);
    assert!(after[start..start + 24000].iter().any(|s| s[0] != 0.));
    assert!(after[start..start + 24000].iter().all(|s| s[1] == 0.));
    assert!(old[start + 192000..] == after[start + 192000..]);
    let list = &changed["score"]["playlist"];
    let last = list["placements"]["bar7"]["pattern"].as_str().unwrap();
    assert_eq!(last, "answer-2");
    for id in ["a", "b"] {
        assert_eq!(list["patterns"][last]["events"][id]["velocity"], 42);
    }
    for i in 0..7 {
        assert_eq!(list["placements"][format!("bar{i}")]["pattern"], "bass");
    }
    let mut fresh = Desk::default();
    let opened = fresh.request(&json!({"op":"open","path":path}), false)?;
    assert_eq!(opened["score"], changed["score"]);
    let mut restored = opened;
    for receipt in receipts.iter().rev() {
        restored = fresh.request(
            &json!({"op":"reverse_edit","target":receipt,"token":restored["token"]}),
            false,
        )?;
    }
    assert_eq!(restored["score"], v["score"]);
    // Softened in the pattern, every clip plays it.
    let soft = |id: &str| note(&v, "bass", id, json!({"velocity":42}));
    let shared = fresh.request(
        &json!({"op":"notes","pattern":"bass","set":{"a":soft("a"),"b":soft("b")},"token":restored["token"]}),
        false,
    )?;
    let all = listen(&fresh, &shared)?;
    for i in 0..8 {
        let a = i * 384000;
        assert!(old[a..a + 24000] != all[a..a + 24000]);
    }
    Ok(())
}

#[test]
fn paired_main_requires_musician_and_keeps_both_mixes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut main, base) = song(dir.path())?;
    let mut musician = Desk::default();
    musician.request(&json!({"op":"open","path":main.path()?}), false)?;
    let player = musician.request(
        &json!({"op":"fork","paired":true,"token":base["token"]}),
        false,
    )?;
    let peer = player["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["role"] == "agent")
        .unwrap();
    let mut agent = Desk::default();
    let alt=agent.request(&json!({"op":"open","path":main.path()?.with_file_name(peer["name"].as_str().unwrap()),"identity":peer["identity"]}),false)?;
    let ride = |v: &Value, g: f64| json!({"op":"arrange","token":v["token"],"edits":[{"path":["tracks","1","gain"],"value":g}]});
    assert!(main.request(&ride(&base, 0.9), false).is_err());
    assert!(main.request(&ride(&base, 0.9), true).is_err());
    let a = musician.request(&ride(&player, 0.1), true)?;
    let b = agent.request(&ride(&alt, 0.8), false)?;
    let mut cmd = json!({"op":"compare_take","name":peer["name"],"identity":peer["identity"],"token":a["token"]});
    let c = musician.request(&cmd, false)?;
    assert_eq!(c["comparison"]["choices"][0]["conflict"], true);
    cmd["choices"] = json!([0]);
    cmd["op"] = json!("adopt_take");
    cmd["source"] = b["token"].clone();
    assert!(musician.request(&cmd, true).is_err());
    cmd["token"] = base["token"].clone();
    assert!(main.request(&cmd, false).is_err());
    assert_eq!(
        main.request(&json!({"op":"inspect"}), false)?["score"],
        base["score"]
    );
    let approved = main.request(&cmd, true)?;
    assert_eq!(approved["score"], b["score"]);
    let undone = main.request(
        &json!({"op":"reverse_edit","target":approved["edit_token"],"token":approved["token"]}),
        true,
    )?;
    assert_eq!(undone["score"], base["score"]);
    assert_eq!(
        musician.request(&json!({"op":"inspect"}), false)?["score"],
        a["score"]
    );
    assert_eq!(
        agent.request(&json!({"op":"inspect"}), false)?["score"],
        b["score"]
    );
    Ok(())
}

#[test]
fn compare_new_bass_against_revoiced_chord_in_a_third_take() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut player, v) = song(dir.path())?;
    let pair = player.request(
        &json!({"op":"fork","token":v["token"],"paired":true}),
        false,
    )?;
    let link = pair["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["role"] == "agent")
        .unwrap();
    let path = player.path()?.to_owned();
    let mut agent = Desk::default();
    let alt = agent.request(
        &json!({"op":"open","path":path.with_file_name(link["name"].as_str().unwrap())}),
        false,
    )?;
    let marked=player.request(&json!({"op":"arrange","token":pair["token"],"edits":[{"path":["playlist","markers","Pair"],"value":0}]}),true)?;
    assert!(hear(&player, &marked)? == hear(&agent, &alt)?);
    // The agent writes a Sub Bass line and places it on track 3.
    let b=agent.request(&json!({"op":"arrange","token":alt["token"],"edits":[
 {"path":["playlist","patterns","bass"],"value":{"name":"Bass","events":{"n":{"channel":"bass","pitch":36,"duration":960,"tick":0,"velocity":90}}}},
 {"path":["playlist","placements","answer"],"value":{"pattern":"bass","tick":0,"track":3}}]}),false)?;
    let mut cmd = json!({"op":"compare_take","token":marked["token"],"name":link["name"],"identity":link["identity"]});
    let report = player.request(&cmd, false)?;
    assert_eq!(report["comparison"]["listen_for"], json!([]));
    // The new pattern and its clip are one choice.
    let rows = report["comparison"]["choices"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["requires"] == json!([0, 1])));
    let a=player.request(&json!({"op":"arrange","token":marked["token"],"edits":[{"path":["playlist","patterns","glass","events","key0","pitch"],"value":49}]}),true)?;
    cmd["token"] = a["token"].clone();
    let report = player.request(&cmd, false)?;
    let comparison = &report["comparison"];
    assert!(comparison["listen_for"][0]
        .as_str()
        .unwrap()
        .contains("answer/n"));
    let before = hear(&player, &a)?;
    let bass = hear(&agent, &b)?;
    cmd["op"] = json!("fork");
    cmd["comp"] = json!(true);
    cmd["choices"] = json!([0, 1]);
    cmd["source"] = b["token"].clone();
    let together = player.request(&cmd, false)?;
    let mix = hear(&player, &together)?;
    assert!(mix[..24000] != before[..24000] && mix[..24000] != bass[..24000]);
    assert_eq!(philoop::snapshot(&path, None)?["score"], a["score"]);
    assert_eq!(
        agent.request(&json!({"op":"inspect"}), false)?["score"],
        b["score"]
    );
    Ok(())
}

/// A new channel travels whole: its instrument, routing, notes and clip.
#[test]
fn take_comparison_keeps_a_new_channel_whole() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut main, v) = song(dir.path())?;
    let other = dir.path().join("lead.sqlite");
    main.request(
        &json!({"op":"branch_take","token":v["token"],"path":other}),
        false,
    )?;
    let mut agent = Desk::default();
    let opened = agent.request(&json!({"op":"open","path":other}), false)?;
    let done = agent.request(
        &json!({"op":"sequence","token":opened["token"],"operations":[
            {"op":"add_channel","kind":"instrument","voice":"Glass Keys","id":"lead"},
            {"op":"channel","channel":"lead","insert":8},
            {"op":"new_pattern","name":"Lead","id":"line"},
            {"op":"notes","pattern":"line","set":{"n":{"channel":"lead","tick":0,"duration":960,"pitch":76,"velocity":96}}},
            {"op":"place","pattern":"line","track":3,"tick":0}
        ]}),
        false,
    )?;
    assert_eq!(done["receipts"].as_array().unwrap().len(), 5);
    let incoming = agent.request(&json!({"op":"inspect"}), false)?;
    let link = main.request(&json!({"op":"take_links","token":v["token"]}), false)?[0].clone();
    let mut request = json!({"op":"compare_take","token":v["token"],"name":link["name"],"identity":link["identity"]});
    let report = main.request(&request, false)?;
    let rows = report["comparison"]["choices"].as_array().unwrap().clone();
    let paths: Vec<_> = rows.iter().map(|r| r["edit"]["path"].clone()).collect();
    let required = |path: Value| {
        let i = paths.iter().position(|p| *p == path).unwrap();
        rows[i]["requires"].as_array().cloned().unwrap_or_default()
    };
    // The channel, its instrument, its insert, its pattern and its clip.
    let group = required(json!(["playlist", "channels", "lead"]));
    assert_eq!(group.len(), 5);
    for path in [
        json!(["instruments", "lead"]),
        json!(["tracks", "8"]),
        json!(["playlist", "patterns", "line"]),
        json!(["playlist", "placements", "line.1"]),
    ] {
        assert_eq!(required(path), group);
    }
    request["op"] = json!("adopt_take");
    request["source"] = incoming["token"].clone();
    request["choices"] = json!([group[0]]);
    assert!(main.request(&request, false).is_err());
    request["choices"] = json!((0..rows.len()).collect::<Vec<_>>());
    let kept = main.request(&request, false)?;
    assert_eq!(kept["score"]["playlist"], incoming["score"]["playlist"]);
    assert_eq!(hear(&main, &kept)?, hear(&agent, &incoming)?);
    Ok(())
}

#[test]
fn a_voice_from_a_take_joins_a_new_song_beside_the_musicians_own() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut main = Desk::default();
    let v = main.request(
        &json!({"op":"new","path":dir.path().join("song.sqlite")}),
        false,
    )?;
    let other = dir.path().join("keys.sqlite");
    main.request(
        &json!({"op":"branch_take","token":v["token"],"path":other}),
        false,
    )?;
    let mut agent = Desk::default();
    let opened = agent.request(&json!({"op":"open","path":other}), false)?;
    agent.request(
        &json!({"op":"sequence","token":opened["token"],"operations":[
            {"op":"add_channel","kind":"instrument","voice":"Glass Keys"},
            {"op":"notes","pattern":"pattern-1","set":{"n":{"channel":"glass-keys","tick":0,"duration":960,"pitch":72,"velocity":96}}},
            {"op":"place","pattern":"pattern-1","track":1,"tick":0}
        ]}),
        false,
    )?;
    let incoming = agent.request(&json!({"op":"inspect"}), false)?;
    // Meanwhile the musician adds a Sub Bass of their own, also on Master.
    let mine = act(
        &mut main,
        json!({"op":"add_channel","kind":"instrument","voice":"Sub Bass"}),
        &v,
    )?;
    let link = main.request(&json!({"op":"take_links","token":mine["token"]}), false)?[0].clone();
    let mut request = json!({"op":"compare_take","token":mine["token"],"name":link["name"],"identity":link["identity"]});
    let report = main.request(&request, false)?;
    let rows = report["comparison"]["choices"].as_array().unwrap().clone();
    // Both new channels play into Master, so the lists combine.
    assert!(rows.iter().all(|row| row["conflict"] == false), "{rows:#?}");
    request["op"] = json!("adopt_take");
    request["source"] = incoming["token"].clone();
    request["choices"] = json!((0..rows.len()).collect::<Vec<_>>());
    let kept = main.request(&request, false)?;
    assert_eq!(
        kept["score"]["tracks"]["backing"]["instruments"],
        json!(["sub-bass", "glass-keys"])
    );
    // The new voice plays the take's own Starter.rs, pinned here too.
    let source = incoming["score"]["instruments"]["glass-keys"]["source"]
        .as_str()
        .unwrap();
    let pins = &main.request(&json!({"op":"inspect"}), false)?["files"];
    assert_eq!(pins[source], incoming["files"][source]);
    assert_eq!(
        kept["score"]["playlist"]["patterns"],
        incoming["score"]["playlist"]["patterns"]
    );
    assert_eq!(hear(&main, &kept)?, hear(&agent, &incoming)?);
    Ok(())
}

#[test]
fn prepared_mix_follows_note_and_sampler_balance() -> Result<()> {
    for (kind, voice, insert, pitch) in [
        ("instrument", "Sub Bass", "6", 36),
        ("sampler", "Kick", "1", 60),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("song.sqlite");
        let mut d = Desk::default();
        let new = d.request(
            &json!({"op":"new","playlist":true,"path":path,"bpm":120}),
            false,
        )?;
        let added = act(
            &mut d,
            json!({"op":"add_channel","kind":kind,"voice":voice,"id":"part"}),
            &new,
        )?;
        let routed = act(
            &mut d,
            json!({"op":"channel","channel":"part","insert":insert}),
            &added,
        )?;
        let notes = act(
            &mut d,
            json!({"op":"notes","pattern":"pattern-1","set":{"n":{"channel":"part","tick":0,"duration":1920,"pitch":pitch,"velocity":86}}}),
            &routed,
        )?;
        let initial = act(
            &mut d,
            json!({"op":"place","pattern":"pattern-1","track":1,"tick":0,"id":"p"}),
            &notes,
        )?;
        let prepare = |v: &Value, name: &str| {
            philoop_music::project_with_registry(
                &path,
                json!({"op":"prepare_mix","expected":v["token"],"out":dir.path().join(name),"start":0,"stop":8192}),
                philoop::starter::registry(),
            )
        };
        let check = |v: &Value, b: &Value, valid: bool| {
            for op in ["mix_sync", "mix_route"] {
                let r = philoop_music::project(
                    &path,
                    json!({"op":op,"expected":v["token"],"bank":b,"visits":[[0,8192]]}),
                );
                assert_eq!(r.is_ok(), valid, "{voice} {op} {r:?}");
            }
        };
        let before = prepare(&initial, "center.wav")?;
        let center = d.preview(initial["token"].as_str().unwrap(), &json!([0, 8192]))?;
        assert!(center.iter().any(|f| f[0].abs() > 0.001));
        let mut v = initial.clone();
        for pan in [-100, 35] {
            let panned = note(&initial, "pattern-1", "n", json!({"pan":pan}));
            v = act(
                &mut d,
                json!({"op":"notes","pattern":"pattern-1","set":{"n":panned}}),
                &v,
            )?;
            d = Desk::default();
            let opened = d.request(&json!({"op":"open","path":path}), false)?;
            check(&opened, &before, false);
            let bank = prepare(&opened, &format!("pan{pan}.wav"))?;
            check(&opened, &bank, true);
            let mut wav = hound::WavReader::open(bank["path"].as_str().unwrap())?;
            let channels = wav.spec().channels as usize;
            let ix = 2 * bank["controls"]
                .as_object()
                .unwrap()
                .keys()
                .position(|k| k == insert)
                .unwrap();
            let gain = bank["controls"][insert]["gain"].as_f64().unwrap() as f32;
            let data = wav.samples::<f32>().collect::<Result<Vec<_>, _>>()?;
            let audio = d.preview(opened["token"].as_str().unwrap(), &json!([0, 8192]))?;
            let sides = philoop_music::mixer::PanLaw::Circular.balance(f64::from(pan) / 100.);
            for ((stereo, base), frame) in
                audio.iter().zip(&center).zip(data.chunks_exact(channels))
            {
                for (i, balance) in sides.into_iter().enumerate() {
                    let balance = balance as f32;
                    assert!((stereo[i] - base[i] * balance).abs() < 0.000001);
                    assert!((stereo[i] - frame[ix + i] * gain).abs() < 0.000001);
                }
            }
            let mixed=d.request(&json!({"op":"arrange","token":opened["token"],"edits":[{"path":["tracks",insert,"gain"],"value":0.37},{"path":["playlist","markers","Check"],"value":0}]}),false)?;
            check(&mixed, &bank, true);
            v = d.request(
                &json!({"op":"reverse_edit","token":mixed["token"],"target":v["edit_token"]}),
                false,
            )?;
            check(&v, &before, true);
            v = d.request(
                &json!({"op":"reverse_edit","token":v["token"],"target":mixed["edit_token"]}),
                false,
            )?;
            assert_eq!(v["score"], initial["score"]);
            eprintln!("{voice} {pan}: rejected stale bank, checked 8192 frames, reused on gain and marker, restored after Undo");
        }
    }
    Ok(())
}

/// The rack knobs and lights, the mixer and its effect slots work like FL
/// Studio's, and each is heard.
#[test]
fn channels_play_through_their_inserts_like_fl_studio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let bar = |d: &Desk, v: &Value| d.preview(v["token"].as_str().unwrap(), &json!([0, BAR]));
    // Run operations in order and return the song after them.
    let run = |desk: &mut Desk, v: &Value, operations: Value| -> Result<Value> {
        desk.request(
            &json!({"op":"sequence","token":v["token"],"operations":operations}),
            false,
        )?;
        desk.request(&json!({"op":"inspect"}), false)
    };
    let original = bar(&desk, &v)?;
    let muted = act(
        &mut desk,
        json!({"op":"channel","channel":"keys","mute":true}),
        &v,
    )?;
    let no_glass = bar(&desk, &muted)?;
    assert_ne!(no_glass, original);
    let v = reverse(&mut desk, &muted, &muted)?;
    // A soloed channel silences the others, as if each were muted.
    let solo = act(
        &mut desk,
        json!({"op":"channel","channel":"keys","solo":true}),
        &v,
    )?;
    let glass = bar(&desk, &solo)?;
    assert_ne!(glass, original);
    let others = ["kick", "snare", "hat", "pad", "bass", "pluck"];
    let mute = |on: bool| -> Vec<Value> {
        others
            .iter()
            .map(|c| json!({"op":"channel","channel":c,"mute":on}))
            .collect()
    };
    let mut operations = vec![json!({"op":"channel","channel":"keys","solo":false})];
    operations.extend(mute(true));
    let mutes = run(&mut desk, &solo, json!(operations))?;
    assert_eq!(bar(&desk, &mutes)?, glass);
    let clear = run(&mut desk, &mutes, json!(mute(false)))?;
    assert_eq!(bar(&desk, &clear)?, original);
    // A soloed insert silences the other inserts but never Master.
    let soloed = act(
        &mut desk,
        json!({"op":"insert","insert":4,"solo":true}),
        &clear,
    )?;
    assert_eq!(bar(&desk, &soloed)?, glass);
    // Volume at zero is silence.
    let quiet = act(
        &mut desk,
        json!({"op":"channel","channel":"keys","volume":0}),
        &soloed,
    )?;
    assert!(silent(&bar(&desk, &quiet)?));
    let reset = run(
        &mut desk,
        &quiet,
        json!([
            {"op":"insert","insert":4,"solo":false},
            {"op":"channel","channel":"keys","volume":philoop_music::mixer::default_channel_volume()}
        ]),
    )?;
    assert_eq!(bar(&desk, &reset)?, original);
    // Removing the Colour slot changes the sound. Undo puts it back.
    let removed = act(
        &mut desk,
        json!({"op":"remove_effect","insert":4,"slot":1}),
        &reset,
    )?;
    assert!(removed["score"]["effects"].get("colour").is_none());
    assert_ne!(bar(&desk, &removed)?, original);
    let back = reverse(&mut desk, &removed, &removed)?;
    assert_eq!(back["score"]["tracks"]["4"]["effects"], json!(["colour"]));
    assert_eq!(bar(&desk, &back)?, original);
    // The 25th effect fills Glass Keys' insert. FL Studio 2026 has 25 FX slots.
    let mut full = back;
    for _ in 0..24 {
        full = act(
            &mut desk,
            json!({"op":"add_effect","insert":4,"kind":"gain"}),
            &full,
        )?;
    }
    let chain = full["score"]["tracks"]["4"]["effects"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(chain.len(), 25);
    assert_eq!(
        (chain[1].clone(), chain[24].clone()),
        (json!("gain"), json!("gain-24"))
    );
    assert_eq!(bar(&desk, &full)?, original);
    let error = act(
        &mut desk,
        json!({"op":"add_effect","insert":4,"kind":"gain"}),
        &full,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("slot"), "{error}");
    // A gain effect at zero silences the insert.
    let off = act(
        &mut desk,
        json!({"op":"arrange","edits":[{"path":["effects","gain","graph","nodes","Gain","value"],"value":0.0}]}),
        &full,
    )?;
    assert_eq!(bar(&desk, &off)?, no_glass);
    for (cmd, reason) in [
        (
            json!({"op":"remove_effect","insert":4,"slot":26}),
            "slot from 1 to 25",
        ),
        (
            json!({"op":"insert","insert":4,"pan":2}),
            "pan from -1 to 1",
        ),
        (
            json!({"op":"insert","insert":0,"gain":1}),
            "insert from 1 to 500",
        ),
        (
            json!({"op":"insert","insert":4}),
            "Supply at least one insert field",
        ),
        (
            json!({"op":"channel","channel":"keys","pan":-1.5}),
            "pan from -1 to 1",
        ),
    ] {
        let error = act(&mut desk, cmd, &off).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    }
    assert_eq!(
        desk.request(&json!({"op":"inspect"}), false)?["token"],
        off["token"]
    );
    Ok(())
}

/// The built-in voices play into Master, and a Sampler plays its whole
/// sample from C5 like FL Studio's Sampler in Resample mode.
#[test]
fn the_built_in_voices_and_samplers_play_like_fl_studio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("voices.sqlite");
    let mut desk = Desk::default();
    let v = desk.request(
        &json!({"op":"new","path":path,"playlist":true,"bpm":120}),
        false,
    )?;
    let wav = dir.path().join("Tone.wav");
    std::fs::write(&wav, philoop::listen::wav(48000, &[[0.5; 2]; 4800], false)?)?;
    let loaded = act(
        &mut desk,
        json!({"op":"load_sample","channel":"sampler","file":wav}),
        &v,
    )?;
    act(
        &mut desk,
        json!({"op":"place","pattern":"pattern-1","track":1,"tick":0}),
        &loaded,
    )?;
    // Play one note in Pattern 1 and hear the first quarter second.
    let play = |desk: &mut Desk, n: Value| -> Result<Vec<[f32; 2]>> {
        let now = desk.request(&json!({"op":"inspect"}), false)?;
        let played = act(
            desk,
            json!({"op":"notes","pattern":"pattern-1","set":{"n":n}}),
            &now,
        )?;
        desk.preview(played["token"].as_str().unwrap(), &json!([0, 12000]))
    };
    let hit = |pitch: u8, velocity: u8| json!({"channel":"sampler","tick":0,"duration":240,"pitch":pitch,"velocity":velocity});
    let sounding = |audio: &[[f32; 2]]| {
        audio
            .iter()
            .rposition(|f| *f != [0.; 2])
            .map_or(0, |i| i + 1)
    };
    // C5 plays the sample as it is, scaled by FL's 78% default channel volume
    // and Circular center pan law (-3 dB).
    let expected_c5 = (0.5
        * philoop_music::mixer::default_channel_volume()
        * std::f64::consts::FRAC_1_SQRT_2) as f32;
    let c5 = play(&mut desk, hit(60, 127))?;
    assert_eq!(sounding(&c5), 4800);
    assert!((c5[100][0] - expected_c5).abs() < 1e-6);
    assert!((c5[100][1] - expected_c5).abs() < 1e-6);
    // An octave up plays twice as fast, half as long. An octave down lasts
    // twice as long, up to its last half sample.
    assert_eq!(sounding(&play(&mut desk, hit(72, 127))?), 2400);
    assert!((9599..=9600).contains(&sounding(&play(&mut desk, hit(48, 127))?)));
    // Velocity sets the level.
    let soft = play(&mut desk, hit(60, 64))?;
    assert!((soft[100][0] - expected_c5 * 64. / 127.).abs() < 1e-6);
    // Each built-in voice and sample joins the rack and sounds.
    for (kind, voice) in [
        ("instrument", "Glass Keys"),
        ("instrument", "Velvet Pad"),
        ("instrument", "Sub Bass"),
        ("instrument", "Ripple Arp"),
        ("sampler", "Kick"),
        ("sampler", "Snare"),
        ("sampler", "Hat"),
    ] {
        let now = desk.request(&json!({"op":"inspect"}), false)?;
        let added = act(
            &mut desk,
            json!({"op":"add_channel","kind":kind,"voice":voice}),
            &now,
        )?;
        let id = added["id"].as_str().context("channel")?;
        assert_eq!(added["score"]["playlist"]["channels"][id]["name"], voice);
        let n = json!({"channel":id,"tick":0,"duration":960,"pitch":60,"velocity":100});
        assert!(
            play(&mut desk, n)?.iter().any(|f| f[0].abs() > 0.001),
            "{voice}"
        );
    }
    // An empty Sampler is silent, as in FL Studio's empty project.
    let now = desk.request(&json!({"op":"inspect"}), false)?;
    let empty = act(
        &mut desk,
        json!({"op":"add_channel","kind":"sampler","name":"Empty"}),
        &now,
    )?;
    assert_eq!(empty["id"], "empty");
    assert_eq!(
        empty["score"]["playlist"]["samplers"]["empty"],
        json!({"track":"backing"})
    );
    let n = json!({"channel":"empty","tick":0,"duration":240,"pitch":60,"velocity":127});
    assert!(silent(&play(&mut desk, n)?));
    Ok(())
}

#[test]
fn independent_panel_pins_merge_at_instrument_scope() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut player, base) = song(dir.path())?;
    let own = player.request(
        &json!({"op":"fork","paired":true,"token":base["token"]}),
        false,
    )?;
    let link = own["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["role"] == "agent")
        .unwrap();
    let mut agent = Desk::default();
    let alt = agent.request(
        &json!({"op":"open","path":dir.path().join(link["name"].as_str().unwrap())}),
        false,
    )?;
    let pin = |v: &Value, id: &str, name: &str| json!({"op":"arrange","token":v["token"],"edits":[{"path":["playlist","panels",id],"value":{"name":name,"pins":["delay"]}}]});
    let a = player.request(&pin(&own, "keys", "Keys"), true)?;
    let b = agent.request(&pin(&alt, "bass", "Bass"), false)?;
    let mut plan = json!({"op":"compare_take","token":a["token"],"name":link["name"],"identity":link["identity"]});
    let report = player.request(&plan, false)?;
    let row = &report["comparison"]["choices"][0];
    assert_eq!(row["edit"]["path"], json!(["playlist", "panels", "bass"]));
    assert_eq!(row["conflict"], false);
    plan["op"] = json!("fork");
    plan["comp"] = json!(true);
    plan["choices"] = json!([0]);
    plan["source"] = b["token"].clone();
    let draft = player.request(&plan, false)?;
    let panels = &draft["score"]["playlist"]["panels"];
    assert_eq!(panels["keys"], a["score"]["playlist"]["panels"]["keys"]);
    assert_eq!(panels["bass"], b["score"]["playlist"]["panels"]["bass"]);
    player.request(&json!({"op":"open","path":own["workspace"]}), false)?;
    plan["op"] = json!("adopt_take");
    let keep = player.request(&plan, true)?;
    assert_eq!(keep["score"], draft["score"]);
    for want in [&a, &draft] {
        let loaded = player.request(&json!({"op":"open","path":own["workspace"]}), false)?;
        let next = player.request(
            &json!({"op":"reverse_edit","token":loaded["token"],"target":loaded["token"]}),
            true,
        )?;
        assert_eq!(next["score"], want["score"]);
        plan["token"] = next["token"].clone();
    }
    let both = agent.request(&pin(&b, "keys", "Bright echo"), false)?;
    plan["op"] = json!("compare_take");
    plan["source"] = both["token"].clone();
    assert_eq!(
        player.request(&plan, false)?["comparison"]["choices"][0]["conflict"],
        true
    );
    plan["op"] = json!("adopt_take");
    assert!(player.request(&plan, true).is_err());
    assert_eq!(
        philoop::snapshot(player.path()?, None)?["score"],
        draft["score"]
    );
    Ok(())
}

#[test]
fn reversing_either_panel_preserves_the_other_and_later_music() -> Result<()> {
    for (local, incoming) in [("keys", "bass"), ("bass", "keys")] {
        let dir = tempfile::tempdir()?;
        let (mut player, base) = song(dir.path())?;
        let own = player.request(
            &json!({"op":"fork","paired":true,"token":base["token"]}),
            false,
        )?;
        assert!(own["score"]["playlist"].get("panels").is_none());
        let link = own["links"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["role"] == "agent")
            .unwrap();
        let mut agent = Desk::default();
        let alt = agent.request(
            &json!({"op":"open","path":dir.path().join(link["name"].as_str().unwrap())}),
            false,
        )?;
        let pin = |v: &Value, id: &str, name: &str| json!({"op":"arrange","token":v["token"],"edits":[{"path":["playlist","panels",id],"value":{"name":name,"pins":["delay"]}}]});
        let first = player.request(&pin(&own, local, "Local"), true)?;
        let other = agent.request(&pin(&alt, incoming, "Agent"), false)?;
        let second = player.request(
            &json!({"op":"adopt_take","token":first["token"],"name":link["name"],
                "identity":link["identity"],"source":other["token"],"choices":[0]}),
            true,
        )?;
        let changed = player.request(
            &json!({"op":"arrange","token":second["token"],"edits":[
                {"path":["playlist","patterns","pocket","events","kick-0","velocity"],"value":77}
            ]}),
            true,
        )?;
        let frames =
            |d: &Desk, v: &Value| d.preview(v["token"].as_str().unwrap(), &json!([0, 2048]));
        let audio = frames(&player, &changed)?;
        let reverse = |receipt: &Value, expected: &Value| -> Result<Value> {
            let mut d = Desk::default();
            let opened = d.request(&json!({"op":"open","path":own["workspace"]}), false)?;
            let result = d.request(
                &json!({"op":"reverse_edit","token":opened["token"],"target":receipt["edit_token"]}),
                true,
            )?;
            let mut fresh = Desk::default();
            let read = fresh.request(&json!({"op":"open","path":own["workspace"]}), false)?;
            assert_eq!(read["score"], *expected);
            assert_eq!(frames(&fresh, &read)?, audio);
            Ok(result)
        };
        let mut only_local = changed["score"].clone();
        only_local["playlist"]["panels"] = first["score"]["playlist"]["panels"].clone();
        let mut only_agent = changed["score"].clone();
        only_agent["playlist"]["panels"] = other["score"]["playlist"]["panels"].clone();
        let mut neither = base["score"].clone();
        neither["playlist"]["patterns"]["pocket"]["events"]["kick-0"]["velocity"] = json!(77);
        let undo_first = reverse(&first, &only_agent)?;
        let undo_second = reverse(&second, &neither)?;
        let redo_first = reverse(&undo_first, &only_local)?;
        let redo_second = reverse(&undo_second, &changed["score"])?;
        let undo_second = reverse(&redo_second, &only_local)?;
        let undo_first = reverse(&redo_first, &neither)?;
        reverse(&undo_second, &only_agent)?;
        let restored = reverse(&undo_first, &changed["score"])?;
        let amended = player.request(&pin(&restored, local, "New name"), true)?;
        let err = player.request(
            &json!({"op":"reverse_edit","token":amended["token"],"target":restored["edit_token"]}),
            true,
        ).unwrap_err();
        assert!(format!("{err:#}").contains("reversal conflict"));
        assert_eq!(
            philoop::snapshot(player.path()?, None)?["score"],
            amended["score"]
        );
        assert_eq!(
            philoop::snapshot(agent.path()?, None)?["score"],
            other["score"]
        );
        let main = philoop::snapshot(&dir.path().join("song.sqlite"), None)?;
        assert_eq!(main["score"], base["score"]);
        assert_eq!(main["token"], base["token"]);
        eprintln!("{local} + {incoming} reversed and restored in both orders, 2048 frames unchanged per reopen");
    }
    Ok(())
}

#[test]
fn optional_panel_history_replays_exactly_and_keeps_explicit_empty_maps() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut d, initial) = song(dir.path())?;
    let created = d.request(
        &json!({"op":"arrange","token":initial["token"],"edits":[
            {"path":["playlist","panels"],"value":{}}
        ]}),
        true,
    )?;
    let mut v = created.clone();
    let mut receipts = vec![];
    for id in ["bass", "keys"] {
        v = d.request(
            &json!({"op":"arrange","token":v["token"],"edits":[
                {"path":["playlist","panels",id],"value":{"name":"Echo","pins":["delay"]}}
            ]}),
            true,
        )?;
        receipts.push(v["edit_token"].clone());
    }
    for (from, to) in [
        (&initial, &v),
        (&v, &initial),
        (&v, &created),
        (&created, &v),
    ] {
        let diff = philoop_music::difference(&from["score"], &to["score"]);
        assert_eq!(diff[0]["path"], json!(["playlist", "panels", "bass"]));
        assert_eq!(diff[1]["path"], json!(["playlist", "panels", "keys"]));
        assert_eq!(
            philoop_music::apply_edits(&from["score"], &diff)?,
            to["score"]
        );
    }
    for receipt in receipts {
        v = d.request(
            &json!({"op":"reverse_edit","token":v["token"],"target":receipt}),
            true,
        )?;
    }
    assert_eq!(v["score"], created["score"]);
    Ok(())
}

fn synthetic_aiff_16be(rate: u32, stereo: &[[i16; 2]]) -> Vec<u8> {
    let channels: u16 = 2;
    let frames = stereo.len() as u32;
    let bits: u16 = 16;
    // IEEE 754 80-bit extended float for positive integer sample rate.
    let exp_bits = 63 - (rate as u64).leading_zeros();
    let exp = (16383 + exp_bits) as u16;
    let mantissa = (rate as u64) << (63 - exp_bits);
    let mut comm = Vec::with_capacity(18);
    comm.extend_from_slice(&channels.to_be_bytes());
    comm.extend_from_slice(&frames.to_be_bytes());
    comm.extend_from_slice(&bits.to_be_bytes());
    comm.extend_from_slice(&exp.to_be_bytes());
    comm.extend_from_slice(&mantissa.to_be_bytes());

    let mut ssnd = Vec::with_capacity(8 + stereo.len() * 4);
    ssnd.extend_from_slice(&0u32.to_be_bytes());
    ssnd.extend_from_slice(&0u32.to_be_bytes());
    for &[l, r] in stereo {
        ssnd.extend_from_slice(&l.to_be_bytes());
        ssnd.extend_from_slice(&r.to_be_bytes());
    }

    let form_size = 4 + (8 + comm.len()) + (8 + ssnd.len());
    let mut out = Vec::with_capacity(8 + form_size);
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(form_size as u32).to_be_bytes());
    out.extend_from_slice(b"AIFF");
    out.extend_from_slice(b"COMM");
    out.extend_from_slice(&(comm.len() as u32).to_be_bytes());
    out.extend_from_slice(&comm);
    out.extend_from_slice(b"SSND");
    out.extend_from_slice(&(ssnd.len() as u32).to_be_bytes());
    out.extend_from_slice(&ssnd);
    out
}

fn synthetic_wav_with_junk_and_id3(rate: u32, stereo: &[[i16; 2]]) -> Vec<u8> {
    let mut fmt = Vec::with_capacity(16);
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&2u16.to_le_bytes());
    fmt.extend_from_slice(&rate.to_le_bytes());
    fmt.extend_from_slice(&(rate * 4).to_le_bytes());
    fmt.extend_from_slice(&4u16.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    let mut data = Vec::with_capacity(stereo.len() * 4);
    for &[l, r] in stereo {
        data.extend_from_slice(&l.to_le_bytes());
        data.extend_from_slice(&r.to_le_bytes());
    }
    let junk = [0u8; 28];
    let list = b"INFOINAM\x06\x00\x00\x00Pack\x00\x00";
    let id3 = b"ID3\x03\x00\x00\x00\x00\x00\x00";
    let chunks: &[(&[u8; 4], &[u8])] = &[
        (b"JUNK", &junk),
        (b"fmt ", &fmt),
        (b"data", &data),
        (b"LIST", list),
        (b"id3 ", id3),
    ];
    let body: usize = 4 + chunks
        .iter()
        .map(|(_, b)| 8 + b.len() + (b.len() % 2))
        .sum::<usize>();
    let mut out = Vec::with_capacity(8 + body);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    for (id, payload) in chunks {
        out.extend_from_slice(*id);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
    }
    out
}

/// Like FL Studio, Playlist songs preserve imported WAVs at their native sample
/// rate without import-time resampling and play them via playback-rate ratio,
/// decode AIFF at its native sample rate, and support inserting channels at an
/// explicit rack position.
#[test]
fn native_rate_wav_and_aiff_load_like_fl_studio_without_import_resampling() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song_path = dir.path().join("native_rate.sqlite");
    let mut desk = Desk::default();
    let v = desk.request(
        &json!({"op":"new","path":song_path,"playlist":true,"bpm":120}),
        false,
    )?;

    // 44.1 kHz 16-bit stereo 440 Hz sine (0.25 s = 11025 frames -> 12000 song frames at 48 kHz),
    // packaged with JUNK / LIST / id3 chunks like real sample packs.
    let sine44: Vec<[i16; 2]> = (0..11_025usize)
        .map(|i| {
            let s = (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin() * 0.5;
            let q = (s * i16::MAX as f64).round() as i16;
            [q, -q]
        })
        .collect();
    let wav44 = dir.path().join("Bright Pop Key (@pack).wav");
    std::fs::write(&wav44, synthetic_wav_with_junk_and_id3(44_100, &sine44))?;
    let wav44_before = std::fs::read(&wav44)?;
    let wav44_hash = philoop::hash(&wav44)?;

    // 96 kHz 32-bit float mono constant 0.4 (0.1 s = 9600 frames -> 4800 song frames at 48 kHz).
    let wav96 = dir.path().join("HiRate.wav");
    {
        let mut w = hound::WavWriter::create(
            &wav96,
            hound::WavSpec {
                channels: 1,
                sample_rate: 96_000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        for _ in 0..9_600 {
            w.write_sample(0.4f32)?;
        }
        w.finalize()?;
    }
    let wav96_hash = philoop::hash(&wav96)?;

    // 44.1 kHz 16-bit big-endian stereo AIFF (0.1 s = 4410 frames -> 4800 song frames at 48 kHz).
    let aiff44 = dir.path().join("WarmPad.aiff");
    std::fs::write(&aiff44, synthetic_aiff_16be(44_100, &sine44[..4_410]))?;
    let aiff44_before = std::fs::read(&aiff44)?;

    // 1. add_channel with 44.1 kHz WAV preserves the original WAV verbatim (native rate).
    let added = act(
        &mut desk,
        json!({"op":"add_channel","kind":"sampler","file":wav44}),
        &v,
    )?;
    let ch = added["id"].as_str().unwrap().to_owned();
    assert_eq!(
        added["score"]["playlist"]["samplers"][&ch]["frames"],
        11_025
    );
    assert_eq!(added["score"]["playlist"]["samplers"][&ch]["rate"], 44_100);
    let take_key = added["score"]["playlist"]["samplers"][&ch]["take"]
        .as_str()
        .unwrap();
    let take_file = added["score"]["takes"][take_key].as_str().unwrap();
    assert_eq!(added["files"][take_file], wav44_hash);
    assert_eq!(std::fs::read(dir.path().join(take_file))?, wav44_before);

    // Playing C5 on that Sampler renders 440 Hz for 12000 song frames (0.25 s) at 48 kHz.
    let noted = act(
        &mut desk,
        json!({"op":"notes","pattern":"pattern-1","set":{"n":{"channel":ch,"tick":0,"duration":240,"pitch":60,"velocity":127}}}),
        &added,
    )?;
    let placed = act(
        &mut desk,
        json!({"op":"place","pattern":"pattern-1","track":1,"tick":0}),
        &noted,
    )?;
    let audio = desk.preview(placed["token"].as_str().unwrap(), &json!([0, 12_500]))?;
    let scale = philoop_music::mixer::default_channel_volume() * std::f64::consts::FRAC_1_SQRT_2;
    let mut max_err = 0.0f32;
    for (i, frame) in audio.iter().enumerate().take(11_500).skip(500) {
        let expected =
            (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() * 0.5 * scale;
        max_err = max_err.max((frame[0] - expected as f32).abs());
        max_err = max_err.max((frame[1] + expected as f32).abs());
    }
    assert!(
        max_err < 1e-3,
        "44.1 kHz native-rate Sampler error {max_err}"
    );
    assert!(audio[12_050..].iter().all(|f| *f == [0.; 2]));
    // Live preview matches fresh Batch export bit-for-bit.
    let batch = philoop_music::render(
        &song_path,
        placed["token"].as_str().unwrap(),
        0,
        12_500,
        philoop::starter::registry(),
    )?;
    assert_eq!(audio, batch);

    // 2. load_sample with 96 kHz mono WAV onto default empty Sampler preserves native bytes & rate.
    let loaded = act(
        &mut desk,
        json!({"op":"load_sample","channel":"sampler","file":wav96}),
        &placed,
    )?;
    assert_eq!(
        loaded["score"]["playlist"]["samplers"]["sampler"]["frames"],
        9_600
    );
    assert_eq!(
        loaded["score"]["playlist"]["samplers"]["sampler"]["rate"],
        96_000
    );
    let take96 = loaded["score"]["playlist"]["samplers"]["sampler"]["take"]
        .as_str()
        .unwrap();
    let file96 = loaded["score"]["takes"][take96].as_str().unwrap();
    assert_eq!(loaded["files"][file96], wav96_hash);

    // 3. Playlist audio clip import with 44.1 kHz WAV preserves original bytes and computes song-frame span.
    let imported = act(
        &mut desk,
        json!({"op":"import","path":wav44,"start":0,"track":2}),
        &loaded,
    )?;
    let clip_id = imported["id"].as_str().unwrap().to_owned();
    assert_eq!(
        imported["score"]["clips"][&clip_id]["span"],
        json!([0, 12_000])
    );
    let clip_take = imported["score"]["clips"][&clip_id]["take"]
        .as_str()
        .unwrap();
    let clip_file = imported["score"]["takes"][clip_take].as_str().unwrap();
    assert_eq!(imported["files"][clip_file], wav44_hash);

    // 4. AIFF at 44.1 kHz imports losslessly at native 44.1 kHz into both Channel rack (with `at`) and Playlist.
    let inserted = act(
        &mut desk,
        json!({"op":"add_channel","kind":"sampler","file":aiff44,"at":1}),
        &imported,
    )?;
    let aiff_ch = inserted["id"].as_str().unwrap().to_owned();
    assert_eq!(
        inserted["score"]["playlist"]["channels"][&aiff_ch]["position"],
        1
    );
    assert_eq!(
        inserted["score"]["playlist"]["channels"][&ch]["position"],
        2
    );
    assert_eq!(
        inserted["score"]["playlist"]["samplers"][&aiff_ch]["frames"],
        4_410
    );
    assert_eq!(
        inserted["score"]["playlist"]["samplers"][&aiff_ch]["rate"],
        44_100
    );
    let aiff_clip = act(
        &mut desk,
        json!({"op":"import","path":aiff44,"start":24_000,"track":3}),
        &inserted,
    )?;
    let aiff_clip_id = aiff_clip["id"].as_str().unwrap().to_owned();
    assert_eq!(
        aiff_clip["score"]["clips"][&aiff_clip_id]["span"],
        json!([24_000, 28_800])
    );

    // Original source files stay untouched.
    assert_eq!(std::fs::read(&wav44)?, wav44_before);
    assert_eq!(std::fs::read(&aiff44)?, aiff44_before);
    Ok(())
}

#[test]
fn channel_rack_filter_groups_create_assign_rename_delete_and_undo() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, base) = song(dir.path())?;

    // Reserved names ("All", "Unsorted") and blank names are rejected.
    for bad in ["", "   ", "All", "all", "Unsorted", "UNSORTED"] {
        assert!(desk
            .request(
                &json!({"op":"add_filter_group","token":base["token"],"name":bad}),
                false
            )
            .is_err());
    }

    // Create two groups out of alphabetical order; stored sorted case-insensitively.
    let v1 = act(
        &mut desk,
        json!({"op":"add_filter_group","name":"Synths"}),
        &base,
    )?;
    let v2 = act(
        &mut desk,
        json!({"op":"add_filter_group","name":"Drums"}),
        &v1,
    )?;
    assert_eq!(
        v2["score"]["playlist"]["filter_groups"],
        json!(["Drums", "Synths"])
    );
    // Case-insensitive duplicate is rejected.
    assert!(desk
        .request(
            &json!({"op":"add_filter_group","token":v2["token"],"name":"drums"}),
            false
        )
        .is_err());

    // Group Kick and Snare into "Drums" in one edit, and Keys into a brand-new "Keys" group.
    let v3 = act(
        &mut desk,
        json!({"op":"group_channels","channels":["kick","snare"],"group":"Drums"}),
        &v2,
    )?;
    assert_eq!(
        v3["score"]["playlist"]["channels"]["kick"]["group"],
        json!("Drums")
    );
    assert_eq!(
        v3["score"]["playlist"]["channels"]["snare"]["group"],
        json!("Drums")
    );
    assert!(v3["score"]["playlist"]["channels"]["hat"]
        .get("group")
        .is_none());

    let v4 = act(
        &mut desk,
        json!({"op":"group_channels","channels":["keys"],"group":"Keys"}),
        &v3,
    )?;
    assert_eq!(
        v4["score"]["playlist"]["filter_groups"],
        json!(["Drums", "Keys", "Synths"])
    );
    assert_eq!(
        v4["score"]["playlist"]["channels"]["keys"]["group"],
        json!("Keys")
    );

    // Add a new channel directly into "Drums".
    let v5 = act(
        &mut desk,
        json!({"op":"add_channel","kind":"sampler","name":"Rim","group":"Drums"}),
        &v4,
    )?;
    let rim = v5["id"].as_str().unwrap().to_owned();
    assert_eq!(
        v5["score"]["playlist"]["channels"][&rim]["group"],
        json!("Drums")
    );

    // Rename "Drums" -> "Percussion": updates both filter_groups (re-sorted) and member channels.
    assert!(desk
        .request(
            &json!({"op":"rename_filter_group","token":v5["token"],"from":"Drums","to":"All"}),
            false
        )
        .is_err());
    assert!(desk
        .request(
            &json!({"op":"rename_filter_group","token":v5["token"],"from":"Drums","to":"synths"}),
            false
        )
        .is_err());
    let v6 = act(
        &mut desk,
        json!({"op":"rename_filter_group","from":"Drums","to":"Percussion"}),
        &v5,
    )?;
    assert_eq!(
        v6["score"]["playlist"]["filter_groups"],
        json!(["Keys", "Percussion", "Synths"])
    );
    for ch in ["kick", "snare", rim.as_str()] {
        assert_eq!(
            v6["score"]["playlist"]["channels"][ch]["group"],
            json!("Percussion")
        );
    }

    // Deleting "Percussion" keeps all channels intact and returns them to Unsorted (None).
    assert!(desk
        .request(
            &json!({"op":"delete_filter_group","token":v6["token"],"name":"Unsorted"}),
            false
        )
        .is_err());
    let v7 = act(
        &mut desk,
        json!({"op":"delete_filter_group","name":"Percussion"}),
        &v6,
    )?;
    assert_eq!(
        v7["score"]["playlist"]["filter_groups"],
        json!(["Keys", "Synths"])
    );
    for ch in ["kick", "snare", rim.as_str()] {
        assert!(v7["score"]["playlist"]["channels"].get(ch).is_some());
        assert!(v7["score"]["playlist"]["channels"][ch]
            .get("group")
            .is_none());
    }

    // Undo restores "Percussion" and its member channels in one step.
    let undone = reverse(&mut desk, &v7, &v7)?;
    assert_eq!(undone["score"], v6["score"]);

    // Group selected with null or empty moves channels back to Unsorted.
    let v8 = act(
        &mut desk,
        json!({"op":"group_channels","channels":["keys"],"group":null}),
        &undone,
    )?;
    assert!(v8["score"]["playlist"]["channels"]["keys"]
        .get("group")
        .is_none());
    Ok(())
}
