//! Explicit, trusted cross-product rehearsal. No Python, windows or devices.
use super::*;
use philoop::Desk;
use std::{fs, path::Path};
mod feedback;
mod python;

fn request(agent: &mut Desk, cmd: Value) -> Value {
    agent
        .request(&cmd, false)
        .unwrap_or_else(|e| panic!("{} failed: {e:#}", cmd["op"]))
}

fn processor(id: &str, source: &str, params: Value) -> Value {
    // Only the two reviewed files compiled into this test are approved.
    let spec: philoop_engine::processor::Spec = serde_json::from_str(source).unwrap();
    json!({"id":id,"spec":spec,"authorized_digest":spec.digest(),"params":params})
}
fn desktop(dir: TempDir) -> Desktop {
    let app = Studio::start(
        &Context::default(),
        json!({"op":"open","path":dir.path().join("test.sqlite")}),
        Output::Manual,
    )
    .unwrap();
    let mut d = Desktop { app, dir };
    d.wait(|a| !a.opening());
    assert!(!d.inspect(|s| s.prepared()));
    d
}
fn hear(d: &mut Desktop) -> Vec<[f32; 2]> {
    hear_frames(d, 48000)
}
/// The whole song, which ends on the bar line after its last note.
fn hear_song(d: &mut Desktop) -> Vec<[f32; 2]> {
    let frames = d.app.song.as_ref().unwrap().frames;
    hear_frames(d, frames as usize)
}
fn hear_frames(d: &mut Desktop, frames: usize) -> Vec<[f32; 2]> {
    d.space();
    let pcm = d.pull(frames);
    d.space();
    d.inspect(|_| ());
    d.frame(vec![]);
    if d.app.playing {
        d.space()
    }
    d.frame(vec![]);
    d.check();
    pcm
}

#[test]
#[ignore = "explicit build of reviewed C and Faust examples with trusted toolchains"]
fn native_proof() {
    simultaneous_build(false)
}

#[test]
#[ignore = "explicit build of reviewed Python (typed) examples"]
fn typed_python_proof() {
    simultaneous_build(true)
}

fn simultaneous_build(typed: bool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut agent = Desk::default();
    let first = request(&mut agent, json!({"op":"new","bpm":108,"path":path}));
    let mut d = desktop(dir);
    let original = first["files"].clone();
    let (rush, bloom) = if typed {
        let make = |id, kind, params| {
            processor(
                id,
                &philoop::typed::template(kind).unwrap().to_string(),
                params,
            )
        };
        (
            make("rush", "instrument", json!({"edge":0.4})),
            make("bloom", "effect", json!({"drive":0.4})),
        )
    } else {
        let rush = processor(
            "rush",
            include_str!("../templates/rush.json"),
            json!({"edge":0.4}),
        );
        let bloom = processor(
            "bloom",
            include_str!("../templates/bloom.json"),
            json!({"drive":0.4}),
        );
        (rush, bloom)
    };
    // In a Playlist song the instrument is a channel of the Channel rack,
    // playing through its own insert.
    let initial = json!({"op":"change","token":first["token"],"processors":[rush,bloom],"edits":[
        {"path":["tracks","lead"],"value":{"name":"Lead","instruments":["rush"],"effects":["bloom"]}},
        {"path":["playlist","channels","rush"],"value":{"name":"Rush","position":1,"volume":1.0,"pan":0.0,"mute":false,"solo":false}},
        {"path":["notes","hit"],"value":{"instrument":"rush","span":[0,24000],"pitch":60,"velocity":95}}
    ]});
    let mut wrong = initial.clone();
    wrong["processors"][0]["authorized_digest"] = json!("unapproved");
    assert!(agent.request(&wrong, false).is_err());
    let mut invalid = initial.clone();
    invalid["edits"][1]["value"]["pitch"] = json!(140);
    assert!(agent.request(&invalid, false).is_err());
    assert_eq!(
        request(&mut agent, json!({"op":"inspect"}))["token"],
        first["token"]
    );
    let built = request(&mut agent, initial);
    d.wait(|a| !a.reloading && a.song.as_ref().is_some_and(|s| s.tracks.len() == 2));
    d.space();
    let message = d.wait_for_error();
    eprintln!("Unapproved Play: {message}");
    assert!(!d.inspect(|s| s.prepared()));
    d.app.dialog = Dialog::None;
    for id in built["identities"].as_array().unwrap() {
        d.app.send(json!({"op":"authorize","identity":id}));
        d.saved();
    }
    let pcm = hear(&mut d);
    let peak = pcm.iter().flatten().map(|v| v.abs()).fold(0., f32::max);
    assert!(peak > 0.1);
    // Space plays the whole song, which ends on the bar line after the
    // note: one four-beat bar at 108 BPM.
    let song = hear_song(&mut d);
    assert_eq!(song.len(), 106667);
    assert!(song.starts_with(&pcm));
    let wave = d.dir.path().join("original.wav");
    request(
        &mut agent,
        json!({"op":"export","path":wave,"token":built["token"]}),
    );
    let samples = hound::WavReader::open(&wave)
        .unwrap()
        .samples::<f32>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    // What rings after the end faded long before it, so the export holds
    // exactly the song as heard.
    assert!(song.iter().flatten().copied().eq(samples));
    let listen = json!({"op":"listen","token":built["token"],"arguments":{"windows":[{"note":"hit","after":4800}]}});
    assert_eq!(
        request(&mut agent, listen.clone())["content"][1]["type"],
        "audio"
    );
    // An edit the musician makes commits through the editor's queue.
    // Inspect via the independent native agent and listen at the same ID.
    d.app.select_insert("lead");
    d.frame(vec![]);
    d.app
        .fl_edit(json!({"op":"arrange","edits":[{"path":["notes","hit","pitch"],"value":61}]}));
    d.saved();
    let human = request(&mut agent, json!({"op":"inspect"}));
    assert_eq!(human["score"]["notes"]["hit"]["pitch"], 61);
    let mut again = listen;
    again["token"] = human["token"].clone();
    assert_eq!(
        request(&mut agent, again)["content"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let before = hear(&mut d);
    assert_ne!(pcm, before);
    d.app.send(json!({"op":"source"}));
    d.saved();
    d.frame(vec![]);
    assert!(d.app.dialog == Dialog::Sources);
    let source = field_text(&rush["spec"]["source"]);
    assert_eq!(d.app.bench.source, source);
    let invalid = if typed {
        "# deliberate unsupported fixture\nimport numpy as np\n"
    } else {
        "invalid C draft"
    };
    d.app.bench.source = invalid.into();
    for _ in 0..4 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.save.unwrap().center());
    assert!(
        d.app.bench.busy || !d.app.bench.error.is_empty(),
        "missed build {:?}",
        d.app.bench.save
    );
    d.wait(|a| !a.bench.busy && !a.bench.error.is_empty());
    assert!(
        d.app.bench.error.contains("Draft retained"),
        "{}",
        d.app.bench.error
    );
    assert_eq!(d.app.bench.source, invalid);
    if typed {
        assert!(
            d.app.bench.error.contains("processor.py:2:1")
                && d.app.bench.error.contains("import numpy as np"),
            "{}",
            d.app.bench.error
        );
        eprintln!("Rejected import with source location and retained draft");
    }
    d.app.bench.source.clear();
    for _ in 0..4 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.save.unwrap().center());
    d.key(Key::Escape, Modifiers::NONE);
    d.wait(|a| !a.bench.busy && !a.bench.error.is_empty());
    assert!(d.app.dialog == Dialog::Sources);
    assert!(
        d.app.bench.error.contains("Draft retained"),
        "{}",
        d.app.bench.error
    );
    assert!(d.app.bench.source.is_empty());
    assert_eq!(
        request(&mut agent, json!({"op":"inspect"}))["token"],
        human["token"]
    );
    d.app.dialog = Dialog::None;
    d.frame(vec![]);
    assert_eq!(hear(&mut d), before);
    d.app.dialog = Dialog::Sources;
    d.frame(vec![]);
    let edited = if typed {
        source.replace("0.54", "0.26")
    } else {
        source.replace("0.42f", "0.22f")
    };
    d.app.bench.source = edited.clone();
    for _ in 0..4 {
        d.frame(vec![]);
    }
    d.click(d.app.bench.save.unwrap().center());
    assert!(
        d.app.bench.busy || !d.app.bench.error.is_empty(),
        "missed build {:?}",
        d.app.bench.save
    );
    d.wait(|a| !a.bench.busy);
    assert!(d.app.bench.error.is_empty(), "{}", d.app.bench.error);
    d.wait(|a| !a.reloading && a.bench.undo.as_ref() == Some(&a.song.as_ref().unwrap().token));
    let after = hear(&mut d);
    assert_ne!(after, before);
    let saved = request(&mut agent, json!({"op":"inspect"}));
    let node = &saved["score"]["instruments"]["rush"];
    assert_eq!(node["spec"]["source"], edited);
    assert_eq!(node["params"]["edge"].as_f64(), Some(0.4));
    let new_id = field_text(&node["identity"]);
    request(
        &mut agent,
        json!({"op":"authorize","identity":new_id,"token":saved["token"]}),
    );
    let revision = d.dir.path().join("saved.json");
    request(
        &mut agent,
        json!({"op":"publish","token":saved["token"],"path":revision}),
    );
    let copy = fs::read(&revision).unwrap();
    let mut check = Desk::default();
    let reopened = request(&mut check, json!({"op":"open","path":path}));
    assert_eq!(reopened["token"], saved["token"]);
    let undo = request(
        &mut check,
        json!({"op":"source","offset":-1,"token":saved["token"],"kind":"instruments","id":"rush"}),
    );
    assert_eq!(
        undo["sources"][0]["review"]["identity"],
        built["identities"][0]
    );
    assert_eq!(undo["sources"][0]["node"]["spec"]["source"], source);
    assert!(check
        .request(
            &json!({"op":"undo","token":saved["token"],"checked":undo["digest"]}),
            false
        )
        .is_err());
    for id in built["identities"].as_array().unwrap() {
        request(
            &mut check,
            json!({"op":"authorize","identity":id,"offset":-1,"token":saved["token"]}),
        );
    }
    assert!(check
        .request(
            &json!({"op":"undo","token":saved["token"],"checked":saved["digest"]}),
            false
        )
        .is_err());
    // A neutral parameter alongside a real note change must not suppress
    // rebuilding the prepared schedule. Reverse our sound, not their note.
    let peer = request(
        &mut agent,
        json!({"op":"edit","token":saved["token"],"edits":[
            {"path":["notes","hit","pitch"],"value":64},
            {"path":["instruments","rush","params","edge"],"value":0.4}
        ]}),
    );
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == peer["token"]);
    let revised = hear(&mut d);
    assert_ne!(revised, after);
    assert_eq!(
        revised,
        philoop_music::render(
            &path,
            peer["token"].as_str().unwrap(),
            0,
            48000,
            agent.grants.registry()
        )
        .unwrap()
    );
    assert_eq!(d.app.bench.undo.as_deref(), saved["token"].as_str());
    d.app
        .send(json!({"op":"processor_undo","target":d.app.bench.undo}));
    d.wait(|a| {
        !a.pending()
            && !a.reloading
            && a.bench.redo.as_ref() == Some(&a.song.as_ref().unwrap().token)
    });
    let reversed = request(&mut agent, json!({"op":"inspect"}));
    assert_eq!(reversed["score"]["notes"]["hit"]["pitch"], 64);
    assert_eq!(
        reversed["score"]["instruments"]["rush"]["spec"]["source"],
        source
    );
    assert_ne!(hear(&mut d), revised);
    let redo = request(
        &mut check,
        json!({"op":"preview_revert","token":d.status()["token"],"target":d.app.bench.redo}),
    );
    assert_eq!(
        redo["score"]["instruments"]["rush"]["spec"]["source"],
        edited
    );
    d.app
        .send(json!({"op":"processor_redo","target":d.app.bench.redo}));
    d.wait(|a| {
        !a.pending()
            && !a.reloading
            && a.bench.undo.as_ref() == Some(&a.song.as_ref().unwrap().token)
    });
    assert_eq!(hear(&mut d), revised);
    let mut rapid = request(&mut agent, json!({"op":"inspect"}));
    for pitch in [66, 65, 61] {
        rapid = request(
            &mut agent,
            json!({"op":"edit","token":rapid["token"],"edits":[{"path":["notes","hit","pitch"],"value":pitch}]}),
        );
    }
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == rapid["token"]);
    assert_eq!(hear(&mut d), after);
    let now = request(&mut agent, json!({"op":"inspect"}));
    let proposal = request(
        &mut agent,
        json!({"op":"propose","token":now["token"],"processors":[rush],"edits":[{"path":["notes","hit","pitch"],"value":70}]}),
    );
    assert!(agent
        .request(
            &json!({"op":"adopt","ticket":proposal["ticket"],"token":now["token"],"edits":[]}),
            false
        )
        .is_err());
    d.app
        .fl_edit(json!({"op":"arrange","edits":[{"path":["notes","hit","pitch"],"value":62}]}));
    d.saved();
    let stale = agent.request(
        &json!({"op":"adopt","token":now["token"],"ticket":proposal["ticket"]}),
        false,
    );
    assert!(stale.is_err() && Path::new(proposal["draft"].as_str().unwrap()).exists());
    let last = request(&mut agent, json!({"op":"inspect"}));
    assert_eq!(last["score"]["notes"]["hit"]["pitch"], 62);
    assert_eq!(
        last["score"]["instruments"]["rush"]["spec"]["source"],
        edited
    );
    assert_eq!(fs::read(&revision).unwrap(), copy);
    assert_eq!(last["files"], original);
    let edited_audio = hear(&mut d);
    let modified = request(
        &mut agent,
        json!({"op":"edit","token":last["token"],"edits":[{"path":["effects","bloom","params","drive"],"value":0.8},{"path":["instruments","rush","params","edge"],"value":0.9}]}),
    );
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == modified["token"]);
    let adjusted = hear(&mut d);
    assert_ne!(adjusted, edited_audio);
    assert_eq!(modified["reversible"], true);
    assert!(agent
        .request(
            &json!({"op":"preview_revert","target":d.app.bench.undo,"token":modified["token"]}),
            false
        )
        .is_err());
    let prior = request(
        &mut agent,
        json!({"op":"source","token":modified["token"],"offset":-1}),
    );
    assert!(prior["differences"].to_string().contains("0.8"));
    assert!(prior["differences"].to_string().contains("0.4"));
    d.app
        .send(json!({"op":"workspace_undo","checked":prior["digest"]}));
    d.saved();
    assert_ne!(d.app.song.as_ref().unwrap().token, modified["token"]);
    let previous = request(&mut agent, json!({"op":"inspect"}));
    assert_eq!(previous["can_redo"], true);
    d.app.send(json!({"op":"source"}));
    d.saved();
    for _ in 0..4 {
        d.frame(vec![]);
    }
    let (button, enabled) = d.app.bench.save_controls.unwrap();
    assert!(!enabled);
    assert!(d.app.bench.level.is_some());
    d.click(button.center());
    d.frame(vec![]);
    assert!(!d.app.pending());
    assert_eq!(
        request(&mut agent, json!({"op":"inspect"}))["token"],
        previous["token"]
    );
    d.app.dialog = Dialog::None;
    let next = request(
        &mut agent,
        json!({"op":"source","token":previous["token"],"offset":1}),
    );
    assert_eq!(next["digest"], modified["digest"]);
    d.app
        .send(json!({"op":"workspace_redo","checked":next["digest"]}));
    d.wait(|a| !a.reloading && !a.pending() && a.song.as_ref().unwrap().token != previous["token"]);
    let modified = request(&mut agent, json!({"op":"inspect"}));
    assert_eq!(hear(&mut d), adjusted);
    let mut wet = bloom;
    let text = field_text(&wet["spec"]["source"]);
    wet["spec"]["source"] = json!(if typed {
        text.replace("0.06", "0.012")
    } else {
        text.replace("2 * drive", "1 * drive")
    });
    wet["params"]["drive"] = json!(0.8);
    let reviewed: philoop_engine::processor::Spec =
        serde_json::from_value(wet["spec"].clone()).unwrap();
    wet["authorized_digest"] = json!(reviewed.digest());
    let fx = request(
        &mut agent,
        json!({"op":"change","token":modified["token"],"processors":[wet]}),
    );
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == fx["token"]);
    d.app
        .send(json!({"op":"authorize","identity":fx["identities"][0]}));
    d.saved();
    let altered = hear(&mut d);
    assert_ne!(altered, adjusted);
    let expected = philoop_music::render(
        &path,
        fx["token"].as_str().unwrap(),
        0,
        48000,
        agent.grants.registry(),
    )
    .unwrap();
    assert_eq!(expected, altered);
    // The opposite direction. Undo an agent's effect change after a human
    // note edit and prove the same source cannot be reverted over a peer.
    d.app
        .fl_edit(json!({"op":"arrange","edits":[{"path":["notes","hit","pitch"],"value":63}]}));
    d.saved();
    let current = request(&mut agent, json!({"op":"inspect"}));
    let preview = request(
        &mut agent,
        json!({"op":"preview_revert","token":current["token"],"target":fx["token"]}),
    );
    assert!(agent.request(&json!({"op":"revert","token":current["token"],"target":fx["token"],"checked":current["digest"]}),false).is_err());
    let undone = request(
        &mut agent,
        json!({"op":"revert","token":current["token"],"target":fx["token"],"checked":preview["digest"]}),
    );
    assert_eq!(undone["digest"], preview["digest"]);
    assert_eq!(undone["score"]["notes"]["hit"]["pitch"], 63);
    assert_eq!(
        undone["score"]["effects"]["bloom"],
        modified["score"]["effects"]["bloom"]
    );
    d.wait(|a| !a.reloading && a.song.as_ref().unwrap().token == undone["token"]);
    assert_eq!(
        hear(&mut d),
        philoop_music::render(
            &path,
            undone["token"].as_str().unwrap(),
            0,
            48000,
            agent.grants.registry()
        )
        .unwrap()
    );
    // A second writer replaces the same effect at the new token. An
    // attempted redo of ours must fail, even though the last note is intact.
    let mut other = Desk::default();
    let head = request(&mut other, json!({"op":"open","path":path}));
    for id in head["authorizations"].as_array().unwrap() {
        assert!(agent.grants.identities().contains(&field_text(id)));
        request(
            &mut other,
            json!({"op":"authorize","identity":id,"token":head["token"]}),
        );
    }
    let mut replacement = wet.clone();
    replacement["params"]["drive"] = json!(0.55);
    replacement["previous"] = head["score"]["effects"]["bloom"]["identity"].clone();
    let replaced = request(
        &mut other,
        json!({"op":"change","processors":[replacement],"token":head["token"]}),
    );
    assert!(agent
        .request(
            &json!({"op":"preview_revert","token":replaced["token"],"target":undone["token"]}),
            false
        )
        .is_err());
    assert_eq!(
        request(&mut agent, json!({"op":"inspect"}))["token"],
        replaced["token"]
    );
    let mut reopened = Desk::default();
    let report = request(&mut reopened, json!({"op":"inspect","path":revision}));
    let back = request(
        &mut reopened,
        json!({"op":"open","path":revision,"digest":report["report"]["project_sha256"]}),
    );
    assert_eq!(back["score"], saved["score"]);
    eprintln!("Manual/export {} frames at peak {peak}, exact before/after undo; failed compile and concurrent change preserved", song.len());
}
fn field_text(v: &Value) -> String {
    v.as_str().unwrap().to_owned()
}
mod selection;
