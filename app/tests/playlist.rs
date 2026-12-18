//! A single project, exercised through the same requests as the desktop.
use anyhow::Result;
use philoop::Desk;
use serde_json::{json, Value};
use std::path::Path;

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

#[test]
fn a_midi_clip_plays_the_instrument_of_its_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let original = hear(&desk, &v)?;
    // Glass belongs to Glass Keys. A copy moves in time and stays there.
    let refused = desk.request(
        &json!({"op":"move_placement","token":v["token"],"placement":"chord7","tick":25920,"track":"03"}),
        false,
    );
    assert!(format!("{:#}", refused.unwrap_err()).contains("move_pattern"));
    let later = desk.request(
        &json!({"op":"move_placement","token":v["token"],"placement":"chord7","tick":25920}),
        false,
    )?;
    assert_eq!(
        later["score"]["playlist"]["placements"]["chord7"],
        json!({"pattern":"chord","tick":25920})
    );
    // Moved to Sub Bass, every Glass copy goes along and the bass plays it.
    let moved = desk.request(
        &json!({"op":"move_pattern","token":later["token"],"pattern":"chord","track":"03"}),
        false,
    )?;
    let list = &moved["score"]["playlist"];
    assert_eq!(list["patterns"]["chord"]["track"], "03");
    assert_eq!(list["placements"], later["score"]["playlist"]["placements"]);
    let low = hear(&desk, &moved)?;
    assert_ne!(original[..96000], low[..96000]);
    // Editing the shared notes changes every copy at once.
    let edited = desk.request(
        &json!({"op":"arrange","token":moved["token"],"edits":[
            {"path":["playlist","patterns","chord","events","key0","pitch"],"value":57}
        ]}),
        false,
    )?;
    let shared = hear(&desk, &edited)?;
    assert_ne!(low[..96000], shared[..96000]);
    assert_ne!(low[672000..], shared[672000..]);
    // A clone puts the last copy's notes on the kit too, as a clip of its
    // own. The kit plays only the notes it has pads for, like a drum rack.
    let drums = desk.request(
        &json!({"op":"clone_to_track","token":edited["token"],"placement":"chord7","track":"kit","id":"drummed"}),
        false,
    )?;
    let list = &drums["score"]["playlist"];
    assert_eq!(list["patterns"]["drummed"]["track"], "kit");
    assert_eq!(
        list["patterns"]["drummed"]["events"],
        list["patterns"]["chord"]["events"]
    );
    assert_eq!(
        list["placements"]["drummed"],
        json!({"pattern":"drummed","tick":25920})
    );
    assert_eq!(list["patterns"]["chord"]["track"], "03");
    // An audio track has no instrument to play it.
    let wav = dir
        .path()
        .join(v["score"]["takes"]["Kick"].as_str().unwrap());
    let audio = desk.request(
        &json!({"op":"import","path":wav,"start":0,"token":drums["token"]}),
        false,
    )?;
    let track = audio["score"]["clips"]
        .as_object()
        .unwrap()
        .values()
        .find_map(|c| {
            c["track"]
                .as_str()
                .filter(|t| *t != "backing" && *t != "kit")
        })
        .unwrap()
        .to_owned();
    for cmd in [
        json!({"op":"move_pattern","token":audio["token"],"pattern":"chord","track":track}),
        json!({"op":"clone_to_track","token":audio["token"],"placement":"chord7","track":track,"id":"lost"}),
    ] {
        let error = format!("{:#}", desk.request(&cmd, false).unwrap_err());
        assert!(error.contains("has no instrument"), "{error}");
    }
    let empty = desk.request(
        &json!({"op":"move_placement","token":audio["token"],"placement":"chord7"}),
        false,
    );
    assert!(empty.is_err());
    let back = desk.request(
        &json!({"op":"reverse_edit","token":audio["token"],"target":audio["token"]}),
        false,
    )?;
    let back = desk.request(
        &json!({"op":"reverse_edit","token":back["token"],"target":drums["token"]}),
        false,
    )?;
    let back = desk.request(
        &json!({"op":"reverse_edit","token":back["token"],"target":edited["token"]}),
        false,
    )?;
    let back = desk.request(
        &json!({"op":"reverse_edit","token":back["token"],"target":moved["token"]}),
        false,
    )?;
    let back = desk.request(
        &json!({"op":"reverse_edit","token":back["token"],"target":later["token"]}),
        false,
    )?;
    assert_eq!(back["score"]["playlist"], v["score"]["playlist"]);
    assert_eq!(hear(&desk, &back)?, original);
    Ok(())
}

#[test]
fn delete_a_midi_clip_with_every_copy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let original = hear(&desk, &v)?;
    // Deleting Glass takes all eight copies with it.
    let deleted = desk.request(
        &json!({"op":"delete_pattern","token":v["token"],"pattern":"chord"}),
        false,
    )?;
    let list = &deleted["score"]["playlist"];
    assert!(list["patterns"].get("chord").is_none());
    let placements = list["placements"].as_object().unwrap();
    assert!(placements.values().all(|p| p["pattern"] != "chord"));
    assert_eq!(placements.len(), 8);
    let without = hear(&desk, &deleted)?;
    assert_ne!(original, without);
    // Undo brings it back with every copy.
    let back = desk.request(
        &json!({"op":"reverse_edit","token":deleted["token"],"target":deleted["token"]}),
        false,
    )?;
    assert_eq!(back["score"]["playlist"], v["score"]["playlist"]);
    assert_eq!(hear(&desk, &back)?, original);
    // It sounds as if each copy had been removed by hand.
    let edits: Vec<Value> = (0..8)
        .map(|n| json!({"path":["playlist","placements",format!("chord{n}")]}))
        .collect();
    let by_hand = desk.request(
        &json!({"op":"arrange","token":back["token"],"edits":edits}),
        false,
    )?;
    assert_eq!(hear(&desk, &by_hand)?, without);
    let unknown = desk.request(
        &json!({"op":"delete_pattern","token":by_hand["token"],"pattern":"gone"}),
        false,
    );
    assert!(format!("{:#}", unknown.unwrap_err()).contains("Unknown MIDI clip"));
    Ok(())
}

/// An agent hears one MIDI clip on its own, as the desktop loops the open
/// clip with Space, through the same shared session.
#[test]
fn an_agent_monitor_loops_one_clip_on_its_own() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let path = dir.path().join("song.sqlite");
    let refused = desk.request(
        &json!({"op":"start_monitor","token":v["token"],"pattern":"chord","visits":[[0,4096]]}),
        false,
    );
    assert!(format!("{:#}", refused.unwrap_err()).contains("Omit visits"));
    let m = desk.request(
        &json!({"op":"start_monitor","token":v["token"],"pattern":"chord"}),
        false,
    )?;
    // Two passes, at most 65536 frames per pull.
    let mut heard: Vec<[f32; 2]> = vec![];
    let mut token = m["token"].clone();
    for _ in 0..4 {
        let pull = desk.request(&json!({"op":"pull","token":token,"frames":48000}), false)?;
        heard.extend(serde_json::from_value::<Vec<[f32; 2]>>(
            pull["audio"].clone(),
        )?);
        token = pull["state"]["token"].clone();
    }
    // The shared session's pattern mode, as the desktop plays it.
    let mut s =
        philoop_music::Session::open_native(&path, "check", philoop_music::Stop::default())?;
    s.prepare_pattern(
        "chord",
        128,
        philoop_music::Output::Manual,
        philoop::starter::registry(),
    )?;
    let state = s.status();
    s.command(json!({"op":"play","epoch":0,"repeat":true,"context":true,
        "version":state["version"],"expected":state["token"]}))?;
    let alone = s.pull(96000 * 2)?;
    assert_eq!(heard, alone);
    // It is Glass alone, never the whole song.
    assert_ne!(heard[..96000], hear(&desk, &v)?[..96000]);
    assert!(heard.iter().any(|x| x[0].abs() > 0.01));
    Ok(())
}

#[test]
fn audio_lands_on_the_track_it_was_given() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let wav = dir
        .path()
        .join(v["score"]["takes"]["Kick"].as_str().unwrap());
    let tracks = |v: &Value| v["score"]["tracks"].as_object().unwrap().len();
    for old in [
        json!({"op":"import","path":wav,"start":0,"lane":2}),
        json!({"op":"render_track","track":"kit","lane":1}),
    ] {
        let mut old = old;
        old["token"] = v["token"].clone();
        let error = format!("{:#}", desk.request(&old, false).unwrap_err());
        assert!(
            error.contains("Playlist lanes were replaced by tracks"),
            "{error}"
        );
    }
    let onto = desk.request(
        &json!({"op":"import","path":wav,"start":96000,"track":"02","token":v["token"]}),
        false,
    )?;
    assert_eq!(tracks(&onto), tracks(&v));
    let (id, clip) = onto["score"]["clips"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    assert_eq!(clip["track"], "02");
    let moved = desk.request(
        &json!({"op":"arrange","token":onto["token"],"edits":[{"path":["clips",id,"track"],"value":"04"}]}),
        false,
    )?;
    assert_eq!(moved["score"]["clips"][id]["track"], "04");
    // Like a frozen DAW track, a render holds only its print.
    let frozen = desk.request(
        &json!({"op":"render_track","track":"02","token":moved["token"]}),
        false,
    )?;
    for refused in [
        json!({"op":"arrange","edits":[{"path":["clips",id,"track"],"value":"02"}]}),
        json!({"op":"import","path":wav,"start":0,"track":"02"}),
    ] {
        let mut refused = refused;
        refused["token"] = frozen["token"].clone();
        let error = format!("{:#}", desk.request(&refused, false).unwrap_err());
        assert!(
            error.contains("Restore Velvet Pad to live playback before adding audio to it"),
            "{error}"
        );
    }
    let new = desk.request(
        &json!({"op":"import","path":wav,"start":0,"token":frozen["token"]}),
        false,
    )?;
    assert_eq!(tracks(&new), tracks(&v) + 1);
    Ok(())
}

#[test]
fn shared_kit_and_cloned_ending_survive_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    assert_eq!(v["score"]["clips"], json!({}));
    assert_eq!(v["score"]["notes"], json!({}));
    let original = hear(&desk, &v)?;
    let a=desk.request(&json!({"op":"arrange","token":v["token"],"edits":[{"path":["playlist","patterns","beat","events","fill"],"value":{"tick":1920,"duration":240,"pitch":38,"velocity":110}}]}),false)?;
    let shared = hear(&desk, &a)?;
    for bar in 0..8 {
        let at = bar * 96000 + 48000;
        assert_ne!(original[at..at + 500], shared[at..at + 500]);
    }
    let stale = desk.request(
        &json!({"op":"clone_pattern","token":v["token"],"placement":"beat7","id":"ending"}),
        false,
    );
    assert!(stale.is_err());
    let b = desk.request(
        &json!({"op":"clone_pattern","token":a["token"],"placement":"beat7","id":"ending"}),
        false,
    )?;
    assert_eq!(shared, hear(&desk, &b)?);
    let c = desk.request(
        &json!({"op":"arrange","token":b["token"],"edits":[
            {"path":["playlist","patterns","ending","events","fill","tick"],"value":1970},
            {"path":["playlist","markers","Turn"],"value":720013}
        ]}),
        false,
    )?;
    let last = hear(&desk, &c)?;
    assert_eq!(shared[..720000], last[..720000]);
    assert_ne!(shared[720000..], last[720000..]);
    let mut other = Desk::default();
    let reopened = other.request(
        &json!({"op":"open","path":dir.path().join("song.sqlite")}),
        false,
    )?;
    assert_eq!(last, hear(&other, &reopened)?);
    let peer=other.request(&json!({"op":"arrange","token":c["token"],"edits":[{"path":["playlist","markers","End"],"value":767939}]}),false)?;
    let undo = desk.request(
        &json!({"op":"reverse_edit","token":peer["token"],"target":c["token"]}),
        false,
    )?;
    assert_eq!(undo["score"]["playlist"]["markers"]["End"], 767939);
    assert_eq!(shared, hear(&desk, &undo)?);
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
        json!({
            "op":"arrange","token":v["token"],"edits":[
                {"path":["playlist","patterns","beat","events",key,"velocity"],"value":velocity}
            ]
        })
    };
    let kick = first.request(&edit(&start, "36-0", 42), false)?;
    let snare = peer.request(&edit(&kick, "38-4", 87), false)?;
    let undo = first.request(
        &json!({"op":"reverse_edit","token":snare["token"],"target":kick["token"]}),
        false,
    )?;
    let hits = &undo["score"]["playlist"]["patterns"]["beat"]["events"];
    assert_eq!(hits["36-0"]["velocity"], 105);
    assert_eq!(hits["38-4"]["velocity"], 87);
    let changed = peer.request(&edit(&undo, "36-0", 78), false)?;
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
fn render_preserves_live_sources_and_mix() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, mut state) = song(dir.path())?;
    let before = hear(&desk, &state)?;
    for track in ["kit", "backing"] {
        let frozen = desk.request(
            &json!({"op":"render_track","token":state["token"],"track":track}),
            false,
        )?;
        assert_eq!(frozen["score"]["tracks"][track]["instruments"], json!([]));
        assert!(frozen["score"]["playlist"]["renders"][track].is_object());
        let printed = hear(&desk, &frozen)?;
        assert_eq!(before.iter().zip(&printed).position(|(a, b)| a != b), None);
        state = desk.request(
            &json!({"op":"restore_track","track":track,"token":frozen["token"]}),
            false,
        )?;
        assert!(state["score"]["playlist"]["renders"][track].is_null());
        assert_eq!(before, hear(&desk, &state)?);
    }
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
    let hits = |token: &Value, count: usize| {
        let events = (0..count)
            .map(|i| {
                (
                    format!("hat{i}"),
                    json!({"pitch":42,"tick":192*i,"duration":120,"velocity":90}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        json!({"op":"arrange","token":token,"edits":[
            {"path":["playlist","patterns","beat","events"],"value":events}
        ]})
    };
    let load = |token: &Value| json!({"op":"load_pad","token":token,"sampler":"kit","pitch":42,"path":wav});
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
    let source = &state["score"]["instruments"]["01"]["source"];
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
fn rendered_sampler_retains_a_playable_live_layout() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, state) = song(dir.path())?;
    let path = dir.path().join("Mono.wav");
    let mut wav = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    wav.write_sample(4096i16)?;
    wav.finalize()?;
    let stereo = json!({"op":"patch","graph":{"nodes":{
        "l":{"op":"input","channel":0},"r":{"op":"input","channel":1}
    },"outputs":["l","r"]}});
    let s = desk.request(
        &json!({"op":"arrange","token":state["token"],"edits":[
            {"path":["effects","pair"],"value":stereo},
            {"path":["tracks","kit","effects"],"value":["pair"]}
        ]}),
        false,
    )?;
    let live = desk.request(
        &json!({"op":"load_pad","sampler":"kit","pitch":55,"path":path,"token":s["token"]}),
        false,
    )?;
    let original = hear(&desk, &live)?;
    let frozen = desk.request(
        &json!({"op":"render_track","track":"kit","token":live["token"]}),
        false,
    )?;
    let t = &frozen["token"];
    let edit = json!({"path":["playlist","patterns","beat","events"],"value":{
        "hit":{"tick":0,"pitch":55,"duration":240,"velocity":90}
    }});
    let err = desk
        .request(&json!({"op":"arrange","edits":[edit],"token":t}), false)
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("Cannot restore live playback"),
        "{err:#}"
    );
    let restored = desk.request(
        &json!({"op":"restore_track","track":"kit","token":t}),
        false,
    )?;
    assert_eq!(original, hear(&desk, &restored)?);
    Ok(())
}

#[test]
fn inactive_patch_edits_cannot_break_restore_or_reconnect() -> Result<()> {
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
    let frozen = desk.request(
        &json!({"op":"render_track","track":"backing","token":live["token"]}),
        false,
    )?;
    reject(&mut desk, &frozen, "Restore live playback")?;
    let voice = json!({"path":["instruments","01","params","voice"], "value":"Unknown"});
    let err = desk
        .request(
            &json!({"op":"arrange","edits":[voice],"token":frozen["token"]}),
            false,
        )
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("Restore live playback"),
        "{err:#}"
    );
    let restored = desk.request(
        &json!({"op":"restore_track","track":"backing","token":frozen["token"]}),
        false,
    )?;
    assert_eq!(hear(&desk, &restored)?, original);
    let route = |state: &Value, effects: Value| {
        json!({"op":"arrange","token":state["token"],
        "edits":[{"path":["tracks","backing","effects"],"value":effects}]})
    };
    let bypassed = desk.request(&route(&restored, json!([])), false)?;
    reject(&mut desk, &bypassed, "cycle")?;
    let connected = desk.request(&route(&bypassed, json!(["colour"])), false)?;
    assert_eq!(hear(&desk, &connected)?, original);
    Ok(())
}

#[test]
fn a_render_reserves_its_live_instruments_and_inserts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, song) = song(dir.path())?;
    let before = hear(&desk, &song)?;
    let frozen = desk.request(
        &json!({"op":"render_track","track":"backing","token":song["token"]}),
        false,
    )?;
    for (kind, ids) in [
        ("instruments", json!(["02", "01"])),
        ("effects", json!(["colour"])),
    ] {
        let req = json!({"op":"arrange","token":frozen["token"],"edits":[
            {"path":["tracks","02",kind],"value":ids}
        ]});
        let err = desk.request(&req, false).unwrap_err();
        assert!(
            format!("{err:#}").contains("Invalid render on backing"),
            "{err:#}"
        );
    }
    let restored = desk.request(
        &json!({"op":"restore_track","track":"backing","token":frozen["token"]}),
        false,
    )?;
    assert_eq!(
        hear(&desk, &restored)?
            .iter()
            .zip(before)
            .position(|(a, b)| *a != b),
        None
    );
    Ok(())
}

#[test]
fn deleting_a_named_interval_preserves_parked_audio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, song) = song(dir.path())?;
    let added=desk.request(&json!({"op":"arrange","token":song["token"],"edits":[
        {"path":["regions"],"value":{"A":[0,12000]}},
        {"path":["clips","extra"],"value":{"take":"Kick","track":"kit","span":"A","fade_out":4000}}
    ]}),false)?;
    let before = hear(&desk, &added)?;
    let frozen = desk.request(
        &json!({"op":"render_track","track":"kit","token":added["token"]}),
        false,
    )?;
    for regions in [json!({}), json!({"A":[0,3000]})] {
        assert!(desk
            .request(
                &json!({"op":"arrange","token":frozen["token"],"edits":[
                    {"path":["regions"],"value":regions}
                ]}),
                false
            )
            .is_err());
    }
    let cleared = desk.request(
        &json!({"op":"section","token":frozen["token"],"name":"A","remove":true}),
        false,
    )?;
    let restored = desk.request(
        &json!({"op":"restore_track","track":"kit","token":cleared["token"]}),
        false,
    )?;
    assert_eq!(
        restored["score"]["clips"]["extra"]["span"],
        json!([0, 12000])
    );
    assert_eq!(
        hear(&desk, &restored)?
            .iter()
            .zip(before)
            .position(|(a, b)| *a != b),
        None
    );
    Ok(())
}

#[test]
fn invalid_pattern_is_atomic() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    for (field, value) in [
        ("instrument", json!(["kit", "01"])),
        ("clips", json!({})),
        ("patterns", json!({})),
        ("instrument", json!("unknown")),
        ("track", json!("nowhere")),
        (
            "events",
            json!({"bad":{"tick":2,"pitch":111,"velocity":0,"duration":500}}),
        ),
    ] {
        let result=desk.request(&json!({"op":"arrange","token":v["token"],"edits":[{"path":["playlist","patterns","beat",field],"value":value}]}),false);
        assert!(result.is_err(), "{field}");
    }
    assert_eq!(
        desk.request(&json!({"op":"inspect"}), false)?["token"],
        v["token"]
    );
    Ok(())
}

#[test]
fn independent_sound_automation_and_nested_undo() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let original = hear(&desk, &v)?;
    let copied=desk.request(&json!({"op":"clone_pattern","id":"quiet","placement":"chord7","own_sound":true,"token":v["token"]}),false)?;
    // The copy gets its own notes and its own track with a copy of the sound.
    let list = &copied["score"]["playlist"];
    assert_eq!(
        list["placements"]["chord7"],
        json!({"pattern":"quiet","tick":26880})
    );
    assert_eq!(list["patterns"]["quiet"]["track"], "part-quiet");
    assert_eq!(
        copied["score"]["tracks"]["part-quiet"]["instruments"],
        json!(["part-quiet"])
    );
    let before = hear(&desk, &copied)?;
    assert_eq!(original[..672000], before[..672000]);
    let mut graph = copied["score"]["effects"]["fx0-quiet"]["graph"].clone();
    graph["nodes"]["warm_l"]["input"] = json!("warm_l");
    assert!(desk
        .request(
            &json!({"op":"edit_patch","id":"fx0-quiet","graph":graph,"token":copied["token"]}),
            false
        )
        .is_err());
    let p = json!([
        "effects",
        "fx0-quiet",
        "graph",
        "nodes",
        "Brightness",
        "events"
    ]);
    let automate = |token: &Value, v| json!({"op":"arrange","token":token,"edits":[{"path":p,"value":[{"frame":672000,"value":v,"ramp":96000}]}]});
    let a = desk.request(&automate(&copied["token"], 260), false)?;
    let changed = hear(&desk, &a)?;
    assert_eq!(changed[..672000], before[..672000]);
    assert_ne!(changed[672000..], before[672000..]);
    let b = desk.request(&automate(&a["token"], 1600), false)?;
    let reverse = |from: &Value, target: &Value| json!({"op":"reverse_edit","token":from["token"],"target":target["token"]});
    assert!(desk.request(&reverse(&b, &a), false).is_err());
    let ub = desk.request(&reverse(&b, &b), false)?;
    let ua = desk.request(&reverse(&ub, &a), false)?;
    assert_eq!(ua["digest"], copied["digest"]);
    let ra = desk.request(&reverse(&ua, &ua), false)?;
    let rb = desk.request(&reverse(&ra, &ub), false)?;
    assert_eq!(rb["digest"], b["digest"]);
    Ok(())
}

#[test]
fn markers_leave_tails_intact() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let a=desk.request(&json!({"op":"arrange","token":v["token"],"edits":[{"path":["playlist","patterns","beat","events","pickup"],"value":{"tick":3839,"duration":120,"pitch":38,"velocity":127}}]}),false)?;
    let before = hear(&desk, &a)?;
    let b = desk.request(
        &json!({"op":"arrange","token":a["token"],"edits":[
            {"path":["playlist","markers","Turn"],"value":96000},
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
    let undo = desk.request(
        &json!({"op":"reverse_edit","token":waltz["token"],"target":waltz["token"]}),
        false,
    )?;
    assert!(undo["score"].get("meter").is_none());
    assert_eq!(before, hear(&desk, &undo)?);
    // A score without a Playlist accepts the same setting through edit.
    let classic = desk.request(
        &json!({"op":"new","playlist":false,"seconds":1,"bpm":90,"path":dir.path().join("classic.sqlite")}),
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
fn live_edits_cannot_break_a_render() -> Result<()> {
    use philoop_music::{Session, Stop};
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let source = dir
        .path()
        .join(v["score"]["takes"]["Kick"].as_str().unwrap());
    let imported = desk.request(
        &json!({"op":"import","path":source,"start":100,"token":v["token"]}),
        false,
    )?;
    let clip = imported["score"]["clips"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap();
    let frozen = desk.request(
        &json!({"op":"render_track","track":"kit","token":imported["token"]}),
        false,
    )?;
    let render = frozen["score"]["playlist"]["renders"]["kit"]["clip"]
        .as_str()
        .unwrap();
    for change in [
        json!({"path":["playlist","samplers","kit","track"],"value":"02"}),
        json!({"path":["playlist","samplers","second"],"value":{"track":"kit","pads":{}}}),
    ] {
        let attempt = desk.request(
            &json!({"op":"arrange","token":frozen["token"],"edits":[change]}),
            false,
        );
        assert!(attempt.is_err(), "A rendered sampler route was changed");
    }
    let path = dir.path().join("song.sqlite");
    let mut live = Session::open_native(&path, "performer", Stop::default())?;
    // A rendered track holds only its print, like a frozen DAW track.
    for (id, edit) in [
        (
            clip.as_str(),
            json!({"path":["clips",clip,"track"],"value":"kit"}),
        ),
        (render, json!({"path":["clips",render]})),
    ] {
        let res = live.command(
            json!({"op":"commit","version":live.status()["version"],"gesture":id,
            "edits":[edit]}),
        );
        assert!(
            res.is_err(),
            "A rendered track took live audio or lost its print"
        );
        let reopened = Desk::default().request(&json!({"op":"open","path":path}), false)?;
        assert_eq!(reopened["token"], frozen["token"]);
        assert_eq!(reopened["score"]["clips"], frozen["score"]["clips"]);
    }
    Ok(())
}

#[test]
fn first_audio_rows_on_a_minimal_playlist() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let wav = dir
        .path()
        .join(v["score"]["takes"]["Kick"].as_str().unwrap());
    let a = desk.request(
        &json!({"op":"arrange","token":v["token"],"edits":[
            {"path":["clips"]},{"path":["takes"]},
            {"path":["playlist","samplers","kit","pads"],"value":{}},
            {"path":["playlist","patterns","beat","events"],"value":{}}
        ]}),
        false,
    )?;
    assert!(a["score"].get("clips").is_none() && a["score"].get("takes").is_none());
    for cmd in [
        json!({"op":"render_track","track":"backing"}),
        json!({"op":"load_pad","sampler":"kit","pitch":36,"path":wav}),
        json!({"op":"import","path":wav,"start":1000}),
    ] {
        let mut cmd = cmd;
        cmd["token"] = desk.request(&json!({"op":"inspect"}), false)?["token"].clone();
        let b = desk.request(&cmd, false)?;
        assert!(b["score"]["takes"].is_object());
        let restored = desk.request(
            &json!({"op":"reverse_edit","token":b["token"],"target":b["token"]}),
            false,
        )?;
        assert_eq!(restored["digest"], a["digest"]);
    }
    Ok(())
}

#[test]
#[ignore = "build the trusted, synthetic Flare and Veil examples"]
fn clone_compiled_chain_with_no_recompilation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let mut specs = vec![];
    for (id, kind) in [("lead", "instrument"), ("drive", "effect")] {
        let spec = philoop::typed::template(kind)?;
        let reviewed: philoop_engine::processor::Spec = serde_json::from_value(spec.clone())?;
        let mut input = json!({"id":id,"spec":spec,"authorized_digest":reviewed.digest(),"params":{},"previous":null});
        if kind == "instrument" {
            input["voices"] = json!(5);
        }
        specs.push(input);
    }
    let proposal = desk.request(
        &json!({"op":"propose","token":v["token"],"processors":specs,"edits":[
            {"path":["tracks","new"],"value":{"instruments":["lead"],"effects":["drive"]}},
            {"path":["playlist","patterns","chord","instrument"],"value":"lead"}
        ]}),
        false,
    )?;
    let built=desk.request(&json!({"op":"adopt","ticket":proposal["ticket"],"token":v["token"],"checked":proposal["checked"]}),false)?;
    let cloned=desk.request(&json!({"op":"clone_pattern","token":built["token"],"placement":"chord7","id":"new-voice","own_sound":true}),false)?;
    let score = &cloned["score"];
    assert_eq!(
        score["instruments"]["part-new-voice"],
        score["instruments"]["lead"]
    );
    assert_eq!(score["effects"]["fx0-new-voice"], score["effects"]["drive"]);
    assert!(hear(&desk, &cloned)?.iter().any(|s| s[0] != 0.));
    Ok(())
}

#[test]
fn one_scoped_snare_and_shared_choice_survive_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut desk, v) = song(dir.path())?;
    let path = desk.path()?.to_owned();
    let selection = json!({"pattern":"beat","event":"38-4","placement":"beat7"});
    let request = philoop::harness::task(
        &path,
        &v,
        &json!({"text":"Soften this hit","track":"kit","selection":selection}),
    )?;
    philoop::harness::verify_request(&path, &request)?;
    let old = hear(&desk, &v)?;
    let change = desk.request(
        &json!({"op":"set_hit","token":v["token"],"selection":request["selection"],"velocity":39}),
        false,
    )?;
    let changed = hear(&desk, &change)?;
    assert!(old[..696000] == changed[..696000]);
    assert!(old[696000..708000] != changed[696000..708000]);
    assert!(old[708000..] == changed[708000..]);
    let diff = desk.request(
        &json!({"op":"source","token":change["token"],"offset":-1}),
        false,
    )?;
    assert!(diff["differences"].to_string().contains("beat7"));
    let mut current = change.clone();
    for (stack, expected) in [(0, &v), (1, &change), (0, &v)] {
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
        assert_eq!(current["score"], expected["score"]);
    }
    let done = desk.request(
        &json!({"op":"sequence","token":current["token"],"operations":[
            {"op":"set_pattern_hit","selection":{"pattern":"beat","event":"38-4"},"velocity":39},
            {"op":"arrange","edits":[{"path":["tracks","backing","gain"],"value":0.6}]}
        ]}),
        false,
    )?;
    assert_eq!(done["receipts"].as_array().unwrap().len(), 2);
    let shared = desk.request(
        &json!({"op":"reverse_edit","token":done["token"],"target":done["receipts"][1]}),
        false,
    )?;
    let all = hear(&desk, &shared)?;
    for bar in 0..8 {
        let start = bar * 96000 + 24000;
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
    let ride =
        |x: f64| json!({"op":"arrange","edits":[{"path":["tracks","kit","gain"],"value":x}]});
    let done=agent.request(&json!({"op":"sequence","token":alt["token"],"operations":[ride(0.25),{"op":"set_hit","selection":{"pattern":"beat","placement":"beat7","event":"38-4"},"velocity":45}]}),false)?;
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
    assert_eq!(choices.len(), 3);
    let conflict = choices.iter().position(|v| v["conflict"] == true).unwrap();
    request["op"] = json!("adopt_take");
    request["choices"] = json!([conflict]);
    request["source"] = done["token"].clone();
    assert!(main.request(&request, false).is_err());
    request["choices"] = json!((0..choices.len())
        .filter(|&i| i != conflict)
        .collect::<Vec<_>>());
    let result = main.request(&request, false)?;
    assert_eq!(result["score"]["tracks"]["kit"]["gain"], 0.9);
    let original = agent.request(&json!({"op":"inspect"}), false)?;
    assert_eq!(result["score"]["playlist"], original["score"]["playlist"]);
    assert_eq!(original["score"]["tracks"]["kit"]["gain"], 0.25);
    assert!(main.request(&request, false).is_err());
    Ok(())
}

#[test]
fn sibling_occurrence_and_shared_choice_merge_both_ways() -> Result<()> {
    for local_first in [false, true] {
        let dir = tempfile::tempdir()?;
        let (mut parent, base) = song(dir.path())?;
        let path = parent.path()?.to_owned();
        let mut children = vec![];
        for (name, op, selection, velocity) in [
            (
                "shared",
                "set_pattern_hit",
                json!({"pattern":"beat","event":"36-0"}),
                18,
            ),
            (
                "local",
                "set_hit",
                json!({"pattern":"beat","event":"38-4","placement":"beat7"}),
                41,
            ),
            (
                "overlap",
                "set_pattern_hit",
                json!({"pattern":"beat","event":"38-4"}),
                22,
            ),
        ] {
            let name = format!("{name}.sqlite");
            let file = dir.path().join(&name);
            parent.request(
                &json!({"op":"branch_take","token":base["token"],"path":file}),
                false,
            )?;
            let mut child = Desk::default();
            let v = child.request(&json!({"op":"open","path":file}), false)?;
            let after = child.request(
                &json!({"op":op,"token":v["token"],"selection":selection,"velocity":velocity}),
                false,
            )?;
            children.push((name, file, after));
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
        let first = usize::from(local_first);
        let mut head = base.clone();
        let mut prior = base.clone();
        let mut before_audio = vec![];
        for index in [first, 1 - first] {
            let all = compare(&mut parent, &head, index)?;
            if index == 1 {
                for i in [0, 1] {
                    let mut part = all.clone();
                    part["choices"] = json!([i]);
                    assert!(parent.request(&part, false).is_err());
                    assert_eq!(philoop::snapshot(&path, None)?["score"], head["score"]);
                }
            }
            prior = head;
            if index != first {
                before_audio = hear(&parent, &prior)?;
            }
            head = parent.request(&all, false)?;
            assert!(parent.request(&all, false).is_err());
        }
        let after_audio = hear(&parent, &head)?;
        let conflict = compare(&mut parent, &head, 2)?;
        assert!(parent.request(&conflict, false).is_err());
        assert_eq!(philoop::snapshot(&path, None)?["token"], head["token"]);
        for (name, file, child) in &children {
            let after = philoop::snapshot(file, None)?;
            assert_eq!(child["token"], after["token"], "{name}");
            assert_eq!(child["score"], after["score"]);
        }
        let verify = |v: &Value| {
            let p = &v["score"]["playlist"];
            for bar in 0..8 {
                let id = p["placements"][format!("beat{bar}")]["pattern"]
                    .as_str()
                    .unwrap();
                let events = &p["patterns"][id]["events"];
                assert_eq!(events["36-0"]["velocity"], 18);
                assert_eq!(events["38-4"]["velocity"], if bar == 7 { 41 } else { 105 });
            }
        };
        verify(&head);
        for (expected, audio) in [(&prior, &before_audio), (&head, &after_audio)] {
            let mut fresh = Desk::default();
            let loaded = fresh.request(&json!({"op":"open","path":path}), false)?;
            let undo = fresh.request(
                &json!({"op":"reverse_edit","token":loaded["token"],"target":loaded["token"]}),
                false,
            )?;
            assert_eq!(undo["score"], expected["score"]);
            assert_eq!(&hear(&fresh, &undo)?, audio);
        }
        let reopened = philoop::snapshot(&path, None)?;
        verify(&reopened);
        let shared = philoop_music::render(
            &children[0].1,
            children[0].2["token"].as_str().unwrap(),
            0,
            768000,
            philoop::starter::registry(),
        )?;
        let local = philoop_music::render(
            &children[1].1,
            children[1].2["token"].as_str().unwrap(),
            0,
            768000,
            philoop::starter::registry(),
        )?;
        for bar in 0..8 {
            let offset = bar * 96000;
            assert_eq!(
                &after_audio[offset..offset + 19200],
                &shared[offset..offset + 19200]
            );
            assert_eq!(
                &after_audio[offset + 24000..offset + 36000],
                &local[offset + 24000..offset + 36000]
            );
        }
        // The original shared receipt may predate a later detached snare.
        let kick = if local_first { &reopened } else { &prior };
        let mut fresh = Desk::default();
        let loaded = fresh.request(&json!({"op":"open","path":path}), false)?;
        let alone = fresh.request(
            &json!({"op":"reverse_edit","token":loaded["token"],"target":kick["token"]}),
            false,
        )?;
        let actual = hear(&fresh, &alone)?;
        for bar in 0..8 {
            let window = bar * 96000..(bar + 1) * 96000;
            assert_eq!(
                actual[window.clone()],
                local[window],
                "snare-only audio bar {bar}"
            );
        }
        assert_eq!(alone["score"], children[1].2["score"]);
        let reloaded = fresh.request(&json!({"op":"open","path":path}), false)?;
        let redo = fresh.request(
            &json!({"op":"reverse_edit","token":reloaded["token"],"target":alone["token"]}),
            false,
        )?;
        assert_eq!(redo["score"], head["score"]);
        assert_eq!(hear(&fresh, &redo)?, after_audio);
        if !local_first {
            let pattern = &head["score"]["playlist"]["placements"]["beat7"]["pattern"];
            let mut edited = redo;
            for velocity in [75, 18] {
                edited=fresh.request(&json!({"op":"set_hit","token":edited["token"],"selection":{"pattern":pattern,"event":"36-0","placement":"beat7"},"velocity":velocity}),false)?;
            }
            assert!(fresh
                .request(
                    &json!({"op":"reverse_edit","token":edited["token"],"target":kick["token"]}),
                    false
                )
                .is_err());
            assert_eq!(philoop::snapshot(&path, None)?["token"], edited["token"]);
        }
        eprintln!("Local first {local_first}, all 768000 snare-only frames match after selective kick reversal and reopen. Redo restores both choices.");
    }
    Ok(())
}

#[test]
fn selective_undo_respects_independent_clones_and_explicit_local_decisions() -> Result<()> {
    for independent in [false, true] {
        let dir = tempfile::tempdir()?;
        let (mut desk, base) = song(dir.path())?;
        let kick=desk.request(&json!({"op":"set_pattern_hit","token":base["token"],"selection":{"pattern":"beat","event":"36-0"},"velocity":18}),false)?;
        let next = if independent {
            desk.request(&json!({"op":"clone_pattern","token":kick["token"],"id":"ending","placement":"beat7"}),false)?
        } else {
            desk.request(&json!({"op":"set_hit","token":kick["token"],"selection":{"pattern":"beat","placement":"beat7","event":"38-4"},"velocity":41}),false)?
        };
        let mix=desk.request(&json!({"op":"arrange","token":next["token"],"edits":[{"path":["tracks","kit","gain"],"value":0.39}]}),false)?;
        let undo = desk.request(
            &json!({"op":"reverse_edit","token":mix["token"],"target":kick["token"]}),
            false,
        )?;
        let list = &undo["score"]["playlist"];
        let last = list["placements"]["beat7"]["pattern"].as_str().unwrap();
        assert_eq!(
            list["patterns"][last]["events"]["36-0"]["velocity"],
            if independent { 18 } else { 105 }
        );
        assert_eq!(list["patterns"]["beat"]["events"]["36-0"]["velocity"], 105);
        assert_eq!(undo["score"]["tracks"]["kit"]["gain"], 0.39);
    }
    Ok(())
}

#[test]
fn four_bar_chord_on_eighth_repeat() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.sqlite");
    let mut desk = Desk::default();
    let v = desk.request(
        &json!({"op":"new","path":path,"bars":32,"playlist":true,"bpm":120}),
        false,
    )?;
    let mut edits = vec![
        json!({"path":["playlist","patterns","bass"],"value":{"name":"Answer","track":"03","length":15360,"events":{
        "a":{"tick":0,"duration":960,"velocity":88,"pitch":36},
        "b":{"tick":0,"duration":960,"velocity":74,"pitch":43},
        "c":{"tick":7680,"duration":960,"velocity":90,"pitch":40}
        }}}),
    ];
    for i in 0..8 {
        edits.push(json!({"path":["playlist","placements",format!("bar{i}")],"value":{"pattern":"bass","tick":i*15360}}));
    }
    let v = desk.request(
        &json!({"op":"arrange","token":v["token"],"edits":edits}),
        false,
    )?;
    let scope = json!({"pattern":"bass","placement":"bar7","event":"a","events":["a","b"]});
    let task = philoop::harness::task(
        &path,
        &v,
        &json!({"text":"Soften this chord","track":"03","selection":scope}),
    )?;
    philoop::harness::verify_request(&path, &task)?;
    let listen =
        |d: &Desk, s: &Value| d.preview(s["token"].as_str().unwrap(), &json!([0, 3072000]));
    let old = listen(&desk, &v)?;
    let changed=desk.request(&json!({"op":"set_hit","selection":task["selection"],"velocity":42,"pan":-100,"token":v["token"]}),false)?;
    let after = listen(&desk, &changed)?;
    let start = 7 * 384000;
    assert!(old[..start] == after[..start]);
    assert!(after[start..start + 24000].iter().any(|s| s[0] != 0.));
    assert!(after[start..start + 24000].iter().all(|s| s[1] == 0.));
    assert!(old[start + 192000..] == after[start + 192000..]);
    let list = &changed["score"]["playlist"];
    let last = list["placements"]["bar7"]["pattern"].as_str().unwrap();
    assert_ne!(last, "bass");
    for id in ["a", "b"] {
        assert_eq!(list["patterns"][last]["events"][id]["velocity"], 42);
    }
    for i in 0..7 {
        assert_eq!(list["placements"][format!("bar{i}")]["pattern"], "bass");
    }
    let mut fresh = Desk::default();
    let opened = fresh.request(&json!({"op":"open","path":path}), false)?;
    assert_eq!(opened["score"], changed["score"]);
    let restored = fresh.request(
        &json!({"op":"reverse_edit","target":changed["edit_token"],"token":opened["token"]}),
        false,
    )?;
    assert_eq!(restored["score"], v["score"]);
    let shared=fresh.request(&json!({"op":"set_pattern_hit","selection":{"pattern":"bass","event":"a","events":["a","b"]},"velocity":42,"token":restored["token"]}),false)?;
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
    let ride = |v: &Value, g: f64| json!({"op":"arrange","token":v["token"],"edits":[{"path":["tracks","kit","gain"],"value":g}]});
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
    let b=agent.request(&json!({"op":"arrange","token":alt["token"],"edits":[
 {"path":["playlist","patterns","bass"],"value":{"name":"Bass","track":"03","length":3840,"events":{"n":{"pitch":36,"duration":960,"tick":0,"velocity":90}}}},
 {"path":["playlist","placements","answer"],"value":{"pattern":"bass","tick":0}}]}),false)?;
    let mut cmd = json!({"op":"compare_take","token":marked["token"],"name":link["name"],"identity":link["identity"]});
    assert_eq!(
        player.request(&cmd, false)?["comparison"]["listen_for"],
        json!([])
    );
    let a=player.request(&json!({"op":"arrange","token":marked["token"],"edits":[{"path":["playlist","patterns","chord","events","key0","pitch"],"value":49}]}),true)?;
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

#[test]
fn prepared_mix_follows_note_and_sampler_balance() -> Result<()> {
    for (instrument, track) in [("03", "03"), ("kit", "kit")] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("song.sqlite");
        let mut d = Desk::default();
        let new = d.request(
            &json!({"op":"new","playlist":true,"path":path,"bpm":120,"bars":1}),
            false,
        )?;
        let initial=d.request(&json!({"op":"arrange","token":new["token"],"edits":[
 {"path":["playlist","patterns","part"],"value":{"name":"Single","track":track,"length":3840,"events":{"n":{"tick":0,"duration":1920,"pitch":36,"velocity":86}}}},
 {"path":["playlist","placements","p"],"value":{"pattern":"part","tick":0}}]}),false)?;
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
                assert_eq!(r.is_ok(), valid, "{instrument} {op} {r:?}");
            }
        };
        let before = prepare(&initial, "center.wav")?;
        let center = d.preview(initial["token"].as_str().unwrap(), &json!([0, 8192]))?;
        assert!(center.iter().any(|f| f[0].abs() > 0.001));
        let mut v = initial.clone();
        for pan in [-100, 35] {
            v=d.request(&json!({"op":"set_hit","selection":{"pattern":"part","placement":"p","event":"n"},"token":v["token"],"pan":pan}),false)?;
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
                .position(|k| k == track)
                .unwrap();
            let gain = bank["controls"][track]["gain"].as_f64().unwrap() as f32;
            let data = wav.samples::<f32>().collect::<Result<Vec<_>, _>>()?;
            let audio = d.preview(opened["token"].as_str().unwrap(), &json!([0, 8192]))?;
            let q = pan as f32 / 100.;
            for ((stereo, base), frame) in
                audio.iter().zip(&center).zip(data.chunks_exact(channels))
            {
                for (i, balance) in [1. - q.max(0.), 1. + q.min(0.)].into_iter().enumerate() {
                    assert!((stereo[i] - base[i] * balance).abs() < 0.000001);
                    assert!((stereo[i] - frame[ix + i] * gain).abs() < 0.000001);
                }
            }
            let mixed=d.request(&json!({"op":"arrange","token":opened["token"],"edits":[{"path":["tracks",track,"gain"],"value":0.37},{"path":["playlist","markers","Check"],"value":0}]}),false)?;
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
            eprintln!("{instrument} {pan}: rejected stale bank, checked 8192 frames, reused on gain and marker, restored after Undo");
        }
    }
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
    let a = player.request(&pin(&own, "01", "Keys"), true)?;
    let b = agent.request(&pin(&alt, "03", "Bass"), false)?;
    let mut plan = json!({"op":"compare_take","token":a["token"],"name":link["name"],"identity":link["identity"]});
    let report = player.request(&plan, false)?;
    let row = &report["comparison"]["choices"][0];
    assert_eq!(row["edit"]["path"], json!(["playlist", "panels", "03"]));
    assert_eq!(row["conflict"], false);
    plan["op"] = json!("fork");
    plan["comp"] = json!(true);
    plan["choices"] = json!([0]);
    plan["source"] = b["token"].clone();
    let draft = player.request(&plan, false)?;
    let panels = &draft["score"]["playlist"]["panels"];
    assert_eq!(panels["01"], a["score"]["playlist"]["panels"]["01"]);
    assert_eq!(panels["03"], b["score"]["playlist"]["panels"]["03"]);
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
    let both = agent.request(&pin(&b, "01", "Bright echo"), false)?;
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
    for (local, incoming) in [("01", "03"), ("03", "01")] {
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
                {"path":["playlist","patterns","beat","events","36-0","velocity"],"value":77}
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
        neither["playlist"]["patterns"]["beat"]["events"]["36-0"]["velocity"] = json!(77);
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
    for id in ["01", "03"] {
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
        assert_eq!(diff[0]["path"], json!(["playlist", "panels", "01"]));
        assert_eq!(diff[1]["path"], json!(["playlist", "panels", "03"]));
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
