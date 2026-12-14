//! Explicit, trusted cross-product rehearsal. No Python, windows or devices.
use super::*;
use roomful::Desk;
use std::{fs, path::Path};

fn request(agent: &mut Desk, cmd: Value) -> Value {
    agent
        .request(&cmd, false)
        .unwrap_or_else(|e| panic!("{} failed: {e:#}", cmd["op"]))
}

fn processor(id: &str, source: &str, params: Value) -> Value {
    // Only the two reviewed files compiled into this test are approved.
    let spec: airlathe_core::processor::Spec = serde_json::from_str(source).unwrap();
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
    d.space();
    let pcm = d.pull(48000);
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
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite");
    let mut agent = Desk::default();
    let first = request(&mut agent, json!({"op":"new","seconds":1,"path":path}));
    let mut d = desktop(dir);
    let original = first["files"].clone();
    let rush = processor(
        "rush",
        include_str!("../../examples/rush.json"),
        json!({"edge":0.4}),
    );
    let bloom = processor(
        "bloom",
        include_str!("../../examples/bloom.json"),
        json!({"drive":0.4}),
    );
    let initial = json!({"op":"change","token":first["token"],"processors":[rush,bloom],"edits":[
        {"path":["tracks","lead"],"value":{"name":"Lead","instruments":["rush"],"effects":["bloom"]}},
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
    d.wait(|a| !a.reloading && a.song.as_ref().is_some_and(|s| s.tracks.len() == 5));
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
    assert!(pcm.iter().flatten().copied().eq(samples));
    let listen = json!({"op":"listen","token":built["token"],"arguments":{"windows":[{"note":"hit","after":4800}]}});
    assert_eq!(
        request(&mut agent, listen.clone())["content"][1]["type"],
        "audio"
    );
    // An actual user action commits through the editor's session. Inspect via
    // the independent native agent and listen at the same ID.
    let i = d
        .app
        .song
        .as_ref()
        .unwrap()
        .tracks
        .iter()
        .position(|t| t.id == "lead")
        .unwrap();
    d.app.choose_track(i);
    d.frame(vec![]);
    d.click(d.app.probes.note);
    assert!(d.app.canvas.ids.contains("hit"));
    d.key(Key::ArrowUp, Modifiers::NONE);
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
    d.app.bench.source = "invalid C draft".into();
    d.click(d.app.bench.save.unwrap().center());
    d.wait(|a| !a.bench.busy && !a.bench.error.is_empty());
    assert!(
        d.app.bench.error.contains("Draft retained"),
        "{}",
        d.app.bench.error
    );
    assert_eq!(d.app.bench.source, "invalid C draft");
    assert_eq!(
        request(&mut agent, json!({"op":"inspect"}))["token"],
        human["token"]
    );
    d.app.dialog = Dialog::None;
    d.frame(vec![]);
    assert_eq!(hear(&mut d), before);
    d.app.dialog = Dialog::Sources;
    d.frame(vec![]);
    let edited = source.replace("0.42f", "0.22f");
    d.app.bench.source = edited.clone();
    d.click(d.app.bench.save.unwrap().center());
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
        json!({"op":"source","offset":-1,"token":saved["token"],"id":"rush"}),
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
    d.app
        .send(json!({"op":"processor_undo","checked":undo["digest"]}));
    d.wait(|a| {
        !a.pending()
            && !a.reloading
            && a.bench.redo.as_ref() == Some(&a.song.as_ref().unwrap().token)
    });
    assert_eq!(hear(&mut d), before);
    let redo = request(
        &mut check,
        json!({"op":"source","offset":1,"token":d.status()["token"],"id":"rush"}),
    );
    assert_eq!(redo["sources"][0]["node"]["spec"]["source"], edited);
    d.app
        .send(json!({"op":"processor_redo","checked":redo["digest"]}));
    d.wait(|a| {
        !a.pending()
            && !a.reloading
            && a.bench.undo.as_ref() == Some(&a.song.as_ref().unwrap().token)
    });
    assert_eq!(hear(&mut d), after);
    let now = request(&mut agent, json!({"op":"inspect"}));
    let proposal = request(
        &mut agent,
        json!({"op":"propose","token":now["token"],"processors":[rush],"edits":[{"path":["notes","hit","pitch"],"value":70}]}),
    );
    d.app
        .send(json!({"op":"nudge","kind":"notes","ids":["hit"],"dx":0,"dy":1}));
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
    let mut wet = bloom;
    wet["spec"]["source"] =
        json!(field_text(&wet["spec"]["source"]).replace("2 * drive", "1 * drive"));
    wet["params"]["drive"] = json!(0.8);
    let reviewed: airlathe_core::processor::Spec =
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
    let expected = endpin_session::render(
        &path,
        fx["token"].as_str().unwrap(),
        0,
        48000,
        agent.grants.registry(),
    )
    .unwrap();
    assert_eq!(expected, altered);
    let mut reopened = Desk::default();
    let report = request(&mut reopened, json!({"op":"inspect","path":revision}));
    let back = request(
        &mut reopened,
        json!({"op":"open","path":revision,"digest":report["report"]["project_sha256"]}),
    );
    assert_eq!(back["score"], saved["score"]);
    eprintln!("Manual/export 48000 frames at peak {peak}, exact before/after undo; failed compile and concurrent change preserved");
}
fn field_text(v: &Value) -> String {
    v.as_str().unwrap().to_owned()
}
