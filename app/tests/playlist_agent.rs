use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdout, Stdio},
};

struct Caller {
    child: Child,
    reader: BufReader<ChildStdout>,
    mcp: bool,
}
impl Caller {
    fn start(mcp: bool) -> Result<Self> {
        let mut cmd = philoop_engine::helper(env!("CARGO_BIN_EXE_philoop-agent"));
        if mcp {
            cmd.arg("--mcp");
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let reader = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self { child, reader, mcp };
        if mcp {
            let init=client.post(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}))?;
            assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
            let info = client.post(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))?;
            assert_eq!(info["result"]["tools"][0]["name"], "philoop");
        }
        Ok(client)
    }
    fn post(&mut self, cmd: Value) -> Result<Value> {
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(input, "{cmd}")?;
        input.flush()?;
        let mut line = String::new();
        self.reader.read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    }
    fn call(&mut self, cmd: Value) -> Result<Value> {
        if !self.mcp {
            let v = self.post(cmd)?;
            ensure!(v.get("error").is_none(), "{}", v["error"]);
            return Ok(v);
        }
        let v=self.post(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"philoop","arguments":cmd}}))?;
        let r = &v["result"];
        ensure!(r["isError"] != true, "{r}");
        if cmd["op"] == "listen" {
            return Ok(r.clone());
        }
        Ok(serde_json::from_str(
            r["content"][0]["text"]
                .as_str()
                .context("No command response")?,
        )?)
    }
}

impl Drop for Caller {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

#[test]
fn cli_and_mcp_share_one_meter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("meter.sqlite");
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let described = mcp.call(json!({"op":"describe"}))?;
    assert!(described["playlist"]["time"]
        .as_str()
        .is_some_and(|text| text.contains("meter")));
    let new = cli.call(json!({"op":"new","path":path,"playlist":true,"bpm":90}))?;
    mcp.call(json!({"op":"open","path":path}))?;
    let waltz = mcp.call(
        json!({"op":"arrange","token":new["token"],"edits":[{"path":["meter"],"value":[3,4]}]}),
    )?;
    let seen = cli.call(json!({"op":"inspect"}))?;
    assert_eq!(seen["token"], waltz["token"]);
    assert_eq!(seen["score"]["meter"], json!([3, 4]));
    let compound = cli.call(
        json!({"op":"arrange","token":waltz["token"],"edits":[{"path":["meter"],"value":[12,8]}]}),
    )?;
    assert_eq!(compound["score"]["playlist"], new["score"]["playlist"]);
    assert_eq!(
        mcp.call(json!({"op":"inspect"}))?["score"]["meter"],
        json!([12, 8])
    );
    Ok(())
}

#[test]
fn cli_and_mcp_change_the_tempo_and_keep_things_on_their_bars() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("tempo.sqlite");
    let wav = dir.path().join("hit.wav");
    std::fs::write(
        &wav,
        philoop::listen::wav(48000, &[[0.25, -0.5]; 12000], false)?,
    )?;
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let described = mcp.call(json!({"op":"describe"}))?;
    assert!(described["operations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|op| op == "tempo"));
    assert!(described["playlist"]["tempo"]
        .as_str()
        .is_some_and(|text| text.contains("on its bar")));
    // Like an empty FL Studio project, a new song starts at 140 BPM.
    let new = cli.call(json!({"op":"new","path":path,"playlist":true}))?;
    assert_eq!(new["score"]["tempo"], json!([[0, 140]]));
    mcp.call(json!({"op":"open","path":path}))?;
    let beat = |bpm: Value, beats: u64| {
        philoop_music::beat_frame(&json!({"tempo":[[0, bpm]]}), 48000, &json!(beats)).unwrap()
    };
    // A marker on bar 3, in ticks, and a recording on bar 2.
    let marked = mcp.call(json!({"op":"arrange","token":new["token"],"edits":[
        {"path":["playlist","markers","Drop"],"value":8 * 960}]}))?;
    let placed = cli.call(
        json!({"op":"import","path":wav,"start":beat(json!(140), 4),"token":marked["token"]}),
    )?;
    assert_eq!(placed["id"], "hit");
    let before = &placed["score"]["clips"]["hit"]["span"];
    assert_eq!(
        *before,
        json!([beat(json!(140), 4), beat(json!(140), 4) + 12000])
    );
    // One edit sets the tempo, and everything stays on its bar. The marker
    // counts ticks, and the recording moves and keeps its length.
    let slower = mcp.call(json!({"op":"tempo","token":placed["token"],"bpm":120}))?;
    let seen = cli.call(json!({"op":"inspect"}))?;
    assert_eq!(seen["token"], slower["token"]);
    assert_eq!(seen["score"]["tempo"], json!([[0, 120]]));
    assert_eq!(seen["score"]["playlist"]["markers"]["Drop"], 7680);
    assert_eq!(
        seen["score"]["clips"]["hit"]["span"],
        json!([96000, 108000])
    );
    assert_eq!(seen["score"]["playlist"], placed["score"]["playlist"]);
    // Like FL Studio, three decimals.
    let fine = cli.call(json!({"op":"tempo","token":slower["token"],"bpm":98.125}))?;
    assert_eq!(fine["score"]["tempo"], json!([[0, 98.125]]));
    assert_eq!(fine["score"]["playlist"]["markers"]["Drop"], 7680);
    let start = beat(json!(98.125), 4);
    assert_eq!(
        fine["score"]["clips"]["hit"]["span"],
        json!([start, start + 12000])
    );
    // Each tempo change reverses as one edit.
    let back =
        mcp.call(json!({"op":"reverse_edit","token":fine["token"],"target":fine["token"]}))?;
    let back =
        cli.call(json!({"op":"reverse_edit","token":back["token"],"target":slower["token"]}))?;
    assert_eq!(back["score"]["tempo"], json!([[0, 140]]));
    assert_eq!(back["score"]["playlist"], placed["score"]["playlist"]);
    assert_eq!(back["score"]["clips"], placed["score"]["clips"]);
    // FL Studio's range, 10 to 522 BPM.
    for bpm in [
        json!(9.999),
        json!(522.001),
        json!(140.0001),
        json!("fast"),
        json!(-90),
    ] {
        for client in [&mut cli, &mut mcp] {
            let refused = client
                .call(json!({"op":"tempo","token":back["token"],"bpm":bpm}))
                .err()
                .context("accepted a tempo outside the range")?;
            assert!(refused.to_string().contains("10 to 522 BPM"), "{refused}");
        }
    }
    for bpm in [10, 522] {
        let edge = cli
            .call(json!({"op":"new","path":dir.path().join(format!("{bpm}.sqlite")),"bpm":bpm}))?;
        assert_eq!(edge["score"]["tempo"], json!([[0, bpm]]));
    }
    let refused = cli.call(json!({"op":"new","path":dir.path().join("fast.sqlite"),"bpm":523}));
    assert!(refused.is_err());
    // The classic timeline has no Playlist tempo to change.
    let classic = dir.path().join("classic.sqlite");
    let timeline = mcp.call(json!({"op":"new","path":classic,"playlist":false}))?;
    assert_eq!(timeline["score"]["tempo"], json!([[0, 108]]));
    assert!(mcp
        .call(json!({"op":"tempo","token":timeline["token"],"bpm":120}))
        .is_err());
    Ok(())
}

/// One FL Studio gesture: one edit with its own receipt.
fn gesture(
    client: &mut Caller,
    receipts: &mut Vec<Value>,
    mut cmd: Value,
    v: &Value,
) -> Result<Value> {
    cmd["token"] = v["token"].clone();
    let next = client.call(cmd.clone())?;
    ensure!(
        next["changed"] == true && next["edit_token"] == next["token"],
        "{cmd} made no edit"
    );
    receipts.push(next["edit_token"].clone());
    Ok(next)
}

fn render(path: &std::path::Path, v: &Value, stop: u64) -> Result<Vec<[f32; 2]>> {
    philoop_music::render(
        path,
        v["token"].as_str().unwrap(),
        0,
        stop,
        philoop::starter::registry(),
    )
}

#[test]
fn cli_and_mcp_build_a_song_like_fl_studio() -> Result<()> {
    const BAR: u64 = 96000;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fl.sqlite");
    let wav = dir.path().join("Clap.wav");
    std::fs::write(
        &wav,
        philoop::listen::wav(48000, &[[0.5, 0.25]; 4800], false)?,
    )?;
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let described = mcp.call(json!({"op":"describe"}))?;
    let operations = described["operations"].as_array().unwrap();
    for op in [
        "add_channel",
        "channel",
        "delete_channel",
        "load_sample",
        "new_pattern",
        "rename_pattern",
        "clone_pattern",
        "delete_pattern",
        "notes",
        "place",
        "move_clip",
        "delete_clip",
        "make_unique",
        "insert",
        "add_effect",
        "remove_effect",
    ] {
        assert!(operations.iter().any(|o| o == op), "{op}");
        assert!(described["playlist"][op].is_string(), "{op}");
    }
    // FL Studio's empty project: one empty Sampler on Master and an empty
    // Pattern 1, with nothing on the Playlist.
    let new = cli.call(json!({"op":"new","path":path,"bpm":120}))?;
    let list = &new["score"]["playlist"];
    assert_eq!(
        list["channels"],
        json!({"sampler":{"name":"Sampler","position":0,"volume":philoop_music::mixer::default_channel_volume(),"pan":0.0,"mute":false,"solo":false}})
    );
    assert_eq!(list["samplers"], json!({"sampler":{"track":"backing"}}));
    assert_eq!(
        list["patterns"],
        json!({"pattern-1":{"name":"Pattern 1","events":{}}})
    );
    assert_eq!(list["placements"], json!({}));
    assert_eq!(new["score"]["instruments"], json!({}));
    assert_eq!(new["frames"], BAR);
    mcp.call(json!({"op":"open","path":path}))?;
    let mut receipts = vec![];
    let r = &mut receipts;
    // The Add menu: a Starter voice, the built-in Kick and a WAV of our own,
    // each at the end of the rack, playing into Master.
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"add_channel","kind":"instrument","voice":"Sub Bass"}),
        &new,
    )?;
    assert_eq!(v["id"], "sub-bass");
    let bass = &v["score"]["instruments"]["sub-bass"];
    assert_eq!(bass["op"], "native");
    assert!(bass["source"].as_str().unwrap().ends_with("/Starter.rs"));
    assert_eq!(bass["params"], json!({"voice":"Bass","delay":18000}));
    assert_eq!(
        v["score"]["tracks"]["backing"]["instruments"],
        json!(["sub-bass"])
    );
    assert_eq!(
        v["score"]["playlist"]["channels"]["sub-bass"]["position"],
        1
    );
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"add_channel","kind":"sampler","voice":"Kick"}),
        &v,
    )?;
    assert_eq!(v["id"], "kick");
    let kick = &v["score"]["playlist"]["samplers"]["kick"];
    assert_eq!(
        *kick,
        json!({"track":"backing","take":"Kick","frames":19200})
    );
    assert!(v["score"]["takes"]["Kick"]
        .as_str()
        .unwrap()
        .starts_with("philoop-"));
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"add_channel","kind":"sampler","file":wav}),
        &v,
    )?;
    assert_eq!(v["id"], "clap");
    assert_eq!(v["score"]["playlist"]["channels"]["clap"]["name"], "Clap");
    // Load a sample into the empty Sampler.
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"load_sample","channel":"sampler","file":wav}),
        &v,
    )?;
    assert_eq!(
        v["score"]["playlist"]["samplers"]["sampler"],
        json!({"track":"backing","take":"Clap 2","frames":4800})
    );
    // The rack knobs, the light and the target insert, as one edit.
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"channel","channel":"sub-bass","name":"Bass","volume":0.8,"pan":-0.5,"insert":6}),
        &v,
    )?;
    let seen = cli.call(json!({"op":"inspect"}))?;
    assert_eq!(seen["token"], v["token"]);
    assert_eq!(
        seen["score"]["playlist"]["channels"]["sub-bass"],
        json!({"name":"Bass","position":1,"volume":0.8,"pan":-0.5,"mute":false,"solo":false})
    );
    assert_eq!(
        seen["score"]["tracks"]["6"],
        json!({"instruments":["sub-bass"]})
    );
    assert_eq!(seen["score"]["tracks"]["backing"]["instruments"], json!([]));
    // The same values again change nothing.
    let same = cli.call(
        json!({"op":"channel","token":v["token"],"channel":"sub-bass","volume":0.8,"insert":"6"}),
    )?;
    assert_eq!(
        (same["changed"].clone(), same["edit_token"].clone()),
        (json!(false), Value::Null)
    );
    assert_eq!(same["token"], v["token"]);
    // An insert's name and fader, and an effect in its first free slot.
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"insert","insert":"6","name":"Low end","gain":0.9}),
        &v,
    )?;
    assert_eq!(v["score"]["tracks"]["6"]["name"], "Low end");
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"add_effect","insert":6,"kind":"lowpass"}),
        &v,
    )?;
    assert_eq!(v["id"], "lowpass");
    assert_eq!(v["score"]["tracks"]["6"]["effects"], json!(["lowpass"]));
    assert_eq!(
        v["score"]["effects"]["lowpass"]["graph"]["nodes"]["Brightness"]["value"],
        3600.0
    );
    // Bypass it and bring it back, naming the insert by its number.
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"route_effect","track":6,"effect":"lowpass","connected":false}),
        &v,
    )?;
    assert_eq!(v["score"]["tracks"]["6"]["effects"], json!([]));
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"route_effect","track":"6","effect":"lowpass","connected":true}),
        &v,
    )?;
    assert_eq!(v["score"]["tracks"]["6"]["effects"], json!(["lowpass"]));
    // Notes for two channels in one pattern, as one edit.
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"notes","pattern":"pattern-1","set":{
            "kick":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":110},
            "low":{"channel":"sub-bass","tick":960,"duration":960,"pitch":36,"velocity":100}}}),
        &v,
    )?;
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"rename_pattern","pattern":"pattern-1","name":"Verse"}),
        &v,
    )?;
    assert_eq!(
        v["score"]["playlist"]["patterns"]["pattern-1"]["name"],
        "Verse"
    );
    // Two clips of it, then one moves in time and to another track.
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"place","pattern":"pattern-1","track":1,"tick":0}),
        &v,
    )?;
    assert_eq!(v["id"], "pattern-1.1");
    assert_eq!(v["frames"], BAR);
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"place","pattern":"pattern-1","track":2,"tick":3840}),
        &v,
    )?;
    assert_eq!(v["id"], "pattern-1.2");
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"move_clip","placement":"pattern-1.2","tick":7680,"track":3}),
        &v,
    )?;
    assert_eq!(
        v["score"]["playlist"]["placements"]["pattern-1.2"],
        json!({"pattern":"pattern-1","tick":7680,"track":3})
    );
    assert_eq!(v["frames"], 3 * BAR);
    // Make unique, then the second clip loses its bass alone.
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"make_unique","placement":"pattern-1.2"}),
        &v,
    )?;
    assert_eq!(v["id"], "verse-2");
    let list = &v["score"]["playlist"];
    assert_eq!(list["placements"]["pattern-1.2"]["pattern"], "verse-2");
    assert_eq!(list["patterns"]["verse-2"]["name"], "Verse #2");
    assert_eq!(
        list["patterns"]["verse-2"]["events"],
        list["patterns"]["pattern-1"]["events"]
    );
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"notes","pattern":"verse-2","remove":["low"]}),
        &v,
    )?;
    let audio = render(&path, &v, 3 * BAR)?;
    let bass = |at: u64| audio[at as usize..at as usize + 4800].to_vec();
    assert!(bass(24000).iter().any(|f| f[0].abs() > 0.001));
    assert!(bass(2 * BAR + 24000).iter().all(|f| *f == [0.; 2]));
    // A new pattern, a Clone of Verse and a clip deleted without its pattern.
    let v = gesture(&mut mcp, r, json!({"op":"new_pattern","name":"Chorus"}), &v)?;
    assert_eq!(v["id"], "chorus");
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"clone_pattern","pattern":"pattern-1"}),
        &v,
    )?;
    assert_eq!(v["id"], "verse-3");
    assert_eq!(
        v["score"]["playlist"]["patterns"]["verse-3"]["name"],
        "Verse #3"
    );
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"delete_clip","placement":"pattern-1.1"}),
        &v,
    )?;
    assert!(v["score"]["playlist"]["patterns"]["pattern-1"].is_object());
    assert!(v["score"]["playlist"]["placements"]
        .get("pattern-1.1")
        .is_none());
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"delete_pattern","pattern":"verse-3"}),
        &v,
    )?;
    assert!(v["score"]["playlist"]["patterns"].get("verse-3").is_none());
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"remove_effect","insert":6,"slot":1}),
        &v,
    )?;
    assert_eq!(v["score"]["tracks"]["6"]["effects"], json!([]));
    assert!(v["score"]["effects"].get("lowpass").is_none());
    let v = gesture(
        &mut cli,
        r,
        json!({"op":"delete_channel","channel":"clap"}),
        &v,
    )?;
    assert!(v["score"]["playlist"]["channels"].get("clap").is_none());
    assert!(v["score"]["takes"]["Clap"].is_string());
    // A recording on Playlist track 4, through insert 2, which appears.
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"import","path":wav,"start":0,"track":4,"insert":2}),
        &v,
    )?;
    assert_eq!(v["id"], "clap");
    assert_eq!(
        v["score"]["clips"]["clap"],
        json!({"take":"Clap 3","span":[0,4800],"lane":4,"track":"2"})
    );
    assert_eq!(v["score"]["tracks"]["2"], json!({}));
    // A sequence returns each new ID.
    let done = cli.call(json!({"op":"sequence","token":v["token"],"operations":[
        {"op":"new_pattern"},
        {"op":"place","pattern":"chorus","track":5,"tick":0}
    ]}))?;
    assert_eq!(done["outcomes"][1]["id"], "chorus.1");
    let made = done["outcomes"][0]["id"].as_str().unwrap();
    let seen = mcp.call(json!({"op":"inspect"}))?;
    assert_eq!(
        seen["score"]["playlist"]["patterns"][made]["name"],
        "Pattern 1"
    );
    receipts.extend(done["receipts"].as_array().unwrap().iter().cloned());
    // Mistakes are refused before anything changes.
    let t = &done["token"];
    for (cmd, reason) in [
        (
            json!({"op":"place","pattern":"chorus","track":1,"tick":0,"lane":2}),
            "Unexpected field lane",
        ),
        (
            json!({"op":"place","pattern":"chorus","track":501,"tick":0}),
            "Playlist track from 1 to 500",
        ),
        (
            json!({"op":"channel","channel":"kick","insert":501}),
            "insert from 1 to 500",
        ),
        (
            json!({"op":"channel","channel":"kick","volume":2.0}),
            "volume from 0 to 1.903",
        ),
        (
            json!({"op":"notes","pattern":"chorus","set":{"x":{"channel":"gone","tick":0,"duration":240,"pitch":60,"velocity":90}}}),
            "Unknown channel",
        ),
        (
            json!({"op":"add_channel","kind":"instrument"}),
            "Choose a voice",
        ),
        (
            json!({"op":"add_channel","kind":"sampler","voice":"Cowbell"}),
            "Kick, Snare, Hat",
        ),
        (
            json!({"op":"add_effect","insert":1,"kind":"reverb"}),
            "gain or lowpass",
        ),
        (
            json!({"op":"load_sample","channel":"sub-bass","file":wav}),
            "Choose a Sampler",
        ),
    ] {
        for client in [&mut cli, &mut mcp] {
            let mut cmd = cmd.clone();
            cmd["token"] = t.clone();
            let error = client.call(cmd).err().context("accepted a mistake")?;
            assert!(error.to_string().contains(reason), "{error}");
        }
    }
    assert_eq!(cli.call(json!({"op":"inspect"}))?["token"], *t);
    // Every gesture reverses on its own, back to the empty project.
    let mut head = t.clone();
    for (i, receipt) in receipts.iter().rev().enumerate() {
        let client = if i % 2 == 0 { &mut cli } else { &mut mcp };
        head = client.call(json!({"op":"reverse_edit","token":head,"target":receipt}))?["token"]
            .clone();
    }
    let back = cli.call(json!({"op":"inspect"}))?;
    assert_eq!(back["token"], head);
    assert_eq!(back["score"]["playlist"], new["score"]["playlist"]);
    assert_eq!(back["score"]["instruments"], new["score"]["instruments"]);
    assert_eq!(back["score"]["clips"], new["score"]["clips"]);
    assert_eq!(back["frames"], BAR);
    Ok(())
}

#[test]
fn cli_and_mcp_refuse_the_earlier_playlist_operations() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("refuse.sqlite");
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let v = cli.call(json!({"op":"new","path":path,"demo":true,"bpm":120}))?;
    mcp.call(json!({"op":"open","path":path}))?;
    let described = mcp.call(json!({"op":"describe"}))?;
    // FL Studio has no per-copy edits, track freeze or drum pads.
    for op in [
        "set_hit",
        "set_pattern_hit",
        "move_placement",
        "move_pattern",
        "clone_to_track",
        "render_track",
        "restore_track",
        "load_pad",
        "print_graph",
        "graph_digest",
        "graph_drafts",
        "save_graph_draft",
    ] {
        assert!(
            described["operations"]
                .as_array()
                .unwrap()
                .iter()
                .all(|o| o != op),
            "{op}"
        );
        assert!(described["playlist"].get(op).is_none(), "{op}");
        for client in [&mut cli, &mut mcp] {
            let error = client
                .call(json!({"op":op,"token":v["token"]}))
                .err()
                .context("accepted an earlier operation")?;
            assert!(error.to_string().contains("Unknown"), "{op}: {error}");
        }
    }
    // Clone takes a pattern now, not a clip and a new sound.
    let old = json!({"op":"clone_pattern","token":v["token"],"placement":"pocket.8","id":"ending","own_sound":true});
    let error = mcp.call(old).err().context("accepted placement")?;
    assert!(error.to_string().contains("Unexpected field"), "{error}");
    assert_eq!(cli.call(json!({"op":"inspect"}))?["token"], v["token"]);
    Ok(())
}

#[test]
fn two_processes_one_playlist() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("beat.sqlite");
    let wav = dir.path().join("direct.wav");
    std::fs::write(
        &wav,
        philoop::listen::wav(48000, &[[0.25, -0.5]; 12000], false)?,
    )?;
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let new = cli.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
    let opened = mcp.call(json!({"op":"open","path":path}))?;
    assert_eq!(new["digest"], opened["digest"]);
    // Load the WAV into the empty Sampler. No clip plays it yet.
    let sampler =
        mcp.call(json!({"op":"load_sample","channel":"sampler","file":wav,"token":new["token"]}))?;
    assert_eq!(sampler["score"]["clips"], json!({}));
    let placed =
        cli.call(json!({"op":"import","path":wav,"start":48000,"token":sampler["token"]}))?;
    let notes = mcp.call(
        json!({"op":"notes","token":placed["token"],"pattern":"pattern-1",
        "set":{"one":{"channel":"sampler","tick":0,"duration":240,"pitch":60,"velocity":127}}}),
    )?;
    let beat = cli.call(
        json!({"op":"place","token":notes["token"],"pattern":"pattern-1","track":1,"tick":0}),
    )?;
    let target = dir.path().join("final.wav");
    cli.call(json!({"op":"export","path":target,"token":beat["token"]}))?;
    let data = hound::WavReader::open(target)?
        .into_samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(data.len(), 192000);
    // The Sampler plays its sample at C5 at FL's 78% default channel volume
    // and Circular center pan (-3 dB); the audio clip plays directly into Master.
    let expected_sampler = (0.25
        * philoop_music::mixer::default_channel_volume()
        * std::f64::consts::FRAC_1_SQRT_2) as f32;
    assert!((data[0] - expected_sampler).abs() < 1e-6);
    assert_eq!(data[24000], 0.);
    assert_eq!(data[96000], 0.25);
    let heard = mcp
        .call(json!({"op":"listen","token":beat["token"],"arguments":{"start":0,"stop":96000}}))?;
    let bytes = STANDARD.decode(
        heard["content"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["type"] == "audio")
            .context("Missing audio")?["data"]
            .as_str()
            .unwrap(),
    )?;
    let listen = hound::WavReader::new(std::io::Cursor::new(bytes))?
        .into_samples::<i16>()
        .collect::<Result<Vec<_>, _>>()?;
    assert!(listen
        .iter()
        .copied()
        .eq(data.iter().map(|s| (s * 32768.).round() as i16)));
    let filtered = mcp.call(
        json!({"op":"add_effect","token":beat["token"],"insert":"master","kind":"lowpass"}),
    )?;
    let changed=mcp.call(json!({"op":"arrange","token":filtered["token"],"edits":[{"path":["effects","lowpass","graph","nodes","Brightness","value"],"value":560}]}))?;
    let read = cli.call(json!({"op":"inspect"}))?;
    assert_eq!(
        read["score"]["effects"]["lowpass"]["graph"]["nodes"]["Brightness"]["value"],
        560
    );
    let undone =
        cli.call(json!({"op":"reverse_edit","token":read["token"],"target":changed["token"]}))?;
    let seen = mcp.call(json!({"op":"inspect"}))?;
    assert_eq!(seen["token"], undone["token"]);
    assert_eq!(seen["digest"], filtered["digest"]);
    Ok(())
}

#[test]
fn a_new_song_follows_its_placements_hits_and_recordings() -> Result<()> {
    const BAR: u64 = 96000;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("grow.sqlite");
    let wav = dir.path().join("long.wav");
    std::fs::write(
        &wav,
        philoop::listen::wav(48000, &[[0.25, -0.5]; 300_000], false)?,
    )?;
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    // A song has no length setting. Asking for one creates nothing.
    let listing = || -> Result<Vec<std::ffi::OsString>> {
        let mut names = std::fs::read_dir(dir.path())?
            .map(|entry| entry.map(|e| e.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    };
    let before = listing()?;
    for (option, value) in [("seconds", 30), ("bars", 4)] {
        for client in [&mut cli, &mut mcp] {
            let refused = client
                .call(json!({"op":"new","path":path,"playlist":true,option:value}))
                .map_or_else(|e| e.to_string(), |_| format!("new accepted {option}"));
            assert!(refused.contains("no fixed length"), "{refused}");
            assert_eq!(listing()?, before);
        }
    }
    // The empty project lasts one bar.
    let new = cli.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
    assert!(new["score"].get("length").is_none());
    assert_eq!(new["frames"], BAR);
    mcp.call(json!({"op":"open","path":path}))?;
    let placed = mcp.call(
        json!({"op":"place","token":new["token"],"pattern":"pattern-1",
        "track":1,"tick":30720,"id":"late"}),
    )?;
    assert_eq!(placed["frames"], 9 * BAR);
    // A kick on the last sixteenth plays its whole sample into bar ten. Like
    // FL Studio, the song still ends with the clip, and the kick rings on
    // past the end like a tail.
    let kit = cli.call(
        json!({"op":"add_channel","token":placed["token"],"kind":"sampler","voice":"Kick"}),
    )?;
    let kick = mcp.call(
        json!({"op":"notes","token":kit["token"],"pattern":"pattern-1","set":{
        "one":{"channel":"kick","tick":3600,"duration":240,"pitch":60,"velocity":127}}}),
    )?;
    assert_eq!(kick["frames"], 9 * BAR);
    // A note that ends on bar ten echoes past it, and export keeps the echo.
    let glass = cli.call(
        json!({"op":"add_channel","token":kick["token"],"kind":"instrument","voice":"Glass Keys"}),
    )?;
    let chord =
        mcp.call(json!({"op":"new_pattern","token":glass["token"],"name":"Chord","id":"chord"}))?;
    let last = cli.call(
        json!({"op":"notes","token":chord["token"],"pattern":"chord","set":{
        "last":{"channel":"glass-keys","tick":3600,"duration":240,"pitch":72,"velocity":110}}}),
    )?;
    let keys = mcp.call(json!({"op":"place","token":last["token"],"pattern":"chord",
        "track":2,"tick":34560,"id":"echo"}))?;
    assert_eq!(keys["frames"], 10 * BAR);
    let ringing = dir.path().join("ringing.wav");
    let out = cli.call(json!({"op":"export","path":ringing,"token":keys["token"]}))?;
    let heard = hound::WavReader::open(&ringing)?
        .into_samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    let frames = heard.len() as u64 / 2;
    assert!(
        frames > 10 * BAR + 4800 && frames < 10 * BAR + 30 * 48000,
        "{frames}"
    );
    let silence = philoop_music::length::SILENCE;
    assert!(heard[heard.len() - 2..].iter().any(|x| x.abs() > silence));
    let fresh = philoop_music::render(
        &path,
        keys["token"].as_str().unwrap(),
        0,
        frames + 96000,
        philoop::starter::registry(),
    )?;
    assert!(
        heard
            == fresh[..frames as usize]
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>()
    );
    assert!(fresh[frames as usize..]
        .iter()
        .flatten()
        .all(|x| x.abs() <= silence));
    assert_eq!(out["exported"], true);
    // The same tail choices as the desktop. Cut stops at the end. Wrap is
    // the song as Repeat plays it, a file exactly as long as the song with
    // the echo back over its start.
    let samples = |p: &std::path::Path| -> Result<Vec<f32>> {
        Ok(hound::WavReader::open(p)?
            .into_samples::<f32>()
            .collect::<Result<Vec<_>, _>>()?)
    };
    let end = 2 * 10 * BAR as usize;
    let cut = dir.path().join("cut.wav");
    mcp.call(json!({"op":"export","path":cut,"token":keys["token"],"tail":"cut"}))?;
    assert!(samples(&cut)? == heard[..end]);
    let looped = dir.path().join("loop.wav");
    cli.call(json!({"op":"export","path":looped,"token":keys["token"],"tail":"wrap"}))?;
    let wrapped = samples(&looped)?;
    assert_eq!(wrapped.len(), end);
    for (i, x) in wrapped.iter().enumerate() {
        let folded = heard[i] + heard.get(end + i).copied().unwrap_or(0.);
        assert!((x - folded).abs() <= silence, "{i}");
    }
    // A selection has the same choices.
    let part = dir.path().join("part.wav");
    cli.call(json!({"op":"export","path":part,"token":keys["token"],"regions":[[0,96000]],"tail":"wrap"}))?;
    assert_eq!(samples(&part)?.len(), 2 * 96000);
    // The last bar keeps the same echo as the song, since nothing starts
    // after it.
    let kept = dir.path().join("kept.wav");
    mcp.call(
        json!({"op":"export","path":kept,"token":keys["token"],"regions":[[9 * BAR, 10 * BAR]]}),
    )?;
    let kept = samples(&kept)?;
    assert!(kept.len() > 2 * BAR as usize);
    assert!(kept == heard[2 * 9 * BAR as usize..]);
    // The whole recording stays, past the previous end.
    let long =
        mcp.call(json!({"op":"import","path":wav,"start":10 * BAR,"token":keys["token"]}))?;
    assert_eq!(long["frames"], 14 * BAR);
    let target = dir.path().join("grown.wav");
    cli.call(json!({"op":"export","path":target,"token":long["token"]}))?;
    let data = hound::WavReader::open(&target)?
        .into_samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    let at = |frame: u64| [data[2 * frame as usize], data[2 * frame as usize + 1]];
    // Nothing sounds after the end, so the file ends there.
    assert_eq!(data.len() as u64, 2 * 14 * BAR);
    assert!((9 * BAR..9 * BAR + 4800).any(|f| at(f) != [0.; 2]));
    assert_eq!(at(10 * BAR + 299_999), [0.25, -0.5]);
    assert_eq!(at(10 * BAR + 300_000), [0.; 2]);
    // Removing the late clips and the recording shortens the song again,
    // to the one bar of an empty project.
    let clip = long["id"].as_str().context("Missing recording")?;
    let shorter = cli.call(json!({"op":"arrange","token":long["token"],"edits":[
        {"path":["playlist","placements","late"]},
        {"path":["playlist","placements","echo"]},
        {"path":["clips",clip]}]}))?;
    assert_eq!(shorter["frames"], BAR);
    let undone =
        mcp.call(json!({"op":"reverse_edit","token":shorter["token"],"target":shorter["token"]}))?;
    assert_eq!(undone["frames"], 14 * BAR);
    assert_eq!(undone["digest"], long["digest"]);
    Ok(())
}

#[test]
fn cli_and_mcp_listen_to_bars_added_after_the_first_listen() -> Result<()> {
    const BAR: u64 = 96000;
    const SECOND: u64 = 48000;
    // Hear one second from start and return its description and WAV blocks.
    let listen = |client: &mut Caller, token: &Value, start: u64| {
        let heard = client.call(json!({"op":"listen","token":token,
            "arguments":{"start":start,"stop":start + SECOND}}))?;
        let content = heard["content"].as_array().context("Missing content")?;
        let info: Value =
            serde_json::from_str(content[0]["text"].as_str().context("Missing text")?)?;
        let wavs = content[1..]
            .iter()
            .map(|a| -> Result<Vec<u8>> {
                Ok(STANDARD.decode(a["data"].as_str().context("Missing audio")?)?)
            })
            .collect::<Result<Vec<_>>>()?;
        anyhow::Ok((info, wavs))
    };
    for mcp in [false, true] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("outro.sqlite");
        let mut client = Caller::start(mcp)?;
        let new = client.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
        assert_eq!(new["frames"], BAR);
        // The first listen sets the original, a silent bar.
        let (_, original) = listen(&mut client, &new["token"], 0)?;
        // A Glass Keys note on bar 1 and a clip of it at bar 21 grow the song
        // far past the 30 seconds after the end that the first listen could
        // reach.
        let keys = client.call(json!({"op":"add_channel","token":new["token"],"kind":"instrument","voice":"Glass Keys"}))?;
        let note = client.call(
            json!({"op":"notes","token":keys["token"],"pattern":"pattern-1","set":{
            "high":{"channel":"glass-keys","tick":0,"duration":240,"pitch":72,"velocity":110}}}),
        )?;
        let first = client.call(
            json!({"op":"place","token":note["token"],"pattern":"pattern-1","track":1,"tick":0}),
        )?;
        let outro = client.call(json!({"op":"place","token":first["token"],"pattern":"pattern-1","track":1,"tick":76800}))?;
        assert_eq!(outro["frames"], 21 * BAR);
        let (info, heard) = listen(&mut client, &outro["token"], 20 * BAR)?;
        assert_eq!(info["audio"], json!(["current"]));
        let fresh = philoop_music::render(
            &path,
            outro["token"].as_str().unwrap(),
            20 * BAR,
            20 * BAR + SECOND,
            philoop::starter::registry(),
        )?;
        assert!(fresh.iter().flatten().any(|x| x.abs() > 0.001));
        assert!(heard == [philoop::listen::wav(48000, &fresh, true)?]);
        // The first window still pairs the original with the new note.
        let (info, paired) = listen(&mut client, &outro["token"], 0)?;
        assert_eq!(info["audio"], json!(["original", "current"]));
        assert!(paired[0] == original[0] && paired[1] != original[0]);
        // Listening reaches 30 seconds past the new end and no further.
        let reach = 21 * BAR + 30 * SECOND;
        listen(&mut client, &outro["token"], reach - SECOND)?;
        let past = listen(&mut client, &outro["token"], reach);
        assert!(past.is_err_and(|e| e.to_string().contains("Stay inside")));
    }
    Ok(())
}

impl Caller {
    fn monitor_status(&mut self, token: &Value) -> Result<Value> {
        let q = json!({"op":"monitor_status","token":token});
        if !self.mcp {
            return self.post(q);
        }
        let r=self.post(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"philoop","arguments":q}}))?;
        Ok(serde_json::from_str(
            r["result"]["content"][0]["text"]
                .as_str()
                .context("status")?,
        )?)
    }
}

#[test]
fn monitor_lifecycle_preserves_every_outcome_and_pins_the_audition() -> Result<()> {
    for mcp in [false, true] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("monitor.sqlite");
        let mut client = Caller::start(mcp)?;
        let mut peer = Caller::start(!mcp)?;
        let v = client.call(json!({"op":"new","playlist":true,"path":path,"bpm":120}))?;
        let mut head = v["token"].clone();
        peer.call(json!({"op":"open","path":path}))?;
        let db = rusqlite::Connection::open(&path)?;
        let start = |token: &Value| json!({"op":"start_monitor","token":token,"visits":[[0,4096]],"repeat":true});
        // Ride Master's fader.
        let ride = |token: &Value, id: &str, x: f64| json!({"op":"audition","token":token,"gesture":id,"edits":[{"path":["tracks","backing","gain"],"value":x}]});
        for scenario in ["pull", "invalid", "stop", "reject"] {
            client.call(start(&head))?;
            if scenario == "reject" {
                db.execute_batch("CREATE TRIGGER fail_write BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'reject test'); END;")?;
            }
            db.execute_batch("BEGIN IMMEDIATE")?;
            let mut ids = vec![];
            for (i, x) in [0.21, 0.93].into_iter().enumerate() {
                let id = format!("{scenario}-{i}");
                client.call(ride(&head, &id, x))?;
                let v = client.call(json!({"op":"release","token":head,"gesture":id}))?;
                ids.push(v["operation"].clone());
            }
            let private = client.call(json!({"op":"pull","token":head,"frames":128}))?;
            assert_eq!(private["heard"]["private"], true);
            assert_eq!(private["heard"]["verified_before_pull"], head);
            assert_eq!(private["heard"]["operations"], json!(ids));
            assert!(client.call(start(&head)).is_err());
            assert!(client.call(json!({"op":"open","path":path})).is_err());
            if matches!(scenario, "stop" | "reject") {
                client.call(ride(&head, "held", 0.78))?;
                let t = std::time::Instant::now();
                let r = client.call(json!({"op":"stop_monitor","token":head}))?;
                eprintln!(
                    "MCP={mcp} {scenario} Stop response while locked {:?}",
                    t.elapsed()
                );
                assert!(t.elapsed().as_secs_f64() < 1.);
                assert_eq!(r["stopped"], true);
                assert_eq!(r["pending"], 2);
                assert_eq!(r["receipts"][0]["gesture"], "held");
                assert_eq!(r["pending_operations"][1]["operation"], ids[1]);
            }
            db.execute_batch("ROLLBACK")?;
            let begin = std::time::Instant::now();
            if scenario != "reject" {
                let n = head
                    .as_str()
                    .unwrap()
                    .rsplit_once('.')
                    .unwrap()
                    .1
                    .parse::<u64>()?
                    + 2;
                while db.query_row("SELECT COUNT(*) FROM changes", [], |r| r.get::<_, u64>(0))? < n
                {
                    ensure!(begin.elapsed().as_secs() < 12, "Save timeout");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            let mut seen = vec![];
            if scenario == "invalid" {
                assert!(client
                    .call(json!({"op":"pull","token":head,"frames":0}))
                    .is_err());
            }
            if scenario == "pull" {
                let v = client.call(json!({"op":"pull","token":head,"frames":128}))?;
                head = v["state"]["token"].clone();
                seen.extend(v["state"]["receipts"].as_array().unwrap().clone());
            }
            loop {
                let state = client.monitor_status(&head)?;
                head = state["token"].clone();
                seen.extend(state["receipts"].as_array().context("No receipts")?.clone());
                if state["pending"] == 0 {
                    break;
                }
                ensure!(begin.elapsed().as_secs() < 12, "No outcome");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            eprintln!("MCP={mcp} {scenario} {seen:?}");
            assert_eq!(seen.len(), 2);
            for (i, e) in seen.iter().enumerate() {
                assert_eq!(e["operation"], ids[i]);
                assert_eq!(e["gesture"], format!("{scenario}-{i}"));
                if scenario == "reject" {
                    assert_eq!(e["kind"], "rejected");
                    assert!(e["edits"].is_array());
                } else {
                    assert_eq!(e["kind"], "saved");
                    assert!(e["token"].is_string());
                }
            }
        }
        db.execute_batch("DROP TRIGGER fail_write")?;
        client.call(start(&head))?;
        client.call(ride(&head, "stale", 0.15))?;
        let current =
            peer.call(json!({"op":"insert","token":head,"insert":"master","gain":0.48}))?;
        for q in [
            json!({"op":"pull","token":head,"frames":128}),
            ride(&head, "stale", 0.25),
            json!({"op":"release","gesture":"stale","token":head}),
            json!({"op":"commit","gesture":"stale","token":current["token"]}),
        ] {
            assert!(client.call(q).is_err());
        }
        assert_eq!(
            peer.call(json!({"op":"inspect"}))?["token"],
            current["token"]
        );
    }
    Ok(())
}

#[test]
fn neutral_sequence_never_claims_the_musicians_receipt() -> Result<()> {
    for mcp in [false, true] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("neutral.sqlite");
        let mut c = Caller::start(mcp)?;
        let v = c.call(json!({"op":"new","playlist":true,"demo":true,"bpm":120,"path":path}))?;
        let mut desk = philoop::Desk::default();
        desk.request(&json!({"op":"open","path":path}), true)?;
        let mut snare = v["score"]["playlist"]["patterns"]["pocket"]["events"]["snare-4"].clone();
        snare["velocity"] = json!(75);
        let before = desk.request(
            &json!({"op":"notes","token":v["token"],"pattern":"pocket","set":{"snare-4":snare}}),
            true,
        )?;
        let token = &before["token"];
        // The Kick insert's fader is at 0.76 already.
        let gain =
            |x: f64| json!({"op":"arrange","edits":[{"path":["tracks","1","gain"],"value":x}]});
        let neutral = gain(0.76);
        let clean = c.call(json!({"op":"sequence","token":token,"operations":[neutral]}))?;
        assert_eq!(clean["token"], *token);
        assert_eq!(clean["receipts"], json!([]));
        assert!(clean["outcomes"][0]["edit_token"].is_null());
        let mut direct = neutral.clone();
        direct["token"] = token.clone();
        let same = c.call(direct)?;
        assert_eq!(same["changed"], false);
        assert!(same["edit_token"].is_null());
        assert_eq!(
            c.call(json!({"op":"edit_history","token":token}))?["history"],
            json!([[], []])
        );
        c.call(json!({"op":"start_monitor","token":token,"visits":[[0,128]]}))?;
        c.call(
            json!({"op":"audition","token":token,"gesture":"neutral","edits":neutral["edits"]}),
        )?;
        let same = c.call(json!({"op":"commit","token":token,"gesture":"neutral"}))?;
        assert!(same["edit_token"].is_null());
        assert_eq!(same["token"], *token);
        // An unchanged FL Studio gesture is no edit either. The fifth
        // operation removes a note that is not there.
        let quiet = json!({"op":"insert","insert":1,"gain":0.76});
        let missing = json!({"op":"notes","pattern":"pocket","remove":["missing"]});
        let batch=c.call(json!({"op":"sequence","token":token,"operations":[neutral,gain(0.35),gain(0.35),quiet,missing,gain(1.0)]}))?;
        assert_eq!(batch["failed_index"], 4);
        assert!(batch["stopped"].as_str().unwrap().contains("Missing note"));
        assert_eq!(batch["receipts"].as_array().unwrap().len(), 2);
        assert_eq!(batch["outcomes"][1]["edit_token"], batch["receipts"][0]);
        assert_eq!(batch["outcomes"][3]["edit_token"], batch["receipts"][1]);
        assert_eq!(batch["outcomes"][2]["changed"], false);
        assert!(!batch["receipts"].as_array().unwrap().contains(token));
        assert_eq!(c.call(json!({"op":"inspect"}))?["score"], before["score"]);
        let mut head = batch["token"].clone();
        for receipt in batch["receipts"].as_array().unwrap().iter().rev() {
            let undo = c.call(json!({"op":"reverse_edit","target":receipt,"token":head}))?;
            assert_eq!(undo["score"]["playlist"], before["score"]["playlist"]);
            head = undo["token"].clone();
        }
    }
    Ok(())
}

#[test]
fn reveal_bass_release_and_edit_nested_distortion() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("bass.sqlite");
    let mut cli = Caller::start(false)?;
    let v = cli.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
    let mut nodes = json!({"Input/Gain":{"op":"control","value":9.0},"Output/Gain":{"op":"control","value":0.7}});
    for i in 0..2 {
        nodes[format!("Input/in{i}")] = json!({"op":"input","channel":i});
        nodes[format!("Input/amp{i}")] =
            json!({"op":"mul","a":format!("Input/in{i}"),"b":"Input/Gain"});
        nodes[format!("Color/Shape/Drive/curve{i}")] =
            json!({"op":"tanh","input":format!("Input/amp{i}")});
        nodes[format!("Output/out{i}")] =
            json!({"op":"mul","a":format!("Color/Shape/Drive/curve{i}"),"b":"Output/Gain"});
    }
    let kit =
        cli.call(json!({"op":"add_channel","token":v["token"],"kind":"sampler","voice":"Kick"}))?;
    let beat = cli.call(
        json!({"op":"notes","token":kit["token"],"pattern":"pattern-1","set":{
        "kick":{"channel":"kick","tick":240,"pitch":60,"duration":120,"velocity":100}}}),
    )?;
    let kick = &beat["score"]["playlist"]["patterns"]["pattern-1"]["events"]["kick"]["tick"];
    // A stock bass synth on insert 2 with a nested distortion, written as
    // score paths, with an Answer pattern on Playlist track 2.
    let song=cli.call(json!({"op":"arrange","token":beat["token"],"edits":[
    {"path":["instruments","low"],"value":{"op":"stock","params":{"attack":0.002,"wave":"triangle","gain":0.3}}},
    {"path":["playlist","channels","low"],"value":{"name":"Bass Synth","position":2,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
    {"path":["tracks","2"],"value":{"name":"Bass","instruments":["low"],"effects":["Distortion"]}},
    {"path":["effects","Distortion"],"value":{"op":"patch","graph":{"nodes":nodes,"outputs":["Output/out0","Output/out1"]}}},
    {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["attack"]}},
    {"path":["playlist","patterns","answer"],"value":{"name":"Answer","events":{"low":{"channel":"low","tick":kick,"pitch":36,"velocity":95,"duration":960}}}},
    {"path":["playlist","placements","beat"],"value":{"pattern":"pattern-1","tick":0,"track":1}},
    {"path":["playlist","placements","bass1"],"value":{"pattern":"answer","tick":0,"track":2}}
 ]}))?;
    let task = philoop::harness::task(
        &path,
        &song,
        &json!({"track":"2","text":"Give me a knob for how quickly the bass fades out after I release a key."}),
    )?;
    let verified = philoop::harness::verify_request(&path, &task)?;
    let mut mcp = Caller::start(true)?;
    let open = mcp.call(json!({"op":"open","path":path}))?;
    assert_eq!(open["token"], verified["token"]);
    assert_eq!(open["digest"], verified["digest"]);
    let listen = |client: &mut Caller, v: &Value| {
        client.call(
            json!({"op":"listen","token":v["token"],"arguments":{"start":42000,"stop":48000}}),
        )
    };
    let old = listen(&mut mcp, &open)?;
    // Local deterministic client handles this one reviewed request.
    ensure!(
        task["request"].as_str().unwrap().contains("fades out"),
        "Unhandled request"
    );
    let release = mcp.call(json!({"op":"arrange","token":open["token"],"edits":[
       {"path":["instruments","low","params","release"],"value":0.6},
       {"path":["playlist","panels","low","pins"],"value":["attack","release"]}
    ]}))?;
    assert_ne!(old["content"], listen(&mut mcp, &release)?["content"]);
    let wave = |v: &Value| -> Result<Vec<f32>> {
        let out = root
            .path()
            .join(format!("{}.wav", v["token"].as_str().unwrap()));
        let mut client = Caller::start(false)?;
        client.call(json!({"op":"open","path":path}))?;
        client.call(json!({"op":"export","token":v["token"],"path":out}))?;
        Ok(hound::WavReader::open(out)?
            .into_samples::<f32>()
            .collect::<Result<Vec<_>, _>>()?)
    };
    let wet = wave(&release)?;
    assert!(wet[84000..96000].iter().any(|s| s.abs() > 0.001));
    let dry=cli.call(json!({"op":"route_effect","token":release["token"],"track":"2","effect":"Distortion","connected":false}))?;
    assert!(wet != wave(&dry)?);
    let again=cli.call(json!({"op":"route_effect","token":dry["token"],"track":"2","effect":"Distortion","connected":true}))?;
    assert!(wet == wave(&again)?);
    let shaped = mcp.call(json!({"op":"arrange","token":again["token"],"edits":[
    {"path":["effects","Distortion","graph","nodes","Color/Shape/Drive/curve0","op"],"value":"sin"},
    {"path":["effects","Distortion","graph","nodes","Input/Gain","value"],"value":5.0}
    ]}))?;
    assert!(wet != wave(&shaped)?);
    assert_eq!(
        shaped["score"]["playlist"]["panels"]["low"]["pins"],
        json!(["attack", "release"])
    );
    Ok(())
}

#[test]
#[ignore = "reviewed Flare source, trusted Philoop typed compiler and Batch"]
fn typed_python_chord_balance() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("bass.sqlite");
    let mut client = Caller::start(false)?;
    let v = client.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
    let spec = philoop::typed::template("instrument")?;
    let parsed: philoop_engine::processor::Spec = serde_json::from_value(spec.clone())?;
    let proposal=client.call(json!({"op":"propose","token":v["token"],"processors":[{"spec":spec,"authorized_digest":parsed.digest(),"id":"low","voices":2,"release":4096,"params":{"edge":0.35}}],"edits":[
 {"path":["tracks","3"],"value":{"instruments":["low"],"name":"Bass Synth"}},
 {"path":["playlist","channels","low"],"value":{"name":"Bass Synth","position":1,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
 {"path":["playlist","patterns","bass"],"value":{"name":"Answer","events":{
 "left":{"channel":"low","tick":0,"pitch":43,"velocity":93,"duration":240},"right":{"channel":"low","tick":0,"pitch":50,"velocity":89,"duration":240}}}},
 {"path":["playlist","placements","both"],"value":{"pattern":"bass","tick":0,"track":1}}]}))?;
    let built=client.call(json!({"op":"adopt","token":v["token"],"ticket":proposal["ticket"],"checked":proposal["checked"]}))?;
    let center = client.call(json!({"op":"inspect"}))?;
    let stereo = client.call(json!({"op":"arrange","token":center["token"],"edits":[
 {"path":["playlist","patterns","bass","events","left","pan"],"value":-100},
 {"path":["playlist","patterns","bass","events","right","pan"],"value":100}]}))?;
    drop(client);
    let mut client = Caller::start(true)?;
    let opened = client.call(json!({"op":"open","path":path}))?;
    assert_eq!(opened["score"], stereo["score"]);
    let t = &opened["token"];
    client.call(json!({"op":"authorize","token":t,"identity":built["identities"][0]}))?;
    let live = |client: &mut Caller, t: &Value| -> Result<Vec<[f32; 2]>> {
        client.call(json!({"op":"start_monitor","token":t,"visits":[[0,8192]]}))?;
        let samples = client.call(json!({"op":"pull","token":t,"frames":8192}))?;
        client.call(json!({"op":"stop_monitor","token":t}))?;
        Ok(serde_json::from_value(samples["audio"].clone())?)
    };
    let heard = live(&mut client, t)?;
    let offline=client.call(json!({"op":"preview","engine":std::env::var("PHILOOP_RENDER")?,"token":t,"store":root.path().join("store"),"fresh":true,"start":0,"stop":8192,"targets":["score/instrument/low"]}))?;
    let batch: Vec<[f32; 2]> =
        serde_json::from_value(offline["targets"]["score/instrument/low"].clone())?;
    assert_eq!(batch.len(), 8192);
    assert!(batch == heard);
    let restore =
        client.call(json!({"op":"reverse_edit","token":t,"target":stereo["edit_token"]}))?;
    assert_eq!(restore["score"], center["score"]);
    let mut head = restore["token"].clone();
    for (i, other) in ["right", "left"].into_iter().enumerate() {
        let single =
            client.call(json!({"op":"notes","token":head,"pattern":"bass","remove":[other]}))?;
        let mono = live(&mut client, &single["token"])?;
        assert!(mono[6000..6200].iter().any(|f| f[i].abs() > 0.001));
        assert!(heard.iter().zip(&mono).all(|(x, y)| x[i] == y[i]));
        head = client.call(
            json!({"op":"reverse_edit","target":single["edit_token"],"token":single["token"]}),
        )?["token"]
            .clone();
    }
    Ok(())
}

#[test]
fn delegated_comp_keeps_kick_and_adapts_bass_without_touching_the_pair() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.sqlite");
    let mut musician = Caller::start(false)?;
    let mut agent = Caller::start(true)?;
    let base =
        musician.call(json!({"op":"new","path":path,"playlist":true,"demo":true,"bpm":120}))?;
    let own = musician.call(json!({"op":"fork","paired":true,"token":base["token"]}))?;
    let peer = own["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["role"] == "agent")
        .unwrap();
    let alt = agent.call(json!({"op":"open","path":path.with_file_name(peer["name"].as_str().unwrap()),"identity":peer["identity"]}))?;
    let other = alt["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["role"] == "musician")
        .unwrap();
    let chord = musician.call(json!({"op":"arrange","token":own["token"],"edits":[
        {"path":["playlist","patterns","glass","events","key0","pitch"],"value":49},
        {"path":["playlist","patterns","pocket","events","kick-0","tick"],"value":120}
    ]}))?;
    // The agent moves the kick too and adds a Sub Bass line on track 3.
    let line = agent.call(json!({"op":"arrange","token":alt["token"],"edits":[
        {"path":["playlist","patterns","pocket","events","kick-0","tick"],"value":240},
        {"path":["playlist","patterns","bass"],"value":{"name":"Bass","events":{"a":{"channel":"bass","pitch":36,"velocity":90,"tick":240,"duration":720}}}},
        {"path":["playlist","placements","line"],"value":{"pattern":"bass","tick":0,"track":3}}
    ]}))?;
    let t = &line["token"];
    // The pages are FL Studio's four windows, in F-key order.
    for gone in [0, 5] {
        let page = agent.call(json!({"op":"show_workspace","page":gone,"frame":6000,"token":t}));
        assert!(page.unwrap_err().to_string().contains("page 1–4"));
    }
    agent.call(json!({"op":"show_workspace","page":1,"frame":6000,"placement":"line","track":"6","token":t}))?;
    let view = agent.call(json!({"op":"take_links","token":t}))?;
    assert!(view
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["view"]["frame"] == 6000));
    let report = agent.call(
        json!({"op":"compare_take","token":t,"name":other["name"],"identity":other["identity"]}),
    )?;
    let r = &report["comparison"];
    let choices = r["choices"].as_array().unwrap();
    assert!(choices
        .iter()
        .any(|row| row["conflict"] == true && row["edit"]["path"][4] == "kick-0"));
    assert!(r["listen_for"]
        .as_array()
        .unwrap()
        .iter()
        .any(|h| h.as_str().unwrap().contains("line/a")));
    // The delegated client keeps its own kick. It tries both pitches against
    // the musician's new voicing before proposing the octave below its root.
    let selected = choices
        .iter()
        .enumerate()
        .filter_map(|(i, c)| (c["conflict"] == false).then_some(i))
        .collect::<Vec<_>>();
    let comp=agent.call(json!({"op":"fork","comp":true,"token":t,"name":other["name"],"identity":other["identity"],"source":chord["token"],"choices":selected}))?;
    let pitch = comp["score"]["playlist"]["patterns"]["glass"]["events"]["key0"]["pitch"]
        .as_u64()
        .unwrap()
        - 12;
    let edits = json!([{"path":["playlist","patterns","bass","events","a","pitch"],"value":pitch}]);
    let preview = |c: &mut Caller, t: &Value, edits: Value| -> Result<Vec<[f32; 2]>> {
        let v = c.call(json!({"op":"preview","token":t,"edits":edits,"start":0,"stop":12288}))?;
        Ok(serde_json::from_value(
            v["targets"][v["target"].as_str().unwrap()].clone(),
        )?)
    };
    let together = preview(&mut agent, &comp["token"], json!([]))?;
    let adapted = preview(&mut agent, &comp["token"], edits.clone())?;
    assert!(together[..6000] == adapted[..6000] && together[6000..] != adapted[6000..]);
    assert_eq!(agent.call(json!({"op":"inspect"}))?["token"], comp["token"]);
    let changed = agent.call(json!({"op":"arrange","token":comp["token"],"edits":edits}))?;
    assert_eq!(
        changed["score"]["playlist"]["patterns"]["pocket"]["events"]["kick-0"]["tick"],
        240
    );
    let reopened = musician.call(json!({"op":"open","path":comp["workspace"]}))?;
    assert!(preview(&mut musician, &reopened["token"], json!([]))? == adapted);
    for original in [&line, &chord, &base] {
        let file = if original["token"] == *t {
            &alt["workspace"]
        } else if original["token"] == chord["token"] {
            &own["workspace"]
        } else {
            &base["workspace"]
        };
        assert_eq!(
            philoop::snapshot(std::path::Path::new(file.as_str().unwrap()), None)?["score"],
            original["score"]
        );
    }
    eprintln!("Two proposed kick times, revoicing and bass clash. Adapted pitch {pitch}, first 6000 frames identical, entire 12288-frame proposal verified on reopen.");
    Ok(())
}

fn kick_ticks(v: &Value) -> [u64; 2] {
    let p = &v["score"]["playlist"];
    ["beat0", "beat1"].map(|key| {
        p["patterns"][p["placements"][key]["pattern"].as_str().unwrap()]["events"]["kick"]["tick"]
            .as_u64()
            .unwrap()
    })
}

/// A paired take changes a clip of its own with FL Studio's Make unique, or
/// the shared pattern. The musician compares, tries and keeps the choices,
/// and each one replays exactly after reopening.
#[test]
fn paired_unique_clips_and_conflicts_replay() -> Result<()> {
    for flip in [false, true] {
        for mode in ["unique", "same", "different"] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("main.sqlite");
            let mut player = Caller::start(flip)?;
            let mut agent = Caller::start(!flip)?;
            let draft = player.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
            let base = player.call(json!({"op":"sequence","token":draft["token"],"operations":[
                {"op":"add_channel","kind":"sampler","voice":"Kick"},
                {"op":"add_channel","kind":"sampler","voice":"Hat"},
                {"op":"notes","pattern":"pattern-1","set":{
                    "kick":{"channel":"kick","tick":0,"duration":240,"pitch":60,"velocity":100},
                    "hat":{"channel":"hat","tick":2880,"duration":240,"pitch":60,"velocity":88}}},
                {"op":"place","pattern":"pattern-1","track":1,"tick":0,"id":"beat0"},
                {"op":"place","pattern":"pattern-1","track":1,"tick":3840,"id":"beat1"}
            ]}))?;
            assert_eq!(base["receipts"].as_array().unwrap().len(), 5);
            let base = player.call(json!({"op":"inspect"}))?;
            let own = player.call(json!({"op":"fork","token":base["token"],"paired":true}))?;
            let peer = own["links"]
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["role"] == "agent")
                .unwrap();
            let alt=agent.call(json!({"op":"open","path":path.with_file_name(peer["name"].as_str().unwrap()),"identity":peer["identity"]}))?;
            let [first, last] = if flip {
                ["beat1", "beat0"]
            } else {
                ["beat0", "beat1"]
            };
            let kick = |pattern: &str, tick: u64| {
                json!({"op":"notes","pattern":pattern,"set":{
                "kick":{"channel":"kick","tick":tick,"duration":240,"pitch":60,"velocity":100}}})
            };
            let mut here = own.clone();
            if mode == "different" {
                let mut hat =
                    base["score"]["playlist"]["patterns"]["pattern-1"]["events"]["hat"].clone();
                hat["velocity"] = json!(23);
                let mut cmd = json!({"op":"notes","pattern":"pattern-1","set":{"hat":hat}});
                cmd["token"] = here["token"].clone();
                here = player.call(cmd)?;
            } else if mode == "same" {
                let mut cmd = kick("pattern-1", 480);
                cmd["token"] = here["token"].clone();
                here = player.call(cmd)?;
            }
            // The agent gives one clip its own pattern and moves its kick, or
            // moves the kick in the shared pattern.
            let proposal = if mode == "unique" {
                let done =
                    agent.call(json!({"op":"sequence","token":alt["token"],"operations":[
                        {"op":"make_unique","placement":first,"id":"own"},
                        kick("own", 960)
                    ]}))?;
                assert_eq!(done["receipts"].as_array().unwrap().len(), 2);
                agent.call(json!({"op":"inspect"}))?
            } else {
                let mut cmd = kick("pattern-1", 960);
                cmd["token"] = alt["token"].clone();
                agent.call(cmd)?
            };
            let q = json!({"op":"compare_take","token":here["token"],"name":peer["name"],"identity":peer["identity"]});
            let mut plan = player.call(q)?["comparison"].take();
            let rows = plan["choices"].as_array().unwrap().clone();
            assert_eq!(rows.iter().any(|r| r["conflict"] == true), mode == "same");
            plan["choices"] = json!((0..rows.len()).rev().collect::<Vec<_>>());
            plan["op"] = json!("fork");
            plan["comp"] = json!(true);
            if matches!(mode, "unique" | "same") {
                let mut partial = plan.clone();
                if mode == "unique" {
                    // The new pattern and the clip that plays it go together.
                    assert_eq!(rows.len(), 2);
                    assert!(rows.iter().all(|r| r["requires"] == json!([0, 1])));
                    partial["choices"] = json!([0]);
                }
                let links = player.call(json!({"op":"take_links","token":here["token"]}))?;
                assert!(player.call(partial.clone()).is_err());
                partial["op"] = json!("adopt_take");
                assert!(player.call(partial).is_err());
                assert_eq!(
                    player.call(json!({"op":"inspect"}))?["token"],
                    here["token"]
                );
                assert_eq!(
                    player.call(json!({"op":"take_links","token":here["token"]}))?,
                    links
                );
                plan["resolve"] = json!("take");
            }
            let comp = player.call(plan.clone())?;
            let mut expected = match mode {
                "unique" => [960, 0],
                _ => [960, 960],
            };
            if flip {
                expected.reverse();
            }
            assert_eq!(kick_ticks(&comp), expected);
            let pl = &comp["score"]["playlist"];
            let target = pl["placements"][first]["pattern"].as_str().unwrap();
            assert_eq!(
                pl["patterns"][target]["events"]["hat"]["velocity"],
                if mode == "different" { 23 } else { 88 }
            );
            assert_eq!(pl["placements"][last]["pattern"], "pattern-1", "{mode}");
            let audio = render(
                std::path::Path::new(comp["workspace"].as_str().unwrap()),
                &comp,
                192000,
            )?;
            for (i, tick) in expected.iter().enumerate() {
                let start = i * 96000;
                let at = start + *tick as usize * 25;
                assert!(audio[start..at].iter().all(|v| *v == [0.; 2]));
                assert!(audio[at..at + 2048].iter().any(|v| v[0].abs() > 0.01));
            }
            player.call(json!({"op":"open","path":own["workspace"]}))?;
            plan["op"] = json!("adopt_take");
            let adopted = player.call(plan)?;
            assert_eq!(adopted["score"], comp["score"]);
            let mut t = adopted["token"].clone();
            for expected in [&here, &comp] {
                let mut reopened = Caller::start(!flip)?;
                let v = reopened.call(json!({"op":"open","path":own["workspace"]}))?;
                assert_eq!(v["token"], t);
                let reverted = reopened.call(json!({"op":"reverse_edit","token":t,"target":t}))?;
                assert_eq!(reverted["score"], expected["score"]);
                t = reverted["token"].clone();
            }
            let redo = player.call(json!({"op":"open","path":own["workspace"]}))?;
            assert!(
                render(
                    std::path::Path::new(own["workspace"].as_str().unwrap()),
                    &redo,
                    192000
                )? == audio
            );
            assert_eq!(
                agent.call(json!({"op":"inspect"}))?["score"],
                proposal["score"]
            );
            assert_eq!(philoop::snapshot(&path, None)?["score"], base["score"]);
            eprintln!("{mode} {first}: {expected:?}, 192000 stereo frames on reopen after adoption, Undo and Redo");
        }
    }
    Ok(())
}

#[test]
fn checked_playlist_history_across_clients() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.sqlite");
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let main = cli.call(json!({"op":"new","path":path}))?;
    assert!(main["score"]["playlist"].is_object());
    let take = cli.call(json!({"op":"fork","token":main["token"],"paired":true}))?;
    let branch = &take["workspace"];
    let gain=cli.call(json!({"op":"arrange","token":take["token"],"edits":[{"path":["tracks","backing","gain"],"value":0.45}]}))?;
    mcp.call(json!({"op":"open","path":branch}))?;
    let pan=mcp.call(json!({"op":"arrange","token":gain["token"],"edits":[{"path":["tracks","backing","pan"],"value":0.75}]}))?;
    let mut head = pan["token"].clone();
    assert!(cli
        .call(json!({"op":"undo","token":gain["token"],"checked":take["digest"]}))
        .is_err());
    for (i, (op, want, counts)) in [
        ("undo", &gain, [1, 1]),
        ("undo", &take, [0, 2]),
        ("redo", &gain, [1, 1]),
        ("redo", &pan, [2, 0]),
    ]
    .into_iter()
    .enumerate()
    {
        let client = if i % 2 == 0 { &mut cli } else { &mut mcp };
        client.call(json!({"op":"open","path":branch}))?;
        let v = client.call(json!({"op":op,"token":head,"checked":want["digest"]}))?;
        assert_eq!(v["score"], want["score"]);
        head = v["token"].clone();
        let reopened = client.call(json!({"op":"open","path":branch}))?;
        let file = std::path::Path::new(branch.as_str().unwrap());
        let status =
            philoop_music::Session::open_native(file, "agent", philoop_music::Stop::default())?
                .status();
        for response in [&v, &reopened, &status] {
            assert_eq!(response["can_undo"], counts[0] > 0);
            assert_eq!(response["can_redo"], counts[1] > 0);
        }
        assert_eq!(
            philoop_music::project(file, json!({"op":"historical","expected":head}))?["score"],
            v["score"]
        );
        let history = client.call(json!({"op":"edit_history","token":head}))?;
        assert_eq!(
            [0, 1].map(|k| history["history"][k].as_array().unwrap().len()),
            counts
        );
    }
    assert_eq!(philoop::snapshot(&path, None)?["digest"], main["digest"]);
    Ok(())
}

#[test]
fn live_compound_receipts_restore_exact_sound_through_both_clients() -> Result<()> {
    for mcp in [false, true] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("main.sqlite");
        let mut writer = Caller::start(mcp)?;
        // After Hours, where Glass Keys plays through insert 4 and its Colour
        // lowpass from the first beat.
        let main = writer.call(json!({"op":"new","path":path,"demo":true,"bpm":120}))?;
        let take = writer.call(json!({"op":"fork","token":main["token"],"paired":true}))?;
        let file = std::path::Path::new(take["workspace"].as_str().unwrap());
        let open = json!({"op":"open","path":file});
        let hear = |v: &Value| {
            philoop_music::render(
                file,
                v["token"].as_str().unwrap(),
                4096,
                8192,
                philoop::starter::registry(),
            )
        };
        let wet = hear(&take)?;
        let mut both = vec![
            json!({"path":["tracks","4","gain"],"value":0.6}),
            json!({"path":["tracks","4","pan"],"value":0.8}),
        ];
        if mcp {
            both.reverse()
        }
        for (gesture, edits) in [
            ("dry", json!([{"path":["tracks","4","effects"],"value":[]}])),
            (
                "wet",
                json!([{"path":["tracks","4","effects"],"value":["colour"]}]),
            ),
            ("mix", json!(both)),
        ] {
            let before = writer.call(open.clone())?;
            let original = hear(&before)?;
            let token = &before["token"];
            writer.call(
                json!({"op":"start_monitor","token":token,"visits":[[4096,8192]],"repeat":true}),
            )?;
            writer.call(json!({"op":"pull","token":token,"frames":6887}))?;
            let preview = json!({"op":"audition","token":token,"gesture":gesture,"edits":edits});
            writer.call(preview.clone())?;
            writer.call(json!({"op":"cancel","token":token,"gesture":gesture}))?;
            assert_eq!(philoop::snapshot(file, None)?["token"], *token);
            writer.call(preview)?;
            let after = writer.call(json!({"op":"commit","token":token,"gesture":gesture}))?;
            let changed = hear(&after)?;
            assert_ne!(original, changed);
            if gesture == "wet" {
                assert_eq!(changed, wet)
            }
            let end = &after["token"];
            writer.call(json!({"op":"stop_monitor","token":end}))?;
            let mut peer = Caller::start(!mcp)?;
            let reopened = peer.call(open.clone())?;
            assert_eq!(reopened["digest"], after["digest"]);
            for status in [&after["monitor"], &after, &reopened] {
                assert_eq!(status["can_undo"], true);
                assert_eq!(status["can_redo"], false);
                assert_eq!(status["undo_target"], *end);
            }
            let prior = peer.call(json!({"op":"preview_revert","token":end,"target":end}))?;
            assert_eq!(prior["digest"], before["digest"]);
            assert!(peer
                .call(json!({"op":"undo","token":end,"checked":after["digest"]}))
                .is_err());
            assert_eq!(philoop::snapshot(file, None)?["token"], *end);
            let undo = peer.call(json!({"op":"undo","token":end,"checked":before["digest"]}))?;
            assert_eq!(undo["score"], before["score"]);
            assert_eq!(hear(&undo)?, original);
            let ready = writer.call(open.clone())?;
            assert_eq!(ready["can_redo"], true);
            assert_eq!(ready["redo_target"], undo["token"]);
            let redo = writer
                .call(json!({"op":"redo","token":ready["token"],"checked":after["digest"]}))?;
            assert_eq!(redo["score"], after["score"]);
            assert_eq!(hear(&redo)?, changed);
        }
        let protected = writer.call(json!({"op":"open","path":path}))?;
        assert_eq!(protected["digest"], main["digest"]);
        assert_eq!(protected["can_undo"], false);
    }
    Ok(())
}

#[test]
fn a_damaged_sound_receipt_cannot_invent_an_undo_or_hide_an_older_change() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = root.join("main.sqlite");
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    // After Hours, where the Kick insert has a fader and no pan yet.
    let created = cli.call(json!({"op":"new","path":main,"demo":true,"bpm":120}))?;
    let first = cli.call(json!({"op":"fork","token":created["token"],"paired":true}))?;
    let changed = cli.call(json!({"op":"arrange","token":first["token"],"edits":[
        {"path":["tracks","1","gain"],"value":0.6},
        {"path":["tracks","1","pan"],"value":0.8}
    ]}))?;
    let undo = cli.call(json!({"op":"undo","token":changed["token"],"checked":first["digest"]}))?;
    let redo = cli.call(json!({"op":"redo","token":undo["token"],"checked":changed["digest"]}))?;
    assert_eq!(changed["digest"], redo["digest"]);
    let copy = root.join("broken.sqlite");
    for seq in [1, 3] {
        for alter in [
            "UPDATE sound_inverses SET inverse=json_set(inverse,'$[0].value',0.12)",
            "UPDATE sound_inverses SET inverse=json_remove(inverse,'$[1]')",
            "UPDATE sound_inverses SET inverse=json_set(inverse,'$[0].path[2]','foo')",
            "UPDATE sound_inverses SET inverse=json_array(json_extract(inverse,'$[1]'),json_extract(inverse,'$[0]'))",
            "UPDATE changes SET edits=json_array(json_extract(edits,'$[1]'),json_extract(edits,'$[0]'))",
            "DELETE FROM sound_inverses",
        ] {
            std::fs::copy(first["workspace"].as_str().unwrap(), &copy)?;
            let db=rusqlite::Connection::open(&copy)?;
            assert_eq!(db.execute(&format!("{alter} WHERE sequence=?"),[seq])?,1);
            drop(db);
            let before = std::fs::read(&copy)?;
            let open = json!({"op":"open","path":copy});
            assert!(cli.call(open.clone()).is_err());
            assert!(mcp.call(open).is_err());
            assert!(philoop_music::Session::open_native(&copy,"musician",philoop_music::Stop::default()).is_err());
            for op in ["inspect","preview_revert","undo","edit"] {
                let request=json!({"op":op,"expected":redo["token"],"target":redo["token"],"actor":"musician","checked":undo["digest"],"edits":[{"path":["tracks","backing","gain"],"value":0.3}]});
                assert!(philoop_music::project(&copy,request).is_err(),"{alter} at {seq} accepted by {op}");
            }
            assert_eq!(std::fs::read(&copy)?,before);
        }
    }
    Ok(())
}

#[test]
fn fl_studio_2026_parity_operations_work_through_cli_and_mcp() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("parity.sqlite");
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let created = cli.call(json!({"op":"new","path":path,"demo":true,"bpm":120}))?;
    mcp.call(json!({"op":"open","path":path}))?;

    let mut receipts = vec![];
    let r = &mut receipts;
    // 1. Solo-by-muting (channel, track, insert) with restore, plus clone_channel for instruments.
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"solo_channel","channel":"keys"}),
        &created,
    )?;
    assert_eq!(v["score"]["playlist"]["channels"]["kick"]["mute"], true);
    assert_eq!(v["score"]["playlist"]["channels"]["keys"]["mute"], false);
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"solo_channel","channel":"keys"}),
        &v,
    )?;
    assert_eq!(v["score"]["playlist"]["channels"]["kick"]["mute"], false);

    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"clone_channel","channel":"keys"}),
        &v,
    )?;
    let cloned = v["id"].as_str().unwrap().to_owned();
    assert!(v["score"]["instruments"].get(&cloned).is_some());

    let v = gesture(&mut mcp, r, json!({"op":"solo_track","track":1}), &v)?;
    assert_eq!(v["score"]["playlist"]["tracks"]["2"]["mute"], true);
    let v = gesture(&mut mcp, r, json!({"op":"solo_track","track":1}), &v)?;
    assert_ne!(v["score"]["playlist"]["tracks"]["2"]["mute"], true);

    // 2. Fixed 25-slot FX (sparse slot, effect_mix, move_effect, replace_effect) + Track EQ + DAG sends.
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"add_effect","insert":4,"kind":"gain","slot":5}),
        &v,
    )?;
    let fx_id = v["id"].as_str().unwrap().to_owned();
    assert_eq!(v["score"]["playlist"]["fx"][&fx_id]["slot"], 4);
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"effect_mix","effect":fx_id,"mix":0.5}),
        &v,
    )?;
    assert_eq!(v["score"]["playlist"]["fx"][&fx_id]["mix"], 0.5);
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"move_effect","insert":4,"from":5,"to":12}),
        &v,
    )?;
    assert_eq!(v["score"]["playlist"]["fx"][&fx_id]["slot"], 11);
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"replace_effect","insert":4,"slot":12,"kind":"lowpass"}),
        &v,
    )?;
    assert!(v["score"]["effects"].get(&fx_id).is_none());

    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"insert_eq","insert":4,"band":1,"db":6.0,"hz":1200.0}),
        &v,
    )?;
    assert_eq!(v["score"]["tracks"]["4"]["eq"][1]["db"], 6.0);
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"route_insert","insert":4,"mode":"only","target":8}),
        &v,
    )?;
    assert_eq!(v["score"]["tracks"]["4"]["sends"], json!({"8":1.0}));
    let v = gesture(&mut mcp, r, json!({"op":"solo_insert","insert":4}), &v)?;
    assert_ne!(v["score"]["tracks"]["4"]["mute"], true);
    assert_ne!(v["score"]["tracks"]["8"]["mute"], true);
    assert_eq!(v["score"]["tracks"]["1"]["mute"], true);
    let v = gesture(&mut mcp, r, json!({"op":"solo_insert","insert":4}), &v)?;
    assert_ne!(v["score"]["tracks"]["1"]["mute"], true);

    // 3. Persistent insert count, insert/delete/reorder/trim inserts.
    let v = gesture(&mut mcp, r, json!({"op":"set_inserts","count":24}), &v)?;
    assert_eq!(v["score"]["playlist"]["inserts"], 24);
    let v = gesture(&mut mcp, r, json!({"op":"trim_inserts"}), &v)?;
    assert!(v["score"]["playlist"]["inserts"].as_u64().unwrap() >= 8);

    // 4. Playlist clip trim/slice/mute/slip/group/merge and split_pattern.
    let first_clip = v["score"]["playlist"]["placements"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"trim_clip","placement":first_clip,"length":1920}),
        &v,
    )?;
    assert_eq!(
        v["score"]["playlist"]["placements"][&first_clip]["length"],
        1920
    );
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"mute_clip","placement":first_clip,"mute":true}),
        &v,
    )?;
    assert_eq!(
        v["score"]["playlist"]["placements"][&first_clip]["mute"],
        true
    );
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"slip_clip","placement":first_clip,"delta":240}),
        &v,
    )?;
    assert_eq!(
        v["score"]["playlist"]["placements"][&first_clip]["offset"],
        240
    );
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"slice_clip","placement":first_clip,"tick":960}),
        &v,
    )?;
    let split_ids: Vec<String> = v["score"]["playlist"]["placements"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"group_clips","placements":[split_ids[0], split_ids[1]],"group":"g1"}),
        &v,
    )?;
    assert_eq!(
        v["score"]["playlist"]["placements"][&split_ids[0]]["group"],
        "g1"
    );
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"split_pattern","pattern":"pocket"}),
        &v,
    )?;
    assert!(
        v["score"]["playlist"]["patterns"]
            .as_object()
            .unwrap()
            .len()
            >= 4
    );

    // 5. Main swing, panning law, and Sampler DSP flags, each reversible via Undo.
    let v = gesture(&mut mcp, r, json!({"op":"swing","swing":0.5}), &v)?;
    assert_eq!(v["score"]["playlist"]["swing"], 0.5);
    let before_sampler = gesture(
        &mut mcp,
        r,
        json!({"op":"pan_law","pan_law":"triangular"}),
        &v,
    )?;
    assert_eq!(before_sampler["score"]["playlist"]["pan_law"], "triangular");
    let v = gesture(
        &mut mcp,
        r,
        json!({"op":"sampler","channel":"kick","reverse":true,"normalize":true,"pitch_cents":200}),
        &before_sampler,
    )?;
    assert_eq!(v["score"]["playlist"]["samplers"]["kick"]["reverse"], true);
    assert_eq!(
        v["score"]["playlist"]["samplers"]["kick"]["pitch_cents"],
        200
    );

    // Verify preview audio renders cleanly and checked Undo reverses the latest gesture.
    let wav_audio = mcp.call(json!({"op":"preview","token":v["token"],"start":0,"stop":4096}))?;
    let samples: Vec<[f32; 2]> = serde_json::from_value(
        wav_audio["targets"][wav_audio["target"].as_str().unwrap()].clone(),
    )?;
    assert_eq!(samples.len(), 4096);
    assert!(samples.iter().any(|f| f[0].abs() > 1e-4));
    let undone =
        cli.call(json!({"op":"undo","token":v["token"],"checked":before_sampler["digest"]}))?;
    assert_ne!(
        undone["score"]["playlist"]["samplers"]["kick"]["reverse"],
        true
    );
    Ok(())
}
