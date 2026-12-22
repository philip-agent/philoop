//! Exercise the real importer in a separate process with its DB commit blocked.
use anyhow::Result;
use philoop_agent::{hash, listen, Desk};
use philoop_music::{project, save_workspace, Output, Registry, Session, Stop};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const FX: &str = r#"
plugin "RaceLevel" { id: "org.philoop.test.level", kind: effect, }
fn process(l: f32, r: f32) -> (f32, f32) { (l * 0.5, r * 0.5) }
"#;

fn hear(path: &Path) -> Result<Vec<[f32; 2]>> {
    let mut desk = Desk::default();
    let v = desk.request(&json!({"op":"open","path":path}), false)?;
    for (name, pin) in v["files"].as_object().unwrap() {
        assert_eq!(hash(&path.parent().unwrap().join(name))?, *pin);
    }
    let expected = desk.preview(v["token"].as_str().unwrap(), &json!([0, 1024]))?;
    assert!(expected.iter().flatten().any(|x| *x != 0.));
    let mut session = Session::open_native(path, "listener", Stop::default())?;
    session.prepare(128, Output::Manual, Registry::default())?;
    session.command(json!({"op":"play","epoch":0}))?;
    assert_eq!(session.pull(1024)?, expected);
    let out = tempfile::tempdir()?;
    let wav = out.path().join("mix.wav");
    project(
        path,
        json!({"op":"export","expected":v["token"],"start":0,"stop":1024,"out":wav,"tail":"cut"}),
    )?;
    let mut reader = hound::WavReader::open(wav)?;
    assert_eq!(reader.spec().channels, 2);
    assert_eq!(
        reader.samples::<f32>().collect::<Result<Vec<_>, _>>()?,
        expected.as_flattened()
    );
    Ok(expected)
}

fn overlap(plugin: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let a = root.join("A.phlp");
    let b = root.join("source/B.phlp");
    fs::create_dir(root.join("source"))?;
    let peer = root.join("B.phlp");
    let kick = root.join("RaceKick.wav");
    fs::write(&kick, listen::wav(48000, &[[0.25, -0.5]; 2048], false)?)?;
    let prepare = |path: &Path, with_sample: bool| -> Result<_> {
        let mut desk = Desk::default();
        let mut v = desk.request(&json!({"op":"new","path":path}), false)?;
        if with_sample {
            v = desk.request(
                &json!({"op":"import","path":kick,"token":v["token"]}),
                false,
            )?;
        }
        Ok((desk, v))
    };
    let action = |v: &Value| {
        if plugin {
            json!({"op":"add_effect","track":v["track"],"slot":1,"pact_source":FX,"token":v["token"]})
        } else {
            json!({"op":"import","path":kick,"token":v["token"]})
        }
    };
    let (mut desk, v) = prepare(&a, plugin)?;
    let (mut source, mut original) = prepare(&b, true)?;
    if plugin {
        original = source.request(&action(&original), false)?;
    }
    let (name, pin) = original["files"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(n, _)| n.ends_with(if plugin { ".pact" } else { ".wav" }))
        .unwrap();
    let provisional = root.join(name);
    let db = rusqlite::Connection::open(&a)?;
    db.execute_batch("BEGIN IMMEDIATE")?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_philoop-agent"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", json!({"op":"open","path":a}))?;
    let opened: Value = serde_json::from_str(&output.next().unwrap()?)?;
    assert_eq!(opened["token"], v["token"]);
    writeln!(input, "{}", action(&v))?;
    drop(input);
    let start = Instant::now();
    while !provisional.exists()
        && start.elapsed() < Duration::from_secs(15)
        && child.try_wait()?.is_none()
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let staged = hash(&provisional);
    let saving = save_workspace(&b, &peer, false, true);
    assert!(child.wait()?.success());
    let reply = output.next().unwrap()?;
    db.execute_batch("ROLLBACK")?;
    assert_eq!(staged?, *pin);
    assert!(reply.contains("locked"), "{reply}");
    eprintln!(
        "{name} import={reply}, saved={}, asset remains={}, reopen={}",
        peer.exists(),
        provisional.exists(),
        Desk::default()
            .request(&json!({"op":"open","path":peer}), false)
            .is_ok()
    );
    assert!(saving.unwrap_err().to_string().contains("Try again"));
    assert!(!peer.exists() && !provisional.parent().unwrap().exists());
    assert_eq!(
        desk.request(&json!({"op":"inspect"}), false)?["token"],
        v["token"]
    );
    save_workspace(&b, &peer, false, true)?;
    let bytes = fs::read(&peer)?;
    desk.request(&action(&v), false)?;
    assert_eq!(bytes, fs::read(&peer)?);
    assert_eq!(hash(&provisional)?, *pin);
    let expected = hear(&b)?;
    assert_eq!(hear(&peer)?, expected);
    assert_eq!(hear(&a)?, expected);
    Ok(())
}

#[test]
fn sample_rollback_cannot_unpin_a_peer() -> Result<()> {
    overlap(false)
}
#[test]
fn plugin_rollback_cannot_unpin_a_peer() -> Result<()> {
    overlap(true)
}

#[test]
fn all_imports_respect_a_busy_save_and_retry() -> Result<()> {
    for op in [
        "import",
        "add_track",
        "instrument",
        "load_sample",
        "add_effect",
        "replace_effect",
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("song.phlp");
        let kick = dir.path().join("kick.wav");
        fs::write(&kick, listen::wav(48000, &[[0.5; 2]; 2048], false)?)?;
        let mut desk = Desk::default();
        let mut v = desk.request(&json!({"op":"new","path":path}), false)?;
        if op == "replace_effect" {
            v=desk.request(&json!({"op":"add_effect","track":"sampler","slot":1,"kind":"lowpass","token":v["token"]}),false)?;
        }
        let mut cmd = match op {
            "import" => json!({"path":kick}),
            "add_track" => json!({"kind":"instrument","file":kick}),
            "instrument" | "load_sample" => json!({"track":"sampler","file":kick}),
            _ => json!({"track":"sampler","slot":1,"pact_source":FX}),
        };
        cmd["op"] = json!(op);
        cmd["token"] = v["token"].clone();
        let before = fs::read(&path)?;
        let guard = philoop_music::reserve_import(&path)?;
        let err = desk.request(&cmd, false).unwrap_err();
        assert!(err.to_string().contains("Try again"), "{op}: {err:#}");
        drop(guard);
        assert!(before == fs::read(&path)?);
        for folder in ["Samples", "Plugins"] {
            assert!(!dir.path().join(folder).exists());
        }
        desk.request(&cmd, false)?;
    }
    Ok(())
}

#[test]
fn simultaneous_imports_keep_both_songs_playable() -> Result<()> {
    for same in [false, true] {
        let dir = tempfile::tempdir()?;
        let start = std::sync::Barrier::new(2);
        let import = |i: u32| -> Result<_> {
            let path = dir.path().join(format!("{i}.phlp"));
            let src = dir.path().join(i.to_string());
            fs::create_dir(&src)?;
            let wav = src.join(if same || i == 0 {
                "Kick.wav"
            } else {
                "Tap.wav"
            });
            fs::write(
                &wav,
                listen::wav(48000, &[[0.25 + i as f32 * 0.25; 2]; 2048], false)?,
            )?;
            let mut desk = Desk::default();
            let v = desk.request(&json!({"op":"new","path":path}), false)?;
            let cmd = json!({"op":"import","path":wav,"token":v["token"]});
            start.wait();
            if let Err(e) = desk.request(&cmd, false) {
                assert!(e.to_string().contains("Try again"), "{e:#}");
                desk.request(&cmd, false)?;
            }
            Ok(path)
        };
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| import(0));
            let b = import(1);
            (a.join().unwrap(), b)
        });
        assert_ne!(hear(&a?)?, hear(&b?)?);
    }
    Ok(())
}
