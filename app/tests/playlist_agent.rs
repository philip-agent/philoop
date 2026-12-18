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
fn cli_and_mcp_move_a_midi_clip_onto_another_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("tracks.sqlite");
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let described = mcp.call(json!({"op":"describe"}))?;
    let operations = described["operations"].as_array().unwrap();
    for op in [
        "move_placement",
        "move_pattern",
        "clone_to_track",
        "delete_pattern",
    ] {
        assert!(operations.iter().any(|o| o == op), "{op}");
    }
    let new = cli.call(json!({"op":"new","path":path,"playlist":true,"demo":true,"bpm":120}))?;
    mcp.call(json!({"op":"open","path":path}))?;
    // Clone the last Pocket copy onto Sub Bass, which plays its own copy
    // of the notes there. The kit keeps the original.
    let cloned = mcp.call(
        json!({"op":"clone_to_track","token":new["token"],"placement":"beat7","track":"03","id":"low"}),
    )?;
    let seen = cli.call(json!({"op":"inspect"}))?;
    assert_eq!(seen["token"], cloned["token"]);
    let list = &seen["score"]["playlist"];
    assert_eq!(
        list["placements"]["low"],
        json!({"pattern":"low","tick":26880})
    );
    assert_eq!(list["patterns"]["low"]["track"], "03");
    assert_eq!(list["patterns"]["beat"]["track"], "kit");
    // Then move Pocket, with all its copies, to Sub Bass as well.
    let moved = cli
        .call(json!({"op":"move_pattern","token":cloned["token"],"pattern":"beat","track":"03"}))?;
    let seen = mcp.call(json!({"op":"inspect"}))?;
    assert_eq!(seen["token"], moved["token"]);
    assert_eq!(seen["score"]["playlist"]["patterns"]["beat"]["track"], "03");
    let stale =
        cli.call(json!({"op":"move_pattern","token":new["token"],"pattern":"beat","track":"kit"}));
    assert!(stale.is_err());
    // Delete the clone. Pocket and its copies stay.
    let deleted =
        mcp.call(json!({"op":"delete_pattern","token":moved["token"],"pattern":"low"}))?;
    let seen = cli.call(json!({"op":"inspect"}))?;
    assert_eq!(seen["token"], deleted["token"]);
    let list = &seen["score"]["playlist"];
    assert!(list["patterns"].get("low").is_none() && list["placements"].get("low").is_none());
    assert_eq!(
        list["placements"]["beat7"],
        json!({"pattern":"beat","tick":26880})
    );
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
    let sampler = mcp.call(
        json!({"op":"load_pad","sampler":"kit","pitch":55,"path":wav,"token":new["token"]}),
    )?;
    assert_eq!(sampler["score"]["clips"], json!({}));
    let placed =
        cli.call(json!({"op":"import","path":wav,"start":48000,"token":sampler["token"]}))?;
    let beat=mcp.call(json!({"op":"arrange","token":placed["token"],"edits":[{"path":["playlist","patterns","beat","events","one"],"value":{"tick":0,"duration":240,"pitch":55,"velocity":127}}]}))?;
    let target = dir.path().join("final.wav");
    cli.call(json!({"op":"export","path":target,"token":beat["token"]}))?;
    let data = hound::WavReader::open(target)?
        .into_samples::<f32>()
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(data.len(), 192000);
    assert!((data[0] - 0.19).abs() < 1e-6);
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
    let changed=mcp.call(json!({"op":"arrange","token":beat["token"],"edits":[{"path":["effects","colour","graph","nodes","Brightness","value"],"value":560}]}))?;
    let read = cli.call(json!({"op":"inspect"}))?;
    assert_eq!(
        read["score"]["effects"]["colour"]["graph"]["nodes"]["Brightness"]["value"],
        560
    );
    let undone =
        cli.call(json!({"op":"reverse_edit","token":read["token"],"target":changed["token"]}))?;
    let seen = mcp.call(json!({"op":"inspect"}))?;
    assert_eq!(seen["token"], undone["token"]);
    assert_eq!(seen["digest"], beat["digest"]);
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
    let new = cli.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
    assert!(new["score"].get("length").is_none());
    assert_eq!(new["frames"], BAR);
    mcp.call(json!({"op":"open","path":path}))?;
    let placed = mcp.call(json!({"op":"arrange","token":new["token"],"edits":[
        {"path":["playlist","placements","late"],"value":{"pattern":"beat","tick":30720}}]}))?;
    assert_eq!(placed["frames"], 9 * BAR);
    // A kick on the last sixteenth plays its whole sample into bar ten.
    let kick = cli.call(json!({"op":"arrange","token":placed["token"],"edits":[
        {"path":["playlist","patterns","beat","events","one"],
         "value":{"tick":3600,"duration":240,"pitch":36,"velocity":127}}]}))?;
    assert_eq!(kick["frames"], 10 * BAR);
    // A note that ends on bar ten echoes past it, and export keeps the echo.
    let keys = mcp.call(json!({"op":"arrange","token":kick["token"],"edits":[
        {"path":["playlist","patterns","chord","events","last"],
         "value":{"tick":3600,"duration":240,"pitch":72,"velocity":110}},
        {"path":["playlist","placements","echo"],"value":{"pattern":"chord","tick":34560}}]}))?;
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
    // Removing the late bars and the recording shortens the song again.
    let (clip, _) = long["score"]["clips"]
        .as_object()
        .and_then(|c| c.iter().next())
        .context("Missing recording")?;
    let shorter = cli.call(json!({"op":"arrange","token":long["token"],"edits":[
        {"path":["playlist","placements","late"]},
        {"path":["playlist","placements","echo"]},
        {"path":["clips",clip]}]}))?;
    assert_eq!(shorter["frames"], 2 * BAR);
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
        // A Glass note and a copy at bar 21 grow the song far past the 30
        // seconds after the end that the first listen could reach.
        let outro = client.call(json!({"op":"arrange","token":new["token"],"edits":[
            {"path":["playlist","patterns","chord","events","high"],
             "value":{"tick":0,"duration":240,"pitch":72,"velocity":110}},
            {"path":["playlist","placements","outro"],"value":{"pattern":"chord","tick":76800}}]}))?;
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

#[test]
#[ignore = "explicit trusted PHILOOP_RENDER renderer"]
fn printed_graph_keeps_source_and_pinned_sample_through_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("print.sqlite");
    let engine = std::env::var("PHILOOP_RENDER")?;
    let mut cli = Caller::start(false)?;
    let mut mcp = Caller::start(true)?;
    let v = cli.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
    mcp.call(json!({"op":"open","path":path}))?;
    let project: Value = serde_json::from_str(include_str!("../../audio/examples/native.json"))?;
    let checked = mcp.call(json!({"op":"graph_digest","project":project}))?;
    let mut job = json!({"op":"print_graph","token":v["token"],"engine":engine,"start":0,"project":project,"checked":"wrong"});
    assert!(cli.call(job.clone()).is_err());
    job["checked"] = checked["digest"].clone();
    job["timeout"] = json!(0.000001);
    assert!(mcp.call(job.clone()).is_err());
    assert_eq!(cli.call(json!({"op":"inspect"}))?["token"], v["token"]);
    assert!(!std::fs::read_dir(dir.path())?.any(|e| e
        .unwrap()
        .path()
        .extension()
        .is_some_and(|e| e == "wav")));
    job.as_object_mut().unwrap().remove("timeout");
    let first = mcp.call(job.clone())?;
    let recipes = &first["score"]["playlist"]["recipes"];
    let (id, recipe) = recipes.as_object().unwrap().iter().next().unwrap();
    assert_eq!(recipe["project"], project);
    assert_eq!(
        recipe["renderer"],
        philoop::hash(std::path::Path::new(&engine))?
    );
    let original = first["score"]["takes"][id].as_str().unwrap();
    let data = |file: &str| -> Result<Vec<f32>> {
        Ok(hound::WavReader::open(dir.path().join(file))?
            .into_samples::<f32>()
            .collect::<Result<Vec<_>, _>>()?)
    };
    let samples = data(original)?;
    assert!(samples.iter().any(|x| x.abs() > 0.09));
    drop(cli);
    let mut reopened = Caller::start(false)?;
    let loaded = reopened.call(json!({"op":"open","path":path}))?;
    assert_eq!(&loaded["score"]["playlist"]["recipes"], recipes);
    job["token"] = loaded["token"].clone();
    job["project"] = json!({"format":"philoop.graph/1","rate":48000,"frames":4096,"output":"chop","nodes":{"chop":{"op":"sample","files":{"audio":original},"params":{"gain":0.5,"slices":[[0,2048,6000],[2048,4096,2000]]}}}});
    job["checked"] = json!(philoop::graph_digest(&job["project"])?);
    let second = reopened.call(job.clone())?;
    let (take, derived) = second["score"]["playlist"]["recipes"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(key, _)| key.as_str() != id)
        .unwrap();
    assert_eq!(
        derived["inputs"][original],
        philoop::hash(&dir.path().join(original))?
    );
    let printed = data(second["score"]["takes"][take].as_str().unwrap())?;
    assert_eq!(printed.len(), 4096);
    for (i, x) in printed.iter().enumerate() {
        let j = if i < 2048 { i + 6000 } else { i - 2048 + 2000 };
        assert!((x - samples[j] * 0.5).abs() < 1e-6);
    }
    assert_eq!(
        derived["output_sha256"],
        philoop::hash(
            &dir.path()
                .join(second["score"]["takes"][take].as_str().unwrap())
        )?
    );
    let mut modified = derived.clone();
    modified["project"]["nodes"]["chop"]["params"]["gain"] = json!(0.25);
    modified["digest"] = json!(philoop::graph_digest(&modified["project"])?);
    for op in ["arrange", "edit"] {
        for e in [
            json!({"path":["playlist","recipes",take,"project","nodes","chop","params","gain"],"value":0.25}),
            json!({"path":["playlist","recipes",take],"value":modified}),
            json!({"path":["playlist","recipes",take]}),
        ] {
            assert!(mcp
                .call(json!({"op":op,"token":second["token"],"edits":[e]}))
                .is_err());
        }
    }
    let draft = json!({"op":"save_graph_draft","token":second["token"],"take":take,"digest":derived["digest"],"prior":null,"draft":"unfinished {"});
    reopened.call(draft.clone())?;
    assert!(mcp.call(draft).is_err());
    let child = dir.path().join("idea.sqlite");
    mcp.call(json!({"op":"branch_take","token":second["token"],"path":child}))?;
    let branch = mcp.call(json!({"op":"open","path":child}))?;
    assert_eq!(
        mcp.call(json!({"op":"graph_drafts","token":branch["token"]}))?["drafts"],
        json!([])
    );
    let new_print=mcp.call(json!({"op":"print_graph","engine":engine,"start":0,"project":modified["project"],"checked":modified["digest"],"token":branch["token"]}))?;
    let identity = branch["token"].as_str().unwrap().split_once('.').unwrap().0;
    let cmp=reopened.call(json!({"op":"compare_take","token":second["token"],"identity":identity,"name":"idea.sqlite"}))?;
    let choices = cmp["comparison"]["choices"].as_array().unwrap();
    let mut adopt = json!({"op":"adopt_take","token":second["token"],"identity":identity,"name":"idea.sqlite","source":new_print["token"],"choices":choices.iter().enumerate().filter(|(_,v)|v["edit"]["path"][1]!="recipes").map(|(i,_)|i).collect::<Vec<_>>()});
    assert!(reopened.call(adopt.clone()).is_err());
    adopt["choices"] = json!((0..choices.len()).collect::<Vec<_>>());
    let saved = reopened.call(adopt)?;
    assert_eq!(saved["score"], new_print["score"]);
    let back = reopened
        .call(json!({"op":"reverse_edit","token":saved["token"],"target":saved["token"]}))?;
    assert_eq!(back["score"], second["score"]);
    drop(mcp);
    let mut mcp = Caller::start(true)?;
    let restored = mcp.call(json!({"op":"open","path":path}))?;
    assert_eq!(restored["score"], second["score"]);
    assert_eq!(
        mcp.call(json!({"op":"graph_drafts","token":restored["token"]}))?["drafts"],
        json!([[take, derived["digest"], "unfinished {"]])
    );
    let undo =
        mcp.call(json!({"op":"reverse_edit","token":restored["token"],"target":second["token"]}))?;
    assert_eq!(undo["score"], first["score"]);
    assert_eq!(samples, data(original)?);
    std::fs::rename(dir.path().join(original), dir.path().join("missing.wav"))?;
    job["token"] = undo["token"].clone();
    assert!(reopened.call(job).is_err());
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
        let ride = |token: &Value, id: &str, x: f64| json!({"op":"audition","token":token,"gesture":id,"edits":[{"path":["tracks","kit","gain"],"value":x}]});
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
        let current=peer.call(json!({"op":"arrange","token":head,"edits":[{"path":["tracks","kit","gain"],"value":0.48}]}))?;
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
        let scope = json!({"pattern":"beat","placement":"beat7","event":"38-4"});
        let before = desk.request(
            &json!({"op":"set_hit","token":v["token"],"selection":scope,"velocity":75}),
            true,
        )?;
        let token = &before["token"];
        let gain =
            |x: f64| json!({"op":"arrange","edits":[{"path":["tracks","kit","gain"],"value":x}]});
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
        let batch=c.call(json!({"op":"sequence","token":token,"operations":[neutral,gain(0.35),gain(0.35),neutral,{"op":"set_hit","selection":scope,"velocity":12},gain(1.0)]}))?;
        assert_eq!(batch["failed_index"], 4);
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
    let beat=cli.call(json!({"op":"arrange","token":v["token"],"edits":[
    {"path":["playlist","patterns","beat","events","kick"],"value":{"tick":240,"pitch":36,"duration":120,"velocity":100}}
 ]}))?;
    let kick = &beat["score"]["playlist"]["patterns"]["beat"]["events"]["kick"]["tick"];
    let song=cli.call(json!({"op":"arrange","token":beat["token"],"edits":[
    {"path":["instruments","low"],"value":{"op":"stock","params":{"attack":0.002,"wave":"triangle","gain":0.3}}},
    {"path":["tracks","low"],"value":{"name":"Bass","instruments":["low"],"effects":["Distortion"]}},
    {"path":["effects","Distortion"],"value":{"op":"patch","graph":{"nodes":nodes,"outputs":["Output/out0","Output/out1"]}}},
    {"path":["playlist","panels","low"],"value":{"name":"Bass Synth","pins":["attack"]}},
    {"path":["playlist","patterns","answer"],"value":{"name":"Answer","track":"low","length":3840,"events":{"low":{"tick":kick,"pitch":36,"velocity":95,"duration":960}}}},
    {"path":["playlist","placements","bass1"],"value":{"pattern":"answer","tick":0}}
 ]}))?;
    let task = philoop::harness::task(
        &path,
        &song,
        &json!({"track":"low","text":"Give me a knob for how quickly the bass fades out after I release a key."}),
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
    let dry=cli.call(json!({"op":"route_effect","token":release["token"],"track":"low","effect":"Distortion","connected":false}))?;
    assert!(wet != wave(&dry)?);
    let again=cli.call(json!({"op":"route_effect","token":dry["token"],"track":"low","effect":"Distortion","connected":true}))?;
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
 {"path":["tracks","low"],"value":{"instruments":["low"],"name":"Bass Synth"}},
 {"path":["playlist","patterns","bass"],"value":{"name":"Answer","track":"low","length":3840,"events":{
 "left":{"tick":0,"pitch":43,"velocity":93,"duration":240},"right":{"tick":0,"pitch":50,"velocity":89,"duration":240}}}},
 {"path":["playlist","placements","both"],"value":{"pattern":"bass","tick":0}}]}))?;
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
        let single=client.call(json!({"op":"set_pattern_hit","token":head,"selection":{"pattern":"bass","event":other},"action":"delete"}))?;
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
        {"path":["playlist","patterns","chord","events","key0","pitch"],"value":49},
        {"path":["playlist","patterns","beat","events","36-0","tick"],"value":120}
    ]}))?;
    let line = agent.call(json!({"op":"arrange","token":alt["token"],"edits":[
        {"path":["playlist","patterns","beat","events","36-0","tick"],"value":240},
        {"path":["playlist","patterns","bass"],"value":{"name":"Bass","track":"03","length":3840,"events":{"a":{"pitch":36,"velocity":90,"tick":240,"duration":720}}}},
        {"path":["playlist","placements","line"],"value":{"pattern":"bass","tick":0}}
    ]}))?;
    let t = &line["token"];
    // Pages 1–3 are Playlist, Controls and Graph. The Step Sequencer and
    // Piano Roll dock on the Playlist, so a placement opens them there.
    for gone in [4, 5] {
        let page = agent.call(json!({"op":"show_workspace","page":gone,"frame":6000,"token":t}));
        assert!(page.unwrap_err().to_string().contains("page 1–3"));
    }
    agent.call(json!({"op":"show_workspace","page":1,"frame":6000,"placement":"line","track":"03","token":t}))?;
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
        .any(|row| row["conflict"] == true && row["edit"]["path"][4] == "36-0"));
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
    let pitch = comp["score"]["playlist"]["patterns"]["chord"]["events"]["key0"]["pitch"]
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
        changed["score"]["playlist"]["patterns"]["beat"]["events"]["36-0"]["tick"],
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

fn beat_ticks(v: &Value) -> [u64; 2] {
    let p = &v["score"]["playlist"];
    ["beat0", "beat1"].map(|key| {
        p["patterns"][p["placements"][key]["pattern"].as_str().unwrap()]["events"]["kick"]["tick"]
            .as_u64()
            .unwrap()
    })
}

#[test]
fn paired_kick_scope_and_conflict_replay() -> Result<()> {
    for flip in [false, true] {
        for mode in ["detach", "same", "different", "disjoint"] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("main.sqlite");
            let mut player = Caller::start(flip)?;
            let mut agent = Caller::start(!flip)?;
            let draft = player.call(json!({"op":"new","path":path,"playlist":true,"bpm":120}))?;
            let base=player.call(json!({"op":"arrange","token":draft["token"],"edits":[
                {"path":["playlist","patterns","beat","events","kick"],"value":{"tick":0,"duration":240,"pitch":36,"velocity":100}},
                {"path":["playlist","patterns","beat","events","hat"],"value":{"tick":2880,"duration":240,"pitch":42,"velocity":88}},
                {"path":["playlist","placements","beat1"],"value":{"pattern":"beat","tick":3840}}
            ]}))?;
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
            let kick = |v: &Value, key: &str, tick: u64| json!({"op":"set_hit","token":v["token"],"selection":{"placement":key,"pattern":"beat","event":"kick"},"note":{"tick":tick,"pitch":36,"duration":240,"velocity":100}});
            let mut here = own.clone();
            let mut there = alt.clone();
            if mode == "detach" {
                there = agent.call(kick(&there, first, 480))?;
            } else {
                here=player.call(json!({"op":"set_hit","token":here["token"],"selection":{"placement":first,"pattern":"beat","event":"hat"},"velocity":23}))?;
                if mode != "disjoint" {
                    let id = &here["score"]["playlist"]["placements"][first]["pattern"];
                    let mut move_kick = kick(&here, first, 480);
                    move_kick["selection"]["pattern"] = id.clone();
                    here = player.call(move_kick)?;
                }
            }
            let to = if matches!(mode, "detach" | "different") {
                last
            } else {
                first
            };
            let proposal = agent.call(kick(&there, to, 960))?;
            let q = json!({"op":"compare_take","token":here["token"],"name":peer["name"],"identity":peer["identity"]});
            let mut plan = player.call(q)?["comparison"].take();
            let rows = plan["choices"].as_array().unwrap().clone();
            assert_eq!(rows.iter().any(|r| r["conflict"] == true), mode == "same");
            plan["choices"] = json!((0..rows.len()).rev().collect::<Vec<_>>());
            plan["op"] = json!("fork");
            plan["comp"] = json!(true);
            if matches!(mode, "detach" | "same") {
                let mut partial = plan.clone();
                if mode == "detach" {
                    let i = rows
                        .iter()
                        .position(|r| r["edit"]["path"][4] == "kick")
                        .unwrap();
                    assert_eq!(rows[i]["requires"].as_array().unwrap().len(), 2);
                    partial["choices"] = json!([i]);
                    assert!(agent.call(json!({"op":"reverse_edit","token":proposal["token"],"target":there["edit_token"]})).is_err());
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
            let mut expected = if matches!(mode, "detach" | "different") {
                [480, 960]
            } else {
                [960, 0]
            };
            if flip {
                expected.reverse();
            }
            assert_eq!(beat_ticks(&comp), expected);
            let pl = &comp["score"]["playlist"];
            let target = pl["placements"][first]["pattern"].as_str().unwrap();
            assert_eq!(
                pl["patterns"][target]["events"]["hat"]["velocity"],
                if mode == "detach" { 88 } else { 23 }
            );
            let render = |v: &Value| {
                philoop_music::render(
                    std::path::Path::new(v["workspace"].as_str().unwrap()),
                    v["token"].as_str().unwrap(),
                    0,
                    192000,
                    philoop::starter::registry(),
                )
            };
            let audio = render(&comp)?;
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
            assert!(render(&redo)? == audio);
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
        let song = writer.call(json!({"op":"new","path":path}))?;
        let main = writer.call(json!({"op":"arrange","token":song["token"],"edits":[
            {"path":["playlist","patterns","chord","events","tone"],"value":{"pitch":60,"tick":0,"duration":1600,"velocity":100}}
        ]}))?;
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
            json!({"path":["tracks","backing","gain"],"value":0.6}),
            json!({"path":["tracks","backing","pan"],"value":0.8}),
        ];
        if mcp {
            both.reverse()
        }
        for (gesture, edits) in [
            (
                "dry",
                json!([{"path":["tracks","backing","effects"],"value":[]}]),
            ),
            (
                "wet",
                json!([{"path":["tracks","backing","effects"],"value":["colour"]}]),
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
    let created = cli.call(json!({"op":"new","path":main}))?;
    let first = cli.call(json!({"op":"fork","token":created["token"],"paired":true}))?;
    let changed = cli.call(json!({"op":"arrange","token":first["token"],"edits":[
        {"path":["tracks","backing","gain"],"value":0.6},
        {"path":["tracks","backing","pan"],"value":0.8}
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
